//! Oracle Net packet envelope: versioned header, packet kinds and SDU
//! fragmentation.
//!
//! A TNS packet starts with an eight-byte header. From protocol version 315
//! the first four bytes are a big-endian total length; older peers carry a
//! 16-bit length followed by a 16-bit packet checksum. DATA packets append a
//! two-byte data flag word, so their fixed header is ten bytes.

use core::mem::size_of;

use zerocopy::{
  FromBytes, Immutable, IntoBytes, KnownLayout, Unaligned,
  byteorder::big_endian::{U16, U32},
};

use crate::{Error, Result};

/// Length of every TNS packet header.
pub const TNS_HEADER_LEN: usize = 8;

/// Fixed header length of a DATA packet.
pub const TNS_DATA_HEADER_LEN: usize = TNS_HEADER_LEN + 2;

/// Connect packet carrying the client handshake.
pub const TNS_CONNECT: u8 = 1;
/// Accept packet returned during the handshake.
pub const TNS_ACCEPT: u8 = 2;
/// Acknowledge packet.
pub const TNS_ACK: u8 = 3;
/// Refuse packet closing the handshake without a session.
pub const TNS_REFUSE: u8 = 4;
/// Redirect packet pointing the client at another listener.
pub const TNS_REDIRECT: u8 = 5;
/// Data packet carrying one or more TTC messages.
pub const TNS_DATA: u8 = 6;
/// Null keep-alive packet.
pub const TNS_NULL: u8 = 9;
/// Abort packet terminating the connection immediately.
pub const TNS_ABORT: u8 = 10;
/// Resend packet asking the peer to retransmit.
pub const TNS_RESEND: u8 = 11;
/// Marker packet used for break and reset.
pub const TNS_MARKER: u8 = 12;
/// Control packet carrying in-band notifications or resets.
pub const TNS_CONTROL: u8 = 14;

/// Packet flag marking a redirect payload.
pub const TNS_PACKET_FLAG_REDIRECT: u8 = 0x04;
/// Packet flag marking a TLS renegotiation.
pub const TNS_PACKET_FLAG_TLS_RENEG: u8 = 0x08;

/// DATA flag marking the first packet of a pipelined request.
pub const TNS_DATA_FLAGS_BEGIN_PIPELINE: u16 = 0x1000;
/// DATA flag marking the end of a request.
pub const TNS_DATA_FLAGS_END_OF_REQUEST: u16 = 0x0800;
/// DATA flag marking the end of a response.
pub const TNS_DATA_FLAGS_END_OF_RESPONSE: u16 = 0x2000;
/// DATA flag marking the final packet of a stream.
pub const TNS_DATA_FLAGS_EOF: u16 = 0x0040;

/// Marker type for a break request.
pub const TNS_MARKER_TYPE_BREAK: u8 = 1;
/// Marker type for a reset request.
pub const TNS_MARKER_TYPE_RESET: u8 = 2;
/// Marker type for an interrupt request.
pub const TNS_MARKER_TYPE_INTERRUPT: u8 = 3;

