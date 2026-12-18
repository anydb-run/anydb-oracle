//! Streaming output and fixed-relation snapshot regressions.

use anydb_oracle_sysview::{DictDatabase, Error};
mod support;

use anydb_base::{ColId, DatabaseId, OrgId, OwnedDatum, SchemaId, SqlType, TableId};
use anydb_oracle_sysview::{
  DUAL_VIEW_ID, DictCatalog, DictColumn, DictScan, DictSession, DictTable, OracleSysView,
  SYSTEM_VIEW_LI, resolve_view, resolve_view_id, view_id, view_name_by_id,
};
use anydb_plan::{SysCatalogProvider, TableSnapshot};
use support::{catalog, session_app, session_app_dba, session_hr, session_secret};

const ORG: OrgId = OrgId::new(7);
const DB: DatabaseId = DatabaseId::new(1);
const APP: SchemaId = SchemaId::new(10);

/// One text cell of a materialized row.
fn text(row: &[OwnedDatum], index: usize) -> Option<&str> {
  match row.get(index)? {
    OwnedDatum::Text(value) => Some(value.as_str()),
    _ => None,
  }
}

/// One numeric cell of a materialized row.
fn int(row: &[OwnedDatum], index: usize) -> Option<i64> {
  match row.get(index)? {
    OwnedDatum::Int8(value) => Some(*value),
    _ => None,
  }
}

fn dropped_catalog() -> DictCatalog {
  let mut dropped = DictColumn::new(2, "OLD_NAME", SqlType::Varchar);
  dropped.dropped = true;
  let mut cat = DictCatalog::new();
  cat.push_table(
    DictTable::new(ORG, DB, APP, TableId::new(1001), "EMP")
      .with_column(DictColumn::new(1, "EMPNO", SqlType::Numeric))
      .with_column(dropped)
      .with_column(DictColumn::new(3, "ENAME", SqlType::Varchar)),
  );
  cat.push_database(DictDatabase::new(ORG, DB, "ORCL"));
  cat
}

#[test]
fn tab_cols_keeps_dropped_columns_as_hidden_rows() {
  let cat = dropped_catalog();
  let session = DictSession::new(ORG, DB, APP, "APP");
  let scan = DictScan::new(&cat, &session);
  let row_li = scan
    .materialize_scan(view_id("ALL_TAB_COLS").expect("ALL_TAB_COLS"), None)
    .expect("ALL_TAB_COLS");
  let dropped = row_li
    .iter()
    .find(|row| text(row, 2) == Some("OLD_NAME"))
    .expect("dropped column");
  assert!(dropped[10].is_null(), "COLUMN_ID must be NULL when hidden");
  assert_eq!(text(dropped, 30), Some("YES"));

  let legacy = scan
    .materialize_scan(view_id("ALL_TAB_COLUMNS").expect("ALL_TAB_COLUMNS"), None)
    .expect("ALL_TAB_COLUMNS");
  assert!(
    legacy.iter().all(|row| text(row, 2) != Some("OLD_NAME")),
    "TAB_COLUMNS must hide dropped columns"
  );
}

#[test]
fn materialize_scan_follows_the_declared_column_order() {
  let cat = catalog();
  let session = session_app();
  let row_li = DictScan::new(&cat, &session)
    .materialize_scan(view_id("ALL_TAB_COLUMNS").expect("ALL_TAB_COLUMNS"), None)
    .expect("ALL_TAB_COLUMNS");
  assert!(!row_li.is_empty());
  assert_eq!(text(&row_li[0], 0), Some("APP"));
  assert_eq!(text(&row_li[0], 1), Some("EMP"));
  assert_eq!(text(&row_li[0], 2), Some("EMPNO"));
  assert_eq!(row_li[0].len(), 48);
}

