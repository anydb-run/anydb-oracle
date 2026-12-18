use anydb_oracle_parser::ParseError;
use anydb_sql_ir::{
  AlterTableAction, CommentStmt, CommentTarget, ConstraintKind, DdlAction, Error, IrExpr, IrStmt,
  ObjectName, SetScope, SetValue, SynonymStmt, TxnStmt,
};

use super::{parse, try_parse};

/// Parses one statement and asserts it is a DDL action.
fn parse_ddl(sql: &str) -> DdlAction {
  let stmt_li = parse(sql);
  let [IrStmt::Ddl(stmt)] = stmt_li.as_slice() else {
    panic!("expected one DDL statement for {sql}");
  };
  stmt.action.clone()
}

#[test]
fn create_sequence_maps_every_option() {
  let DdlAction::CreateSequence { name, def, .. } = parse_ddl(
    "CREATE SEQUENCE seq START WITH 10 INCREMENT BY 2 \
     MINVALUE 1 MAXVALUE 100 CYCLE CACHE 20",
  ) else {
    panic!("expected a create sequence action");
  };
  assert_eq!(name.to_dotted(), "SEQ");
  assert_eq!(def.start, 10);
  assert_eq!(def.increment, 2);
  assert_eq!(def.min_value, Some(1));
  assert_eq!(def.max_value, Some(100));
  assert!(def.cycle);
}

#[test]
fn sequence_defaults_and_reset_options_apply() {
  let DdlAction::CreateSequence { def, .. } =
    parse_ddl("CREATE SEQUENCE seq INCREMENT BY -1 NOMINVALUE NOMAXVALUE NOCYCLE NOCACHE NOORDER")
  else {
    panic!("expected a create sequence action");
  };
  assert_eq!(def.start, 1);
  assert_eq!(def.increment, -1);
  assert_eq!(def.min_value, None);
  assert_eq!(def.max_value, None);
  assert!(!def.cycle);
}

#[test]
fn create_table_lowers_columns_and_constraints() {
  let DdlAction::CreateTable { table, def, .. } = parse_ddl(
    "CREATE TABLE hr.emp (id NUMBER(10) NOT NULL, name VARCHAR2(64) DEFAULT 'x', \
     CONSTRAINT emp_pk PRIMARY KEY (id), CONSTRAINT emp_uq UNIQUE (name))",
  ) else {
    panic!("expected a create table action");
  };
  assert_eq!(table.to_dotted(), "HR.EMP");
  let [id, name] = def.column_li.as_slice() else {
    panic!("expected two columns");
  };
  assert_eq!(id.name.as_str(), "ID");
  assert!(!id.nullable);
  assert_eq!(name.name.as_str(), "NAME");
  assert!(name.default.is_some());
  assert_eq!(def.constraint_li.len(), 2);
  assert!(matches!(
    def.constraint_li[0].kind,
    ConstraintKind::PrimaryKey(_)
  ));
}

#[test]
fn create_index_and_view_keep_their_definitions() {
  let DdlAction::CreateIndex { def, .. } = parse_ddl("CREATE UNIQUE INDEX ix ON emp (id DESC)")
  else {
    panic!("expected a create index action");
  };
  assert_eq!(def.name.as_ref().map(|name| name.as_str()), Some("IX"));
  assert!(def.unique);
  assert_eq!(def.column_li.len(), 1);

  let DdlAction::CreateView { name, def, .. } =
    parse_ddl("CREATE OR REPLACE VIEW v (a) AS SELECT id FROM emp")
  else {
    panic!("expected a create view action");
  };
  assert_eq!(name.to_dotted(), "V");
  assert!(def.or_replace);
  assert_eq!(def.column_li.len(), 1);
}

