//! `DBMS_SQL` dynamic cursor table.
//!
//! A session owns at most [`MAX_CURSOR_CNT`] open cursors. `PARSE` stores the
//! statement, `BIND_VARIABLE` records named values, and `EXECUTE` replays the
//! statement through the routine host seam so the actual SQL engine keeps
//! ownership of planning and storage. Fetched rows are buffered up to a fixed
//! bound instead of streaming an unbounded result set into memory.

use anydb_base::OwnedDatum;
use anydb_sql_vm::{RoutineCursorSpi, RoutineHostSpi};

use crate::{Error, Result};

/// Maximum simultaneously open dynamic cursors.
pub const MAX_CURSOR_CNT: usize = 64;

/// Maximum named binds of one cursor.
pub const MAX_BIND_CNT: usize = 256;

/// Maximum rows buffered by one fetch.
pub const MAX_FETCH_ROWS: usize = 1_024;

/// Maximum statement text length.
pub const MAX_SQL_BYTES: usize = 1 << 16;

/// Oracle invalid-cursor code.
const ORA_INVALID_CURSOR: u32 = 1_001;

/// One parsed dynamic cursor.
#[derive(Debug, Clone)]
pub struct DynCursor {
  /// Parsed statement text.
  pub sql: String,
  /// Whether `PARSE` ran.
  pub parsed: bool,
  /// Named bind values.
  pub bind_li: Vec<(String, OwnedDatum)>,
  /// Number of defined columns.
  pub define_cnt: usize,
  /// Buffered result rows.
  pub row_li: Vec<Vec<OwnedDatum>>,
  /// Next buffered row.
  pub row_pos: usize,
  /// Last row returned by `COLUMN_VALUE`.
  pub current: Option<Vec<OwnedDatum>>,
  /// Whether `EXECUTE` already ran.
  pub executed: bool,
}

impl DynCursor {
  fn new() -> Self {
    Self {
      sql: String::new(),
      parsed: false,
      bind_li: Vec::new(),
      define_cnt: 0,
      row_li: Vec::new(),
      row_pos: 0,
      current: None,
      executed: false,
    }
  }

  fn reset_rows(&mut self) {
    self.row_li.clear();
    self.row_pos = 0;
    self.current = None;
    self.executed = false;
  }
}

/// Per-session dynamic cursor table.
#[derive(Debug, Clone, Default)]
pub struct DbmsSql {
  cursor_li: Vec<Option<DynCursor>>,
}

impl DbmsSql {
  /// Creates an empty table.
  #[must_use]
  pub const fn new() -> Self {
    Self {
      cursor_li: Vec::new(),
    }
  }

  /// Number of open cursors.
  #[must_use]
  pub fn open_cnt(&self) -> usize {
    self.cursor_li.iter().filter(|slot| slot.is_some()).count()
  }

  /// `OPEN_CURSOR`: returns a one-based cursor id.
  pub fn open_cursor(&mut self) -> Result<i64> {
    if self.open_cnt() >= MAX_CURSOR_CNT {
      return Err(Error::builtin(6_502, "too many open dynamic cursors"));
    }
    if let Some(index) = self.cursor_li.iter().position(Option::is_none) {
      if let Some(slot) = self.cursor_li.get_mut(index) {
        *slot = Some(DynCursor::new());
      }
      return Ok(index as i64 + 1);
    }
    self.cursor_li.push(Some(DynCursor::new()));
    Ok(self.cursor_li.len() as i64)
  }

  /// `IS_OPEN`.
  pub fn is_open(&self, id: i64) -> bool {
    self.slot(id).is_some_and(Option::is_some)
  }

  /// `PARSE`: stores the statement text.
  pub fn parse(&mut self, id: i64, sql: &str) -> Result<()> {
    if sql.len() > MAX_SQL_BYTES {
      return Err(Error::builtin(6_502, "dynamic SQL text is too large"));
    }
    let cursor = self.require_mut(id)?;
    cursor.sql = sql.to_owned();
    cursor.parsed = true;
    cursor.reset_rows();
    Ok(())
  }

