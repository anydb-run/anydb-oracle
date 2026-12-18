//! Embedded SQL rendering with compile-time variable binding.
//!
//! PL/SQL statements are forwarded to the host unchanged except that every
//! reference to a declared scalar becomes a `$n` placeholder bound to the VM
//! expression. `SELECT ... INTO` removes the INTO clause from the submitted
//! text and records the target places; `BULK COLLECT` records the collection
//! and its optional `LIMIT`.

use anydb_sql_vm::{DeclareStmt, RoutineExpr, RoutinePlace, RoutineStmt};

use super::{Compiler, Token};
use crate::{
  Error, Result,
  lex::{TokenKind, decode_quoted},
};

/// One rendered SQL statement.
pub(crate) struct RenderedSql {
  /// SQL text with `$n` placeholders.
  pub(crate) sql: String,
  /// Bound argument expressions in placeholder order.
  pub(crate) arg_li: Vec<RoutineExpr>,
  /// `INTO` targets.
  pub(crate) into_li: Vec<RoutinePlace>,
  /// Whether `BULK COLLECT INTO` was present.
  pub(crate) bulk: bool,
  /// Optional `LIMIT` expression.
  pub(crate) limit: Option<RoutineExpr>,
}

impl Compiler<'_> {
  /// Renders a cursor query and consumes its terminating semicolon.
  pub(crate) fn render_query(&mut self) -> Result<RenderedSql> {
    let mut prelude_li = Vec::new();
    let mut decl_li = Vec::new();
    let rendered = self.render_sql(false, false, &mut prelude_li, &mut decl_li)?;
    if !prelude_li.is_empty() {
      return Err(Error::Unsupported("host expression in a cursor query"));
    }
    Ok(rendered)
  }

  /// Renders one parenthesised cursor query and consumes its closing `)`.
  pub(crate) fn render_query_paren(&mut self) -> Result<RenderedSql> {
    let mut prelude_li = Vec::new();
    let mut decl_li = Vec::new();
    let rendered = self.render_sql(false, true, &mut prelude_li, &mut decl_li)?;
    if !prelude_li.is_empty() {
      return Err(Error::Unsupported("host expression in a cursor query"));
    }
    Ok(rendered)
  }

  /// Renders one `SELECT` statement, handling `INTO` and `BULK COLLECT`.
  pub(crate) fn render_select(
    &mut self,
    prelude_li: &mut Vec<RoutineStmt>,
    decl_li: &mut Vec<DeclareStmt>,
  ) -> Result<RenderedSql> {
    self.render_sql(true, false, prelude_li, decl_li)
  }

  /// Renders one DML statement without interpreting `INTO`.
  pub(crate) fn render_dml(
    &mut self,
    prelude_li: &mut Vec<RoutineStmt>,
    decl_li: &mut Vec<DeclareStmt>,
  ) -> Result<RenderedSql> {
    self.render_sql(false, false, prelude_li, decl_li)
  }

  fn render_sql(
    &mut self,
    handle_into: bool,
    stop_at_paren: bool,
    prelude_li: &mut Vec<RoutineStmt>,
    decl_li: &mut Vec<DeclareStmt>,
  ) -> Result<RenderedSql> {
    let mut out = String::new();
    let mut arg_li = Vec::new();
    let mut into_li = Vec::new();
    let mut bulk = false;
    let mut bulk_pending = false;
    let mut limit = None;
    let mut depth = 0u32;
    loop {
      let token = self.cur();
      if token.kind == TokenKind::Eof {
        return Err(self.syntax("unterminated SQL statement"));
      }
      if token.kind == TokenKind::Symbol {
        match token.text {
          ";" if depth == 0 => {
            self.bump();
            break;
          }
          ")" if depth == 0 && stop_at_paren => {
            self.bump();
            break;
          }
          "(" => depth = depth.saturating_add(1),
          ")" => depth = depth.saturating_sub(1),
          _ => {}
        }
      }
      if token.kind == TokenKind::Symbol && token.text == ":" && self.trigger.is_some() {
        let expr = self.consume_trigger_ref()?;
        push_bind(&mut out, &mut arg_li, expr);
        continue;
      }
      if handle_into && depth == 0 && token.kind == TokenKind::Word {
        if token.text.eq_ignore_ascii_case("BULK") && self.peek_word(1, "COLLECT") {
          self.bump();
          self.bump();
          bulk_pending = true;
          continue;
        }
        if token.text.eq_ignore_ascii_case("INTO") {
          self.bump();
          if bulk_pending {
            bulk = true;
            bulk_pending = false;
            let collection = self.parse_place(prelude_li, decl_li)?;
            into_li.push(collection);
            if self.eat_word("LIMIT") {
              limit = Some(self.parse_expr(prelude_li, decl_li)?);
            }
          } else {
            loop {
              let place = self.parse_place(prelude_li, decl_li)?;
              into_li.push(place);
              if !self.eat_symbol(",") {
                break;
              }
            }
          }
          append_space(&mut out);
          continue;
        }
      }
      if self.substitute_bind(token, &mut out, &mut arg_li)? {
        self.bump();
        continue;
      }
      append_space(&mut out);
      out.push_str(self.raw(token));
      self.bump();
    }
    if bulk_pending {
      return Err(self.syntax("BULK COLLECT requires INTO"));
    }
    Ok(RenderedSql {
      sql: out,
      arg_li,
      into_li,
      bulk,
      limit,
    })
  }

  fn substitute_bind(
    &mut self,
    token: Token<'_>,
    out: &mut String,
    arg_li: &mut Vec<RoutineExpr>,
  ) -> Result<bool> {
    let name = match token.kind {
      TokenKind::Word => token.text.to_ascii_uppercase(),
      TokenKind::Quoted => decode_quoted(token.text),
      _ => return Ok(false),
    };
    let Some(var) = self.lookup_var(&name).cloned() else {
      return Ok(false);
    };
    let expr = if self.peek(1).kind == TokenKind::Symbol && self.peek(1).text == "." {
      let field = self.peek(2);
      let field_name = match field.kind {
        TokenKind::Word => field.text.to_ascii_uppercase(),
        TokenKind::Quoted => decode_quoted(field.text),
        _ => {
          push_bind(out, arg_li, RoutineExpr::Variable(var.vm_name.into()));
          return Ok(true);
        }
      };
      if !var.record_known {
        return Err(Error::Unsupported("opaque record field in embedded SQL"));
      }
      self.bump();
      self.bump();
      RoutineExpr::Field {
        base: Box::new(RoutineExpr::Variable(var.vm_name.into())),
        field: field_name.into(),
      }
    } else {
      RoutineExpr::Variable(var.vm_name.into())
    };
    push_bind(out, arg_li, expr);
    Ok(true)
  }

  /// Parses one assignment or `INTO` target.
  pub(crate) fn parse_place(
    &mut self,
    prelude_li: &mut Vec<RoutineStmt>,
    decl_li: &mut Vec<DeclareStmt>,
  ) -> Result<RoutinePlace> {
    let name = self.expect_name()?;
    let var = self
      .lookup_var(&name)
      .cloned()
      .ok_or_else(|| Error::UndefinedName(name.clone()))?;
    let mut place = RoutinePlace::Variable(var.vm_name.clone().into());
    loop {
      if self.eat_symbol(".") {
        let field = self.expect_name()?;
        if !var.record_known {
          return Err(Error::Unsupported("opaque record field in INTO"));
        }
        place = RoutinePlace::Field {
          base: Box::new(place),
          field: field.into(),
        };
      } else if self.eat_symbol("(") {
        let index = self.parse_expr(prelude_li, decl_li)?;
        self.expect_symbol(")")?;
        place = RoutinePlace::Index {
          base: Box::new(place),
          index: Box::new(index),
        };
      } else {
        break;
      }
    }
    Ok(place)
  }

  /// Derives cursor result column names from the current `SELECT` list.
  pub(crate) fn select_col_name_li(&self) -> Result<Vec<String>> {
    let start = self.pos;
    let mut depth = 0u32;
    let mut item_start = start;
    let mut name_li = Vec::new();
    let mut index = start;
    let mut seen_select = false;
    while let Some(token) = self.tok_li.get(index).copied() {
      if token.kind == TokenKind::Eof {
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
      if depth == 0 && token.kind == TokenKind::Word {
        if token.text.eq_ignore_ascii_case("SELECT") {
          seen_select = true;
          index += 1;
          item_start = index;
          continue;
        }
        if seen_select && token.text.eq_ignore_ascii_case("FROM") {
          name_li.push(item_name(self, item_start, index));
          break;
        }
        if seen_select && token.text.eq_ignore_ascii_case("INTO") {
          name_li.push(item_name(self, item_start, index));
          break;
        }
      }
      if depth == 0 && token.kind == TokenKind::Symbol && token.text == "," {
        name_li.push(item_name(self, item_start, index));
        item_start = index + 1;
      }
      index += 1;
    }
    // `self.pos` is not advanced: column derivation is a read-only lookahead.
    Ok(name_li)
  }
}

