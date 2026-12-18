//! `CREATE TRIGGER` parsing and `:NEW`/`:OLD` name resolution.
//!
//! The trigger clause is parsed before the body, which is then lowered by the
//! ordinary block compiler while a [`TriggerCtx`] records every row reference.
//! Recorded references become hidden declarations that the runtime binds to
//! the fired row images; event predicates lower to typed host operations.

use anydb_base::OwnedDatum;
use anydb_sql_vm::{
  DeclareStmt, HostOp, RoutineBlock, RoutineExpr, RoutinePlace, RoutineStmt, TriggerEventKind,
};
use anydb_trigger::{Event, EventSet, Level, Timing};
use ihash::{HashSet, HashSetExt};

use super::{Compiler, expr::host_expr};
use crate::{
  Error, Result,
  compile::CompiledBlock,
  lex::{TokenKind, decode_string},
  run,
  trigger::{CompiledTrigger, RowBind, capture_name, row_var_name},
};

/// Compile-time trigger context.
pub(crate) struct TriggerCtx {
  /// `REFERENCING NEW AS ...` alias.
  pub(crate) new_alias: String,
  /// `REFERENCING OLD AS ...` alias.
  pub(crate) old_alias: String,
  /// Firing timing.
  pub(crate) timing: Timing,
  /// Firing granularity.
  pub(crate) level: Level,
  /// Watched events.
  pub(crate) event_set: EventSet,
  /// Whether the `WHEN` clause is being parsed.
  pub(crate) when_mode: bool,
  /// Referenced `NEW` columns.
  pub(crate) new_col_li: HashSet<String>,
  /// Referenced `OLD` columns.
  pub(crate) old_col_li: HashSet<String>,
}

impl TriggerCtx {
  fn new(
    timing: Timing,
    level: Level,
    event_set: EventSet,
    old_alias: String,
    new_alias: String,
  ) -> Self {
    Self {
      new_alias,
      old_alias,
      timing,
      level,
      event_set,
      when_mode: false,
      new_col_li: HashSet::new(),
      old_col_li: HashSet::new(),
    }
  }

  fn space_of(&self, name: &str) -> Option<&'static str> {
    if name == self.new_alias || name == "NEW" {
      Some("NEW")
    } else if name == self.old_alias || name == "OLD" {
      Some("OLD")
    } else {
      None
    }
  }

  fn record(&mut self, space: &str, col: &str) {
    if space == "NEW" {
      self.new_col_li.insert(col.to_owned());
    } else {
      self.old_col_li.insert(col.to_owned());
    }
  }
}

/// One parsed `WHEN (...)` clause.
struct WhenClause {
  text: Option<String>,
  expr: Option<RoutineExpr>,
  prelude_li: Vec<RoutineStmt>,
  decl_li: Vec<DeclareStmt>,
}

