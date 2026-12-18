//! Bounds-checked big-endian slice cursor and writer.
//!
//! Both types borrow caller storage: decoding never allocates and encoding
//! writes directly into the scratch buffer the caller owns.

use crate::{
  Error, Result,
  packet::{TNS_CHUNK_SIZE, TNS_LONG_LENGTH_INDICATOR, TNS_MAX_SHORT_LENGTH},
};

/// Cursor over one borrowed byte slice.
#[derive(Debug, Clone, Copy)]
pub struct Reader<'a> {
  buf: &'a [u8],
  pos: usize,
}

impl<'a> Reader<'a> {
  /// Wraps `buf` at its first byte.
  #[inline]
  #[must_use]
  pub const fn new(buf: &'a [u8]) -> Self {
    Self { buf, pos: 0 }
  }

  /// Bytes consumed so far.
  #[inline]
  #[must_use]
  pub const fn position(&self) -> usize {
    self.pos
  }

  /// Bytes left to consume.
  #[inline]
  #[must_use]
  pub const fn remaining(&self) -> usize {
    self.buf.len() - self.pos
  }

  /// Whether every byte has been consumed.
  #[inline]
  #[must_use]
  pub const fn is_empty(&self) -> bool {
    self.pos == self.buf.len()
  }

  /// Consumes one byte.
  ///
  /// # Errors
  ///
  /// Returns [`Error::NeedBytes`] when the slice is exhausted.
  pub fn get_u8(&mut self) -> Result<u8> {
    let byte = *self
      .buf
      .get(self.pos)
      .ok_or(Error::NeedBytes { need: 1, got: 0 })?;
    self.pos += 1;
    Ok(byte)
  }

  /// Consumes a big-endian `u16`.
  ///
  /// # Errors
  ///
  /// Returns [`Error::NeedBytes`] when fewer than two bytes remain.
  pub fn get_u16(&mut self) -> Result<u16> {
    let raw = self.get_bytes(2)?;
    if let [hi, lo] = raw {
      return Ok(u16::from_be_bytes([*hi, *lo]));
    }
    Err(Error::NeedBytes {
      need: 2,
      got: raw.len(),
    })
  }

  /// Consumes a big-endian `u32`.
  ///
  /// # Errors
  ///
  /// Returns [`Error::NeedBytes`] when fewer than four bytes remain.
  pub fn get_u32(&mut self) -> Result<u32> {
    let raw = self.get_bytes(4)?;
    if let [a, b, c, d] = raw {
      return Ok(u32::from_be_bytes([*a, *b, *c, *d]));
    }
    Err(Error::NeedBytes {
      need: 4,
      got: raw.len(),
    })
  }

  /// Consumes a big-endian `u64`.
  ///
  /// # Errors
  ///
  /// Returns [`Error::NeedBytes`] when fewer than eight bytes remain.
  pub fn get_u64(&mut self) -> Result<u64> {
    let raw = self.get_bytes(8)?;
    if let [a, b, c, d, e, f, g, h] = raw {
      return Ok(u64::from_be_bytes([*a, *b, *c, *d, *e, *f, *g, *h]));
    }
    Err(Error::NeedBytes {
      need: 8,
      got: raw.len(),
    })
  }

