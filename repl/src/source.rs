//! Inbound SCN applier, replication identity and durable checkpoint.
//!
//! [`OracleReplSource`] applies a decoded [`OracleChangeBatch`] in one storage
//! transaction tagged with the Oracle anti-loop `txn_source`, validates the
//! before-images and the batch ordering through the shared `engine/cdc`
//! helpers, and writes the new `SYS_REPL_SLOT` checkpoint into the same
//! transaction. The slot row is locked before the data changes, so two appliers
//! serialize on it and the data and the watermark commit or roll back together.
//! A duplicate SCN is skipped, an out-of-order or mismatching batch fails
//! loudly and the whole transaction rolls back.

use core::{marker::PhantomData, net::SocketAddr, result::Result as CoreResult};

use anydb_base::{EngineKind, Error as BaseError, LockStrength, LockWait, TimeoutBudget, Tso};
use anydb_catalog::repl_slot_key;
use anydb_cdc::{
  InboundChange, InboundGroup, PipelineCfg, to_kv_mutation_li, validate_inbound_group,
};
use anydb_engine_spi::{ReplDdlSpi, ReplSourceSpi, ReplicaTag};
use anydb_kv::{KvClient, TiKvClient};
use anydb_net::NetConn;
use anydb_store::{SqlTxn, SqlTxnCfg, row_prefix};
use hio_sync::AbortToken;

use crate::{
  Error, OracleChange, OracleChangeBatch, OracleChangeKind, Result, decode::decode_batch,
};

/// Stable identifier of the single Oracle inbound slot per org database.
pub const INBOUND_SLOT_ID: u64 = 1;

/// Layout version of one persisted checkpoint row.
const CHECKPOINT_FORMAT: u8 = 1;

/// Oracle system change number of a committed stream position.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub struct OracleScn(u64);

impl OracleScn {
  /// SCN of an empty stream.
  pub const ZERO: Self = Self(0);

  /// Wraps a raw SCN.
  #[inline]
  #[must_use]
  pub const fn new(raw: u64) -> Self {
    Self(raw)
  }

  /// Raw SCN value.
  #[inline]
  #[must_use]
  pub const fn get(self) -> u64 {
    self.0
  }

  /// Projects a resolved TiKV commit timestamp onto the SCN space.
  #[inline]
  #[must_use]
  pub const fn from_tso(ts: Tso) -> Self {
    Self(ts.get())
  }

  /// Projects this SCN onto the identity TSO space.
  ///
  /// The mapping is a strict bijection, so `from_tso(to_tso(scn)) == scn` for
  /// every value and stream order is preserved without wall-clock offsets.
  #[inline]
  #[must_use]
  pub const fn to_tso(self) -> Tso {
    Tso::new(self.0)
  }
}

/// Inbound Oracle replication applier over one engine keyspace.
///
/// The DDL hook defaults to [`NoDdlHook`], which keeps the pre-DDL behaviour:
/// a batch carrying schema changes rolls back with
/// [`BaseError::Unsupported`] instead of silently dropping them.
pub struct OracleReplSource<B: KvClient = TiKvClient, D = NoDdlHook<B>>
where
  D: ReplDdlSpi<Txn = SqlTxn<B>>,
{
  backend: B,
  ddl: D,
  org_id: u64,
  db_id: u64,
  slot_id: u64,
  checkpoint: OracleScn,
}

/// Placeholder DDL hook used when no inbound DDL executor is wired.
#[derive(Debug, Clone, Copy)]
pub struct NoDdlHook<B>(PhantomData<B>);

impl<B> NoDdlHook<B> {
  /// Builds the placeholder hook.
  #[must_use]
  pub const fn new() -> Self {
    Self(PhantomData)
  }
}

impl<B> Default for NoDdlHook<B> {
  fn default() -> Self {
    Self::new()
  }
}

impl<B: KvClient> ReplDdlSpi for NoDdlHook<B> {
  const ENGINE: EngineKind = EngineKind::Oracle;
  type Txn = SqlTxn<B>;
}

impl<B: KvClient> OracleReplSource<B, NoDdlHook<B>> {
  /// Builds an applier resumed at `checkpoint`.
  #[inline]
  #[must_use]
  pub const fn new(
    backend: B,
    org_id: u64,
    db_id: u64,
    slot_id: u64,
    checkpoint: OracleScn,
  ) -> Self {
    Self {
      backend,
      ddl: NoDdlHook::new(),
      org_id,
      db_id,
      slot_id,
      checkpoint,
    }
  }

