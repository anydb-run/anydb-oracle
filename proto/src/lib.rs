//! Oracle TNS Thin wire protocol.
//!
//! The crate is a pure slice codec for the Oracle Net envelope and the TTC
//! messages it carries. It performs no IO and holds no transport state:
//!
//! - [`TnsHeader`], [`TnsDataPacket`] and [`TnsKind`] describe the versioned
//!   TNS header and the packet kinds.
//! - [`ConnectPacket`], [`AcceptPacket`], [`RefusePacket`] and
//!   [`RedirectPacket`] cover the handshake with independent wire layouts.
//! - [`ConnectDescriptor`] parses the `DESCRIPTION`/`ADDRESS`/`CONNECT_DATA`
//!   grammar.
//! - [`ttc`] contains the TTC message codecs for negotiation, authentication,
//!   execution, large objects, rows and errors.
//! - [`value`] contains `NUMBER`, `DATE`, `TIMESTAMP`, `ROWID` and locator
//!   codecs.
//! - [`logon`] implements the `O5LOGON` and `O7LOGON` password proofs.

#![cfg_attr(docsrs, feature(doc_cfg))]
#![forbid(unsafe_code)]

mod buf;
mod connect;
pub mod crypto;
mod descriptor;
mod error;
mod logon;
mod packet;
pub mod ttc;
pub mod value;

