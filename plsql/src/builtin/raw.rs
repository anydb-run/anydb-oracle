//! `UTL_RAW` byte-string functions.
//!
//! Every function accepts either `RAW` bytes or text, which is encoded as
//! UTF-8, and returns a scalar in the same shape Oracle documents. Lengths are
//! capped so a hostile script cannot request an unbounded allocation.

use anydb_base::OwnedDatum;

use super::value::{as_i64, as_raw, conversion, raw_datum, text};
use crate::Result;

/// Maximum bytes one `COPIES` call may produce.
pub const MAX_RAW_BYTES: usize = 1 << 20;

/// Returns the canonical raw bytes of one argument.
pub fn cast_to_raw(value: &OwnedDatum) -> Result<OwnedDatum> {
  as_raw(value).map(raw_datum)
}

/// Decodes raw bytes as a database string.
pub fn cast_to_varchar2(value: &OwnedDatum) -> Result<OwnedDatum> {
  let raw = as_raw(value)?;
  Ok(text(String::from_utf8_lossy(&raw).into_owned()))
}

/// Concatenates two raw values.
pub fn concat(left: &OwnedDatum, right: &OwnedDatum) -> Result<OwnedDatum> {
  let mut out = as_raw(left)?;
  out.extend_from_slice(&as_raw(right)?);
  if out.len() > MAX_RAW_BYTES {
    return Err(conversion("UTL_RAW.CONCAT result is too large"));
  }
  Ok(raw_datum(out))
}

/// Byte length of one raw value.
pub fn length(value: &OwnedDatum) -> Result<OwnedDatum> {
  Ok(OwnedDatum::Int8(as_raw(value)?.len() as i64))
}

/// One-based substring with negative offsets counted from the end.
///
/// Oracle raises `VALUE_ERROR` when `pos` is zero, past the end, or when the
/// requested length leaves the value.
pub fn substr(value: &OwnedDatum, pos: i64, len: Option<i64>) -> Result<OwnedDatum> {
  let raw = as_raw(value)?;
  let total =
    i64::try_from(raw.len()).map_err(|_| conversion("UTL_RAW.SUBSTR input is too large"))?;
  if pos == 0 {
    return Err(conversion("UTL_RAW.SUBSTR position is out of range"));
  }
  let start = if pos > 0 {
    pos
  } else {
    total.saturating_add(pos).saturating_add(1)
  };
  if start < 1 || start > total {
    return Err(conversion("UTL_RAW.SUBSTR position is out of range"));
  }
  let available = total - start + 1;
  let take = match len {
    Some(raw_len) if raw_len < 1 || raw_len > available => {
      return Err(conversion("UTL_RAW.SUBSTR length is out of range"));
    }
    Some(raw_len) => raw_len,
    None => available,
  };
  let skip = usize::try_from(start - 1)
    .map_err(|_| conversion("UTL_RAW.SUBSTR position is out of range"))?;
  let take =
    usize::try_from(take).map_err(|_| conversion("UTL_RAW.SUBSTR length is out of range"))?;
  let end = skip.saturating_add(take);
  Ok(raw_datum(raw.get(skip..end).unwrap_or(&[]).to_vec()))
}

/// Bitwise `AND`; the shorter operand is padded with zero bytes.
pub fn bit_and(left: &OwnedDatum, right: &OwnedDatum) -> Result<OwnedDatum> {
  bit_combine(left, right, |a, b| a & b)
}

/// Bitwise `OR`; the shorter operand is padded with zero bytes.
pub fn bit_or(left: &OwnedDatum, right: &OwnedDatum) -> Result<OwnedDatum> {
  bit_combine(left, right, |a, b| a | b)
}

/// Bitwise `XOR`; the shorter operand is padded with zero bytes.
pub fn bit_xor(left: &OwnedDatum, right: &OwnedDatum) -> Result<OwnedDatum> {
  bit_combine(left, right, |a, b| a ^ b)
}

/// One's complement of every byte.
pub fn bit_complement(value: &OwnedDatum) -> Result<OwnedDatum> {
  let mut out = as_raw(value)?;
  for byte in &mut out {
    *byte = !*byte;
  }
  Ok(raw_datum(out))
}

/// Compares two raw values, returning `0` or the first differing position.
///
/// The shorter operand is padded with `pad` before comparison, matching
/// `UTL_RAW.COMPARE(r1, r2, pad)`.
pub fn compare(left: &OwnedDatum, right: &OwnedDatum, pad: Option<u8>) -> Result<OwnedDatum> {
  let left = as_raw(left)?;
  let right = as_raw(right)?;
  let pad = pad.unwrap_or(0);
  let len = left.len().max(right.len());
  for index in 0..len {
    let first = left.get(index).copied().unwrap_or(pad);
    let second = right.get(index).copied().unwrap_or(pad);
    if first != second {
      return Ok(OwnedDatum::Int8(index as i64 + 1));
    }
  }
  Ok(OwnedDatum::Int8(0))
}

/// Reverses the byte order.
pub fn reverse(value: &OwnedDatum) -> Result<OwnedDatum> {
  let mut out = as_raw(value)?;
  out.reverse();
  Ok(raw_datum(out))
}

/// Repeats one raw value `count` times within [`MAX_RAW_BYTES`].
pub fn repeat(value: &OwnedDatum, count: i64) -> Result<OwnedDatum> {
  let raw = as_raw(value)?;
  let count = usize::try_from(count).map_err(|_| conversion("UTL_RAW.COPIES count is negative"))?;
  let total = raw
    .len()
    .checked_mul(count)
    .ok_or_else(|| conversion("UTL_RAW.COPIES result is too large"))?;
  if total > MAX_RAW_BYTES {
    return Err(conversion("UTL_RAW.COPIES result is too large"));
  }
  let mut out = Vec::with_capacity(total);
  for _ in 0..count {
    out.extend_from_slice(&raw);
  }
  Ok(raw_datum(out))
}

/// Encodes a signed 32-bit integer as a four-byte big-endian raw value.
pub fn cast_from_binary_integer(value: &OwnedDatum) -> Result<OwnedDatum> {
  let raw = i32::try_from(as_i64(value)?).map_err(|_| conversion("binary integer overflow"))?;
  Ok(raw_datum(raw.to_be_bytes().to_vec()))
}

/// Decodes a four-byte big-endian raw value as a signed 32-bit integer.
pub fn cast_to_binary_integer(value: &OwnedDatum) -> Result<OwnedDatum> {
  let raw = as_raw(value)?;
  let slot: [u8; 4] = raw
    .get(..4)
    .and_then(|slice| slice.try_into().ok())
    .ok_or_else(|| conversion("UTL_RAW.CAST_TO_BINARY_INTEGER needs four bytes"))?;
  Ok(OwnedDatum::Int8(i64::from(i32::from_be_bytes(slot))))
}

fn bit_combine(
  left: &OwnedDatum,
  right: &OwnedDatum,
  op: impl Fn(u8, u8) -> u8,
) -> Result<OwnedDatum> {
  let left = as_raw(left)?;
  let right = as_raw(right)?;
  let len = left.len().max(right.len());
  let mut out = Vec::with_capacity(len);
  for index in 0..len {
    let a = left.get(index).copied().unwrap_or(0);
    let b = right.get(index).copied().unwrap_or(0);
    out.push(op(a, b));
  }
  Ok(raw_datum(out))
}
