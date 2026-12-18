//! Planner-facing snapshot of the fixed Oracle system relations.
//!
//! The binder needs a column schema before the executor opens a scan, so the
//! fixed `V$*` and `NLS_*` relations plus `DUAL` are materialized as detached
//! [`TableSnapshot`] values. Prefixed `ALL_*`, `USER_*` and `DBA_*` relations
//! are deliberately absent: their rows are always streamed from live metadata
//! instead of being frozen into a static snapshot.

use anydb_base::{ColId, RoleId, SchemaId, SqlType, TableId, TierPolicy};
use anydb_catalog::{ColumnMeta, ReplicaIdentity, TableMeta};
use anydb_plan::{OFFLINE_DB_ID, OFFLINE_ORG_ID, SysCatalogProvider, TableSnapshot};
use anydb_sql_dialect::SysViewProviderSpi;

use crate::{
  OracleSysView,
  dict::column::{self, ColumnSpec},
  view::{self, ResolvedView, SYSTEM_SCHEMA_ID},
};

/// Base logical table identifier assigned to a synthesized relation.
const VIRTUAL_TABLE_BASE: u64 = 9_000_000;

/// Only column of `SYS.DUAL`.
const DUAL_COL_LI: &[ColumnSpec] = &[ColumnSpec {
  name: "DUMMY",
  sql_type: SqlType::Char,
  not_null: true,
}];

impl SysCatalogProvider for OracleSysView {
  fn relation(schema: &str, name: &str) -> Option<TableSnapshot> {
    if !Self::is_system_schema(schema) {
      return None;
    }
    let view_id = view::view_id(name)?;
    if view_id == view::DUAL_VIEW_ID {
      return snapshot(view_id, "DUAL", DUAL_COL_LI);
    }
    let ResolvedView::Fixed(kind) = view::resolve_view_id(view_id)? else {
      return None;
    };
    let canonical = view::view_name_by_id(view_id)?;
    snapshot(view_id, canonical, column::fixed_column_li(kind))
  }
}

/// Builds one detached snapshot from a fixed column layout.
fn snapshot(view_id: u32, name: &'static str, col_li: &[ColumnSpec]) -> Option<TableSnapshot> {
  let mut column_meta_li = Vec::with_capacity(col_li.len());
  for (index, column) in col_li.iter().enumerate() {
    let col_id = ColId::new(u32::try_from(index + 1).ok()?);
    let mut meta = ColumnMeta::new(col_id, column.name, column.sql_type);
    meta.not_null = column.not_null;
    column_meta_li.push(meta);
  }
  let table_id = TableId::new(VIRTUAL_TABLE_BASE + u64::from(view_id));
  let meta = TableMeta {
    org_id: OFFLINE_ORG_ID,
    db_id: OFFLINE_DB_ID,
    schema_id: SchemaId::new(SYSTEM_SCHEMA_ID),
    table_id,
    name: name.into(),
    pg_oid: view_id,
    phys_table_id: i64::from(view_id),
    scope_id: None,
    temporary: false,
    unlogged: false,
    replica_identity: ReplicaIdentity::Default,
    relallfrozen: 0,
    table_version: 1,
    identity_col: None,
    column_li: column_meta_li,
    constraint_li: Vec::new(),
    foreign_key_li: Vec::new(),
    index_li: Vec::new(),
    tier_policy: TierPolicy::HOT_ONLY,
    rls: false,
    force_rls: false,
    owner: RoleId::new(1),
  };
  Some(TableSnapshot::from_meta(meta))
}
