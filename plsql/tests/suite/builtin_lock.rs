//! `DBMS_LOCK` shared/exclusive compatibility, fencing and expiry.

use anydb_base::LeaseOwnerId;
use anydb_oracle_plsql::{
  Error,
  builtin::{DbmsLock, LockMode, LockStore, LockTarget},
};
use anydb_sql_vm::RoutineHostSpi;

use crate::support::{BuiltinMockHost, MemoryLockStore, block_on, builtin_host};

fn owner(tag: u8) -> LeaseOwnerId {
  LeaseOwnerId::new([tag; 16])
}

fn lock(store: &MemoryLockStore, tag: u8) -> DbmsLock<MemoryLockStore> {
  DbmsLock::new(store.clone(), owner(tag))
}

fn request(lock: &mut DbmsLock<MemoryLockStore>, id: i64, mode: LockMode) -> i64 {
  block_on(lock.request(&LockTarget::Id(id), mode, 0, false)).expect("request")
}

#[test]
fn shared_holders_coexist_and_block_exclusive() {
  let store = MemoryLockStore::new();
  let mut first = lock(&store, 1);
  let mut second = lock(&store, 2);
  assert_eq!(request(&mut first, 7, LockMode::Share), 0);
  assert_eq!(request(&mut second, 7, LockMode::Share), 0);
  let mut third = lock(&store, 3);
  assert_eq!(request(&mut third, 7, LockMode::Exclusive), 1);
  assert_eq!(
    block_on(first.release(&LockTarget::Id(7))).expect("release"),
    0
  );
  assert_eq!(
    block_on(second.release(&LockTarget::Id(7))).expect("release"),
    0
  );
  assert_eq!(request(&mut third, 7, LockMode::Exclusive), 0);
}

#[test]
fn owner_fencing_keeps_other_nodes_out() {
  let store = MemoryLockStore::new();
  let mut node_a = lock(&store, 1);
  let mut node_b = lock(&store, 2);
  assert_eq!(request(&mut node_a, 11, LockMode::Exclusive), 0);
  assert_eq!(
    block_on(node_b.release(&LockTarget::Id(11))).expect("release"),
    4
  );
  assert_eq!(request(&mut node_b, 11, LockMode::Exclusive), 1);
  assert_eq!(
    block_on(node_a.release(&LockTarget::Id(11))).expect("release"),
    0
  );
  assert_eq!(request(&mut node_b, 11, LockMode::Exclusive), 0);
}

#[test]
fn expired_lease_allows_takeover() {
  let store = MemoryLockStore::new();
  let mut node_a = lock(&store, 1);
  node_a.set_ttl_ms(100);
  assert_eq!(request(&mut node_a, 12, LockMode::Exclusive), 0);
  store.advance_ms(50);
  let mut node_b = lock(&store, 2);
  assert_eq!(request(&mut node_b, 12, LockMode::Exclusive), 1);
  store.advance_ms(60);
  assert_eq!(request(&mut node_b, 12, LockMode::Exclusive), 0);
}

#[test]
fn convert_waits_for_conflicting_holders() {
  let store = MemoryLockStore::new();
  let mut first = lock(&store, 1);
  let mut second = lock(&store, 2);
  assert_eq!(request(&mut first, 13, LockMode::Share), 0);
  assert_eq!(request(&mut second, 13, LockMode::Share), 0);
  assert_eq!(
    block_on(first.convert(&LockTarget::Id(13), LockMode::Exclusive, 0)).expect("convert"),
    1
  );
  assert_eq!(
    block_on(second.release(&LockTarget::Id(13))).expect("release"),
    0
  );
  assert_eq!(
    block_on(first.convert(&LockTarget::Id(13), LockMode::Exclusive, 1_000)).expect("convert"),
    0
  );
}

#[test]
fn allocate_unique_maps_a_stable_handle() {
  let store = MemoryLockStore::new();
  let mut session = lock(&store, 1);
  let handle = session.allocate_unique("nightly-job").expect("allocate");
  let again = session.allocate_unique("nightly-job").expect("allocate");
  assert_eq!(handle, again);
  let status = block_on(session.request(
    &LockTarget::Handle(handle.clone()),
    LockMode::Exclusive,
    0,
    false,
  ))
  .expect("request");
  assert_eq!(status, 0);
  assert_eq!(
    block_on(session.release(&LockTarget::Handle(handle.clone()))).expect("release"),
    0
  );
  let mut other = lock(&store, 2);
  assert_eq!(
    block_on(other.request(&LockTarget::Handle(handle), LockMode::Exclusive, 0, false))
      .expect("request"),
    0
  );
}

#[test]
fn abort_token_cancels_a_waiting_request() {
  let store = MemoryLockStore::new();
  let mut first = lock(&store, 1);
  let mut second = lock(&store, 2);
  assert_eq!(request(&mut first, 14, LockMode::Exclusive), 0);
  store.set_aborted(true);
  let error = block_on(second.request(&LockTarget::Id(14), LockMode::Exclusive, 10_000, false))
    .expect_err("aborted");
  assert!(matches!(error, Error::Builtin { code: 1013, .. }));
}

fn builtin_session() -> (BuiltinMockHost, MemoryLockStore) {
  let host = builtin_host();
  let store = host.lock().store().clone();
  (host, store)
}

#[test]
fn requesting_any_held_mode_reports_already_held() {
  let store = MemoryLockStore::new();
  let mut session = lock(&store, 1);
  assert_eq!(request(&mut session, 15, LockMode::Share), 0);
  assert_eq!(request(&mut session, 15, LockMode::Exclusive), 4);
  let mut other = lock(&store, 2);
  assert_eq!(request(&mut other, 15, LockMode::Share), 0);
}

#[test]
fn release_on_commit_drops_the_grant_at_commit() {
  let (mut host, store) = builtin_session();
  assert_eq!(
    block_on(
      host
        .lock_mut()
        .request(&LockTarget::Id(16), LockMode::Exclusive, 0, true)
    )
    .expect("request"),
    0
  );
  let mut other = lock(&store, 2);
  assert_eq!(request(&mut other, 16, LockMode::Exclusive), 1);
  block_on(host.commit()).expect("commit");
  assert_eq!(request(&mut other, 16, LockMode::Exclusive), 0);
}

#[test]
fn release_on_commit_drops_the_grant_at_rollback() {
  let (mut host, store) = builtin_session();
  assert_eq!(
    block_on(
      host
        .lock_mut()
        .request(&LockTarget::Id(17), LockMode::Exclusive, 0, true)
    )
    .expect("request"),
    0
  );
  let mut other = lock(&store, 2);
  assert_eq!(request(&mut other, 17, LockMode::Exclusive), 1);
  block_on(host.rollback()).expect("rollback");
  assert_eq!(request(&mut other, 17, LockMode::Exclusive), 0);
}

#[test]
fn sleep_is_bounded() {
  let store = MemoryLockStore::new();
  let mut session = lock(&store, 1);
  block_on(session.sleep_seconds(0.5)).expect("sleep");
  assert_eq!(store.now(), 500);
  assert!(matches!(
    block_on(session.sleep_seconds(-1.0)),
    Err(Error::Builtin { code: 6_502, .. })
  ));
}

#[test]
fn lock_table_generation_advances_on_every_change() {
  let store = MemoryLockStore::new();
  let mut session = lock(&store, 1);
  let before = store.change_epoch();
  assert_eq!(request(&mut session, 18, LockMode::Exclusive), 0);
  assert!(store.change_epoch() > before);
  let after_grant = store.change_epoch();
  store.advance_ms(1);
  assert!(store.change_epoch() > after_grant);
}
