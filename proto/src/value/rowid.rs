//! Oracle physical rowid.

use crate::{Error, Reader, Result};

/// Alphabet used by the textual rowid form.
pub const ROWID_BASE64_ALPHABET: &[u8; 64] =
  b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
/// Length of the textual rowid form.
pub const ROWID_STRING_LEN: usize = 18;

/// Physical rowid parts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Rowid {
  /// Relative block address.
  pub rba: u32,
  /// Partition identifier.
  pub partition_id: u16,
  /// Block number inside the file.
  pub block_num: u32,
  /// Slot number.
  pub slot_num: u16,
}

impl Rowid {
  /// Encodes the rowid as TTC `UB4`, `UB2`, `UB1`, `UB4`, `UB2` values.
  #[must_use]
  pub fn encode_wire(&self) -> Vec<u8> {
    let mut out = Vec::with_capacity(16);
    put_ub4(&mut out, self.rba);
    put_ub2(&mut out, self.partition_id);
    out.push(0);
    put_ub4(&mut out, self.block_num);
    put_ub2(&mut out, self.slot_num);
    out
  }

  /// Decodes the rowid fields.
  ///
  /// # Errors
  ///
  /// Returns [`Error::BadRowid`] when the input is short.
  pub fn decode_wire(buf: &[u8]) -> Result<Self> {
    let mut reader = Reader::new(buf);
    let rba = reader.get_ub4()?;
    let partition_id = reader.get_ub2()?;
    reader.get_u8()?;
    let block_num = reader.get_ub4()?;
    let slot_num = reader
      .get_ub2()
      .map_err(|_| Error::BadRowid("rowid truncated"))?;
    Ok(Self {
      rba,
      partition_id,
      block_num,
      slot_num,
    })
  }

  /// Renders the textual rowid.
  #[must_use]
  pub fn to_text(&self) -> String {
    let mut out = [0_u8; ROWID_STRING_LEN];
    let mut offset = 0;
    offset = convert_base64(&mut out, u64::from(self.rba), 6, offset);
    offset = convert_base64(&mut out, u64::from(self.partition_id), 3, offset);
    offset = convert_base64(&mut out, u64::from(self.block_num), 6, offset);
    convert_base64(&mut out, u64::from(self.slot_num), 3, offset);
    String::from_utf8_lossy(&out).into_owned()
  }
}

fn convert_base64(out: &mut [u8], mut value: u64, size: usize, offset: usize) -> usize {
  for index in 0..size {
    out[offset + size - index - 1] = ROWID_BASE64_ALPHABET[(value & 0x3f) as usize];
    value >>= 6;
  }
  offset + size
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
