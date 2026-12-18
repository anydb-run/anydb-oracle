//! Resolved Oracle diagnostics, catalogue binding and shared-error mapping.

use std::borrow::Cow;

use anydb_base::Error as BaseError;
use anydb_sql_dialect::{DialectDiag, OracleDialect, SqlDialect};

use crate::{OraSpec, lookup_ora};

/// SQLSTATE reported when the numeric `ORA` code has no catalogue entry.
const SQLSTATE_GENERAL: &str = "HY000";

/// Fully resolved `ORA-xxxxx` diagnostic carried by a TNS error packet.
///
/// The code, SQLSTATE and condition always come from the static catalogue,
/// while the message is either borrowed from the catalogue entry or owned when
/// a runtime object name or `RAISE_APPLICATION_ERROR` text replaces it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OracleDiag {
  /// `ORA-xxxxx` code returned to the client.
  pub code: &'static str,
  /// Numeric `ORA` number.
  pub vendor_errno: u32,
  /// Five-character SQLSTATE.
  pub sqlstate: &'static str,
  /// Uppercase PL/SQL condition name, empty when Oracle defines none.
  pub condition: &'static str,
  /// Canonical English message or the runtime override.
  pub message: Cow<'static, str>,
}

impl OracleDiag {
  /// Builds the diagnostic carried by one catalogue definition.
  ///
  /// The catalogue message stays borrowed, so a predefined condition never
  /// allocates.
  #[must_use]
  pub const fn from_spec(spec: &'static OraSpec) -> Self {
    Self {
      code: spec.code,
      vendor_errno: spec.ora,
      sqlstate: spec.sqlstate,
      condition: spec.condition,
      message: Cow::Borrowed(spec.message),
    }
  }

  /// Enriches a dialect diagnostic with the catalogue SQLSTATE and condition.
  ///
  /// An `ORA` number the catalogue does not know keeps the dialect wording and
  /// falls back to the general `HY000` SQLSTATE.
  #[must_use]
  pub fn from_dialect(diag: DialectDiag) -> Self {
    let (sqlstate, condition) = catalogue_metadata(diag.vendor_errno);
    Self {
      code: diag.code,
      vendor_errno: diag.vendor_errno,
      sqlstate,
      condition,
      message: Cow::Borrowed(diag.message),
    }
  }

  /// Enriches an already rendered native diagnostic.
  ///
  /// A catalogue message is passed as [`Cow::Borrowed`], while a message that
  /// names a runtime object or a user application error is passed as
  /// [`Cow::Owned`].
  #[must_use]
  pub fn from_native(code: &'static str, vendor_errno: u32, message: Cow<'static, str>) -> Self {
    let (sqlstate, condition) = catalogue_metadata(vendor_errno);
    Self {
      code,
      vendor_errno,
      sqlstate,
      condition,
      message,
    }
  }
}

/// SQLSTATE and condition of one catalogue row, or the general fallback.
fn catalogue_metadata(vendor_errno: u32) -> (&'static str, &'static str) {
  lookup_ora(vendor_errno).map_or((SQLSTATE_GENERAL, ""), |spec| {
    (spec.sqlstate, spec.condition)
  })
}

/// Renders the canonical `ORA-xxxxx` spelling of one numeric code.
#[must_use]
pub fn format_ora_code(ora: u32) -> String {
  format!("ORA-{ora:05}")
}

/// Maps a shared engine failure onto the Oracle dialect diagnostic.
#[must_use]
pub fn map_base_error(err: &BaseError) -> OracleDiag {
  OracleDiag::from_dialect(OracleDialect::map_error(err))
}
