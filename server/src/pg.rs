//! PostgreSQL v3 compatibility session served on the Oracle listener.
//!
//! The startup packet is decoded by [`anydb_pg_proto`], the accepted session
//! answers the standard startup burst and then serves simple queries that have
//! a protocol-level answer. Statements that need the shared executor are
//! rejected with `0A000` so the client receives a diagnostic instead of a
//! silent close.

use std::borrow::Cow;

use anydb_base::SqlType;
use anydb_pg_proto::{
  AuthKind, BeMessage, ErrorResponse, FeMessage, FeStartupPacket, FieldDescription, FormatCode,
  Severity, SqlState, TransactionStatus,
};
use hio::tcp::TcpStream;
use hio_sync::AbortToken;

use crate::{error::Error, io};

/// Fixed length of one frontend frame header.
const FE_HEADER_LEN: usize = 5;

/// Startup parameters announced after authentication.
const PARAM_LI: [(&str, &str); 8] = anydb_pg_proto::PG19_PARAMETER_STATUS;

/// Negotiated PostgreSQL compatibility session.
pub struct PgSession {
  /// Transport below the v3 frames.
  stream: TcpStream,
  /// User from the startup packet.
  user: String,
  /// Database from the startup packet.
  database: String,
}

impl PgSession {
  /// Completes the v3 startup exchange and returns the session.
  ///
  /// # Errors
  ///
  /// Returns a protocol error for a malformed or unsupported startup packet, or
  /// the transport failure that interrupted a reply.
  pub async fn accept(mut stream: TcpStream, mut prefix: Vec<u8>) -> Result<Self, Error> {
    loop {
      let total = u32::from_be_bytes([prefix[0], prefix[1], prefix[2], prefix[3]]) as usize;
      if total < 8 {
        return Err(Error::Protocol("PostgreSQL startup length is invalid"));
      }
      if total > prefix.len() {
        let rest = io::read_exact(&mut stream, total - prefix.len()).await?;
        prefix.extend_from_slice(&rest);
      }
      let packet = FeStartupPacket::parse_one(&prefix[..total])
        .map_err(|_| Error::Protocol("malformed PostgreSQL startup packet"))?;
      let param = match packet {
        FeStartupPacket::SslRequest { .. } | FeStartupPacket::GssEncRequest => {
          io::write_all(&mut stream, b"N".to_vec()).await?;
          prefix = io::read_exact(&mut stream, 8).await?;
          continue;
        }
        FeStartupPacket::StartupMessage { param, .. } => param,
        _ => return Err(Error::Protocol("unsupported PostgreSQL startup packet")),
      };
      let user = param.user().unwrap_or("").to_owned();
      let database = param.database().unwrap_or(&user).to_owned();
      let mut out = Vec::new();
      send(&mut out, &BeMessage::AuthenticationOk)?;
      for (name, value) in PARAM_LI {
        send(&mut out, &BeMessage::ParameterStatus { name, value })?;
      }
      send(&mut out, &BeMessage::backend_key_data_v3(0, 0))?;
      send(
        &mut out,
        &BeMessage::ReadyForQuery {
          status: TransactionStatus::Idle,
        },
      )?;
      io::write_all(&mut stream, out).await?;
      return Ok(Self {
        stream,
        user,
        database,
      });
    }
  }

  /// Reattaches a dehydrated session that already completed the startup.
  pub fn resume(stream: TcpStream, user: String, database: String) -> Self {
    Self {
      stream,
      user,
      database,
    }
  }

  /// User from the startup packet.
  pub fn user(&self) -> &str {
    &self.user
  }

  /// Database from the startup packet.
  pub fn database(&self) -> &str {
    &self.database
  }

