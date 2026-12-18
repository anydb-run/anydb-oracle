use anydb_base::OwnedDatum;
use anydb_oracle_plsql::{Error, RunOutcome, compile_block, run_block};
use anydb_sql_vm::CallCfg;

use crate::support::{MockHost, block_on, row, text};

fn run(src: &str, row_li: Vec<Vec<OwnedDatum>>) -> (RunOutcome, MockHost) {
  let compiled = compile_block(src).expect("block compiles");
  let mut host = MockHost::new();
  host.set_row_li("FROM t", row_li);
  let outcome =
    block_on(run_block(&compiled, &mut host, CallCfg::default())).expect("block executes");
  (outcome, host)
}

fn val(outcome: &RunOutcome, name: &str) -> String {
  text(outcome.value(name).expect("captured variable"))
}

#[test]
fn explicit_cursor_fetch_rowcount_and_isopen() {
  let (outcome, _host) = run(
    "DECLARE
       CURSOR c IS SELECT id FROM t;
       v NUMBER;
       cnt NUMBER := 0;
       rc NUMBER := 0;
       opened BOOLEAN;
       closed BOOLEAN;
       before BOOLEAN;
     BEGIN
       before := c%ISOPEN;
       OPEN c;
       opened := c%ISOPEN;
       LOOP
         FETCH c INTO v;
         EXIT WHEN c%NOTFOUND;
         cnt := cnt + 1;
         rc := c%ROWCOUNT;
       END LOOP;
       CLOSE c;
       closed := c%ISOPEN;
     END;",
    vec![row(10), row(20), row(30)],
  );
  assert_eq!(val(&outcome, "CNT"), "3");
  assert_eq!(val(&outcome, "RC"), "3");
  assert_eq!(val(&outcome, "BEFORE"), "false");
  assert_eq!(val(&outcome, "OPENED"), "true");
  assert_eq!(val(&outcome, "CLOSED"), "false");
}

#[test]
fn cursor_for_loop_reads_record_fields() {
  let compiled = compile_block(
    "DECLARE
       CURSOR c IS SELECT id FROM t;
       sum NUMBER := 0;
     BEGIN
       FOR rec IN c LOOP
         sum := sum + rec.ID;
       END LOOP;
     END;",
  )
  .expect("block compiles");
  let mut host = MockHost::new();
  host.queue_cursor(vec![row(1), row(2), row(3)]);
  let outcome =
    block_on(run_block(&compiled, &mut host, CallCfg::default())).expect("block executes");
  assert_eq!(val(&outcome, "SUM"), "6");
}

#[test]
fn implicit_cursor_for_loop() {
  let (outcome, _host) = run(
    "DECLARE sum NUMBER := 0;
     BEGIN
       FOR rec IN (SELECT id FROM t) LOOP
         sum := sum + rec.ID;
       END LOOP;
     END;",
    vec![row(4), row(5)],
  );
  assert_eq!(val(&outcome, "SUM"), "9");
}

#[test]
fn bulk_collect_select_exposes_count_and_elements() {
  let (outcome, _host) = run(
    "DECLARE coll NUMBER; n NUMBER; second NUMBER;
     BEGIN
       SELECT id BULK COLLECT INTO coll FROM t;
       n := coll.COUNT;
       second := coll(2);
     END;",
    vec![row(4), row(5), row(6)],
  );
  assert_eq!(val(&outcome, "N"), "3");
  assert_eq!(val(&outcome, "SECOND"), "5");
}

#[test]
fn bulk_collect_fetch_honours_limit() {
  let (outcome, _host) = run(
    "DECLARE
       CURSOR c IS SELECT id FROM t;
       coll NUMBER;
       n NUMBER;
     BEGIN
       OPEN c;
       FETCH c BULK COLLECT INTO coll LIMIT 2;
       n := coll.COUNT;
       CLOSE c;
     END;",
    vec![row(7), row(8), row(9)],
  );
  assert_eq!(val(&outcome, "N"), "2");
}

#[test]
fn sql_isopen_is_always_false_for_implicit_cursors() {
  let (outcome, _host) = run(
    "DECLARE v BOOLEAN;
     BEGIN
       v := SQL%ISOPEN;
     END;",
    Vec::new(),
  );
  assert_eq!(val(&outcome, "V"), "false");
}

#[test]
fn cursor_rowtype_local_reads_and_writes_fields() {
  let (outcome, _host) = run(
    "DECLARE
       CURSOR c IS SELECT id FROM t;
       r c%ROWTYPE;
       n NUMBER;
       m NUMBER;
     BEGIN
       OPEN c;
       FETCH c INTO r.ID;
       n := r.ID;
       r.ID := 9;
       m := r.ID;
       CLOSE c;
     END;",
    vec![row(5)],
  );
  assert_eq!(val(&outcome, "N"), "5");
  assert_eq!(val(&outcome, "M"), "9");
}

#[test]
fn table_rowtype_local_reads_and_writes_fields() {
  let (outcome, _host) = run(
    "DECLARE r t%ROWTYPE; n NUMBER; BEGIN r.ID := 9; n := r.ID; END;",
    Vec::new(),
  );
  assert_eq!(val(&outcome, "N"), "9");
}

