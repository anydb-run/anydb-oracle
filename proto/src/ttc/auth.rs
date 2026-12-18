//! Authentication phase one and two key/value messages.
//!
//! Phase one announces the terminal, program, machine, process id and
//! operating-system user. Phase two carries the session key, password proof or
//! token and the session attributes. Every field is a key/value pair with two
//! length prefixes and a flag word.

use crate::{
  Error, Reader, Result,
  packet::{TNS_CHUNK_SIZE, TNS_LONG_LENGTH_INDICATOR, TNS_MAX_SHORT_LENGTH},
  ttc::function::{TtcFunction, read_function_header, write_function_header},
};

/// Verifier type of an 11g release 1 password.
pub const TNS_VERIFIER_TYPE_11G_1: u32 = 0xb152;
/// Verifier type of an 11g release 2 password.
pub const TNS_VERIFIER_TYPE_11G_2: u32 = 0x1b25;
/// Verifier type of a 12c password.
pub const TNS_VERIFIER_TYPE_12C: u32 = 0x4815;

/// Logon authentication mode.
pub const TNS_AUTH_MODE_LOGON: u32 = 0x0000_0001;
/// Change-password authentication mode.
pub const TNS_AUTH_MODE_CHANGE_PASSWORD: u32 = 0x0000_0002;
/// `SYSDBA` authentication mode.
pub const TNS_AUTH_MODE_SYSDBA: u32 = 0x0000_0020;
/// `SYSOPER` authentication mode.
pub const TNS_AUTH_MODE_SYSOPER: u32 = 0x0000_0040;
/// Password-based authentication mode.
pub const TNS_AUTH_MODE_WITH_PASSWORD: u32 = 0x0000_0100;
/// `SYSASM` authentication mode.
pub const TNS_AUTH_MODE_SYSASM: u32 = 0x0040_0000;
/// `SYSBKP` authentication mode.
pub const TNS_AUTH_MODE_SYSBKP: u32 = 0x0100_0000;
/// `SYSDGD` authentication mode.
pub const TNS_AUTH_MODE_SYSDGD: u32 = 0x0200_0000;
/// `SYSKMT` authentication mode.
pub const TNS_AUTH_MODE_SYSKMT: u32 = 0x0400_0000;
/// `SYSRAC` authentication mode.
pub const TNS_AUTH_MODE_SYSRAC: u32 = 0x0800_0000;

/// Key/value flag asking the server to keep `AUTH_SESSKEY` as a session key.
pub const AUTH_FLAG_SESSKEY: u32 = 1;

/// One authentication key/value pair.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AuthKeyValue<'a> {
  /// Key name.
  pub key: &'a [u8],
  /// Value bytes.
  pub value: &'a [u8],
  /// Pair flags.
  pub flags: u32,
}

impl<'a> AuthKeyValue<'a> {
  /// Builds a pair.
  #[inline]
  #[must_use]
  pub const fn new(key: &'a [u8], value: &'a [u8], flags: u32) -> Self {
    Self { key, value, flags }
  }
}

/// Authentication phase one message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthPhaseOne<'a> {
  /// Login name, empty for external authentication.
  pub user: &'a [u8],
  /// Authentication mode bits.
  pub auth_mode: u32,
  /// Terminal, program, machine, pid and operating-system user pairs.
  pub key_value_li: Vec<AuthKeyValue<'a>>,
  /// Packet sequence number.
  pub seq_num: u8,
}

impl<'a> AuthPhaseOne<'a> {
  /// Appends the message to `out`.
  ///
  /// # Errors
  ///
  /// Returns [`Error::TtcFieldTooLarge`] when a pair does not fit its prefix.
  pub fn encode_into(&self, out: &mut Vec<u8>) -> Result<()> {
    write_function_header(out, TtcFunction::AUTH_PHASE_ONE, self.seq_num, 0);
    write_auth_body(out, self.user, self.auth_mode, &self.key_value_li)
  }

