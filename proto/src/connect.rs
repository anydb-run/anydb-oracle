//! TNS connect handshake: `CONNECT`, `ACCEPT`, `REFUSE` and `REDIRECT`.
//!
//! The four packet kinds have independent wire layouts. `CONNECT` carries a
//! 66-byte fixed block after the eight-byte TNS header; its descriptor offset
//! is therefore 74 from the start of the packet.

use core::str::from_utf8;

pub use crate::descriptor::ConnectDescriptor;
use crate::{
  Error, MAX_TNS_CONNECT_DATA, Reader, Result, TNS_DEFAULT_SDU, TNS_DEFAULT_TDU, TNS_HEADER_LEN,
  TNS_PROTOCOL_CHARACTERISTICS, TNS_VERSION_DESIRED, TNS_VERSION_MINIMUM, TnsHeader, TnsKind,
  Writer,
  descriptor::{SexpNode, field},
  split_packet_kind, write_packet,
};

/// Fixed `CONNECT` block length after the TNS header.
pub const CONNECT_HEADER_LEN: usize = 66;
/// Offset of the connect descriptor from the start of the packet.
pub const CONNECT_DATA_OFFSET: u16 = (TNS_HEADER_LEN + CONNECT_HEADER_LEN) as u16;
/// Fixed `ACCEPT` block length without the version 318 trailer.
pub const ACCEPT_HEADER_LEN: usize = 28;
/// `ACCEPT` trailer length read from version 318 onwards.
pub const ACCEPT_TRAILER_LEN: usize = 9;
/// Redirect payload starts with a two-byte length prefix.
pub const REDIRECT_LEN_PREFIX: usize = 2;

/// Client does not care which service handles the connection.
pub const TNS_GSO_DONT_CARE: u16 = 0x0001;
/// Client can receive out-of-band attention.
pub const TNS_GSO_CAN_RECV_ATTENTION: u16 = 0x0400;
/// Native network encryption is required.
pub const TNS_NSI_NA_REQUIRED: u8 = 0x10;
/// Native network encryption is disabled.
pub const TNS_NSI_NA_DISABLED: u8 = 0x04;
/// Client supports security renegotiation.
pub const TNS_NSI_SUPPORT_SECURITY_RENEG: u8 = 0x80;
/// Client asks the server to check out-of-band breaks.
pub const TNS_CONNECT_FLAGS_CHECK_OOB: u32 = 0x0000_0001;
/// End-to-end TLS was requested over a TCP address.
pub const TNS_CONNECT_FLAGS_EZTLS_TCP: u32 = 0x0001_0000;
/// End-to-end TLS was requested over a TCPS address.
pub const TNS_CONNECT_FLAGS_EZTLS_TCPS: u32 = 0x0002_0000;

/// Server accepts out-of-band attention.
pub const TNS_ACCEPT_FLAG_CHECK_OOB: u32 = 0x0000_0001;
/// Server supports fast authentication.
pub const TNS_ACCEPT_FLAG_FAST_AUTH: u32 = 0x1000_0000;
/// Server supports the end-of-response marker.
pub const TNS_ACCEPT_FLAG_HAS_END_OF_RESPONSE: u32 = 0x0200_0000;

/// Fixed `CONNECT` block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConnectHeader {
  /// Highest protocol version the client supports.
  pub version: u16,
  /// Oldest protocol version the client supports.
  pub version_min: u16,
  /// Service option bits.
  pub service_options: u16,
  /// Session data unit.
  pub sdu: u16,
  /// Session data unit repeated in the legacy field.
  pub sdu_legacy: u16,
  /// Native protocol characteristics.
  pub protocol_characteristics: u16,
  /// Line turnaround value.
  pub line_turnaround: u16,
  /// Constant value one.
  pub value_of_1: u16,
  /// Length of the connect descriptor.
  pub connect_data_len: u16,
  /// Offset of the connect descriptor from the start of the packet.
  pub connect_data_offset: u16,
  /// Maximum receivable data.
  pub max_receive: u32,
  /// Native service interface flags.
  pub nsi_flags: u8,
  /// Native service interface flags repeated.
  pub nsi_flags_2: u8,
  /// First large session data unit.
  pub sdu_large: u32,
  /// Large transmission data unit.
  pub tdu_large: u32,
  /// First connect flag word.
  pub connect_flags_1: u32,
  /// Second connect flag word.
  pub connect_flags_2: u32,
}

