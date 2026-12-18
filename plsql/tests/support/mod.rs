//! Shared mock host, executor and value helpers for the PL/SQL tests.

mod memory_store;

use std::{
  collections::{BTreeMap, VecDeque},
  future::Future,
  pin::pin,
  task::{Context, Poll, Waker},
};

use anydb_base::{LeaseOwnerId, OwnedDatum, SqlArray, SqlType};
use anydb_oracle_plsql::builtin::{BuiltinHost, ScalarCursorSpi};
use anydb_sql_vm::{
  Diagnostic, Error as VmError, HostOp, Result as VmResult, RoutineCursorSpi, RoutineHostSpi,
  TriggerEventKind,
};
use hipstr::LocalHipStr;
pub use memory_store::{MemoryLobStore, MemoryLockStore};

/// Drives a future whose host completes on the first poll.
pub fn block_on<F: Future>(future: F) -> F::Output {
  let mut future = pin!(future);
  let mut context = Context::from_waker(Waker::noop());
  loop {
    match future.as_mut().poll(&mut context) {
      Poll::Ready(value) => return value,
      Poll::Pending => {}
    }
  }
}

/// One forward-only mock cursor.
pub struct MockCursor {
  row_li: Vec<Vec<OwnedDatum>>,
  index: usize,
}

impl RoutineCursorSpi for MockCursor {
  fn col_name_li(&self) -> &[LocalHipStr<'static>] {
    &[]
  }

  async fn next_row(&mut self) -> VmResult<Option<Vec<OwnedDatum>>> {
    let row = self.row_li.get(self.index).cloned();
    if row.is_some() {
      self.index += 1;
    }
    Ok(row)
  }

  fn row_count(&self) -> u64 {
    self.index as u64
  }
}

impl ScalarCursorSpi for MockCursor {
  fn from_scalar_row(row_li: Vec<OwnedDatum>) -> Self {
    Self {
      row_li: vec![row_li],
      index: 0,
    }
  }
}

/// Host wrapper that dispatches the Oracle built-in packages.
pub type BuiltinMockHost = BuiltinHost<MockHost, MemoryLockStore, MemoryLobStore>;

/// Creates one built-in host over a fresh mock host.
pub fn builtin_host() -> BuiltinMockHost {
  BuiltinHost::with_owner(
    MockHost::new(),
    MemoryLockStore::new(),
    MemoryLobStore::new(),
    LeaseOwnerId::new([0x5a; 16]),
  )
}

/// Host that records calls, replays queued rows and interprets markers.
#[derive(Default)]
pub struct MockHost {
  /// Executed SQL text with bound arguments.
  pub exec_li: Vec<(String, Vec<OwnedDatum>)>,
  /// Opened cursor SQL text with bound arguments.
  pub open_li: Vec<(String, Vec<OwnedDatum>)>,
  /// Host expressions evaluated outside a statement.
  pub eval_li: Vec<String>,
  /// Notices delivered by the routine.
  pub notice_li: Vec<String>,
  /// Commit calls.
  pub commit_cnt: u32,
  /// Rollback calls.
  pub rollback_cnt: u32,
  /// Current savepoint depth.
  pub savepoint_depth: usize,
  /// Maximum savepoint depth observed.
  pub max_savepoint_depth: usize,
  /// Queued `exec_sql` row counts.
  pub exec_queue: VecDeque<u64>,
  /// Queued cursor rows when no table key matches.
  pub cursor_queue: VecDeque<Vec<Vec<OwnedDatum>>>,
  /// Rows matched by SQL substring.
  pub table_li: BTreeMap<String, Vec<Vec<OwnedDatum>>>,
  /// Queued host failures: SQLSTATE and message.
  pub fail_queue: VecDeque<(String, String)>,
}

impl MockHost {
  /// Creates one empty host.
  pub fn new() -> Self {
    Self::default()
  }

  /// Queues rows for every statement whose text contains `key`.
  pub fn set_row_li(&mut self, key: &str, row_li: Vec<Vec<OwnedDatum>>) {
    self.table_li.insert(key.to_owned(), row_li);
  }

  /// Queues one `exec_sql` affected-row count.
  pub fn queue_exec(&mut self, row_cnt: u64) {
    self.exec_queue.push_back(row_cnt);
  }