fn item_name(compiler: &Compiler<'_>, start: usize, end: usize) -> String {
  let mut fallback = None;
  let mut alias = None;
  let mut index = start;
  while index < end {
    let Some(token) = compiler.tok_li.get(index).copied() else {
      break;
    };
    if token.kind == TokenKind::Word
      && token.text.eq_ignore_ascii_case("AS")
      && let Some(next) = compiler.tok_li.get(index + 1).copied()
      && next.kind == TokenKind::Word
    {
      alias = Some(next.text.to_ascii_uppercase());
    }
    if matches!(token.kind, TokenKind::Word | TokenKind::Quoted) {
      fallback = Some(match token.kind {
        TokenKind::Quoted => decode_quoted(token.text),
        _ => token.text.to_ascii_uppercase(),
      });
    }
    index += 1;
  }
  alias.or(fallback).unwrap_or_else(|| String::from("C1"))
}

fn push_bind(out: &mut String, arg_li: &mut Vec<RoutineExpr>, expr: RoutineExpr) {
  append_space(out);
  out.push('$');
  arg_li.push(expr);
  out.push_str(arg_li.len().to_string().as_str());
}

fn append_space(out: &mut String) {
  if !out.is_empty() && !out.ends_with(' ') {
    out.push(' ');
  }
}
