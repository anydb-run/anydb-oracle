//! TTC error message carrying an `ORA-xxxxx` diagnostic.
//!
//! The message starts with an end-of-call status block, cursor and row
//! identification, a physical rowid and three optional batch arrays before the
//! extended error number and message text.

use core::str::from_utf8;

use anydb_oracle_err::{OracleDiag, format_ora_code};

use crate::{
  Error, Reader, Result,
  ttc::{function::TNS_CCAP_FIELD_VERSION_MAX, kind::TNS_MSG_TYPE_ERROR},
};

/// Extended field version that first carries the SQL type and checksum.
pub const TNS_CCAP_FIELD_VERSION_20_1: u8 = 14;
/// Flag bit marking a compilation error warning.
pub const TNS_ERROR_FLAG_COMPILATION: u8 = 0x20;

/// Oracle error status carried by a TTC error message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OerError<'a> {
  /// Numeric `ORA` number.
  pub vendor_errno: u32,
  /// Cursor that raised the error.
  pub cursor_id: u16,
  /// Error position in the statement.
  pub error_pos: i16,
  /// Rows affected before the error.
  pub rowcount: u64,
  /// Client-visible message.
  pub message: &'a str,
}

impl<'a> OerError<'a> {
  /// Builds the wire diagnostic from a resolved catalogue row.
  #[must_use]
  pub fn from_diag(diag: &'a OracleDiag) -> Self {
    Self {
      vendor_errno: diag.vendor_errno,
      cursor_id: 0,
      error_pos: 0,
      rowcount: 0,
      message: diag.message.as_ref(),
    }
  }

  /// Canonical `ORA-xxxxx` spelling derived from the numeric code.
  #[must_use]
  pub fn code(&self) -> String {
    format_ora_code(self.vendor_errno)
  }

  /// Appends the error message to `out`.
  ///
  /// # Errors
  ///
  /// Returns [`Error::TtcFieldTooLarge`] when the message does not fit its
  /// short length.
  pub fn encode_into(&self, out: &mut Vec<u8>) -> Result<()> {
    out.push(TNS_MSG_TYPE_ERROR);
    put_ub4(out, 0);
    put_ub2(out, 0);
    put_ub4(out, 0);
    put_ub2(out, 0);
    put_ub2(out, 0);
    put_ub2(out, 0);
    put_ub2(out, self.cursor_id);
    put_sb2(out, self.error_pos);
    out.extend_from_slice(&[0, 0, 0, 0, 0, 0]);
    put_ub4(out, 0);
    put_ub2(out, 0);
    out.push(0);
    put_ub4(out, 0);
    put_ub2(out, 0);
    put_ub4(out, 0);
    out.push(0);
    out.push(0);
    put_ub2(out, 0);
    put_ub4(out, 0);
    out.push(0);
    put_ub2(out, 0);
    put_ub4(out, 0);
    out.extend_from_slice(&[0, 0]);
    put_ub4(out, self.vendor_errno);
    put_ub8(out, self.rowcount);
    put_ub4(out, 0);
    put_ub4(out, 0);
    if self.vendor_errno != 0 {
      let text = self.message.trim_end().as_bytes();
      let len = u8::try_from(text.len()).map_err(|_| Error::TtcFieldTooLarge(text.len()))?;
      out.push(len);
      out.extend_from_slice(text);
    }
    Ok(())
  }