impl Default for ConnectHeader {
  fn default() -> Self {
    Self {
      version: TNS_VERSION_DESIRED,
      version_min: TNS_VERSION_MINIMUM,
      service_options: TNS_GSO_DONT_CARE | TNS_GSO_CAN_RECV_ATTENTION,
      sdu: TNS_DEFAULT_SDU,
      sdu_legacy: TNS_DEFAULT_SDU,
      protocol_characteristics: TNS_PROTOCOL_CHARACTERISTICS,
      line_turnaround: 0,
      value_of_1: 1,
      connect_data_len: 0,
      connect_data_offset: CONNECT_DATA_OFFSET,
      max_receive: 0,
      nsi_flags: TNS_NSI_SUPPORT_SECURITY_RENEG | TNS_NSI_NA_DISABLED,
      nsi_flags_2: TNS_NSI_SUPPORT_SECURITY_RENEG | TNS_NSI_NA_DISABLED,
      sdu_large: u32::from(TNS_DEFAULT_SDU),
      tdu_large: u32::from(TNS_DEFAULT_TDU),
      connect_flags_1: 0,
      connect_flags_2: TNS_CONNECT_FLAGS_CHECK_OOB,
    }
  }
}

impl ConnectHeader {
  /// Wire length of the fixed block.
  pub const WIRE_LEN: usize = CONNECT_HEADER_LEN;

  /// Encodes the block into the first [`Self::WIRE_LEN`] bytes of `out`.
  ///
  /// # Errors
  ///
  /// Returns [`Error::NeedBytes`] when `out` is too short.
  pub fn encode_into(&self, out: &mut [u8]) -> Result<()> {
    let mut writer = Writer::new(out);
    for value in [
      self.version,
      self.version_min,
      self.service_options,
      self.sdu,
      self.sdu_legacy,
      self.protocol_characteristics,
      self.line_turnaround,
      self.value_of_1,
      self.connect_data_len,
      self.connect_data_offset,
    ] {
      writer.put_u16(value)?;
    }
    writer.put_u32(self.max_receive)?;
    writer.put_u8(self.nsi_flags)?;
    writer.put_u8(self.nsi_flags_2)?;
    for _ in 0..3 {
      writer.put_u64(0)?;
    }
    writer.put_u32(self.sdu_large)?;
    writer.put_u32(self.tdu_large)?;
    writer.put_u32(self.connect_flags_1)?;
    writer.put_u32(self.connect_flags_2)?;
    Ok(())
  }

  /// Decodes the block from the bytes following the TNS header.
  ///
  /// # Errors
  ///
  /// Returns [`Error::NeedBytes`] when `buf` is shorter than the block or
  /// [`Error::BadConnectOffset`] when the descriptor offset points inside it.
  pub fn decode(buf: &[u8]) -> Result<Self> {
    let mut reader = Reader::new(buf);
    let version = reader.get_u16()?;
    let version_min = reader.get_u16()?;
    let service_options = reader.get_u16()?;
    let sdu = reader.get_u16()?;
    let sdu_legacy = reader.get_u16()?;
    let protocol_characteristics = reader.get_u16()?;
    let line_turnaround = reader.get_u16()?;
    let value_of_1 = reader.get_u16()?;
    let connect_data_len = reader.get_u16()?;
    let connect_data_offset = reader.get_u16()?;
    let max_receive = reader.get_u32()?;
    let nsi_flags = reader.get_u8()?;
    let nsi_flags_2 = reader.get_u8()?;
    for _ in 0..3 {
      reader.get_u64()?;
    }
    let sdu_large = reader.get_u32()?;
    let tdu_large = reader.get_u32()?;
    let connect_flags_1 = reader.get_u32()?;
    let connect_flags_2 = reader.get_u32()?;
    if usize::from(connect_data_offset) < CONNECT_DATA_OFFSET as usize {
      return Err(Error::BadConnectOffset(connect_data_offset));
    }
    Ok(Self {
      version,
      version_min,
      service_options,
      sdu,
      sdu_legacy,
      protocol_characteristics,
      line_turnaround,
      value_of_1,
      connect_data_len,
      connect_data_offset,
      max_receive,
      nsi_flags,
      nsi_flags_2,
      sdu_large,
      tdu_large,
      connect_flags_1,
      connect_flags_2,
    })
  }
}

/// `CONNECT` packet carrying a client descriptor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConnectPacket<'a> {
  /// Fixed handshake block.
  pub header: ConnectHeader,
  /// Connect descriptor bytes.
  pub connect_data: &'a [u8],
}

