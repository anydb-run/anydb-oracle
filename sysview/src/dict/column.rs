//! Column layouts of every synthesized Oracle dictionary relation.
//!
//! Rows are written straight into a fixed column order, so the layout is the
//! single source of truth shared by the row synthesizer, the streaming scan and
//! the planner snapshot. Fixed relations also carry a SQL type per column; a
//! prefixed relation reports every column as text because its dynamic values
//! are formatted by Oracle itself.

use anydb_base::SqlType;

use crate::view::{FixedKind, ViewFamily};

/// One column of a fixed relation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ColumnSpec {
  /// Uppercase column name.
  pub name: &'static str,
  /// SQL type reported to the planner.
  pub sql_type: SqlType,
  /// Whether the column rejects `NULL`.
  pub not_null: bool,
}

/// Builds one text column.
const fn text(name: &'static str) -> ColumnSpec {
  ColumnSpec {
    name,
    sql_type: SqlType::Text,
    not_null: false,
  }
}

/// Builds one exact numeric column.
const fn int(name: &'static str) -> ColumnSpec {
  ColumnSpec {
    name,
    sql_type: SqlType::Int8,
    not_null: false,
  }
}

/// Builds one unsigned numeric column.
const fn uint(name: &'static str) -> ColumnSpec {
  ColumnSpec {
    name,
    sql_type: SqlType::Uint8,
    not_null: false,
  }
}

/// Columns of `*_TABLES`.
pub(crate) const TABLE_COL_LI: &[&str] = &[
  "OWNER",
  "TABLE_NAME",
  "TABLESPACE_NAME",
  "CLUSTER_NAME",
  "IOT_NAME",
  "STATUS",
  "PCT_FREE",
  "PCT_USED",
  "INI_TRANS",
  "MAX_TRANS",
  "INITIAL_EXTENT",
  "NEXT_EXTENT",
  "MIN_EXTENTS",
  "MAX_EXTENTS",
  "PCT_INCREASE",
  "FREELISTS",
  "FREELIST_GROUPS",
  "LOGGING",
  "BACKED_UP",
  "NUM_ROWS",
  "BLOCKS",
  "EMPTY_BLOCKS",
  "AVG_SPACE",
  "CHAIN_CNT",
  "AVG_ROW_LEN",
  "DEGREE",
  "INSTANCES",
  "CACHE",
  "TABLE_LOCK",
  "SAMPLE_SIZE",
  "LAST_ANALYZED",
  "PARTITIONED",
  "IOT_TYPE",
  "TEMPORARY",
  "SECONDARY",
  "NESTED",
  "BUFFER_POOL",
  "FLASH_CACHE",
  "CELL_FLASH_CACHE",
  "ROW_MOVEMENT",
  "GLOBAL_STATS",
  "USER_STATS",
  "DURATION",
  "SKIP_CORRUPT",
  "MONITORING",
  "CLUSTER_OWNER",
  "DEPENDENCIES",
  "COMPRESSION",
  "COMPRESS_FOR",
  "DROPPED",
  "READ_ONLY",
  "SEGMENT_CREATED",
  "RESULT_CACHE",
  "CLUSTERING",
  "ACTIVITY_TRACKING",
  "DML_TIMESTAMP",
  "HAS_IDENTITY",
  "CONTAINER_DATA",
  "INMEMORY",
  "INMEMORY_PRIORITY",
  "INMEMORY_DISTRIBUTE",
  "INMEMORY_COMPRESSION",
  "INMEMORY_DUPLICATE",
  "DEFAULT_COLLATION",
  "DUPLICATED",
  "SHARDED",
  "EXTERNAL",
  "HYBRID",
  "CELLMEMORY",
  "CONTAINERS_DEFAULT",
  "CONTAINER_MAP",
  "EXTENDABLE_COLUMN",
  "HAS_SENSITIVE_COLUMN",
  "ADMITTANCE",
];

