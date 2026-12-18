//! Native Oracle change batch and its projection onto the shared CDC contract.
//!
//! The Oracle inbound stream never reuses the outbound TiKV-shaped
//! `LogicalBatch`. LogMiner and XStream decoders produce [`OracleChangeBatch`]
//! values carrying the commit SCN and native before/after images, and the
//! applier projects them through the shared `engine/cdc` validation entry point.

use anydb_base::{EngineKind, KeyspaceSlot, Tso};
use anydb_cdc::CdcChangeBatch;
use anydb_engine_spi::{CdcOrigin, ChangeOp, DdlStatement};

use crate::{Error, OracleScn, Result};

/// Native kind of one decoded Oracle change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OracleChangeKind {
  /// New row image with no previous value.
  Insert,
  /// Existing row overwritten with a new image.
  Update,
  /// Row removed, carrying its before-image.
  Delete,
}

/// One decoded Oracle change of a committed transaction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OracleChange {
  /// Kind of the change.
  pub kind: OracleChangeKind,
  /// Physical TiKV row key without the API v2 keyspace prefix.
  pub key: Vec<u8>,
  /// Before-image of an update or delete.
  pub before: Option<Vec<u8>>,
  /// After-image of an insert or update.
  pub after: Option<Vec<u8>>,
  /// Transaction start SCN.
  pub start_ts: Tso,
  /// Transaction commit SCN.
  pub commit_ts: Tso,
  /// LogMiner table identity, absent for a TiKV CDC key stream.
  pub table: Option<String>,
  /// DDL text of a schema change, absent for row changes.
  pub ddl: Option<String>,
}

impl OracleChange {
  /// Builds an insert with a new row image.
  #[must_use]
  pub fn insert(key: Vec<u8>, after: Vec<u8>, start_ts: Tso, commit_ts: Tso) -> Self {
    Self {
      kind: OracleChangeKind::Insert,
      key,
      before: None,
      after: Some(after),
      start_ts,
      commit_ts,
      table: None,
      ddl: None,
    }
  }

  /// Builds an update with its before- and after-images.
  #[must_use]
  pub fn update(
    key: Vec<u8>,
    before: Vec<u8>,
    after: Vec<u8>,
    start_ts: Tso,
    commit_ts: Tso,
  ) -> Self {
    Self {
      kind: OracleChangeKind::Update,
      key,
      before: Some(before),
      after: Some(after),
      start_ts,
      commit_ts,
      table: None,
      ddl: None,
    }
  }

  /// Builds a delete with its before-image.
  #[must_use]
  pub fn delete(key: Vec<u8>, before: Vec<u8>, start_ts: Tso, commit_ts: Tso) -> Self {
    Self {
      kind: OracleChangeKind::Delete,
      key,
      before: Some(before),
      after: None,
      start_ts,
      commit_ts,
      table: None,
      ddl: None,
    }
  }

  /// Builds a schema change carrying DDL text and no row image.
  ///
  /// The transaction start position equals the commit position because Oracle
  /// applies one DDL statement per transaction; [`OracleChangeBatch::split`]
  /// routes the change to the DDL SPI instead of the row projection.
  #[must_use]
  pub fn ddl(sql: impl Into<String>, commit_ts: Tso) -> Self {
    Self {
      kind: OracleChangeKind::Insert,
      key: Vec::new(),
      before: None,
      after: None,
      start_ts: commit_ts,
      commit_ts,
      table: None,
      ddl: Some(sql.into()),
    }
  }

  /// Attaches the decoded table identity.
  #[must_use]
  pub fn with_table(mut self, table: impl Into<String>) -> Self {
    self.table = Some(table.into());
    self
  }

  /// Attaches DDL text carried by a schema change.
  #[must_use]
  pub fn with_ddl(mut self, ddl: impl Into<String>) -> Self {
    self.ddl = Some(ddl.into());
    self
  }
}

/// Native batch of one committed upstream Oracle transaction or SCN range.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OracleChangeBatch {
  /// Org owning the target keyspace.
  pub org_id: u64,
  /// Database owning the target keyspace.
  pub db_id: u64,
  /// Commit SCN of the last change, which is also the batch watermark.
  pub scn: OracleScn,
  /// Changes ordered by `(commit_ts, start_ts)`.
  pub change_li: Vec<OracleChange>,
}

