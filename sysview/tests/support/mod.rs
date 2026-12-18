//! Shared catalog fixture for the dictionary corpus tests.

use anydb_base::{ColId, DatabaseId, OrgId, RoleId, SchemaId, SqlType, TableId};
use anydb_catalog::ConstraintKind;
use anydb_oracle_sysview::{
  DictCatalog, DictColumn, DictConstraint, DictDatabase, DictIndex, DictObject, DictObjectKind,
  DictSequence, DictSession, DictSynonym, DictTable, DictTrigger, DictUsage, DictUser,
};
use anydb_usage::UsageCounter;

/// Org owning the application schemas.
pub const ORG: OrgId = OrgId::new(7);
/// Second org used to prove cross-org isolation.
pub const OTHER_ORG: OrgId = OrgId::new(9);
/// Pluggable database shared by both orgs.
pub const DB: DatabaseId = DatabaseId::new(1);
/// Application schema.
pub const APP: SchemaId = SchemaId::new(10);
/// Human resources schema granted to the application session.
pub const HR: SchemaId = SchemaId::new(11);
/// Reporting schema not granted to the application session.
pub const REPORT: SchemaId = SchemaId::new(12);
/// Schema of the second org.
pub const SECRET: SchemaId = SchemaId::new(20);

/// Session of the application schema with an explicit grant on `HR`.
pub fn session_app() -> DictSession {
  DictSession::new(ORG, DB, APP, "APP").grant_schema(HR)
}

/// Session of the application schema holding the DBA privilege.
pub fn session_app_dba() -> DictSession {
  session_app().with_dba()
}

/// Session of the human resources schema without extra grants.
pub fn session_hr() -> DictSession {
  DictSession::new(ORG, DB, HR, "HR")
}

/// DBA session of the second org.
pub fn session_secret() -> DictSession {
  DictSession::new(OTHER_ORG, DB, SECRET, "SECRET").with_dba()
}

/// PostgreSQL numeric type modifier for one precision and scale.
fn numeric_typmod(precision: i32, scale: i32) -> i32 {
  ((precision << 16) | scale) + 4
}

fn emp_table() -> DictTable {
  DictTable::new(ORG, DB, APP, TableId::new(1001), "EMP")
    .with_column(
      DictColumn::new(1, "EMPNO", SqlType::Numeric)
        .with_typmod(numeric_typmod(4, 0))
        .with_not_null()
        .with_comment("Employee number"),
    )
    .with_column(DictColumn::new(2, "ENAME", SqlType::Varchar).with_typmod(20 + 4))
    .with_column(DictColumn::new(3, "SAL", SqlType::Numeric).with_typmod(numeric_typmod(7, 2)))
    .with_column(DictColumn::new(4, "DEPTNO", SqlType::Numeric).with_typmod(numeric_typmod(4, 0)))
    .with_column(DictColumn::new(5, "HIREDATE", SqlType::Date))
    .with_constraint(
      DictConstraint::new("PK_EMP", ConstraintKind::PrimaryKey).with_column(ColId::new(1)),
    )
    .with_constraint(
      DictConstraint::new("FK_DEPT", ConstraintKind::ForeignKey).with_column(ColId::new(4)),
    )
    .with_constraint(
      DictConstraint::new("UK_ENAME", ConstraintKind::Unique).with_column(ColId::new(2)),
    )
    .with_index(
      DictIndex::new("PK_EMP", true)
        .with_index_id(5001)
        .with_column(ColId::new(1)),
    )
    .with_index(
      DictIndex::new("IDX_EMP_NAME", false)
        .with_index_id(5002)
        .with_column(ColId::new(2)),
    )
    .with_comment("Employee master")
}

fn dept_table() -> DictTable {
  DictTable::new(ORG, DB, APP, TableId::new(1002), "DEPT")
    .with_column(DictColumn::new(1, "DEPTNO", SqlType::Numeric).with_typmod(numeric_typmod(4, 0)))
    .with_column(DictColumn::new(2, "DNAME", SqlType::Varchar).with_typmod(14 + 4))
    .with_constraint(
      DictConstraint::new("PK_DEPT", ConstraintKind::PrimaryKey).with_column(ColId::new(1)),
    )
    .with_index(
      DictIndex::new("PK_DEPT", true)
        .with_index_id(5003)
        .with_column(ColId::new(1)),
    )
    .with_comment("Department master")
}

