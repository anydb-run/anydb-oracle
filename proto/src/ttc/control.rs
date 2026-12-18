//! Commit, rollback, ping and logoff calls.

use crate::{
  Error, Result,
  ttc::function::{
    TNS_FUNC_COMMIT, TNS_FUNC_LOGOFF, TNS_FUNC_PING, TNS_FUNC_ROLLBACK, TtcFunction,
    read_function_header, write_function_header,
  },
};

/// Transaction or session control call with no body.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControlRequest {
  /// Commit the current transaction.
  Commit,
  /// Roll the current transaction back.
  Rollback,
  /// Liveness probe.
  Ping,
  /// Close the session.
  Logoff,
}

impl ControlRequest {
  /// TTC opcode of this control call.
  #[inline]
  #[must_use]
  pub const fn function(self) -> TtcFunction {
    match self {
      Self::Commit => TtcFunction::COMMIT,
      Self::Rollback => TtcFunction::ROLLBACK,
      Self::Ping => TtcFunction::PING,
      Self::Logoff => TtcFunction::LOGOFF,
    }
  }

  /// Appends the call to `out`.
  ///
  /// # Errors
  ///
  /// This codec has no failure mode beyond the function header layout.
  pub fn encode_into(&self, out: &mut Vec<u8>) -> Result<()> {
    write_function_header(out, self.function(), 1, 0);
    Ok(())
  }

  /// Decodes one control call and reports the bytes consumed.
  ///
  /// # Errors
  ///
  /// Returns [`Error::BadPacketType`] for another message,
  /// [`Error::BadFunction`] for an unrelated opcode, or
  /// [`Error::BadTtcLength`] when a body is present.
  pub fn decode(buf: &[u8]) -> Result<(Self, usize)> {
    let (function, _seq, _token, head) = read_function_header(buf)?;
    let call = match function.as_u8() {
      TNS_FUNC_COMMIT => Self::Commit,
      TNS_FUNC_ROLLBACK => Self::Rollback,
      TNS_FUNC_PING => Self::Ping,
      TNS_FUNC_LOGOFF => Self::Logoff,
      _ => return Err(Error::BadFunction(function.as_u8())),
    };
    if buf.len() != head {
      return Err(Error::BadTtcLength);
    }
    Ok((call, head))
  }
}

/// Commit or rollback request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TransactionRequest {
  /// `COMMIT` or `ROLLBACK`.
  pub function: TtcFunction,
}

impl TransactionRequest {
  /// Builds a commit or rollback request.
  ///
  /// # Errors
  ///
  /// Returns [`Error::BadFunction`] for any other opcode.
  pub fn new(function: TtcFunction) -> Result<Self> {
    if !function.is_transaction() {
      return Err(Error::BadFunction(function.as_u8()));
    }
    Ok(Self { function })
  }

  /// Commit request.
  #[must_use]
  pub const fn commit() -> Self {
    Self {
      function: TtcFunction::COMMIT,
    }
  }

  /// Rollback request.
  #[must_use]
  pub const fn rollback() -> Self {
    Self {
      function: TtcFunction::ROLLBACK,
    }
  }

  /// Appends the request to `out`.
  ///
  /// # Errors
  ///
  /// This codec has no failure mode beyond the function header layout.
  pub fn encode_into(&self, out: &mut Vec<u8>) -> Result<()> {
    write_function_header(out, self.function, 1, 0);
    Ok(())
  }

  /// Decodes one commit or rollback request.
  ///
  /// # Errors
  ///
  /// Returns [`Error::BadFunction`] for an unrelated opcode or
  /// [`Error::BadTtcLength`] when a body is present.
  pub fn decode(buf: &[u8]) -> Result<(Self, usize)> {
    let (call, consumed) = ControlRequest::decode(buf)?;
    let function = call.function();
    if !function.is_transaction() {
      return Err(Error::BadFunction(function.as_u8()));
    }
    Ok((Self { function }, consumed))
  }
}