impl OracleChangeBatch {
  /// Builds an empty batch at `scn`.
  #[must_use]
  pub fn new(org_id: u64, db_id: u64, scn: OracleScn) -> Self {
    Self {
      org_id,
      db_id,
      scn,
      change_li: Vec::new(),
    }
  }

  /// Appends one decoded change.
  pub fn push(&mut self, change: OracleChange) {
    self.change_li.push(change);
  }

  /// Number of changes in the batch.
  #[inline]
  #[must_use]
  pub fn len(&self) -> usize {
    self.change_li.len()
  }

  /// Whether the batch carries no change.
  #[inline]
  #[must_use]
  pub fn is_empty(&self) -> bool {
    self.change_li.is_empty()
  }

  /// Splits this native batch into row changes and DDL statements.
  ///
  /// A change carrying DDL text never enters the row projection: it becomes a
  /// [`DdlStatement`] for the inbound DDL SPI and keeps its commit position and
  /// org scope, so the shared validator can reject empty text, a foreign
  /// scope or a DDL statement that shares a commit with a row mutation.
  ///
  /// # Errors
  ///
  /// Rejects a missing image, an illegal image on a delete and any change
  /// committed above the batch watermark.
  pub fn split(&self) -> Result<OracleBatchParts<'_>> {
    let mut change_li = Vec::with_capacity(self.change_li.len());
    let mut ddl_li = Vec::new();
    let origin = CdcOrigin::Replica(crate::source_tag());
    for change in &self.change_li {
      if change.commit_ts > self.scn.to_tso() {
        return Err(Error::Protocol(
          "oracle inbound change commits above the batch SCN",
        ));
      }
      if let Some(sql) = change.ddl.as_deref() {
        ddl_li.push(DdlStatement {
          org_id: self.org_id,
          db_id: self.db_id,
          commit_scn: change.commit_ts.get(),
          sql,
        });
        continue;
      }
      change_li.push(project_row(change, origin)?);
    }
    Ok(OracleBatchParts {
      cdc: CdcChangeBatch {
        slot: KeyspaceSlot::Engine(EngineKind::Oracle),
        resolved_ts: self.scn.to_tso(),
        change_li,
      },
      ddl_li,
    })
  }

  /// Projects the row changes onto the shared CDC validation contract.
  ///
  /// # Errors
  ///
  /// Rejects the same row invariants as [`Self::split`] and a batch that still
  /// carries DDL, which callers must apply through the shared DDL SPI instead.
  pub fn to_cdc_batch(&self) -> Result<CdcChangeBatch> {
    let parts = self.split()?;
    if !parts.ddl_li.is_empty() {
      return Err(Error::Protocol(
        "oracle inbound DDL cannot be applied as a row change",
      ));
    }
    Ok(parts.cdc)
  }
}

/// Classified contents of one native batch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OracleBatchParts<'a> {
  /// Row changes projected onto the shared CDC contract.
  pub cdc: CdcChangeBatch,
  /// DDL statements in commit order.
  pub ddl_li: Vec<DdlStatement<'a>>,
}

/// Projects one row change onto the shared CDC contract.
fn project_row(change: &OracleChange, origin: CdcOrigin) -> Result<anydb_cdc::CdcChange> {
  let (op, value) = match change.kind {
    OracleChangeKind::Insert => {
      if change
        .before
        .as_deref()
        .is_some_and(|before| !before.is_empty())
      {
        return Err(Error::Protocol(
          "oracle inbound insert carries a before-image",
        ));
      }
      let after = change.after.clone().ok_or(Error::Protocol(
        "oracle inbound insert lost its after-image",
      ))?;
      (ChangeOp::Put, Some(after))
    }
    OracleChangeKind::Update => {
      if change.before.is_none() {
        return Err(Error::Protocol(
          "oracle inbound update lost its before-image",
        ));
      }
      let after = change.after.clone().ok_or(Error::Protocol(
        "oracle inbound update lost its after-image",
      ))?;
      (ChangeOp::Put, Some(after))
    }
    OracleChangeKind::Delete => {
      if change.before.is_none() {
        return Err(Error::Protocol(
          "oracle inbound delete lost its before-image",
        ));
      }
      if change.after.is_some() {
        return Err(Error::Protocol(
          "oracle inbound delete carries an after-image",
        ));
      }
      (ChangeOp::Delete, None)
    }
  };
  Ok(anydb_cdc::CdcChange {
    op,
    key: change.key.clone(),
    value,
    old_value: change.before.clone(),
    start_ts: change.start_ts,
    commit_ts: change.commit_ts,
    origin,
  })
}
