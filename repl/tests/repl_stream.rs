//! Inbound applier, checkpoint and outbound/inbound round-trip behaviour.

use core::{
  future::Future,
  pin::pin,
  task::{Context, Poll, Waker},
};
use std::error::Error as StdError;

use anydb_base::{EngineKind, TimeoutBudget, Tso};
use anydb_catalog::repl_slot_key;
use anydb_engine_spi::{
  CdcOrigin, LogicalBatch, LogicalMutation, MutationChange, ReplSinkSpi, ReplSourceSpi, ReplicaTag,
};
use anydb_kv::{CdcPollReq, CdcSource, KeyspaceCodec};
use anydb_kv_mock::{MockCluster, MockTiKvClient};
use anydb_oracle_proto::{
  TNS_DEFAULT_SDU, TNS_VERSION_DESIRED, TnsDataPacket, TnsKind, fragment_into, split_packet,
};
use anydb_oracle_repl::{
  INBOUND_SLOT_ID, OracleChange, OracleChangeBatch, OracleChangeKind, OracleReplSink,
  OracleReplSource, OracleScn, checkpoint_key, decode_batch, pipeline_cfg, replay_prefix,
  source_tag,
};
use anydb_store::{SqlTxn, SqlTxnCfg, row_prefix};
use hio::MockRuntime;
use hio_sync::AbortSource;

const ORG: u64 = 1;
const DB: u64 = 2;

fn block_on<F: Future>(fut: F) -> F::Output {
  let mut fut = pin!(fut);
  let mut cx = Context::from_waker(Waker::noop());
  loop {
    if let Poll::Ready(value) = fut.as_mut().poll(&mut cx) {
      return value;
    }
  }
}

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

async fn put_key(cluster: &MockCluster, key: &[u8], value: &[u8]) {
  let mut txn = SqlTxn::begin(client(cluster), SqlTxnCfg::new())
    .await
    .expect("seed transaction");
  txn.put(key, value).expect("seed put");
  txn.commit().await.expect("seed commit");
}

fn insert_batch(scn: u64, key: &[u8], value: &[u8]) -> OracleChangeBatch {
  let mut batch = OracleChangeBatch::new(ORG, DB, OracleScn::new(scn));
  batch.push(OracleChange::insert(
    key.to_vec(),
    value.to_vec(),
    Tso::new(scn - 1),
    Tso::new(scn),
  ));
  batch
}

fn source(cluster: &MockCluster) -> OracleReplSource<MockTiKvClient> {
  OracleReplSource::new(client(cluster), ORG, DB, INBOUND_SLOT_ID, OracleScn::ZERO)
}

#[test]
fn source_applies_once_and_persists_the_slot_checkpoint() -> Result<(), Box<dyn StdError>> {
  let rt = MockRuntime::new()?;
  rt.block_on(async {
    let cluster = MockCluster::new();
    let abort_source = AbortSource::new();
    let abort = abort_source.token();
    let mut applier = source(&cluster);
    let batch = insert_batch(21, b"row-1", b"alpha");
    assert_eq!(applier.checkpoint(), OracleScn::ZERO);

    let first = applier.apply_batch(&batch, &abort).await?;
    assert_eq!(first, OracleScn::new(21));
    assert_eq!(applier.checkpoint(), OracleScn::new(21));
    // Data and checkpoint share one write transaction, so one prewrite carries both.
    assert_eq!(cluster.prewrite_call_cnt(), 1);
    assert_eq!(
      read_key(&cluster, b"row-1").await.as_deref(),
      Some(b"alpha".as_slice())
    );

    let slot = applier.slot_key();
    let persisted = read_key(&cluster, &slot).await.expect("slot row");
    assert_eq!(&persisted[..1], &[1]);
    assert_eq!(
      u64::from_be_bytes(persisted[1..].try_into().expect("eight bytes")),
      21
    );

    // A duplicate SCN batch is a no-op even after an in-memory checkpoint loss.
    let replay = applier.apply_batch(&batch, &abort).await?;
    assert_eq!(replay, OracleScn::new(21));
    assert_eq!(
      read_key(&cluster, b"row-1").await.as_deref(),
      Some(b"alpha".as_slice())
    );

    let resumed =
      OracleReplSource::resume(client(&cluster), ORG, DB, INBOUND_SLOT_ID, OracleScn::ZERO).await?;
    assert_eq!(resumed.checkpoint(), OracleScn::new(21));
    Ok::<(), Box<dyn StdError>>(())
  })
}

