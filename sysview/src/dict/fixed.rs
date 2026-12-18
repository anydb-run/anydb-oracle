//! Row synthesis for fixed-name dictionary and dynamic performance views.

use super::{
  ColRef, DictCatalog, DictLogmnrRow, DictRow, DictRowList, DictSession, column, model::id_i64,
};

/// Oracle compatibility version reported by the dynamic performance views.
pub const ORACLE_VERSION: &str = "19.0.0.0.0";

/// Primary `V$VERSION.BANNER` text.
pub const ORACLE_BANNER: &str =
  "Oracle Database 19c Enterprise Edition Release 19.0.0.0.0 - Production";

/// `V$VERSION.BANNER_FULL` text.
pub const ORACLE_BANNER_FULL: &str =
  "Oracle Database 19c Enterprise Edition Release 19.0.0.0.0 - Production\nVersion 19.0.0.0.0";

/// Database-level `NLS_*` parameter rows.
const NLS_DATABASE_LI: [(&str, &str); 19] = [
  ("NLS_CALENDAR", "GREGORIAN"),
  ("NLS_CHARACTERSET", "AL32UTF8"),
  ("NLS_COMP", "BINARY"),
  ("NLS_CURRENCY", "$"),
  ("NLS_DATE_FORMAT", "DD-MON-RR"),
  ("NLS_DATE_LANGUAGE", "AMERICAN"),
  ("NLS_DUAL_CURRENCY", "$"),
  ("NLS_ISO_CURRENCY", "AMERICA"),
  ("NLS_LANGUAGE", "AMERICAN"),
  ("NLS_LENGTH_SEMANTICS", "BYTE"),
  ("NLS_NCHAR_CHARACTERSET", "AL16UTF16"),
  ("NLS_NCHAR_CONV_EXCP", "FALSE"),
  ("NLS_NUMERIC_CHARACTERS", ".,"),
  ("NLS_SORT", "BINARY"),
  ("NLS_TERRITORY", "AMERICA"),
  ("NLS_TIME_FORMAT", "HH.MI.SSXFF AM"),
  ("NLS_TIMESTAMP_FORMAT", "DD-MON-RR HH.MI.SSXFF AM"),
  ("NLS_TIMESTAMP_TZ_FORMAT", "DD-MON-RR HH.MI.SSXFF AM TZR"),
  ("NLS_TIME_TZ_FORMAT", "HH.MI.SSXFF AM TZR"),
];

/// Session-level `NLS_*` parameter rows.
const NLS_SESSION_LI: [(&str, &str); 19] = [
  ("NLS_CALENDAR", "GREGORIAN"),
  ("NLS_CHARACTERSET", "AL32UTF8"),
  ("NLS_COMP", "BINARY"),
  ("NLS_CURRENCY", "$"),
  ("NLS_DATE_FORMAT", "YYYY-MM-DD HH24:MI:SS"),
  ("NLS_DATE_LANGUAGE", "AMERICAN"),
  ("NLS_DUAL_CURRENCY", "$"),
  ("NLS_ISO_CURRENCY", "AMERICA"),
  ("NLS_LANGUAGE", "AMERICAN"),
  ("NLS_LENGTH_SEMANTICS", "BYTE"),
  ("NLS_NCHAR_CHARACTERSET", "AL16UTF16"),
  ("NLS_NCHAR_CONV_EXCP", "FALSE"),
  ("NLS_NUMERIC_CHARACTERS", ".,"),
  ("NLS_SORT", "BINARY"),
  ("NLS_TERRITORY", "AMERICA"),
  ("NLS_TIME_FORMAT", "HH24:MI:SS"),
  ("NLS_TIMESTAMP_FORMAT", "YYYY-MM-DD HH24:MI:SS.FF"),
  (
    "NLS_TIMESTAMP_TZ_FORMAT",
    "YYYY-MM-DD HH24:MI:SS.FF TZH:TZM",
  ),
  ("NLS_TIME_TZ_FORMAT", "HH24:MI:SS.FF TZH:TZM"),
];

/// Synthesizes `NLS_DATABASE_PARAMETERS`.
pub(crate) fn nls_database_row_li() -> DictRowList {
  NLS_DATABASE_LI
    .iter()
    .map(|(name, value)| {
      DictRow::new(ColRef::Spec(column::NLS_PARAMETER_COL_LI))
        .text("PARAMETER", name)
        .text("VALUE", value)
    })
    .collect()
}

