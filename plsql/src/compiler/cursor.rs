//! Cursor statement lowering and cursor-`FOR` loop construction.

use anydb_base::OwnedDatum;
use anydb_sql_vm::{
  ArithOp, CompareOp, DeclareStmt, Diagnostic, ExceptionHandler, ExceptionWhen, FetchCursorStmt,
  ForStmt, HandlerKind, HostOp, IfBranch, IfStmt, LoopStmt, OpenCursorStmt, RaiseStmt,
  RoutineBlock, RoutineExpr, RoutinePlace, RoutineStmt, SqlSource, SqlState, VarKind,
};

use super::{
  Bind, Compiler, CursorDef, HIDDEN, VarInfo, cursor_state_name, sql_rowcount_name,
  stmt::{assign, block_of, hidden_bool, hidden_int, hidden_null, push_rowcount_get},
};
use crate::{Error, Result};

impl Compiler<'_> {
  /// Parses `FOR rec IN (SELECT ...) LOOP`; the leading `(` is consumed.
  pub(crate) fn render_for_select(&mut self) -> Result<CursorDef> {
    let col_name_li = self.select_col_name_li()?;
    let rendered = self.render_query_paren()?;
    Ok(CursorDef {
      name: format!("{}fc:{}", HIDDEN, self.temp_cnt),
      sql: rendered.sql,
      arg_li: rendered.arg_li,
      col_name_li,
    })
  }

  /// Parses `FOR rec IN cursor LOOP`.
  pub(crate) fn compile_for_cursor(
    &mut self,
    body_li: &mut Vec<RoutineStmt>,
    decl_li: &mut Vec<DeclareStmt>,
    rec: &str,
    cursor: CursorDef,
    label: Option<String>,
  ) -> Result<()> {
    if cursor.col_name_li.is_empty() {
      return Err(Error::Unsupported(
        "cursor record without a known column list",
      ));
    }
    self.expect_word("LOOP")?;
    self.push_scope();
    let info = VarInfo {
      vm_name: rec.to_owned(),
      record_known: true,
      collection: false,
    };
    self.bind(rec.to_owned(), Bind::Var(info))?;
    let user_body = self.compile_body_until(&["END"])?;
    self.pop_scope();
    self.expect_word("END")?;
    self.expect_word("LOOP")?;
    if self.peek_name().is_some() {
      self.bump();
    }
    self.expect_symbol(";")?;
    let mut wrapper =
      self.build_cursor_loop(rec, &cursor, cursor.col_name_li.clone(), user_body, label);
    decl_li.append(&mut wrapper.decl_li);
    body_li.push(RoutineStmt::Block(Box::new(wrapper)));
    Ok(())
  }

  fn build_cursor_loop(
    &mut self,
    rec: &str,
    cursor: &CursorDef,
    field_li: Vec<String>,
    user_body: RoutineBlock,
    label: Option<String>,
  ) -> RoutineBlock {
    let open = cursor_state_name(&cursor.name, "open");
    let found = cursor_state_name(&cursor.name, "found");
    let count = cursor_state_name(&cursor.name, "count");
    let record_decl = DeclareStmt {
      name: rec.to_owned().into(),
      kind: VarKind::Record {
        field_li: field_li.iter().map(|name| name.as_str().into()).collect(),
      },
      value: None,
      constant: false,
      not_null: false,
    };
    let mut decl_li = vec![record_decl];
    if self.lookup_cursor(&cursor.name).is_none() {
      decl_li.push(hidden_bool(open.clone(), false));
      decl_li.push(hidden_null(found.clone()));
      decl_li.push(hidden_int(count.clone(), 0));
    }
    let into_li = field_li
      .iter()
      .map(|field| RoutinePlace::Field {
        base: Box::new(RoutinePlace::Variable(rec.to_owned().into())),
        field: field.as_str().into(),
      })
      .collect();
    let mut loop_body = vec![
      RoutineStmt::Block(Box::new(fetch_block(&cursor.name, into_li))),
      assign(&found, RoutineExpr::Found),
      increment_when(found.as_str(), count.as_str()),
      exit_when_not_found(found.as_str()),
    ];
    loop_body.extend(user_body.body_li);
    let loop_decl = user_body.decl_li;
    let body_li = vec![
      RoutineStmt::OpenCursor(Box::new(OpenCursorStmt {
        name: cursor.name.clone().into(),
        source: SqlSource::Static(cursor.sql.clone().into()),
        arg_li: cursor.arg_li.clone(),
      })),
      assign(&open, RoutineExpr::Constant(OwnedDatum::Bool(true))),
      assign(&found, RoutineExpr::Constant(OwnedDatum::Null)),
      assign(&count, RoutineExpr::Constant(OwnedDatum::Int8(0))),
      RoutineStmt::Loop(Box::new(LoopStmt {
        label: label.map(Into::into),
        body: Box::new(block_of(loop_decl, loop_body)),
      })),
      RoutineStmt::CloseCursor {
        name: cursor.name.clone().into(),
      },
      assign(&open, RoutineExpr::Constant(OwnedDatum::Bool(false))),
    ];
    RoutineBlock {
      label: None,
      decl_li,
      body_li,
      handler_li: Vec::new(),
    }
  }

  /// Parses `OPEN cursor [FOR query]`.
  pub(crate) fn compile_open(
    &mut self,
    body_li: &mut Vec<RoutineStmt>,
    _decl_li: &mut Vec<DeclareStmt>,
  ) -> Result<()> {
    self.expect_word("OPEN")?;
    let name = self.expect_name()?;
    let cursor = self
      .lookup_cursor(&name)
      .cloned()
      .ok_or_else(|| Error::UndefinedCursor(name.clone()))?;
    if self.at_symbol("(") {
      return Err(Error::Unsupported("cursor arguments"));
    }
    let (source, arg_li) = if self.eat_word("FOR") {
      let rendered = self.render_query()?;
      (SqlSource::Static(rendered.sql.into()), rendered.arg_li)
    } else {
      self.expect_symbol(";")?;
      (
        SqlSource::Static(cursor.sql.clone().into()),
        cursor.arg_li.clone(),
      )
    };
    body_li.push(RoutineStmt::OpenCursor(Box::new(OpenCursorStmt {
      name: name.clone().into(),
      source,
      arg_li,
    })));
    body_li.push(assign(
      &cursor_state_name(&name, "open"),
      RoutineExpr::Constant(OwnedDatum::Bool(true)),
    ));
    body_li.push(assign(
      &cursor_state_name(&name, "found"),
      RoutineExpr::Constant(OwnedDatum::Null),
    ));
    body_li.push(assign(
      &cursor_state_name(&name, "count"),
      RoutineExpr::Constant(OwnedDatum::Int8(0)),
    ));
    Ok(())
  }

  /// Parses `CLOSE cursor`.
  pub(crate) fn compile_close(&mut self, body_li: &mut Vec<RoutineStmt>) -> Result<()> {
    self.expect_word("CLOSE")?;
    let name = self.expect_name()?;
    if self.lookup_cursor(&name).is_none() {
      return Err(Error::UndefinedCursor(name));
    }
    self.expect_symbol(";")?;
    body_li.push(RoutineStmt::CloseCursor {
      name: name.clone().into(),
    });
    body_li.push(assign(
      &cursor_state_name(&name, "open"),
      RoutineExpr::Constant(OwnedDatum::Bool(false)),
    ));
    Ok(())
  }

  /// Parses `FETCH cursor INTO ...` and `FETCH ... BULK COLLECT`.
  pub(crate) fn compile_fetch(
    &mut self,
    body_li: &mut Vec<RoutineStmt>,
    decl_li: &mut Vec<DeclareStmt>,
  ) -> Result<()> {
    self.expect_word("FETCH")?;
    let name = self.expect_name()?;
    let cursor = self
      .lookup_cursor(&name)
      .cloned()
      .ok_or_else(|| Error::UndefinedCursor(name.clone()))?;
    if self.eat_word("BULK") {
      self.expect_word("COLLECT")?;
      return self.compile_bulk_fetch(body_li, decl_li, &cursor);
    }
    self.expect_word("INTO")?;
    let mut into_li = Vec::new();
    loop {
      into_li.push(self.parse_place(body_li, decl_li)?);
      if !self.eat_symbol(",") {
        break;
      }
    }
    self.expect_symbol(";")?;
    body_li.push(RoutineStmt::Block(Box::new(fetch_block(&name, into_li))));
    let found = cursor_state_name(&name, "found");
    let count = cursor_state_name(&name, "count");
    body_li.push(assign(&found, RoutineExpr::Found));
    body_li.push(increment_when(found.as_str(), &count));
    push_rowcount_get(body_li);
    Ok(())
  }

  /// Lowers `FETCH cursor BULK COLLECT INTO collection [LIMIT n]`.
  ///
  /// The rows are read from the cursor the VM opened, so repeated limited
  /// fetches advance through one row stream instead of re-running the query.
  /// A single-column cursor feeds a scalar collection; every fetch replaces the
  /// collection before the loop starts.
  fn compile_bulk_fetch(
    &mut self,
    body_li: &mut Vec<RoutineStmt>,
    decl_li: &mut Vec<DeclareStmt>,
    cursor: &CursorDef,
  ) -> Result<()> {
    self.expect_word("INTO")?;
    let coll = self.parse_place(body_li, decl_li)?;
    let RoutinePlace::Variable(coll_name) = &coll else {
      return Err(Error::Unsupported(
        "BULK COLLECT into a non-variable target",
      ));
    };
    let coll_name = coll_name.as_str().to_owned();
    let limit = if self.eat_word("LIMIT") {
      Some(self.parse_expr(body_li, decl_li)?)
    } else {
      None
    };
    self.expect_symbol(";")?;
    let [field] = cursor.col_name_li.as_slice() else {
      return Err(Error::Unsupported(
        "BULK COLLECT cursor must return exactly one column",
      ));
    };
    let field = field.clone();
    self.mark_collection(&coll_name);
    body_li.push(assign(&coll_name, RoutineExpr::Constant(OwnedDatum::Null)));
    let record = self.fresh_temp();
    decl_li.push(DeclareStmt {
      name: record.clone().into(),
      kind: VarKind::Record {
        field_li: vec![field.as_str().into()],
      },
      value: None,
      constant: false,
      not_null: false,
    });
    let mut loop_body = vec![RoutineStmt::Block(Box::new(fetch_exit_block(
      &cursor.name,
      &record,
      &field,
    )))];
    let updated = self.host_eval(
      HostOp::CollectionAppend,
      vec![
        RoutineExpr::Variable(coll_name.clone().into()),
        RoutineExpr::Field {
          base: Box::new(RoutineExpr::Variable(record.into())),
          field: field.as_str().into(),
        },
      ],
      &mut loop_body,
      decl_li,
    )?;
    loop_body.push(assign(&coll_name, updated));
    let body = block_of(Vec::new(), loop_body);
    match limit {
      Some(limit) => self.push_limited_bulk_loop(body_li, decl_li, limit, body),
      None => {
        body_li.push(RoutineStmt::Loop(Box::new(LoopStmt {
          label: None,
          body: Box::new(body),
        })));
        Ok(())
      }
    }?;
    self.finish_bulk(body_li, decl_li, &coll, Some(&cursor.name))
  }

  /// Emits the guarded `FOR 1..LIMIT` wrapper around one bulk fetch body.
  fn push_limited_bulk_loop(
    &mut self,
    body_li: &mut Vec<RoutineStmt>,
    decl_li: &mut Vec<DeclareStmt>,
    limit: RoutineExpr,
    body: RoutineBlock,
  ) -> Result<()> {
    let limit_name = self.fresh_temp();
    decl_li.push(DeclareStmt {
      name: limit_name.clone().into(),
      kind: VarKind::Scalar,
      value: None,
      constant: false,
      not_null: false,
    });
    body_li.push(assign(&limit_name, limit));
    let limit_expr = || RoutineExpr::Variable(limit_name.clone().into());
    body_li.push(raise_when(
      RoutineExpr::IsNull {
        expr: Box::new(limit_expr()),
        negated: false,
      },
      SqlState::NULL_VALUE_NOT_ALLOWED,
      "BULK COLLECT LIMIT cannot be NULL",
    ));
    body_li.push(raise_when(
      RoutineExpr::Compare {
        op: CompareOp::Lt,
        left: Box::new(limit_expr()),
        right: Box::new(RoutineExpr::Constant(OwnedDatum::Int8(0))),
      },
      SqlState::NUMERIC_OUT_OF_RANGE,
      "BULK COLLECT LIMIT cannot be negative",
    ));
    let var = self.fresh_temp();
    body_li.push(RoutineStmt::For(Box::new(ForStmt {
      label: None,
      var: var.into(),
      from: RoutineExpr::Constant(OwnedDatum::Int8(1)),
      to: limit_expr(),
      step: None,
      reverse: false,
      body: Box::new(body),
    })));
    Ok(())
  }

  /// Completes one bulk collect by setting `FOUND` and row counts.
  pub(crate) fn finish_bulk(
    &mut self,
    body_li: &mut Vec<RoutineStmt>,
    decl_li: &mut Vec<DeclareStmt>,
    coll: &RoutinePlace,
    cursor_name: Option<&str>,
  ) -> Result<()> {
    if let RoutinePlace::Variable(name) = coll {
      self.mark_collection(name.as_str());
    }
    let coll_expr = place_expr(coll);
    let count = self.host_eval(HostOp::CollectionCount, vec![coll_expr], body_li, decl_li)?;
    if let Some(cursor_name) = cursor_name {
      let found = cursor_state_name(cursor_name, "found");
      let row_count = cursor_state_name(cursor_name, "count");
      body_li.push(assign(
        &found,
        RoutineExpr::Compare {
          op: CompareOp::Gt,
          left: Box::new(count.clone()),
          right: Box::new(RoutineExpr::Constant(OwnedDatum::Int8(0))),
        },
      ));
      body_li.push(assign(&row_count, count.clone()));
    }
    body_li.push(assign(&sql_rowcount_name(), count));
    Ok(())
  }
}

