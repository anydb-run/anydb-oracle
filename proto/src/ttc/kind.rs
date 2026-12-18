//! TTC message type bytes.
//!
//! TTC messages are concatenated inside the TNS DATA payload. Each message
//! starts with its type byte; there is no per-message length prefix, so the
//! decoder reads the fields defined for that type.

/// Version and capability negotiation.
pub const TNS_MSG_TYPE_PROTOCOL: u8 = 1;
/// Data type negotiation.
pub const TNS_MSG_TYPE_DATA_TYPES: u8 = 2;
/// Remote function call.
pub const TNS_MSG_TYPE_FUNCTION: u8 = 3;
/// Oracle error diagnostic.
pub const TNS_MSG_TYPE_ERROR: u8 = 4;
/// Row metadata.
pub const TNS_MSG_TYPE_ROW_HEADER: u8 = 6;
/// Row values.
pub const TNS_MSG_TYPE_ROW_DATA: u8 = 7;
/// Session parameter.
pub const TNS_MSG_TYPE_PARAMETER: u8 = 8;
/// Execution status.
pub const TNS_MSG_TYPE_STATUS: u8 = 9;
/// IO vector.
pub const TNS_MSG_TYPE_IO_VECTOR: u8 = 11;
/// Object access control.
pub const TNS_MSG_TYPE_OAC: u8 = 13;
/// Large object chunk.
pub const TNS_MSG_TYPE_LOB_DATA: u8 = 14;
/// Oracle warning diagnostic.
pub const TNS_MSG_TYPE_WARNING: u8 = 15;
/// Describe information.
pub const TNS_MSG_TYPE_DESCRIBE_INFO: u8 = 16;
/// Piggybacked call.
pub const TNS_MSG_TYPE_PIGGYBACK: u8 = 17;
/// Flush out binds request.
pub const TNS_MSG_TYPE_FLUSH_OUT_BINDS: u8 = 19;
/// Bit vector.
pub const TNS_MSG_TYPE_BIT_VECTOR: u8 = 21;
/// Server-side piggyback.
pub const TNS_MSG_TYPE_SERVER_SIDE_PIGGYBACK: u8 = 23;
/// One-way function call.
pub const TNS_MSG_TYPE_ONEWAY_FN: u8 = 26;
/// Implicit result set.
pub const TNS_MSG_TYPE_IMPLICIT_RESULTSET: u8 = 27;
/// Renegotiation request.
pub const TNS_MSG_TYPE_RENEGOTIATE: u8 = 28;
/// End-of-response marker.
pub const TNS_MSG_TYPE_END_OF_RESPONSE: u8 = 29;
/// Token.
pub const TNS_MSG_TYPE_TOKEN: u8 = 33;
/// Fast authentication.
pub const TNS_MSG_TYPE_FAST_AUTH: u8 = 34;

/// Kind of one TTC message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TtcMsgKind {
  /// Version and capability negotiation.
  Protocol,
  /// Data type negotiation.
  DataType,
  /// Remote function call.
  Function,
  /// Oracle error diagnostic.
  Error,
  /// Row metadata.
  RowHeader,
  /// Row values.
  RowData,
  /// Session parameter.
  Parameter,
  /// Execution status.
  Status,
  /// IO vector.
  IoVector,
  /// Object access control.
  Oac,
  /// Large object chunk.
  LobData,
  /// Oracle warning diagnostic.
  Warning,
  /// Describe information.
  DescribeInfo,
  /// Piggybacked call.
  Piggyback,
  /// Flush out binds request.
  FlushOutBinds,
  /// Bit vector.
  BitVector,
  /// Server-side piggyback.
  ServerSidePiggyback,
  /// One-way function call.
  OnewayFunction,
  /// Implicit result set.
  ImplicitResultSet,
  /// Renegotiation request.
  Renegotiate,
  /// End-of-response marker.
  EndOfResponse,
  /// Token.
  Token,
  /// Fast authentication.
  FastAuth,
}