  /// Consumes exactly `len` bytes and borrows them from the input.
  ///
  /// # Errors
  ///
  /// Returns [`Error::NeedBytes`] when fewer than `len` bytes remain.
  pub fn get_bytes(&mut self, len: usize) -> Result<&'a [u8]> {
    let available = self.remaining();
    let end = self.pos.checked_add(len).ok_or(Error::NeedBytes {
      need: len,
      got: available,
    })?;
    let bytes = self.buf.get(self.pos..end).ok_or(Error::NeedBytes {
      need: len,
      got: available,
    })?;
    self.pos = end;
    Ok(bytes)
  }

  /// Consumes a `u16` length prefix and the body it announces.
  ///
  /// # Errors
  ///
  /// Returns [`Error::NeedBytes`] when the prefix or its body is incomplete.
  pub fn get_sized(&mut self) -> Result<&'a [u8]> {
    let len = usize::from(self.get_u16()?);
    self.get_bytes(len)
  }

  /// Consumes a `u32` length prefix and the body it announces.
  ///
  /// # Errors
  ///
  /// Returns [`Error::NeedBytes`] when the prefix or its body is incomplete.
  pub fn get_sized32(&mut self) -> Result<&'a [u8]> {
    let len = self.get_u32()?;
    let len = usize::try_from(len).map_err(|_| Error::NeedBytes {
      need: usize::MAX,
      got: self.remaining(),
    })?;
    self.get_bytes(len)
  }

  /// Consumes one TTC `UB1`, which is a fixed single byte.
  ///
  /// # Errors
  ///
  /// Returns [`Error::NeedBytes`] when the slice is exhausted.
  pub fn get_ub1(&mut self) -> Result<u8> {
    self.get_u8()
  }

  /// Consumes one TTC `UB2`: a one-byte length prefix plus a big-endian
  /// integer of that width.
  ///
  /// # Errors
  ///
  /// Returns [`Error::NeedBytes`] when the prefix or its integer is
  /// incomplete, or [`Error::MalformedPacket`] for a width TTC never uses.
  pub fn get_ub2(&mut self) -> Result<u16> {
    let len = usize::from(self.get_u8()?);
    match len {
      0 => Ok(0),
      1 => Ok(u16::from(self.get_u8()?)),
      2 => self.get_u16(),
      other => Err(Error::MalformedPacket(ub_width_error(other))),
    }
  }

  /// Consumes one TTC `UB4`.
  ///
  /// # Errors
  ///
  /// Returns [`Error::NeedBytes`] when the prefix or its integer is
  /// incomplete, or [`Error::MalformedPacket`] for a width TTC never uses.
  pub fn get_ub4(&mut self) -> Result<u32> {
    let len = usize::from(self.get_u8()?);
    match len {
      0 => Ok(0),
      1 => Ok(u32::from(self.get_u8()?)),
      2 => Ok(u32::from(self.get_u16()?)),
      4 => self.get_u32(),
      other => Err(Error::MalformedPacket(ub_width_error(other))),
    }
  }

  /// Consumes one TTC `UB8`.
  ///
  /// # Errors
  ///
  /// Returns [`Error::NeedBytes`] when the prefix or its integer is
  /// incomplete, or [`Error::MalformedPacket`] for a width TTC never uses.
  pub fn get_ub8(&mut self) -> Result<u64> {
    let len = usize::from(self.get_u8()?);
    match len {
      0 => Ok(0),
      1 => Ok(u64::from(self.get_u8()?)),
      2 => Ok(u64::from(self.get_u16()?)),
      4 => Ok(u64::from(self.get_u32()?)),
      8 => self.get_u64(),
      other => Err(Error::MalformedPacket(ub_width_error(other))),
    }
  }

  /// Consumes one TTC `SB2`, whose length byte carries the sign in bit 7.
  ///
  /// # Errors
  ///
  /// Returns [`Error::NeedBytes`] when the prefix or its integer is
  /// incomplete, or [`Error::MalformedPacket`] for a width `SB2` never uses.
  pub fn get_sb2(&mut self) -> Result<i16> {
    let len = self.get_u8()?;
    let negative = len & 0x80 != 0;
    let width = usize::from(len & 0x7f);
    let magnitude = match width {
      0 => 0,
      1 => u16::from(self.get_u8()?),
      2 => self.get_u16()?,
      other => return Err(Error::MalformedPacket(ub_width_error(other))),
    };
    let magnitude = i16::try_from(magnitude).map_err(|_| Error::MalformedPacket("SB2 overflow"))?;
    Ok(if negative { -magnitude } else { magnitude })
  }

  /// Consumes a TTC length-prefixed byte string.
  ///
  /// A short string carries a single length byte up to
  /// [`TNS_MAX_SHORT_LENGTH`]. Longer strings start with
  /// [`TNS_LONG_LENGTH_INDICATOR`] and then a sequence of `UB4` chunk lengths,
  /// each followed by its chunk. The returned slice is only contiguous when
  /// the string arrived in one chunk.
  ///
  /// # Errors
  ///
  /// Returns [`Error::NeedBytes`] when a length or chunk is incomplete.
  pub fn get_bytes_with_length(&mut self) -> Result<&'a [u8]> {
    let len = usize::from(self.get_u8()?);
    if len != usize::from(TNS_LONG_LENGTH_INDICATOR) {
      return self.get_bytes(len);
    }
    let chunk = usize::try_from(self.get_ub4()?).map_err(|_| Error::NeedBytes {
      need: usize::MAX,
      got: self.remaining(),
    })?;
    let bytes = self.get_bytes(chunk)?;
    if self.remaining() > 0 && chunk == TNS_CHUNK_SIZE {
      return Err(Error::MalformedPacket(
        "multi-chunk TTC string needs the chunked reader",
      ));
    }
    Ok(bytes)
  }

  /// Consumes the `UB4` total length and the short length that precede the
  /// bytes of a key/value field.
  ///
  /// # Errors
  ///
  /// Returns [`Error::MalformedPacket`] when the two lengths disagree or a
  /// truncation failure from [`Self::get_bytes_with_length`].
  pub fn get_bytes_with_two_lengths(&mut self) -> Result<&'a [u8]> {
    let total = usize::try_from(self.get_ub4()?).map_err(|_| Error::NeedBytes {
      need: usize::MAX,
      got: self.remaining(),
    })?;
    let bytes = self.get_bytes_with_length()?;
    if bytes.len() != total {
      return Err(Error::MalformedPacket("TTC field lengths disagree"));
    }
    Ok(bytes)
  }

  /// Borrows every byte that has not been consumed yet.
  #[inline]
  #[must_use]
  pub fn get_rest(&mut self) -> &'a [u8] {
    let rest = &self.buf[self.pos..];
    self.pos = self.buf.len();
    rest
  }

  /// Consumes bytes up to and including the next null terminator.
  ///
  /// The returned slice excludes the terminator.
  ///
  /// # Errors
  ///
  /// Returns [`Error::MalformedPacket`] when no terminator is present.
  pub fn get_null_terminated(&mut self) -> Result<&'a [u8]> {
    let rest = &self.buf[self.pos..];
    let end = rest
      .iter()
      .position(|byte| *byte == 0)
      .ok_or(Error::MalformedPacket("null-terminated field unterminated"))?;
    self.pos += end + 1;
    Ok(&rest[..end])
  }
}

