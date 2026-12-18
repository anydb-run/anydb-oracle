//! Version and capability negotiation.
//!
//! The client sends a short protocol message: a version indicator followed by
//! the driver name. The server answers with its banner, character set, flag
//! byte, element list, format descriptor object and compile/runtime
//! capability bytes.

use crate::{Error, Reader, Result, TNS_CHARSET_AL32UTF8, ttc::kind::TNS_MSG_TYPE_PROTOCOL};

/// Protocol version marker meaning "8.1 and higher".
pub const TTC_PROTOCOL_VERSION: u8 = 6;

/// Client protocol request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProtocolRequest<'a> {
  /// Driver name as the client spells it.
  pub driver: &'a [u8],
}

impl<'a> ProtocolRequest<'a> {
  /// Builds a request announcing `driver`.
  #[inline]
  #[must_use]
  pub const fn new(driver: &'a [u8]) -> Self {
    Self { driver }
  }

  /// Appends the request to `out`.
  ///
  /// # Errors
  ///
  /// Returns [`Error::NeedBytes`] when the driver name cannot be written.
  pub fn encode_into(&self, out: &mut Vec<u8>) -> Result<()> {
    out.push(TNS_MSG_TYPE_PROTOCOL);
    out.push(TTC_PROTOCOL_VERSION);
    out.push(0);
    out.extend_from_slice(self.driver);
    out.push(0);
    Ok(())
  }

  /// Decodes one request and reports the bytes consumed.
  ///
  /// # Errors
  ///
  /// Returns [`Error::BadPacketType`] for another message or a truncation
  /// failure when the driver name is not null terminated.
  pub fn decode(buf: &'a [u8]) -> Result<(Self, usize)> {
    let mut reader = Reader::new(buf);
    let kind = reader.get_u8()?;
    if kind != TNS_MSG_TYPE_PROTOCOL {
      return Err(Error::BadPacketType(kind));
    }
    reader.get_u8()?;
    reader.get_u8()?;
    let driver = reader.get_null_terminated()?;
    Ok((Self { driver }, reader.position()))
  }
}

/// Server protocol response.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProtocolResponse<'a> {
  /// Server protocol version.
  pub server_version: u8,
  /// Null-terminated server banner without the terminator.
  pub banner: &'a [u8],
  /// Database character set identifier.
  pub charset_id: u16,
  /// Server flag byte.
  pub server_flags: u8,
  /// Format descriptor object.
  pub fdo: &'a [u8],
  /// Compile-time capability bytes.
  pub compile_caps: &'a [u8],
  /// Runtime capability bytes.
  pub runtime_caps: &'a [u8],
}

impl<'a> ProtocolResponse<'a> {
  /// Appends the response to `out`.
  ///
  /// # Errors
  ///
  /// Returns [`Error::NeedBytes`] when a field does not fit its prefix.
  pub fn encode_into(&self, out: &mut Vec<u8>) -> Result<()> {
    out.push(TNS_MSG_TYPE_PROTOCOL);
    out.push(self.server_version);
    out.push(0);
    out.extend_from_slice(self.banner);
    out.push(0);
    out.extend_from_slice(&self.charset_id.to_le_bytes());
    out.push(self.server_flags);
    out.extend_from_slice(&0_u16.to_le_bytes());
    let fdo_len =
      u16::try_from(self.fdo.len()).map_err(|_| Error::TtcFieldTooLarge(self.fdo.len()))?;
    out.extend_from_slice(&fdo_len.to_be_bytes());
    out.extend_from_slice(self.fdo);
    write_len_bytes(out, self.compile_caps)?;
    write_len_bytes(out, self.runtime_caps)?;
    Ok(())
  }

  /// Decodes one response and reports the bytes consumed.
  ///
  /// # Errors
  ///
  /// Returns [`Error::BadPacketType`] for another message or a truncation and
  /// framing failure for a malformed field.
  pub fn decode(buf: &'a [u8]) -> Result<(Self, usize)> {
    let mut reader = Reader::new(buf);
    let kind = reader.get_u8()?;
    if kind != TNS_MSG_TYPE_PROTOCOL {
      return Err(Error::BadPacketType(kind));
    }
    let server_version = reader.get_u8()?;
    reader.get_u8()?;
    let banner = reader.get_null_terminated()?;
    let mut charset = [0_u8; 2];
    charset.copy_from_slice(reader.get_bytes(2)?);
    let charset_id = u16::from_le_bytes(charset);
    let server_flags = reader.get_u8()?;
    let mut num_elem = [0_u8; 2];
    num_elem.copy_from_slice(reader.get_bytes(2)?);
    let num_elem = usize::from(u16::from_le_bytes(num_elem));
    reader.get_bytes(num_elem.checked_mul(5).ok_or(Error::BadTtcLength)?)?;
    let fdo_len = usize::from(reader.get_u16()?);
    let fdo = reader.get_bytes(fdo_len)?;
    let compile_caps = reader.get_bytes_with_length()?;
    let runtime_caps = reader.get_bytes_with_length()?;
    let consumed = reader.position();
    Ok((
      Self {
        server_version,
        banner,
        charset_id,
        server_flags,
        fdo,
        compile_caps,
        runtime_caps,
      },
      consumed,
    ))
  }
}

/// Default database character set advertised by AnyDB.
pub const PROTOCOL_CHARSET_ID: u16 = TNS_CHARSET_AL32UTF8;

fn write_len_bytes(out: &mut Vec<u8>, src: &[u8]) -> Result<()> {
  out.push(u8::try_from(src.len()).map_err(|_| Error::TtcFieldTooLarge(src.len()))?);
  out.extend_from_slice(src);
  Ok(())
}
