//! TTC function opcodes and the shared function message header.

use crate::{Error, TNS_MSG_TYPE_FUNCTION};

/// Execute an already-parsed statement again.
pub const TNS_FUNC_REEXECUTE: u8 = 4;
/// Fetch rows from an open cursor.
pub const TNS_FUNC_FETCH: u8 = 5;
/// Close the session.
pub const TNS_FUNC_LOGOFF: u8 = 9;
/// Commit the current transaction.
pub const TNS_FUNC_COMMIT: u8 = 14;
/// Roll the current transaction back.
pub const TNS_FUNC_ROLLBACK: u8 = 15;
/// Re-execute and fetch in one call.
pub const TNS_FUNC_REEXECUTE_AND_FETCH: u8 = 78;
/// Parse, bind, execute and define a statement.
pub const TNS_FUNC_EXECUTE: u8 = 94;
/// Large object operation.
pub const TNS_FUNC_LOB_OP: u8 = 96;
/// Close cached cursors.
pub const TNS_FUNC_CLOSE_CURSORS: u8 = 105;
/// Authentication phase two.
pub const TNS_FUNC_AUTH_PHASE_TWO: u8 = 115;
/// Authentication phase one.
pub const TNS_FUNC_AUTH_PHASE_ONE: u8 = 118;
/// Liveness probe.
pub const TNS_FUNC_PING: u8 = 147;
/// Change session state.
pub const TNS_FUNC_ALTER_SESSION: u8 = 204;

/// Field version that introduces the per-message token number.
pub const TNS_CCAP_FIELD_VERSION_23_1_EXT_1: u8 = 18;
/// Field version AnyDB advertises in the compile capabilities.
pub const TNS_CCAP_FIELD_VERSION_MAX: u8 = 24;

/// TTC function opcode carried by a function message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TtcFunction(pub u8);

impl TtcFunction {
  /// Execute an already-parsed statement again.
  pub const REEXECUTE: Self = Self(TNS_FUNC_REEXECUTE);
  /// Fetch rows.
  pub const FETCH: Self = Self(TNS_FUNC_FETCH);
  /// Close the session.
  pub const LOGOFF: Self = Self(TNS_FUNC_LOGOFF);
  /// Commit.
  pub const COMMIT: Self = Self(TNS_FUNC_COMMIT);
  /// Rollback.
  pub const ROLLBACK: Self = Self(TNS_FUNC_ROLLBACK);
  /// Re-execute and fetch.
  pub const REEXECUTE_AND_FETCH: Self = Self(TNS_FUNC_REEXECUTE_AND_FETCH);
  /// Full execute.
  pub const EXECUTE: Self = Self(TNS_FUNC_EXECUTE);
  /// Large object operation.
  pub const LOB_OP: Self = Self(TNS_FUNC_LOB_OP);
  /// Close cached cursors.
  pub const CLOSE_CURSORS: Self = Self(TNS_FUNC_CLOSE_CURSORS);
  /// Authentication phase two.
  pub const AUTH_PHASE_TWO: Self = Self(TNS_FUNC_AUTH_PHASE_TWO);
  /// Authentication phase one.
  pub const AUTH_PHASE_ONE: Self = Self(TNS_FUNC_AUTH_PHASE_ONE);
  /// Ping.
  pub const PING: Self = Self(TNS_FUNC_PING);
  /// Alter session.
  pub const ALTER_SESSION: Self = Self(TNS_FUNC_ALTER_SESSION);

  /// Wire opcode.
  #[inline]
  #[must_use]
  pub const fn as_u8(self) -> u8 {
    self.0
  }

  /// Decodes any opcode byte.
  #[inline]
  #[must_use]
  pub const fn from_u8(raw: u8) -> Self {
    Self(raw)
  }

  /// Whether this opcode commits or rolls back.
  #[inline]
  #[must_use]
  pub const fn is_transaction(self) -> bool {
    self.0 == TNS_FUNC_COMMIT || self.0 == TNS_FUNC_ROLLBACK
  }

  /// Whether this opcode authenticates a session.
  #[inline]
  #[must_use]
  pub const fn is_auth(self) -> bool {
    self.0 == TNS_FUNC_AUTH_PHASE_ONE || self.0 == TNS_FUNC_AUTH_PHASE_TWO
  }

  /// Whether this opcode executes or fetches statements.
  #[inline]
  #[must_use]
  pub const fn is_execute(self) -> bool {
    self.0 == TNS_FUNC_EXECUTE
      || self.0 == TNS_FUNC_REEXECUTE
      || self.0 == TNS_FUNC_REEXECUTE_AND_FETCH
      || self.0 == TNS_FUNC_FETCH
  }
}

/// Appends the common function message header.
///
/// Every function call starts with the message type byte, the function opcode,
/// a one-byte sequence number and, from field version 23.1 ext 1 onwards, the
/// eight-byte token number.
pub fn write_function_header(
  out: &mut Vec<u8>,
  function: TtcFunction,
  seq_num: u8,
  token_num: u64,
) {
  out.push(TNS_MSG_TYPE_FUNCTION);
  out.push(function.as_u8());
  out.push(seq_num);
  out.extend_from_slice(&token_num.to_be_bytes());
}

/// Reads the common function message header.
///
/// # Errors
///
/// Returns [`crate::Error::BadPacketType`] when the message type is not a
/// function and a truncation failure when the header is incomplete.
pub fn read_function_header(buf: &[u8]) -> crate::Result<(TtcFunction, u8, u64, usize)> {
  let kind = *buf.first().ok_or(Error::NeedBytes { need: 1, got: 0 })?;
  if kind != TNS_MSG_TYPE_FUNCTION {
    return Err(Error::BadPacketType(kind));
  }
  let raw = buf.get(1..11).ok_or(Error::NeedBytes {
    need: 11,
    got: buf.len(),
  })?;
  let function = TtcFunction(raw[0]);
  let seq_num = raw[1];
  let token_num = u64::from_be_bytes([
    raw[2], raw[3], raw[4], raw[5], raw[6], raw[7], raw[8], raw[9],
  ]);
  Ok((function, seq_num, token_num, 11))
}