/// Fetches one row and exits the enclosing loop when the cursor is exhausted.
fn fetch_exit_block(name: &str, record: &str, field: &str) -> RoutineBlock {
  RoutineBlock {
    label: None,
    decl_li: Vec::new(),
    body_li: vec![RoutineStmt::FetchCursor(Box::new(FetchCursorStmt {
      name: name.to_owned().into(),
      into_li: vec![RoutinePlace::Field {
        base: Box::new(RoutinePlace::Variable(record.to_owned().into())),
        field: field.to_owned().into(),
      }],
    }))],
    handler_li: vec![ExceptionHandler {
      kind: HandlerKind::Exit,
      when: ExceptionWhen::SqlState(SqlState::NO_DATA_FOUND),
      body: Box::new(block_of(
        Vec::new(),
        vec![RoutineStmt::Exit { label: None }],
      )),
    }],
  }
}

/// Raises `state` when `condition` holds.
fn raise_when(condition: RoutineExpr, state: SqlState, message: &'static str) -> RoutineStmt {
  RoutineStmt::If(Box::new(IfStmt {
    branch_li: vec![IfBranch {
      condition,
      body: Box::new(block_of(
        Vec::new(),
        vec![RoutineStmt::Raise(Box::new(RaiseStmt::exception(
          Diagnostic::new(state, message),
        )))],
      )),
    }],
    else_block: None,
  }))
}