impl<'a> ConnectPacket<'a> {
  /// Builds a connect packet around `connect_data`.
  ///
  /// # Errors
  ///
  /// Returns [`Error::ConnectDataTooLarge`] when the descriptor exceeds the
  /// wire ceiling.
  pub fn new(connect_data: &'a [u8]) -> Result<Self> {
    let len = u16::try_from(connect_data.len())
      .map_err(|_| Error::ConnectDataTooLarge(connect_data.len()))?;
    if connect_data.len() > MAX_TNS_CONNECT_DATA {
      return Err(Error::ConnectDataTooLarge(connect_data.len()));
    }
    let header = ConnectHeader {
      connect_data_len: len,
      ..ConnectHeader::default()
    };
    Ok(Self {
      header,
      connect_data,
    })
  }

  /// Appends the packet to `out`.
  ///
  /// # Errors
  ///
  /// Returns the block or packet bound failure.
  pub fn encode_into(&self, out: &mut Vec<u8>) -> Result<()> {
    let total = TNS_HEADER_LEN + CONNECT_HEADER_LEN + self.connect_data.len();
    let start = out.len();
    out.resize(start + TNS_HEADER_LEN, 0);
    let mut fixed = [0_u8; CONNECT_HEADER_LEN];
    self.header.encode_into(&mut fixed)?;
    out.extend_from_slice(&fixed);
    out.extend_from_slice(self.connect_data);
    let header = TnsHeader::new(TnsKind::Connect.as_u8(), total as u32);
    header.encode(&mut out[start..start + TNS_HEADER_LEN])?;
    Ok(())
  }

  /// Decodes one complete `CONNECT` packet.
  ///
  /// # Errors
  ///
  /// Returns the packet, block or descriptor bound failure.
  pub fn decode(buf: &'a [u8]) -> Result<Self> {
    let (_, payload) = split_packet_kind(buf, TnsKind::Connect)?;
    let fixed = payload.get(..CONNECT_HEADER_LEN).ok_or(Error::NeedBytes {
      need: CONNECT_HEADER_LEN,
      got: payload.len(),
    })?;
    let header = ConnectHeader::decode(fixed)?;
    let start = usize::from(header.connect_data_offset)
      .checked_sub(TNS_HEADER_LEN)
      .ok_or(Error::BadConnectOffset(header.connect_data_offset))?;
    let len = usize::from(header.connect_data_len);
    if len > MAX_TNS_CONNECT_DATA {
      return Err(Error::ConnectDataTooLarge(len));
    }
    let end = start
      .checked_add(len)
      .ok_or(Error::MalformedPacket("connect data range overflows"))?;
    let connect_data = payload.get(start..end).ok_or(Error::MalformedPacket(
      "connect data range exceeds the packet payload",
    ))?;
    Ok(Self {
      header,
      connect_data,
    })
  }
}

/// `ACCEPT` packet returned during the handshake.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AcceptPacket {
  /// Protocol version the server selected.
  pub version: u16,
  /// Protocol option bits.
  pub protocol_options: u16,
  /// First flag byte.
  pub flags1: u8,
  /// Negotiated session data unit.
  pub sdu: u32,
  /// Second flag word, present from version 318 onwards.
  pub flags2: Option<u32>,
}

impl Default for AcceptPacket {
  fn default() -> Self {
    Self {
      version: TNS_VERSION_DESIRED,
      protocol_options: TNS_GSO_DONT_CARE,
      flags1: 0,
      sdu: u32::from(TNS_DEFAULT_SDU),
      flags2: Some(0),
    }
  }
}

impl AcceptPacket {
  /// Whether the server supports fast authentication.
  #[inline]
  #[must_use]
  pub fn supports_fast_auth(&self) -> bool {
    self
      .flags2
      .is_some_and(|flags| flags & TNS_ACCEPT_FLAG_FAST_AUTH != 0)
  }

  /// Whether the server supports the end-of-response marker.
  #[inline]
  #[must_use]
  pub fn supports_end_of_response(&self) -> bool {
    self
      .flags2
      .is_some_and(|flags| flags & TNS_ACCEPT_FLAG_HAS_END_OF_RESPONSE != 0)
  }

  /// Appends the packet to `out`.
  ///
  /// # Errors
  ///
  /// Returns the packet bound failure.
  pub fn encode_into(&self, out: &mut Vec<u8>) -> Result<()> {
    let mut payload = Vec::with_capacity(ACCEPT_HEADER_LEN + ACCEPT_TRAILER_LEN);
    payload.extend_from_slice(&self.version.to_be_bytes());
    payload.extend_from_slice(&self.protocol_options.to_be_bytes());
    payload.resize(payload.len() + 10, 0);
    payload.push(self.flags1);
    payload.resize(payload.len() + 9, 0);
    payload.extend_from_slice(&self.sdu.to_be_bytes());
    if let Some(flags2) = self.flags2 {
      payload.resize(payload.len() + 5, 0);
      payload.extend_from_slice(&flags2.to_be_bytes());
    }
    write_packet(TnsKind::Accept, &payload, out)
  }

