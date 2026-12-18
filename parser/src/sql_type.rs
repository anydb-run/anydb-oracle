//! Oracle scalar type spelling to shared [`TypeName`] lowering.

use anydb_base::SqlType;
use anydb_sql_ir::{Error as IrError, Result as IrResult, TypeMod, TypeName};

use crate::{lexer::TokenKind, stmt::Parser};

/// Parses one Oracle type including precision, scale and time-zone suffixes.
///
/// # Errors
///
/// Returns a syntax error for an unknown type word and an invalid literal for
/// a precision or length that does not fit the shared representation.
pub(crate) fn parse_type(parser: &mut Parser<'_>) -> IrResult<TypeName> {
  let token = parser.peek();
  if token.kind != TokenKind::Word {
    return parser.error("expected type name");
  }
  parser.advance();
  let word = token.text.to_ascii_uppercase();
  let (sql_type, name, typmod) = match word.as_str() {
    "NUMBER" | "NUMERIC" | "DECIMAL" => (SqlType::Numeric, "NUMBER", number_mod(parser)?),
    "VARCHAR2" => (SqlType::Varchar, "VARCHAR2", char_mod(parser)?),
    "NVARCHAR2" => (SqlType::Varchar, "NVARCHAR2", char_mod(parser)?),
    "VARCHAR" => (SqlType::Varchar, "VARCHAR", char_mod(parser)?),
    "CHAR" => (SqlType::Char, "CHAR", char_mod(parser)?),
    "NCHAR" => (SqlType::Char, "NCHAR", char_mod(parser)?),
    "CLOB" => (SqlType::Clob, "CLOB", TypeMod::None),
    "NCLOB" => (SqlType::Clob, "NCLOB", TypeMod::None),
    "BLOB" => (SqlType::Blob, "BLOB", TypeMod::None),
    "RAW" => (SqlType::Raw, "RAW", length_mod(parser)?),
    "LONG" => {
      if parser.eat_word("RAW") {
        (SqlType::Raw, "LONG RAW", TypeMod::None)
      } else {
        (SqlType::Text, "LONG", TypeMod::None)
      }
    }
    "DATE" => (SqlType::Date, "DATE", TypeMod::None),
    "TIMESTAMP" => timestamp_type(parser)?,
    "INTERVAL" => interval_type(parser)?,
    "BINARY_FLOAT" => (SqlType::BinaryFloat, "BINARY_FLOAT", TypeMod::None),
    "BINARY_DOUBLE" => (SqlType::BinaryDouble, "BINARY_DOUBLE", TypeMod::None),
    "XMLTYPE" => (SqlType::Xml, "XMLTYPE", TypeMod::None),
    "BOOLEAN" => (SqlType::Bool, "BOOLEAN", TypeMod::None),
    "ROWID" => (SqlType::Text, "ROWID", TypeMod::None),
    "FLOAT" => (SqlType::Numeric, "FLOAT", length_mod(parser)?),
    other => return Err(IrError::Unsupported(format!("Oracle type {other}").into())),
  };
  Ok(TypeName::named(sql_type, name).with_typmod(typmod))
}

/// Parses the optional `(precision[, scale])` of `NUMBER`.
fn number_mod(parser: &mut Parser<'_>) -> IrResult<TypeMod> {
  if !parser.at_symbol("(") {
    return Ok(TypeMod::None);
  }
  parser.expect_symbol("(")?;
  let precision_raw = if parser.eat_symbol("*") {
    38
  } else {
    parser.integer()?
  };
  let mut scale = 0i16;
  if parser.eat_symbol(",") {
    let raw = parser.signed_integer()?;
    scale =
      i16::try_from(raw).map_err(|_| IrError::InvalidLiteral(format!("NUMBER scale {raw}")))?;
  }
  parser.expect_symbol(")")?;
  let precision = u16::try_from(precision_raw)
    .map_err(|_| IrError::InvalidLiteral(format!("NUMBER precision {precision_raw}")))?;
  Ok(TypeMod::PrecisionScale { precision, scale })
}

/// Parses `(length [CHAR|BYTE])`.
fn char_mod(parser: &mut Parser<'_>) -> IrResult<TypeMod> {
  if !parser.at_symbol("(") {
    return Ok(TypeMod::None);
  }
  parser.expect_symbol("(")?;
  let raw = parser.integer()?;
  if !parser.eat_word("CHAR") {
    parser.eat_word("BYTE");
  }
  parser.expect_symbol(")")?;
  let length = u32::try_from(raw).map_err(|_| IrError::InvalidLiteral(format!("length {raw}")))?;
  Ok(TypeMod::Length(length))
}

/// Parses the optional `(length)` modifier.
fn length_mod(parser: &mut Parser<'_>) -> IrResult<TypeMod> {
  if !parser.at_symbol("(") {
    return Ok(TypeMod::None);
  }
  parser.expect_symbol("(")?;
  let raw = parser.integer()?;
  parser.expect_symbol(")")?;
  let length = u32::try_from(raw).map_err(|_| IrError::InvalidLiteral(format!("length {raw}")))?;
  Ok(TypeMod::Length(length))
}

/// Parses `TIMESTAMP [(p)] [WITH [LOCAL] TIME ZONE]`.
fn timestamp_type(parser: &mut Parser<'_>) -> IrResult<(SqlType, &'static str, TypeMod)> {
  let typmod = length_mod(parser)?;
  if !parser.eat_word("WITH") {
    return Ok((SqlType::Timestamp, "TIMESTAMP", typmod));
  }
  let local = parser.eat_word("LOCAL");
  parser.expect_word("TIME")?;
  parser.expect_word("ZONE")?;
  if local {
    Ok((
      SqlType::TimestampTz,
      "TIMESTAMP WITH LOCAL TIME ZONE",
      typmod,
    ))
  } else {
    Ok((SqlType::TimestampTz, "TIMESTAMP WITH TIME ZONE", typmod))
  }
}

/// Parses `INTERVAL YEAR [(p)] TO MONTH` and `INTERVAL DAY [(p)] TO SECOND`.
fn interval_type(parser: &mut Parser<'_>) -> IrResult<(SqlType, &'static str, TypeMod)> {
  if parser.eat_word("YEAR") {
    let typmod = length_mod(parser)?;
    parser.expect_word("TO")?;
    parser.expect_word("MONTH")?;
    return Ok((SqlType::Interval, "INTERVAL YEAR TO MONTH", typmod));
  }
  if parser.eat_word("DAY") {
    let lead = length_mod(parser)?;
    parser.expect_word("TO")?;
    parser.expect_word("SECOND")?;
    let typmod = if parser.at_symbol("(") {
      length_mod(parser)?
    } else {
      lead
    };
    return Ok((SqlType::Interval, "INTERVAL DAY TO SECOND", typmod));
  }
  parser.error("expected YEAR or DAY after INTERVAL")
}
