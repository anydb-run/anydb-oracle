//! Inbound DDL application through the shared hook and its transaction bounds.

use std::error::Error as StdError;

use anydb_base::{EngineKind, Error as BaseError, Tso};
use anydb_engine_spi::{DdlStatement, ReplDdlSpi, ReplSourceSpi};
use anydb_kv_mock::{MockCluster, MockTiKvClient};
use anydb_oracle_repl::{
  INBOUND_SLOT_ID, OracleChange, OracleChangeBatch, OracleReplSource, OracleScn, source_tag,
};
use anydb_store::{SqlTxn, SqlTxnCfg};
use hio::MockRuntime;
use hio_sync::AbortSource;

const ORG: u64 = 1;
const DB: u64 = 2;
const ROW_KEY: &[u8] = b"row-1";
const AUDIT_KEY: &[u8] = b"ddl-audit";

fn client(cluster: &MockCluster) -> MockTiKvClient {
  let codec = cluster.codec("anydb").expect("keyspace codec");
  MockTiKvClient::new(cluster.clone(), codec)
}

async fn read_key(cluster: &MockCluster, key: &[u8]) -> Option<Vec<u8>> {
  let mut txn = SqlTxn::begin(client(cluster), SqlTxnCfg::new())
    .await
    .expect("read transaction");
  let value = txn.get(key).await.expect("read");
  txn.rollback().await.expect("rollback");
  value
}

/// One recorded hook call: statement order and whether the same-transaction
/// row write was already visible when the hook ran.
#[derive(Debug, Clone, PartialEq, Eq)]
struct DdlCall {
  scn_li: Vec<u64>,
  sql_li: Vec<String>,
  row_visible: bool,
}

/// Test double that records calls and never parses or executes real DDL.
struct RecordingDdl {
  calls: Vec<DdlCall>,
  fail: bool,
}

impl RecordingDdl {
  fn new(fail: bool) -> Self {
    Self {
      calls: Vec::new(),
      fail,
    }
  }
}

impl ReplDdlSpi for RecordingDdl {
  const ENGINE: EngineKind = EngineKind::Oracle;
  type Txn = SqlTxn<MockTiKvClient>;

