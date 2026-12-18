//! Regression for the outbound batch to dictionary catalog wiring.
//!
//! Every case drives the real [`anydb_engine_spi::ReplSinkSpi`] seam and then
//! reads the synthesized `V$DATABASE` and `V$LOGMNR_CONTENTS` views through the
//! shared catalog handle, so the assertions cover the production path rather
//! than a catalog-only shortcut.

use core::{
  future::Future,
  pin::pin,
  task::{Context, Poll, Waker},
};

use anydb_base::{DatabaseId, EngineKind, OrgId, SchemaId, TableId, TimeoutBudget, Tso};
use anydb_engine_spi::{CdcOrigin, LogicalBatch, LogicalMutation, MutationChange, ReplSinkSpi};
use anydb_oracle_server::{CatalogScope, OracleCatalog, OracleCatalogSink};
use anydb_oracle_sysview::{DictCatalog, DictDatabase, DictSession, DictTable, DictUser};
use hio_sync::AbortSource;

/// Org owning the outbound stream.
const ORG: OrgId = OrgId::new(7);
/// Second org used to prove cross-org isolation.
const OTHER_ORG: OrgId = OrgId::new(9);
/// Database owning the outbound stream.
const DB: DatabaseId = DatabaseId::new(1);
/// Owning schema of the changed table.
const APP: SchemaId = SchemaId::new(10);
/// Logical identifier of the changed table.
const TABLE_ID: i64 = 1001;
/// Batch watermark of the first published stream position.
const FIRST_SCN: Tso = Tso::new(30);

fn block_on<F: Future>(fut: F) -> F::Output {
  let mut fut = pin!(fut);
  let mut cx = Context::from_waker(Waker::noop());
  loop {
    if let Poll::Ready(value) = fut.as_mut().poll(&mut cx) {
      return value;
    }
  }
}

/// Builds a catalog seeded with a database, an owner and one table.
fn catalog() -> OracleCatalog {
  let mut cat = DictCatalog::new();
  cat.push_database(DictDatabase::new(ORG, DB, "PDB1"));
  cat.push_user(DictUser::new(ORG, Some(DB), APP, "APP"));
  cat.push_table(DictTable::new(ORG, DB, APP, TableId::new(1001), "EMP"));
  OracleCatalog::from_catalog(cat)
}

fn scope() -> CatalogScope {
  CatalogScope::new(ORG, DB)
}

fn dba_session() -> DictSession {
  DictSession::new(ORG, DB, APP, "APP").with_dba()
}

fn other_org_session() -> DictSession {
  DictSession::new(OTHER_ORG, DB, SchemaId::new(20), "SECRET").with_dba()
}

/// Builds a TiKV record key for the seeded table plus one row handle byte.
fn record_key(handle: u8) -> Vec<u8> {
  let mut key = Vec::with_capacity(12);
  let table_id = u64::try_from(TABLE_ID).expect("table id") ^ (1_u64 << 63);
  key.push(b't');
  key.extend_from_slice(&table_id.to_be_bytes());
  key.extend_from_slice(b"_r");
  key.push(handle);
  key
}

/// Builds an insert mutation whose before-image is the empty image.
fn insert_mutation<'a>(key: &'a [u8], start: u64, commit: u64) -> LogicalMutation<'a> {
  LogicalMutation {
    key,
    change: MutationChange::Put(b"after"),
    old_value: Some(&[]),
    start_ts: Tso::new(start),
    commit_ts: Tso::new(commit),
    origin: CdcOrigin::Local,
  }
}

/// Builds an update mutation carrying a non-empty before-image.
fn update_mutation<'a>(key: &'a [u8], start: u64, commit: u64) -> LogicalMutation<'a> {
  LogicalMutation {
    key,
    change: MutationChange::Put(b"after"),
    old_value: Some(b"before"),
    start_ts: Tso::new(start),
    commit_ts: Tso::new(commit),
    origin: CdcOrigin::Local,
  }
}