  /// Decodes one TTC error message.
  ///
  /// # Errors
  ///
  /// Returns [`Error::BadPacketType`] for another message, [`Error::BadUtf8`]
  /// for non-UTF-8 text, or a truncation and framing failure.
  pub fn decode(buf: &'a [u8]) -> Result<(Self, usize)> {
    let mut cursor = Reader::new(buf);
    let kind = cursor.get_u8()?;
    if kind != TNS_MSG_TYPE_ERROR {
      return Err(Error::BadPacketType(kind));
    }
    cursor.get_ub4()?;
    cursor.get_ub2()?;
    cursor.get_ub4()?;
    cursor.get_ub2()?;
    cursor.get_ub2()?;
    cursor.get_ub2()?;
    let cursor_id = cursor.get_ub2()?;
    let error_pos = cursor.get_sb2()?;
    cursor.get_bytes(6)?;
    cursor.get_ub4()?;
    cursor.get_ub2()?;
    cursor.get_u8()?;
    cursor.get_ub4()?;
    cursor.get_ub2()?;
    cursor.get_ub4()?;
    cursor.get_u8()?;
    cursor.get_u8()?;
    cursor.get_ub2()?;
    cursor.get_ub4()?;
    cursor.get_bytes_with_length()?;
    let num_errors = cursor.get_ub2()?;
    if num_errors > 0 {
      let first = cursor.get_u8()?;
      for _ in 0..num_errors {
        if first == crate::TNS_LONG_LENGTH_INDICATOR {
          cursor.get_ub4()?;
        }
        cursor.get_ub2()?;
      }
      if first == crate::TNS_LONG_LENGTH_INDICATOR {
        cursor.get_u8()?;
      }
    }
    let num_offsets = cursor.get_ub4()?;
    if num_offsets > 0 {
      let first = cursor.get_u8()?;
      for _ in 0..num_offsets {
        if first == crate::TNS_LONG_LENGTH_INDICATOR {
          cursor.get_ub4()?;
        }
        cursor.get_ub4()?;
      }
      if first == crate::TNS_LONG_LENGTH_INDICATOR {
        cursor.get_u8()?;
      }
    }
    let num_messages = cursor.get_u16()?;
    if num_messages > 0 {
      cursor.get_u8()?;
      for _ in 0..num_messages {
        cursor.get_ub2()?;
        cursor.get_bytes_with_length()?;
        cursor.get_bytes(2)?;
      }
    }
    let vendor_errno = cursor.get_ub4()?;
    let rowcount = cursor.get_ub8()?;
    if TNS_CCAP_FIELD_VERSION_MAX >= TNS_CCAP_FIELD_VERSION_20_1 {
      cursor.get_ub4()?;
      cursor.get_ub4()?;
    }
    let message = if vendor_errno != 0 {
      let raw = cursor.get_bytes_with_length()?;
      from_utf8(raw).map_err(|_| Error::BadUtf8)?
    } else {
      ""
    };
    Ok((
      Self {
        vendor_errno,
        cursor_id,
        error_pos,
        rowcount,
        message,
      },
      cursor.position(),
    ))
  }
}

fn put_ub2(out: &mut Vec<u8>, value: u16) {
  match value {
    0 => out.push(0),
    1..=0xff => {
      out.push(1);
      out.push(value as u8);
    }
    _ => {
      out.push(2);
      out.extend_from_slice(&value.to_be_bytes());
    }
  }
}

fn put_ub4(out: &mut Vec<u8>, value: u32) {
  match value {
    0 => out.push(0),
    1..=0xff => {
      out.push(1);
      out.push(value as u8);
    }
    0x100..=0xffff => {
      out.push(2);
      out.extend_from_slice(&(value as u16).to_be_bytes());
    }
    _ => {
      out.push(4);
      out.extend_from_slice(&value.to_be_bytes());
    }
  }
}

fn put_ub8(out: &mut Vec<u8>, value: u64) {
  if value <= u64::from(u32::MAX) {
    return put_ub4(out, value as u32);
  }
  out.push(8);
  out.extend_from_slice(&value.to_be_bytes());
}

fn put_sb2(out: &mut Vec<u8>, value: i16) {
  let sign = if value < 0 { 0x80 } else { 0 };
  let magnitude = value.unsigned_abs();
  if magnitude == 0 {
    out.push(0);
    return;
  }
  if magnitude <= 0xff {
    out.push(1 | sign);
    out.push(magnitude as u8);
    return;
  }
  out.push(2 | sign);
  out.extend_from_slice(&magnitude.to_be_bytes());
}

/// SQLSTATE length of the catalogue diagnostics.
pub const OER_SQLSTATE_LEN: usize = 5;