  async fn apply_ddl(
    &mut self,
    txn: &mut Self::Txn,
    ddl_li: &[DdlStatement<'_>],
  ) -> Result<(), BaseError> {
    let row_visible = txn
      .get(ROW_KEY)
      .await
      .map_err(|_| BaseError::Internal("ddl probe failed"))?
      .is_some();
    self.calls.push(DdlCall {
      scn_li: ddl_li.iter().map(|ddl| ddl.commit_scn).collect(),
      sql_li: ddl_li.iter().map(|ddl| ddl.sql.to_owned()).collect(),
      row_visible,
    });
    // The audit row proves the hook wrote through the caller's transaction.
    txn
      .put(AUDIT_KEY, b"applied")
      .map_err(|_| BaseError::Internal("ddl audit write failed"))?;
    if self.fail {
      return Err(BaseError::Unsupported("test ddl executor failure"));
    }
    Ok(())
  }
}

fn source_with_hook(
  cluster: &MockCluster,
  hook: RecordingDdl,
) -> OracleReplSource<MockTiKvClient, RecordingDdl> {
  OracleReplSource::with_ddl_hook(
    client(cluster),
    ORG,
    DB,
    INBOUND_SLOT_ID,
    OracleScn::ZERO,
    hook,
  )
}

fn mixed_batch(scn: u64) -> OracleChangeBatch {
  let mut batch = OracleChangeBatch::new(ORG, DB, OracleScn::new(scn));
  batch.push(OracleChange::ddl(
    "CREATE TABLE HR.EMP (ID NUMBER)",
    Tso::new(scn - 5),
  ));
  batch.push(OracleChange::insert(
    ROW_KEY.to_vec(),
    b"alpha".to_vec(),
    Tso::new(scn - 4),
    Tso::new(scn - 3),
  ));
  batch.push(OracleChange::ddl(
    "ALTER TABLE HR.EMP ADD (NOTE VARCHAR2(40))",
    Tso::new(scn - 2),
  ));
  batch.push(OracleChange::ddl("DROP TABLE HR.OLD", Tso::new(scn)));
  batch
}

#[test]
fn ddl_and_rows_commit_in_one_transaction() -> Result<(), Box<dyn StdError>> {
  let rt = MockRuntime::new()?;
  rt.block_on(async {
    let cluster = MockCluster::new();
    let abort_source = AbortSource::new();
    let abort = abort_source.token();
    let mut applier = source_with_hook(&cluster, RecordingDdl::new(false));

    let applied = applier.apply_batch(&mixed_batch(45), &abort).await?;
    assert_eq!(applied, OracleScn::new(45));
    assert_eq!(applier.checkpoint(), OracleScn::new(45));

    let calls = &applier.ddl_hook().calls;
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].scn_li, [40, 43, 45]);
    assert_eq!(
      calls[0].sql_li,
      [
        "CREATE TABLE HR.EMP (ID NUMBER)",
        "ALTER TABLE HR.EMP ADD (NOTE VARCHAR2(40))",
        "DROP TABLE HR.OLD",
      ]
    );
    // Rows were applied before the hook in the same transaction.
    assert!(calls[0].row_visible);

    // Data, DDL audit row and checkpoint share one prewrite and one commit.
    assert_eq!(cluster.prewrite_call_cnt(), 1);
    assert_eq!(
      read_key(&cluster, ROW_KEY).await.as_deref(),
      Some(b"alpha".as_slice())
    );
    assert_eq!(
      read_key(&cluster, AUDIT_KEY).await.as_deref(),
      Some(b"applied".as_slice())
    );
    let slot = read_key(&cluster, &applier.slot_key())
      .await
      .expect("slot row");
    assert_eq!(
      u64::from_be_bytes(slot[1..].try_into().expect("eight bytes")),
      45
    );

    // A duplicate SCN replays as a no-op and never reaches the DDL hook.
    let replay = applier.apply_batch(&mixed_batch(45), &abort).await?;
    assert_eq!(replay, OracleScn::new(45));
    assert_eq!(applier.ddl_hook().calls.len(), 1);
    assert_eq!(cluster.prewrite_call_cnt(), 1);
    Ok::<(), Box<dyn StdError>>(())
  })
}

#[test]
fn ddl_hook_failure_rolls_back_rows_and_checkpoint() -> Result<(), Box<dyn StdError>> {
  let rt = MockRuntime::new()?;
  rt.block_on(async {
    let cluster = MockCluster::new();
    let abort_source = AbortSource::new();
    let abort = abort_source.token();
    let mut applier = source_with_hook(&cluster, RecordingDdl::new(true));

    let err = applier
      .apply_batch(&mixed_batch(45), &abort)
      .await
      .expect_err("hook failure must fail the batch");
    assert!(matches!(err, BaseError::Unsupported(_)));
    assert_eq!(applier.checkpoint(), OracleScn::ZERO);

    // The hook saw the row inside the transaction, but rollback removed it
    // together with the audit row and the checkpoint.
    let calls = &applier.ddl_hook().calls;
    assert_eq!(calls.len(), 1);
    assert!(calls[0].row_visible);
    assert!(read_key(&cluster, ROW_KEY).await.is_none());
    assert!(read_key(&cluster, AUDIT_KEY).await.is_none());
    assert!(read_key(&cluster, &applier.slot_key()).await.is_none());
    Ok::<(), Box<dyn StdError>>(())
  })
}