/// Builds a delete mutation.
fn delete_mutation<'a>(key: &'a [u8], start: u64, commit: u64) -> LogicalMutation<'a> {
  LogicalMutation {
    key,
    change: MutationChange::Delete,
    old_value: Some(b"before"),
    start_ts: Tso::new(start),
    commit_ts: Tso::new(commit),
    origin: CdcOrigin::Local,
  }
}

fn encode(sink: &mut OracleCatalogSink, batch: &LogicalBatch<'_>) -> anydb_base::Result<()> {
  let source = AbortSource::new();
  let abort = source.token();
  let frame = block_on(sink.encode_batch(batch, TimeoutBudget::empty(), &abort))?;
  assert!(frame.is_some());
  Ok(())
}

fn current_scn(catalog: &OracleCatalog) -> Option<Tso> {
  catalog
    .with_catalog(DictCatalog::current_scn)
    .expect("catalog borrow")
}

fn view_rows(
  catalog: &OracleCatalog,
  name: &str,
  session: &DictSession,
) -> Vec<anydb_oracle_sysview::DictRow> {
  catalog
    .with_catalog(|cat| cat.view_row_li(name, session))
    .expect("catalog borrow")
    .expect("view")
}

#[test]
fn encoded_batch_advances_current_scn_and_publishes_a_change_row() {
  let catalog = catalog();
  let mut sink = OracleCatalogSink::new(catalog.clone(), scope());
  let key = record_key(1);
  let mutation_li = [insert_mutation(&key, 20, 28)];
  let batch = LogicalBatch {
    engine: EngineKind::Oracle,
    resolved_ts: FIRST_SCN,
    mutation_li: &mutation_li,
  };

  encode(&mut sink, &batch).expect("encode");

  assert_eq!(current_scn(&catalog), Some(FIRST_SCN));
  let database_li = view_rows(&catalog, "V$DATABASE", &dba_session());
  assert_eq!(database_li[0].int_value("CURRENT_SCN"), Some(30));

  let row_li = view_rows(&catalog, "V$LOGMNR_CONTENTS", &dba_session());
  assert_eq!(row_li.len(), 1);
  let row = &row_li[0];
  assert_eq!(row.int_value("SCN"), Some(28));
  assert_eq!(row.int_value("COMMIT_SCN"), Some(30));
  assert_eq!(row.text_value("OPERATION"), Some("INSERT"));
  assert_eq!(row.int_value("OPERATION_CODE"), Some(1));
  assert_eq!(row.text_value("SEG_OWNER"), Some("APP"));
  assert_eq!(row.text_value("TABLE_NAME"), Some("EMP"));
  assert_eq!(row.text_value("USERNAME"), Some("APP"));
  assert_eq!(row.text_value("XID"), Some("20.28"));
  assert_eq!(row.int_value("RS_ID"), Some(0));
}

#[test]
fn empty_batch_never_advances_the_watermark() {
  let catalog = catalog();
  let mut sink = OracleCatalogSink::new(catalog.clone(), scope());
  let batch = LogicalBatch {
    engine: EngineKind::Oracle,
    resolved_ts: FIRST_SCN,
    mutation_li: &[],
  };

  let source = AbortSource::new();
  let abort = source.token();
  let frame = block_on(sink.encode_batch(&batch, TimeoutBudget::empty(), &abort)).expect("encode");
  assert!(frame.is_none());
  assert_eq!(current_scn(&catalog), None);
  assert!(view_rows(&catalog, "V$LOGMNR_CONTENTS", &dba_session()).is_empty());
}

#[test]
fn encoding_failure_never_advances_the_watermark() {
  let catalog = catalog();
  let mut sink = OracleCatalogSink::new(catalog.clone(), scope());
  let key = record_key(2);
  let mutation_li = [LogicalMutation {
    key: &key,
    change: MutationChange::Put(b"after"),
    old_value: None,
    start_ts: Tso::new(20),
    commit_ts: Tso::new(28),
    origin: CdcOrigin::Local,
  }];
  let batch = LogicalBatch {
    engine: EngineKind::Oracle,
    resolved_ts: FIRST_SCN,
    mutation_li: &mutation_li,
  };

  let source = AbortSource::new();
  let abort = source.token();
  let result = block_on(sink.encode_batch(&batch, TimeoutBudget::empty(), &abort));
  assert!(result.is_err());
  assert_eq!(current_scn(&catalog), None);
  assert!(view_rows(&catalog, "V$LOGMNR_CONTENTS", &dba_session()).is_empty());
}

