//! PL/SQL blocks dispatching `DBMS_*` and `UTL_*` through the routine host.

use anydb_base::OwnedDatum;
use anydb_oracle_plsql::{builtin::DbmsRandom, compile_block, run_block};
use anydb_sql_vm::CallCfg;

use crate::support::{block_on, builtin_host, row};

#[test]
fn sys_qualified_create_temporary_keeps_the_blob_kind() {
  let block = compile_block(
    "DECLARE
       b BLOB;
       n NUMBER;
     BEGIN
       SYS.DBMS_LOB.CREATETEMPORARY(b, TRUE);
       DBMS_LOB.WRITEAPPEND(b, 2, UTL_RAW.CAST_TO_RAW('ab'));
       n := DBMS_LOB.GETLENGTH(b);
     END;",
  )
  .expect("compiles");
  let mut host = builtin_host();
  let outcome = block_on(run_block(&block, &mut host, CallCfg::default())).expect("runs");
  assert_eq!(outcome.value("N"), Some(&OwnedDatum::Int8(2)));
}

#[test]
fn dbms_output_writes_through_the_marker_seam() {
  let block = compile_block(
    "BEGIN
       DBMS_OUTPUT.ENABLE;
       DBMS_OUTPUT.PUT_LINE('hello');
       DBMS_OUTPUT.PUT_LINE;
       DBMS_OUTPUT.PUT_LINE(42);
       DBMS_OUTPUT.PUT('world');
       DBMS_OUTPUT.NEW_LINE;
     END;",
  )
  .expect("compiles");
  let mut host = builtin_host();
  block_on(run_block(&block, &mut host, CallCfg::default())).expect("runs");
  assert_eq!(host.output().contents(), "hello\n\n42\nworld\n");
}

#[test]
fn dbms_output_get_line_binds_out_parameters() {
  let block = compile_block(
    "DECLARE
       line VARCHAR2(32);
       status NUMBER;
     BEGIN
       DBMS_OUTPUT.ENABLE;
       DBMS_OUTPUT.PUT_LINE('first');
       DBMS_OUTPUT.GET_LINE(line, status);
     END;",
  )
  .expect("compiles");
  let mut host = builtin_host();
  let outcome = block_on(run_block(&block, &mut host, CallCfg::default())).expect("runs");
  assert_eq!(
    outcome.value("LINE"),
    Some(&OwnedDatum::Text("first".into()))
  );
  assert_eq!(outcome.value("STATUS"), Some(&OwnedDatum::Int8(0)));
}

#[test]
fn dbms_output_get_line_reports_no_more_lines() {
  let block = compile_block(
    "DECLARE
       line VARCHAR2(32);
       status NUMBER;
     BEGIN
       DBMS_OUTPUT.ENABLE;
       DBMS_OUTPUT.GET_LINE(line, status);
     END;",
  )
  .expect("compiles");
  let mut host = builtin_host();
  let outcome = block_on(run_block(&block, &mut host, CallCfg::default())).expect("runs");
  assert_eq!(outcome.value("LINE"), Some(&OwnedDatum::Null));
  assert_eq!(outcome.value("STATUS"), Some(&OwnedDatum::Int8(1)));
}

#[test]
fn dbms_output_get_line_batch_binds_a_collection() {
  let block = compile_block(
    "DECLARE
       TYPE chararr IS TABLE OF VARCHAR2(32);
       line_li chararr;
       count_in NUMBER := 2;
       n NUMBER;
     BEGIN
       DBMS_OUTPUT.ENABLE;
       DBMS_OUTPUT.PUT_LINE('a');
       DBMS_OUTPUT.PUT_LINE('b');
       DBMS_OUTPUT.GET_LINES(line_li, count_in);
       n := line_li.COUNT;
     END;",
  )
  .expect("compiles");
  let mut host = builtin_host();
  let outcome = block_on(run_block(&block, &mut host, CallCfg::default())).expect("runs");
  assert_eq!(outcome.value("N"), Some(&OwnedDatum::Int8(2)));
}

