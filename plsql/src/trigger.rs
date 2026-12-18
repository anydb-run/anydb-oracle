//! Oracle trigger descriptors and row-image execution.
//!
//! `CREATE TRIGGER` is lowered by the same PL/SQL compiler as an anonymous
//! block. `:NEW.col` and `:OLD.col` become hidden scalar variables that the
//! engine initializes from the fired row, and only a `BEFORE ... FOR EACH ROW`
//! trigger may write `:NEW`. The runtime below binds those variables, runs the
//! compiled block on the shared routine VM, and returns the rewritten row to
//! [`anydb_trigger::TriggerRunner`] unchanged in shape.

use anydb_base::{ColId, OwnedDatum};
use anydb_catalog::TableMeta;
use anydb_sql_dialect::OracleDialect;
use anydb_sql_vm::{
  Diagnostic, Error as VmError, HostOp, Result as VmResult, RoutineBlock, RoutineHostSpi,
  RoutineOutput, RoutineVm, TriggerEventKind,
};
use anydb_trigger::{Event, EventSet, Level, RowImage, RowView, Timing, TriggerMeta};

use crate::{Error, Result, compile::CompiledBlock, compiler::HIDDEN, run};

/// Hidden name of one row column.
#[must_use]
pub fn row_var_name(space: &str, col: &str) -> String {
  format!("{HIDDEN}trg:{space}:{col}")
}

/// One row column bound into a hidden trigger variable.
#[derive(Debug, Clone)]
pub struct RowBind {
  /// Hidden VM variable name.
  pub var: String,
  /// Folded column name.
  pub col: String,
}

/// Hidden capture slot receiving one rewritten `NEW` column.
pub(crate) fn capture_name(col: &str) -> String {
  format!("{HIDDEN}trg:cap:{col}")
}

/// One compiled Oracle trigger.
#[derive(Debug, Clone)]
pub struct CompiledTrigger {
  /// Folded trigger name.
  pub name: String,
  /// Folded target table name.
  pub table: String,
  /// `BEFORE`, `AFTER` or `INSTEAD OF`.
  pub timing: Timing,
  /// Statement or row granularity.
  pub level: Level,
  /// Watched events.
  pub event_set: EventSet,
  /// `UPDATE OF` columns, folded.
  pub update_col_li: Vec<String>,
  /// `REFERENCING OLD AS ...` alias, default `OLD`.
  pub old_alias: String,
  /// `REFERENCING NEW AS ...` alias, default `NEW`.
  pub new_alias: String,
  /// `:NEW` columns referenced by the body.
  pub new_bind_li: Vec<RowBind>,
  /// `:OLD` columns referenced by the body.
  pub old_bind_li: Vec<RowBind>,
  /// Capture slots written back into the rewritten row.
  pub capture_li: Vec<(String, String)>,
  /// `WHEN (...)` source text, used by the runner for dispatch.
  pub when_text: Option<String>,
  /// Prebuilt `WHEN` predicate block, immutable across firings.
  pub when_block: Option<RoutineBlock>,
  /// Compiled body with capture statements injected once.
  pub block: CompiledBlock,
}

impl CompiledTrigger {
  /// Builds the catalog descriptor without resolving `UPDATE OF` columns.
  #[must_use]
  pub fn meta(&self) -> TriggerMeta {
    let mut meta = TriggerMeta::new(
      &self.name,
      self.timing,
      self.level,
      self.event_set,
      &self.name,
    );
    meta.when_expr = self.when_text.as_deref().map(Into::into);
    meta
  }

  /// Builds the catalog descriptor, resolving `UPDATE OF` names to columns.
  #[must_use]
  pub fn meta_for(&self, table: &TableMeta) -> TriggerMeta {
    let mut meta = self.meta();
    meta.update_col_li = self
      .update_col_li
      .iter()
      .filter_map(|name| col_id_of(table, name))
      .collect();
    meta
  }