  /// Reads the persisted `SYS_REPL_SLOT` checkpoint, falling back to `start`.
  ///
  /// # Errors
  ///
  /// Returns a storage failure or a malformed persisted row.
  pub async fn resume(
    backend: B,
    org_id: u64,
    db_id: u64,
    slot_id: u64,
    start: OracleScn,
  ) -> Result<Self> {
    let key = checkpoint_key(org_id, db_id, slot_id);
    let cfg = SqlTxnCfg::new().with_budget(TimeoutBudget::empty());
    let mut txn = SqlTxn::begin(backend.clone(), cfg).await?;
    let persisted = txn.get(&key).await?;
    let checkpoint = match persisted {
      Some(raw) => decode_checkpoint(&raw)?,
      None => start,
    };
    // A read-only probe leaves nothing to commit.
    txn.rollback().await?;
    Ok(Self::new(backend, org_id, db_id, slot_id, checkpoint))
  }
}

impl<B: KvClient, D: ReplDdlSpi<Txn = SqlTxn<B>>> OracleReplSource<B, D> {
  /// Builds an applier with an explicit inbound DDL hook.
  #[inline]
  #[must_use]
  pub const fn with_ddl_hook(
    backend: B,
    org_id: u64,
    db_id: u64,
    slot_id: u64,
    checkpoint: OracleScn,
    ddl: D,
  ) -> Self {
    Self {
      backend,
      ddl,
      org_id,
      db_id,
      slot_id,
      checkpoint,
    }
  }

  /// Inbound DDL hook bound to this applier.
  #[inline]
  #[must_use]
  pub const fn ddl_hook(&self) -> &D {
    &self.ddl
  }

  /// Decodes one outbound record stream into this applier's native batch.
  ///
  /// # Errors
  ///
  /// Returns a framing or record failure from [`decode_batch`].
  pub fn decode(&self, wire: &[u8]) -> Result<OracleChangeBatch> {
    decode_batch(self.org_id, self.db_id, wire)
  }

  /// Last durably persisted source checkpoint.
  #[inline]
  #[must_use]
  pub const fn checkpoint(&self) -> OracleScn {
    self.checkpoint
  }

  /// Durable slot row key of this applier.
  #[inline]
  #[must_use]
  pub fn slot_key(&self) -> Vec<u8> {
    checkpoint_key(self.org_id, self.db_id, self.slot_id)
  }

  /// Applies one validated batch and its checkpoint atomically.
  ///
  /// The slot row is locked for update before any data mutation, so two
  /// appliers of one slot serialize. A stale applier observes the newer SCN
  /// and rolls back, and a crash can never leave committed data behind a stale
  /// watermark because both writes share one commit.
  async fn apply_native(
    &mut self,
    batch: &OracleChangeBatch,
    abort: &AbortToken,
  ) -> Result<OracleScn> {
    abort
      .check()
      .map_err(|_| Error::Base(BaseError::Canceled))?;
    if batch.org_id != self.org_id || batch.db_id != self.db_id {
      return Err(Error::Protocol(
        "oracle inbound batch belongs to another org database",
      ));
    }
    if batch.scn <= self.checkpoint {
      // Duplicate SCN of an already durable batch: replay is a no-op.
      return Ok(self.checkpoint);
    }
    let key = self.slot_key();
    let cfg = SqlTxnCfg::new()
      .pessimistic()
      .with_txn_source(u64::from(self.txn_source_tag().get()))
      .with_budget(TimeoutBudget::empty());
    let mut txn = SqlTxn::begin(self.backend.clone(), cfg).await?;
    let persisted = txn
      .get_for_update(&key, LockStrength::Update, LockWait::Block)
      .await?
      .map(|raw| decode_checkpoint(&raw))
      .transpose()?;
    if let Some(persisted) = persisted
      && persisted >= batch.scn
    {
      txn.rollback().await?;
      self.checkpoint = persisted;
      return Ok(persisted);
    }
    // A retried batch may overlap the durable checkpoint: keep the new suffix
    // so an already committed transaction is never applied twice. Changes are
    // ordered by commit position and one transaction keeps one commit SCN, so
    // filtering the prefix cannot split a transaction.
    let base = persisted.map_or(self.checkpoint, |persisted| persisted.max(self.checkpoint));
    let mut effective = batch.clone();
    effective
      .change_li
      .retain(|change| change.commit_ts > base.to_tso());
    if effective.is_empty() {
      // An empty or fully duplicated batch still carries a source watermark;
      // persisting it keeps the slot from re-reading the same prefix.
      txn.put(&key, &encode_checkpoint(batch.scn))?;
      txn.commit().await?;
      self.checkpoint = batch.scn;
      return Ok(batch.scn);
    }
    let parts = effective.split()?;
    let mutation_li = to_kv_mutation_li(&parts.cdc)?;
    if mutation_li.len() != parts.cdc.change_li.len() {
      txn.rollback().await?;
      return Err(Error::Protocol("oracle inbound projection lost a change"));
    }
    let mut group_change_li = Vec::with_capacity(parts.cdc.change_li.len() + parts.ddl_li.len());
    for change in &parts.cdc.change_li {
      group_change_li.push(InboundChange::Row {
        commit_ts: change.commit_ts,
      });
    }
    for ddl in &parts.ddl_li {
      group_change_li.push(InboundChange::Ddl(*ddl));
    }
    validate_inbound_group(&InboundGroup {
      org_id: batch.org_id,
      db_id: batch.db_id,
      resolved_ts: batch.scn.to_tso(),
      change_li: &group_change_li,
    })?;
    let row_change_li = effective
      .change_li
      .iter()
      .filter(|change| change.ddl.is_none());
    for (change, mutation) in row_change_li.zip(&mutation_li) {
      abort
        .check()
        .map_err(|_| Error::Base(BaseError::Canceled))?;
      check_before_image(&mut txn, change).await?;
      match &mutation.value {
        Some(value) => txn.put(&mutation.key, value)?,
        None => txn.delete(&mutation.key)?,
      }
    }
    // Row changes and DDL share one caller-opened transaction: the hook never
    // starts or commits its own, so a failure rolls the whole batch back.
    if !parts.ddl_li.is_empty() {
      match self.ddl.apply_ddl(&mut txn, &parts.ddl_li).await {
        Ok(()) => {}
        Err(err) => {
          txn.rollback().await?;
          return Err(Error::Base(err));
        }
      }
    }
    txn.put(&key, &encode_checkpoint(batch.scn))?;
    abort
      .check()
      .map_err(|_| Error::Base(BaseError::Canceled))?;
    txn.commit().await?;
    self.checkpoint = batch.scn;
    Ok(self.checkpoint)
  }
}