#[test]
fn alter_table_lowers_add_modify_and_rename() {
  let DdlAction::AlterTable { table, action_li } =
    parse_ddl("ALTER TABLE emp ADD (age NUMBER), RENAME COLUMN name TO full_name")
  else {
    panic!("expected an alter table action");
  };
  assert_eq!(table.to_dotted(), "EMP");
  assert!(matches!(action_li[0], AlterTableAction::AddColumn(_)));
  assert!(matches!(
    action_li[1],
    AlterTableAction::RenameColumn { .. }
  ));

  let DdlAction::AlterTable { action_li, .. } =
    parse_ddl("ALTER TABLE emp MODIFY (name VARCHAR2(128) NOT NULL)")
  else {
    panic!("expected an alter table action");
  };
  assert!(matches!(
    action_li[0],
    AlterTableAction::AlterColumnType { .. }
  ));
  assert!(matches!(action_li[1], AlterTableAction::SetNotNull { .. }));
}

#[test]
fn drop_and_truncate_lower_to_their_actions() {
  let DdlAction::DropTable {
    table_li,
    if_exists,
    cascade,
  } = parse_ddl("DROP TABLE IF EXISTS emp, dept CASCADE CONSTRAINTS PURGE")
  else {
    panic!("expected a drop table action");
  };
  assert_eq!(table_li.len(), 2);
  assert!(if_exists && cascade);

  let DdlAction::DropIndex { index_li, .. } = parse_ddl("DROP INDEX ix") else {
    panic!("expected a drop index action");
  };
  assert_eq!(index_li[0].to_dotted(), "IX");

  let DdlAction::Truncate { table_li, .. } = parse_ddl("TRUNCATE TABLE emp") else {
    panic!("expected a truncate action");
  };
  assert_eq!(table_li[0].to_dotted(), "EMP");
}

#[test]
fn synonym_round_trips_as_typed_nodes() {
  let stmt_li = parse("CREATE OR REPLACE PUBLIC SYNONYM emp FOR hr.employees");
  let [IrStmt::Synonym(stmt)] = stmt_li.as_slice() else {
    panic!("expected a synonym statement");
  };
  let SynonymStmt::Create {
    name,
    target,
    public,
    or_replace,
  } = &**stmt
  else {
    panic!("expected a create synonym");
  };
  assert_eq!(name.to_dotted(), "EMP");
  assert_eq!(target.to_dotted(), "HR.EMPLOYEES");
  assert!(*public && *or_replace);

  let stmt_li = parse("DROP PUBLIC SYNONYM IF EXISTS emp");
  let [IrStmt::Synonym(stmt)] = stmt_li.as_slice() else {
    panic!("expected a synonym statement");
  };
  assert!(matches!(
    &**stmt,
    SynonymStmt::DropSynonym {
      public: true,
      if_exists: true,
      ..
    }
  ));
}

#[test]
fn comment_on_lowers_to_the_typed_comment_statement() {
  let stmt_li = parse("COMMENT ON COLUMN emp.sal IS 'salary'");
  let [IrStmt::Comment(stmt)] = stmt_li.as_slice() else {
    panic!("expected a comment statement");
  };
  assert_eq!(stmt.text.as_deref(), Some("salary"));
  assert!(matches!(
    stmt.target,
    CommentTarget::Column { ref table, ref column }
      if table.to_dotted() == "EMP" && column.as_str() == "SAL"
  ));

  let stmt_li = parse("COMMENT ON TABLE emp IS NULL");
  let [IrStmt::Comment(stmt)] = stmt_li.as_slice() else {
    panic!("expected a comment statement");
  };
  assert!(matches!(stmt.target, CommentTarget::Table(_)));
  assert_eq!(stmt.text, None);

  for sql in [
    "COMMENT ON VIEW v IS 'x'",
    "COMMENT ON INDEX ix IS 'x'",
    "COMMENT ON SCHEMA hr IS 'x'",
    "COMMENT ON SEQUENCE seq IS 'x'",
  ] {
    let stmt_li = parse(sql);
    assert!(matches!(stmt_li.as_slice(), [IrStmt::Comment(_)]));
  }
  assert!(try_parse("COMMENT ON TABLE emp 'x'").is_err());
}