  /// Runs one row-level firing and returns the possibly rewritten `NEW` row.
  pub async fn run_row<H: RoutineHostSpi>(
    &self,
    host: &mut H,
    table: &TableMeta,
    event: Event,
    view: RowView<'_>,
    target_col_li: &[ColId],
  ) -> Result<Option<RowImage>> {
    let mut vm = RoutineVm::<EventHost<'_, H>, OracleDialect>::with_dialect(EventHost {
      inner: host,
      event,
      table,
      old: view.old,
      new: view.new,
      target_col_li,
    });
    bind_rows(&mut vm, &self.new_bind_li, table, view.new)?;
    bind_rows(&mut vm, &self.old_bind_li, table, view.old)?;
    for (_, capture) in &self.capture_li {
      run::declare(&mut vm, capture, OwnedDatum::Null, false, false)?;
    }
    vm.run(&self.block.block).await?;
    let mut rewritten = view.new.cloned();
    if let Some(row) = &mut rewritten {
      for (bind, (_, capture)) in self.new_bind_li.iter().zip(&self.capture_li) {
        if let Some(value) = run::read_var(&vm, capture) {
          write_col(table, &bind.col, row, value)?;
        }
      }
    }
    Ok(match (event, rewritten) {
      (Event::Delete, _) => view.old.cloned(),
      (_, Some(row)) => Some(row),
      (_, None) => view.old.cloned(),
    })
  }

  /// Runs one statement-level firing.
  pub async fn run_statement<H: RoutineHostSpi>(
    &self,
    host: &mut H,
    table: &TableMeta,
    event: Event,
  ) -> Result<()> {
    let mut vm = RoutineVm::<EventHost<'_, H>, OracleDialect>::with_dialect(EventHost {
      inner: host,
      event,
      table,
      old: None,
      new: None,
      target_col_li: &[],
    });
    vm.run(&self.block.block).await?;
    Ok(())
  }

  /// Evaluates the `WHEN (...)` predicate against one firing.
  ///
  /// The event is inferred from the present row images: no old row is an
  /// `INSERT`, no new row is a `DELETE`, and both are an `UPDATE`.
  pub async fn eval_when<H: RoutineHostSpi>(
    &self,
    host: &mut H,
    table: &TableMeta,
    old: Option<&RowImage>,
    new: Option<&RowImage>,
  ) -> Result<bool> {
    self.eval_when_with_target(host, table, old, new, &[]).await
  }

  /// Evaluates `WHEN (...)` with the statement's `SET` column list.
  ///
  /// `UPDATING(col)` follows Oracle's rule: the column is considered updated
  /// when it appears in the `SET` list, even if its value did not change.
  pub async fn eval_when_with_target<H: RoutineHostSpi>(
    &self,
    host: &mut H,
    table: &TableMeta,
    old: Option<&RowImage>,
    new: Option<&RowImage>,
    target_col_li: &[ColId],
  ) -> Result<bool> {
    let Some(block) = &self.when_block else {
      return Ok(true);
    };
    let event = match (old.is_some(), new.is_some()) {
      (false, true) => Event::Insert,
      (true, false) => Event::Delete,
      _ => Event::Update,
    };
    let mut vm = RoutineVm::<EventHost<'_, H>, OracleDialect>::with_dialect(EventHost {
      inner: host,
      event,
      table,
      old,
      new,
      target_col_li,
    });
    bind_rows(&mut vm, &self.new_bind_li, table, new)?;
    bind_rows(&mut vm, &self.old_bind_li, table, old)?;
    match vm.run(block).await? {
      RoutineOutput::Scalar(OwnedDatum::Bool(value)) => Ok(value),
      RoutineOutput::Scalar(OwnedDatum::Null) => Ok(false),
      _ => Err(Error::Vm(VmError::NotBoolean)),
    }
  }
}

/// Declares one row image's referenced columns in the VM root scope.
fn bind_rows<H: RoutineHostSpi, D: anydb_sql_dialect::SqlDialect>(
  vm: &mut RoutineVm<H, D>,
  bind_li: &[RowBind],
  table: &TableMeta,
  row: Option<&RowImage>,
) -> Result<()> {
  for bind in bind_li {
    let value = row_value(table, row, &bind.col);
    run::declare(vm, &bind.var, value, false, false)?;
  }
  Ok(())
}

impl<H: RoutineHostSpi> EventHost<'_, H> {
  fn event_value(&self, kind: TriggerEventKind, col: Option<&OwnedDatum>) -> bool {
    match kind {
      TriggerEventKind::Inserting => self.event == Event::Insert,
      TriggerEventKind::Deleting => self.event == Event::Delete,
      TriggerEventKind::Updating => {
        let Some(OwnedDatum::Text(col)) = col else {
          return self.event == Event::Update;
        };
        if self.event != Event::Update {
          return false;
        }
        let Some(col_id) = col_id_of(self.table, col.as_str()) else {
          return false;
        };
        if !self.target_col_li.is_empty() {
          return self.target_col_li.contains(&col_id);
        }
        let before = row_value(self.table, self.old, col.as_str());
        let after = row_value(self.table, self.new, col.as_str());
        before != after
      }
    }
  }
}

