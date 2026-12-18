//! Per-core Oracle TNS / PostgreSQL compatibility protocol server.
//!
//! One listener accepts both Oracle Net (TNS) clients and IvorySQL-style
//! PostgreSQL v3 clients. The first eight bytes select the protocol exactly;
//! unknown first packets are closed without a fallback attempt. TNS sessions
//! complete the connect/accept handshake and answer TTC pings, and PG sessions
//! complete the v3 startup burst and serve protocol-level simple queries.

use core::time::Duration;

use anydb_base::Error;
use anydb_engine_spi::{
  DehydratedOverlay, HandshakeOutcome, IdleSessionSpi, InlineOutcome, ProtocolServerSpi, RawConn,
  ResumedConn, RunOutcome,
};
use anydb_net::{CoreCfg, OverlayReader, OverlayWriter};
use hio_sync::AbortToken;

use crate::{
  error::Error as OracleError,
  io,
  pg::{self, PgSession},
  tns::{self, TnsSession},
  wire::{self, WireProtocol},
};

/// Length of the prefix both protocol classifiers need.
const PREFIX_LEN: usize = 8;

/// Capacity hint for one idle overlay: protocol byte plus a short facts text.
const IDLE_OVERLAY_CAP: usize = 64;

/// Active Oracle session transport.
pub enum OracleConn {
  /// Oracle Net / TNS session.
  Tns(TnsSession),
  /// PostgreSQL v3 compatibility session.
  Pg(PgSession),
}

/// Idle Oracle session state kept while a socket rests in the idle pool.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OracleIdle {
  /// Wire protocol selected during the handshake.
  protocol: Option<WireProtocol>,
  /// Session facts preserved across dehydration.
  facts: String,
}

impl OracleIdle {
  /// Captures the cold state of one negotiated session.
  #[must_use]
  pub fn new(protocol: WireProtocol, facts: impl Into<String>) -> Self {
    Self {
      protocol: Some(protocol),
      facts: facts.into(),
    }
  }
}

impl IdleSessionSpi for OracleIdle {
  fn idle_timeout_ms(&self) -> u64 {
    0
  }

  fn dehydrate_overlay(&mut self) -> Option<DehydratedOverlay> {
    let protocol = self.protocol?;
    // The shared overlay codec refuses a field wider than its `u32` length
    // prefix instead of truncating it, so the facts can never be silently
    // emptied on encode. A refused overlay parks as `IdleOverlayState::None`:
    // the idle pool skips such a slot on deep freeze and wakes it without a
    // rehydrate call, so the session resumes straight from its in-memory slot
    // state and the connection stays hot resident.
    let writer = OverlayWriter::with_capacity(IDLE_OVERLAY_CAP)
      .u8(protocol.as_u8())
      .str(&self.facts)
      .ok()?;
    Some(writer.finish())
  }

  fn rehydrate_overlay(&mut self, payload: &[u8]) -> Result<(), Error> {
    let mut reader = OverlayReader::new(payload);
    let protocol = reader
      .u8()
      .map_err(|_| OracleError::Protocol("truncated oracle idle overlay"))?;
    self.protocol = Some(
      WireProtocol::from_u8(protocol)
        .ok_or(OracleError::Protocol("unknown oracle idle protocol"))?,
    );
    self.facts = reader
      .str()
      .map_err(|_| OracleError::Protocol("oracle idle facts are not UTF-8"))?
      .to_owned();
    if !reader.is_empty() {
      return Err(OracleError::Protocol("oracle idle overlay has trailing bytes").into());
    }
    Ok(())
  }
}

/// Per-core Oracle TNS / PostgreSQL protocol server.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct OracleServer;

impl ProtocolServerSpi for OracleServer {
  type Conn = OracleConn;
  type Idle = OracleIdle;

  async fn handshake(
    &self,
    raw: RawConn,
    abort: AbortToken,
  ) -> Result<HandshakeOutcome<Self::Conn>, Error> {
    abort.check().map_err(|_| Error::Canceled)?;
    let (mut stream, _peer) = match raw {
      RawConn::Tcp(stream, peer) => (stream, peer),
      RawConn::Uds(_) => return Err(OracleError::Uds.into()),
    };
    let prefix = io::read_exact(&mut stream, PREFIX_LEN).await?;
    let protocol = wire::classify(&prefix)?;
    let conn = match protocol {
      WireProtocol::Tns => OracleConn::Tns(TnsSession::accept(stream, prefix).await?),
      WireProtocol::Pg => OracleConn::Pg(PgSession::accept(stream, prefix).await?),
    };
    Ok(HandshakeOutcome::Conn(conn))
  }

  async fn run_active(
    &self,
    conn: Self::Conn,
    abort: AbortToken,
    _idle_park_delay: Duration,
  ) -> RunOutcome<Self::Idle> {
    // The TNS and PG session loops own their transport and only return on
    // driver cancellation, peer logoff or a transport failure, so a clean
    // idle boundary cannot surface here yet; parking wires in when the
    // session loop hands the transport back beside its outcome.
    let res = match conn {
      OracleConn::Tns(session) => session.run(abort).await,
      OracleConn::Pg(session) => session.run(abort).await,
    };
    match res {
      // Driver cancellation and peer logoff both end the transport; the
      // driver releases the identifier either way.
      Ok(()) => RunOutcome::Closed,
      // A transport or framing failure desynchronizes the stream, so the
      // session can neither park nor resume; the close is the failure report
      // to the peer instead of a swallowed error.
      Err(_) => RunOutcome::Closed,
    }
  }

  async fn resume(
    &self,
    idle: ResumedConn<Self::Idle>,
    abort: AbortToken,
  ) -> Result<Self::Conn, Error> {
    abort.check().map_err(|_| Error::Canceled)?;
    let session = idle.session;
    let protocol = session
      .protocol
      .ok_or(OracleError::Protocol("idle session has no protocol"))?;
    match protocol {
      WireProtocol::Tns => Ok(OracleConn::Tns(TnsSession::resume(idle.io, session.facts))),
      WireProtocol::Pg => {
        let (user, database) = split_pg_facts(&session.facts);
        Ok(OracleConn::Pg(PgSession::resume(idle.io, user, database)))
      }
    }
  }

  fn try_inline_idle(
    &self,
    slot: &mut Self::Idle,
    rx_buf: &[u8],
    tx_buf: &mut Vec<u8>,
  ) -> InlineOutcome {
    let handled = match slot.protocol {
      Some(WireProtocol::Tns) => tns::inline_ping(rx_buf, tx_buf),
      Some(WireProtocol::Pg) => pg::inline_ready(rx_buf, tx_buf),
      None => None,
    };
    match handled {
      Some(consumed) => InlineOutcome::Handled { consumed },
      None => InlineOutcome::Unpark,
    }
  }
}

/// Splits the PG idle facts into user and database.
fn split_pg_facts(facts: &str) -> (String, String) {
  match facts.split_once('\0') {
    Some((user, database)) => (user.to_owned(), database.to_owned()),
    None => (facts.to_owned(), facts.to_owned()),
  }
}

/// Network tunables an Oracle core listener starts with.
#[must_use]
pub fn core_cfg() -> CoreCfg {
  CoreCfg::default()
}