/// Columns shared by `*_TAB_COLUMNS` and `*_TAB_COLS`.
pub(crate) const TAB_COLUMN_COL_LI: &[&str] = &[
  "OWNER",
  "TABLE_NAME",
  "COLUMN_NAME",
  "DATA_TYPE",
  "DATA_TYPE_MOD",
  "DATA_TYPE_OWNER",
  "DATA_LENGTH",
  "DATA_PRECISION",
  "DATA_SCALE",
  "NULLABLE",
  "COLUMN_ID",
  "DEFAULT_LENGTH",
  "DATA_DEFAULT",
  "NUM_DISTINCT",
  "LOW_VALUE",
  "HIGH_VALUE",
  "DENSITY",
  "NUM_NULLS",
  "NUM_BUCKETS",
  "LAST_ANALYZED",
  "SAMPLE_SIZE",
  "CHARACTER_SET_NAME",
  "CHAR_COL_DECL_LENGTH",
  "GLOBAL_STATS",
  "USER_STATS",
  "AVG_COL_LEN",
  "CHAR_LENGTH",
  "CHAR_USED",
  "V80_FMT_IMAGE",
  "DATA_UPGRADED",
  "HIDDEN_COLUMN",
  "VIRTUAL_COLUMN",
  "SEGMENT_COLUMN_ID",
  "INTERNAL_COLUMN_ID",
  "HISTOGRAM",
  "QUALIFIED_COL_NAME",
  "INMEMORY",
  "INMEMORY_PRIORITY",
  "INMEMORY_DISTRIBUTE",
  "INMEMORY_DUPLICATE",
  "INMEMORY_COMPRESSION",
  "DEFAULT_ON_NULL",
  "IDENTITY_COLUMN",
  "EVALUATION_EDITION",
  "UNUSABLE_BEFORE",
  "UNUSABLE_BEGINNING",
  "COLLATION",
  "ORIGIN_CON_ID",
];

/// Columns of `*_TAB_COMMENTS`.
pub(crate) const TAB_COMMENT_COL_LI: &[&str] = &[
  "OWNER",
  "TABLE_NAME",
  "TABLE_TYPE",
  "COMMENTS",
  "ORIGIN_CON_ID",
];

/// Columns of `*_COL_COMMENTS`.
pub(crate) const COL_COMMENT_COL_LI: &[&str] = &[
  "OWNER",
  "TABLE_NAME",
  "COLUMN_NAME",
  "COMMENTS",
  "ORIGIN_CON_ID",
];

/// Columns of `*_CONSTRAINTS`.
pub(crate) const CONSTRAINT_COL_LI: &[&str] = &[
  "OWNER",
  "CONSTRAINT_NAME",
  "CONSTRAINT_TYPE",
  "TABLE_NAME",
  "SEARCH_CONDITION",
  "SEARCH_CONDITION_VC",
  "R_OWNER",
  "R_CONSTRAINT_NAME",
  "DELETE_RULE",
  "STATUS",
  "DEFERRABLE",
  "DEFERRED",
  "VALIDATED",
  "GENERATED",
  "BAD",
  "RELY",
  "LAST_CHANGE",
  "INDEX_OWNER",
  "INDEX_NAME",
  "INVALID",
  "VIEW_RELATED",
  "ORIGIN_CON_ID",
];

/// Columns of `*_CONS_COLUMNS`.
pub(crate) const CONS_COLUMN_COL_LI: &[&str] = &[
  "OWNER",
  "CONSTRAINT_NAME",
  "TABLE_NAME",
  "COLUMN_NAME",
  "POSITION",
  "ORIGIN_CON_ID",
];

