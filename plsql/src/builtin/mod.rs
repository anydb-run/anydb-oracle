//! Oracle built-in `DBMS_*` and `UTL_*` packages.
//!
//! Each package keeps its session state in an explicit value owned by
//! [`BuiltinHost`]; no package reaches a process-global static. The adapter
//! sits on the shared [`RoutineHostSpi`](anydb_sql_vm::RoutineHostSpi) seam,
//! so PL/SQL blocks invoke these routines without the SQL engine knowing them.

mod dispatch;
mod dynsql;
mod host;
mod lob;
mod lock;
mod output;
mod random;
pub mod raw;
mod value;

pub use dispatch::{OutMask, call_name, is_package, normalize, proc_out_mask};
pub use dynsql::{DbmsSql, DynCursor, MAX_BIND_CNT, MAX_CURSOR_CNT, MAX_FETCH_ROWS, MAX_SQL_BYTES};
pub use host::{BuiltinHost, ScalarCursorSpi};
pub use lob::{
  DbmsLob, LobKind, LobStore, LobValue, MAX_CHUNK_BYTES, MAX_LOB_BYTES, MAX_LOB_CNT,
  ORA_INVALID_ARGUMENT, ORA_INVALID_LOB, OwnedPart,
};
pub use lock::{
  ADVISORY_TABLE, DEFAULT_LOCK_TTL_MS, DEFAULT_TIMEOUT_SECS, DbmsLock, LockGrant, LockMode,
  LockState, LockStore, LockTarget, MAX_GRANT_CNT, MAX_HANDLE_CNT, MAX_LOCK_ID, advisory_key,
  exclusive_lease,
};
pub use output::{DEFAULT_BUFFER_BYTES, DbmsOutput, MAX_BUFFER_BYTES};
pub use random::{DEFAULT_SEED, DbmsRandom, MAX_STRING_LEN, StringOpt};
pub use raw::MAX_RAW_BYTES;
