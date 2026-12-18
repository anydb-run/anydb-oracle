//! Oracle `NUMBER` binary format.
//!
//! A number is one exponent byte followed by base-100 mantissa bytes. The
//! exponent is stored biased by 192, and a negative number stores the one's
//! complement of the exponent and of every mantissa byte.

use crate::{Error, Result};

/// Maximum length of one encoded `NUMBER`.
pub const NUMBER_MAX_BYTES: usize = 21;
/// Maximum number of decimal digits Oracle stores.
pub const NUMBER_MAX_DIGITS: usize = 40;
/// Largest accepted number of characters in a decimal literal.
pub const NUMBER_AS_TEXT_CHARS: usize = 64;

/// Encodes a decimal literal in Oracle `NUMBER` format.
///
/// # Errors
///
/// Returns [`Error::BadNumber`] for an empty, too long or malformed literal.
pub fn encode_number(value: &str) -> Result<Vec<u8>> {
  if value.is_empty() {
    return Err(Error::BadNumber("empty literal"));
  }
  if value.len() > NUMBER_AS_TEXT_CHARS {
    return Err(Error::BadNumber("literal too long"));
  }
  let bytes = value.as_bytes();
  let mut pos = 0;
  let negative = bytes.first() == Some(&b'-');
  if negative {
    pos += 1;
  }
  let mut digits = [0_u8; NUMBER_MAX_DIGITS + 2];
  let mut num_digits = 0;
  while pos < bytes.len() {
    let byte = bytes[pos];
    if byte == b'.' || byte == b'e' || byte == b'E' {
      break;
    }
    if !byte.is_ascii_digit() {
      return Err(Error::BadNumber("invalid digit"));
    }
    pos += 1;
    let digit = byte - b'0';
    if digit == 0 && num_digits == 0 {
      continue;
    }
    if num_digits == NUMBER_MAX_DIGITS + 1 {
      return Err(Error::BadNumber("too many digits"));
    }
    digits[num_digits] = digit;
    num_digits += 1;
  }
  let mut decimal_point_index = num_digits as i16;
  if pos < bytes.len() && bytes[pos] == b'.' {
    pos += 1;
    while pos < bytes.len() {
      let byte = bytes[pos];
      if byte == b'e' || byte == b'E' {
        break;
      }
      if !byte.is_ascii_digit() {
        return Err(Error::BadNumber("invalid digit"));
      }
      pos += 1;
      let digit = byte - b'0';
      if digit == 0 && num_digits == 0 {
        decimal_point_index -= 1;
        continue;
      }
      if num_digits == NUMBER_MAX_DIGITS + 1 {
        return Err(Error::BadNumber("too many digits"));
      }
      digits[num_digits] = digit;
      num_digits += 1;
    }
  }
  if pos < bytes.len() && (bytes[pos] == b'e' || bytes[pos] == b'E') {
    pos += 1;
    let mut exponent_negative = false;
    if pos < bytes.len() && (bytes[pos] == b'-' || bytes[pos] == b'+') {
      exponent_negative = bytes[pos] == b'-';
      pos += 1;
    }
    let exponent_pos = pos;
    while pos < bytes.len() {
      if !bytes[pos].is_ascii_digit() {
        return Err(Error::BadNumber("invalid exponent"));
      }
      pos += 1;
    }
    if exponent_pos == pos {
      return Err(Error::BadNumber("empty exponent"));
    }
    let mut exponent: i16 = 0;
    for byte in &bytes[exponent_pos..pos] {
      exponent = exponent
        .checked_mul(10)
        .and_then(|value| value.checked_add(i16::from(*byte - b'0')))
        .ok_or(Error::BadNumber("exponent overflow"))?;
    }
    if exponent_negative {
      exponent = -exponent;
    }
    decimal_point_index += exponent;
  }
  if pos < bytes.len() {
    return Err(Error::BadNumber("trailing content"));
  }
  while num_digits > 0 && digits[num_digits - 1] == 0 {
    num_digits -= 1;
  }
  if num_digits > NUMBER_MAX_DIGITS || !(-129..=126).contains(&decimal_point_index) {
    return Err(Error::BadNumber("number out of range"));
  }
  if num_digits == 0 {
    return Ok(vec![128]);
  }
  let prepend_zero = decimal_point_index % 2 != 0;
  if prepend_zero {
    digits[num_digits] = 0;
    num_digits += 1;
    decimal_point_index += 1;
  }
  if num_digits % 2 == 1 {
    digits[num_digits] = 0;
    num_digits += 1;
  }
  let num_pairs = num_digits / 2;
  let mut out = Vec::with_capacity(num_pairs + 2);
  let mut exponent_on_wire = ((decimal_point_index / 2) + 192) as u8;
  if negative {
    exponent_on_wire = !exponent_on_wire;
  }
  out.push(exponent_on_wire);
  let mut digit_pos = 0;
  for pair_num in 0..num_pairs {
    let digit = if pair_num == 0 && prepend_zero {
      let digit = digits[digit_pos];
      digit_pos += 1;
      digit
    } else {
      let digit = digits[digit_pos] * 10 + digits[digit_pos + 1];
      digit_pos += 2;
      digit
    };
    out.push(if negative { 101 - digit } else { digit + 1 });
  }
  if negative && num_digits < NUMBER_MAX_DIGITS {
    out.push(102);
  }
  Ok(out)
}