#[test]
fn overlapping_batch_skips_the_committed_prefix() -> Result<(), Box<dyn StdError>> {
  let rt = MockRuntime::new()?;
  rt.block_on(async {
    let cluster = MockCluster::new();
    let abort_source = AbortSource::new();
    let abort = abort_source.token();
    let mut applier = source(&cluster);

    applier
      .apply_batch(&insert_batch(10, b"row-a", b"alpha"), &abort)
      .await?;
    // One transaction commits two rows at SCN 11 and must stay together.
    let mut committed = OracleChangeBatch::new(ORG, DB, OracleScn::new(11));
    for (key, value) in [
      (b"row-b".as_slice(), b"beta".as_slice()),
      (b"row-b2", b"beta2"),
    ] {
      committed.push(OracleChange::insert(
        key.to_vec(),
        value.to_vec(),
        Tso::new(10),
        Tso::new(11),
      ));
    }
    applier.apply_batch(&committed, &abort).await?;

    // Simulate a crash restart: resume reads the persisted checkpoint.
    let mut applier =
      OracleReplSource::resume(client(&cluster), ORG, DB, INBOUND_SLOT_ID, OracleScn::ZERO).await?;
    assert_eq!(applier.checkpoint(), OracleScn::new(11));

    // The retried batch starts at the already committed SCN 11 and continues
    // with SCN 12. Re-applying either row at SCN 11 would fail its insert
    // before-image check.
    let mut overlap = OracleChangeBatch::new(ORG, DB, OracleScn::new(12));
    for (key, value) in [
      (b"row-b".as_slice(), b"beta".as_slice()),
      (b"row-b2", b"beta2"),
    ] {
      overlap.push(OracleChange::insert(
        key.to_vec(),
        value.to_vec(),
        Tso::new(10),
        Tso::new(11),
      ));
    }
    overlap.push(OracleChange::insert(
      b"row-c".to_vec(),
      b"gamma".to_vec(),
      Tso::new(11),
      Tso::new(12),
    ));
    let checkpoint = applier.apply_batch(&overlap, &abort).await?;
    assert_eq!(checkpoint, OracleScn::new(12));
    assert_eq!(applier.checkpoint(), OracleScn::new(12));
    for (key, value) in [
      (b"row-a".as_slice(), b"alpha".as_slice()),
      (b"row-b", b"beta"),
      (b"row-b2", b"beta2"),
      (b"row-c", b"gamma"),
    ] {
      assert_eq!(read_key(&cluster, key).await.as_deref(), Some(value));
    }
    Ok::<(), Box<dyn StdError>>(())
  })
}

#[test]
fn mismatching_before_image_rolls_back_every_write() -> Result<(), Box<dyn StdError>> {
  let rt = MockRuntime::new()?;
  rt.block_on(async {
    let cluster = MockCluster::new();
    put_key(&cluster, b"row-1", b"old").await;
    let abort_source = AbortSource::new();
    let abort = abort_source.token();
    let mut applier = source(&cluster);

    let mut batch = OracleChangeBatch::new(ORG, DB, OracleScn::new(22));
    batch.push(OracleChange::update(
      b"row-1".to_vec(),
      b"stale".to_vec(),
      b"new".to_vec(),
      Tso::new(21),
      Tso::new(22),
    ));
    assert!(applier.apply_batch(&batch, &abort).await.is_err());
    assert_eq!(applier.checkpoint(), OracleScn::ZERO);
    assert_eq!(
      read_key(&cluster, b"row-1").await.as_deref(),
      Some(b"old".as_slice())
    );
    assert!(read_key(&cluster, &applier.slot_key()).await.is_none());
    Ok::<(), Box<dyn StdError>>(())
  })
}

#[test]
fn out_of_order_batch_is_rejected_without_writes() -> Result<(), Box<dyn StdError>> {
  let rt = MockRuntime::new()?;
  rt.block_on(async {
    let cluster = MockCluster::new();
    let abort_source = AbortSource::new();
    let abort = abort_source.token();
    let mut applier = source(&cluster);

    let mut batch = OracleChangeBatch::new(ORG, DB, OracleScn::new(25));
    batch.push(OracleChange::insert(
      b"row-1".to_vec(),
      b"a".to_vec(),
      Tso::new(23),
      Tso::new(24),
    ));
    batch.push(OracleChange::insert(
      b"row-2".to_vec(),
      b"b".to_vec(),
      Tso::new(21),
      Tso::new(23),
    ));
    assert!(applier.apply_batch(&batch, &abort).await.is_err());
    assert!(read_key(&cluster, b"row-1").await.is_none());
    assert!(read_key(&cluster, b"row-2").await.is_none());
    Ok::<(), Box<dyn StdError>>(())
  })
}