#[test]
fn foreign_org_batch_is_rejected_before_the_ddl_hook() -> Result<(), Box<dyn StdError>> {
  let rt = MockRuntime::new()?;
  rt.block_on(async {
    let cluster = MockCluster::new();
    let abort_source = AbortSource::new();
    let abort = abort_source.token();
    let mut applier = source_with_hook(&cluster, RecordingDdl::new(false));
    let mut batch = mixed_batch(45);
    batch.org_id = ORG + 1;

    assert!(applier.apply_batch(&batch, &abort).await.is_err());
    assert!(applier.ddl_hook().calls.is_empty());
    assert_eq!(applier.checkpoint(), OracleScn::ZERO);
    assert!(read_key(&cluster, ROW_KEY).await.is_none());
    assert!(read_key(&cluster, AUDIT_KEY).await.is_none());
    assert!(read_key(&cluster, &applier.slot_key()).await.is_none());
    Ok::<(), Box<dyn StdError>>(())
  })
}

#[test]
fn empty_ddl_text_fails_before_the_transaction() -> Result<(), Box<dyn StdError>> {
  let rt = MockRuntime::new()?;
  rt.block_on(async {
    let cluster = MockCluster::new();
    let abort_source = AbortSource::new();
    let abort = abort_source.token();
    let mut applier = source_with_hook(&cluster, RecordingDdl::new(false));
    let mut batch = OracleChangeBatch::new(ORG, DB, OracleScn::new(30));
    batch.push(OracleChange::insert(
      ROW_KEY.to_vec(),
      b"alpha".to_vec(),
      Tso::new(29),
      Tso::new(30),
    ));
    batch.push(OracleChange::ddl("   ", Tso::new(30)));

    assert!(applier.apply_batch(&batch, &abort).await.is_err());
    assert!(applier.ddl_hook().calls.is_empty());
    assert_eq!(applier.checkpoint(), OracleScn::ZERO);
    assert!(read_key(&cluster, ROW_KEY).await.is_none());
    assert!(read_key(&cluster, &applier.slot_key()).await.is_none());
    Ok::<(), Box<dyn StdError>>(())
  })
}

#[test]
fn default_hook_rejects_ddl_without_writes() -> Result<(), Box<dyn StdError>> {
  let rt = MockRuntime::new()?;
  rt.block_on(async {
    let cluster = MockCluster::new();
    let abort_source = AbortSource::new();
    let abort = abort_source.token();
    let mut applier =
      OracleReplSource::new(client(&cluster), ORG, DB, INBOUND_SLOT_ID, OracleScn::ZERO);
    assert_eq!(source_tag().get(), 3);

    let mut batch = OracleChangeBatch::new(ORG, DB, OracleScn::new(20));
    batch.push(OracleChange::insert(
      ROW_KEY.to_vec(),
      b"alpha".to_vec(),
      Tso::new(19),
      Tso::new(20),
    ));
    batch.push(OracleChange::ddl(
      "CREATE TABLE HR.EMP (ID NUMBER)",
      Tso::new(19),
    ));

    let err = applier
      .apply_batch(&batch, &abort)
      .await
      .expect_err("default hook must reject DDL");
    assert!(matches!(err, BaseError::Unsupported(_)));
    assert_eq!(applier.checkpoint(), OracleScn::ZERO);
    assert!(read_key(&cluster, ROW_KEY).await.is_none());
    assert!(read_key(&cluster, &applier.slot_key()).await.is_none());
    Ok::<(), Box<dyn StdError>>(())
  })
}

#[test]
fn ddl_above_the_batch_scn_is_rejected() -> Result<(), Box<dyn StdError>> {
  let rt = MockRuntime::new()?;
  rt.block_on(async {
    let cluster = MockCluster::new();
    let abort_source = AbortSource::new();
    let abort = abort_source.token();
    let mut applier = source_with_hook(&cluster, RecordingDdl::new(false));
    let mut batch = OracleChangeBatch::new(ORG, DB, OracleScn::new(40));
    batch.push(OracleChange::ddl(
      "CREATE TABLE T (ID NUMBER)",
      Tso::new(41),
    ));

    assert!(applier.apply_batch(&batch, &abort).await.is_err());
    assert!(applier.ddl_hook().calls.is_empty());
    assert!(read_key(&cluster, AUDIT_KEY).await.is_none());
    Ok::<(), Box<dyn StdError>>(())
  })
}
