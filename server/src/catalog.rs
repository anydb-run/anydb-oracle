//! Bridge from the outbound Oracle change stream to the dictionary snapshot.
//!
//! The replication crate encodes batches but never depends on the dictionary,
//! and the dictionary never invents a row. This module is the only seam that
//! sees both sides: a successfully encoded [`LogicalBatch`] is published into
//! the per-core [`DictCatalog`], and every dictionary read reuses the
//! [`DictSession`] clamp of the synthesized system views instead of copying the
//! org and DBA trimming rules.
//!
//! The catalog is owned per worker core. No cross-thread primitive is involved:
//! the handle is an `Rc<RefCell<..>>` shared by the producer and the scanner on
//! the same single-threaded reactor.

use core::cell::RefCell;
use std::rc::Rc;

use anydb_base::{DatabaseId, EngineKind, Error, OrgId, SchemaId, TimeoutBudget, Tso};
use anydb_engine_spi::{LogicalBatch, LogicalMutation, MutationChange, ReplSinkSpi};
use anydb_oracle_repl::{OracleReplSink, TnsFrame};
use anydb_oracle_sysview::{DictCatalog, DictLogmnrRow, DictSession};
use hio_sync::AbortToken;

/// Owner and name of one changed table, keyed by its logical identifier.
type TableObject = (u64, String, String);

/// TiKV table key marker, matching the relative logical key codec.
const TABLE_PREFIX: u8 = b't';
/// Record key separator between table identifier and row handle.
const RECORD_PREFIX_SEP: [u8; 2] = *b"_r";
/// Width of a TiKV comparable table identifier.
const ID_LEN: usize = 8;
/// Sign bit flipped by the TiKV comparable integer encoding.
const SIGN_MARK: u64 = 1 << 63;
/// Width of `b't' || table_id || separator`.
const RECORD_PREFIX_LEN: usize = 1 + ID_LEN + RECORD_PREFIX_SEP.len();

/// LogMiner `OPERATION_CODE` of an inserted row.
pub const INSERT_OPERATION_CODE: i64 = 1;
/// LogMiner `OPERATION_CODE` of a deleted row.
pub const DELETE_OPERATION_CODE: i64 = 2;
/// LogMiner `OPERATION_CODE` of an updated row.
pub const UPDATE_OPERATION_CODE: i64 = 3;
/// LogMiner `OPERATION_CODE` of a DDL statement.
///
/// The shared CDC batch only carries row puts and deletes, so no row change can
/// currently project to this code. It is fixed here next to the row codes so a
/// future DDL-carrying batch keeps the Oracle numbering in one place.
pub const DDL_OPERATION_CODE: i64 = 5;

/// Org database whose outbound stream feeds one catalog handle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CatalogScope {
  /// Org owning the stream.
  pub org_id: OrgId,
  /// Database owning the stream.
  pub db_id: DatabaseId,
}

impl CatalogScope {
  /// Binds one outbound stream to its org database.
  #[must_use]
  pub const fn new(org_id: OrgId, db_id: DatabaseId) -> Self {
    Self { org_id, db_id }
  }
}

/// Per-core handle to the shared dictionary snapshot.
///
/// Cloning the handle never copies the catalog; the producer and every scanner
/// on the same worker core observe the same snapshot.
#[derive(Debug, Clone, Default)]
pub struct OracleCatalog {
  inner: Rc<RefCell<DictCatalog>>,
}

impl OracleCatalog {
  /// Creates an empty catalog handle.
  #[must_use]
  pub fn new() -> Self {
    Self::default()
  }

  /// Wraps an already built snapshot.
  #[must_use]
  pub fn from_catalog(catalog: DictCatalog) -> Self {
    Self {
      inner: Rc::new(RefCell::new(catalog)),
    }
  }

  /// Runs one read against the snapshot.
  ///
  /// This is the read entry for the synthesized system-view scan path: the
  /// caller receives the shared [`DictCatalog`] and renders a `DictScan` under
  /// its own [`DictSession`], so org and DBA clamping stays in the sysview
  /// crate.
  ///
  /// # Errors
  ///
  /// Returns a protocol error when the snapshot is already mutably borrowed on
  /// this core, which means a producer re-entered its own publish.
  pub fn with_catalog<R>(&self, read: impl FnOnce(&DictCatalog) -> R) -> Result<R, Error> {
    let catalog = self
      .inner
      .try_borrow()
      .map_err(|_| Error::Protocol("oracle catalog snapshot is already borrowed"))?;
    Ok(read(&catalog))
  }

