//! `PRAGMA EXCEPTION_INIT` SQLCODE validation.

use anydb_oracle_err::{
  ANSI_NO_DATA_FOUND, PRAGMA_EXCLUDED_SQLCODE, PRAGMA_MIN_SQLCODE, validate_pragma_exception_init,
};

#[test]
fn accepts_ansi_no_data_found_and_negative_code() {
  for sqlcode in [
    ANSI_NO_DATA_FOUND,
    -1,
    -1402,
    -20_000,
    -999_999,
    PRAGMA_MIN_SQLCODE,
  ] {
    assert!(validate_pragma_exception_init(sqlcode), "{sqlcode}");
  }
}

#[test]
fn rejects_zero_positive_excluded_and_out_of_range_code() {
  for sqlcode in [0, 1, 99, 101, PRAGMA_EXCLUDED_SQLCODE, -1_000_001, i32::MIN] {
    assert!(!validate_pragma_exception_init(sqlcode), "{sqlcode}");
  }
}
