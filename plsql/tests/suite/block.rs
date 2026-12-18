use anydb_base::OwnedDatum;
use anydb_oracle_plsql::{RunOutcome, compile_block, run_block};
use anydb_sql_vm::CallCfg;

use crate::support::{MockHost, block_on, row, text};

fn run(src: &str) -> (RunOutcome, MockHost) {
  let compiled = compile_block(src).expect("block compiles");
  let mut host = MockHost::new();
  let outcome =
    block_on(run_block(&compiled, &mut host, CallCfg::default())).expect("block executes");
  (outcome, host)
}

fn run_with_rows(src: &str, row_li: Vec<Vec<OwnedDatum>>) -> (RunOutcome, MockHost) {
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
fn assignment_and_declarations() {
  let (outcome, _host) = run(
    "DECLARE
       x NUMBER := 1;
       y NUMBER := x + 2;
     BEGIN
       x := y * 2;
     END;",
  );
  assert_eq!(val(&outcome, "X"), "6");
  assert_eq!(val(&outcome, "Y"), "3");
}

#[test]
fn if_elsif_else_chooses_first_matching_arm() {
  let (outcome, _host) = run(
    "DECLARE x NUMBER := 0;
     BEGIN
       IF 1 = 2 THEN x := 1;
       ELSIF 2 = 2 THEN x := 2;
       ELSE x := 3;
       END IF;
     END;",
  );
  assert_eq!(val(&outcome, "X"), "2");
}

#[test]
fn searched_and_simple_case() {
  let (outcome, _host) = run(
    "DECLARE a NUMBER := 0; b NUMBER := 0;
     BEGIN
       CASE
         WHEN 1 = 2 THEN a := 1;
         WHEN 2 = 2 THEN a := 2;
         ELSE a := 3;
       END CASE;
       CASE a
         WHEN 1 THEN b := 10;
         WHEN 2 THEN b := 20;
         ELSE b := 30;
       END CASE;
     END;",
  );
  assert_eq!(val(&outcome, "A"), "2");
  assert_eq!(val(&outcome, "B"), "20");
}

#[test]
fn loop_exit_and_continue() {
  let (outcome, _host) = run(
    "DECLARE i NUMBER := 0; sum NUMBER := 0;
     BEGIN
       LOOP
         i := i + 1;
         CONTINUE WHEN i > 5;
         IF i = 2 OR i = 4 THEN sum := sum + i; END IF;
         EXIT WHEN i >= 5;
       END LOOP;
     END;",
  );
  assert_eq!(val(&outcome, "SUM"), "6");
}

#[test]
fn while_loop_accumulates() {
  let (outcome, _host) = run(
    "DECLARE i NUMBER := 1; sum NUMBER := 0;
     BEGIN
       WHILE i <= 3 LOOP
         sum := sum + i;
         i := i + 1;
       END LOOP;
     END;",
  );
  assert_eq!(val(&outcome, "SUM"), "6");
}

#[test]
fn for_loop_forward_and_reverse() {
  let (outcome, _host) = run(
    "DECLARE sum NUMBER := 0; rev NUMBER := 0;
     BEGIN
       FOR i IN 1..3 LOOP
         sum := sum + i;
       END LOOP;
       FOR i IN REVERSE 1..3 LOOP
         rev := rev * 10 + i;
       END LOOP;
     END;",
  );
  assert_eq!(val(&outcome, "SUM"), "6");
  assert_eq!(val(&outcome, "REV"), "321");
}

#[test]
fn labelled_loop_and_nested_block() {
  let (outcome, _host) = run(
    "DECLARE x NUMBER := 0;
     BEGIN
       <<outer>>
       LOOP
         x := x + 1;
         DECLARE y NUMBER := x;
         BEGIN
           IF y = 2 THEN EXIT outer; END IF;
         END;
       END LOOP outer;
     END;",
  );
  assert_eq!(val(&outcome, "X"), "2");
}

#[test]
fn expression_operators() {
  let (outcome, _host) = run(
    "DECLARE a NUMBER; b NUMBER; c NUMBER; s VARCHAR2(10); f BOOLEAN;
     BEGIN
       a := (1 + 2) * 3;
       b := 7 / 2;
       c := 7 % 2;
       s := 'a' || 'b';
       f := 1 < 2 AND NOT FALSE;
     END;",
  );
  assert_eq!(val(&outcome, "A"), "9");
  assert_eq!(val(&outcome, "B"), "3");
  assert_eq!(val(&outcome, "C"), "1");
  assert_eq!(val(&outcome, "S"), "ab");
  assert_eq!(val(&outcome, "F"), "true");
}

#[test]
fn like_between_and_in_predicates() {
  let (outcome, _host) = run(
    "DECLARE a BOOLEAN; b BOOLEAN; c BOOLEAN;
     BEGIN
       a := 'abcdef' LIKE 'cde';
       b := 5 BETWEEN 1 AND 10;
       c := 3 IN (1, 2, 3);
     END;",
  );
  assert_eq!(val(&outcome, "A"), "true");
  assert_eq!(val(&outcome, "B"), "true");
  assert_eq!(val(&outcome, "C"), "true");
}

#[test]
fn host_function_call_and_bare_builtin() {
  let (outcome, host) = run(
    "DECLARE a NUMBER; d VARCHAR2(20);
     BEGIN
       a := ABS(-4);
       d := SYSDATE;
     END;",
  );
  assert_eq!(val(&outcome, "A"), "4");
  assert_eq!(val(&outcome, "D"), "2026-01-01");
  assert!(host.eval_li.iter().any(|sql| sql.contains("SYSDATE")));
}

#[test]
fn select_into_sets_sql_found_and_rowcount() {
  let compiled = compile_block(
    "DECLARE x NUMBER; f BOOLEAN; rc NUMBER;
     BEGIN
       SELECT id INTO x FROM t;
       f := SQL%FOUND;
       rc := SQL%ROWCOUNT;
     END;",
  )
  .expect("block compiles");
  let mut host = MockHost::new();
  host.set_row_li("FROM t", vec![row(7)]);
  let outcome =
    block_on(run_block(&compiled, &mut host, CallCfg::default())).expect("block executes");
  assert_eq!(val(&outcome, "X"), "7");
  assert_eq!(val(&outcome, "F"), "true");
  assert_eq!(val(&outcome, "RC"), "1");
  assert!(host.open_li.iter().any(|(sql, _)| sql.contains("SELECT")));
}

#[test]
fn nested_select_uses_bound_variable() {
  let compiled = compile_block(
    "DECLARE id_in NUMBER := 5; x NUMBER;
     BEGIN
       SELECT name INTO x FROM t WHERE id = id_in;
     END;",
  )
  .expect("block compiles");
  let mut host = MockHost::new();
  host.set_row_li("WHERE id", vec![row(9)]);
  let outcome =
    block_on(run_block(&compiled, &mut host, CallCfg::default())).expect("block executes");
  assert_eq!(val(&outcome, "X"), "9");
  let (sql, arg_li) = host.open_li.last().expect("one query opened");
  assert!(sql.contains("$1"));
  assert_eq!(arg_li.len(), 1);
}

#[test]
fn while_null_condition_exits_immediately() {
  let (outcome, _host) = run(
    "DECLARE n NUMBER := 0;
     BEGIN
       WHILE NULL LOOP
         n := n + 1;
       END LOOP;
     END;",
  );
  assert_eq!(val(&outcome, "N"), "0");
}

#[test]
fn not_like_negates_exactly_once() {
  let (outcome, _host) = run(
    "DECLARE a BOOLEAN; b BOOLEAN; c BOOLEAN;
     BEGIN
       a := 'abcdef' NOT LIKE 'zzz';
       b := 'abcdef' NOT LIKE 'cde';
       c := NULL NOT LIKE 'cde';
     END;",
  );
  assert_eq!(val(&outcome, "A"), "true");
  assert_eq!(val(&outcome, "B"), "false");
  assert_eq!(val(&outcome, "C"), "NULL");
}

#[test]
fn labelled_cursor_for_loop_continues() {
  let (outcome, _host) = run_with_rows(
    "DECLARE
       CURSOR c IS SELECT id FROM t;
       sum NUMBER := 0;
     BEGIN
       <<outer>>
       FOR rec IN c LOOP
         CONTINUE outer WHEN rec.ID = 2;
         sum := sum + rec.ID;
       END LOOP outer;
     END;",
    vec![row(1), row(2), row(3)],
  );
  assert_eq!(val(&outcome, "SUM"), "4");
}

#[test]
fn labelled_cursor_for_loop_exits() {
  let (outcome, _host) = run_with_rows(
    "DECLARE
       CURSOR c IS SELECT id FROM t;
       sum NUMBER := 0;
     BEGIN
       <<outer>>
       FOR rec IN c LOOP
         sum := sum + rec.ID;
         EXIT outer WHEN rec.ID = 2;
       END LOOP outer;
     END;",
    vec![row(1), row(2), row(3)],
  );
  assert_eq!(val(&outcome, "SUM"), "3");
}