impl Compiler<'_> {
  /// Parses one `CREATE [OR REPLACE] TRIGGER` unit.
  pub(crate) fn compile_trigger(&mut self) -> Result<CompiledTrigger> {
    self.skip_create();
    self.expect_word("TRIGGER")?;
    let name = self.expect_name()?;
    let timing = if self.eat_word("BEFORE") {
      Timing::Before
    } else if self.eat_word("AFTER") {
      Timing::After
    } else if self.eat_word("INSTEAD") {
      self.expect_word("OF")?;
      Timing::InsteadOf
    } else {
      return Err(self.syntax("expected BEFORE, AFTER or INSTEAD OF"));
    };
    let (event_set, update_col_li) = self.parse_trigger_event()?;
    self.expect_word("ON")?;
    let table = self.parse_qualified_name()?;
    let (old_alias, new_alias) = self.parse_trigger_referencing()?;
    let level = if self.eat_word("FOR") {
      self.expect_word("EACH")?;
      self.expect_word("ROW")?;
      Level::Row
    } else {
      Level::Statement
    };
    if timing == Timing::InsteadOf && level == Level::Statement {
      return Err(self.syntax("INSTEAD OF triggers must be FOR EACH ROW"));
    }
    if level == Level::Statement && (old_alias != "OLD" || new_alias != "NEW") {
      return Err(self.syntax("REFERENCING is only valid in a FOR EACH ROW trigger"));
    }
    if !update_col_li.is_empty() && event_set.len() != 1 {
      return Err(self.syntax("UPDATE OF cannot be combined with other events"));
    }
    self.trigger = Some(TriggerCtx::new(
      timing,
      level,
      event_set,
      old_alias.clone(),
      new_alias.clone(),
    ));
    let when = self.parse_trigger_when(level)?;
    let declare_section = self.eat_word("DECLARE");
    let (mut block, autonomous) = self.compile_block_scoped(true, declare_section, Some(&name))?;
    self.expect_eof()?;
    let ctx = self
      .trigger
      .take()
      .ok_or_else(|| Error::Unsupported("trigger context"))?;
    // Row variables live in the VM root scope, so user initializers still
    // resolve them through the lexical chain without a per-firing block clone.
    let new_bind_li = row_bind_li("NEW", ctx.new_col_li);
    let old_bind_li = row_bind_li("OLD", ctx.old_col_li);
    let capture_li: Vec<(String, String)> = new_bind_li
      .iter()
      .map(|bind| (bind.var.clone(), capture_name(&bind.col)))
      .collect();
    // Capture statements are loop-invariant, so inject them once.
    run::append_capture(&mut block, &capture_li);
    let WhenClause {
      text,
      expr,
      prelude_li,
      decl_li,
    } = when;
    let when_block = expr.map(|expr| {
      let mut body_li = prelude_li;
      body_li.push(RoutineStmt::Return(Some(Box::new(expr))));
      RoutineBlock {
        label: None,
        decl_li,
        body_li,
        handler_li: Vec::new(),
      }
    });
    Ok(CompiledTrigger {
      name,
      table,
      timing,
      level,
      event_set,
      update_col_li,
      old_alias,
      new_alias,
      new_bind_li,
      old_bind_li,
      capture_li,
      when_text: text,
      when_block,
      block: CompiledBlock { block, autonomous },
    })
  }

  fn parse_trigger_event(&mut self) -> Result<(EventSet, Vec<String>)> {
    let mut event_set = EventSet::EMPTY;
    let mut update_col_li = Vec::new();
    loop {
      if self.eat_word("INSERT") {
        event_set = event_set.union(EventSet::INSERT);
      } else if self.eat_word("UPDATE") {
        event_set = event_set.union(EventSet::UPDATE);
        if self.eat_word("OF") {
          loop {
            update_col_li.push(self.expect_name()?);
            if !self.eat_symbol(",") {
              break;
            }
          }
        }
      } else if self.eat_word("DELETE") {
        event_set = event_set.union(EventSet::DELETE);
      } else {
        return Err(self.syntax("expected INSERT, UPDATE or DELETE"));
      }
      if !self.eat_word("OR") {
        break;
      }
    }
    if event_set.is_empty() {
      return Err(self.syntax("trigger must watch at least one event"));
    }
    Ok((event_set, update_col_li))
  }

  fn parse_trigger_referencing(&mut self) -> Result<(String, String)> {
    let mut old_alias = String::from("OLD");
    let mut new_alias = String::from("NEW");
    if !self.eat_word("REFERENCING") {
      return Ok((old_alias, new_alias));
    }
    loop {
      if self.eat_word("OLD") {
        self.expect_word("AS")?;
        old_alias = self.expect_name()?;
      } else if self.eat_word("NEW") {
        self.expect_word("AS")?;
        new_alias = self.expect_name()?;
      } else if self.eat_word("PARENT") {
        self.expect_word("AS")?;
        let _ = self.expect_name()?;
      } else {
        break;
      }
    }
    Ok((old_alias, new_alias))
  }

  fn parse_trigger_when(&mut self, level: Level) -> Result<WhenClause> {
    if !self.eat_word("WHEN") {
      return Ok(WhenClause {
        text: None,
        expr: None,
        prelude_li: Vec::new(),
        decl_li: Vec::new(),
      });
    }
    if level != Level::Row {
      return Err(self.syntax("WHEN is only valid in a FOR EACH ROW trigger"));
    }
    self.expect_symbol("(")?;
    let start = self.cur().pos;
    if let Some(ctx) = &mut self.trigger {
      ctx.when_mode = true;
    }
    let mut prelude_li = Vec::new();
    let mut decl_li = Vec::new();
    let expr = self.parse_expr(&mut prelude_li, &mut decl_li)?;
    if let Some(ctx) = &mut self.trigger {
      ctx.when_mode = false;
    }
    let end = self.cur().pos;
    let text = self
      .src
      .get(start..end)
      .unwrap_or_default()
      .trim()
      .to_owned();
    self.expect_symbol(")")?;
    Ok(WhenClause {
      text: Some(text),
      expr: Some(expr),
      prelude_li,
      decl_li,
    })
  }

  fn parse_qualified_name(&mut self) -> Result<String> {
    let mut name = self.expect_name()?;
    while self.eat_symbol(".") {
      name.push('.');
      name.push_str(&self.expect_name()?);
    }
    Ok(name)
  }

  /// Consumes `:space.column` and records the referenced row value.
  pub(crate) fn consume_trigger_ref(&mut self) -> Result<RoutineExpr> {
    self.expect_symbol(":")?;
    let space = self.expect_name()?;
    self.expect_symbol(".")?;
    let col = self.expect_name()?;
    self.row_ref_expr(&space, &col)
  }

  /// Records and returns one row-value variable.
  pub(crate) fn row_ref_expr(&mut self, space: &str, col: &str) -> Result<RoutineExpr> {
    let Some(ctx) = &mut self.trigger else {
      return Err(Error::TriggerRefOutside);
    };
    if ctx.level == Level::Statement {
      return Err(Error::TriggerRowRefStatement);
    }
    let resolved = ctx
      .space_of(space)
      .ok_or_else(|| Error::UndefinedName(space.to_owned()))?;
    ctx.record(resolved, col);
    Ok(RoutineExpr::Variable(row_var_name(resolved, col).into()))
  }

  /// Parses one assignment target beginning with `:NEW` or `:OLD`.
  pub(crate) fn trigger_place(&mut self) -> Result<RoutinePlace> {
    self.expect_symbol(":")?;
    let space = self.expect_name()?;
    self.expect_symbol(".")?;
    let col = self.expect_name()?;
    let Some(ctx) = &mut self.trigger else {
      return Err(Error::TriggerRefOutside);
    };
    if ctx.level == Level::Statement {
      return Err(Error::TriggerRowRefStatement);
    }
    let resolved = ctx
      .space_of(&space)
      .ok_or_else(|| Error::UndefinedName(space.to_owned()))?;
    if resolved == "OLD" {
      return Err(Error::TriggerOldImmutable);
    }
    if ctx.timing != Timing::Before
      || ctx.level != Level::Row
      || (!ctx.event_set.has(Event::Insert) && !ctx.event_set.has(Event::Update))
    {
      return Err(Error::TriggerNewImmutable);
    }
    ctx.record(resolved, &col);
    Ok(RoutinePlace::Variable(row_var_name(resolved, &col).into()))
  }

  /// Resolves a trigger event predicate or an unprefixed `WHEN` row reference.
  pub(crate) fn trigger_named_expr(&mut self, name: &str) -> Result<Option<RoutineExpr>> {
    let Some(ctx) = &self.trigger else {
      return Ok(None);
    };
    let when_mode = ctx.when_mode;
    let space = ctx.space_of(name);
    if name == "INSERTING" {
      return Ok(Some(trigger_event_expr(TriggerEventKind::Inserting)));
    }
    if name == "DELETING" {
      return Ok(Some(trigger_event_expr(TriggerEventKind::Deleting)));
    }
    if name == "UPDATING" {
      if self.eat_symbol("(") {
        let col = if matches!(self.cur().kind, TokenKind::Str) {
          let raw = self.bump().text;
          decode_string(raw).to_ascii_uppercase()
        } else {
          self.expect_name()?
        };
        self.expect_symbol(")")?;
        return Ok(Some(host_expr(
          HostOp::TriggerEvent(TriggerEventKind::Updating),
          vec![RoutineExpr::Constant(OwnedDatum::Text(col.into()))],
        )));
      }
      return Ok(Some(trigger_event_expr(TriggerEventKind::Updating)));
    }
    if !when_mode {
      return Ok(None);
    }
    let Some(space) = space else {
      return Ok(None);
    };
    if !self.eat_symbol(".") {
      return Ok(None);
    }
    let col = self.expect_name()?;
    self.row_ref_expr(space, &col).map(Some)
  }
}

/// Precomputes the hidden variable bindings for one row image.
fn row_bind_li(space: &str, col_li: HashSet<String>) -> Vec<RowBind> {
  col_li
    .into_iter()
    .map(|col| RowBind {
      var: row_var_name(space, &col),
      col,
    })
    .collect()
}

fn trigger_event_expr(kind: TriggerEventKind) -> RoutineExpr {
  host_expr(HostOp::TriggerEvent(kind), Vec::new())
}
