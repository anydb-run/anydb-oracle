use anydb_oracle_plsql::{Error, RunOutcome, compile_block, run_block};
use anydb_sql_vm::{CallCfg, Error as VmError};

use crate::support::{MockHost, block_on, row, text};

fn execute(src: &str, host: &mut MockHost) -> RunOutcome {
  let compiled = compile_block(src).expect("block compiles");
  block_on(run_block(&compiled, host, CallCfg::default())).expect("block executes")
}

fn val(outcome: &RunOutcome, name: &str) -> String {
  text(outcome.value(name).expect("captured variable"))
}

#[test]
fn no_data_found_handler_runs() {
  let mut host = MockHost::new();
  host.set_row_li("FROM t", Vec::new());
  let outcome = execute(
    "DECLARE msg VARCHAR2(20) := 'init'; x NUMBER;
     BEGIN
       BEGIN
         SELECT id INTO x FROM t;
       EXCEPTION
         WHEN NO_DATA_FOUND THEN msg := 'none';
       END;
     END;",
    &mut host,
  );
  assert_eq!(val(&outcome, "MSG"), "none");
}

#[test]
fn zero_divide_handler_runs() {
  let mut host = MockHost::new();
  let outcome = execute(
    "DECLARE msg VARCHAR2(20) := 'init'; x NUMBER;
     BEGIN
       x := 1 / 0;
     EXCEPTION
       WHEN ZERO_DIVIDE THEN msg := 'zero';
     END;",
    &mut host,
  );
  assert_eq!(val(&outcome, "MSG"), "zero");
}

#[test]
fn too_many_rows_handler_runs() {
  let mut host = MockHost::new();
  host.set_row_li("FROM t", vec![row(1), row(2)]);
  let outcome = execute(
    "DECLARE msg VARCHAR2(20) := 'init'; x NUMBER;
     BEGIN
       SELECT id INTO x FROM t;
     EXCEPTION
       WHEN TOO_MANY_ROWS THEN msg := 'many';
     END;",
    &mut host,
  );
  assert_eq!(val(&outcome, "MSG"), "many");
}

#[test]
fn duplicate_value_handler_runs() {
  let mut host = MockHost::new();
  host.queue_fail("23000", "duplicate key");
  let outcome = execute(
    "DECLARE msg VARCHAR2(20) := 'init';
     BEGIN
       INSERT INTO t VALUES (1);
     EXCEPTION
       WHEN DUP_VAL_ON_INDEX THEN msg := 'dup';
     END;",
    &mut host,
  );
  assert_eq!(val(&outcome, "MSG"), "dup");
}

#[test]
fn others_catches_application_error() {
  let mut host = MockHost::new();
  let outcome = execute(
    "DECLARE msg VARCHAR2(20) := 'init';
     BEGIN
       RAISE_APPLICATION_ERROR(-20001, 'boom');
     EXCEPTION
       WHEN OTHERS THEN msg := 'others';
     END;",
    &mut host,
  );
  assert_eq!(val(&outcome, "MSG"), "others");
}

#[test]
fn uncaught_application_error_carries_ora_state() {
  let compiled = compile_block(
    "BEGIN
       RAISE_APPLICATION_ERROR(-20002, 'boom');
     END;",
  )
  .expect("block compiles");
  let mut host = MockHost::new();
  let Err(Error::Vm(VmError::Raised(diagnostic))) =
    block_on(run_block(&compiled, &mut host, CallCfg::default()))
  else {
    panic!("expected a raised application error");
  };
  assert_eq!(diagnostic.sqlstate.to_string(), "72000");
  assert_eq!(diagnostic.message.to_string(), "boom");
}

#[test]
fn application_error_out_of_range_reports_ora_21000() {
  let error = compile_block(
    "BEGIN
       RAISE_APPLICATION_ERROR(-21000, 'boom');
     END;",
  )
  .expect_err("out-of-range code is rejected");
  assert!(matches!(error, Error::InvalidErrorNumber));
  assert_eq!(error.ora_code(), "ORA-21000");
}

#[test]
fn pragma_exception_init_maps_user_exception() {
  let mut host = MockHost::new();
  let outcome = execute(
    "DECLARE
       e_custom EXCEPTION;
       PRAGMA EXCEPTION_INIT(e_custom, -20001);
       msg VARCHAR2(20) := 'init';
     BEGIN
       RAISE e_custom;
     EXCEPTION
       WHEN e_custom THEN msg := 'custom';
     END;",
    &mut host,
  );
  assert_eq!(val(&outcome, "MSG"), "custom");
}
