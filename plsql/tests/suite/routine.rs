use anydb_base::OwnedDatum;
use anydb_oracle_plsql::{
  Error, ParamMode, RoutineKind, compile_block, compile_routine, invoke, run_block,
};
use anydb_sql_vm::{CallCfg, RoutineOutput};

use crate::support::{MockHost, block_on, text};

#[test]
fn procedure_out_and_in_out_parameters() {
  let routine = compile_routine(
    "CREATE OR REPLACE PROCEDURE p(a IN NUMBER, b OUT NUMBER, c IN OUT NUMBER DEFAULT 5) IS
     BEGIN
       b := a + c;
       c := c + 1;
     END;",
  )
  .expect("routine compiles");
  assert_eq!(routine.kind, RoutineKind::Procedure);
  assert_eq!(routine.param_li[1].mode, ParamMode::Out);
  assert_eq!(routine.param_li[2].mode, ParamMode::InOut);
  let mut host = MockHost::new();
  let outcome =
    block_on(invoke(&routine, &mut host, &[OwnedDatum::Int8(2)])).expect("routine runs");
  assert_eq!(text(outcome.value("B").expect("out parameter")), "7");
  assert_eq!(text(outcome.value("C").expect("in out parameter")), "6");
}

#[test]
fn function_returns_scalar_with_default_argument() {
  let routine = compile_routine(
    "CREATE OR REPLACE FUNCTION f(a NUMBER, b NUMBER DEFAULT 2) RETURN NUMBER IS
     BEGIN
       RETURN a + b;
     END;",
  )
  .expect("routine compiles");
  assert_eq!(routine.kind, RoutineKind::Function);
  assert_eq!(routine.return_type.as_deref(), Some("NUMBER"));
  let mut host = MockHost::new();
  let outcome =
    block_on(invoke(&routine, &mut host, &[OwnedDatum::Int8(3)])).expect("routine runs");
  assert_eq!(outcome.output, RoutineOutput::Scalar(OwnedDatum::Int8(5)));
}

#[test]
fn type_and_rowtype_parameters_compile() {
  let routine = compile_routine(
    "CREATE OR REPLACE PROCEDURE p(a EMP.SAL%TYPE, r EMP%ROWTYPE) IS
     BEGIN
       NULL;
     END;",
  )
  .expect("routine compiles");
  assert_eq!(routine.param_li.len(), 2);
  assert!(routine.param_li[1].rowtype);
}

#[test]
fn too_many_arguments_are_rejected() {
  let routine = compile_routine(
    "CREATE OR REPLACE PROCEDURE p(a IN NUMBER, b OUT NUMBER) IS
     BEGIN
       b := a;
     END;",
  )
  .expect("routine compiles");
  let mut host = MockHost::new();
  let error = block_on(invoke(
    &routine,
    &mut host,
    &[OwnedDatum::Int8(1), OwnedDatum::Int8(2)],
  ))
  .expect_err("extra argument is rejected");
  assert!(matches!(error, Error::ArgCount { got: 2, want: 1 }));
}

#[test]
fn anonymous_block_exposes_variables_and_output() {
  let compiled = compile_block(
    "DECLARE x NUMBER := 4;
     BEGIN
       x := x * 2;
     END;",
  )
  .expect("block compiles");
  let mut host = MockHost::new();
  let outcome =
    block_on(run_block(&compiled, &mut host, CallCfg::default())).expect("block executes");
  assert_eq!(text(outcome.value("X").expect("captured")), "8");
  assert_eq!(outcome.output, RoutineOutput::Void);
}

#[test]
fn anonymous_block_captures_mutations_after_early_return() {
  let compiled = compile_block(
    "DECLARE x NUMBER := 1;
     BEGIN
       x := 2;
       RETURN;
     END;",
  )
  .expect("block compiles");
  let mut host = MockHost::new();
  let outcome =
    block_on(run_block(&compiled, &mut host, CallCfg::default())).expect("block executes");
  assert_eq!(text(outcome.value("X").expect("captured")), "2");
}

#[test]
fn omitted_input_without_default_is_rejected() {
  let routine = compile_routine(
    "CREATE OR REPLACE PROCEDURE p(a IN NUMBER, b IN NUMBER DEFAULT 2) IS
     BEGIN
       NULL;
     END;",
  )
  .expect("routine compiles");
  let mut host = MockHost::new();
  let error = block_on(invoke(&routine, &mut host, &[])).expect_err("required argument is missing");
  assert!(matches!(error, Error::ArgCount { got: 0, want: 2 }));
}

#[test]
fn routine_end_tag_must_match_its_name() {
  compile_routine("CREATE OR REPLACE PROCEDURE p IS BEGIN NULL; END p;")
    .expect("matching tag compiles");
  let error = compile_routine("CREATE OR REPLACE PROCEDURE p IS BEGIN NULL; END q;")
    .expect_err("mismatched tag is rejected");
  assert!(matches!(error, Error::Parse { .. }));
}
