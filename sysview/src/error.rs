use core::result;

use anydb_oracle_err::Error as OracleError;
use thiserror::Error;

/// Oracle data-dictionary failure.
#[derive(Debug, Error)]
pub enum Error {
  /// Native Oracle diagnostic propagated from a lower layer.
  #[error(transparent)]
  Db(#[from] OracleError),
  /// The name is absent from the synthesized catalogue.
  #[error("unknown Oracle system view: {0}")]
  UnknownView(String),
  /// A `DBA_*` view was read without the DBA privilege.
  #[error("Oracle data dictionary view requires DBA privilege: {0}")]
  DbaRequired(String),
}

/// Result alias carrying [`enum@Error`].
pub type Result<T> = result::Result<T, Error>;