  /// Publishes one successfully encoded batch into the snapshot.
  ///
  /// The SCN watermark advances to [`LogicalBatch::resolved_ts`] and one
  /// [`DictLogmnrRow`] per row mutation is inserted in commit order. The whole
  /// publish is validated before the snapshot is touched, so an invalid batch
  /// never leaves a partial row set or a moved watermark.
  ///
  /// Returns the number of change rows produced. A batch with no row mutation
  /// still advances the watermark because the encoded stream progressed.
  ///
  /// # Errors
  ///
  /// Rejects a mutation without a before-image, a commit SCN above the batch
  /// watermark, a key that is not a TiKV table key, and a snapshot that is
  /// already mutably borrowed.
  pub fn publish_batch(
    &self,
    batch: &LogicalBatch<'_>,
    scope: CatalogScope,
  ) -> Result<usize, Error> {
    if batch.mutation_li.is_empty() {
      return Ok(0);
    }
    let mut record_li = Vec::with_capacity(batch.mutation_li.len());
    for (index, mutation) in batch.mutation_li.iter().enumerate() {
      if mutation.old_value.is_none() {
        return Err(Error::Protocol(
          "oracle replication mutation lost its before-image",
        ));
      }
      if mutation.commit_ts > batch.resolved_ts {
        return Err(Error::Protocol(
          "oracle replication change commits above the batch SCN",
        ));
      }
      if let Some(table_id) = record_table_id(mutation.key)? {
        record_li.push((index, table_id));
      }
    }
    let object_li = if record_li.is_empty() {
      Vec::new()
    } else {
      self.object_li(scope)?
    };
    let mut row_li = Vec::with_capacity(record_li.len());
    for (index, table_id) in record_li {
      let mutation = &batch.mutation_li[index];
      let (operation, operation_code) = operation_of(mutation);
      let mut row = DictLogmnrRow::new(
        scope.org_id,
        scope.db_id,
        mutation.commit_ts.get(),
        batch.resolved_ts.get(),
        operation,
        operation_code,
      )
      .with_xid(transaction_id(mutation))
      .with_rs_id(
        i64::try_from(index)
          .map_err(|_| Error::Protocol("oracle replication batch index exceeds i64"))?,
      );
      if let Some((owner, name)) = object_name(&object_li, table_id) {
        row = row.with_table(owner.clone(), name).with_username(owner);
      }
      row_li.push(row);
    }
    let row_cnt = row_li.len();
    let mut catalog = self
      .inner
      .try_borrow_mut()
      .map_err(|_| Error::Protocol("oracle catalog snapshot is already borrowed"))?;
    catalog.advance_current_scn(batch.resolved_ts);
    for row in row_li {
      catalog.push_logmnr_row(row);
    }
    Ok(row_cnt)
  }

  /// Resolves the changed tables of one org database to owner and name.
  ///
  /// The lookup goes through `DBA_OBJECTS`, so it reuses the same visible-row
  /// rules as every other dictionary read. A table the snapshot does not know
  /// stays unresolved and its change row renders the table cells as `NULL`
  /// instead of a fabricated name.
  fn object_li(&self, scope: CatalogScope) -> Result<Vec<TableObject>, Error> {
    let session = DictSession::new(scope.org_id, scope.db_id, SchemaId::new(0), "").with_dba();
    let row_li = self.with_catalog(|catalog| catalog.view_row_li("DBA_OBJECTS", &session))?;
    let row_li = row_li.map_err(|_| Error::Protocol("oracle dictionary object scan failed"))?;
    let mut object_li = Vec::new();
    for row in row_li {
      if row.text_value("OBJECT_TYPE") != Some("TABLE") {
        continue;
      }
      // `SYS.DUAL` is synthesized with object id 1. A change stream never
      // touches it, and resolving an unknown table id to it would mislabel the
      // row, so the Oracle-maintained marker excludes it.
      if row.text_value("ORACLE_MAINTAINED") == Some("Y") {
        continue;
      }
      let Some(object_id) = row.int_value("OBJECT_ID") else {
        continue;
      };
      let Ok(object_id) = u64::try_from(object_id) else {
        continue;
      };
      let Some(name) = row.text_value("OBJECT_NAME") else {
        continue;
      };
      let owner = row.text_value("OWNER").unwrap_or_default();
      object_li.push((object_id, owner.to_owned(), name.to_owned()));
    }
    Ok(object_li)
  }
}

/// Outbound sink that publishes every encoded batch into a catalog handle.
///
/// This is the production seam: the wire frame is produced first, and only a
/// `Some` frame with no encoding error reaches the catalog. An empty batch
/// yields `None` and therefore never moves the SCN watermark.
#[derive(Debug, Clone)]
pub struct OracleCatalogSink {
  sink: OracleReplSink,
  catalog: OracleCatalog,
  scope: CatalogScope,
}

