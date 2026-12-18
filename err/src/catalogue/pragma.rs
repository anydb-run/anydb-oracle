//! `PRAGMA EXCEPTION_INIT` bounds parsed from IvorySQL `pl_exception_type.c`.

/// SQLCODE reserved for the ANSI `NO_DATA_FOUND` condition.
pub const ANSI_NO_DATA_FOUND: i32 = 100;

/// Oracle-specific `NO_DATA_FOUND` SQLCODE that PRAGMA EXCEPTION_INIT rejects.
pub const PRAGMA_EXCLUDED_SQLCODE: i32 = -1403;

/// Lowest SQLCODE accepted by PRAGMA EXCEPTION_INIT.
pub const PRAGMA_MIN_SQLCODE: i32 = -1000000;

/// Validates one `PRAGMA EXCEPTION_INIT` SQLCODE exactly like IvorySQL 6.
#[must_use]
pub const fn validate_pragma_exception_init(sqlcode: i32) -> bool {
  if sqlcode == 0 || sqlcode == PRAGMA_EXCLUDED_SQLCODE {
    return false;
  }
  if sqlcode > 0 {
    return sqlcode == ANSI_NO_DATA_FOUND;
  }
  sqlcode >= PRAGMA_MIN_SQLCODE
}