/// Columns of `*_INDEXES`.
pub(crate) const INDEX_COL_LI: &[&str] = &[
  "OWNER",
  "INDEX_NAME",
  "INDEX_TYPE",
  "TABLE_OWNER",
  "TABLE_NAME",
  "TABLE_TYPE",
  "UNIQUENESS",
  "COMPRESSION",
  "PREFIX_LENGTH",
  "TABLESPACE_NAME",
  "INI_TRANS",
  "MAX_TRANS",
  "INITIAL_EXTENT",
  "NEXT_EXTENT",
  "MIN_EXTENTS",
  "MAX_EXTENTS",
  "PCT_INCREASE",
  "PCT_THRESHOLD",
  "INCLUDE_COLUMN",
  "FREELISTS",
  "FREELIST_GROUPS",
  "PCT_FREE",
  "LOGGING",
  "BLEVEL",
  "LEAF_BLOCKS",
  "DISTINCT_KEYS",
  "AVG_LEAF_BLOCKS_PER_KEY",
  "AVG_DATA_BLOCKS_PER_KEY",
  "CLUSTERING_FACTOR",
  "STATUS",
  "NUM_ROWS",
  "SAMPLE_SIZE",
  "LAST_ANALYZED",
  "PARTITIONED",
  "TEMPORARY",
  "GENERATED",
  "SECONDARY",
  "BUFFER_POOL",
  "FLASH_CACHE",
  "CELL_FLASH_CACHE",
  "USER_STATS",
  "DURATION",
  "PCT_DIRECT_ACCESS",
  "ITYP_OWNER",
  "ITYP_NAME",
  "PARAMETERS",
  "GLOBAL_STATS",
  "DOMIDX_STATUS",
  "DOMIDX_OPSTATUS",
  "FUNCIDX_STATUS",
  "JOIN_INDEX",
  "IOT_REDUNDANT_PKEY_ELIM",
  "DROPPED",
  "VISIBILITY",
  "DOMIDX_MANAGEMENT",
  "SEGMENT_CREATED",
  "ORPHANED_ENTRIES",
  "INDEXING",
  "AUTO",
  "CONSTRAINT_INDEX",
];

/// Columns of `*_IND_COLUMNS`.
pub(crate) const IND_COLUMN_COL_LI: &[&str] = &[
  "INDEX_OWNER",
  "INDEX_NAME",
  "TABLE_OWNER",
  "TABLE_NAME",
  "COLUMN_NAME",
  "COLUMN_POSITION",
  "COLUMN_LENGTH",
  "CHAR_LENGTH",
  "DESCEND",
  "COLLATED_COLUMN_ID",
];

/// Columns of `*_VIEWS`.
pub(crate) const VIEW_COL_LI: &[&str] = &[
  "OWNER",
  "VIEW_NAME",
  "TEXT_LENGTH",
  "TEXT",
  "TYPE_TEXT_LENGTH",
  "TYPE_TEXT",
  "OID_TEXT_LENGTH",
  "OID_TEXT",
  "VIEW_TYPE_OWNER",
  "VIEW_TYPE",
  "SUPERVIEW_NAME",
  "EDITIONING_VIEW",
  "READ_ONLY",
  "CONTAINER_DATA",
  "BEQUEATH",
  "ORIGIN_CON_ID",
  "DEFAULT_COLLATION",
  "CONTAINERS_DEFAULT",
  "CONTAINER_MAP",
  "EXTENDABLE_COLUMN",
  "EXTERNAL",
  "HAS_SENSITIVE_COLUMN",
  "ADMITTANCE",
];

/// Columns of `*_SEQUENCES`.
pub(crate) const SEQUENCE_COL_LI: &[&str] = &[
  "SEQUENCE_OWNER",
  "SEQUENCE_NAME",
  "MIN_VALUE",
  "MAX_VALUE",
  "INCREMENT_BY",
  "CYCLE_FLAG",
  "ORDER_FLAG",
  "CACHE_SIZE",
  "LAST_NUMBER",
  "SCALE_FLAG",
  "EXTEND_FLAG",
  "SHARDED_FLAG",
  "SESSION_FLAG",
  "KEEP_VALUE",
  "ORIGIN_CON_ID",
];

/// Columns of `*_SYNONYMS`.
pub(crate) const SYNONYM_COL_LI: &[&str] = &[
  "OWNER",
  "SYNONYM_NAME",
  "TABLE_OWNER",
  "TABLE_NAME",
  "DB_LINK",
  "ORIGIN_CON_ID",
];