/// Writer over one caller-provided byte slice.
#[derive(Debug)]
pub struct Writer<'a> {
  buf: &'a mut [u8],
  pos: usize,
}

impl<'a> Writer<'a> {
  /// Wraps `buf` at its first byte.
  #[inline]
  #[must_use]
  pub fn new(buf: &'a mut [u8]) -> Self {
    Self { buf, pos: 0 }
  }

  /// Bytes written so far.
  #[inline]
  #[must_use]
  pub const fn position(&self) -> usize {
    self.pos
  }

  /// Bytes left to write.
  #[inline]
  #[must_use]
  pub const fn remaining(&self) -> usize {
    self.buf.len() - self.pos
  }

  /// Appends one byte.
  ///
  /// # Errors
  ///
  /// Returns [`Error::NeedBytes`] when no byte is left.
  pub fn put_u8(&mut self, value: u8) -> Result<()> {
    let slot = self
      .buf
      .get_mut(self.pos)
      .ok_or(Error::NeedBytes { need: 1, got: 0 })?;
    *slot = value;
    self.pos += 1;
    Ok(())
  }

  /// Appends a big-endian `u16`.
  ///
  /// # Errors
  ///
  /// Returns [`Error::NeedBytes`] when fewer than two bytes are left.
  pub fn put_u16(&mut self, value: u16) -> Result<()> {
    self.put_bytes(&value.to_be_bytes())
  }

  /// Appends a big-endian `u32`.
  ///
  /// # Errors
  ///
  /// Returns [`Error::NeedBytes`] when fewer than four bytes are left.
  pub fn put_u32(&mut self, value: u32) -> Result<()> {
    self.put_bytes(&value.to_be_bytes())
  }

  /// Appends a big-endian `u64`.
  ///
  /// # Errors
  ///
  /// Returns [`Error::NeedBytes`] when fewer than eight bytes are left.
  pub fn put_u64(&mut self, value: u64) -> Result<()> {
    self.put_bytes(&value.to_be_bytes())
  }

  /// Appends one TTC `UB2`.
  ///
  /// # Errors
  ///
  /// Returns [`Error::NeedBytes`] when fewer than three bytes are left.
  pub fn put_ub2(&mut self, value: u16) -> Result<()> {
    match value {
      0 => self.put_u8(0),
      1..=0xff => {
        self.put_u8(1)?;
        self.put_u8(value as u8)
      }
      _ => {
        self.put_u8(2)?;
        self.put_u16(value)
      }
    }
  }