#[test]
fn watermark_is_monotonic_across_batches() {
  let catalog = catalog();
  let mut sink = OracleCatalogSink::new(catalog.clone(), scope());
  let key = record_key(3);

  for (start, commit, scn) in [(20, 28, 30), (30, 38, 40), (34, 35, 35)] {
    let mutation_li = [insert_mutation(&key, start, commit)];
    let batch = LogicalBatch {
      engine: EngineKind::Oracle,
      resolved_ts: Tso::new(scn),
      mutation_li: &mutation_li,
    };
    encode(&mut sink, &batch).expect("encode");
  }

  assert_eq!(current_scn(&catalog), Some(Tso::new(40)));
}

#[test]
fn update_and_delete_project_their_logmnr_codes_in_commit_order() {
  let catalog = catalog();
  let mut sink = OracleCatalogSink::new(catalog.clone(), scope());
  let key_one = record_key(4);
  let key_two = record_key(5);
  let mutation_li = [
    update_mutation(&key_one, 41, 48),
    delete_mutation(&key_two, 41, 48),
  ];
  let batch = LogicalBatch {
    engine: EngineKind::Oracle,
    resolved_ts: Tso::new(50),
    mutation_li: &mutation_li,
  };

  encode(&mut sink, &batch).expect("encode");

  let row_li = view_rows(&catalog, "V$LOGMNR_CONTENTS", &dba_session());
  assert_eq!(row_li.len(), 2);
  assert_eq!(row_li[0].text_value("OPERATION"), Some("UPDATE"));
  assert_eq!(row_li[0].int_value("OPERATION_CODE"), Some(3));
  assert_eq!(row_li[0].int_value("RS_ID"), Some(0));
  assert_eq!(row_li[1].text_value("OPERATION"), Some("DELETE"));
  assert_eq!(row_li[1].int_value("OPERATION_CODE"), Some(2));
  assert_eq!(row_li[1].int_value("RS_ID"), Some(1));
}

#[test]
fn published_rows_stay_inside_the_owning_org_and_require_dba() {
  let catalog = catalog();
  let mut sink = OracleCatalogSink::new(catalog.clone(), scope());
  let key = record_key(6);
  let mutation_li = [insert_mutation(&key, 20, 28)];
  let batch = LogicalBatch {
    engine: EngineKind::Oracle,
    resolved_ts: FIRST_SCN,
    mutation_li: &mutation_li,
  };
  encode(&mut sink, &batch).expect("encode");

  assert!(view_rows(&catalog, "V$LOGMNR_CONTENTS", &other_org_session()).is_empty());

  let plain = DictSession::new(ORG, DB, APP, "APP");
  let denied = catalog
    .with_catalog(|cat| cat.view_row_li("V$LOGMNR_CONTENTS", &plain))
    .expect("catalog borrow");
  assert!(denied.is_err());
}

#[test]
fn a_stale_encoded_batch_never_moves_the_watermark_backwards() {
  let catalog = catalog();
  let mut sink = OracleCatalogSink::new(catalog.clone(), scope());
  let key = record_key(7);

  let mutation_li = [insert_mutation(&key, 40, 48)];
  let batch = LogicalBatch {
    engine: EngineKind::Oracle,
    resolved_ts: Tso::new(50),
    mutation_li: &mutation_li,
  };
  encode(&mut sink, &batch).expect("encode");

  let stale_li = [insert_mutation(&key, 30, 38)];
  let stale = LogicalBatch {
    engine: EngineKind::Oracle,
    resolved_ts: Tso::new(40),
    mutation_li: &stale_li,
  };
  encode(&mut sink, &stale).expect("encode");

  assert_eq!(current_scn(&catalog), Some(Tso::new(50)));
}