use anydb_base::EngineKind;
pub use buf::{Reader, Writer};
pub use connect::{
  ACCEPT_HEADER_LEN, ACCEPT_TRAILER_LEN, AcceptPacket, Address, CONNECT_DATA_OFFSET,
  CONNECT_HEADER_LEN, ConnectData, ConnectDescriptor, ConnectHeader, ConnectPacket, RedirectPacket,
  RefusePacket, TNS_ACCEPT_FLAG_CHECK_OOB, TNS_ACCEPT_FLAG_FAST_AUTH,
  TNS_ACCEPT_FLAG_HAS_END_OF_RESPONSE, TNS_CONNECT_FLAGS_CHECK_OOB, TNS_CONNECT_FLAGS_EZTLS_TCP,
  TNS_CONNECT_FLAGS_EZTLS_TCPS, TNS_GSO_CAN_RECV_ATTENTION, TNS_GSO_DONT_CARE, TNS_NSI_NA_DISABLED,
  TNS_NSI_NA_REQUIRED, TNS_NSI_SUPPORT_SECURITY_RENEG, UserAtOrg, decode_redirect, decode_refuse,
  encode_redirect, encode_refuse, parse_user_at_org, split_service_name,
};
pub use crypto::AesKey;
pub use error::{Error, Result};
pub use logon::{
  LOGON_SALT_LEN, O5_PASSWORD_HASH_LEN, O5_SESSION_KEY_LEN, O7_PASSWORD_HASH_LEN,
  O7_PASSWORD_KEY_LEN, O7_SESSION_KEY_LEN, O7_SPEEDY_SALT, combine_session_key,
  decrypt_password_proof, decrypt_session_key, encrypt_password, encrypt_session_key,
  encrypt_speedy_key, hex_decode, o5_client_session, o5_password_hash, o5_server_session,
  o7_password_hash, o7_password_key, o7_session_key, verify_o5_proof,
};
pub use packet::{
  MAX_TNS_CONNECT_DATA, MAX_TNS_PACKET, TNS_ABORT, TNS_ACCEPT, TNS_ACK, TNS_CHARSET_AL32UTF8,
  TNS_CONNECT, TNS_CONTROL, TNS_DATA, TNS_DATA_FLAGS_BEGIN_PIPELINE, TNS_DATA_FLAGS_END_OF_REQUEST,
  TNS_DATA_FLAGS_END_OF_RESPONSE, TNS_DATA_FLAGS_EOF, TNS_DATA_HEADER_LEN, TNS_DEFAULT_SDU,
  TNS_DEFAULT_TDU, TNS_ENCODING_CONV_LENGTH, TNS_ENCODING_MULTI_BYTE, TNS_HEADER_LEN,
  TNS_LONG_LENGTH_INDICATOR, TNS_MARKER, TNS_MARKER_TYPE_BREAK, TNS_MARKER_TYPE_INTERRUPT,
  TNS_MARKER_TYPE_RESET, TNS_MAX_LONG_LENGTH, TNS_MAX_SHORT_LENGTH, TNS_NULL,
  TNS_PACKET_FLAG_REDIRECT, TNS_PACKET_FLAG_TLS_RENEG, TNS_PROTOCOL_CHARACTERISTICS, TNS_REDIRECT,
  TNS_REFUSE, TNS_RESEND, TNS_VERSION_315, TNS_VERSION_COMPAT, TNS_VERSION_DESIRED,
  TNS_VERSION_MIN_ACCEPTED, TNS_VERSION_MIN_END_OF_RESPONSE, TNS_VERSION_MIN_LARGE_SDU,
  TNS_VERSION_MIN_OOB_CHECK, TNS_VERSION_MINIMUM, TnsDataPacket, TnsHeader, TnsKind, TnsLen,
  TnsPacket, encode_packet, fragment_into, fragment_into_version, split_packet,
  split_packet_bounded, split_packet_checked, split_packet_kind, split_packet_version,
  write_packet, write_packet_version,
};
pub use ttc::{
  AUTH_FLAG_SESSKEY, AuthKeyValue, AuthPhaseOne, AuthPhaseTwo, BindRow, ControlRequest, DATA_TYPES,
  DataTypeDef, DataTypeNegotiation, Dty, ExecuteRequest, LobOp, OER_SQLSTATE_LEN, OerError,
  ProtocolRequest, ProtocolResponse, Row, RowSet, TNS_AUTH_MODE_LOGON, TNS_AUTH_MODE_WITH_PASSWORD,
  TNS_EXEC_FLAGS_SCROLLABLE, TNS_EXEC_OPTION_BIND, TNS_EXEC_OPTION_DEFINE, TNS_EXEC_OPTION_EXECUTE,
  TNS_EXEC_OPTION_FETCH, TNS_EXEC_OPTION_PARSE, TNS_FUNC_AUTH_PHASE_ONE, TNS_FUNC_AUTH_PHASE_TWO,
  TNS_FUNC_CLOSE_CURSORS, TNS_FUNC_COMMIT, TNS_FUNC_EXECUTE, TNS_FUNC_FETCH, TNS_FUNC_LOB_OP,
  TNS_FUNC_LOGOFF, TNS_FUNC_PING, TNS_FUNC_REEXECUTE, TNS_FUNC_REEXECUTE_AND_FETCH,
  TNS_FUNC_ROLLBACK, TNS_LOB_OP_CLOSE, TNS_LOB_OP_CREATE_TEMP, TNS_LOB_OP_GET_LENGTH,
  TNS_LOB_OP_OPEN, TNS_LOB_OP_READ, TNS_LOB_OP_WRITE, TNS_MSG_TYPE_DATA_TYPES,
  TNS_MSG_TYPE_END_OF_RESPONSE, TNS_MSG_TYPE_ERROR, TNS_MSG_TYPE_FUNCTION, TNS_MSG_TYPE_PROTOCOL,
  TNS_MSG_TYPE_RENEGOTIATE, TNS_MSG_TYPE_ROW_DATA, TNS_TYPE_REP_ORACLE, TNS_TYPE_REP_UNIVERSAL,
  TNS_VERIFIER_TYPE_11G_2, TNS_VERIFIER_TYPE_12C, TransactionRequest, TtcFunction, TtcMsgKind,
};
pub use value::{
  LobLocator, LocatorInfo, NUMBER_MAX_BYTES, OracleDate, OracleTimestamp, ROWID_BASE64_ALPHABET,
  ROWID_STRING_LEN, Rowid, decode_number, encode_number,
};

/// Engine discriminant served by this protocol.
pub const ENGINE: EngineKind = EngineKind::Oracle;

/// Default listener port of the Oracle engine.
pub const DEFAULT_PORT: u16 = ENGINE.default_port();