  /// `BIND_VARIABLE`: records one named value.
  pub fn bind_variable(&mut self, id: i64, name: &str, value: OwnedDatum) -> Result<()> {
    let cursor = self.require_mut(id)?;
    let key = name.trim();
    let key = key.strip_prefix(':').unwrap_or(key).to_ascii_uppercase();
    if !cursor.bind_li.iter().any(|(existing, _)| existing == &key)
      && cursor.bind_li.len() >= MAX_BIND_CNT
    {
      return Err(Error::builtin(6_502, "too many bind variables"));
    }
    match cursor
      .bind_li
      .iter_mut()
      .find(|(existing, _)| existing == &key)
    {
      Some((_, slot)) => *slot = value,
      None => cursor.bind_li.push((key, value)),
    }
    Ok(())
  }

  /// `DEFINE_COLUMN`: records one result-column position.
  pub fn define_column(&mut self, id: i64, position: i64) -> Result<()> {
    let cursor = self.require_mut(id)?;
    let position = usize::try_from(position)
      .map_err(|_| Error::builtin(6_502, "column position is out of range"))?;
    if position == 0 || position > MAX_BIND_CNT {
      return Err(Error::builtin(6_502, "column position is out of range"));
    }
    cursor.define_cnt = cursor.define_cnt.max(position);
    Ok(())
  }

  /// `EXECUTE`: runs the parsed statement through `host`.
  pub async fn execute<H: RoutineHostSpi>(&mut self, host: &mut H, id: i64) -> Result<i64> {
    let (sql, arg_li) = self.statement(id)?;
    if is_select(&sql) {
      let mut cursor = host.open_cursor(&sql, &arg_li).await?;
      let mut row_li = Vec::new();
      let mut failure = None;
      while row_li.len() < MAX_FETCH_ROWS {
        match cursor.next_row().await {
          Ok(Some(row)) => row_li.push(row),
          Ok(None) => break,
          Err(err) => {
            failure = Some(err);
            break;
          }
        }
      }
      let closed = host.close_cursor(cursor).await;
      if let Some(err) = failure {
        return Err(err.into());
      }
      closed?;
      let cursor = self.require_mut(id)?;
      cursor.row_li = row_li;
      cursor.row_pos = 0;
      cursor.current = None;
      cursor.executed = true;
      Ok(0)
    } else {
      let count = host.exec_sql(&sql, &arg_li).await?;
      let cursor = self.require_mut(id)?;
      cursor.row_li.clear();
      cursor.row_pos = 0;
      cursor.current = None;
      cursor.executed = true;
      i64::try_from(count).map_err(|_| Error::builtin(6_502, "row count overflow"))
    }
  }

  /// `EXECUTE_AND_FETCH`: executes and returns whether one row is available.
  pub async fn execute_and_fetch<H: RoutineHostSpi>(
    &mut self,
    host: &mut H,
    id: i64,
    _exact: bool,
  ) -> Result<i64> {
    self.execute(host, id).await?;
    self.fetch(id)
  }

  /// `FETCH_ROWS`: makes the next buffered row current.
  pub fn fetch(&mut self, id: i64) -> Result<i64> {
    let cursor = self.require_mut(id)?;
    if !cursor.executed {
      return Err(Error::builtin(
        ORA_INVALID_CURSOR,
        "cursor was not executed",
      ));
    }
    let Some(row) = cursor.row_li.get(cursor.row_pos).cloned() else {
      return Ok(0);
    };
    cursor.row_pos = cursor.row_pos.saturating_add(1);
    cursor.current = Some(row);
    Ok(1)
  }

  /// `COLUMN_VALUE`: returns one value of the current row.
  pub fn column_value(&self, id: i64, position: i64) -> Result<OwnedDatum> {
    let cursor = self.require(id)?;
    let position = usize::try_from(position)
      .ok()
      .and_then(|raw| raw.checked_sub(1))
      .ok_or_else(|| Error::builtin(6_502, "column position is out of range"))?;
    cursor
      .current
      .as_ref()
      .and_then(|row| row.get(position))
      .cloned()
      .ok_or_else(|| Error::builtin(6_502, "no current row for COLUMN_VALUE"))
  }