/// Columns of `*_OBJECTS`.
pub(crate) const OBJECT_COL_LI: &[&str] = &[
  "OWNER",
  "OBJECT_NAME",
  "SUBOBJECT_NAME",
  "OBJECT_ID",
  "DATA_OBJECT_ID",
  "OBJECT_TYPE",
  "CREATED",
  "LAST_DDL_TIME",
  "TIMESTAMP",
  "STATUS",
  "TEMPORARY",
  "GENERATED",
  "SECONDARY",
  "NAMESPACE",
  "EDITION_NAME",
  "SHARING",
  "EDITIONABLE",
  "ORACLE_MAINTAINED",
  "APPLICATION",
  "DEFAULT_COLLATION",
  "DUPLICATE",
  "SHARDED",
  "CREATED_APPID",
  "CREATED_VSNID",
  "APPLICATION_ROOT",
  "APPLICATION_ROOT_VERSION",
  "APPLICATION_PATCH_VERSION",
  "IMPORTANT",
];

/// Columns of `ALL_USERS`, which intentionally excludes account attributes
/// reserved for `USER_USERS` and `DBA_USERS`.
pub(crate) const ALL_USER_COL_LI: &[&str] = &[
  "USERNAME",
  "USER_ID",
  "CREATED",
  "COMMON",
  "ORACLE_MAINTAINED",
  "INHERITED",
  "DEFAULT_COLLATION",
  "ORPHANED_ENTRIES",
];

/// Columns of `USER_USERS`.
pub(crate) const USER_USER_COL_LI: &[&str] = &[
  "USERNAME",
  "USER_ID",
  "ACCOUNT_STATUS",
  "LOCK_DATE",
  "EXPIRY_DATE",
  "DEFAULT_TABLESPACE",
  "TEMPORARY_TABLESPACE",
  "CREATED",
  "INITIAL_RSRC_CONSUMER_GROUP",
  "EXTERNAL_NAME",
  "PASSWORD_VERSIONS",
  "EDITIONS_ENABLED",
  "COMMON",
  "ORACLE_MAINTAINED",
  "INHERITED",
  "DEFAULT_COLLATION",
  "ORPHANED_ENTRIES",
];

/// Columns of `DBA_USERS`.
pub(crate) const DBA_USER_COL_LI: &[&str] = &[
  "USERNAME",
  "USER_ID",
  "ACCOUNT_STATUS",
  "LOCK_DATE",
  "EXPIRY_DATE",
  "DEFAULT_TABLESPACE",
  "TEMPORARY_TABLESPACE",
  "CREATED",
  "PROFILE",
  "INITIAL_RSRC_CONSUMER_GROUP",
  "EXTERNAL_NAME",
  "PASSWORD_VERSIONS",
  "EDITIONS_ENABLED",
  "COMMON",
  "ORACLE_MAINTAINED",
  "INHERITED",
  "DEFAULT_COLLATION",
  "ORPHANED_ENTRIES",
];

/// Columns of `*_SOURCE`.
pub(crate) const SOURCE_COL_LI: &[&str] =
  &["OWNER", "NAME", "TYPE", "LINE", "TEXT", "ORIGIN_CON_ID"];

/// Columns of `*_TRIGGERS`.
pub(crate) const TRIGGER_COL_LI: &[&str] = &[
  "OWNER",
  "TRIGGER_NAME",
  "TRIGGER_TYPE",
  "TRIGGERING_EVENT",
  "TABLE_OWNER",
  "BASE_OBJECT_TYPE",
  "TABLE_NAME",
  "COLUMN_NAME",
  "REFERENCING_NAMES",
  "WHEN_CLAUSE",
  "STATUS",
  "DESCRIPTION",
  "TRIGGER_BODY",
  "ACTION_TYPE",
  "TRIGGER_ORDERING",
  "TRIGGER_LIST",
  "TRIGGERING_USER",
  "TRIGGERING_USER_LIST",
  "BEFORE_EVENT_OWNER",
  "BEFORE_EVENT_LIST",
  "AFTER_EVENT_OWNER",
  "AFTER_EVENT_LIST",
  "INSTEAD_OF_EVENT_OWNER",
  "INSTEAD_OF_EVENT_LIST",
  "FIRE_ONCE",
  "APPLY_SERVER_ONLY",
  "SETTINGS",
  "ORI_TRIGGER_NAME",
  "ORI_OWNER",
  "ORI_CONTAINER",
  "ORI_CON_ID",
  "STATUS_CHANGE_DATE",
  "ACTION_ORIENTATION",
  "FOLLOWS_TRIGGER_LIST",
  "PRETTY_DESCRIPTION",
];