  /// Appends one TTC `UB4`.
  ///
  /// # Errors
  ///
  /// Returns [`Error::NeedBytes`] when the buffer is too short.
  pub fn put_ub4(&mut self, value: u32) -> Result<()> {
    match value {
      0 => self.put_u8(0),
      1..=0xff => {
        self.put_u8(1)?;
        self.put_u8(value as u8)
      }
      0x100..=0xffff => {
        self.put_u8(2)?;
        self.put_u16(value as u16)
      }
      _ => {
        self.put_u8(4)?;
        self.put_u32(value)
      }
    }
  }

  /// Appends one TTC `UB8`.
  ///
  /// # Errors
  ///
  /// Returns [`Error::NeedBytes`] when the buffer is too short.
  pub fn put_ub8(&mut self, value: u64) -> Result<()> {
    if value <= u64::from(u32::MAX) {
      return self.put_ub4(value as u32);
    }
    self.put_u8(8)?;
    self.put_u64(value)
  }

  /// Appends one TTC `SB2`.
  ///
  /// # Errors
  ///
  /// Returns [`Error::NeedBytes`] when the buffer is too short.
  pub fn put_sb2(&mut self, value: i16) -> Result<()> {
    let sign = if value < 0 { 0x80 } else { 0 };
    let magnitude = value.unsigned_abs();
    if magnitude == 0 {
      return self.put_u8(0);
    }
    if magnitude <= 0xff {
      self.put_u8(1 | sign)?;
      return self.put_u8(magnitude as u8);
    }
    self.put_u8(2 | sign)?;
    self.put_u16(magnitude)
  }

  /// Appends the TTC length prefix followed by `src`.
  ///
  /// # Errors
  ///
  /// Returns [`Error::TtcFieldTooLarge`] when a chunk cannot fit a `UB4`, or
  /// [`Error::NeedBytes`] when the buffer is too short.
  pub fn put_bytes_with_length(&mut self, src: &[u8]) -> Result<()> {
    if src.len() <= TNS_MAX_SHORT_LENGTH {
      self.put_u8(src.len() as u8)?;
      return self.put_bytes(src);
    }
    self.put_u8(TNS_LONG_LENGTH_INDICATOR)?;
    for chunk in src.chunks(TNS_CHUNK_SIZE) {
      self
        .put_ub4(u32::try_from(chunk.len()).map_err(|_| Error::TtcFieldTooLarge(chunk.len()))?)?;
      self.put_bytes(chunk)?;
    }
    Ok(())
  }

  /// Appends the `UB4` total length, the short length and `src`.
  ///
  /// # Errors
  ///
  /// Returns the failures of [`Self::put_ub4`] and
  /// [`Self::put_bytes_with_length`].
  pub fn put_bytes_with_two_lengths(&mut self, src: &[u8]) -> Result<()> {
    let total = u32::try_from(src.len()).map_err(|_| Error::TtcFieldTooLarge(src.len()))?;
    self.put_ub4(total)?;
    self.put_bytes_with_length(src)
  }

  /// Appends `src` verbatim.
  ///
  /// # Errors
  ///
  /// Returns [`Error::NeedBytes`] when the slice cannot hold `src`.
  pub fn put_bytes(&mut self, src: &[u8]) -> Result<()> {
    let available = self.remaining();
    let end = self.pos.checked_add(src.len()).ok_or(Error::NeedBytes {
      need: src.len(),
      got: available,
    })?;
    let dst = self.buf.get_mut(self.pos..end).ok_or(Error::NeedBytes {
      need: src.len(),
      got: available,
    })?;
    dst.copy_from_slice(src);
    self.pos = end;
    Ok(())
  }

  /// Bytes written, which is the slice offset after this writer.
  #[inline]
  #[must_use]
  pub const fn finish(self) -> usize {
    self.pos
  }
}

/// Lengths TTC never uses for a universal integer.
#[inline]
const fn ub_width_error(width: usize) -> &'static str {
  match width {
    3 => "TTC integer width 3",
    5 => "TTC integer width 5",
    6 => "TTC integer width 6",
    7 => "TTC integer width 7",
    _ => "TTC integer width out of range",
  }
}
