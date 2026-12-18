//! r4g2 regression: idle overlay contract over the shared `anydb_net` codec.
//!
//! The idle overlay rides the shared `u32`-length writer, so a corrupt or
//! oversized field is refused instead of silently emptied, every malformed
//! payload is rejected on rehydration, and the driver outcome of an ended
//! session stays explicit.

use core::time::Duration;

use anydb_engine_spi::{IdleSessionSpi, IdleTls, ProtocolServerSpi, ResumedConn, RunOutcome};
use anydb_oracle_server::{OracleConn, OracleIdle, OracleServer, WireProtocol};
use hio::tcp;
use hio_sync::AbortSource;

/// One negotiated TNS idle state with service-name facts.
fn tns_idle() -> OracleIdle {
  OracleIdle::new(WireProtocol::Tns, "svc/pdb")
}

#[test]
fn idle_overlay_round_trips_protocol_and_facts() {
  let mut idle = tns_idle();
  let overlay = idle.dehydrate_overlay().expect("overlay");
  let mut restored = OracleIdle::default();
  restored
    .rehydrate_overlay(&overlay.payload)
    .expect("rehydrate");
  assert_eq!(restored, idle);
}

#[test]
fn idle_overlay_rejects_unknown_protocol() {
  let mut idle = OracleIdle::default();
  assert!(idle.rehydrate_overlay(&[9, 0, 0, 0, 0]).is_err());
}

#[test]
fn idle_overlay_rejects_a_facts_prefix_beyond_the_payload() {
  let mut idle = OracleIdle::default();
  // Protocol byte plus a `u32` prefix claiming more than the payload holds;
  // the old codec answered this by truncation, the shared one refuses.
  assert!(idle.rehydrate_overlay(&[1, 0, 0, 0, 9, 0]).is_err());
}

#[test]
fn idle_overlay_rejects_a_cut_payload() {
  let mut idle = tns_idle();
  let overlay = idle.dehydrate_overlay().expect("overlay");
  let cut = &overlay.payload[..overlay.payload.len() - 1];
  let mut restored = OracleIdle::default();
  assert!(restored.rehydrate_overlay(cut).is_err());
}

#[test]
fn idle_overlay_rejects_non_utf8_facts() {
  let mut idle = OracleIdle::default();
  assert!(
    idle
      .rehydrate_overlay(&[2, 0, 0, 0, 2, 0xFF, 0xFE])
      .is_err()
  );
}

#[test]
fn idle_overlay_rejects_trailing_bytes() {
  let mut idle = tns_idle();
  let overlay = idle.dehydrate_overlay().expect("overlay");
  let mut payload = overlay.payload.into_vec();
  payload.push(0);
  let mut restored = OracleIdle::default();
  assert!(restored.rehydrate_overlay(&payload).is_err());
}

#[test]
fn idle_overlay_without_protocol_is_not_offered() {
  let mut idle = OracleIdle::default();
  assert!(idle.dehydrate_overlay().is_none());
}

/// Builds one plain transport pair and resumes `idle` through the public
/// server contract; the peer half stays with the caller.
async fn resume_pair(idle: OracleIdle) -> (OracleConn, tcp::TcpStream) {
  let listener = tcp::listen("127.0.0.1:0").expect("listener");
  let addr = listener.local_addr().expect("addr");
  let stream = tcp::connect(addr).await.expect("stream");
  let (peer, _) = listener.accept().await.expect("peer");
  let source = AbortSource::new();
  let resumed = ResumedConn {
    id: 1,
    io: stream,
    tls: IdleTls::Plain,
    abort: source.token(),
    rx_prefix: Vec::new(),
    session: idle,
  };
  let conn = OracleServer
    .resume(resumed, source.token())
    .await
    .expect("resume");
  (conn, peer)
}

#[hio::test]
async fn pg_idle_facts_split_user_and_database() {
  let (OracleConn::Pg(session), _) =
    resume_pair(OracleIdle::new(WireProtocol::Pg, "scott\0orcl")).await
  else {
    panic!("a pg idle state must resume as a pg session");
  };
  assert_eq!(session.user(), "scott");
  assert_eq!(session.database(), "orcl");

  let (OracleConn::Pg(session), _) = resume_pair(OracleIdle::new(WireProtocol::Pg, "scott")).await
  else {
    panic!("a pg idle state must resume as a pg session");
  };
  assert_eq!(session.user(), "scott");
  assert_eq!(session.database(), "scott");
}

#[hio::test]
async fn tns_idle_facts_restore_the_service_name() {
  let (OracleConn::Tns(session), _) = resume_pair(tns_idle()).await else {
    panic!("a tns idle state must resume as a tns session");
  };
  assert_eq!(session.service(), "svc/pdb");
}

#[hio::test]
async fn run_active_closes_when_the_driver_drains() {
  let (conn, _peer) = resume_pair(OracleIdle::new(WireProtocol::Pg, "scott")).await;
  let source = AbortSource::new();
  source.abort();
  let outcome = OracleServer
    .run_active(conn, source.token(), Duration::ZERO)
    .await;
  assert!(matches!(outcome, RunOutcome::Closed));
}

#[hio::test]
async fn run_active_closes_on_a_broken_transport() {
  let (conn, peer) = resume_pair(OracleIdle::new(WireProtocol::Pg, "scott")).await;
  // The peer close ends the session read with a transport failure, and the
  // outcome must close the session instead of reporting a fabricated park.
  drop(peer);
  let outcome = OracleServer
    .run_active(conn, AbortSource::new().token(), Duration::ZERO)
    .await;
  assert!(matches!(outcome, RunOutcome::Closed));
}