/// Default session data unit negotiated by Oracle clients.
pub const TNS_DEFAULT_SDU: u16 = 8192;
/// Default transmission data unit negotiated by Oracle clients.
pub const TNS_DEFAULT_TDU: u16 = 32_767;
/// Protocol version that first negotiates 32-bit TNS lengths and large SDU.
pub const TNS_VERSION_MIN_LARGE_SDU: u16 = 315;
/// Protocol version that first negotiates 32-bit TNS lengths.
pub const TNS_VERSION_315: u16 = 315;
/// Oldest protocol version Oracle clients accept from a server.
pub const TNS_VERSION_MIN_ACCEPTED: u16 = 315;
/// Protocol version that first carries the ACCEPT `flags2` word.
pub const TNS_VERSION_MIN_OOB_CHECK: u16 = 318;
/// Protocol version that first carries the end-of-response flag.
pub const TNS_VERSION_MIN_END_OF_RESPONSE: u16 = 319;
/// Protocol version AnyDB advertises in the connect handshake.
pub const TNS_VERSION_DESIRED: u16 = 319;
/// Oldest protocol version AnyDB accepts.
pub const TNS_VERSION_MINIMUM: u16 = 300;
/// Alias of [`TNS_VERSION_MINIMUM`] kept for the connect header.
pub const TNS_VERSION_COMPAT: u16 = TNS_VERSION_MINIMUM;
/// Oracle character set identifier for `AL32UTF8`.
pub const TNS_CHARSET_AL32UTF8: u16 = 873;
/// Oracle encoding flag for a multi-byte character set.
pub const TNS_ENCODING_MULTI_BYTE: u8 = 0x01;
/// Oracle encoding flag for conversion-length semantics.
pub const TNS_ENCODING_CONV_LENGTH: u8 = 0x02;
/// Native protocol characteristics advertised by Oracle clients.
pub const TNS_PROTOCOL_CHARACTERISTICS: u16 = 0x4f98;
/// Largest byte string a single TTC length byte can announce.
pub const TNS_MAX_SHORT_LENGTH: usize = 252;
/// TTC length byte that introduces one or more `UB4` chunk lengths.
pub const TNS_LONG_LENGTH_INDICATOR: u8 = 254;
/// Largest chunk a long TTC byte string carries.
pub const TNS_CHUNK_SIZE: usize = 32_767;
/// Maximum length of a long column value.
pub const TNS_MAX_LONG_LENGTH: u32 = 0x7fff_ffff;
/// Absolute ceiling of one reassembled TNS/TTC payload.
pub const MAX_TNS_PACKET: usize = 2 * 1024 * 1024;
/// Absolute ceiling of one connect descriptor.
pub const MAX_TNS_CONNECT_DATA: usize = 64 * 1024;

/// Fixed big-endian wire layout of a modern TNS header.
#[repr(C)]
#[derive(FromBytes, Immutable, IntoBytes, KnownLayout, Unaligned)]
struct TnsHeaderWire {
  total_len: U32,
  kind: u8,
  flags: u8,
  header_checksum: U16,
}

const _: [(); TNS_HEADER_LEN] = [(); size_of::<TnsHeaderWire>()];

/// Total wire length of one TNS packet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct TnsLen(pub u32);

impl TnsLen {
  /// Raw 32-bit length.
  #[inline]
  #[must_use]
  pub const fn get(self) -> u32 {
    self.0
  }
}

impl From<u16> for TnsLen {
  #[inline]
  fn from(value: u16) -> Self {
    Self(u32::from(value))
  }
}

impl From<u32> for TnsLen {
  #[inline]
  fn from(value: u32) -> Self {
    Self(value)
  }
}

impl From<usize> for TnsLen {
  #[inline]
  fn from(value: usize) -> Self {
    Self(value as u32)
  }
}

impl From<i32> for TnsLen {
  #[inline]
  fn from(value: i32) -> Self {
    Self(value as u32)
  }
}

impl PartialEq<u32> for TnsLen {
  #[inline]
  fn eq(&self, other: &u32) -> bool {
    self.0 == *other
  }
}

impl From<TnsLen> for usize {
  #[inline]
  fn from(value: TnsLen) -> Self {
    value.0 as usize
  }
}

impl From<TnsLen> for u32 {
  #[inline]
  fn from(value: TnsLen) -> Self {
    value.0
  }
}

/// Discriminant of every packet kind this codec understands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TnsKind {
  /// Client handshake.
  Connect,
  /// Server handshake response.
  Accept,
  /// Acknowledge.
  Ack,
  /// Handshake refusal.
  Refuse,
  /// Redirect to another listener.
  Redirect,
  /// TTC payload.
  Data,
  /// Keep-alive.
  Null,
  /// Immediate abort.
  Abort,
  /// Retransmission request.
  Resend,
  /// Break or reset marker.
  Marker,
  /// Control message.
  Control,
}