#[test]
fn accounts_and_privileges_lower_to_shared_actions() {
  let DdlAction::CreateUser {
    user_li,
    if_not_exists,
  } = parse_ddl("CREATE USER IF NOT EXISTS scott IDENTIFIED BY tiger")
  else {
    panic!("expected a create user action");
  };
  assert!(if_not_exists);
  assert_eq!(user_li[0].user.as_str(), "SCOTT");
  assert_eq!(user_li[0].password.as_deref(), Some("tiger"));

  let DdlAction::Grant {
    priv_li,
    user_li,
    with_grant_option,
    ..
  } = parse_ddl("GRANT SELECT, INSERT ON hr.emp TO scott WITH GRANT OPTION")
  else {
    panic!("expected a grant action");
  };
  assert_eq!(priv_li, vec!["SELECT", "INSERT"]);
  assert_eq!(user_li[0].user.as_str(), "SCOTT");
  assert!(with_grant_option);

  let DdlAction::Revoke { priv_li, .. } = parse_ddl("REVOKE SELECT ON hr.emp FROM scott") else {
    panic!("expected a revoke action");
  };
  assert_eq!(priv_li, vec!["SELECT"]);
}

#[test]
fn session_set_reuses_the_typed_set_statement() {
  for sql in [
    "SET TIME_ZONE = 'UTC'",
    "ALTER SESSION SET TIME_ZONE = 'UTC'",
  ] {
    let stmt_li = parse(sql);
    let [IrStmt::Set(stmt)] = stmt_li.as_slice() else {
      panic!("expected a set statement for {sql}");
    };
    assert_eq!(stmt.scope, SetScope::Session);
    assert_eq!(stmt.assignment_li.len(), 1);
    assert!(matches!(
      stmt.assignment_li[0].value,
      SetValue::Expr(ref expr) if matches!(expr, IrExpr::Text(_))
    ));
  }
}

#[test]
fn physical_attributes_are_reported_as_unsupported() {
  for sql in [
    "CREATE TABLE t (a NUMBER) TABLESPACE users",
    "CREATE TABLE t (a NUMBER) PCTFREE 10",
    "CREATE INDEX ix ON t (a) TABLESPACE users",
  ] {
    let err = try_parse(sql).expect_err("physical attribute must be rejected");
    assert!(matches!(err, Error::Unsupported(_)), "{sql}: {err:?}");
  }
  let err = try_parse("CREATE TABLE t AS SELECT 1 FROM DUAL").expect_err("CTAS is unsupported");
  assert!(matches!(err, Error::Unsupported(_)));
}

#[test]
fn transaction_control_lowers_directly() {
  for (sql, expected) in [("COMMIT", TxnStmt::Commit), ("ROLLBACK", TxnStmt::Rollback)] {
    let stmt_li = parse(sql);
    let [IrStmt::Transaction(stmt)] = stmt_li.as_slice() else {
      panic!("expected a transaction statement");
    };
    assert_eq!(*stmt, expected);
  }
  let stmt_li = parse("SAVEPOINT sp1");
  let [IrStmt::Transaction(stmt)] = stmt_li.as_slice() else {
    panic!("expected a transaction statement");
  };
  assert!(matches!(stmt, TxnStmt::Savepoint(ident) if ident.as_str() == "SP1"));
}

#[test]
fn ddl_failures_map_onto_native_oracle_codes() {
  let err = try_parse("CREATE TABLE t (a NUMBER) TABLESPACE users").expect_err("unsupported");
  assert!(matches!(err, Error::Unsupported(_)));
  assert!(matches!(
    ParseError::from(err),
    ParseError::NotImplemented(_)
  ));
}

#[test]
fn comment_target_is_exported_and_comparable() {
  let stmt = CommentStmt {
    target: CommentTarget::Table(ObjectName::simple("T")),
    text: None,
  };
  assert_eq!(stmt.text, None);
}
