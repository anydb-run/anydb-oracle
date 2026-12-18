//! TTC large object operations.
//!
//! A LOB call carries an operation word, an optional locator, source and
//! destination offsets and an optional data chunk. The locator itself is not
//! rewritten by the caller; its raw bytes follow the fixed header.

use crate::{
  Error, Reader, Result,
  ttc::{
    function::{TtcFunction, read_function_header, write_function_header},
    kind::TNS_MSG_TYPE_LOB_DATA,
  },
};

/// Return the length of the large object.
pub const TNS_LOB_OP_GET_LENGTH: u32 = 0x0001;
/// Read a chunk.
pub const TNS_LOB_OP_READ: u32 = 0x0002;
/// Trim the large object.
pub const TNS_LOB_OP_TRIM: u32 = 0x0020;
/// Write a chunk.
pub const TNS_LOB_OP_WRITE: u32 = 0x0040;
/// Return the server chunk size.
pub const TNS_LOB_OP_GET_CHUNK_SIZE: u32 = 0x4000;
/// Create a temporary large object.
pub const TNS_LOB_OP_CREATE_TEMP: u32 = 0x0110;
/// Free a temporary large object.
pub const TNS_LOB_OP_FREE_TEMP: u32 = 0x0111;
/// Open the large object.
pub const TNS_LOB_OP_OPEN: u32 = 0x8000;
/// Close the large object.
pub const TNS_LOB_OP_CLOSE: u32 = 0x10000;
/// Whether the large object is open.
pub const TNS_LOB_OP_IS_OPEN: u32 = 0x11000;

/// Version of the quasi locator this codec emits.
pub const TNS_LOB_QLOCATOR_VERSION: u16 = 4;
/// Fixed locator length.
pub const LOB_QLOCATOR_LEN: usize = 40;
/// Locator flag marking a binary large object.
pub const TNS_LOB_LOC_FLAGS_BLOB: u8 = 0x01;
/// Locator flag marking a value-based locator.
pub const TNS_LOB_LOC_FLAGS_VALUE_BASED: u8 = 0x20;
/// Locator flag marking an abstract locator.
pub const TNS_LOB_LOC_FLAGS_ABSTRACT: u8 = 0x40;
/// Locator flag marking an initialised locator.
pub const TNS_LOB_LOC_FLAGS_INIT: u8 = 0x08;

/// One large object operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LobOp<'a> {
  /// Operation word.
  pub operation: u32,
  /// Source locator.
  pub locator: Option<&'a [u8]>,
  /// Destination length.
  pub dest_length: u32,
  /// Source byte offset.
  pub source_offset: u64,
  /// Destination byte offset.
  pub dest_offset: u64,
  /// Amount of data requested or sent.
  pub amount: Option<u64>,
  /// Chunk payload for a write.
  pub data: Option<&'a [u8]>,
  /// Character set for a temporary large object.
  pub charset_id: Option<u32>,
  /// Packet sequence number.
  pub seq_num: u8,
}

impl<'a> LobOp<'a> {
  /// Builds a read request for `locator`.
  #[must_use]
  pub fn read(locator: &'a [u8], offset: u64, amount: u64) -> Self {
    Self {
      operation: TNS_LOB_OP_READ,
      locator: Some(locator),
      dest_length: 0,
      source_offset: offset,
      dest_offset: 0,
      amount: Some(amount),
      data: None,
      charset_id: None,
      seq_num: 1,
    }
  }

  /// Builds a write request for `locator`.
  #[must_use]
  pub fn write(locator: &'a [u8], offset: u64, data: &'a [u8]) -> Self {
    Self {
      operation: TNS_LOB_OP_WRITE,
      locator: Some(locator),
      dest_length: 0,
      source_offset: offset,
      dest_offset: 0,
      amount: Some(data.len() as u64),
      data: Some(data),
      charset_id: None,
      seq_num: 1,
    }
  }

  /// Builds a temporary large object locator request.
  #[must_use]
  pub fn create_temp(charset_id: u32) -> Self {
    Self {
      operation: TNS_LOB_OP_CREATE_TEMP,
      locator: None,
      dest_length: LOB_QLOCATOR_LEN as u32,
      source_offset: 0,
      dest_offset: 0,
      amount: None,
      data: None,
      charset_id: Some(charset_id),
      seq_num: 1,
    }
  }

  /// Whether the operation sends a null large object pointer.
  fn sends_null_lob(&self) -> bool {
    matches!(self.operation, TNS_LOB_OP_CREATE_TEMP | TNS_LOB_OP_IS_OPEN)
  }

