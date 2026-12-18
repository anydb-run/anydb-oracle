//! Decoder of the outbound Oracle record stream into a native change batch.
//!
//! The outbound sink serializes one `ORLCDC01` payload inside TNS DATA packets.
//! Reassembling the packet bodies and parsing the records gives the inbound
//! applier the same before- and after-images the subscriber saw on the wire,
//! so a round trip never loses an image or reorders a transaction.
//!
//! A record tagged with this applier's own anti-loop tag is a write that
//! already left another Oracle instance and came back through a two-way link.
//! It is dropped before the batch is built, so a loop can never re-apply its
//! own output.

use anydb_base::Tso;
use anydb_engine_spi::CdcOrigin;
use anydb_oracle_proto::{TNS_VERSION_DESIRED, TnsDataPacket, split_packet};

use crate::{Error, OracleChange, OracleChangeBatch, OracleScn, Result, sink::BATCH_MAGIC};

/// Flag bit marking a deletion record.
const FLAG_DELETE: u8 = 0x01;
/// Flag bit marking a record written by an inbound replica.
const FLAG_REPLICA: u8 = 0x02;
/// Bits a decoder accepts in one record header.
const FLAG_KNOWN: u8 = FLAG_DELETE | FLAG_REPLICA;

/// Decodes one outbound record stream into a native Oracle batch.
///
/// # Errors
///
/// Rejects a truncated packet, a wrong magic prefix, a record count mismatch,
/// a truncated field and trailing bytes after the last record.
pub fn decode_batch(org_id: u64, db_id: u64, wire: &[u8]) -> Result<OracleChangeBatch> {
  let payload = reassemble(wire)?;
  let mut cursor = Cursor::new(&payload);
  if cursor.bytes(8)? != BATCH_MAGIC {
    return Err(Error::Protocol("oracle replication batch magic mismatch"));
  }
  let scn = OracleScn::new(cursor.u64()?);
  let count = cursor.u32()?;
  let mut batch = OracleChangeBatch::new(org_id, db_id, scn);
  for _ in 0..count {
    if let Some(change) = decode_change(&mut cursor, scn)? {
      batch.push(change);
    }
  }
  if !cursor.is_empty() {
    return Err(Error::Protocol(
      "oracle replication batch has trailing bytes",
    ));
  }
  Ok(batch)
}

/// Concatenates the payload of every TNS DATA packet in `wire`.
fn reassemble(wire: &[u8]) -> Result<Vec<u8>> {
  let mut payload = Vec::with_capacity(wire.len());
  let mut off = 0;
  while off < wire.len() {
    let (header, _) = split_packet(&wire[off..])?;
    let total = usize::from(header.total_len);
    let end = off
      .checked_add(total)
      .filter(|end| *end <= wire.len())
      .ok_or(Error::Protocol("oracle replication packet is truncated"))?;
    let packet = TnsDataPacket::decode(&wire[off..end], TNS_VERSION_DESIRED)?;
    payload.extend_from_slice(packet.body);
    off = end;
  }
  Ok(payload)
}

/// Decodes one mutation record, dropping one echo of this applier's own tag.
fn decode_change(cursor: &mut Cursor<'_>, scn: OracleScn) -> Result<Option<OracleChange>> {
  let flags = cursor.u8()?;
  let origin = CdcOrigin::from_txn_source(u64::from(cursor.u8()?));
  if flags & !FLAG_KNOWN != 0 {
    return Err(Error::Protocol(
      "oracle replication record has unknown flag bits",
    ));
  }
  // The sink writes the replica flag and the origin byte from the same value;
  // a stream where they disagree was not produced by an Oracle publisher.
  if (flags & FLAG_REPLICA != 0) != origin.is_replica() {
    return Err(Error::Protocol(
      "oracle replication record origin flag mismatch",
    ));
  }
  let key = cursor.bytes_prefixed()?.to_vec();
  let after = cursor.bytes_prefixed()?;
  let before = cursor.bytes_prefixed()?;
  let start_ts = Tso::new(cursor.u64()?);
  let commit_ts = Tso::new(cursor.u64()?);
  if commit_ts > scn.to_tso() {
    return Err(Error::Protocol(
      "oracle replication change commits above the batch SCN",
    ));
  }
  let deleted = flags & FLAG_DELETE != 0;
  let change = if deleted {
    if !after.is_empty() {
      return Err(Error::Protocol("oracle replication delete carries a value"));
    }
    if before.is_empty() {
      return Err(Error::Protocol(
        "oracle replication delete lost its before-image",
      ));
    }
    OracleChange::delete(key, before.to_vec(), start_ts, commit_ts)
  } else {
    let after = after.to_vec();
    if before.is_empty() {
      OracleChange::insert(key, after, start_ts, commit_ts)
    } else {
      OracleChange::update(key, before.to_vec(), after, start_ts, commit_ts)
    }
  };
  if origin == CdcOrigin::Replica(crate::source_tag()) {
    Ok(None)
  } else {
    Ok(Some(change))
  }
}

/// Bounds-checked big-endian reader over the reassembled payload.
struct Cursor<'a> {
  raw: &'a [u8],
  off: usize,
}

impl<'a> Cursor<'a> {
  /// Wraps one payload slice.
  #[inline]
  const fn new(raw: &'a [u8]) -> Self {
    Self { raw, off: 0 }
  }

  /// Whether every byte was consumed.
  #[inline]
  const fn is_empty(&self) -> bool {
    self.off == self.raw.len()
  }

  /// Reads `len` bytes.
  fn bytes(&mut self, len: usize) -> Result<&'a [u8]> {
    let end = self
      .off
      .checked_add(len)
      .filter(|end| *end <= self.raw.len())
      .ok_or(Error::Protocol("oracle replication record is truncated"))?;
    let slice = &self.raw[self.off..end];
    self.off = end;
    Ok(slice)
  }

  /// Reads one byte.
  #[inline]
  fn u8(&mut self) -> Result<u8> {
    Ok(self.bytes(1)?[0])
  }

  /// Reads one big-endian `u32`.
  fn u32(&mut self) -> Result<u32> {
    let raw = self.bytes(4)?;
    Ok(u32::from_be_bytes([raw[0], raw[1], raw[2], raw[3]]))
  }

  /// Reads one big-endian `u64`.
  fn u64(&mut self) -> Result<u64> {
    let raw = self.bytes(8)?;
    let mut buf = [0_u8; 8];
    buf.copy_from_slice(raw);
    Ok(u64::from_be_bytes(buf))
  }

  /// Reads a `u32` length followed by that many bytes.
  fn bytes_prefixed(&mut self) -> Result<&'a [u8]> {
    let len = usize::try_from(self.u32()?)
      .map_err(|_| Error::Protocol("oracle replication field length overflows usize"))?;
    self.bytes(len)
  }
}