#[test]
fn materialize_scan_clamps_org_and_family() {
  let cat = catalog();
  let app = DictScan::new(&cat, &session_app())
    .materialize_scan(view_id("USER_TABLES").expect("USER_TABLES"), None)
    .expect("USER_TABLES");
  let table_li: Vec<&str> = app.iter().filter_map(|row| text(row, 1)).collect();
  assert_eq!(table_li, ["EMP", "DEPT"]);

  let hr = DictScan::new(&cat, &session_hr())
    .materialize_scan(view_id("USER_TABLES").expect("USER_TABLES"), None)
    .expect("USER_TABLES");
  let hr_li: Vec<&str> = hr.iter().filter_map(|row| text(row, 1)).collect();
  assert_eq!(hr_li, ["JOB_HISTORY"]);

  let denied = DictScan::new(&cat, &session_app())
    .materialize_scan(view_id("DBA_TABLES").expect("DBA_TABLES"), None);
  assert!(matches!(denied, Err(Error::DbaRequired(_))));

  let dba = DictScan::new(&cat, &session_app_dba())
    .materialize_scan(view_id("DBA_TABLES").expect("DBA_TABLES"), None)
    .expect("DBA_TABLES");
  assert!(
    dba.iter().any(|row| text(row, 1) == Some("JOB_HISTORY")),
    "DBA view must expose granted schemas"
  );

  let secret = DictScan::new(&cat, &session_secret())
    .materialize_scan(view_id("DBA_TABLES").expect("DBA_TABLES"), None)
    .expect("DBA_TABLES");
  let secret_li: Vec<&str> = secret.iter().filter_map(|row| text(row, 1)).collect();
  assert_eq!(secret_li, ["HIDDEN", "DUAL"]);
  assert!(!secret_li.contains(&"EMP"), "org boundary crossed");
}

#[test]
fn materialize_scan_applies_the_object_id_lookup() {
  let cat = catalog();
  let row_li = DictScan::new(&cat, &session_app())
    .materialize_scan(view_id("ALL_OBJECTS").expect("ALL_OBJECTS"), Some(1001))
    .expect("ALL_OBJECTS");
  assert_eq!(row_li.len(), 1);
  assert_eq!(text(&row_li[0], 1), Some("EMP"));
  assert_eq!(int(&row_li[0], 3), Some(1001));
}

#[test]
fn fixed_relations_stream_and_logmnr_has_no_rows() {
  let cat = catalog();
  let session = session_app_dba();
  let dba = DictScan::new(&cat, &session);

  let version = dba
    .materialize_scan(view_id("V$VERSION").expect("V$VERSION"), None)
    .expect("V$VERSION");
  assert_eq!(version.len(), 1);
  assert_eq!(
    text(&version[0], 0),
    Some(anydb_oracle_sysview::ORACLE_BANNER)
  );

  let logmnr = dba
    .materialize_scan(
      view_id("V$LOGMNR_CONTENTS").expect("V$LOGMNR_CONTENTS"),
      None,
    )
    .expect("V$LOGMNR_CONTENTS");
  assert!(logmnr.is_empty(), "CDC rows are attached by 22r11");

  let dual = dba.materialize_scan(DUAL_VIEW_ID, None).expect("DUAL");
  assert_eq!(dual, vec![vec![OwnedDatum::Text("X".into())]]);
}

#[test]
fn fixed_relations_have_planner_snapshots_and_prefixed_relations_do_not() {
  let version = OracleSysView::relation("SYS", "v$version").expect("V$VERSION");
  assert_eq!(version.meta.pg_oid, view_id("V$VERSION").expect("id"));
  assert_eq!(version.meta.column_li[0].name, "BANNER");

  let logmnr: TableSnapshot =
    OracleSysView::relation("SYSTEM", "V$LOGMNR_CONTENTS").expect("V$LOGMNR_CONTENTS");
  assert_eq!(logmnr.meta.column_li.len(), 49);

  let dual = OracleSysView::relation("SYS", "DUAL").expect("DUAL");
  assert_eq!(dual.meta.column_li[0].name, "DUMMY");
  assert_eq!(dual.meta.column_li[0].col_id, ColId::new(1));

  assert!(OracleSysView::relation("SYS", "ALL_TABLES").is_none());
  assert!(OracleSysView::relation("SYS", "USER_TAB_COLS").is_none());
  assert!(OracleSysView::relation("HR", "DUAL").is_none());
}

#[test]
fn relation_identifiers_round_trip() {
  for name in SYSTEM_VIEW_LI {
    let id = view_id(name).expect(name);
    assert_eq!(view_name_by_id(id), Some(name));
    assert_eq!(resolve_view_id(id), resolve_view(name).ok());
  }
  assert_eq!(view_name_by_id(DUAL_VIEW_ID), Some("DUAL"));
  assert_eq!(view_id("dual"), Some(DUAL_VIEW_ID));
  assert!(view_name_by_id(0).is_none());
  assert!(view_id("ALL_MISSING").is_none());
}