fn fetch_block(name: &str, into_li: Vec<RoutinePlace>) -> RoutineBlock {
  RoutineBlock {
    label: None,
    decl_li: Vec::new(),
    body_li: vec![RoutineStmt::FetchCursor(Box::new(FetchCursorStmt {
      name: name.to_owned().into(),
      into_li,
    }))],
    handler_li: vec![ExceptionHandler {
      kind: HandlerKind::Exit,
      when: ExceptionWhen::SqlState(SqlState::NO_DATA_FOUND),
      body: Box::new(block_of(Vec::new(), Vec::new())),
    }],
  }
}

fn exit_when_not_found(found: &str) -> RoutineStmt {
  RoutineStmt::If(Box::new(IfStmt {
    branch_li: vec![IfBranch {
      condition: RoutineExpr::Not(Box::new(RoutineExpr::Variable(found.to_owned().into()))),
      body: Box::new(block_of(
        Vec::new(),
        vec![RoutineStmt::Exit { label: None }],
      )),
    }],
    else_block: None,
  }))
}

fn increment_when(found: &str, count: &str) -> RoutineStmt {
  RoutineStmt::If(Box::new(IfStmt {
    branch_li: vec![IfBranch {
      condition: RoutineExpr::Variable(found.to_owned().into()),
      body: Box::new(block_of(
        Vec::new(),
        vec![assign(
          count,
          RoutineExpr::Arithmetic {
            op: ArithOp::Add,
            left: Box::new(RoutineExpr::Variable(count.to_owned().into())),
            right: Box::new(RoutineExpr::Constant(OwnedDatum::Int8(1))),
          },
        )],
      )),
    }],
    else_block: None,
  }))
}

fn place_expr(place: &RoutinePlace) -> RoutineExpr {
  match place {
    RoutinePlace::Variable(name) => RoutineExpr::Variable(name.clone()),
    RoutinePlace::Field { base, field } => RoutineExpr::Field {
      base: Box::new(place_expr(base)),
      field: field.clone(),
    },
    RoutinePlace::Index { base, index } => RoutineExpr::Index {
      base: Box::new(place_expr(base)),
      index: index.clone(),
    },
  }
}