#[test]
fn foreign_scope_batch_is_rejected() -> Result<(), Box<dyn StdError>> {
  let rt = MockRuntime::new()?;
  rt.block_on(async {
    let cluster = MockCluster::new();
    let abort_source = AbortSource::new();
    let abort = abort_source.token();
    let mut applier = source(&cluster);
    let mut batch = insert_batch(21, b"row-1", b"alpha");
    batch.org_id = ORG + 1;
    assert!(applier.apply_batch(&batch, &abort).await.is_err());
    assert!(read_key(&cluster, b"row-1").await.is_none());
    Ok::<(), Box<dyn StdError>>(())
  })
}

#[test]
fn outbound_stream_round_trips_through_the_native_applier() -> Result<(), Box<dyn StdError>> {
  let rt = MockRuntime::new()?;
  rt.block_on(async {
    let cluster = MockCluster::new();
    put_key(&cluster, b"upd", b"old").await;
    put_key(&cluster, b"del", b"gone").await;

    let insert_value = b"alpha".to_vec();
    let update_old = b"old".to_vec();
    let update_new = b"new".to_vec();
    let delete_old = b"gone".to_vec();
    let mutation_li = [
      LogicalMutation {
        key: b"ins",
        change: MutationChange::Put(&insert_value),
        old_value: Some(&[]),
        start_ts: Tso::new(29),
        commit_ts: Tso::new(30),
        origin: CdcOrigin::Local,
      },
      LogicalMutation {
        key: b"upd",
        change: MutationChange::Put(&update_new),
        old_value: Some(&update_old),
        start_ts: Tso::new(29),
        commit_ts: Tso::new(30),
        origin: CdcOrigin::Local,
      },
      LogicalMutation {
        key: b"del",
        change: MutationChange::Delete,
        old_value: Some(&delete_old),
        start_ts: Tso::new(29),
        commit_ts: Tso::new(30),
        origin: CdcOrigin::Local,
      },
    ];
    let outbound = LogicalBatch {
      engine: EngineKind::Oracle,
      resolved_ts: Tso::new(30),
      mutation_li: &mutation_li,
    };
    let abort_source = AbortSource::new();
    let abort = abort_source.token();
    let mut sink = OracleReplSink::default();
    let frame = sink
      .encode_batch(&outbound, TimeoutBudget::empty(), &abort)
      .await?
      .expect("non-empty batch");

    let batch = decode_batch(ORG, DB, &frame.wire)?;
    assert_eq!(batch.scn, OracleScn::new(30));
    assert_eq!(batch.len(), 3);
    assert_eq!(batch.change_li[0].kind, OracleChangeKind::Insert);
    assert_eq!(batch.change_li[1].kind, OracleChangeKind::Update);
    assert_eq!(batch.change_li[2].kind, OracleChangeKind::Delete);

    let mut applier = source(&cluster);
    applier.apply_batch(&batch, &abort).await?;
    assert_eq!(
      read_key(&cluster, b"ins").await.as_deref(),
      Some(b"alpha".as_slice())
    );
    assert_eq!(
      read_key(&cluster, b"upd").await.as_deref(),
      Some(b"new".as_slice())
    );
    assert!(read_key(&cluster, b"del").await.is_none());
    Ok::<(), Box<dyn StdError>>(())
  })
}