impl TnsKind {
  /// Wire discriminant of this packet kind.
  #[inline]
  #[must_use]
  pub const fn as_u8(self) -> u8 {
    match self {
      Self::Connect => TNS_CONNECT,
      Self::Accept => TNS_ACCEPT,
      Self::Ack => TNS_ACK,
      Self::Refuse => TNS_REFUSE,
      Self::Redirect => TNS_REDIRECT,
      Self::Data => TNS_DATA,
      Self::Null => TNS_NULL,
      Self::Abort => TNS_ABORT,
      Self::Resend => TNS_RESEND,
      Self::Marker => TNS_MARKER,
      Self::Control => TNS_CONTROL,
    }
  }

  /// Decodes a wire discriminant, rejecting kinds TNS does not define.
  #[inline]
  #[must_use]
  pub const fn from_u8(raw: u8) -> Option<Self> {
    match raw {
      TNS_CONNECT => Some(Self::Connect),
      TNS_ACCEPT => Some(Self::Accept),
      TNS_ACK => Some(Self::Ack),
      TNS_REFUSE => Some(Self::Refuse),
      TNS_REDIRECT => Some(Self::Redirect),
      TNS_DATA => Some(Self::Data),
      TNS_NULL => Some(Self::Null),
      TNS_ABORT => Some(Self::Abort),
      TNS_RESEND => Some(Self::Resend),
      TNS_MARKER => Some(Self::Marker),
      TNS_CONTROL => Some(Self::Control),
      _ => None,
    }
  }

  /// Whether this packet carries TTC data.
  #[inline]
  #[must_use]
  pub const fn is_data(self) -> bool {
    matches!(self, Self::Data)
  }
}

/// TNS packet header.
///
/// The wire meaning of the first four bytes depends on the negotiated
/// protocol version. [`Self::encode`] and [`Self::parse`] use
/// [`TNS_VERSION_DESIRED`]; use the `_version` variants for an older peer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TnsHeader {
  /// Total byte length of the packet, including the header.
  pub total_len: TnsLen,
  /// Packet checksum, zero on peers at or above version 315.
  pub checksum: u16,
  /// Packet type discriminant such as [`TNS_DATA`].
  pub kind: u8,
  /// Packet flags.
  pub flags: u8,
  /// Header checksum, zero when checksums are disabled.
  pub header_checksum: u16,
}

impl TnsHeader {
  /// Builds an unchecked, checksum-free header of `kind` spanning
  /// `total_len` bytes, header included.
  #[inline]
  #[must_use]
  pub fn new(kind: u8, total_len: impl Into<TnsLen>) -> Self {
    Self {
      total_len: total_len.into(),
      checksum: 0,
      kind,
      flags: 0,
      header_checksum: 0,
    }
  }

  /// Builds a header whose payload is exactly `payload_len` bytes long.
  ///
  /// # Errors
  ///
  /// Returns [`Error::PacketTooLarge`] when the packet exceeds
  /// [`MAX_TNS_PACKET`].
  pub fn for_payload(kind: TnsKind, payload_len: usize) -> Result<Self> {
    let head = if kind.is_data() {
      TNS_DATA_HEADER_LEN
    } else {
      TNS_HEADER_LEN
    };
    let total_len = head.checked_add(payload_len).ok_or(Error::PacketTooLarge {
      len: usize::MAX,
      max: MAX_TNS_PACKET,
    })?;
    if total_len > MAX_TNS_PACKET {
      return Err(Error::PacketTooLarge {
        len: total_len,
        max: MAX_TNS_PACKET,
      });
    }
    Ok(Self::new(kind.as_u8(), total_len as u32))
  }

  /// Byte length of the payload following this header.
  #[inline]
  #[must_use]
  pub const fn payload_len(&self) -> usize {
    let head = if self.kind == TNS_DATA {
      TNS_DATA_HEADER_LEN
    } else {
      TNS_HEADER_LEN
    };
    (self.total_len.0 as usize).saturating_sub(head)
  }

