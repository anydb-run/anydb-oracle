use core::result::Result as CoreResult;

use anydb_base::Error as BaseError;
use anydb_oracle_err::Error as OracleError;
use thiserror::Error;

/// Oracle server wiring failure.
#[derive(Debug, Error)]
pub enum Error {
  /// Engine-level validation failed.
  #[error(transparent)]
  Base(#[from] BaseError),
  /// Native Oracle diagnostic propagated from a lower layer.
  #[error(transparent)]
  Oracle(#[from] OracleError),
  /// The listener received a login for another engine.
  #[error("oracle listener received a foreign engine login")]
  ForeignEngine,
  /// The transport is not served by the Oracle listener yet.
  #[error("oracle UDS transport lands with the session wave")]
  Uds,
  /// Idle resumption is not wired before the session wave.
  #[error("oracle idle resumption lands with the session wave")]
  Resume,
  /// The peer violated the negotiated wire protocol.
  #[error("oracle protocol error: {0}")]
  Protocol(&'static str),
}

impl From<Error> for BaseError {
  fn from(err: Error) -> Self {
    match err {
      Error::Base(err) => err,
      Error::Oracle(err) => match err {
        OracleError::Base(err) => err,
        // `anydb_base::Error` carries only static text; the runtime message
        // stays available through `Error::Display` and the Oracle diagnostic.
        OracleError::Native { code, .. } => Self::Protocol(code),
      },
      Error::ForeignEngine => Self::Protocol("oracle listener received a foreign engine login"),
      Error::Uds => Self::Unsupported("oracle UDS transport lands with the session wave"),
      Error::Resume => Self::Unsupported("oracle idle resumption lands with the session wave"),
      Error::Protocol(message) => Self::Protocol(message),
    }
  }
}

/// Result alias for Oracle server operations.
pub type Result<T> = CoreResult<T, Error>;