#[test]
fn inbound_writes_are_not_echoed_by_the_loop_filtered_feed() -> Result<(), Box<dyn StdError>> {
  let rt = MockRuntime::new()?;
  rt.block_on(async {
    let cluster = MockCluster::new();
    let abort_source = AbortSource::new();
    let abort = abort_source.token();
    let mut applier = source(&cluster);
    let batch = insert_batch(21, b"row-1", b"alpha");
    applier.apply_batch(&batch, &abort).await?;

    let codec: KeyspaceCodec = cluster.codec("anydb")?;
    let (start, end) = codec.mce_bound();
    let filtered = cluster
      .poll_commit(CdcPollReq {
        observed_start: start.clone(),
        observed_end: end.clone(),
        checkpoint_ts: 0,
        filter_loop: true,
        extra_op_old_value: false,
      })
      .await?;
    assert!(
      filtered
        .row_li
        .iter()
        .all(|row| !row.key.ends_with(b"row-1")),
      "inbound write echoed into CDC"
    );

    let unfiltered = cluster
      .poll_commit(CdcPollReq {
        observed_start: start,
        observed_end: end,
        checkpoint_ts: 0,
        filter_loop: false,
        extra_op_old_value: false,
      })
      .await?;
    assert!(
      unfiltered.row_li.iter().any(|row| {
        row.key.ends_with(b"row-1") && row.txn_source == u64::from(source_tag().get())
      }),
      "rows: {:?}",
      unfiltered.row_li
    );
    Ok::<(), Box<dyn StdError>>(())
  })
}

#[test]
fn checkpoint_and_replay_keys_are_oracle_scoped() {
  assert_eq!(checkpoint_key(1, 2, 9), repl_slot_key(1, 2, 9));
  assert_ne!(checkpoint_key(1, 2, 9), repl_slot_key(1, 2, 8));
  assert_eq!(replay_prefix(7), row_prefix(7, None));
  assert_eq!(pipeline_cfg(Tso::ZERO).engine(), Some(EngineKind::Oracle));
  assert_eq!(source_tag().get(), 3);
  assert_eq!(OracleScn::from_tso(Tso::new(5)).get(), 5);
  assert_eq!(OracleScn::new(5).to_tso(), Tso::new(5));
  assert_eq!(
    OracleScn::from_tso(OracleScn::new(7).to_tso()),
    OracleScn::new(7)
  );
  assert_eq!(ReplicaTag::new(3).expect("tag").get(), source_tag().get());
}

#[test]
fn sink_encodes_complete_records_across_tns_packets() {
  let abort_source = AbortSource::new();
  let abort = abort_source.token();
  let key = vec![b'k'; 6000];
  let value = vec![b'v'; 3000];
  let old = vec![b'o'; 3000];
  let mutation_li = [LogicalMutation {
    key: &key,
    change: MutationChange::Put(&value),
    old_value: Some(&old),
    start_ts: Tso::new(1),
    commit_ts: Tso::new(2),
    origin: CdcOrigin::Replica(ReplicaTag::new(3).expect("tag")),
  }];
  let batch = LogicalBatch {
    engine: EngineKind::Oracle,
    resolved_ts: Tso::new(21),
    mutation_li: &mutation_li,
  };
  let mut sink = OracleReplSink::default();
  let frame = block_on(sink.encode_batch(&batch, TimeoutBudget::empty(), &abort))
    .expect("encode")
    .expect("non-empty batch");
  assert_eq!(frame.mutation_cnt, 1);
  let payload_li = data_payloads(&frame.wire);
  assert!(payload_li.len() > 1, "batch must span multiple TNS packets");
  let payload: Vec<u8> = payload_li.concat();
  assert_eq!(&payload[..8], anydb_oracle_repl::BATCH_MAGIC);
  let mut off = 8;
  let resolved = &payload[off..off + 8];
  assert_eq!(resolved, &21_u64.to_be_bytes());
  off += 8;
  assert_eq!(take_u32(&payload, &mut off), 1);
  let flags = payload[off];
  off += 1;
  assert_eq!(flags & 0x01, 0);
  assert_eq!(flags & 0x02, 0x02);
  assert_eq!(payload[off], 3);
  off += 1;
  assert_eq!(take_bytes(&payload, &mut off), key.as_slice());
  assert_eq!(take_bytes(&payload, &mut off), value.as_slice());
  assert_eq!(take_bytes(&payload, &mut off), old.as_slice());
  assert_eq!(&payload[off..off + 8], &1_u64.to_be_bytes());
  off += 8;
  assert_eq!(&payload[off..off + 8], &2_u64.to_be_bytes());
}

#[test]
fn missing_before_image_is_rejected() {
  let abort_source = AbortSource::new();
  let abort = abort_source.token();
  let mutation_li = [LogicalMutation {
    key: b"HR.EMP",
    change: MutationChange::Put(b"value"),
    old_value: None,
    start_ts: Tso::new(1),
    commit_ts: Tso::new(2),
    origin: CdcOrigin::Local,
  }];
  let batch = LogicalBatch {
    engine: EngineKind::Oracle,
    resolved_ts: Tso::new(21),
    mutation_li: &mutation_li,
  };
  let mut sink = OracleReplSink::default();
  assert!(block_on(sink.encode_batch(&batch, TimeoutBudget::empty(), &abort)).is_err());
}

