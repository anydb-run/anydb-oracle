//! Shared-error mapping, diagnostic rendering and catalogue binding.

use std::{borrow::Cow, io, ptr};

use anydb_base::{Error as BaseError, TimeoutKind};
use anydb_oracle_err::{Error, OracleDiag, format_ora_code, lookup_ora, map_base_error};

#[test]
fn base_error_maps_to_native_oracle_diagnostic() {
  let case_li = [
    (BaseError::UndefinedTable("T"), 942, "ORA-00942", "42000"),
    (BaseError::DuplicateTable("T"), 955, "ORA-00955", "42000"),
    (BaseError::DivisionByZero, 1476, "ORA-01476", "22012"),
    (BaseError::Conflict, 8177, "ORA-08177", "40001"),
    (BaseError::Auth, 1017, "ORA-01017", "72000"),
    (BaseError::Deadlock, 60, "ORA-00060", "40001"),
    (BaseError::FailedTxn, 2091, "ORA-02091", "40000"),
    (BaseError::ActiveTxn, 1453, "ORA-01453", "25000"),
    (BaseError::Unsupported("x"), 3001, "ORA-03001", "0A000"),
    (
      BaseError::Timeout(TimeoutKind::Statement),
      1013,
      "ORA-01013",
      "57014",
    ),
    (
      BaseError::Timeout(TimeoutKind::Lock),
      54,
      "ORA-00054",
      "42000",
    ),
    (
      BaseError::Timeout(TimeoutKind::IdleSession),
      2396,
      "ORA-02396",
      "08000",
    ),
    (
      BaseError::Io(io::Error::other("x")),
      3113,
      "ORA-03113",
      "08006",
    ),
  ];
  for (err, ora, code, sqlstate) in case_li {
    let diag = map_base_error(&err);
    assert_eq!(diag.vendor_errno, ora, "{code}");
    assert_eq!(diag.code, code);
    assert_eq!(diag.sqlstate, sqlstate);
    assert_eq!(diag.code, format_ora_code(ora));
    let Some(spec) = lookup_ora(ora) else {
      panic!("missing {code}");
    };
    assert_eq!(diag.condition, spec.condition, "{code}");
  }
}

#[test]
fn native_error_carries_catalogue_metadata() {
  let err = Error::from(OracleDiag {
    code: "ORA-01403",
    vendor_errno: 1403,
    sqlstate: "02000",
    condition: "NO_DATA_FOUND",
    message: "no data found".into(),
  });
  assert_eq!(err.to_string(), "ORA-01403: no data found");
  let diag = err.diag();
  assert_eq!(diag.vendor_errno, 1403);
  assert_eq!(diag.sqlstate, "02000");
  assert_eq!(diag.condition, "NO_DATA_FOUND");
  assert_eq!(diag.message.as_ref(), "no data found");
}

#[test]
fn catalogue_message_stays_borrowed() {
  let Some(spec) = lookup_ora(1403) else {
    panic!("missing ORA-01403");
  };
  let diag = OracleDiag::from_spec(spec);
  assert_eq!(diag.code, "ORA-01403");
  assert_eq!(diag.vendor_errno, 1403);
  assert_eq!(diag.sqlstate, "02000");
  assert_eq!(diag.condition, "NO_DATA_FOUND");
  let Cow::Borrowed(message) = &diag.message else {
    panic!("catalogue message must stay borrowed");
  };
  assert!(ptr::eq(message.as_ptr(), spec.message.as_ptr()));
}

#[test]
fn user_application_error_can_override_the_message() {
  let Some(spec) = lookup_ora(20000) else {
    panic!("missing ORA-20000");
  };
  let message = format!("insufficient balance for {}", "alice");
  let diag = OracleDiag::from_native(spec.code, spec.ora, Cow::Owned(message.clone()));
  assert!(matches!(diag.message, Cow::Owned(_)));
  assert_eq!(diag.message.as_ref(), message);
  assert_eq!(diag.sqlstate, "HY000");
  let err = Error::from(diag);
  assert_eq!(err.to_string(), "ORA-20000: insufficient balance for alice");
  assert_eq!(err.diag().condition, "");
}

#[test]
fn ora_code_formatting_is_five_digit_padded() {
  assert_eq!(format_ora_code(1), "ORA-00001");
  assert_eq!(format_ora_code(942), "ORA-00942");
  assert_eq!(format_ora_code(12592), "ORA-12592");
  assert_eq!(format_ora_code(20000), "ORA-20000");
}

#[test]
fn unmapped_native_code_uses_the_general_sqlstate() {
  let diag = OracleDiag::from_native("ORA-99999", 99_999, Cow::Borrowed("custom"));
  assert_eq!(diag.sqlstate, "HY000");
  assert_eq!(diag.condition, "");
  assert_eq!(diag.message, "custom");
}
