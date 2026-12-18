//! First-packet protocol discrimination for the shared 1521 listener.
//!
//! A TNS client starts with a CONNECT packet whose kind byte sits at offset 4,
//! while an IvorySQL/PostgreSQL client starts with a v3 StartupMessage or an
//! SSLRequest whose protocol word sits at offset 4. The listener reads one
//! eight-byte prefix, classifies it exactly and never guesses from later bytes.

use anydb_oracle_proto::TNS_CONNECT;

use crate::error::Error;

/// PostgreSQL v3 `StartupMessage` protocol word.
pub const PG_PROTOCOL_V3: u32 = 0x0003_0000;

/// PostgreSQL `SSLRequest` protocol word.
pub const PG_SSL_REQUEST: u32 = 0x04d2_162f;

/// PostgreSQL `GSSENCRequest` protocol word.
pub const PG_GSSENC_REQUEST: u32 = 0x04d2_162e;

/// Wire protocol selected by the first packet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WireProtocol {
  /// Oracle Net / TNS with TTC payloads.
  Tns,
  /// PostgreSQL v3 frontend/backend protocol.
  Pg,
}

impl WireProtocol {
  /// Stable byte used by the dehydrated idle overlay.
  #[inline]
  pub const fn as_u8(self) -> u8 {
    match self {
      Self::Tns => 1,
      Self::Pg => 2,
    }
  }

  /// Decodes the overlay byte.
  #[inline]
  pub const fn from_u8(raw: u8) -> Option<Self> {
    match raw {
      1 => Some(Self::Tns),
      2 => Some(Self::Pg),
      _ => None,
    }
  }
}

/// Classifies the first eight bytes of a connection.
///
/// # Errors
///
/// Returns a protocol error for an unknown first packet or an impossible TNS
/// length. The caller closes the socket instead of trying a second protocol.
pub fn classify(prefix: &[u8]) -> Result<WireProtocol, Error> {
  if prefix.len() < 8 {
    return Err(Error::Protocol("first packet is shorter than eight bytes"));
  }
  if prefix[4] == TNS_CONNECT {
    let total = u32::from_be_bytes([prefix[0], prefix[1], prefix[2], prefix[3]]) as usize;
    if total < 8 {
      return Err(Error::Protocol("TNS connect packet length is invalid"));
    }
    return Ok(WireProtocol::Tns);
  }
  let word = u32::from_be_bytes([prefix[4], prefix[5], prefix[6], prefix[7]]);
  if matches!(word, PG_PROTOCOL_V3 | PG_SSL_REQUEST | PG_GSSENC_REQUEST) {
    return Ok(WireProtocol::Pg);
  }
  Err(Error::Protocol("unknown first packet protocol"))
}