#[test]
fn empty_batch_emits_no_frame_and_ack_advances() {
  let abort_source = AbortSource::new();
  let abort = abort_source.token();
  let batch = LogicalBatch {
    engine: EngineKind::Oracle,
    resolved_ts: Tso::new(21),
    mutation_li: &[],
  };
  let mut sink = OracleReplSink::default();
  assert!(
    block_on(sink.encode_batch(&batch, TimeoutBudget::empty(), &abort))
      .expect("encode")
      .is_none()
  );
  block_on(sink.ack_watermark(Tso::new(9), TimeoutBudget::empty(), &abort)).expect("ack");
  assert_eq!(sink.ack(), Tso::new(9));
}

/// Encodes one mutation batch with `origin` and the given timestamps.
fn encode_with_origin(
  origin: CdcOrigin,
  resolved: u64,
  key: &[u8],
  value: &[u8],
  start: u64,
  commit: u64,
) -> Vec<u8> {
  let mutation_li = [LogicalMutation {
    key,
    change: MutationChange::Put(value),
    old_value: Some(&[]),
    start_ts: Tso::new(start),
    commit_ts: Tso::new(commit),
    origin,
  }];
  let batch = LogicalBatch {
    engine: EngineKind::Oracle,
    resolved_ts: Tso::new(resolved),
    mutation_li: &mutation_li,
  };
  let abort_source = AbortSource::new();
  let abort = abort_source.token();
  let mut sink = OracleReplSink::default();
  block_on(sink.encode_batch(&batch, TimeoutBudget::empty(), &abort))
    .expect("encode")
    .expect("non-empty batch")
    .wire
}

/// Reassembles and refragments one frame payload, keeping the wire valid.
fn mutate_payload(wire: &[u8], edit: impl FnOnce(&mut [u8])) -> Vec<u8> {
  let mut payload = data_payloads(wire).concat();
  edit(&mut payload);
  let mut out = Vec::new();
  fragment_into(
    TnsKind::Data,
    &payload,
    usize::from(TNS_DEFAULT_SDU),
    &mut out,
  )
  .expect("refragment");
  out
}

#[test]
fn decoder_drops_the_echo_of_its_own_replica_tag() -> Result<(), Box<dyn StdError>> {
  let rt = MockRuntime::new()?;
  rt.block_on(async {
    let cluster = MockCluster::new();
    let wire = encode_with_origin(
      CdcOrigin::Replica(source_tag()),
      30,
      b"loop",
      b"echo",
      29,
      30,
    );
    let batch = decode_batch(ORG, DB, &wire)?;
    assert_eq!(batch.scn, OracleScn::new(30));
    assert!(batch.is_empty(), "own replica echo must be dropped");

    let abort_source = AbortSource::new();
    let abort = abort_source.token();
    let mut applier = source(&cluster);
    assert_eq!(
      applier.apply_batch(&batch, &abort).await?,
      OracleScn::new(30)
    );
    assert!(read_key(&cluster, b"loop").await.is_none());
    Ok::<(), Box<dyn StdError>>(())
  })
}

#[test]
fn decoder_keeps_a_foreign_replica_change() -> Result<(), Box<dyn StdError>> {
  let rt = MockRuntime::new()?;
  rt.block_on(async {
    let cluster = MockCluster::new();
    let foreign = ReplicaTag::new(1).expect("pg tag");
    let wire = encode_with_origin(CdcOrigin::Replica(foreign), 31, b"pg-row", b"value", 30, 31);
    let batch = decode_batch(ORG, DB, &wire)?;
    assert_eq!(batch.len(), 1);
    assert_eq!(batch.change_li[0].kind, OracleChangeKind::Insert);

    let abort_source = AbortSource::new();
    let abort = abort_source.token();
    let mut applier = source(&cluster);
    applier.apply_batch(&batch, &abort).await?;
    assert_eq!(
      read_key(&cluster, b"pg-row").await.as_deref(),
      Some(b"value".as_slice())
    );
    Ok::<(), Box<dyn StdError>>(())
  })
}

