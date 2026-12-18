//! `DBMS_SQL` dynamic cursor table.

use anydb_base::OwnedDatum;
use anydb_oracle_plsql::{Error, builtin::MAX_FETCH_ROWS};

use crate::support::{block_on, builtin_host, row};

#[test]
fn select_binds_executes_and_fetches() {
  let mut host = builtin_host();
  let (sql, inner) = host.sql_host();
  let id = sql.open_cursor().expect("open");
  assert!(sql.is_open(id));
  sql
    .parse(id, "SELECT id FROM t WHERE id = :id")
    .expect("parse");
  sql
    .bind_variable(id, "id", OwnedDatum::Int8(7))
    .expect("bind");
  sql.define_column(id, 1).expect("define");
  inner.set_row_li("SELECT", vec![row(7)]);
  assert_eq!(block_on(sql.execute(inner, id)).expect("execute"), 0);
  assert_eq!(sql.fetch(id).expect("fetch"), 1);
  assert_eq!(
    sql.column_value(id, 1).expect("column"),
    OwnedDatum::Int8(7)
  );
  assert_eq!(sql.fetch(id).expect("exhausted"), 0);
  sql.close_cursor(id).expect("close");
  assert!(!sql.is_open(id));
}

#[test]
fn execute_and_fetch_returns_row_presence() {
  let mut host = builtin_host();
  let (sql, inner) = host.sql_host();
  let id = sql.open_cursor().expect("open");
  sql.parse(id, "SELECT id FROM t").expect("parse");
  inner.set_row_li("SELECT", vec![row(1), row(2)]);
  assert_eq!(
    block_on(sql.execute_and_fetch(inner, id, false)).expect("execute"),
    1
  );
  assert_eq!(
    sql.column_value(id, 1).expect("column"),
    OwnedDatum::Int8(1)
  );
  assert_eq!(sql.fetch(id).expect("fetch"), 1);
  assert_eq!(
    sql.column_value(id, 1).expect("column"),
    OwnedDatum::Int8(2)
  );
}

#[test]
fn dml_reports_the_affected_row_count() {
  let mut host = builtin_host();
  let (sql, inner) = host.sql_host();
  let id = sql.open_cursor().expect("open");
  sql
    .parse(id, "UPDATE t SET name = :name WHERE id = :id")
    .expect("parse");
  sql
    .bind_variable(id, "name", OwnedDatum::Text("x".into()))
    .expect("bind name");
  sql
    .bind_variable(id, "id", OwnedDatum::Int8(3))
    .expect("bind id");
  inner.queue_exec(1);
  assert_eq!(block_on(sql.execute(inner, id)).expect("execute"), 1);
  let (call, arg_li) = inner.exec_li.last().expect("recorded");
  assert_eq!(call, "UPDATE t SET name = $1 WHERE id = $2");
  assert_eq!(arg_li.len(), 2);
}

#[test]
fn bind_variable_accepts_a_leading_colon() {
  let mut host = builtin_host();
  let (sql, inner) = host.sql_host();
  let id = sql.open_cursor().expect("open");
  sql
    .parse(id, "SELECT id FROM t WHERE id = :id")
    .expect("parse");
  sql
    .bind_variable(id, ":id", OwnedDatum::Int8(7))
    .expect("bind");
  inner.set_row_li("SELECT", vec![row(7)]);
  assert_eq!(block_on(sql.execute(inner, id)).expect("execute"), 0);
  assert_eq!(sql.fetch(id).expect("fetch"), 1);
  assert_eq!(
    sql.column_value(id, 1).expect("column"),
    OwnedDatum::Int8(7)
  );
}

#[test]
fn unbound_bind_variable_is_rejected() {
  let mut host = builtin_host();
  let (sql, inner) = host.sql_host();
  let id = sql.open_cursor().expect("open");
  sql
    .parse(id, "SELECT id FROM t WHERE id = :missing")
    .expect("parse");
  let error = block_on(sql.execute(inner, id)).expect_err("unbound bind");
  assert!(matches!(error, Error::Builtin { code: 1_008, .. }));
}

#[test]
fn cursor_table_is_bounded_and_reports_invalid_handles() {
  let mut host = builtin_host();
  let sql = host.sql_mut();
  for _ in 0..64 {
    assert!(sql.open_cursor().is_ok());
  }
  assert!(matches!(
    sql.open_cursor(),
    Err(Error::Builtin { code: 6_502, .. })
  ));
  assert!(matches!(
    sql.fetch(999),
    Err(Error::Builtin { code: 1_001, .. })
  ));
  assert!(matches!(
    sql.close_cursor(999),
    Err(Error::Builtin { code: 1_001, .. })
  ));
}

#[test]
fn fetch_batch_is_bounded() {
  let mut host = builtin_host();
  let (sql, inner) = host.sql_host();
  let id = sql.open_cursor().expect("open");
  sql.parse(id, "SELECT id FROM t").expect("parse");
  let row_li: Vec<Vec<OwnedDatum>> = (0..MAX_FETCH_ROWS + 10)
    .map(|value| row(value as i64))
    .collect();
  inner.set_row_li("SELECT", row_li);
  block_on(sql.execute(inner, id)).expect("execute");
  let mut count = 0;
  while sql.fetch(id).expect("fetch") == 1 {
    count += 1;
  }
  assert_eq!(count, MAX_FETCH_ROWS);
}
