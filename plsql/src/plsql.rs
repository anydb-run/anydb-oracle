//! Oracle PL/SQL specialisation of the shared routine VM.

use anydb_base::EngineKind;
use anydb_catalog::MetaKind;
use anydb_sql_dialect::OracleDialect;
use anydb_sql_ir::IrStmt;
use anydb_sql_vm::{RoutineHostSpi, RoutineVm};
use anydb_trigger::TriggerMask;

/// Engine owning these routines.
pub const ENGINE: EngineKind = EngineKind::Oracle;

/// Catalog object kind backing Oracle triggers.
pub const TRIGGER_META_KIND: MetaKind = MetaKind::Trigger;

/// Oracle PL/SQL specialisation of the shared routine VM.
pub type OracleRoutineVm<H> = RoutineVm<H, OracleDialect>;

/// Oracle PL/SQL front-end marker.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct OraclePlsql;

/// Builds an Oracle-dialect routine VM over `host`.
#[must_use]
pub fn routine_vm<H: RoutineHostSpi>(host: H) -> OracleRoutineVm<H> {
  RoutineVm::with_dialect(host)
}

/// Whether `stmt` may appear as the SQL body of an Oracle routine.
#[must_use]
pub fn is_routine_sql(stmt: &IrStmt) -> bool {
  matches!(
    stmt,
    IrStmt::Select(_)
      | IrStmt::Insert(_)
      | IrStmt::Update(_)
      | IrStmt::Delete(_)
      | IrStmt::Merge(_)
      | IrStmt::Transaction(_)
  )
}

/// Whether `mask` asks for Oracle trigger dispatch.
#[must_use]
pub const fn trigger_dispatch(mask: TriggerMask) -> bool {
  !mask.is_empty()
}