/// Column layout of one user-view relation family.
///
/// `*_USERS` is the only relation whose columns depend on the visibility
/// family, so it gets its own layout.
pub(crate) fn user_column_li(family: ViewFamily) -> &'static [&'static str] {
  match family {
    ViewFamily::User => USER_USER_COL_LI,
    ViewFamily::All => ALL_USER_COL_LI,
    ViewFamily::Dba => DBA_USER_COL_LI,
  }
}

/// Fixed relation layouts, in planner column order.
pub(crate) const NLS_PARAMETER_COL_LI: &[ColumnSpec] = &[text("PARAMETER"), text("VALUE")];

/// Columns of `V$VERSION`.
pub(crate) const V_VERSION_COL_LI: &[ColumnSpec] = &[
  text("BANNER"),
  text("BANNER_FULL"),
  text("BANNER_LEGACY"),
  int("CON_ID"),
];

/// Columns of `V$SESSION`.
pub(crate) const V_SESSION_COL_LI: &[ColumnSpec] = &[
  int("SID"),
  int("SERIAL#"),
  int("AUDSID"),
  int("USER#"),
  text("USERNAME"),
  int("SCHEMA#"),
  text("SCHEMANAME"),
  text("STATUS"),
  text("SERVER"),
  text("TYPE"),
  text("OSUSER"),
  text("MACHINE"),
  text("TERMINAL"),
  text("PROGRAM"),
  text("MODULE"),
  text("ACTION"),
  text("CLIENT_IDENTIFIER"),
  text("STATE"),
  int("LAST_CALL_ET"),
  int("INST_ID"),
  text("SERVICE_NAME"),
  int("CON_ID"),
];

/// Columns of `V$INSTANCE`.
pub(crate) const V_INSTANCE_COL_LI: &[ColumnSpec] = &[
  int("INSTANCE_NUMBER"),
  text("INSTANCE_NAME"),
  text("HOST_NAME"),
  text("VERSION"),
  text("STATUS"),
  text("PARALLEL"),
  text("ARCHIVER"),
  int("THREAD#"),
  text("ARCHIVE"),
  text("LOGINS"),
  text("SHUTDOWN_PENDING"),
  text("DATABASE_STATUS"),
  text("INSTANCE_ROLE"),
  text("ACTIVE_STATE"),
  text("BLOCKED"),
  text("INSTANCE_MODE"),
  text("EDITION"),
  text("FAMILY"),
  text("DATABASE_TYPE"),
  int("CON_ID"),
];

/// Columns of `V$DATABASE`.
pub(crate) const V_DATABASE_COL_LI: &[ColumnSpec] = &[
  int("DBID"),
  text("NAME"),
  text("DB_UNIQUE_NAME"),
  text("OPEN_MODE"),
  text("DATABASE_ROLE"),
  text("LOG_MODE"),
  text("CONTROLFILE_TYPE"),
  text("OPEN_RESETLOGS"),
  text("PROTECTION_MODE"),
  text("PROTECTION_LEVEL"),
  text("REMOTE_ARCHIVE"),
  text("ARCHIVELOG_COMPRESSION"),
  text("SWITCHOVER_STATUS"),
  text("DATAGUARD_BROKER"),
  text("GUARD_STATUS"),
  text("SUPPLEMENTAL_LOG_DATA_MIN"),
  text("SUPPLEMENTAL_LOG_DATA_PK"),
  text("SUPPLEMENTAL_LOG_DATA_UI"),
  text("FORCE_LOGGING"),
  text("PLATFORM_NAME"),
  int("CURRENT_SCN"),
  text("LOGGING"),
  text("FS_FAILOVER_STATUS"),
  text("CDB"),
  int("CON_ID"),
  int("PDB_COUNT"),
];