  /// Appends the operation to `out`.
  ///
  /// # Errors
  ///
  /// Returns [`Error::TtcFieldTooLarge`] when a field cannot fit its prefix.
  pub fn encode_into(&self, out: &mut Vec<u8>) -> Result<()> {
    write_function_header(out, TtcFunction::LOB_OP, self.seq_num, 0);
    let locator = self.locator.unwrap_or(&[]);
    let locator_len =
      u32::try_from(locator.len()).map_err(|_| Error::TtcFieldTooLarge(locator.len()))?;
    if self.locator.is_some() {
      out.push(1);
      out.extend_from_slice(&encode_ub4(locator_len));
    } else {
      out.push(0);
      out.extend_from_slice(&[0]);
    }
    out.push(0);
    out.extend_from_slice(&encode_ub4(self.dest_length));
    out.extend_from_slice(&[0, 0]);
    out.push(u8::from(self.charset_id.is_some()));
    out.push(0);
    out.push(u8::from(self.sends_null_lob()));
    out.extend_from_slice(&encode_ub4(self.operation));
    out.push(0);
    out.push(0);
    out.extend_from_slice(&encode_ub8(self.source_offset));
    out.extend_from_slice(&encode_ub8(self.dest_offset));
    out.push(u8::from(self.amount.is_some()));
    out.extend_from_slice(&[0_u8; 6]);
    out.extend_from_slice(locator);
    if let Some(charset_id) = self.charset_id {
      out.extend_from_slice(&encode_ub4(charset_id));
    }
    if let Some(data) = self.data {
      out.push(TNS_MSG_TYPE_LOB_DATA);
      let len = u8::try_from(data.len()).map_err(|_| Error::TtcFieldTooLarge(data.len()))?;
      out.push(len);
      out.extend_from_slice(data);
    }
    if let Some(amount) = self.amount {
      out.extend_from_slice(&encode_ub8(amount));
    }
    Ok(())
  }

  /// Decodes one large object operation.
  ///
  /// # Errors
  ///
  /// Returns [`Error::BadFunction`] for another opcode or a truncation and
  /// framing failure when a field is malformed.
  pub fn decode(buf: &'a [u8]) -> Result<(Self, usize)> {
    let (function, seq_num, _token, head) = read_function_header(buf)?;
    if function != TtcFunction::LOB_OP {
      return Err(Error::BadFunction(function.as_u8()));
    }
    let mut reader = Reader::new(&buf[head..]);
    let has_locator = reader.get_u8()?;
    let locator_len = reader.get_ub4()?;
    reader.get_u8()?;
    let dest_length = reader.get_ub4()?;
    reader.get_ub4()?;
    reader.get_ub4()?;
    let has_charset = reader.get_u8()?;
    reader.get_u8()?;
    reader.get_u8()?;
    let operation = reader.get_ub4()?;
    reader.get_u8()?;
    reader.get_u8()?;
    let source_offset = reader.get_ub8()?;
    let dest_offset = reader.get_ub8()?;
    let has_amount = reader.get_u8()?;
    reader.get_bytes(6)?;
    let locator = if has_locator == 1 {
      Some(reader.get_bytes(locator_len as usize)?)
    } else {
      None
    };
    let charset_id = if has_charset == 1 {
      Some(reader.get_ub4()?)
    } else {
      None
    };
    let mut data = None;
    if operation == TNS_LOB_OP_WRITE {
      let kind = reader.get_u8()?;
      if kind != TNS_MSG_TYPE_LOB_DATA {
        return Err(Error::BadPacketType(kind));
      }
      data = Some(reader.get_bytes_with_length()?);
    }
    let amount = if has_amount == 1 {
      Some(reader.get_ub8()?)
    } else {
      None
    };
    Ok((
      Self {
        operation,
        locator,
        dest_length,
        source_offset,
        dest_offset,
        amount,
        data,
        charset_id,
        seq_num,
      },
      head + reader.position(),
    ))
  }
}

/// Encodes one TTC `UB4`.
fn encode_ub4(value: u32) -> Vec<u8> {
  match value {
    0 => vec![0],
    1..=0xff => vec![1, value as u8],
    0x100..=0xffff => {
      let raw = (value as u16).to_be_bytes();
      vec![2, raw[0], raw[1]]
    }
    _ => {
      let raw = value.to_be_bytes();
      vec![4, raw[0], raw[1], raw[2], raw[3]]
    }
  }
}

/// Encodes one TTC `UB8`.
fn encode_ub8(value: u64) -> Vec<u8> {
  if value <= u64::from(u32::MAX) {
    return encode_ub4(value as u32);
  }
  let raw = value.to_be_bytes();
  let mut out = Vec::with_capacity(9);
  out.push(8);
  out.extend_from_slice(&raw);
  out
}

/// Appends a quasi locator for a binary large object of `data_length` bytes.
#[must_use]
pub fn encode_qlocator(data_length: u64) -> [u8; LOB_QLOCATOR_LEN] {
  let mut out = [0_u8; LOB_QLOCATOR_LEN];
  out[0..4].copy_from_slice(&(LOB_QLOCATOR_LEN as u32).to_be_bytes());
  out[4] = LOB_QLOCATOR_LEN as u8;
  out[5..7].copy_from_slice(&((LOB_QLOCATOR_LEN - 2) as u16).to_be_bytes());
  out[7..9].copy_from_slice(&TNS_LOB_QLOCATOR_VERSION.to_be_bytes());
  out[9] = TNS_LOB_LOC_FLAGS_VALUE_BASED | TNS_LOB_LOC_FLAGS_BLOB | TNS_LOB_LOC_FLAGS_ABSTRACT;
  out[10] = TNS_LOB_LOC_FLAGS_INIT;
  out[13..15].copy_from_slice(&1_u16.to_be_bytes());
  out[15..23].copy_from_slice(&data_length.to_be_bytes());
  out
}
