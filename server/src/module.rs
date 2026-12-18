//! Static module registration and per-core services of the Oracle engine.

use anydb_base::EngineKind;
use anydb_engine_spi::EngineModuleSpi;
use anydb_oracle_parser::OracleParser;
use anydb_oracle_plsql::OraclePlsql;
use anydb_oracle_proto::DEFAULT_PORT;
use anydb_oracle_repl::{OracleReplSink, OracleReplSource};
use anydb_oracle_sysview::OracleSysView;
use anydb_org::OrgPlane;
use anydb_sql_dialect::OracleDialect;
use anydb_usage::UsageRollupCfg;

use crate::{CatalogScope, OracleAuth, OracleCatalog, OracleCatalogSink, OracleServer};

/// Default listener port of the Oracle module.
pub const LISTEN_PORT: u16 = DEFAULT_PORT;

/// SQL dialect policy served by this module.
pub const DIALECT: OracleDialect = OracleDialect;

/// Statically registered Oracle module.
#[derive(Debug, Clone, Copy, Default)]
pub struct OracleModule;

impl EngineModuleSpi for OracleModule {
  const KIND: EngineKind = EngineKind::Oracle;
  type Auth = OracleAuth;
  type ReplSource = OracleReplSource;
  type ReplSink = OracleReplSink;
  type Server = OracleServer;
}

/// Selects the Oracle SQL parser front end.
#[must_use]
pub const fn parser() -> OracleParser {
  OracleParser
}

/// Selects the Oracle virtual system catalog.
#[must_use]
pub const fn sysview() -> OracleSysView {
  OracleSysView
}

/// Selects the Oracle PL/SQL front end.
#[must_use]
pub const fn plsql() -> OraclePlsql {
  OraclePlsql
}

/// Per-core services shared by every Oracle session.
pub struct OracleCore<L, S> {
  /// Org control plane for the owning worker core.
  pub org: OrgPlane<L, S>,
  /// Billing rollup configuration.
  pub usage: UsageRollupCfg,
  /// Dictionary snapshot fed by this core's outbound change stream.
  pub catalog: OracleCatalog,
}

impl<L, S> OracleCore<L, S> {
  /// Builds the outbound sink that publishes into this core's catalog.
  #[must_use]
  pub fn catalog_sink(&self, scope: CatalogScope) -> OracleCatalogSink {
    OracleCatalogSink::new(self.catalog.clone(), scope)
  }
}