  /// Queues one cursor row set.
  pub fn queue_cursor(&mut self, row_li: Vec<Vec<OwnedDatum>>) {
    self.cursor_queue.push_back(row_li);
  }

  /// Queues one host failure raised by the next `exec_sql`.
  pub fn queue_fail(&mut self, sqlstate: &str, message: &str) {
    self
      .fail_queue
      .push_back((sqlstate.to_owned(), message.to_owned()));
  }

  /// SQL texts executed in order.
  pub fn sql_li(&self) -> Vec<&str> {
    self.exec_li.iter().map(|(sql, _)| sql.as_str()).collect()
  }

  fn row_li_for(&mut self, sql: &str) -> Vec<Vec<OwnedDatum>> {
    if let Some(row_li) = self.table_li.get(sql) {
      return row_li.clone();
    }
    let hit = self
      .table_li
      .iter()
      .find(|(key, _)| sql.contains(key.as_str()))
      .map(|(_, row_li)| row_li.clone());
    match hit {
      Some(row_li) => row_li,
      None => self.cursor_queue.pop_front().unwrap_or_default(),
    }
  }
}

impl RoutineHostSpi for MockHost {
  type Cursor = MockCursor;
  type Plan = u32;

  async fn prepare(&mut self, _sql: &str, _arg_li: &[OwnedDatum]) -> VmResult<u32> {
    Ok(0)
  }

  async fn exec_plan(&mut self, _plan: &u32) -> VmResult<u64> {
    Ok(0)
  }

  async fn open_cursor_plan(&mut self, _plan: u32) -> VmResult<Self::Cursor> {
    self.open_cursor("", &[]).await
  }

  async fn exec_sql(&mut self, sql: &str, arg_li: &[OwnedDatum]) -> VmResult<u64> {
    self.exec_li.push((sql.to_owned(), arg_li.to_vec()));
    if let Some((sqlstate, message)) = self.fail_queue.pop_front() {
      return Err(VmError::host(
        Diagnostic::from_code(sqlstate.as_str(), message).expect("valid test SQLSTATE"),
      ));
    }
    Ok(self.exec_queue.pop_front().unwrap_or(0))
  }

  async fn open_cursor(&mut self, sql: &str, arg_li: &[OwnedDatum]) -> VmResult<Self::Cursor> {
    self.open_li.push((sql.to_owned(), arg_li.to_vec()));
    Ok(MockCursor {
      row_li: self.row_li_for(sql),
      index: 0,
    })
  }

  async fn close_cursor(&mut self, _cursor: Self::Cursor) -> VmResult<()> {
    Ok(())
  }

  async fn eval_host_op(&mut self, op: &HostOp, arg_li: &[OwnedDatum]) -> VmResult<OwnedDatum> {
    self.eval_li.push(format!("{op:?}"));
    Ok(self.op_value(op, arg_li))
  }

  async fn exec_host_op(
    &mut self,
    op: &HostOp,
    arg_li: &[OwnedDatum],
  ) -> VmResult<Vec<OwnedDatum>> {
    if let HostOp::BulkCollect { sql, has_limit } | HostOp::BulkFetch { sql, has_limit } = op {
      return Ok(vec![self.bulk_eval(*has_limit, sql.as_str(), arg_li)]);
    }
    Ok(vec![self.op_value(op, arg_li)])
  }

  async fn push_savepoint(&mut self) -> VmResult<()> {
    self.savepoint_depth += 1;
    self.max_savepoint_depth = self.max_savepoint_depth.max(self.savepoint_depth);
    Ok(())
  }

  async fn release_savepoint(&mut self) -> VmResult<()> {
    self.savepoint_depth = self.savepoint_depth.saturating_sub(1);
    Ok(())
  }

  async fn rollback_savepoint(&mut self) -> VmResult<()> {
    self.savepoint_depth = self.savepoint_depth.saturating_sub(1);
    Ok(())
  }

  fn savepoint_depth(&self) -> usize {
    self.savepoint_depth
  }

  async fn commit(&mut self) -> VmResult<()> {
    self.commit_cnt += 1;
    Ok(())
  }

  async fn rollback(&mut self) -> VmResult<()> {
    self.rollback_cnt += 1;
    Ok(())
  }

