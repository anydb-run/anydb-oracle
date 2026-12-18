//! Oracle TNS login resolution and connection-slot leases.

use anydb_base::{AuthCredential, DatabaseId, EngineKind, Error, OrgId, RoleId, TimeoutBudget};
use anydb_engine_spi::{ConnLease, EngineAuthSpi, EngineLoginReq};
use hio_sync::AbortToken;

use crate::error::Error as OracleError;

/// Oracle org authentication is not wired to a real role store yet.
const AUTH_UNSUPPORTED: &str = "oracle org authentication";
/// Oracle connection-slot leases require a resolved org role.
const LEASE_UNSUPPORTED: &str = "oracle connection lease";

/// Resolved Oracle user bound to one login attempt.
#[derive(Debug, Clone, Default)]
pub struct OracleUser {
  /// Org owning the user.
  pub org_id: OrgId,
  /// Selected pluggable database.
  pub db_id: DatabaseId,
  /// Oracle user identifier.
  pub role_id: RoleId,
  /// Password verifier.
  pub credential: AuthCredential,
}

/// Oracle login resolver and connection-slot accounting.
#[derive(Debug, Clone, Copy, Default)]
pub struct OracleAuth;

impl EngineAuthSpi for OracleAuth {
  type Lookup = OracleUser;

  async fn resolve_auth(
    &self,
    req: &EngineLoginReq<'_>,
    _timeout: TimeoutBudget,
    abort: &AbortToken,
  ) -> Result<Self::Lookup, Error> {
    abort.check().map_err(|_| Error::Canceled)?;
    if req.engine != EngineKind::Oracle {
      return Err(OracleError::ForeignEngine.into());
    }
    let login = req.resolve();
    if login.role_name.is_empty() {
      return Err(Error::Auth);
    }
    // Oracle org authentication is not wired yet, so every lookup is
    // rejected explicitly instead of fabricating a default role.
    Err(Error::Unsupported(AUTH_UNSUPPORTED))
  }

  async fn acquire_conn_lease(
    &self,
    _lookup: &Self::Lookup,
    _timeout: TimeoutBudget,
    abort: &AbortToken,
  ) -> Result<ConnLease, Error> {
    abort.check().map_err(|_| Error::Canceled)?;
    // A lease is only valid for a role that a successful lookup resolved.
    Err(Error::Unsupported(LEASE_UNSUPPORTED))
  }

  async fn release_conn_lease(&self, _lease: ConnLease) -> Result<(), Error> {
    Ok(())
  }
}