impl TtcMsgKind {
  /// Wire discriminant of this message kind.
  #[inline]
  #[must_use]
  pub const fn as_u8(self) -> u8 {
    match self {
      Self::Protocol => TNS_MSG_TYPE_PROTOCOL,
      Self::DataType => TNS_MSG_TYPE_DATA_TYPES,
      Self::Function => TNS_MSG_TYPE_FUNCTION,
      Self::Error => TNS_MSG_TYPE_ERROR,
      Self::RowHeader => TNS_MSG_TYPE_ROW_HEADER,
      Self::RowData => TNS_MSG_TYPE_ROW_DATA,
      Self::Parameter => TNS_MSG_TYPE_PARAMETER,
      Self::Status => TNS_MSG_TYPE_STATUS,
      Self::IoVector => TNS_MSG_TYPE_IO_VECTOR,
      Self::Oac => TNS_MSG_TYPE_OAC,
      Self::LobData => TNS_MSG_TYPE_LOB_DATA,
      Self::Warning => TNS_MSG_TYPE_WARNING,
      Self::DescribeInfo => TNS_MSG_TYPE_DESCRIBE_INFO,
      Self::Piggyback => TNS_MSG_TYPE_PIGGYBACK,
      Self::FlushOutBinds => TNS_MSG_TYPE_FLUSH_OUT_BINDS,
      Self::BitVector => TNS_MSG_TYPE_BIT_VECTOR,
      Self::ServerSidePiggyback => TNS_MSG_TYPE_SERVER_SIDE_PIGGYBACK,
      Self::OnewayFunction => TNS_MSG_TYPE_ONEWAY_FN,
      Self::ImplicitResultSet => TNS_MSG_TYPE_IMPLICIT_RESULTSET,
      Self::Renegotiate => TNS_MSG_TYPE_RENEGOTIATE,
      Self::EndOfResponse => TNS_MSG_TYPE_END_OF_RESPONSE,
      Self::Token => TNS_MSG_TYPE_TOKEN,
      Self::FastAuth => TNS_MSG_TYPE_FAST_AUTH,
    }
  }

  /// Decodes a wire discriminant.
  #[inline]
  #[must_use]
  pub const fn from_u8(raw: u8) -> Option<Self> {
    match raw {
      TNS_MSG_TYPE_PROTOCOL => Some(Self::Protocol),
      TNS_MSG_TYPE_DATA_TYPES => Some(Self::DataType),
      TNS_MSG_TYPE_FUNCTION => Some(Self::Function),
      TNS_MSG_TYPE_ERROR => Some(Self::Error),
      TNS_MSG_TYPE_ROW_HEADER => Some(Self::RowHeader),
      TNS_MSG_TYPE_ROW_DATA => Some(Self::RowData),
      TNS_MSG_TYPE_PARAMETER => Some(Self::Parameter),
      TNS_MSG_TYPE_STATUS => Some(Self::Status),
      TNS_MSG_TYPE_IO_VECTOR => Some(Self::IoVector),
      TNS_MSG_TYPE_OAC => Some(Self::Oac),
      TNS_MSG_TYPE_LOB_DATA => Some(Self::LobData),
      TNS_MSG_TYPE_WARNING => Some(Self::Warning),
      TNS_MSG_TYPE_DESCRIBE_INFO => Some(Self::DescribeInfo),
      TNS_MSG_TYPE_PIGGYBACK => Some(Self::Piggyback),
      TNS_MSG_TYPE_FLUSH_OUT_BINDS => Some(Self::FlushOutBinds),
      TNS_MSG_TYPE_BIT_VECTOR => Some(Self::BitVector),
      TNS_MSG_TYPE_SERVER_SIDE_PIGGYBACK => Some(Self::ServerSidePiggyback),
      TNS_MSG_TYPE_ONEWAY_FN => Some(Self::OnewayFunction),
      TNS_MSG_TYPE_IMPLICIT_RESULTSET => Some(Self::ImplicitResultSet),
      TNS_MSG_TYPE_RENEGOTIATE => Some(Self::Renegotiate),
      TNS_MSG_TYPE_END_OF_RESPONSE => Some(Self::EndOfResponse),
      TNS_MSG_TYPE_TOKEN => Some(Self::Token),
      TNS_MSG_TYPE_FAST_AUTH => Some(Self::FastAuth),
      _ => None,
    }
  }
}