  /// Decodes one complete `ACCEPT` packet.
  ///
  /// # Errors
  ///
  /// Returns the packet, kind or truncation failure.
  pub fn decode(buf: &[u8]) -> Result<Self> {
    let (_, payload) = split_packet_kind(buf, TnsKind::Accept)?;
    let mut reader = Reader::new(payload);
    let version = reader.get_u16()?;
    let protocol_options = reader.get_u16()?;
    reader.get_bytes(10)?;
    let flags1 = reader.get_u8()?;
    reader.get_bytes(9)?;
    let sdu = reader.get_u32()?;
    let flags2 = if version >= crate::TNS_VERSION_MIN_OOB_CHECK {
      reader.get_bytes(5)?;
      Some(reader.get_u32()?)
    } else {
      None
    };
    if !reader.is_empty() {
      return Err(Error::MalformedPacket("ACCEPT carries trailing bytes"));
    }
    Ok(Self {
      version,
      protocol_options,
      flags1,
      sdu,
      flags2,
    })
  }
}

/// `REFUSE` packet closing the handshake without a session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RefusePacket<'a> {
  /// Null-terminated listener message.
  pub message: &'a [u8],
}

impl<'a> RefusePacket<'a> {
  /// Builds a refuse packet around `message`.
  #[inline]
  #[must_use]
  pub const fn new(message: &'a [u8]) -> Self {
    Self { message }
  }

  /// Appends the packet to `out`.
  ///
  /// # Errors
  ///
  /// Returns the packet bound failure.
  pub fn encode_into(&self, out: &mut Vec<u8>) -> Result<()> {
    write_packet(TnsKind::Refuse, self.message, out)
  }

  /// Decodes one complete `REFUSE` packet.
  ///
  /// # Errors
  ///
  /// Returns the packet or kind failure.
  pub fn decode(buf: &'a [u8]) -> Result<Self> {
    let (_, body) = split_packet_kind(buf, TnsKind::Refuse)?;
    Ok(Self { message: body })
  }

  /// Oracle listener error code embedded as `(ERR=xxxxx)`.
  #[must_use]
  pub fn error_code(&self) -> Option<u32> {
    let text = from_utf8(self.message).ok()?;
    let start = text.find("(ERR=")? + 5;
    let end = text[start..].find(')')? + start;
    text[start..end].parse().ok()
  }
}

/// `REDIRECT` packet pointing the client at another listener.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RedirectPacket<'a> {
  /// Redirect descriptor.
  pub data: &'a [u8],
}

impl<'a> RedirectPacket<'a> {
  /// Builds a redirect packet around `data`.
  #[inline]
  #[must_use]
  pub const fn new(data: &'a [u8]) -> Self {
    Self { data }
  }

  /// Appends the packet to `out`.
  ///
  /// # Errors
  ///
  /// Returns [`Error::TtcFieldTooLarge`] when the descriptor does not fit its
  /// length prefix, or the packet bound failure.
  pub fn encode_into(&self, out: &mut Vec<u8>) -> Result<()> {
    let len =
      u16::try_from(self.data.len()).map_err(|_| Error::TtcFieldTooLarge(self.data.len()))?;
    let mut payload = Vec::with_capacity(REDIRECT_LEN_PREFIX + self.data.len());
    payload.extend_from_slice(&len.to_be_bytes());
    payload.extend_from_slice(self.data);
    write_packet(TnsKind::Redirect, &payload, out)
  }

  /// Decodes one complete `REDIRECT` packet.
  ///
  /// # Errors
  ///
  /// Returns the packet, kind, truncation or trailing-length failure.
  pub fn decode(buf: &'a [u8]) -> Result<Self> {
    let (_, body) = split_packet_kind(buf, TnsKind::Redirect)?;
    let mut reader = Reader::new(body);
    let len = usize::from(reader.get_u16()?);
    let data = reader.get_bytes(len)?;
    if !reader.is_empty() {
      return Err(Error::MalformedPacket("REDIRECT carries trailing bytes"));
    }
    Ok(Self { data })
  }
}