/// Decodes an Oracle `NUMBER` into its canonical decimal spelling.
///
/// # Errors
///
/// Returns [`Error::BadNumber`] for an empty or over-long encoding.
pub fn decode_number(bytes: &[u8]) -> Result<String> {
  if bytes.is_empty() {
    return Err(Error::BadNumber("empty encoding"));
  }
  if bytes.len() > NUMBER_MAX_BYTES {
    return Err(Error::BadNumber("encoding too long"));
  }
  let exponent = bytes[0] as i8;
  let positive = (exponent as u8) & 0x80 != 0;
  let exponent = if positive { exponent } else { !exponent };
  let mut decimal_point_index = i16::from(exponent.wrapping_sub(-63)) * 2 + 2;
  if bytes.len() == 1 {
    if positive {
      return Ok(String::from("0"));
    }
    return Err(Error::BadNumber("negative zero encoding"));
  }
  let mut end = bytes.len();
  if !positive && bytes[end - 1] == 102 {
    end -= 1;
  }
  let mut digits = Vec::with_capacity(40);
  for (index, raw) in bytes.iter().enumerate().take(end).skip(1) {
    let byte = if positive { raw - 1 } else { 101 - raw };
    let high = byte / 10;
    if high == 0 && digits.is_empty() {
      decimal_point_index -= 1;
    } else if high == 10 {
      digits.push(1);
      digits.push(0);
      decimal_point_index += 1;
    } else if high != 0 || index > 0 {
      digits.push(high);
    }
    let low = byte % 10;
    if low != 0 || index < end - 1 {
      digits.push(low);
    }
  }
  let mut out = String::with_capacity(digits.len() + 4);
  if !positive {
    out.push('-');
  }
  if decimal_point_index <= 0 {
    out.push_str("0.");
    for _ in decimal_point_index..0 {
      out.push('0');
    }
    for digit in &digits {
      out.push(char::from(b'0' + digit));
    }
    return Ok(out);
  }
  if decimal_point_index as usize > digits.len() {
    for digit in &digits {
      out.push(char::from(b'0' + digit));
    }
    for _ in digits.len()..decimal_point_index as usize {
      out.push('0');
    }
    return Ok(out);
  }
  let split = decimal_point_index as usize;
  for (index, digit) in digits.iter().enumerate() {
    if index == split {
      out.push('.');
    }
    out.push(char::from(b'0' + digit));
  }
  Ok(out)
}