fn job_history_table() -> DictTable {
  DictTable::new(ORG, DB, HR, TableId::new(1003), "JOB_HISTORY")
    .with_column(DictColumn::new(1, "EMPNO", SqlType::Numeric).with_typmod(numeric_typmod(4, 0)))
    .with_column(DictColumn::new(2, "START_DATE", SqlType::Date))
}

fn hidden_table() -> DictTable {
  DictTable::new(OTHER_ORG, DB, SECRET, TableId::new(2001), "HIDDEN")
    .with_column(DictColumn::new(1, "ID", SqlType::Numeric).with_typmod(numeric_typmod(4, 0)))
}

fn v_emp_view() -> DictObject {
  DictObject::new(ORG, DB, APP, 3001, "V_EMP", DictObjectKind::View)
    .with_column(DictColumn::new(1, "EMPNO", SqlType::Numeric).with_typmod(numeric_typmod(4, 0)))
    .with_column(DictColumn::new(2, "ENAME", SqlType::Varchar).with_typmod(20 + 4))
    .with_source_line(1, "SELECT EMPNO, ENAME")
    .with_source_line(2, "FROM EMP")
    .with_comment("Employee view")
}

fn v_secret_view() -> DictObject {
  DictObject::new(ORG, DB, REPORT, 3002, "V_SECRET", DictObjectKind::View)
    .with_column(DictColumn::new(1, "COL1", SqlType::Numeric).with_typmod(numeric_typmod(4, 0)))
    .with_source_line(1, "SELECT 1 FROM DUAL")
}

fn seq_emp() -> DictObject {
  DictObject::new(ORG, DB, APP, 3003, "SEQ_EMP", DictObjectKind::Sequence)
    .with_sequence(DictSequence::new(1, 1_000_000, 1, 20, 42))
}

fn trg_emp() -> DictObject {
  DictObject::new(ORG, DB, APP, 3004, "TRG_EMP", DictObjectKind::Trigger)
    .with_trigger(DictTrigger {
      trigger_type: "BEFORE EACH ROW".to_owned(),
      triggering_event: "INSERT OR UPDATE".to_owned(),
      table_owner: Some("APP".to_owned()),
      table_name: Some("EMP".to_owned()),
      body: Some("BEGIN NULL; END;".to_owned()),
      status: "ENABLED".to_owned(),
      fire_once: false,
    })
    .with_source_line(1, "BEGIN")
    .with_source_line(2, "  NULL;")
    .with_source_line(3, "END;")
}

/// Counters exposed by the fixture metering rows.
pub fn usage_counter() -> UsageCounter {
  UsageCounter {
    sql_cpu_us: 1_000,
    tikv_cpu_us: 2_000,
    read_op_cnt: 3,
    write_op_cnt: 4,
    processed_byte_cnt: 5_000,
    write_byte_cnt: 6_000,
    net_byte_cnt: 7_000,
  }
}

/// Builds the full two-org snapshot.
pub fn catalog() -> DictCatalog {
  let mut cat = DictCatalog::new();
  for user in [
    DictUser::new(ORG, Some(DB), APP, "APP"),
    DictUser::new(ORG, Some(DB), HR, "HR"),
    DictUser::new(ORG, Some(DB), REPORT, "REPORT"),
    DictUser::new(OTHER_ORG, Some(DB), SECRET, "SECRET"),
  ] {
    cat.push_user(user);
  }
  for table in [
    emp_table(),
    dept_table(),
    job_history_table(),
    hidden_table(),
  ] {
    cat.push_table(table);
  }
  for object in [v_emp_view(), v_secret_view(), seq_emp(), trg_emp()] {
    cat.push_object(object);
  }
  cat.push_synonym(DictSynonym::new(ORG, DB, APP, "EMP_SYN", "APP", "EMP").with_object_id(4001));
  cat.push_database(DictDatabase::new(ORG, DB, "ORCL"));
  cat.push_database(DictDatabase::new(OTHER_ORG, DB, "ORG9"));
  cat.push_usage(DictUsage::new(ORG, DB, RoleId::new(10), usage_counter()));
  cat.push_usage(DictUsage::new(
    OTHER_ORG,
    DB,
    RoleId::new(20),
    usage_counter(),
  ));
  cat
}
