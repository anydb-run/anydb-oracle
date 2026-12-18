//! Declarations, parameter lists, cursors, pragmas and exception handlers.

use anydb_base::OwnedDatum;
use anydb_oracle_err::{lookup_ora, validate_pragma_exception_init};
use anydb_sql_vm::{
  DeclareStmt, ExceptionHandler, ExceptionWhen, HandlerKind, RoutineBlock, RoutineExpr, SqlState,
  VarKind,
};

use super::{Bind, Compiler, CursorDef, TypeShape, VarInfo, cursor_state_name, param_var_name};
use crate::{
  Error, Result,
  builtin::LobKind,
  compile::{Param, ParamMode},
  lex::TokenKind,
};

impl Compiler<'_> {
  /// Parses the declaration section of a block until `BEGIN`.
  pub(crate) fn parse_decl_li(&mut self, decl_li: &mut Vec<DeclareStmt>) -> Result<()> {
    while !self.at_word("BEGIN") {
      if self.eof() {
        return Err(self.syntax("declaration section is not terminated by BEGIN"));
      }
      self.parse_decl(decl_li)?;
    }
    Ok(())
  }

  pub(crate) fn parse_decl(&mut self, decl_li: &mut Vec<DeclareStmt>) -> Result<()> {
    if self.eat_word("PRAGMA") {
      return self.parse_pragma();
    }
    if self.eat_word("CURSOR") {
      return self.parse_cursor(decl_li);
    }
    if self.at_word("TYPE") {
      return self.parse_type_decl();
    }
    if matches!(self.cur().kind, TokenKind::Word | TokenKind::Quoted)
      && self.peek_word(1, "EXCEPTION")
    {
      let name = self.expect_name()?;
      self.expect_word("EXCEPTION")?;
      self.expect_symbol(";")?;
      return self.bind(name, Bind::Exception(SqlState::ORACLE_PROGRAM_ERROR));
    }
    let (name, decl, info) = self.parse_variable_decl()?;
    decl_li.push(decl);
    self.bind(name, Bind::Var(info))
  }

  pub(crate) fn parse_variable_decl(&mut self) -> Result<(String, DeclareStmt, VarInfo)> {
    let name = self.expect_name()?;
    let constant = self.eat_word("CONSTANT");
    let type_name = self.peek_name();
    let shape = self.parse_type_shape(Some(&name))?;
    match type_name.as_deref().and_then(lob_kind_of) {
      Some(kind) => {
        self.lob_var_li.insert(name.clone(), kind);
      }
      None => {
        self.lob_var_li.remove(&name);
      }
    }
    let mut not_null = false;
    if self.eat_word("NOT") {
      self.expect_word("NULL")?;
      not_null = true;
    }
    let value = if self.eat_symbol(":=") || self.eat_word("DEFAULT") {
      let mut prelude = Vec::new();
      let mut temp_decl = Vec::new();
      let expr = self.parse_expr(&mut prelude, &mut temp_decl)?;
      if !prelude.is_empty() {
        return Err(Error::Unsupported("host expression in a declaration"));
      }
      Some(expr)
    } else {
      None
    };
    self.expect_symbol(";")?;
    let decl = DeclareStmt {
      name: name.clone().into(),
      kind: shape.kind.clone(),
      value,
      constant,
      not_null,
    };
    let info = VarInfo {
      vm_name: name.clone(),
      record_known: shape.record_known,
      collection: shape.collection,
    };
    Ok((name, decl, info))
  }

  /// Parses one datatype and returns its storage shape.
  ///
  /// `name` is the variable being declared, when known, so an opaque
  /// `%ROWTYPE` can recover a field list from `name.field` accesses that were
  /// pre-scanned over the token stream.
  pub(crate) fn parse_type_shape(&mut self, name: Option<&str>) -> Result<TypeShape> {
    let first = self.expect_name()?;
    if self.eat_symbol(".") {
      let _column = self.expect_name()?;
    }
    if self.eat_symbol("%") {
      let attr = self.expect_name()?;
      if attr == "ROWTYPE" {
        if let Some(cursor) = self.lookup_cursor(&first) {
          let field_li = cursor
            .col_name_li
            .iter()
            .map(|name| name.as_str().into())
            .collect();
          return Ok(TypeShape {
            kind: VarKind::Record { field_li },
            record_known: true,
            collection: false,
            rowtype: true,
          });
        }
        return Ok(self.record_shape(name, true));
      }
      if attr == "TYPE" {
        return Ok(TypeShape {
          kind: VarKind::Scalar,
          record_known: false,
          collection: false,
          rowtype: false,
        });
      }
      return Err(self.syntax("expected TYPE or ROWTYPE after `%`"));
    }
    if self.eat_symbol("(") {
      self.skip_balanced_paren()?;
    }
    if let Some(shape) = self.type_li.get(&first) {
      return Ok(shape.clone());
    }
    match first.as_str() {
      "RECORD" => Ok(self.record_shape(name, false)),
      "BOOLEAN" | "PLS_INTEGER" | "BINARY_INTEGER" | "NATURAL" | "POSITIVE" | "SIMPLE_INTEGER" => {
        Ok(TypeShape {
          kind: VarKind::Scalar,
          record_known: false,
          collection: false,
          rowtype: false,
        })
      }
      _ => Ok(TypeShape {
        kind: VarKind::Scalar,
        record_known: false,
        collection: false,
        rowtype: false,
      }),
    }
  }

  /// Builds the shape of a record declaration with an unknown column list.
  fn record_shape(&self, name: Option<&str>, rowtype: bool) -> TypeShape {
    match name.and_then(|name| self.record_field_li(name)) {
      Some(field_li) => TypeShape {
        kind: VarKind::Record {
          field_li: field_li.iter().map(|field| field.as_str().into()).collect(),
        },
        record_known: true,
        collection: false,
        rowtype,
      },
      // An opaque record is stored as a scalar so the host can own its
      // representation; a VM record with no fields would reject every access.
      None => TypeShape {
        kind: VarKind::Scalar,
        record_known: false,
        collection: false,
        rowtype,
      },
    }
  }

  fn skip_balanced_paren(&mut self) -> Result<()> {
    let mut depth = 1u32;
    while depth > 0 {
      if self.eof() {
        return Err(self.syntax("unterminated type modifier"));
      }
      if self.eat_symbol("(") {
        depth = depth.saturating_add(1);
      } else if self.eat_symbol(")") {
        depth = depth.saturating_sub(1);
      } else {
        self.bump();
      }
    }
    Ok(())
  }

  /// Consumes one return type and renders its raw text.
  pub(crate) fn parse_type_text(&mut self) -> Result<String> {
    let mut text = String::new();
    let mut depth = 0u32;
    loop {
      let token = self.cur();
      if depth == 0
        && (token.kind == TokenKind::Eof
          || self.at_word("IS")
          || self.at_word("AS")
          || self.at_word("AUTHID")
          || self.at_word("DETERMINISTIC")
          || self.at_word("PIPELINED")
          || self.at_word("RESULT_CACHE")
          || self.at_symbol(";"))
      {
        break;
      }
      if token.kind == TokenKind::Symbol {
        match token.text {
          "(" => depth = depth.saturating_add(1),
          ")" => depth = depth.saturating_sub(1),
          ";" if depth == 0 => break,
          _ => {}
        }
      }
      if !text.is_empty() {
        text.push(' ');
      }
      text.push_str(self.raw(token));
      self.bump();
    }
    if text.is_empty() {
      return Err(self.syntax("expected a datatype"));
    }
    Ok(text)
  }

  pub(crate) fn parse_type_decl(&mut self) -> Result<()> {
    self.expect_word("TYPE")?;
    let name = self.expect_name()?;
    self.expect_word("IS")?;
    if self.eat_word("TABLE") {
      self.expect_word("OF")?;
      self.parse_type_shape(None)?;
      if self.eat_word("INDEX") {
        self.expect_word("BY")?;
        self.parse_type_shape(None)?;
      }
      self.expect_symbol(";")?;
      self.type_li.insert(
        name,
        TypeShape {
          kind: VarKind::Array,
          record_known: false,
          collection: true,
          rowtype: false,
        },
      );
      return Ok(());
    }
    if self.eat_word("VARRAY") {
      if self.eat_symbol("(") {
        self.skip_balanced_paren()?;
      }
      self.expect_word("OF")?;
      self.parse_type_shape(None)?;
      self.expect_symbol(";")?;
      self.type_li.insert(
        name,
        TypeShape {
          kind: VarKind::Array,
          record_known: false,
          collection: true,
          rowtype: false,
        },
      );
      return Ok(());
    }
    if self.eat_word("RECORD") {
      self.expect_symbol("(")?;
      let mut field_li = Vec::new();
      while !self.at_symbol(")") {
        let field = self.expect_name()?;
        self.parse_type_shape(None)?;
        field_li.push(field.into());
        if !self.eat_symbol(",") {
          break;
        }
      }
      self.expect_symbol(")")?;
      self.expect_symbol(";")?;
      self.type_li.insert(
        name,
        TypeShape {
          kind: VarKind::Record { field_li },
          record_known: true,
          collection: false,
          rowtype: false,
        },
      );
      return Ok(());
    }
    Err(Error::Unsupported("user-defined type form"))
  }

  pub(crate) fn parse_pragma(&mut self) -> Result<()> {
    let name = self.expect_name()?;
    match name.as_str() {
      "AUTONOMOUS_TRANSACTION" => {
        self.autonomous = true;
        self.expect_symbol(";")
      }
      "EXCEPTION_INIT" => self.parse_exception_init(),
      "SERIALLY_REUSABLE" => self.expect_symbol(";"),
      "RESTRICT_REFERENCES" => {
        while !self.at_symbol(";") && !self.eof() {
          self.bump();
        }
        self.expect_symbol(";")
      }
      _ => Err(Error::Unsupported("PL/SQL pragma")),
    }
  }

  fn parse_exception_init(&mut self) -> Result<()> {
    self.expect_symbol("(")?;
    let name = self.expect_name()?;
    self.expect_symbol(",")?;
    let code = self.parse_signed_int()?;
    self.expect_symbol(")")?;
    self.expect_symbol(";")?;
    if !validate_pragma_exception_init(code) {
      return Err(self.syntax("invalid EXCEPTION_INIT SQLCODE"));
    }
    let state = exception_state(code)?;
    if !self.rebind(&name, Bind::Exception(state)) {
      return Err(Error::UndefinedName(name));
    }
    Ok(())
  }

  fn parse_signed_int(&mut self) -> Result<i32> {
    let negative = if self.eat_symbol("-") {
      true
    } else {
      self.eat_symbol("+");
      false
    };
    let token = self.bump();
    if token.kind != TokenKind::Number {
      return Err(self.syntax("expected an integer"));
    }
    let digit_str = token
      .text
      .trim_end_matches(['f', 'F', 'd', 'D'])
      .split('.')
      .next()
      .unwrap_or(token.text);
    let value: i32 = digit_str
      .parse()
      .map_err(|_| self.syntax("integer literal is out of range"))?;
    Ok(if negative { -value } else { value })
  }

  pub(crate) fn parse_cursor(&mut self, decl_li: &mut Vec<DeclareStmt>) -> Result<()> {
    let name = self.expect_name()?;
    if self.at_symbol("(") {
      return Err(Error::Unsupported("cursor parameters"));
    }
    if !self.eat_word("IS") {
      self.expect_word("AS")?;
    }
    let col_name_li = self.select_col_name_li()?;
    let rendered = self.render_query()?;
    let cursor = CursorDef {
      name: name.clone(),
      sql: rendered.sql,
      arg_li: rendered.arg_li,
      col_name_li,
    };
    self.declare_cursor_state(decl_li, &name);
    self.bind(name, Bind::Cursor(cursor))
  }

  fn declare_cursor_state(&mut self, decl_li: &mut Vec<DeclareStmt>, name: &str) {
    decl_li.push(hidden_decl(
      cursor_state_name(name, "open"),
      OwnedDatum::Bool(false),
    ));
    decl_li.push(hidden_decl(
      cursor_state_name(name, "found"),
      OwnedDatum::Null,
    ));
    decl_li.push(hidden_decl(
      cursor_state_name(name, "count"),
      OwnedDatum::Int8(0),
    ));
  }

  /// Parses a routine parameter list; the leading `(` is already consumed.
  pub(crate) fn parse_param_li(&mut self) -> Result<Vec<Param>> {
    let mut param_li = Vec::new();
    if self.eat_symbol(")") {
      return Ok(param_li);
    }
    loop {
      let name = self.expect_name()?;
      let mode = self.parse_param_mode();
      let type_name = self.peek_name();
      let shape = self.parse_type_shape(Some(&name))?;
      let vm_name = param_var_name(&name);
      match type_name.as_deref().and_then(lob_kind_of) {
        Some(kind) => {
          self.lob_var_li.insert(vm_name.clone(), kind);
        }
        None => {
          self.lob_var_li.remove(&vm_name);
        }
      }
      let rowtype = shape.rowtype;
      let default = if self.eat_symbol(":=") || self.eat_word("DEFAULT") {
        let mut prelude = Vec::new();
        let mut decl_li = Vec::new();
        let expr = self.parse_expr(&mut prelude, &mut decl_li)?;
        if !prelude.is_empty() {
          return Err(Error::Unsupported("host expression in a parameter default"));
        }
        Some(expr)
      } else {
        None
      };
      param_li.push(Param {
        vm_name,
        name,
        mode,
        default,
        rowtype,
      });
      if self.eat_symbol(",") {
        continue;
      }
      self.expect_symbol(")")?;
      break;
    }
    Ok(param_li)
  }

  fn parse_param_mode(&mut self) -> ParamMode {
    if self.eat_word("IN") {
      if self.eat_word("OUT") {
        return ParamMode::InOut;
      }
      return ParamMode::In;
    }
    if self.eat_word("OUT") {
      self.eat_word("IN");
      return ParamMode::Out;
    }
    ParamMode::In
  }

  /// Parses the `EXCEPTION` handler list.
  pub(crate) fn parse_handler_li(&mut self) -> Result<Vec<ExceptionHandler>> {
    let mut handler_li = Vec::new();
    while self.eat_word("WHEN") {
      let when = self.parse_when()?;
      self.expect_word("THEN")?;
      let mut body_li = Vec::new();
      let mut decl_li = Vec::new();
      while !self.at_word("WHEN") && !self.at_word("END") {
        if self.eof() {
          return Err(self.syntax("exception handler is not terminated by END"));
        }
        self.compile_stmt(&mut body_li, &mut decl_li)?;
      }
      handler_li.push(ExceptionHandler {
        kind: HandlerKind::Exit,
        when,
        body: Box::new(RoutineBlock {
          label: None,
          decl_li,
          body_li,
          handler_li: Vec::new(),
        }),
      });
    }
    if handler_li.is_empty() {
      return Err(self.syntax("EXCEPTION requires at least one WHEN handler"));
    }
    Ok(handler_li)
  }

  fn parse_when(&mut self) -> Result<ExceptionWhen> {
    let mut cond_li = Vec::new();
    loop {
      if self.eat_word("OTHERS") {
        cond_li.push(ExceptionWhen::CatchAll);
      } else {
        let name = self.expect_name()?;
        cond_li.push(condition_when(self, &name)?);
      }
      if !self.eat_word("OR") {
        break;
      }
    }
    Ok(ExceptionWhen::any_of(cond_li))
  }
}