/// Verifies one change against the committed row image.
async fn check_before_image<B: KvClient>(txn: &mut SqlTxn<B>, change: &OracleChange) -> Result<()> {
  let stored = txn.get(&change.key).await?;
  let matched = match change.kind {
    OracleChangeKind::Insert => {
      stored.is_none() && change.before.as_deref().is_none_or(<[u8]>::is_empty)
    }
    OracleChangeKind::Update | OracleChangeKind::Delete => {
      match (stored.as_deref(), change.before.as_deref()) {
        (Some(stored), Some(before)) => stored == before,
        _ => false,
      }
    }
  };
  if matched {
    Ok(())
  } else {
    Err(Error::Protocol(
      "oracle inbound before-image does not match the stored row",
    ))
  }
}

impl<B: KvClient, D: ReplDdlSpi<Txn = SqlTxn<B>>> ReplSourceSpi for OracleReplSource<B, D> {
  const ENGINE: EngineKind = EngineKind::Oracle;
  type Batch<'b> = OracleChangeBatch;
  type Checkpoint = OracleScn;

  fn txn_source_tag(&self) -> ReplicaTag {
    source_tag()
  }

  async fn apply_batch<'b>(
    &mut self,
    batch: &'b Self::Batch<'b>,
    abort: &'b AbortToken,
  ) -> CoreResult<Self::Checkpoint, BaseError> {
    self
      .apply_native(batch, abort)
      .await
      .map_err(BaseError::from)
  }

  fn checkpoint(&self) -> Self::Checkpoint {
    self.checkpoint
  }
}

/// Anti-loop tag written by Oracle inbound replication.
#[must_use]
pub fn source_tag() -> ReplicaTag {
  match ReplicaTag::new(3) {
    Ok(tag) => tag,
    Err(_) => ReplicaTag::MIN,
  }
}

/// Peer address of one replication transport.
#[must_use]
pub fn peer_of(conn: &NetConn) -> Option<SocketAddr> {
  conn.peer
}

/// CDC configuration for the Oracle engine keyspace.
#[inline]
#[must_use]
pub const fn pipeline_cfg(start_ts: Tso) -> PipelineCfg {
  PipelineCfg::new(EngineKind::Oracle, start_ts)
}

/// Durable checkpoint row key of one replication slot.
#[must_use]
pub fn checkpoint_key(org_id: u64, db_id: u64, slot_id: u64) -> Vec<u8> {
  repl_slot_key(org_id, db_id, slot_id)
}

/// Replay row prefix of one Oracle table.
#[must_use]
pub fn replay_prefix(phys_table_id: i64) -> Vec<u8> {
  row_prefix(phys_table_id, None)
}

/// Encodes one checkpoint row value.
fn encode_checkpoint(scn: OracleScn) -> [u8; 9] {
  let mut out = [0_u8; 9];
  out[0] = CHECKPOINT_FORMAT;
  out[1..].copy_from_slice(&scn.get().to_be_bytes());
  out
}

/// Decodes one checkpoint row value.
fn decode_checkpoint(raw: &[u8]) -> Result<OracleScn> {
  let (format, rest) = raw
    .split_first()
    .ok_or(Error::Protocol("oracle checkpoint row is empty"))?;
  if *format != CHECKPOINT_FORMAT {
    return Err(Error::Protocol("oracle checkpoint row format mismatch"));
  }
  let bytes: [u8; 8] = rest
    .try_into()
    .map_err(|_| Error::Protocol("oracle checkpoint row is truncated"))?;
  Ok(OracleScn::new(u64::from_be_bytes(bytes)))
}