/// Columns of `DBA_ANYDB_USAGE`.
pub(crate) const ANYDB_USAGE_COL_LI: &[ColumnSpec] = &[
  int("ORG_ID"),
  int("DB_ID"),
  int("ROLE_ID"),
  uint("SQL_CPU_US"),
  uint("TIKV_CPU_US"),
  uint("READ_OP_CNT"),
  uint("WRITE_OP_CNT"),
  uint("PROCESSED_BYTE_CNT"),
  uint("WRITE_BYTE_CNT"),
  uint("NET_BYTE_CNT"),
];

/// First `UsageCounter` slot in [`ANYDB_USAGE_COL_LI`], after the identity
/// columns. The trailing slots carry `UsageCounter::as_datum_array` verbatim.
pub(crate) const USAGE_COUNTER_COL_BEGIN: usize = 3;

const _: () = assert!(
  ANYDB_USAGE_COL_LI.len() == USAGE_COUNTER_COL_BEGIN + 7,
  "usage counter columns must follow the identity prefix"
);

/// Columns of `V$LOGMNR_CONTENTS`.
///
/// The real log miner rows are produced by the CDC pipeline; this crate only
/// publishes the column layout so a `SELECT *` binds before CDC is attached.
pub(crate) const V_LOGMNR_CONTENTS_COL_LI: &[ColumnSpec] = &[
  int("SCN"),
  int("COMMIT_SCN"),
  text("TIMESTAMP"),
  text("START_TIMESTAMP"),
  text("COMMIT_TIMESTAMP"),
  int("XIDUSN"),
  int("XIDSLT"),
  int("XIDSQN"),
  int("PXIDUSN"),
  int("PXIDSLT"),
  int("PXIDSQN"),
  text("TX_NAME"),
  text("OPERATION"),
  int("OPERATION_CODE"),
  int("ROLLBACK"),
  text("SEG_OWNER"),
  text("SEG_NAME"),
  text("TABLE_NAME"),
  text("SEG_TYPE"),
  text("SEG_TYPE_NAME"),
  text("TABLE_SPACE"),
  text("ROW_ID"),
  text("USERNAME"),
  int("SESSION#"),
  int("SERIAL#"),
  text("SESSION_INFO"),
  int("THREAD#"),
  int("SEQUENCE#"),
  int("RBASQN"),
  int("RBABLK"),
  int("RBABYTE"),
  int("UBAFIL"),
  int("UBABLK"),
  int("UBAREC"),
  int("UBASQN"),
  int("ABS_FILE#"),
  int("REL_FILE#"),
  int("DATA_BLK#"),
  int("DATA_OBJ#"),
  int("DATA_OBJD#"),
  int("BLOCK#"),
  int("BLOCK_SIZE"),
  text("GRANTEE"),
  text("XID"),
  int("CSF"),
  text("STATUS"),
  text("EXT_INFO"),
  text("ROW_XID"),
  int("RS_ID"),
];

/// Column layout of one fixed relation.
pub(crate) fn fixed_column_li(kind: FixedKind) -> &'static [ColumnSpec] {
  match kind {
    FixedKind::NlsDatabaseParameter | FixedKind::NlsSessionParameter => NLS_PARAMETER_COL_LI,
    FixedKind::VVersion => V_VERSION_COL_LI,
    FixedKind::VSession => V_SESSION_COL_LI,
    FixedKind::VInstance => V_INSTANCE_COL_LI,
    FixedKind::VDatabase => V_DATABASE_COL_LI,
    FixedKind::AnyDbUsage => ANYDB_USAGE_COL_LI,
    FixedKind::VLogmnrContents => V_LOGMNR_CONTENTS_COL_LI,
  }
}