/// Synthesizes `NLS_SESSION_PARAMETERS`.
pub(crate) fn nls_session_row_li() -> DictRowList {
  NLS_SESSION_LI
    .iter()
    .map(|(name, value)| {
      DictRow::new(ColRef::Spec(column::NLS_PARAMETER_COL_LI))
        .text("PARAMETER", name)
        .text("VALUE", value)
    })
    .collect()
}

/// Synthesizes `V$VERSION`.
pub(crate) fn v_version_row_li(session: &DictSession) -> DictRowList {
  vec![
    DictRow::new(ColRef::Spec(column::V_VERSION_COL_LI))
      .text("BANNER", ORACLE_BANNER)
      .text("BANNER_FULL", ORACLE_BANNER_FULL)
      .text("BANNER_LEGACY", ORACLE_BANNER_FULL)
      .int("CON_ID", id_i64(session.db_id.get())),
  ]
}

/// Synthesizes `V$SESSION` for the caller session.
pub(crate) fn v_session_row_li(session: &DictSession) -> DictRowList {
  let sid = id_i64(session.schema_id.get());
  vec![
    DictRow::new(ColRef::Spec(column::V_SESSION_COL_LI))
      .int("SID", sid)
      .int("SERIAL#", 1)
      .int("AUDSID", sid)
      .int("USER#", sid)
      .owned("USERNAME", session.user_name.clone())
      .int("SCHEMA#", sid)
      .owned("SCHEMANAME", session.user_name.clone())
      .text("STATUS", "ACTIVE")
      .text("SERVER", "DEDICATED")
      .text("TYPE", "USER")
      .text("OSUSER", "anydb")
      .text("MACHINE", "anydb")
      .text("TERMINAL", "UNKNOWN")
      .text("PROGRAM", "anydb@localhost")
      .text("MODULE", "anydb")
      .text("ACTION", "")
      .owned("CLIENT_IDENTIFIER", session.user_name.clone())
      .text("STATE", "WAITING")
      .int("LAST_CALL_ET", 0)
      .int("INST_ID", 1)
      .text("SERVICE_NAME", "anydb")
      .int("CON_ID", id_i64(session.db_id.get())),
  ]
}

/// Synthesizes `V$INSTANCE`.
pub(crate) fn v_instance_row_li(session: &DictSession) -> DictRowList {
  vec![
    DictRow::new(ColRef::Spec(column::V_INSTANCE_COL_LI))
      .int("INSTANCE_NUMBER", 1)
      .text("INSTANCE_NAME", "anydb")
      .text("HOST_NAME", "anydb")
      .text("VERSION", ORACLE_VERSION)
      .text("STATUS", "OPEN")
      .text("PARALLEL", "YES")
      .text("ARCHIVER", "STOPPED")
      .int("THREAD#", 1)
      .text("ARCHIVE", "STOPPED")
      .text("LOGINS", "ALLOWED")
      .text("SHUTDOWN_PENDING", "NO")
      .text("DATABASE_STATUS", "ACTIVE")
      .text("INSTANCE_ROLE", "PRIMARY_INSTANCE")
      .text("ACTIVE_STATE", "NORMAL")
      .text("BLOCKED", "NO")
      .text("INSTANCE_MODE", "READ-WRITE")
      .text("EDITION", "EE")
      .text("FAMILY", "RDBMS")
      .text("DATABASE_TYPE", "SINGLE")
      .int("CON_ID", id_i64(session.db_id.get())),
  ]
}