impl OracleCatalogSink {
  /// Builds a sink over the default emitter.
  #[must_use]
  pub fn new(catalog: OracleCatalog, scope: CatalogScope) -> Self {
    Self {
      sink: OracleReplSink::default(),
      catalog,
      scope,
    }
  }

  /// Builds a sink over an emitter that protects a PD GC barrier.
  #[must_use]
  pub fn with_sink(catalog: OracleCatalog, scope: CatalogScope, sink: OracleReplSink) -> Self {
    Self {
      sink,
      catalog,
      scope,
    }
  }

  /// Catalog handle fed by this sink.
  #[must_use]
  pub fn catalog(&self) -> &OracleCatalog {
    &self.catalog
  }

  /// Org database this sink publishes into.
  #[must_use]
  pub const fn scope(&self) -> CatalogScope {
    self.scope
  }
}

impl ReplSinkSpi for OracleCatalogSink {
  const ENGINE: EngineKind = EngineKind::Oracle;
  type Frame<'a> = TnsFrame;

  async fn encode_batch<'b>(
    &mut self,
    batch: &'b LogicalBatch<'b>,
    timeout: TimeoutBudget,
    abort: &'b AbortToken,
  ) -> Result<Option<TnsFrame>, Error> {
    // Clone the cheap handle before encoding so the frame's mutable borrow of
    // the inner sink cannot overlap the catalog publish below.
    let catalog = self.catalog.clone();
    let scope = self.scope;
    let frame = self.sink.encode_batch(batch, timeout, abort).await?;
    if frame.is_some() {
      catalog.publish_batch(batch, scope)?;
    }
    Ok(frame)
  }

  async fn ack_watermark(
    &mut self,
    confirmed_ts: Tso,
    timeout: TimeoutBudget,
    abort: &AbortToken,
  ) -> Result<(), Error> {
    self.sink.ack_watermark(confirmed_ts, timeout, abort).await
  }
}

/// Extracts the table identifier of one TiKV record key.
///
/// Returns `Ok(None)` for a non-record table key such as an index entry, which
/// is not a user row change. A key outside the table keyspace is a protocol
/// error, so a malformed stream never advances the watermark silently.
fn record_table_id(key: &[u8]) -> Result<Option<u64>, Error> {
  if key.first() != Some(&TABLE_PREFIX) {
    return Err(Error::Protocol(
      "oracle replication mutation key is not a table key",
    ));
  }
  if key.len() < RECORD_PREFIX_LEN
    || key[RECORD_PREFIX_LEN - RECORD_PREFIX_SEP.len()..RECORD_PREFIX_LEN] != RECORD_PREFIX_SEP
  {
    return Ok(None);
  }
  let mut raw = [0_u8; ID_LEN];
  raw.copy_from_slice(
    key
      .get(1..RECORD_PREFIX_LEN - RECORD_PREFIX_SEP.len())
      .ok_or(Error::Protocol(
        "oracle replication record key has no table id",
      ))?,
  );
  let table_id = u64::from_be_bytes(raw) ^ SIGN_MARK;
  if table_id > i64::MAX as u64 {
    return Err(Error::Protocol(
      "oracle replication record key has a negative table id",
    ));
  }
  Ok(Some(table_id))
}

/// Projects the mutation kind onto the Oracle LogMiner operation pair.
fn operation_of(mutation: &LogicalMutation<'_>) -> (&'static str, i64) {
  match mutation.change {
    MutationChange::Delete => ("DELETE", DELETE_OPERATION_CODE),
    MutationChange::Put(_) => {
      // The outbound encoder always carries a before-image. Inserts keep it
      // empty, while an update records the previous row, so the image width is
      // what distinguishes the two put kinds.
      if mutation.old_value.is_none_or(|old| old.is_empty()) {
        ("INSERT", INSERT_OPERATION_CODE)
      } else {
        ("UPDATE", UPDATE_OPERATION_CODE)
      }
    }
  }
}

/// Builds the transaction identity text from the committed TSO pair.
///
/// The CDC batch carries no Oracle XID, so the pair of real transaction
/// timestamps is used as the stable identity instead of an invented serial.
fn transaction_id(mutation: &LogicalMutation<'_>) -> String {
  format!("{}.{}", mutation.start_ts.get(), mutation.commit_ts.get())
}

/// Looks up one changed table by its logical identifier.
fn object_name(object_li: &[TableObject], table_id: u64) -> Option<(String, String)> {
  object_li
    .iter()
    .find(|(object_id, ..)| *object_id == table_id)
    .map(|(_, owner, name)| (owner.clone(), name.clone()))
}