fn condition_when(compiler: &Compiler<'_>, name: &str) -> Result<ExceptionWhen> {
  let state = match name {
    "NO_DATA_FOUND" => SqlState::NO_DATA_FOUND,
    "TOO_MANY_ROWS" => {
      return Ok(ExceptionWhen::AnyOf(vec![
        ExceptionWhen::SqlState(SqlState::TOO_MANY_ROWS),
        ExceptionWhen::SqlState(SqlState::CARDINALITY_VIOLATION),
      ]));
    }
    "ZERO_DIVIDE" => SqlState::DIVISION_BY_ZERO,
    "DUP_VAL_ON_INDEX" => SqlState::INTEGRITY_CONSTRAINT_VIOLATION,
    _ => match compiler.lookup(name) {
      Some(Bind::Exception(state)) => *state,
      Some(Bind::Var(_) | Bind::Cursor(_)) | None => {
        return Err(Error::UndefinedName(name.to_owned()));
      }
    },
  };
  Ok(ExceptionWhen::SqlState(state))
}

pub(crate) fn exception_state(sqlcode: i32) -> Result<SqlState> {
  if sqlcode == 100 {
    return Ok(SqlState::NO_DATA_FOUND);
  }
  let ora = sqlcode.unsigned_abs();
  if let Some(spec) = lookup_ora(ora) {
    return SqlState::new(spec.sqlstate).ok_or_else(|| Error::invalid_sqlstate(spec.sqlstate));
  }
  if (20_000..=20_999).contains(&ora) {
    return Ok(SqlState::ORACLE_PROGRAM_ERROR);
  }
  Ok(SqlState::GENERAL_ERROR)
}

fn lob_kind_of(type_name: &str) -> Option<LobKind> {
  match type_name {
    "BLOB" => Some(LobKind::Blob),
    "CLOB" | "NCLOB" | "LONG" => Some(LobKind::Clob),
    _ => None,
  }
}

fn hidden_decl(name: String, value: OwnedDatum) -> DeclareStmt {
  DeclareStmt {
    name: name.into(),
    kind: VarKind::Scalar,
    value: Some(RoutineExpr::Constant(value)),
    constant: false,
    not_null: false,
  }
}