/// Synthesizes `V$DATABASE` for the caller database.
pub(crate) fn v_database_row_li(cat: &DictCatalog, session: &DictSession) -> DictRowList {
  let Some(database) = cat.database(session) else {
    return Vec::new();
  };
  let mut row = DictRow::new(ColRef::Spec(column::V_DATABASE_COL_LI))
    .int("DBID", id_i64(database.db_id.get()))
    .text("NAME", database.name.as_str())
    .text("DB_UNIQUE_NAME", database.name.as_str())
    .text("OPEN_MODE", database.open_mode)
    .text("DATABASE_ROLE", "PRIMARY")
    .text("LOG_MODE", "NOARCHIVELOG")
    .text("CONTROLFILE_TYPE", "CURRENT")
    .text("OPEN_RESETLOGS", "NO")
    .text("PROTECTION_MODE", "MAXIMUM PERFORMANCE")
    .text("PROTECTION_LEVEL", "MAXIMUM PERFORMANCE")
    .text("REMOTE_ARCHIVE", "ENABLED")
    .text("ARCHIVELOG_COMPRESSION", "DISABLED")
    .text("SWITCHOVER_STATUS", "NOT ALLOWED")
    .text("DATAGUARD_BROKER", "DISABLED")
    .text("GUARD_STATUS", "NONE")
    .text("SUPPLEMENTAL_LOG_DATA_MIN", "NO")
    .text("SUPPLEMENTAL_LOG_DATA_PK", "NO")
    .text("SUPPLEMENTAL_LOG_DATA_UI", "NO")
    .text("FORCE_LOGGING", "NO")
    .text("PLATFORM_NAME", "Linux x86 64-bit");
  // The watermark is only published once the outbound stream reports a
  // committed SCN, so an unattached stream renders `NULL` instead of a
  // fabricated value.
  if let Some(scn) = cat.current_scn() {
    row = row.int("CURRENT_SCN", scn_i64(scn.get()));
  }
  vec![
    row
      .text("LOGGING", "YES")
      .text("FS_FAILOVER_STATUS", "DISABLED")
      .text("CDB", "NO")
      .int("CON_ID", id_i64(session.db_id.get()))
      .int("PDB_COUNT", 0),
  ]
}

/// Synthesizes `V$LOGMNR_CONTENTS` from the decoded outbound change rows.
///
/// Rows are clamped to the caller's org database. Only cell values decoded
/// from committed redo are rendered, so an unattached stream renders no row.
pub(crate) fn v_logmnr_contents_row_li(cat: &DictCatalog, session: &DictSession) -> DictRowList {
  cat
    .logmnr_li
    .iter()
    .filter(|row| row.org_id == session.org_id && row.db_id == session.db_id)
    .map(logmnr_row)
    .collect()
}

/// Renders one decoded change row into the declared column order.
fn logmnr_row(row: &DictLogmnrRow) -> DictRow {
  DictRow::new(ColRef::Spec(column::V_LOGMNR_CONTENTS_COL_LI))
    .int("SCN", scn_i64(row.scn))
    .int("COMMIT_SCN", scn_i64(row.commit_scn))
    .text_opt("TIMESTAMP", row.timestamp_opt())
    .text_opt("COMMIT_TIMESTAMP", row.commit_timestamp_opt())
    .text_opt("XID", row.xid_opt())
    .text("OPERATION", &row.operation)
    .int("OPERATION_CODE", row.operation_code)
    .int("ROLLBACK", 0)
    .text_opt("SEG_OWNER", row.seg_owner_opt())
    .text_opt("SEG_NAME", row.seg_name_opt())
    .text_opt("TABLE_NAME", row.table_name_opt())
    .text_opt("ROW_ID", row.row_id_opt())
    .text_opt("USERNAME", row.username_opt())
    .int("RS_ID", row.rs_id)
}

/// Clamps one unsigned SCN into the signed executor cell space.
#[inline]
fn scn_i64(scn: u64) -> i64 {
  i64::try_from(scn).unwrap_or(i64::MAX)
}

/// Synthesizes `DBA_ANYDB_USAGE` for the caller org and database.
pub(crate) fn anydb_usage_row_li(cat: &DictCatalog, session: &DictSession) -> DictRowList {
  cat
    .usage_li
    .iter()
    .filter(|usage| cat.usage_visible(usage, session))
    .map(|usage| {
      let mut row = DictRow::new(ColRef::Spec(column::ANYDB_USAGE_COL_LI))
        .int("ORG_ID", id_i64(usage.org_id.get()))
        .int("DB_ID", id_i64(usage.db_id.get()))
        .int("ROLE_ID", id_i64(usage.role_id.get()));
      // Counter cells arrive flattened by the shared engine layout, so no
      // per-field mapping is hand-written here.
      let datum_li = usage.counter.as_datum_array();
      let counter_col_li = &column::ANYDB_USAGE_COL_LI[column::USAGE_COUNTER_COL_BEGIN..];
      for (col, datum) in counter_col_li.iter().zip(datum_li) {
        row = row.datum(col.name, datum);
      }
      row
    })
    .collect()
}