  /// Whether this packet carries TTC data.
  #[inline]
  #[must_use]
  pub const fn is_data(&self) -> bool {
    self.kind == TNS_DATA
  }

  /// Packet kind, or `None` when the discriminant is unknown.
  #[inline]
  #[must_use]
  pub const fn packet_kind(&self) -> Option<TnsKind> {
    TnsKind::from_u8(self.kind)
  }

  /// Decodes a header at the desired protocol version.
  ///
  /// # Errors
  ///
  /// Returns [`Error::ShortHeader`] when fewer than [`TNS_HEADER_LEN`] bytes
  /// are available or [`Error::BadLength`] when the declared packet length
  /// cannot cover the header.
  pub fn parse(buf: &[u8]) -> Result<Self> {
    Self::parse_version(buf, TNS_VERSION_DESIRED)
  }

  /// Decodes a header at `version`.
  ///
  /// # Errors
  ///
  /// Returns [`Error::ShortHeader`] when fewer than [`TNS_HEADER_LEN`] bytes
  /// are available or [`Error::BadLength`] when the declared packet length
  /// cannot cover the header.
  pub fn parse_version(buf: &[u8], version: u16) -> Result<Self> {
    let (wire, _) =
      TnsHeaderWire::ref_from_prefix(buf).map_err(|_| Error::ShortHeader(buf.len()))?;
    let raw = wire.total_len.get();
    let total_len = if version >= TNS_VERSION_MIN_LARGE_SDU {
      raw
    } else {
      // The legacy layout stores the length in the high half.
      raw >> 16
    };
    if (total_len as usize) < TNS_HEADER_LEN {
      return Err(Error::BadLength(total_len));
    }
    Ok(Self {
      total_len: TnsLen(total_len),
      checksum: if version >= TNS_VERSION_MIN_LARGE_SDU {
        0
      } else {
        (wire.total_len.get() & 0xffff) as u16
      },
      kind: wire.kind,
      flags: wire.flags,
      header_checksum: wire.header_checksum.get(),
    })
  }

  /// Encodes this header at the desired protocol version.
  ///
  /// # Errors
  ///
  /// Returns [`Error::ShortHeader`] when `out` cannot hold a header, or
  /// [`Error::BadLength`] when [`Self::total_len`] cannot cover the header.
  pub fn encode(self, out: &mut [u8]) -> Result<()> {
    self.encode_version(out, TNS_VERSION_DESIRED)
  }

  /// Encodes this header at `version`.
  ///
  /// # Errors
  ///
  /// Returns [`Error::ShortHeader`] when `out` cannot hold a header, or
  /// [`Error::BadLength`] when [`Self::total_len`] cannot cover the header.
  pub fn encode_version(self, out: &mut [u8], version: u16) -> Result<()> {
    let head = if self.kind == TNS_DATA {
      TNS_DATA_HEADER_LEN
    } else {
      TNS_HEADER_LEN
    };
    if usize::from(self.total_len) < head {
      return Err(Error::BadLength(self.total_len.get()));
    }
    let total_len = self.total_len.get();
    let raw = if version >= TNS_VERSION_MIN_LARGE_SDU {
      total_len
    } else {
      ((total_len & 0xffff) << 16) | u32::from(self.checksum)
    };
    let wire = TnsHeaderWire {
      total_len: U32::new(raw),
      kind: self.kind,
      flags: self.flags,
      header_checksum: U16::new(self.header_checksum),
    };
    let available = out.len();
    wire
      .write_to_prefix(out)
      .map_err(|_| Error::ShortHeader(available))
  }
}

/// One decoded TNS packet borrowing its payload from the input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TnsPacket<'a> {
  /// Decoded header.
  pub header: TnsHeader,
  /// Payload following the fixed header, including data flags for DATA.
  pub body: &'a [u8],
}

impl<'a> TnsPacket<'a> {
  /// Decodes one complete packet and validates its kind.
  ///
  /// # Errors
  ///
  /// Returns the header, truncation or unknown-kind failure.
  pub fn decode(buf: &'a [u8]) -> Result<Self> {
    let (header, body) = split_packet_checked(buf)?;
    Ok(Self { header, body })
  }
}