  /// Serves frontend frames until the client terminates.
  ///
  /// # Errors
  ///
  /// Returns the transport or framing failure that ended the session.
  pub async fn run(mut self, abort: AbortToken) -> Result<(), Error> {
    loop {
      if abort.is_aborted() {
        return Ok(());
      }
      let head = io::read_exact(&mut self.stream, FE_HEADER_LEN).await?;
      let tag = head[0];
      let len = u32::from_be_bytes([head[1], head[2], head[3], head[4]]) as usize;
      if len < 4 {
        return Err(Error::Protocol("PostgreSQL frame length is invalid"));
      }
      let body = io::read_exact(&mut self.stream, len - 4).await?;
      let mut out = Vec::new();
      match FeMessage::parse_body(tag, &body, AuthKind::Password)
        .map_err(|_| Error::Protocol("malformed PostgreSQL frontend frame"))?
      {
        FeMessage::Terminate => return Ok(()),
        FeMessage::Query { query } => self.answer_query(query, &mut out)?,
        FeMessage::Sync | FeMessage::Flush => {
          send(
            &mut out,
            &BeMessage::ReadyForQuery {
              status: TransactionStatus::Idle,
            },
          )?;
        }
        FeMessage::Parse(_)
        | FeMessage::Bind(_)
        | FeMessage::Describe(_)
        | FeMessage::Execute(_)
        | FeMessage::Close(_) => {
          send(
            &mut out,
            &BeMessage::ErrorResponse(Box::new(ErrorResponse {
              severity: Severity::Error,
              sqlstate: SqlState::FEATURE_NOT_SUPPORTED,
              message: "extended query protocol is not available on the Oracle compatibility listener",
              detail: None,
              hint: None,
              position: None,
              internal_position: None,
              internal_query: None,
              where_ctx: None,
              schema: None,
              table: None,
              column: None,
              data_type: None,
              constraint: None,
              file: None,
              line: None,
              routine: None,
            })),
          )?;
          send(
            &mut out,
            &BeMessage::ReadyForQuery {
              status: TransactionStatus::Idle,
            },
          )?;
        }
        _ => {
          send(
            &mut out,
            &BeMessage::ReadyForQuery {
              status: TransactionStatus::Idle,
            },
          )?;
        }
      }
      io::write_all(&mut self.stream, out).await?;
    }
  }

  /// Answers one simple query fragment.
  fn answer_query(&mut self, query: &str, out: &mut Vec<u8>) -> Result<(), Error> {
    let trimmed = query.trim().trim_end_matches(';').trim();
    if trimmed.is_empty() {
      send(out, &BeMessage::EmptyQueryResponse)?;
      send(
        out,
        &BeMessage::ReadyForQuery {
          status: TransactionStatus::Idle,
        },
      )?;
      return Ok(());
    }
    let upper = trimmed.to_ascii_uppercase();
    if upper == "SELECT 1" || upper == "SELECT 1 AS ONE" {
      send(
        out,
        &BeMessage::RowDescription(Cow::Owned(vec![FieldDescription {
          name: "?column?",
          table_oid: anydb_base::Oid(0),
          column_attnum: 0,
          type_oid: anydb_pg_proto::type_oid(SqlType::Int4),
          type_len: 4,
          type_mod: -1,
          format: FormatCode::Text,
        }])),
      )?;
      let row = Cow::Owned(vec![Some(b"1" as &[u8])]);
      send(out, &BeMessage::DataRow(row))?;
      send(out, &BeMessage::CommandComplete { tag: "SELECT 1" })?;
      return Ok(());
    }
    send(
      out,
      &BeMessage::ErrorResponse(Box::new(ErrorResponse {
        severity: Severity::Error,
        sqlstate: SqlState::FEATURE_NOT_SUPPORTED,
        message: "statement execution is not available on the Oracle compatibility listener",
        detail: None,
        hint: None,
        position: None,
        internal_position: None,
        internal_query: None,
        where_ctx: None,
        schema: None,
        table: None,
        column: None,
        data_type: None,
        constraint: None,
        file: None,
        line: None,
        routine: None,
      })),
    )?;
    send(
      out,
      &BeMessage::ReadyForQuery {
        status: TransactionStatus::Idle,
      },
    )?;
    Ok(())
  }
}

/// Encodes one backend message into `out`.
fn send(out: &mut Vec<u8>, message: &BeMessage<'_>) -> Result<(), Error> {
  message
    .encode(out)
    .map_err(|_| Error::Protocol("failed to encode PostgreSQL backend message"))
}

/// Answers a parked simple query without unparking the session.
///
/// Returns the consumed byte count and appends `ReadyForQuery` to `tx_buf`.
pub fn inline_ready(rx_buf: &[u8], tx_buf: &mut Vec<u8>) -> Option<usize> {
  let len = u32::from_be_bytes([
    *rx_buf.get(1)?,
    *rx_buf.get(2)?,
    *rx_buf.get(3)?,
    *rx_buf.get(4)?,
  ]) as usize;
  let total = len.checked_add(1)?;
  if rx_buf.len() < total {
    return None;
  }
  let tag = rx_buf[0];
  if tag != b'S' && tag != b'H' {
    return None;
  }
  let message = BeMessage::ReadyForQuery {
    status: TransactionStatus::Idle,
  };
  message.encode(tx_buf).ok()?;
  Some(total)
}
