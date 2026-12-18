//! Oracle Net (TNS) handshake and minimal TTC session loop.
//!
//! The connect packet is decoded with [`anydb_oracle_proto`], the selected
//! service name drives org routing in the caller and the session answers
//! liveness probes and logoff frames. Statement execution is delivered through
//! the shared engine session once the executor wiring is available; until then
//! a request that needs the executor is answered with an end-of-response so the
//! client never hangs.

use anydb_oracle_proto::{
  AcceptPacket, ConnectDescriptor, ConnectPacket, TNS_DATA_FLAGS_END_OF_RESPONSE, TNS_DEFAULT_SDU,
  TNS_HEADER_LEN, TNS_MSG_TYPE_END_OF_RESPONSE, TNS_VERSION_DESIRED, TnsKind, TtcFunction,
  split_packet_kind, ttc::read_function_header, write_packet_version,
};
use hio::tcp::TcpStream;
use hio_sync::AbortToken;

use crate::{error::Error, io};

/// Largest TNS frame the server accepts from a peer.
const MAX_FRAME_BYTE: usize = anydb_oracle_proto::MAX_TNS_PACKET;

/// Negotiated TNS session.
pub struct TnsSession {
  /// Transport below the TNS envelope.
  stream: TcpStream,
  /// Service name announced by the connect descriptor.
  service: String,
}

impl TnsSession {
  /// Completes the TNS handshake and returns the accepted session.
  ///
  /// # Errors
  ///
  /// Returns a protocol error for an invalid connect packet or descriptor, or
  /// the transport failure that interrupted the accept reply.
  pub async fn accept(mut stream: TcpStream, prefix: Vec<u8>) -> Result<Self, Error> {
    let total = frame_len(&prefix)?;
    let mut packet = prefix;
    if total > packet.len() {
      let rest = io::read_exact(&mut stream, total - packet.len()).await?;
      packet.extend_from_slice(&rest);
    }
    let connect = ConnectPacket::decode(&packet).map_err(|_| Error::Protocol("bad TNS connect"))?;
    let descriptor = ConnectDescriptor::parse(connect.connect_data)
      .map_err(|_| Error::Protocol("bad TNS connect descriptor"))?;
    let service = descriptor
      .connect_data
      .and_then(|data| data.service_name.or(data.sid))
      .unwrap_or("")
      .to_owned();
    let accept = AcceptPacket {
      sdu: u32::from(TNS_DEFAULT_SDU),
      ..AcceptPacket::default()
    };
    let mut out = Vec::new();
    accept
      .encode_into(&mut out)
      .map_err(|_| Error::Protocol("bad TNS accept"))?;
    io::write_all(&mut stream, out).await?;
    Ok(Self { stream, service })
  }

  /// Reattaches a dehydrated session that already completed the handshake.
  pub fn resume(stream: TcpStream, service: String) -> Self {
    Self { stream, service }
  }

  /// Service name announced by the client.
  pub fn service(&self) -> &str {
    &self.service
  }

  /// Serves TNS frames until the peer logs off, breaks or closes.
  ///
  /// # Errors
  ///
  /// Returns the transport or framing failure that ended the session.
  pub async fn run(mut self, abort: AbortToken) -> Result<(), Error> {
    loop {
      if abort.is_aborted() {
        return Ok(());
      }
      let head = io::read_exact(&mut self.stream, TNS_HEADER_LEN).await?;
      let total = frame_len(&head)?;
      let kind = head[4];
      let rest = io::read_exact(&mut self.stream, total.saturating_sub(TNS_HEADER_LEN)).await?;
      match kind {
        value if value == TnsKind::Abort.as_u8() => return Ok(()),
        value if value == TnsKind::Marker.as_u8() => return Ok(()),
        value if value == TnsKind::Data.as_u8() => {
          let mut packet = head;
          packet.extend_from_slice(&rest);
          let (_, payload) = split_packet_kind(&packet, TnsKind::Data)
            .map_err(|_| Error::Protocol("bad TNS data packet"))?;
          match payload.first().copied() {
            Some(kind) if kind == anydb_oracle_proto::TNS_MSG_TYPE_FUNCTION => {
              let (function, ..) = read_function_header(payload)
                .map_err(|_| Error::Protocol("bad TTC function header"))?;
              if function == TtcFunction::LOGOFF {
                return Ok(());
              }
            }
            _ => {}
          }
          self.respond_end_of_response().await?;
        }
        _ => {}
      }
    }
  }

  /// Sends one end-of-response DATA frame.
  async fn respond_end_of_response(&mut self) -> Result<(), Error> {
    let mut out = Vec::new();
    write_packet_version(
      TnsKind::Data,
      TNS_DATA_FLAGS_END_OF_RESPONSE,
      &[TNS_MSG_TYPE_END_OF_RESPONSE],
      TNS_VERSION_DESIRED,
      &mut out,
    )
    .map_err(|_| Error::Protocol("bad TNS response"))?;
    io::write_all(&mut self.stream, out).await
  }
}

/// Reads the declared total length of one TNS frame.
fn frame_len(head: &[u8]) -> Result<usize, Error> {
  let raw = head.get(..4).ok_or(Error::Protocol("short TNS header"))?;
  let total = u32::from_be_bytes([raw[0], raw[1], raw[2], raw[3]]) as usize;
  if !(TNS_HEADER_LEN..=MAX_FRAME_BYTE).contains(&total) {
    return Err(Error::Protocol("TNS frame length is invalid"));
  }
  Ok(total)
}

/// Answers a parked TNS ping without unparking the session.
///
/// Returns the consumed byte count and appends the framed response to `tx_buf`.
pub fn inline_ping(rx_buf: &[u8], tx_buf: &mut Vec<u8>) -> Option<usize> {
  let total = frame_len(rx_buf.get(..TNS_HEADER_LEN)?).ok()?;
  if rx_buf.len() < total || rx_buf[4] != TnsKind::Data.as_u8() {
    return None;
  }
  let (_, payload) = split_packet_kind(&rx_buf[..total], TnsKind::Data).ok()?;
  let (function, ..) = read_function_header(payload).ok()?;
  if function != TtcFunction::PING {
    return None;
  }
  write_packet_version(
    TnsKind::Data,
    TNS_DATA_FLAGS_END_OF_RESPONSE,
    &[TNS_MSG_TYPE_END_OF_RESPONSE],
    TNS_VERSION_DESIRED,
    tx_buf,
  )
  .ok()?;
  Some(total)
}
