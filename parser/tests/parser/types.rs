use anydb_base::SqlType;
use anydb_sql_ir::{IrExpr, TypeMod, TypeName};

use super::{item_expr, try_parse};

/// Parses `SELECT CAST(x AS <decl>) FROM DUAL` and returns the target type.
fn cast_type(decl: &str) -> TypeName {
  let sql = format!("SELECT CAST(x AS {decl}) FROM DUAL");
  match &item_expr(&sql) {
    IrExpr::Cast { to, .. } => (**to).clone(),
    other => panic!("expected a cast, got {other:?}"),
  }
}

#[test]
fn oracle_scalar_types_lower_to_shared_types() {
  for (decl, sql_type, typmod) in [
    (
      "NUMBER(10,2)",
      SqlType::Numeric,
      Some(TypeMod::PrecisionScale {
        precision: 10,
        scale: 2,
      }),
    ),
    (
      "NUMBER(5,-2)",
      SqlType::Numeric,
      Some(TypeMod::PrecisionScale {
        precision: 5,
        scale: -2,
      }),
    ),
    ("NUMBER", SqlType::Numeric, None),
    ("VARCHAR2(10)", SqlType::Varchar, Some(TypeMod::Length(10))),
    (
      "VARCHAR2(10 CHAR)",
      SqlType::Varchar,
      Some(TypeMod::Length(10)),
    ),
    ("NVARCHAR2(20)", SqlType::Varchar, Some(TypeMod::Length(20))),
    ("CHAR(3)", SqlType::Char, Some(TypeMod::Length(3))),
    ("NCHAR(4)", SqlType::Char, Some(TypeMod::Length(4))),
    ("CLOB", SqlType::Clob, None),
    ("NCLOB", SqlType::Clob, None),
    ("BLOB", SqlType::Blob, None),
    ("RAW(16)", SqlType::Raw, Some(TypeMod::Length(16))),
    ("LONG", SqlType::Text, None),
    ("DATE", SqlType::Date, None),
    ("TIMESTAMP", SqlType::Timestamp, None),
    ("TIMESTAMP(6)", SqlType::Timestamp, Some(TypeMod::Length(6))),
    ("TIMESTAMP WITH TIME ZONE", SqlType::TimestampTz, None),
    ("TIMESTAMP WITH LOCAL TIME ZONE", SqlType::TimestampTz, None),
    ("INTERVAL YEAR TO MONTH", SqlType::Interval, None),
    ("INTERVAL DAY TO SECOND", SqlType::Interval, None),
    ("BINARY_FLOAT", SqlType::BinaryFloat, None),
    ("BINARY_DOUBLE", SqlType::BinaryDouble, None),
    ("XMLTYPE", SqlType::Xml, None),
    ("BOOLEAN", SqlType::Bool, None),
  ] {
    let parsed = cast_type(decl);
    assert_eq!(parsed.sql_type, sql_type, "{decl}");
    match typmod {
      Some(expected) => assert_eq!(parsed.typmod, expected, "{decl}"),
      None => assert_eq!(parsed.typmod, TypeMod::None, "{decl}"),
    }
  }
}

#[test]
fn oracle_type_names_retain_their_spelling() {
  assert_eq!(
    cast_type("VARCHAR2(10)")
      .name
      .as_ref()
      .map(|name| name.as_str()),
    Some("VARCHAR2")
  );
  assert_eq!(
    cast_type("TIMESTAMP WITH LOCAL TIME ZONE")
      .name
      .as_ref()
      .map(|name| name.as_str()),
    Some("TIMESTAMP WITH LOCAL TIME ZONE")
  );
}

#[test]
fn unknown_type_words_are_rejected() {
  assert!(try_parse("SELECT CAST(x AS GEOGRAPHY) FROM DUAL").is_err());
}
