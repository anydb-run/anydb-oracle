//! Outbound TNS batch encoder for Oracle logical-change subscribers.
//!
//! A batch is serialized as one self-describing record stream carrying the
//! resolved SCN, every mutation's before- and after-image, its transaction
//! timestamps and its CDC origin tag, then split into as many TNS DATA packets
//! as the negotiated SDU requires. A missing before-image is rejected instead
//! of being silently downgraded to a key-only or empty-image record.

use anydb_base::{EngineKind, Error, Tso};
use anydb_cdc::SafePointRegistration;
use anydb_engine_spi::{ChangeOp, LogicalBatch, MutationChange, ReplSinkSpi};
use anydb_oracle_proto::{TNS_DEFAULT_SDU, TnsKind, fragment_into};
use hio_sync::AbortToken;

/// Magic prefix of one outbound Oracle logical-change record stream.
pub const BATCH_MAGIC: &[u8; 8] = b"ORLCDC01";

/// Flag bit marking a deletion record.
const FLAG_DELETE: u8 = 0x01;
/// Flag bit marking a record written by an inbound replica.
const FLAG_REPLICA: u8 = 0x02;

/// Encoded TNS packets plus the number of replicated mutations they carry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TnsFrame {
  /// Complete wire encoding of one or more TNS DATA packets.
  pub wire: Vec<u8>,
  /// Mutations reflected in the frame.
  pub mutation_cnt: usize,
}

/// Outbound Oracle replication emitter.
#[derive(Debug, Clone, Default)]
pub struct OracleReplSink {
  ack: Tso,
  safepoint: Option<SafePointRegistration>,
}

impl OracleReplSink {
  /// Builds a sink that also protects one PD GC barrier registration.
  #[must_use]
  pub fn new(safepoint: SafePointRegistration) -> Self {
    Self {
      ack: Tso::ZERO,
      safepoint: Some(safepoint),
    }
  }

  /// Last watermark confirmed by the downstream subscriber.
  #[inline]
  #[must_use]
  pub const fn ack(&self) -> Tso {
    self.ack
  }

  /// Registered PD GC barrier, when the subscriber protects one.
  #[inline]
  #[must_use]
  pub fn safepoint(&self) -> Option<&SafePointRegistration> {
    self.safepoint.as_ref()
  }

  /// Arms the registered PD GC barrier at `scn`.
  ///
  /// # Errors
  ///
  /// Returns a protocol error when the sink has no registration and forwards
  /// the PD failure otherwise.
  pub async fn arm_safepoint<P: anydb_kv::GcPd>(
    &self,
    pd: &P,
    scn: crate::OracleScn,
  ) -> Result<Tso, Error> {
    let Some(registration) = self.safepoint.as_ref() else {
      return Err(Error::Protocol(
        "oracle replication sink has no GC barrier registration",
      ));
    };
    registration
      .arm_default(pd, scn.to_tso())
      .await
      .map_err(|_| Error::Protocol("oracle GC barrier arm failed"))
  }
}

impl ReplSinkSpi for OracleReplSink {
  const ENGINE: EngineKind = EngineKind::Oracle;
  type Frame<'a> = TnsFrame;

  async fn encode_batch<'a, 'b>(
    &'a mut self,
    batch: &'b LogicalBatch<'b>,
    _timeout: anydb_base::TimeoutBudget,
    abort: &'b AbortToken,
  ) -> Result<Option<Self::Frame<'a>>, Error> {
    abort.check().map_err(|_| Error::Canceled)?;
    if batch.mutation_li.is_empty() {
      return Ok(None);
    }
    let mut payload = Vec::with_capacity(batch_payload_len(batch.mutation_li));
    payload.extend_from_slice(BATCH_MAGIC);
    payload.extend_from_slice(&batch.resolved_ts.get().to_be_bytes());
    payload.extend_from_slice(&mutation_cnt(batch.mutation_li)?.to_be_bytes());
    for mutation in batch.mutation_li {
      encode_mutation(&mut payload, mutation)?;
    }
    let mut wire =
      Vec::with_capacity(payload.len() + payload.len() / usize::from(TNS_DEFAULT_SDU) * 10);
    fragment_into(
      TnsKind::Data,
      &payload,
      usize::from(TNS_DEFAULT_SDU),
      &mut wire,
    )?;
    Ok(Some(TnsFrame {
      wire,
      mutation_cnt: batch.mutation_li.len(),
    }))
  }

  async fn ack_watermark(
    &mut self,
    confirmed_ts: Tso,
    _timeout: anydb_base::TimeoutBudget,
    abort: &AbortToken,
  ) -> Result<(), Error> {
    abort.check().map_err(|_| Error::Canceled)?;
    self.ack = confirmed_ts;
    Ok(())
  }
}

/// Counts the batch mutations in a `u32`.
fn mutation_cnt(mutation_li: &[anydb_engine_spi::LogicalMutation<'_>]) -> Result<u32, Error> {
  u32::try_from(mutation_li.len())
    .map_err(|_| Error::Protocol("oracle replication batch has too many mutations"))
}

/// Estimates the record stream capacity.
fn batch_payload_len(mutation_li: &[anydb_engine_spi::LogicalMutation<'_>]) -> usize {
  8 + 8
    + 4
    + mutation_li
      .iter()
      .map(|mutation| {
        1 + 1
          + 4
          + mutation.key.len()
          + 4
          + mutation.value().map_or(0, <[u8]>::len)
          + 4
          + mutation.old_value.map_or(0, <[u8]>::len)
          + 8
          + 8
      })
      .sum::<usize>()
}

/// Appends one mutation record.
fn encode_mutation(
  out: &mut Vec<u8>,
  mutation: &anydb_engine_spi::LogicalMutation<'_>,
) -> Result<(), Error> {
  let old_value = mutation.old_value.ok_or(Error::Protocol(
    "oracle replication mutation lost its before-image",
  ))?;
  let flags = match mutation.op() {
    ChangeOp::Put => 0,
    ChangeOp::Delete => FLAG_DELETE,
  } | if mutation.origin.is_replica() {
    FLAG_REPLICA
  } else {
    0
  };
  out.push(flags);
  out.push(mutation.origin.txn_source());
  push_bytes(out, mutation.key)?;
  match mutation.change {
    MutationChange::Put(value) => push_bytes(out, value)?,
    MutationChange::Delete => push_bytes(out, &[])?,
  }
  push_bytes(out, old_value)?;
  out.extend_from_slice(&mutation.start_ts.get().to_be_bytes());
  out.extend_from_slice(&mutation.commit_ts.get().to_be_bytes());
  Ok(())
}

/// Appends a `u32` length followed by the bytes.
fn push_bytes(out: &mut Vec<u8>, bytes: &[u8]) -> Result<(), Error> {
  let len = u32::try_from(bytes.len())
    .map_err(|_| Error::Protocol("oracle replication field exceeds u32"))?;
  out.extend_from_slice(&len.to_be_bytes());
  out.extend_from_slice(bytes);
  Ok(())
}
