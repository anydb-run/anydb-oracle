//! Column-type and constraint-metadata regression tests.

use anydb_base::{ColId, DatabaseId, OrgId, SchemaId, SqlType, TableId};
use anydb_catalog::ConstraintKind;
use anydb_oracle_sysview::{DictCatalog, DictColumn, DictConstraint, DictSession, DictTable};

const ORG: OrgId = OrgId::new(7);
const DB: DatabaseId = DatabaseId::new(1);
const APP: SchemaId = SchemaId::new(10);

/// Encodes one PostgreSQL numeric type modifier.
fn numeric_typmod(precision: i32, scale: i32) -> i32 {
  ((precision << 16) | (scale & 0xffff)) + 4
}

fn catalog() -> DictCatalog {
  let mut cat = DictCatalog::new();
  cat.push_table(
    DictTable::new(ORG, DB, APP, TableId::new(1001), "ORDERS")
      .with_column(DictColumn::new(1, "AMOUNT", SqlType::Numeric))
      .with_column(
        DictColumn::new(2, "FACTOR", SqlType::Numeric).with_typmod(numeric_typmod(5, -2)),
      )
      .with_column(DictColumn::new(3, "TOTAL", SqlType::Numeric).with_typmod(numeric_typmod(9, 3)))
      .with_constraint(
        DictConstraint::new("SYS_C0012345", ConstraintKind::Check).with_column(ColId::new(1)),
      ),
  );
  cat
}

fn session() -> DictSession {
  DictSession::new(ORG, DB, APP, "APP")
}

#[test]
fn unconstrained_number_reports_null_precision_and_scale() {
  let col = DictColumn::new(1, "AMOUNT", SqlType::Numeric);
  assert_eq!(col.precision(), None);
  assert_eq!(col.scale(), None);

  let constrained = DictColumn::new(2, "TOTAL", SqlType::Numeric).with_typmod(numeric_typmod(9, 3));
  assert_eq!(constrained.precision(), Some(9));
  assert_eq!(constrained.scale(), Some(3));
}

#[test]
fn negative_numeric_scale_decodes_as_signed() {
  let col = DictColumn::new(1, "FACTOR", SqlType::Numeric).with_typmod(numeric_typmod(5, -2));
  assert_eq!(col.precision(), Some(5));
  assert_eq!(col.scale(), Some(-2));
}

#[test]
fn tab_columns_report_null_for_unconstrained_number() {
  let cat = catalog();
  let column_li = cat
    .view_row_li("ALL_TAB_COLUMNS", &session())
    .expect("ALL_TAB_COLUMNS");

  let amount = column_li
    .iter()
    .find(|row| row.text_value("COLUMN_NAME") == Some("AMOUNT"))
    .expect("AMOUNT");
  assert!(amount.is_null("DATA_PRECISION"));
  assert!(amount.is_null("DATA_SCALE"));

  let factor = column_li
    .iter()
    .find(|row| row.text_value("COLUMN_NAME") == Some("FACTOR"))
    .expect("FACTOR");
  assert_eq!(factor.int_value("DATA_PRECISION"), Some(5));
  assert_eq!(factor.int_value("DATA_SCALE"), Some(-2));
}

#[test]
fn system_named_constraint_reports_generated_name() {
  let cat = catalog();
  let constraint_li = cat
    .view_row_li("ALL_CONSTRAINTS", &session())
    .expect("ALL_CONSTRAINTS");
  let constraint = constraint_li
    .iter()
    .find(|row| row.text_value("CONSTRAINT_NAME") == Some("SYS_C0012345"))
    .expect("SYS_C0012345");
  assert_eq!(constraint.text_value("GENERATED"), Some("GENERATED NAME"));
}
