use anydb_base::OwnedDatum;
use anydb_oracle_plsql::{RunOutcome, compile_block, compile_routine, invoke, run_block};
use anydb_sql_vm::CallCfg;

use crate::support::{MockHost, block_on, row, text};

fn execute(src: &str, host: &mut MockHost) -> RunOutcome {
  let compiled = compile_block(src).expect("block compiles");
  block_on(run_block(&compiled, host, CallCfg::default())).expect("block executes")
}

fn val(outcome: &RunOutcome, name: &str) -> String {
  text(outcome.value(name).expect("captured variable"))
}

#[test]
fn execute_immediate_statement_text() {
  let mut host = MockHost::new();
  host.queue_exec(1);
  let outcome = execute(
    "DECLARE s VARCHAR2(100) := 'UPDATE t SET v = 1';
     BEGIN
       EXECUTE IMMEDIATE s;
     END;",
    &mut host,
  );
  assert_eq!(host.sql_li(), vec!["UPDATE t SET v = 1"]);
  assert!(outcome.found);
}

#[test]
fn execute_immediate_into_assigns_row() {
  let mut host = MockHost::new();
  host.set_row_li("FROM t", vec![row(7)]);
  let outcome = execute(
    "DECLARE n NUMBER;
     BEGIN
       EXECUTE IMMEDIATE 'SELECT id FROM t' INTO n;
     END;",
    &mut host,
  );
  assert_eq!(val(&outcome, "N"), "7");
  assert!(outcome.found);
  assert_eq!(outcome.row_count, 1);
}

#[test]
fn execute_immediate_using_binds_arguments() {
  let mut host = MockHost::new();
  execute(
    "DECLARE n NUMBER := 5;
     BEGIN
       EXECUTE IMMEDIATE 'UPDATE t SET v = $1' USING n;
     END;",
    &mut host,
  );
  let (sql, arg_li) = host.exec_li.last().expect("one statement executed");
  assert_eq!(sql, "UPDATE t SET v = $1");
  assert_eq!(arg_li, &vec![OwnedDatum::Int8(5)]);
}

#[test]
fn autonomous_transaction_flag_and_commit() {
  let routine = compile_routine(
    "CREATE OR REPLACE PROCEDURE p IS
       PRAGMA AUTONOMOUS_TRANSACTION;
     BEGIN
       INSERT INTO t VALUES (1);
       COMMIT;
     END;",
  )
  .expect("routine compiles");
  assert!(routine.autonomous);
  let mut host = MockHost::new();
  block_on(invoke(&routine, &mut host, &[])).expect("routine runs");
  assert_eq!(host.commit_cnt, 1);
}

#[test]
fn rollback_statement_reaches_host() {
  let routine = compile_routine(
    "CREATE OR REPLACE PROCEDURE p IS
     BEGIN
       DELETE FROM t;
       ROLLBACK;
     END;",
  )
  .expect("routine compiles");
  let mut host = MockHost::new();
  block_on(invoke(&routine, &mut host, &[])).expect("routine runs");
  assert_eq!(host.rollback_cnt, 1);
}