  /// Decodes one phase one message.
  ///
  /// # Errors
  ///
  /// Returns [`Error::BadFunction`] for another opcode or a truncation and
  /// framing failure.
  pub fn decode(buf: &'a [u8]) -> Result<(Self, usize)> {
    let decoded = decode_auth(buf, TtcFunction::AUTH_PHASE_ONE)?;
    Ok((
      Self {
        user: decoded.user,
        auth_mode: decoded.auth_mode,
        key_value_li: decoded.key_value_li,
        seq_num: decoded.seq_num,
      },
      decoded.consumed,
    ))
  }
}

/// Authentication phase two message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthPhaseTwo<'a> {
  /// Login name.
  pub user: &'a [u8],
  /// Authentication mode bits.
  pub auth_mode: u32,
  /// Session key, password, token and session attribute pairs.
  pub key_value_li: Vec<AuthKeyValue<'a>>,
  /// Packet sequence number.
  pub seq_num: u8,
}

impl<'a> AuthPhaseTwo<'a> {
  /// Appends the message to `out`.
  ///
  /// # Errors
  ///
  /// Returns [`Error::TtcFieldTooLarge`] when a pair does not fit its prefix.
  pub fn encode_into(&self, out: &mut Vec<u8>) -> Result<()> {
    write_function_header(out, TtcFunction::AUTH_PHASE_TWO, self.seq_num, 0);
    write_auth_body(out, self.user, self.auth_mode, &self.key_value_li)
  }

  /// Decodes one phase two message.
  ///
  /// # Errors
  ///
  /// Returns [`Error::BadFunction`] for another opcode or a truncation and
  /// framing failure.
  pub fn decode(buf: &'a [u8]) -> Result<(Self, usize)> {
    let decoded = decode_auth(buf, TtcFunction::AUTH_PHASE_TWO)?;
    Ok((
      Self {
        user: decoded.user,
        auth_mode: decoded.auth_mode,
        key_value_li: decoded.key_value_li,
        seq_num: decoded.seq_num,
      },
      decoded.consumed,
    ))
  }
}

/// One server authentication parameter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AuthServerParam<'a> {
  /// Parameter name.
  pub key: &'a [u8],
  /// Parameter value.
  pub value: &'a [u8],
  /// Verifier type, present only for `AUTH_VFR_DATA`.
  pub verifier_type: Option<u32>,
}

/// Server authentication parameters returned by one phase.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AuthServerParams<'a> {
  /// Parameters in wire order.
  pub param_li: Vec<AuthServerParam<'a>>,
}

impl<'a> AuthServerParams<'a> {
  /// Decodes the `u16` parameter count and every pair.
  ///
  /// # Errors
  ///
  /// Returns a truncation failure when a parameter is incomplete.
  pub fn decode(buf: &'a [u8]) -> Result<(Self, usize)> {
    let mut reader = Reader::new(buf);
    let cnt = usize::from(reader.get_u16()?);
    let mut param_li = Vec::with_capacity(cnt);
    for _ in 0..cnt {
      let key = reader.get_bytes_with_length()?;
      let value = reader.get_bytes_with_length()?;
      let verifier_type = if key == b"AUTH_VFR_DATA" {
        Some(reader.get_ub4()?)
      } else {
        reader.get_ub4()?;
        None
      };
      param_li.push(AuthServerParam {
        key,
        value,
        verifier_type,
      });
    }
    Ok((Self { param_li }, reader.position()))
  }

  /// Value of the first parameter named `key`.
  #[must_use]
  pub fn get(&self, key: &[u8]) -> Option<&'a [u8]> {
    self
      .param_li
      .iter()
      .find(|param| param.key == key)
      .map(|param| param.value)
  }

  /// Verifier type returned with `AUTH_VFR_DATA`.
  #[must_use]
  pub fn verifier_type(&self) -> Option<u32> {
    self
      .param_li
      .iter()
      .find(|param| param.key == b"AUTH_VFR_DATA")
      .and_then(|param| param.verifier_type)
  }
}