#[test]
fn decoder_rejects_unknown_flags_and_an_inconsistent_origin() -> Result<(), Box<dyn StdError>> {
  let wire = encode_with_origin(CdcOrigin::Local, 30, b"row", b"v", 29, 30);
  let unknown = mutate_payload(&wire, |payload| payload[20] |= 0x04);
  assert!(decode_batch(ORG, DB, &unknown).is_err());
  let inconsistent = mutate_payload(&wire, |payload| payload[20] |= 0x02);
  assert!(decode_batch(ORG, DB, &inconsistent).is_err());
  Ok(())
}

#[test]
fn decoder_rejects_a_change_committed_above_the_batch_scn() {
  let wire = encode_with_origin(CdcOrigin::Local, 20, b"row", b"v", 19, 30);
  assert!(decode_batch(ORG, DB, &wire).is_err());
}

#[test]
fn ddl_change_is_rejected_before_any_write() -> Result<(), Box<dyn StdError>> {
  let rt = MockRuntime::new()?;
  rt.block_on(async {
    let cluster = MockCluster::new();
    let abort_source = AbortSource::new();
    let abort = abort_source.token();
    let mut applier = source(&cluster);
    let mut batch = OracleChangeBatch::new(ORG, DB, OracleScn::new(40));
    batch.push(
      OracleChange::insert(b"row".to_vec(), b"v".to_vec(), Tso::new(39), Tso::new(40))
        .with_table("HR.EMP")
        .with_ddl("ALTER TABLE HR.EMP ADD (NOTE VARCHAR2(40))"),
    );
    assert!(applier.apply_batch(&batch, &abort).await.is_err());
    assert_eq!(applier.checkpoint(), OracleScn::ZERO);
    assert!(read_key(&cluster, b"row").await.is_none());
    assert!(read_key(&cluster, &applier.slot_key()).await.is_none());
    Ok::<(), Box<dyn StdError>>(())
  })
}

#[test]
fn stale_applier_cannot_move_the_slot_checkpoint_backwards() -> Result<(), Box<dyn StdError>> {
  let rt = MockRuntime::new()?;
  rt.block_on(async {
    let cluster = MockCluster::new();
    let abort_source = AbortSource::new();
    let abort = abort_source.token();
    let mut fresh = source(&cluster);
    fresh
      .apply_batch(&insert_batch(30, b"row-a", b"a"), &abort)
      .await?;

    let mut stale = source(&cluster);
    let advanced = stale
      .apply_batch(&insert_batch(21, b"row-b", b"b"), &abort)
      .await?;
    assert_eq!(advanced, OracleScn::new(30));
    assert_eq!(stale.checkpoint(), OracleScn::new(30));
    // The stale batch is rolled back with its checkpoint, so its data never lands.
    assert!(read_key(&cluster, b"row-b").await.is_none());

    let slot = read_key(&cluster, &stale.slot_key())
      .await
      .expect("slot row");
    assert_eq!(
      u64::from_be_bytes(slot[1..].try_into().expect("eight bytes")),
      30
    );
    Ok::<(), Box<dyn StdError>>(())
  })
}

#[test]
fn data_and_checkpoint_commit_in_one_transaction() -> Result<(), Box<dyn StdError>> {
  let rt = MockRuntime::new()?;
  rt.block_on(async {
    let cluster = MockCluster::new();
    let abort_source = AbortSource::new();
    let abort = abort_source.token();
    let mut applier = source(&cluster);
    let before = cluster.prewrite_call_cnt();
    applier
      .apply_batch(&insert_batch(21, b"row-1", b"a"), &abort)
      .await?;
    let after = cluster.prewrite_call_cnt();
    assert_eq!(
      after - before,
      1,
      "data and checkpoint must share one prewrite, delta={}",
      after - before
    );

    let slot = read_key(&cluster, &applier.slot_key())
      .await
      .expect("slot row");
    assert_eq!(
      u64::from_be_bytes(slot[1..].try_into().expect("eight bytes")),
      21
    );
    assert_eq!(
      read_key(&cluster, b"row-1").await.as_deref(),
      Some(b"a".as_slice())
    );
    Ok::<(), Box<dyn StdError>>(())
  })
}