fn row_value(table: &TableMeta, row: Option<&RowImage>, name: &str) -> OwnedDatum {
  let (Some(row), Some(index)) = (row, col_ordinal(table, name)) else {
    return OwnedDatum::Null;
  };
  row.val_li.get(index).cloned().unwrap_or(OwnedDatum::Null)
}

fn write_col(table: &TableMeta, name: &str, row: &mut RowImage, value: OwnedDatum) -> Result<()> {
  let Some(index) = col_ordinal(table, name) else {
    return Err(Error::UndefinedName(name.to_owned()));
  };
  let Some(slot) = row.val_li.get_mut(index) else {
    return Err(Error::Unsupported(
      "trigger row is shorter than the table shape",
    ));
  };
  *slot = value;
  Ok(())
}

fn col_ordinal(table: &TableMeta, name: &str) -> Option<usize> {
  table
    .column_li
    .iter()
    .position(|column| column.name.eq_ignore_ascii_case(name))
}

fn col_id_of(table: &TableMeta, name: &str) -> Option<ColId> {
  col_ordinal(table, name).and_then(|index| table.column_li.get(index).map(|column| column.col_id))
}

/// Host wrapper answering trigger event predicates for one firing.
struct EventHost<'a, H: RoutineHostSpi> {
  inner: &'a mut H,
  event: Event,
  table: &'a TableMeta,
  old: Option<&'a RowImage>,
  new: Option<&'a RowImage>,
  target_col_li: &'a [ColId],
}

impl<H: RoutineHostSpi> RoutineHostSpi for EventHost<'_, H> {
  type Cursor = H::Cursor;
  type Plan = H::Plan;

  async fn prepare(&mut self, sql: &str, arg_li: &[OwnedDatum]) -> VmResult<Self::Plan> {
    self.inner.prepare(sql, arg_li).await
  }

  async fn exec_plan(&mut self, plan: &Self::Plan) -> VmResult<u64> {
    self.inner.exec_plan(plan).await
  }

  async fn open_cursor_plan(&mut self, plan: Self::Plan) -> VmResult<Self::Cursor> {
    self.inner.open_cursor_plan(plan).await
  }

  async fn exec_sql(&mut self, sql: &str, arg_li: &[OwnedDatum]) -> VmResult<u64> {
    self.inner.exec_sql(sql, arg_li).await
  }

  async fn open_cursor(&mut self, sql: &str, arg_li: &[OwnedDatum]) -> VmResult<Self::Cursor> {
    self.inner.open_cursor(sql, arg_li).await
  }

  async fn close_cursor(&mut self, cursor: Self::Cursor) -> VmResult<()> {
    self.inner.close_cursor(cursor).await
  }

  async fn eval_host_op(&mut self, op: &HostOp, arg_li: &[OwnedDatum]) -> VmResult<OwnedDatum> {
    if let HostOp::TriggerEvent(kind) = op {
      let value = self.event_value(*kind, arg_li.first());
      return Ok(OwnedDatum::Bool(value));
    }
    self.inner.eval_host_op(op, arg_li).await
  }

  async fn exec_host_op(
    &mut self,
    op: &HostOp,
    arg_li: &[OwnedDatum],
  ) -> VmResult<Vec<OwnedDatum>> {
    self.inner.exec_host_op(op, arg_li).await
  }

  async fn push_savepoint(&mut self) -> VmResult<()> {
    self.inner.push_savepoint().await
  }

  async fn release_savepoint(&mut self) -> VmResult<()> {
    self.inner.release_savepoint().await
  }

  async fn rollback_savepoint(&mut self) -> VmResult<()> {
    self.inner.rollback_savepoint().await
  }

  fn savepoint_depth(&self) -> usize {
    self.inner.savepoint_depth()
  }

  async fn commit(&mut self) -> VmResult<()> {
    self.inner.commit().await
  }

  async fn rollback(&mut self) -> VmResult<()> {
    self.inner.rollback().await
  }

  async fn emit_notice(&mut self, diagnostic: Diagnostic) -> VmResult<()> {
    self.inner.emit_notice(diagnostic).await
  }

  async fn checkpoint(&mut self) -> VmResult<()> {
    self.inner.checkpoint().await
  }
}