  /// `CLOSE_CURSOR`: releases the slot.
  pub fn close_cursor(&mut self, id: i64) -> Result<()> {
    let Some(slot) = self.slot(id) else {
      return Err(Error::builtin(ORA_INVALID_CURSOR, "invalid cursor id"));
    };
    if slot.is_none() {
      return Err(Error::builtin(ORA_INVALID_CURSOR, "cursor is not open"));
    }
    if let Some(entry) = self.cursor_li.get_mut(index_of(id)) {
      *entry = None;
    }
    Ok(())
  }

  fn statement(&self, id: i64) -> Result<(String, Vec<OwnedDatum>)> {
    let cursor = self.require(id)?;
    if !cursor.parsed {
      return Err(Error::builtin(ORA_INVALID_CURSOR, "cursor was not parsed"));
    }
    render_bind(&cursor.sql, &cursor.bind_li)
  }

  fn slot(&self, id: i64) -> Option<&Option<DynCursor>> {
    let index = usize::try_from(id).ok()?.checked_sub(1)?;
    self.cursor_li.get(index)
  }

  fn require(&self, id: i64) -> Result<&DynCursor> {
    self
      .slot(id)
      .and_then(Option::as_ref)
      .ok_or_else(|| Error::builtin(ORA_INVALID_CURSOR, "invalid cursor id"))
  }

  fn require_mut(&mut self, id: i64) -> Result<&mut DynCursor> {
    let index = index_of(id);
    self
      .cursor_li
      .get_mut(index)
      .and_then(Option::as_mut)
      .ok_or_else(|| Error::builtin(ORA_INVALID_CURSOR, "invalid cursor id"))
  }
}

fn index_of(id: i64) -> usize {
  usize::try_from(id)
    .ok()
    .and_then(|raw| raw.checked_sub(1))
    .unwrap_or(usize::MAX)
}

fn is_select(sql: &str) -> bool {
  let trimmed = sql.trim_start();
  let mut word = trimmed.split_whitespace();
  match word.next() {
    Some(first) => first.eq_ignore_ascii_case("SELECT") || first.eq_ignore_ascii_case("WITH"),
    None => false,
  }
}

/// Replaces `:name` binds with `$n` placeholders and collects their values.
fn render_bind(sql: &str, bind_li: &[(String, OwnedDatum)]) -> Result<(String, Vec<OwnedDatum>)> {
  let mut out = String::with_capacity(sql.len());
  let mut arg_li = Vec::new();
  let mut index = 0;
  let mut in_string = false;
  while let Some(ch) = sql.get(index..).and_then(|rest| rest.chars().next()) {
    if ch == '\'' {
      in_string = !in_string;
      out.push(ch);
      index += 1;
      continue;
    }
    if !in_string
      && ch == ':'
      && let Some((name, end)) = bind_name(sql, index + 1)
    {
      let folded = name.to_ascii_uppercase();
      let Some((_, value)) = bind_li.iter().find(|(key, _)| key == &folded) else {
        return Err(Error::builtin(1_008, "not all variables bound"));
      };
      out.push('$');
      arg_li.push(value.clone());
      out.push_str(arg_li.len().to_string().as_str());
      index = end;
      continue;
    }
    out.push(ch);
    index += ch.len_utf8();
  }
  Ok((out, arg_li))
}

fn bind_name(sql: &str, start: usize) -> Option<(String, usize)> {
  let byte_li = sql.as_bytes();
  let mut end = start;
  while byte_li
    .get(end)
    .is_some_and(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'$' | b'#'))
  {
    end += 1;
  }
  if end == start {
    return None;
  }
  let name = sql.get(start..end)?;
  Some((name.to_owned(), end))
}