  async fn emit_notice(&mut self, diagnostic: Diagnostic) -> VmResult<()> {
    self.notice_li.push(diagnostic.message.to_string());
    Ok(())
  }

  async fn checkpoint(&mut self) -> VmResult<()> {
    Ok(())
  }
}

impl MockHost {
  fn op_value(&mut self, op: &HostOp, arg_li: &[OwnedDatum]) -> OwnedDatum {
    match op {
      HostOp::CollectionGet => collection_get(arg_li),
      HostOp::CollectionSet => collection_set(arg_li),
      HostOp::CollectionCount => collection_count(arg_li),
      HostOp::CollectionAppend => collection_append(arg_li),
      HostOp::Like {
        case_insensitive,
        negated,
      } => like_eval(*case_insensitive, *negated, arg_li),
      HostOp::RecordGet(_) | HostOp::RecordSet(_) => {
        arg_li.first().cloned().unwrap_or(OwnedDatum::Null)
      }
      HostOp::Call { name, .. } => eval_func(name.as_str(), arg_li),
      HostOp::Sql(sql) => eval_function(sql.as_str()).unwrap_or(OwnedDatum::Null),
      HostOp::TriggerEvent(kind) => OwnedDatum::Bool(matches!(kind, TriggerEventKind::Inserting)),
      HostOp::BulkCollect { .. } | HostOp::BulkFetch { .. } | HostOp::Concat | HostOp::Format => {
        OwnedDatum::Null
      }
    }
  }

  fn bulk_eval(&mut self, has_limit: bool, sql: &str, arg_li: &[OwnedDatum]) -> OwnedDatum {
    let mut limit = usize::MAX;
    if has_limit
      && let Some(OwnedDatum::Int8(value)) = arg_li.first()
      && let Ok(value) = usize::try_from(*value)
    {
      limit = value;
    }
    let row_li = self.row_li_for(sql);
    let item_li: Vec<OwnedDatum> = row_li
      .iter()
      .take(limit)
      .filter_map(|row| row.first().cloned())
      .collect();
    pack_array(&item_li)
  }
}

fn eval_function(name: &str) -> Option<OwnedDatum> {
  match name {
    "SYSDATE" | "SYSTIMESTAMP" | "CURRENT_DATE" => Some(OwnedDatum::Text("2026-01-01".into())),
    "USER" => Some(OwnedDatum::Text("ANYDB".into())),
    "SQLERRM" => Some(OwnedDatum::Text("mock error".into())),
    "SQLCODE" => Some(OwnedDatum::Int8(0)),
    _ => None,
  }
}

fn eval_func(name: &str, arg_li: &[OwnedDatum]) -> OwnedDatum {
  match name {
    "ABS" => match arg_li.first() {
      Some(OwnedDatum::Int8(value)) => OwnedDatum::Int8(value.abs()),
      Some(OwnedDatum::Int4(value)) => OwnedDatum::Int4(value.abs()),
      _ => OwnedDatum::Null,
    },
    "UPPER" => match arg_li.first() {
      Some(OwnedDatum::Text(text)) => OwnedDatum::Text(text.to_uppercase()),
      _ => OwnedDatum::Null,
    },
    "LOWER" => match arg_li.first() {
      Some(OwnedDatum::Text(text)) => OwnedDatum::Text(text.to_lowercase()),
      _ => OwnedDatum::Null,
    },
    "NVL" | "COALESCE" => {
      let first = arg_li.first().cloned().unwrap_or(OwnedDatum::Null);
      if first.is_null() {
        arg_li.get(1).cloned().unwrap_or(OwnedDatum::Null)
      } else {
        first
      }
    }
    "MOD" => match (arg_li.first(), arg_li.get(1)) {
      (Some(OwnedDatum::Int8(left)), Some(OwnedDatum::Int8(right))) if *right != 0 => {
        OwnedDatum::Int8(left % right)
      }
      _ => OwnedDatum::Null,
    },
    _ => eval_function(name).unwrap_or(OwnedDatum::Null),
  }
}

