use anydb_base::OwnedDatum;
use anydb_oracle_plsql::{
  Error, PackageBody, PackageProgram, PackageRuntime, PackageSpec, compile_package,
  compile_package_body, compile_routine,
};
use anydb_sql_vm::RoutineOutput;

use crate::support::{MockHost, block_on, text};

const SPEC: &str = "CREATE OR REPLACE PACKAGE pkg IS
  g NUMBER := 10;
  PROCEDURE bump;
  FUNCTION total RETURN NUMBER;
END pkg;
";

const BODY: &str = "CREATE OR REPLACE PACKAGE BODY pkg IS
  secret NUMBER := 3;
  PROCEDURE bump IS
  BEGIN
    g := g + secret;
  END;
  FUNCTION total RETURN NUMBER IS
  BEGIN
    RETURN g;
  END;
  PROCEDURE hidden IS
  BEGIN
    g := 0;
  END;
BEGIN
  g := g + 1;
END pkg;
";

fn make_spec() -> PackageSpec {
  match compile_package(SPEC).expect("spec compiles") {
    PackageProgram::Spec(spec) => spec,
    PackageProgram::Body(_) => panic!("expected a specification"),
  }
}

fn make_body(spec: &PackageSpec) -> PackageBody {
  compile_package_body(spec, BODY).expect("body compiles")
}

#[test]
fn specification_and_body_encapsulation() {
  let spec = make_spec();
  let body = make_body(&spec);
  let runtime = PackageRuntime::new(spec, body).expect("package binds");
  assert!(runtime.is_public("BUMP"));
  assert!(runtime.is_public("TOTAL"));
  assert!(runtime.is_private("HIDDEN"));
  assert_eq!(runtime.spec().routine_li.len(), 2);
}

#[test]
fn initialization_runs_once_per_session() {
  let spec = make_spec();
  let body = make_body(&spec);
  let mut runtime = PackageRuntime::new(spec, body).expect("package binds");
  let mut host = MockHost::new();
  block_on(runtime.ensure_initialized(&mut host)).expect("initializes");
  block_on(runtime.ensure_initialized(&mut host)).expect("second call is a no-op");
  assert!(runtime.state().is_initialized());
  assert_eq!(
    text(runtime.state().get("G").expect("public variable")),
    "11"
  );
  assert_eq!(
    text(runtime.state().get("SECRET").expect("private variable")),
    "3"
  );
}

#[test]
fn public_routines_mutate_package_state() {
  let spec = make_spec();
  let body = make_body(&spec);
  let mut runtime = PackageRuntime::new(spec, body).expect("package binds");
  let mut host = MockHost::new();
  block_on(runtime.invoke("BUMP", &[], &mut host)).expect("bump runs");
  assert_eq!(
    text(runtime.state().get("G").expect("public variable")),
    "14"
  );
  let outcome = block_on(runtime.invoke("TOTAL", &[], &mut host)).expect("total runs");
  assert_eq!(outcome.output, RoutineOutput::Scalar(OwnedDatum::Int8(14)));
}

#[test]
fn private_routine_is_not_callable_outside() {
  let spec = make_spec();
  let body = make_body(&spec);
  let mut runtime = PackageRuntime::new(spec, body).expect("package binds");
  let mut host = MockHost::new();
  let error =
    block_on(runtime.invoke("HIDDEN", &[], &mut host)).expect_err("private routine is hidden");
  assert!(matches!(error, Error::UndefinedName(name) if name == "HIDDEN"));
}

#[test]
fn package_state_dehydrates_and_rehydrates() {
  let spec = make_spec();
  let body = make_body(&spec);
  let mut runtime = PackageRuntime::new(spec, body).expect("package binds");
  let mut host = MockHost::new();
  block_on(runtime.invoke("BUMP", &[], &mut host)).expect("bump runs");
  let bytes = runtime.dehydrate().expect("state dehydrates");

  let spec_next = make_spec();
  let body_next = make_body(&spec_next);
  let mut restored = PackageRuntime::new(spec_next, body_next).expect("package binds");
  restored.rehydrate(&bytes).expect("state rehydrates");
  let outcome = block_on(restored.invoke("TOTAL", &[], &mut host)).expect("total runs");
  assert_eq!(outcome.output, RoutineOutput::Scalar(OwnedDatum::Int8(14)));
}

#[test]
fn missing_body_routine_is_rejected() {
  let spec = match compile_package(
    "CREATE OR REPLACE PACKAGE p IS
       PROCEDURE absent;
     END p;",
  )
  .expect("spec compiles")
  {
    PackageProgram::Spec(spec) => spec,
    PackageProgram::Body(_) => panic!("expected a specification"),
  };
  let body = match compile_package(
    "CREATE OR REPLACE PACKAGE BODY p IS
     END p;",
  )
  .expect("body compiles")
  {
    PackageProgram::Body(body) => body,
    PackageProgram::Spec(_) => panic!("expected a body"),
  };
  let error = PackageRuntime::new(spec, body).expect_err("missing body is rejected");
  assert!(matches!(error, Error::UndefinedName(name) if name == "ABSENT"));
}

#[test]
fn autonomous_pragma_is_scoped_per_routine() {
  let body = match compile_package(
    "CREATE OR REPLACE PACKAGE BODY pkg IS
       PROCEDURE first IS
         PRAGMA AUTONOMOUS_TRANSACTION;
       BEGIN
         COMMIT;
       END;
       PROCEDURE second IS
       BEGIN
         NULL;
       END;
     END pkg;",
  )
  .expect("body compiles")
  {
    PackageProgram::Body(body) => body,
    PackageProgram::Spec(_) => panic!("expected a body"),
  };
  assert!(body.routine_li[0].autonomous);
  assert!(!body.routine_li[1].autonomous);
}

#[test]
fn nested_block_pragma_does_not_leak_to_the_routine() {
  let routine = compile_routine(
    "CREATE OR REPLACE PROCEDURE p IS
     BEGIN
       DECLARE
         PRAGMA AUTONOMOUS_TRANSACTION;
       BEGIN
         NULL;
       END;
     END;",
  )
  .expect("routine compiles");
  assert!(!routine.autonomous);
}

#[test]
fn mismatched_package_end_tag_is_rejected() {
  let error = compile_package("CREATE OR REPLACE PACKAGE p IS END q;")
    .expect_err("mismatched package tag is rejected");
  assert!(matches!(error, Error::Parse { .. }));
}

#[test]
fn hundred_routine_package_uses_the_index() {
  let mut spec_src = String::from("CREATE OR REPLACE PACKAGE big AS\n");
  let mut body_src = String::from("CREATE OR REPLACE PACKAGE BODY big AS\n");
  for index in 0..100 {
    spec_src.push_str(&format!("  PROCEDURE p{index};\n"));
    body_src.push_str(&format!("  PROCEDURE p{index} IS BEGIN NULL; END;\n"));
  }
  spec_src.push_str("END big;\n");
  body_src.push_str("END big;\n");
  let spec = match compile_package(&spec_src).expect("spec compiles") {
    PackageProgram::Spec(spec) => spec,
    PackageProgram::Body(_) => panic!("expected a specification"),
  };
  let body = compile_package_body(&spec, &body_src).expect("body compiles");
  let runtime = PackageRuntime::new(spec, body).expect("package binds");
  for index in 0..100 {
    let name = format!("P{index}");
    assert!(runtime.is_public(&name), "{name}");
    assert!(!runtime.is_private(&name), "{name}");
  }
}
