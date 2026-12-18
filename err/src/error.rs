//! Canonical Oracle failure shared by the parser, protocol, PL/SQL, system-view,
//! replication and server crates.

use core::result;
use std::borrow::Cow;

use anydb_base::Error as BaseError;
use anydb_sql_dialect::{DialectDiag, OracleDialect, SqlDialect};
use thiserror::Error;

use crate::{OracleDiag, map_base_error};

/// Failure surfaced to an Oracle client or an internal caller.
#[derive(Debug, Error)]
pub enum Error {
  /// Engine-core failure that has no native Oracle mapping yet.
  #[error(transparent)]
  Base(#[from] BaseError),
  /// Native Oracle diagnostic carrying the `ORA` code and message.
  #[error("{code}: {message}")]
  Native {
    /// `ORA-xxxxx` code returned to the client.
    code: &'static str,
    /// Numeric `ORA` number.
    vendor_errno: u32,
    /// Canonical English message or a runtime override.
    message: Cow<'static, str>,
  },
}

impl Error {
  /// Maps a shared engine error onto the Oracle diagnostic.
  #[must_use]
  pub fn native(err: &BaseError) -> Self {
    Self::from(OracleDialect::map_error(err))
  }

  /// Fully resolved diagnostic carried by this failure.
  #[must_use]
  pub fn diag(&self) -> OracleDiag {
    match self {
      Self::Base(err) => map_base_error(err),
      Self::Native {
        code,
        vendor_errno,
        message,
      } => OracleDiag::from_native(code, *vendor_errno, message.clone()),
    }
  }
}

impl From<DialectDiag> for Error {
  fn from(diag: DialectDiag) -> Self {
    Self::Native {
      code: diag.code,
      vendor_errno: diag.vendor_errno,
      message: Cow::Borrowed(diag.message),
    }
  }
}

/// Converts a resolved diagnostic into the canonical failure.
///
/// [`Error::Native`] stores only the code, number and message, so
/// [`Error::diag`] re-derives SQLSTATE and condition from the catalogue.
impl From<OracleDiag> for Error {
  fn from(diag: OracleDiag) -> Self {
    Self::Native {
      code: diag.code,
      vendor_errno: diag.vendor_errno,
      message: diag.message,
    }
  }
}

/// Result alias carrying [`enum@Error`].
pub type Result<T> = result::Result<T, Error>;
