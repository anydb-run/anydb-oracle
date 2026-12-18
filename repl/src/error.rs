use core::result::Result as CoreResult;

use anydb_base::Error as BaseError;
use anydb_cdc::Error as CdcError;
use anydb_oracle_err::Error as OracleError;
use anydb_oracle_proto::Error as ProtoError;
use anydb_store::Error as StoreError;
use thiserror::Error;

/// Oracle replication stream failure.
#[derive(Debug, Error)]
pub enum Error {
  /// Engine-level validation failed.
  #[error(transparent)]
  Base(#[from] BaseError),
  /// Native Oracle diagnostic propagated from a lower layer.
  #[error(transparent)]
  Oracle(#[from] OracleError),
  /// TNS framing rejected an outbound batch.
  #[error(transparent)]
  Proto(#[from] ProtoError),
  /// Shared inbound validation rejected a native batch.
  #[error(transparent)]
  Cdc(#[from] CdcError),
  /// Storage transaction or checkpoint persistence failed.
  #[error(transparent)]
  Store(#[from] StoreError),
  /// A replication record cannot be encoded without losing information.
  #[error("oracle replication protocol error: {0}")]
  Protocol(&'static str),
}

/// Result alias for Oracle replication operations.
pub type Result<T> = CoreResult<T, Error>;

impl From<Error> for BaseError {
  fn from(err: Error) -> Self {
    match err {
      Error::Base(inner) => inner,
      Error::Oracle(_) | Error::Proto(_) | Error::Cdc(_) => {
        Self::Protocol("oracle replication stream rejected")
      }
      Error::Store(inner) => store_error(inner),
      Error::Protocol(msg) => Self::Protocol(msg),
    }
  }
}

/// Maps one storage failure onto the base error space.
fn store_error(err: StoreError) -> BaseError {
  match err {
    StoreError::Kv(inner) => inner.into(),
    StoreError::Base(inner) => inner,
    StoreError::Timeout(kind) => BaseError::Timeout(kind),
    StoreError::Serialization(_) => BaseError::Conflict,
    _ => BaseError::Internal("oracle inbound storage transaction failed"),
  }
}