/// Appends a `REFUSE` packet carrying `reason` to `out`.
///
/// # Errors
///
/// Returns the packet bound failure.
pub fn encode_refuse(reason: &[u8], out: &mut Vec<u8>) -> Result<()> {
  RefusePacket::new(reason).encode_into(out)
}

/// Decodes the reason carried by a `REFUSE` packet.
///
/// # Errors
///
/// Returns the packet or kind failure.
pub fn decode_refuse(buf: &[u8]) -> Result<&[u8]> {
  Ok(RefusePacket::decode(buf)?.message)
}

/// Appends a `REDIRECT` packet carrying a descriptor to `out`.
///
/// # Errors
///
/// Returns the packet bound failure.
pub fn encode_redirect(descriptor: &[u8], out: &mut Vec<u8>) -> Result<()> {
  RedirectPacket::new(descriptor).encode_into(out)
}

/// Decodes the descriptor carried by a `REDIRECT` packet.
///
/// # Errors
///
/// Returns the packet, kind or truncation failure.
pub fn decode_redirect(buf: &[u8]) -> Result<&[u8]> {
  Ok(RedirectPacket::decode(buf)?.data)
}

/// One `ADDRESS` entry of a connect descriptor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Address<'a> {
  /// Transport protocol such as `TCP` or `TCPS`.
  pub protocol: Option<&'a str>,
  /// Listener host name.
  pub host: Option<&'a str>,
  /// Listener port.
  pub port: Option<u16>,
  /// Service name from a shared listener.
  pub service: Option<&'a str>,
}

impl<'a> Address<'a> {
  /// Whether this address requires TLS.
  #[inline]
  #[must_use]
  pub fn is_tls(&self) -> bool {
    matches!(self.protocol, Some(protocol) if protocol.eq_ignore_ascii_case("TCPS"))
  }

  pub(crate) fn from_node(node: &SexpNode<'a>) -> Result<Self> {
    let port = field(node, "PORT")
      .map(|raw| {
        raw
          .parse::<u16>()
          .map_err(|_| Error::BadDescriptor("invalid ADDRESS PORT"))
      })
      .transpose()?;
    Ok(Self {
      protocol: field(node, "PROTOCOL"),
      host: field(node, "HOST"),
      port,
      service: field(node, "SERVICE"),
    })
  }
}

/// Parsed `CONNECT_DATA` section.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConnectData<'a> {
  /// Raw `SERVICE_NAME` value.
  pub service_name: Option<&'a str>,
  /// Oracle system identifier.
  pub sid: Option<&'a str>,
  /// Server mode such as `DEDICATED` or `SHARED`.
  pub server: Option<&'a str>,
  /// Org prefix of `<org>/<pdb>`.
  pub org: Option<&'a str>,
  /// Pluggable database suffix of `<org>/<pdb>`.
  pub pdb: Option<&'a str>,
}

impl<'a> ConnectData<'a> {
  pub(crate) fn from_node(node: &SexpNode<'a>) -> Self {
    let service_name = field(node, "SERVICE_NAME");
    let (org, pdb) = match service_name {
      Some(name) => {
        let (org, pdb) = split_service_name(name);
        (Some(org), pdb)
      }
      None => (None, None),
    };
    Self {
      service_name,
      sid: field(node, "SID"),
      server: field(node, "SERVER"),
      org,
      pdb,
    }
  }
}

/// Splits `<org>/<pdb>` into its org and optional database.
#[inline]
#[must_use]
pub fn split_service_name(name: &str) -> (&str, Option<&str>) {
  match name.split_once('/') {
    Some((org, pdb)) if !org.is_empty() && !pdb.is_empty() => (org, Some(pdb)),
    _ => (name, None),
  }
}

/// Login name split into its user and optional org.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UserAtOrg<'a> {
  /// Oracle user.
  pub user: &'a str,
  /// Org suffix, absent for a deployment-default login.
  pub org: Option<&'a str>,
}

/// Parses `user@org` without allocating.
///
/// # Errors
///
/// Returns [`Error::BadLogin`] for an empty user or org component.
pub fn parse_user_at_org(raw: &str) -> Result<UserAtOrg<'_>> {
  let raw = raw.trim();
  if raw.is_empty() {
    return Err(Error::BadLogin("empty login name"));
  }
  match raw.rsplit_once('@') {
    Some((user, org)) => {
      if user.is_empty() {
        return Err(Error::BadLogin("empty user"));
      }
      if org.is_empty() {
        return Err(Error::BadLogin("empty org"));
      }
      Ok(UserAtOrg {
        user,
        org: Some(org),
      })
    }
    None => Ok(UserAtOrg {
      user: raw,
      org: None,
    }),
  }
}