#[test]
fn failed_prewrite_rolls_back_both_data_and_checkpoint() -> Result<(), Box<dyn StdError>> {
  let rt = MockRuntime::new()?;
  rt.block_on(async {
    let cluster = MockCluster::new();
    let abort_source = AbortSource::new();
    let abort = abort_source.token();
    let mut applier = source(&cluster);
    cluster.inject_prewrite_conflict();
    assert!(
      applier
        .apply_batch(&insert_batch(21, b"row-1", b"a"), &abort)
        .await
        .is_err()
    );
    assert_eq!(applier.checkpoint(), OracleScn::ZERO);
    assert!(read_key(&cluster, b"row-1").await.is_none());
    assert!(read_key(&cluster, &applier.slot_key()).await.is_none());
    Ok::<(), Box<dyn StdError>>(())
  })
}

#[test]
fn a_late_change_failure_rolls_back_earlier_changes_and_the_slot() -> Result<(), Box<dyn StdError>>
{
  let rt = MockRuntime::new()?;
  rt.block_on(async {
    let cluster = MockCluster::new();
    put_key(&cluster, b"row-upd", b"old").await;
    let abort_source = AbortSource::new();
    let abort = abort_source.token();
    let mut applier = source(&cluster);

    let mut batch = OracleChangeBatch::new(ORG, DB, OracleScn::new(22));
    batch.push(OracleChange::insert(
      b"row-ins".to_vec(),
      b"new".to_vec(),
      Tso::new(21),
      Tso::new(22),
    ));
    batch.push(OracleChange::update(
      b"row-upd".to_vec(),
      b"stale".to_vec(),
      b"fresh".to_vec(),
      Tso::new(21),
      Tso::new(22),
    ));
    assert!(applier.apply_batch(&batch, &abort).await.is_err());

    assert_eq!(applier.checkpoint(), OracleScn::ZERO);
    assert!(read_key(&cluster, b"row-ins").await.is_none());
    assert_eq!(
      read_key(&cluster, b"row-upd").await.as_deref(),
      Some(b"old".as_slice())
    );
    assert!(read_key(&cluster, &applier.slot_key()).await.is_none());
    Ok::<(), Box<dyn StdError>>(())
  })
}

#[test]
fn restart_resumes_from_the_slot_and_skips_replayed_scn() -> Result<(), Box<dyn StdError>> {
  let rt = MockRuntime::new()?;
  rt.block_on(async {
    let cluster = MockCluster::new();
    let abort_source = AbortSource::new();
    let abort = abort_source.token();
    let mut applier = source(&cluster);
    applier
      .apply_batch(&insert_batch(21, b"row-1", b"a"), &abort)
      .await?;
    applier
      .apply_batch(&insert_batch(30, b"row-2", b"b"), &abort)
      .await?;

    let mut resumed =
      OracleReplSource::resume(client(&cluster), ORG, DB, INBOUND_SLOT_ID, OracleScn::ZERO).await?;
    assert_eq!(resumed.checkpoint(), OracleScn::new(30));
    assert_eq!(
      resumed
        .apply_batch(&insert_batch(21, b"row-1", b"a"), &abort)
        .await?,
      OracleScn::new(30)
    );
    assert_eq!(
      resumed
        .apply_batch(&insert_batch(30, b"row-2", b"b"), &abort)
        .await?,
      OracleScn::new(30)
    );
    assert_eq!(
      read_key(&cluster, b"row-1").await.as_deref(),
      Some(b"a".as_slice())
    );
    Ok::<(), Box<dyn StdError>>(())
  })
}

/// Splits one wire stream into its TNS DATA payloads.
fn data_payloads(wire: &[u8]) -> Vec<Vec<u8>> {
  let mut payload_li = Vec::new();
  let mut off = 0;
  while off < wire.len() {
    let (header, _) = split_packet(&wire[off..]).expect("complete packet");
    let total = usize::from(header.total_len);
    let packet =
      TnsDataPacket::decode(&wire[off..off + total], TNS_VERSION_DESIRED).expect("data packet");
    assert_eq!(packet.data_flags, 0);
    payload_li.push(packet.body.to_vec());
    off += total;
  }
  payload_li
}

/// Reads one big-endian `u32` from `payload`.
fn take_u32(payload: &[u8], off: &mut usize) -> u32 {
  let raw = &payload[*off..*off + 4];
  *off += 4;
  u32::from_be_bytes([raw[0], raw[1], raw[2], raw[3]])
}

/// Reads one length-prefixed byte string from `payload`.
fn take_bytes<'a>(payload: &'a [u8], off: &mut usize) -> &'a [u8] {
  let len = take_u32(payload, off) as usize;
  let bytes = &payload[*off..*off + len];
  *off += len;
  bytes
}
