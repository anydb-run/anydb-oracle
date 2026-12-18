//! Scalar conversions shared by the Oracle built-in packages.
//!
//! PL/SQL values reach a package as [`OwnedDatum`] arguments. The helpers in
//! this module reject a wrong type with the same `ORA-06502` numeric
//! conversion error an Oracle session would report, and they never allocate
//! beyond the caller's input.

use anydb_base::{OwnedDatum, SqlArray, SqlType};

use crate::{Error, Result};

/// Numeric conversion failure shared by every package.
pub(crate) const ORA_NUMERIC: u32 = 6_502;

/// Builds the standard numeric or value conversion error.
pub(crate) fn conversion(message: &'static str) -> Error {
  Error::builtin(ORA_NUMERIC, message)
}

/// Builds a text datum.
pub(crate) fn text(value: impl Into<String>) -> OwnedDatum {
  OwnedDatum::Text(value.into().into())
}

/// Builds a byte-string datum.
pub(crate) fn raw_datum(value: Vec<u8>) -> OwnedDatum {
  OwnedDatum::Bytea(value.into())
}

/// Returns the first argument, or `NULL` when the caller omitted it.
pub(crate) fn arg(arg_li: &[OwnedDatum], index: usize) -> &OwnedDatum {
  arg_li.get(index).unwrap_or(&OwnedDatum::Null)
}

/// Reads one argument as a signed 64-bit integer.
pub(crate) fn int_arg(arg_li: &[OwnedDatum], index: usize) -> Result<i64> {
  as_i64(arg(arg_li, index))
}

/// Reads one argument as a signed 64-bit integer with a default.
pub(crate) fn int_arg_or(arg_li: &[OwnedDatum], index: usize, fallback: i64) -> Result<i64> {
  match arg(arg_li, index) {
    OwnedDatum::Null => Ok(fallback),
    value => as_i64(value),
  }
}

/// Reads one argument as text.
pub(crate) fn text_arg(arg_li: &[OwnedDatum], index: usize) -> Result<&str> {
  as_text(arg(arg_li, index))
}

/// Converts any scalar argument to text, as Oracle's implicit conversion does.
pub(crate) fn any_text(value: &OwnedDatum) -> Result<String> {
  let rendered = match value {
    OwnedDatum::Null => String::new(),
    OwnedDatum::Text(inner) => inner.as_str().to_owned(),
    OwnedDatum::Bytea(inner) => String::from_utf8_lossy(inner.as_slice()).into_owned(),
    OwnedDatum::Bool(inner) => inner.to_string(),
    OwnedDatum::Int1(inner) => inner.to_string(),
    OwnedDatum::Int2(inner) => inner.to_string(),
    OwnedDatum::Int4(inner) => inner.to_string(),
    OwnedDatum::Int8(inner) => inner.to_string(),
    OwnedDatum::Int128(inner) => inner.to_string(),
    OwnedDatum::Uint1(inner) => inner.to_string(),
    OwnedDatum::Uint2(inner) => inner.to_string(),
    OwnedDatum::Uint4(inner) => inner.to_string(),
    OwnedDatum::Uint8(inner) => inner.to_string(),
    OwnedDatum::Uint128(inner) => inner.to_string(),
    OwnedDatum::Float4(inner) => inner.to_string(),
    OwnedDatum::Float8(inner) => inner.to_string(),
    OwnedDatum::Oid(inner) => inner.to_string(),
    OwnedDatum::Date(inner) => inner.to_string(),
    OwnedDatum::Time(inner) => inner.to_string(),
    _ => return Err(conversion("value cannot be rendered as text")),
  };
  Ok(rendered)
}

/// Converts a datum to a signed 64-bit integer.
pub(crate) fn as_i64(value: &OwnedDatum) -> Result<i64> {
  match value {
    OwnedDatum::Int1(inner) => Ok(i64::from(*inner)),
    OwnedDatum::Int2(inner) => Ok(i64::from(*inner)),
    OwnedDatum::Int4(inner) => Ok(i64::from(*inner)),
    OwnedDatum::Int8(inner) => Ok(*inner),
    OwnedDatum::Int128(inner) => {
      i64::try_from(inner.get()).map_err(|_| conversion("number overflow"))
    }
    OwnedDatum::Uint1(inner) => Ok(i64::from(*inner)),
    OwnedDatum::Uint2(inner) => Ok(i64::from(*inner)),
    OwnedDatum::Uint4(inner) => Ok(i64::from(*inner)),
    OwnedDatum::Uint8(inner) => i64::try_from(*inner).map_err(|_| conversion("number overflow")),
    OwnedDatum::Uint128(inner) => {
      i64::try_from(inner.get()).map_err(|_| conversion("number overflow"))
    }
    OwnedDatum::Bool(inner) => Ok(i64::from(*inner)),
    OwnedDatum::Float4(inner) if inner.is_finite() => Ok(*inner as i64),
    OwnedDatum::Float8(inner) if inner.is_finite() => Ok(*inner as i64),
    OwnedDatum::Null => Err(conversion("NULL is not a number")),
    _ => Err(conversion("value is not a number")),
  }
}

/// Converts a datum to borrowed text.
pub(crate) fn as_text(value: &OwnedDatum) -> Result<&str> {
  match value {
    OwnedDatum::Text(inner) => Ok(inner.as_str()),
    OwnedDatum::Null => Err(conversion("NULL is not a string")),
    _ => Err(conversion("value is not a string")),
  }
}

/// Converts a datum to raw bytes, encoding text as UTF-8.
pub(crate) fn as_raw(value: &OwnedDatum) -> Result<Vec<u8>> {
  match value {
    OwnedDatum::Bytea(inner) => Ok(inner.as_slice().to_vec()),
    OwnedDatum::Text(inner) => Ok(inner.as_str().as_bytes().to_vec()),
    OwnedDatum::Null => Err(conversion("NULL is not a raw value")),
    _ => Err(conversion("value is not a raw value")),
  }
}

/// Packs text values into one SQL array for an `OUT` collection parameter.
pub(crate) fn text_array(item_li: &[String]) -> Result<OwnedDatum> {
  let owned_li: Vec<OwnedDatum> = item_li.iter().map(|item| text(item.clone())).collect();
  SqlArray::from_owned_slice(SqlType::Text, &owned_li)
    .map(OwnedDatum::Array)
    .map_err(|_| conversion("array construction failed"))
}