/// One decoded DATA packet with its data flag word.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TnsDataPacket<'a> {
  /// Decoded header.
  pub header: TnsHeader,
  /// Data flags carried after the eight-byte header.
  pub data_flags: u16,
  /// TTC payload.
  pub body: &'a [u8],
}

impl<'a> TnsDataPacket<'a> {
  /// Decodes one complete DATA packet at `version`.
  ///
  /// # Errors
  ///
  /// Returns the header, kind, truncation or size failure.
  pub fn decode(buf: &'a [u8], version: u16) -> Result<Self> {
    let header = TnsHeader::parse_version(buf, version)?;
    if header.kind != TNS_DATA {
      return Err(Error::BadPacketType(header.kind));
    }
    let total = usize::from(header.total_len);
    if total > MAX_TNS_PACKET {
      return Err(Error::PacketTooLarge {
        len: total,
        max: MAX_TNS_PACKET,
      });
    }
    let raw = buf
      .get(TNS_HEADER_LEN..total)
      .ok_or(Error::TruncatedPacket {
        need: total,
        got: buf.len(),
      })?;
    let (flags, body) = raw.split_first_chunk::<2>().ok_or(Error::NeedBytes {
      need: 2,
      got: raw.len(),
    })?;
    Ok(Self {
      header,
      data_flags: u16::from_be_bytes(*flags),
      body,
    })
  }
}

/// Splits one complete TNS packet into its header and payload.
///
/// The payload starts after the eight-byte header. A DATA packet therefore
/// still carries its two-byte data flag word at the front of `body`; use
/// [`TnsDataPacket`] when the flags must be separated.
///
/// # Errors
///
/// Returns [`Error::ShortHeader`] when `buf` is shorter than a header,
/// [`Error::BadLength`] when the declared length cannot cover the header, or
/// [`Error::TruncatedPacket`] when the declared packet is incomplete.
pub fn split_packet(buf: &[u8]) -> Result<(TnsHeader, &[u8])> {
  split_packet_version(buf, TNS_VERSION_DESIRED)
}

/// Splits one TNS packet interpreted at `version`.
///
/// # Errors
///
/// Same as [`split_packet`].
pub fn split_packet_version(buf: &[u8], version: u16) -> Result<(TnsHeader, &[u8])> {
  let header = TnsHeader::parse_version(buf, version)?;
  let end = usize::from(header.total_len);
  let body = buf.get(TNS_HEADER_LEN..end).ok_or(Error::TruncatedPacket {
    need: end,
    got: buf.len(),
  })?;
  Ok((header, body))
}

/// Splits one packet and rejects kinds the TNS envelope does not define.
///
/// # Errors
///
/// Adds [`Error::BadPacketType`] and [`Error::PacketTooLarge`] to the failures
/// of [`split_packet`].
pub fn split_packet_checked(buf: &[u8]) -> Result<(TnsHeader, &[u8])> {
  let (header, body) = split_packet_bounded(buf, MAX_TNS_PACKET)?;
  if TnsKind::from_u8(header.kind).is_none() {
    return Err(Error::BadPacketType(header.kind));
  }
  Ok((header, body))
}

/// Splits one packet and enforces an explicit total-length ceiling.
///
/// # Errors
///
/// Adds [`Error::PacketTooLarge`] to the failures of [`split_packet`].
pub fn split_packet_bounded(buf: &[u8], max_len: usize) -> Result<(TnsHeader, &[u8])> {
  let header = TnsHeader::parse(buf)?;
  let total_len = usize::from(header.total_len);
  if total_len > max_len {
    return Err(Error::PacketTooLarge {
      len: total_len,
      max: max_len,
    });
  }
  let body = buf
    .get(TNS_HEADER_LEN..total_len)
    .ok_or(Error::TruncatedPacket {
      need: total_len,
      got: buf.len(),
    })?;
  Ok((header, body))
}

