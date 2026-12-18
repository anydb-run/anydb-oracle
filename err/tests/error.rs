use anydb_base::Error as BaseError;
use anydb_oracle_err::Error;

#[test]
fn undefined_table_uses_the_native_oracle_diagnostic() {
  let err = Error::native(&BaseError::UndefinedTable("T"));
  match err {
    Error::Native {
      code,
      vendor_errno,
      message,
    } => {
      assert_eq!(code, "ORA-00942");
      assert_eq!(vendor_errno, 942);
      assert_eq!(message.as_ref(), "table or view does not exist");
    }
    Error::Base(_) => panic!("expected a native Oracle diagnostic"),
  }
}

#[test]
fn unmapped_engine_error_stays_transparent() {
  let err = Error::from(BaseError::Conflict);
  assert!(matches!(err, Error::Base(BaseError::Conflict)));
  assert_eq!(err.to_string(), "transaction conflict");
  assert_eq!(err.diag().code, "ORA-08177");
}

#[test]
fn native_error_renders_code_and_message() {
  let err = Error::Native {
    code: "ORA-00933",
    vendor_errno: 933,
    message: "SQL command not properly ended".into(),
  };
  assert_eq!(err.to_string(), "ORA-00933: SQL command not properly ended");
  assert_eq!(err.diag().vendor_errno, 933);
}

#[test]
fn owned_native_message_renders_and_resolves() {
  let err = Error::Native {
    code: "ORA-00904",
    vendor_errno: 904,
    message: format!("{}: invalid identifier", "EMP.NOPE").into(),
  };
  assert_eq!(err.to_string(), "ORA-00904: EMP.NOPE: invalid identifier");
  let diag = err.diag();
  assert_eq!(diag.vendor_errno, 904);
  assert_eq!(diag.condition, "");
  assert_eq!(diag.message, "EMP.NOPE: invalid identifier");
}