fn like_eval(case_insensitive: bool, negated: bool, arg_li: &[OwnedDatum]) -> OwnedDatum {
  let (Some(OwnedDatum::Text(left)), Some(OwnedDatum::Text(right))) =
    (arg_li.first(), arg_li.get(1))
  else {
    return OwnedDatum::Null;
  };
  let left = left.to_string();
  let right = right.to_string();
  let (left, right) = if case_insensitive {
    (left.to_lowercase(), right.to_lowercase())
  } else {
    (left, right)
  };
  OwnedDatum::Bool(left.contains(&right) != negated)
}

fn collection_get(arg_li: &[OwnedDatum]) -> OwnedDatum {
  let (Some(OwnedDatum::Array(array)), Some(OwnedDatum::Int8(index))) =
    (arg_li.first(), arg_li.get(1))
  else {
    return OwnedDatum::Null;
  };
  let Ok(position) = usize::try_from(*index) else {
    return OwnedDatum::Null;
  };
  let Some(position) = position.checked_sub(1) else {
    return OwnedDatum::Null;
  };
  array
    .as_ref()
    .get_owned(position)
    .unwrap_or(OwnedDatum::Null)
}

fn collection_count(arg_li: &[OwnedDatum]) -> OwnedDatum {
  match arg_li.first() {
    Some(OwnedDatum::Array(array)) => {
      OwnedDatum::Int8(i64::try_from(array.as_ref().len()).unwrap_or(i64::MAX))
    }
    _ => OwnedDatum::Int8(0),
  }
}

fn collection_append(arg_li: &[OwnedDatum]) -> OwnedDatum {
  let Some(value) = arg_li.get(1) else {
    return OwnedDatum::Null;
  };
  let mut item_li = match arg_li.first() {
    Some(OwnedDatum::Array(array)) => {
      let reader = array.as_ref();
      (0..reader.len())
        .map(|index| reader.get_owned(index).unwrap_or(OwnedDatum::Null))
        .collect()
    }
    Some(OwnedDatum::Null) | None => Vec::new(),
    Some(_) => return OwnedDatum::Null,
  };
  item_li.push(value.clone());
  pack_array(&item_li)
}

fn collection_set(arg_li: &[OwnedDatum]) -> OwnedDatum {
  let (Some(OwnedDatum::Array(array)), Some(OwnedDatum::Int8(index)), Some(value)) =
    (arg_li.first(), arg_li.get(1), arg_li.get(2))
  else {
    return OwnedDatum::Null;
  };
  let Ok(position) = usize::try_from(*index) else {
    return OwnedDatum::Null;
  };
  let Some(position) = position.checked_sub(1) else {
    return OwnedDatum::Null;
  };
  let reader = array.as_ref();
  let mut item_li = Vec::with_capacity(reader.len());
  for item_index in 0..reader.len() {
    if item_index == position {
      item_li.push(value.clone());
    } else {
      item_li.push(reader.get_owned(item_index).unwrap_or(OwnedDatum::Null));
    }
  }
  pack_array(&item_li)
}

fn pack_array(item_li: &[OwnedDatum]) -> OwnedDatum {
  match SqlArray::from_owned_slice(SqlType::Int8, item_li) {
    Ok(array) => OwnedDatum::Array(array),
    Err(_) => OwnedDatum::Null,
  }
}

/// Text of one datum for assertions.
pub fn text(value: &OwnedDatum) -> String {
  match value {
    OwnedDatum::Null => String::from("NULL"),
    OwnedDatum::Bool(value) => value.to_string(),
    OwnedDatum::Int1(value) => value.to_string(),
    OwnedDatum::Int2(value) => value.to_string(),
    OwnedDatum::Int4(value) => value.to_string(),
    OwnedDatum::Int8(value) => value.to_string(),
    OwnedDatum::Int128(value) => value.to_string(),
    OwnedDatum::Uint1(value) => value.to_string(),
    OwnedDatum::Uint2(value) => value.to_string(),
    OwnedDatum::Uint4(value) => value.to_string(),
    OwnedDatum::Uint8(value) => value.to_string(),
    OwnedDatum::Uint128(value) => value.to_string(),
    OwnedDatum::Float4(value) => value.to_string(),
    OwnedDatum::Float8(value) => value.to_string(),
    OwnedDatum::Text(value) => value.to_string(),
    other => format!("{other:?}"),
  }
}

/// One integer row.
pub fn row(value: i64) -> Vec<OwnedDatum> {
  vec![OwnedDatum::Int8(value)]
}