/// Splits one packet of an expected kind.
///
/// # Errors
///
/// Adds [`Error::BadPacketType`] to the failures of [`split_packet_checked`].
pub fn split_packet_kind(buf: &[u8], kind: TnsKind) -> Result<(TnsHeader, &[u8])> {
  let (header, body) = split_packet_checked(buf)?;
  if header.kind != kind.as_u8() {
    return Err(Error::BadPacketType(header.kind));
  }
  Ok((header, body))
}

/// Appends one TNS packet with `payload` to `out`.
///
/// DATA packets receive a zero data flag word.
///
/// # Errors
///
/// Returns [`Error::PacketTooLarge`] when `payload` cannot fit one packet.
pub fn write_packet(kind: TnsKind, payload: &[u8], out: &mut Vec<u8>) -> Result<()> {
  write_packet_version(kind, 0, payload, TNS_VERSION_DESIRED, out)
}

/// Appends one TNS packet at `version` with explicit `data_flags`.
///
/// # Errors
///
/// Returns [`Error::PacketTooLarge`] when `payload` cannot fit one packet.
pub fn write_packet_version(
  kind: TnsKind,
  data_flags: u16,
  payload: &[u8],
  version: u16,
  out: &mut Vec<u8>,
) -> Result<()> {
  let head = if kind.is_data() {
    TNS_DATA_HEADER_LEN
  } else {
    TNS_HEADER_LEN
  };
  let total = head + payload.len();
  if total > MAX_TNS_PACKET || total > u32::MAX as usize {
    return Err(Error::PacketTooLarge {
      len: total,
      max: MAX_TNS_PACKET,
    });
  }
  let header = TnsHeader::new(kind.as_u8(), total);
  let start = out.len();
  out.resize(start + total, 0);
  let slot = &mut out[start..];
  header.encode_version(&mut slot[..TNS_HEADER_LEN], version)?;
  if kind.is_data() {
    slot[TNS_HEADER_LEN..TNS_DATA_HEADER_LEN].copy_from_slice(&data_flags.to_be_bytes());
    slot[TNS_DATA_HEADER_LEN..].copy_from_slice(payload);
  } else {
    slot[TNS_HEADER_LEN..].copy_from_slice(payload);
  }
  Ok(())
}

/// Allocates the wire encoding of one TNS packet.
///
/// # Errors
///
/// Returns the same failures as [`write_packet`].
pub fn encode_packet(kind: TnsKind, payload: &[u8]) -> Result<Vec<u8>> {
  let mut out = Vec::with_capacity(TNS_DATA_HEADER_LEN + payload.len());
  write_packet(kind, payload, &mut out)?;
  Ok(out)
}

/// Splits one payload into DATA packets no larger than `sdu` and appends them.
///
/// Returns the number of packets written. An empty payload writes nothing.
///
/// # Errors
///
/// Returns [`Error::BadSdu`] for an unusable SDU, or the failures of
/// [`write_packet_version`].
pub fn fragment_into(
  kind: TnsKind,
  payload: &[u8],
  sdu: usize,
  out: &mut Vec<u8>,
) -> Result<usize> {
  fragment_into_version(kind, payload, sdu, TNS_VERSION_DESIRED, out)
}

/// Version-aware variant of [`fragment_into`].
///
/// # Errors
///
/// Same as [`fragment_into`].
pub fn fragment_into_version(
  kind: TnsKind,
  payload: &[u8],
  sdu: usize,
  version: u16,
  out: &mut Vec<u8>,
) -> Result<usize> {
  let head = if kind.is_data() {
    TNS_DATA_HEADER_LEN
  } else {
    TNS_HEADER_LEN
  };
  if sdu <= head || sdu > MAX_TNS_PACKET {
    return Err(Error::BadSdu(sdu));
  }
  let chunk_len = sdu - head;
  let mut cnt = 0;
  for chunk in payload.chunks(chunk_len) {
    write_packet_version(kind, 0, chunk, version, out)?;
    cnt += 1;
  }
  Ok(cnt)
}