/// Appends the server parameters for a phase one or two response.
///
/// # Errors
///
/// Returns [`Error::TtcFieldTooLarge`] when a pair does not fit its prefix.
pub fn encode_server_params(out: &mut Vec<u8>, param_li: &[AuthKeyValue<'_>]) -> Result<()> {
  let cnt = u16::try_from(param_li.len()).map_err(|_| Error::TtcFieldTooLarge(param_li.len()))?;
  out.extend_from_slice(&cnt.to_be_bytes());
  for param in param_li {
    write_two_lengths(out, param.key)?;
    write_two_lengths(out, param.value)?;
    write_ub4(out, param.flags);
  }
  Ok(())
}

fn write_auth_body(
  out: &mut Vec<u8>,
  user: &[u8],
  auth_mode: u32,
  key_value_li: &[AuthKeyValue<'_>],
) -> Result<()> {
  let has_user = u8::from(!user.is_empty());
  out.push(has_user);
  write_ub4(
    out,
    u32::try_from(user.len()).map_err(|_| Error::TtcFieldTooLarge(user.len()))?,
  );
  write_ub4(out, auth_mode);
  out.push(1);
  let cnt =
    u32::try_from(key_value_li.len()).map_err(|_| Error::TtcFieldTooLarge(key_value_li.len()))?;
  write_ub4(out, cnt);
  out.push(1);
  out.push(1);
  if has_user == 1 {
    write_short_or_long(out, user)?;
  }
  for pair in key_value_li {
    write_two_lengths(out, pair.key)?;
    write_two_lengths(out, pair.value)?;
    write_ub4(out, pair.flags);
  }
  Ok(())
}

struct DecodedAuth<'a> {
  user: &'a [u8],
  auth_mode: u32,
  key_value_li: Vec<AuthKeyValue<'a>>,
  seq_num: u8,
  consumed: usize,
}

fn decode_auth<'a>(buf: &'a [u8], expected: TtcFunction) -> Result<DecodedAuth<'a>> {
  let (function, seq_num, _token, head) = read_function_header(buf)?;
  if function != expected {
    return Err(Error::BadFunction(function.as_u8()));
  }
  let mut reader = Reader::new(&buf[head..]);
  let has_user = reader.get_u8()?;
  let user_len = reader.get_ub4()?;
  let auth_mode = reader.get_ub4()?;
  reader.get_u8()?;
  let cnt = reader.get_ub4()?;
  reader.get_u8()?;
  reader.get_u8()?;
  let user = if has_user == 1 {
    let user = reader.get_bytes_with_length()?;
    if user.len() as u32 != user_len {
      return Err(Error::MalformedPacket("AUTH user length mismatch"));
    }
    user
  } else {
    &[]
  };
  let mut key_value_li = Vec::with_capacity(cnt as usize);
  for _ in 0..cnt {
    let key = reader.get_bytes_with_two_lengths()?;
    let value = reader.get_bytes_with_two_lengths()?;
    let flags = reader.get_ub4()?;
    key_value_li.push(AuthKeyValue::new(key, value, flags));
  }
  Ok(DecodedAuth {
    user,
    auth_mode,
    key_value_li,
    seq_num,
    consumed: head + reader.position(),
  })
}

fn write_two_lengths(out: &mut Vec<u8>, src: &[u8]) -> Result<()> {
  write_ub4(
    out,
    u32::try_from(src.len()).map_err(|_| Error::TtcFieldTooLarge(src.len()))?,
  );
  write_short_or_long(out, src)
}

fn write_short_or_long(out: &mut Vec<u8>, src: &[u8]) -> Result<()> {
  if src.len() <= TNS_MAX_SHORT_LENGTH {
    out.push(src.len() as u8);
    out.extend_from_slice(src);
    return Ok(());
  }
  out.push(TNS_LONG_LENGTH_INDICATOR);
  for chunk in src.chunks(TNS_CHUNK_SIZE) {
    write_ub4(
      out,
      u32::try_from(chunk.len()).map_err(|_| Error::TtcFieldTooLarge(chunk.len()))?,
    );
    out.extend_from_slice(chunk);
  }
  Ok(())
}

fn write_ub4(out: &mut Vec<u8>, value: u32) {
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
