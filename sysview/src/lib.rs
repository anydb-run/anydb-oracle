//! Oracle virtual system catalog and data dictionary.
//!
//! `SYS`, `SYSTEM` and the `ALL_*`, `DBA_*`, `USER_*`, `V$*` and `NLS_*` views
//! are synthesized from engine metadata instead of stored as ordinary tables.
//! The crate implements the compile-time
//! [`anydb_sql_dialect::SysViewProviderSpi`] classification so the planner can
//! resolve them without session state, and exposes [`DictScan`] so the executor
//! can stream virtual rows on demand from a shared [`DictCatalog`] snapshot.
//!
//! # Isolation
//!
//! Every scan is clamped to the caller's [`DictSession::org_id`] and
//! [`DictSession::db_id`]. `USER_*` relations only expose objects owned by the
//! caller schema, `ALL_*` relations expose schemas the caller was granted, and
//! `DBA_*` relations require [`DictSession::is_dba`] and never cross the org
//! boundary. No per-org catalog copy table exists: the shared snapshot is
//! rendered per query.

#![cfg_attr(docsrs, feature(doc_cfg))]
#![forbid(unsafe_code)]

mod dict;
mod error;
mod plan_view;
mod view;

pub use dict::{
  DictCatalog, DictColumn, DictConstraint, DictDatabase, DictIndex, DictLogmnrRow, DictObject,
  DictObjectKind, DictRow, DictRowList, DictScan, DictSequence, DictSession, DictSourceLine,
  DictSynonym, DictTable, DictTrigger, DictUsage, DictUser, ORACLE_BANNER, ORACLE_BANNER_FULL,
  ORACLE_VERSION,
};
pub use error::{Error, Result};
pub use view::{
  DUAL_VIEW_ID, DictKind, FixedKind, OracleSysView, ResolvedView, SYSTEM_OBJECT_KIND,
  SYSTEM_SCHEMA_ID, SYSTEM_SCHEMA_LI, SYSTEM_TABLE_LI, SYSTEM_VIEW_LI, USAGE_TABLE_ID_LI,
  VIEW_ID_BEGIN, ViewFamily, canonical_view, is_system_table, is_view_name, resolve_view,
  resolve_view_id, view_id, view_name_by_id,
};
