use core::{
  future::Future,
  pin::pin,
  task::{Context, Poll, Waker},
};

use anydb_base::{EngineKind, Error as BaseError, TimeoutBudget};
use anydb_engine_spi::{EngineAuthSpi, EngineLoginReq, EngineModuleSpi, IdleSessionSpi};
use anydb_oracle_parser::OracleParser;
use anydb_oracle_plsql::OraclePlsql;
use anydb_oracle_server::{
  DIALECT, LISTEN_PORT, OracleAuth, OracleIdle, OracleModule, OracleServer, parser, plsql, sysview,
};
use anydb_oracle_sysview::OracleSysView;
use anydb_sql_dialect::{OracleDialect, SqlDialect};
use hio_sync::AbortSource;

fn block_on<F: Future>(fut: F) -> F::Output {
  let mut fut = pin!(fut);
  let mut cx = Context::from_waker(Waker::noop());
  loop {
    if let Poll::Ready(value) = fut.as_mut().poll(&mut cx) {
      return value;
    }
  }
}

fn login(engine: EngineKind) -> EngineLoginReq<'static> {
  EngineLoginReq {
    engine,
    role_name: "scott@pdb1",
    database_name: "pdb1",
    org_hint: None,
    sni_host: None,
    is_tls: false,
    default_org: None,
  }
}

#[test]
fn module_binds_the_oracle_contracts() {
  assert_eq!(OracleModule::KIND, EngineKind::Oracle);
  assert_eq!(OracleModule::DEFAULT_PORT, 1521);
  assert_eq!(LISTEN_PORT, 1521);
  assert_eq!(DIALECT, OracleDialect);
  assert_eq!(<OracleDialect as SqlDialect>::KIND, EngineKind::Oracle);
}

#[test]
fn front_end_selectors_pick_the_oracle_implementations() {
  assert_eq!(parser(), OracleParser);
  assert_eq!(plsql(), OraclePlsql);
  assert_eq!(sysview(), OracleSysView);
}

#[test]
fn server_defaults_to_an_empty_idle_overlay() {
  let server = OracleServer;
  assert_eq!(server, OracleServer);
  let mut idle = OracleIdle::default();
  assert!(idle.dehydrate_overlay().is_none());
  assert_eq!(idle.idle_timeout_ms(), 0);
}

#[test]
fn auth_rejects_foreign_and_unwired_oracle_logins() {
  let source = AbortSource::new();
  let abort = source.token();
  assert!(
    block_on(OracleAuth.resolve_auth(&login(EngineKind::Pg), TimeoutBudget::empty(), &abort))
      .is_err()
  );
  let mut empty = login(EngineKind::Oracle);
  empty.role_name = "";
  assert!(matches!(
    block_on(OracleAuth.resolve_auth(&empty, TimeoutBudget::empty(), &abort)),
    Err(BaseError::Auth)
  ));
  // Every non-empty Oracle login is rejected until an org role store is wired.
  assert!(matches!(
    block_on(OracleAuth.resolve_auth(&login(EngineKind::Oracle), TimeoutBudget::empty(), &abort)),
    Err(BaseError::Unsupported(_))
  ));
}