#[test]
fn dbms_random_seed_is_deterministic_inside_plsql() {
  let block = compile_block(
    "DECLARE
       v NUMBER;
     BEGIN
       DBMS_RANDOM.SEED(7);
       v := DBMS_RANDOM.VALUE;
     END;",
  )
  .expect("compiles");
  let mut host = builtin_host();
  let outcome = block_on(run_block(&block, &mut host, CallCfg::default())).expect("runs");
  let mut reference = DbmsRandom::new();
  reference.seed(7);
  let expected = reference.value(None, None).expect("reference");
  match outcome.value("V") {
    Some(OwnedDatum::Float8(value)) => assert_eq!(value.to_bits(), expected.to_bits()),
    other => panic!("unexpected value {other:?}"),
  }
}

#[test]
fn utl_raw_nested_calls_flow_through_the_host() {
  let block = compile_block(
    "DECLARE
       n NUMBER;
     BEGIN
       n := UTL_RAW.LENGTH(UTL_RAW.CAST_TO_RAW('abc'));
     END;",
  )
  .expect("compiles");
  let mut host = builtin_host();
  let outcome = block_on(run_block(&block, &mut host, CallCfg::default())).expect("runs");
  assert_eq!(outcome.value("N"), Some(&OwnedDatum::Int8(3)));
}

#[test]
fn dbms_lob_temporary_clob_round_trips() {
  let block = compile_block(
    "DECLARE
       lob CLOB;
       n NUMBER;
       v VARCHAR2(8);
     BEGIN
       DBMS_LOB.CREATETEMPORARY(lob, TRUE);
       DBMS_LOB.WRITEAPPEND(lob, 5, 'hello');
       n := DBMS_LOB.GETLENGTH(lob);
       v := DBMS_LOB.SUBSTR(lob, 0, 1);
     END;",
  )
  .expect("compiles");
  let mut host = builtin_host();
  let outcome = block_on(run_block(&block, &mut host, CallCfg::default())).expect("runs");
  assert_eq!(outcome.value("N"), Some(&OwnedDatum::Int8(5)));
  assert_eq!(outcome.value("V"), Some(&OwnedDatum::Null));
}

#[test]
fn dbms_lob_temporary_blob_uses_byte_offsets() {
  let block = compile_block(
    "DECLARE
       lob BLOB;
       n NUMBER;
     BEGIN
       DBMS_LOB.CREATETEMPORARY(lob, TRUE);
       DBMS_LOB.WRITEAPPEND(lob, 2, UTL_RAW.CAST_TO_RAW('ab'));
       n := DBMS_LOB.GETLENGTH(lob);
     END;",
  )
  .expect("compiles");
  let mut host = builtin_host();
  let outcome = block_on(run_block(&block, &mut host, CallCfg::default())).expect("runs");
  assert_eq!(outcome.value("N"), Some(&OwnedDatum::Int8(2)));
}

#[test]
fn dbms_sql_dynamic_cursor_lifecycle() {
  let block = compile_block(
    "DECLARE
       c NUMBER;
       n NUMBER;
     BEGIN
       c := DBMS_SQL.OPEN_CURSOR;
       DBMS_SQL.PARSE(c, 'SELECT id FROM t');
       n := DBMS_SQL.EXECUTE(c);
       DBMS_SQL.CLOSE_CURSOR(c);
     END;",
  )
  .expect("compiles");
  let mut host = builtin_host();
  host.inner_mut().set_row_li("SELECT", vec![row(1)]);
  let outcome = block_on(run_block(&block, &mut host, CallCfg::default())).expect("runs");
  assert_eq!(outcome.value("N"), Some(&OwnedDatum::Int8(0)));
  assert_eq!(host.sql().open_cnt(), 0);
}

#[test]
fn dbms_lock_request_returns_oracle_status() {
  let block = compile_block(
    "DECLARE
       status NUMBER;
     BEGIN
       status := DBMS_LOCK.REQUEST(99, 6, 0, FALSE);
     END;",
  )
  .expect("compiles");
  let mut host = builtin_host();
  let outcome = block_on(run_block(&block, &mut host, CallCfg::default())).expect("runs");
  assert_eq!(outcome.value("STATUS"), Some(&OwnedDatum::Int8(0)));
}
