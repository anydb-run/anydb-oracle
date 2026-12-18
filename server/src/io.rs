//! Blocking-style helpers over the event-driven transport.
//!
//! Each helper drives the shared `hio` read/write extension traits until the
//! requested byte count or the whole payload has been transferred, so the
//! session state machines never see a short read.

use std::io::Error as StdIoError;

use hio::{
  IoError as HioError,
  buf::{ReadRentExt, WriteRentExt},
  tcp::TcpStream,
};

use crate::error::Error;

/// Converts one driver failure into the crate failure.
fn io(err: HioError) -> Error {
  Error::Base(StdIoError::from(err).into())
}

/// Reads exactly `need` bytes from `stream`.
///
/// # Errors
///
/// Returns a protocol error when the peer closes before the frame is complete.
pub async fn read_exact(stream: &mut TcpStream, need: usize) -> Result<Vec<u8>, Error> {
  let mut buf = Vec::with_capacity(need);
  while buf.len() < need {
    let (res, next) = stream.append(buf).await;
    buf = next;
    let read = res.map_err(io)?;
    if read == 0 {
      return Err(Error::Protocol("peer closed before the frame completed"));
    }
  }
  buf.truncate(need);
  Ok(buf)
}

/// Writes every byte of `buf` to `stream`.
///
/// # Errors
///
/// Returns the transport failure that interrupted the write.
pub async fn write_all(stream: &mut TcpStream, buf: Vec<u8>) -> Result<(), Error> {
  let (res, _) = stream.write_all(buf).await;
  res.map_err(io)
}