#[test]
fn repeated_limited_bulk_fetches_advance_and_replace() {
  let (outcome, _host) = run(
    "DECLARE
       CURSOR c IS SELECT id FROM t;
       coll NUMBER;
       first_batch NUMBER;
       second_batch NUMBER;
       last NUMBER;
     BEGIN
       OPEN c;
       FETCH c BULK COLLECT INTO coll LIMIT 2;
       first_batch := coll.COUNT;
       FETCH c BULK COLLECT INTO coll LIMIT 2;
       second_batch := coll.COUNT;
       last := coll(1);
       CLOSE c;
     END;",
    vec![row(1), row(2), row(3)],
  );
  assert_eq!(val(&outcome, "FIRST_BATCH"), "2");
  assert_eq!(val(&outcome, "SECOND_BATCH"), "1");
  assert_eq!(val(&outcome, "LAST"), "3");
}

#[test]
fn bulk_fetch_found_follows_the_fetched_row_count() {
  let (outcome, _host) = run(
    "DECLARE
       CURSOR c IS SELECT id FROM t;
       coll NUMBER;
       f BOOLEAN;
       nf BOOLEAN;
       n NUMBER;
     BEGIN
       OPEN c;
       FETCH c BULK COLLECT INTO coll;
       f := SQL%FOUND;
       nf := SQL%NOTFOUND;
       n := coll.COUNT;
       CLOSE c;
     END;",
    vec![row(1), row(2)],
  );
  assert_eq!(val(&outcome, "N"), "2");
  assert_eq!(val(&outcome, "F"), "true");
  assert_eq!(val(&outcome, "NF"), "false");
}

#[test]
fn empty_bulk_fetch_clears_found() {
  let (outcome, _host) = run(
    "DECLARE
       CURSOR c IS SELECT id FROM t;
       coll NUMBER;
       f BOOLEAN := TRUE;
       n NUMBER;
     BEGIN
       OPEN c;
       FETCH c BULK COLLECT INTO coll;
       f := SQL%FOUND;
       n := coll.COUNT;
       CLOSE c;
     END;",
    Vec::new(),
  );
  assert_eq!(val(&outcome, "N"), "0");
  assert_eq!(val(&outcome, "F"), "false");
}

#[test]
fn bulk_fetch_rejects_null_or_negative_limit() {
  for limit in ["NULL", "-1"] {
    let src = format!(
      "DECLARE CURSOR c IS SELECT id FROM t; coll NUMBER; lim NUMBER := {limit};
       BEGIN
         OPEN c;
         FETCH c BULK COLLECT INTO coll LIMIT lim;
         CLOSE c;
       END;"
    );
    let compiled = compile_block(&src).expect("block compiles");
    let mut host = MockHost::new();
    host.set_row_li("FROM t", vec![row(1)]);
    let error = block_on(run_block(&compiled, &mut host, CallCfg::default()))
      .expect_err("invalid LIMIT is rejected");
    assert!(matches!(error, Error::Vm(_)));
  }
}

#[test]
fn bulk_fetch_on_a_closed_cursor_is_rejected() {
  let compiled = compile_block(
    "DECLARE
       CURSOR c IS SELECT id FROM t;
       coll NUMBER;
     BEGIN
       OPEN c;
       CLOSE c;
       FETCH c BULK COLLECT INTO coll;
     END;",
  )
  .expect("block compiles");
  let mut host = MockHost::new();
  host.set_row_li("FROM t", vec![row(1)]);
  let error = block_on(run_block(&compiled, &mut host, CallCfg::default()))
    .expect_err("closed cursor is rejected");
  assert!(matches!(error, Error::Vm(_)));
}

#[test]
fn bulk_fetch_reads_the_query_from_open_for() {
  let (outcome, _host) = run(
    "DECLARE
       CURSOR c IS SELECT id FROM t;
       coll NUMBER;
       n NUMBER;
     BEGIN
       OPEN c FOR SELECT id FROM t;
       FETCH c BULK COLLECT INTO coll;
       n := coll.COUNT;
       CLOSE c;
     END;",
    vec![row(1), row(2), row(3)],
  );
  assert_eq!(val(&outcome, "N"), "3");
}

#[test]
fn reopening_a_cursor_resets_found_and_count() {
  let (outcome, _host) = run(
    "DECLARE
       CURSOR c IS SELECT id FROM t;
       v NUMBER;
       first_found BOOLEAN;
       second_found BOOLEAN;
       rc NUMBER := -1;
     BEGIN
       OPEN c;
       FETCH c INTO v;
       first_found := c%FOUND;
       CLOSE c;
       OPEN c;
       second_found := c%FOUND;
       rc := c%ROWCOUNT;
       CLOSE c;
     END;",
    vec![row(1), row(2)],
  );
  assert_eq!(val(&outcome, "FIRST_FOUND"), "true");
  assert_eq!(val(&outcome, "SECOND_FOUND"), "NULL");
  assert_eq!(val(&outcome, "RC"), "0");
}
