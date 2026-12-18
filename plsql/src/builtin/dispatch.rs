//! Package name normalisation and `OUT`-parameter signatures.
//!
//! The PL/SQL compiler sees a qualified call such as
//! `DBMS_OUTPUT.PUT_LINE(...)` and must know which argument positions the host
//! writes back. Only procedures listed here use the `INTO` lowering; every
//! other package call stays a plain host call.

/// One `OUT` position table: `true` means the caller binds a place.
pub type OutMask = &'static [bool];

/// `DBMS_OUTPUT.GET_LINE(line OUT, status OUT)`.
pub const OUTPUT_GET_LINE: OutMask = &[true, true];

/// `DBMS_OUTPUT.GET_LINES(lines OUT, numlines IN OUT)`.
pub const OUTPUT_GET_LINES: OutMask = &[true, true];

/// `DBMS_LOB.CREATETEMPORARY(lob OUT, cache, dur)`.
pub const LOB_CREATE_TEMPORARY: OutMask = &[true, false, false];

/// `DBMS_LOB.READ(lob, amount IN OUT, offset, buffer OUT)`.
pub const LOB_READ: OutMask = &[false, true, false, true];

/// `DBMS_SQL.COLUMN_VALUE(cursor, position, value OUT, ...)`.
pub const SQL_COLUMN_VALUE: OutMask = &[false, false, true];

/// `DBMS_LOCK.ALLOCATE_UNIQUE(lockname, lockhandle OUT, expiration)`.
pub const LOCK_ALLOCATE_UNIQUE: OutMask = &[false, true, false];

/// Returns the `OUT` mask of a built-in procedure, when it has one.
#[must_use]
pub fn proc_out_mask(name: &str) -> Option<OutMask> {
  match normalize(name).as_str() {
    "DBMS_OUTPUT.GET_LINE" => Some(OUTPUT_GET_LINE),
    "DBMS_OUTPUT.GET_LINES" => Some(OUTPUT_GET_LINES),
    "DBMS_LOB.CREATETEMPORARY" => Some(LOB_CREATE_TEMPORARY),
    "DBMS_LOB.READ" => Some(LOB_READ),
    "DBMS_SQL.COLUMN_VALUE" => Some(SQL_COLUMN_VALUE),
    "DBMS_LOCK.ALLOCATE_UNIQUE" => Some(LOCK_ALLOCATE_UNIQUE),
    _ => None,
  }
}

/// Uppercases a package name and drops a leading `SYS.`.
#[must_use]
pub fn normalize(name: &str) -> String {
  let trimmed = name.trim();
  let stripped = trimmed
    .strip_prefix("SYS.")
    .or_else(|| trimmed.strip_prefix("sys."))
    .unwrap_or(trimmed);
  stripped.to_ascii_uppercase()
}

/// Whether `name` is one of the implemented package roots.
#[must_use]
pub fn is_package(name: &str) -> bool {
  let normalized = normalize(name);
  normalized.starts_with("DBMS_OUTPUT.")
    || normalized.starts_with("DBMS_LOB.")
    || normalized.starts_with("DBMS_SQL.")
    || normalized.starts_with("DBMS_LOCK.")
    || normalized.starts_with("DBMS_RANDOM.")
    || normalized.starts_with("UTL_RAW.")
}

/// Extracts the procedure name from a `CALL <name>(...)` statement.
#[must_use]
pub fn call_name(sql: &str) -> Option<String> {
  let rest = sql.strip_prefix("CALL ")?;
  let name = rest.split('(').next().unwrap_or(rest).trim();
  if name.is_empty() {
    None
  } else {
    Some(normalize(name))
  }
}
