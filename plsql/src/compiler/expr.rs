//! Expression parser and lowering onto shared VM operators.
//!
//! Native arithmetic, comparison, boolean and `CASE` forms become
//! [`RoutineExpr`] nodes. Oracle builtins and opaque collection operations use
//! the host-expression escape hatch: an argument-free call becomes a lazy
//! [`HostExpr`], while a call with arguments is staged through a synthetic
//! `Execute` statement because the VM does not evaluate `HostExpr::arg_li`.

use anydb_base::OwnedDatum;
use anydb_sql_vm::{
  ArithOp, CaseWhen, CompareOp, DeclareStmt, HostExpr, HostOp, LogicalOp, RoutineExpr, RoutineStmt,
  TruthValue,
};

use super::{Compiler, VarInfo, cursor_state_name, sql_rowcount_name};
use crate::{
  Error, Result,
  lex::{TokenKind, decode_string},
};

impl Compiler<'_> {
  /// Parses and lowers one scalar expression.
  pub(crate) fn parse_expr(
    &mut self,
    prelude_li: &mut Vec<RoutineStmt>,
    decl_li: &mut Vec<DeclareStmt>,
  ) -> Result<RoutineExpr> {
    self.guarded(|this| {
      this.node()?;
      this.parse_or(prelude_li, decl_li)
    })
  }

  fn parse_or(
    &mut self,
    prelude_li: &mut Vec<RoutineStmt>,
    decl_li: &mut Vec<DeclareStmt>,
  ) -> Result<RoutineExpr> {
    let mut left = self.parse_and(prelude_li, decl_li)?;
    while self.eat_word("OR") {
      let right = self.parse_and(prelude_li, decl_li)?;
      left = RoutineExpr::Logical {
        op: LogicalOp::Or,
        left: Box::new(left),
        right: Box::new(right),
      };
    }
    Ok(left)
  }

  fn parse_and(
    &mut self,
    prelude_li: &mut Vec<RoutineStmt>,
    decl_li: &mut Vec<DeclareStmt>,
  ) -> Result<RoutineExpr> {
    let mut left = self.parse_not(prelude_li, decl_li)?;
    while self.eat_word("AND") {
      let right = self.parse_not(prelude_li, decl_li)?;
      left = RoutineExpr::Logical {
        op: LogicalOp::And,
        left: Box::new(left),
        right: Box::new(right),
      };
    }
    Ok(left)
  }

  fn parse_not(
    &mut self,
    prelude_li: &mut Vec<RoutineStmt>,
    decl_li: &mut Vec<DeclareStmt>,
  ) -> Result<RoutineExpr> {
    self.guarded(|this| {
      if this.eat_word("NOT") {
        let value = this.parse_not(prelude_li, decl_li)?;
        return Ok(RoutineExpr::Not(Box::new(value)));
      }
      this.parse_cmp(prelude_li, decl_li)
    })
  }

  fn parse_cmp(
    &mut self,
    prelude_li: &mut Vec<RoutineStmt>,
    decl_li: &mut Vec<DeclareStmt>,
  ) -> Result<RoutineExpr> {
    let mut left = self.parse_concat(prelude_li, decl_li)?;
    loop {
      if self.eat_word("IS") {
        let negated = self.eat_word("NOT");
        if self.eat_word("NULL") {
          left = RoutineExpr::IsNull {
            expr: Box::new(left),
            negated,
          };
          continue;
        }
        let expected = if self.eat_word("TRUE") {
          TruthValue::True
        } else if self.eat_word("FALSE") {
          TruthValue::False
        } else if self.eat_word("UNKNOWN") {
          TruthValue::Unknown
        } else {
          return Err(self.syntax("expected NULL, TRUE, FALSE or UNKNOWN after IS"));
        };
        left = RoutineExpr::IsTruth {
          expr: Box::new(left),
          expected,
          negated,
        };
        continue;
      }
      let negated = self.peek_word(0, "NOT")
        && (self.peek_word(1, "LIKE") || self.peek_word(1, "BETWEEN") || self.peek_word(1, "IN"));
      if negated {
        self.bump();
      }
      if self.eat_word("LIKE") {
        let right = self.parse_concat(prelude_li, decl_li)?;
        left = self.host_eval(
          HostOp::Like {
            case_insensitive: false,
            negated,
          },
          vec![left, right],
          prelude_li,
          decl_li,
        )?;
        continue;
      }
      if self.eat_word("BETWEEN") {
        let low = self.parse_concat(prelude_li, decl_li)?;
        self.expect_word("AND")?;
        let high = self.parse_concat(prelude_li, decl_li)?;
        let ge = compare(CompareOp::Ge, left.clone(), low);
        let le = compare(CompareOp::Le, left, high);
        let both = RoutineExpr::Logical {
          op: LogicalOp::And,
          left: Box::new(ge),
          right: Box::new(le),
        };
        left = if negated {
          RoutineExpr::Not(Box::new(both))
        } else {
          both
        };
        continue;
      }
      if self.eat_word("IN") {
        let item_li = self.parse_in_list(prelude_li, decl_li)?;
        let mut matched = None;
        for item in item_li {
          let eq = compare(CompareOp::Eq, left.clone(), item);
          matched = Some(match matched {
            Some(prev) => RoutineExpr::Logical {
              op: LogicalOp::Or,
              left: Box::new(prev),
              right: Box::new(eq),
            },
            None => eq,
          });
        }
        let value = matched.ok_or_else(|| self.syntax("IN requires at least one value"))?;
        left = if negated {
          RoutineExpr::Not(Box::new(value))
        } else {
          value
        };
        continue;
      }
      if negated {
        return Err(self.syntax("expected LIKE, BETWEEN or IN after NOT"));
      }
      let Some(op) = self.compare_op() else {
        break;
      };
      let right = self.parse_concat(prelude_li, decl_li)?;
      left = compare(op, left, right);
    }
    Ok(left)
  }

  fn compare_op(&mut self) -> Option<CompareOp> {
    let token = self.cur();
    if token.kind != TokenKind::Symbol {
      return None;
    }
    let op = match token.text {
      "=" => CompareOp::Eq,
      "!=" | "<>" => CompareOp::Ne,
      "<" => CompareOp::Lt,
      "<=" => CompareOp::Le,
      ">" => CompareOp::Gt,
      ">=" => CompareOp::Ge,
      _ => return None,
    };
    self.bump();
    Some(op)
  }

  fn parse_in_list(
    &mut self,
    prelude_li: &mut Vec<RoutineStmt>,
    decl_li: &mut Vec<DeclareStmt>,
  ) -> Result<Vec<RoutineExpr>> {
    self.expect_symbol("(")?;
    let mut item_li = Vec::new();
    if self.eat_symbol(")") {
      return Ok(item_li);
    }
    loop {
      item_li.push(self.parse_expr(prelude_li, decl_li)?);
      if self.eat_symbol(",") {
        continue;
      }
      self.expect_symbol(")")?;
      break;
    }
    Ok(item_li)
  }

  fn parse_concat(
    &mut self,
    prelude_li: &mut Vec<RoutineStmt>,
    decl_li: &mut Vec<DeclareStmt>,
  ) -> Result<RoutineExpr> {
    let mut left = self.parse_add(prelude_li, decl_li)?;
    while self.eat_symbol("||") {
      let right = self.parse_add(prelude_li, decl_li)?;
      left = RoutineExpr::Concat {
        left: Box::new(left),
        right: Box::new(right),
      };
    }
    Ok(left)
  }

  fn parse_add(
    &mut self,
    prelude_li: &mut Vec<RoutineStmt>,
    decl_li: &mut Vec<DeclareStmt>,
  ) -> Result<RoutineExpr> {
    let mut left = self.parse_mul(prelude_li, decl_li)?;
    loop {
      if self.eat_symbol("+") {
        let right = self.parse_mul(prelude_li, decl_li)?;
        left = arithmetic(ArithOp::Add, left, right);
      } else if self.eat_symbol("-") {
        let right = self.parse_mul(prelude_li, decl_li)?;
        left = arithmetic(ArithOp::Sub, left, right);
      } else {
        break;
      }
    }
    Ok(left)
  }

  fn parse_mul(
    &mut self,
    prelude_li: &mut Vec<RoutineStmt>,
    decl_li: &mut Vec<DeclareStmt>,
  ) -> Result<RoutineExpr> {
    let mut left = self.parse_unary(prelude_li, decl_li)?;
    loop {
      let op = if self.eat_symbol("*") {
        ArithOp::Mul
      } else if self.eat_symbol("/") {
        ArithOp::Div
      } else if self.eat_symbol("%") {
        ArithOp::Rem
      } else {
        break;
      };
      let right = self.parse_unary(prelude_li, decl_li)?;
      left = arithmetic(op, left, right);
    }
    Ok(left)
  }

  fn parse_unary(
    &mut self,
    prelude_li: &mut Vec<RoutineStmt>,
    decl_li: &mut Vec<DeclareStmt>,
  ) -> Result<RoutineExpr> {
    self.guarded(|this| {
      if this.eat_symbol("-") {
        let value = this.parse_unary(prelude_li, decl_li)?;
        return Ok(RoutineExpr::Negate(Box::new(value)));
      }
      if this.eat_symbol("+") {
        return this.parse_unary(prelude_li, decl_li);
      }
      this.parse_primary(prelude_li, decl_li)
    })
  }

  fn parse_primary(
    &mut self,
    prelude_li: &mut Vec<RoutineStmt>,
    decl_li: &mut Vec<DeclareStmt>,
  ) -> Result<RoutineExpr> {
    let token = self.cur();
    match token.kind {
      TokenKind::Number => {
        self.bump();
        self.number_literal(token.text)
      }
      TokenKind::Str => {
        self.bump();
        Ok(RoutineExpr::Constant(OwnedDatum::Text(
          decode_string(token.text).into(),
        )))
      }
      TokenKind::QStr => {
        self.bump();
        Ok(RoutineExpr::Constant(OwnedDatum::Text(
          token.text.to_owned().into(),
        )))
      }
      TokenKind::Quoted => {
        let name = self.expect_name()?;
        self.name_expr(name, prelude_li, decl_li)
      }
      TokenKind::Word => {
        if self.eat_word("NULL") {
          return Ok(RoutineExpr::Constant(OwnedDatum::Null));
        }
        if self.eat_word("TRUE") {
          return Ok(RoutineExpr::Constant(OwnedDatum::Bool(true)));
        }
        if self.eat_word("FALSE") {
          return Ok(RoutineExpr::Constant(OwnedDatum::Bool(false)));
        }
        if self.eat_word("CASE") {
          return self.parse_case_expr(prelude_li, decl_li);
        }
        let name = self.expect_name()?;
        self.name_expr(name, prelude_li, decl_li)
      }
      TokenKind::Symbol if token.text == "(" => {
        self.bump();
        let value = self.parse_expr(prelude_li, decl_li)?;
        self.expect_symbol(")")?;
        Ok(value)
      }
      TokenKind::Symbol if token.text == ":" => self.consume_trigger_ref(),
      TokenKind::Eof => Err(self.syntax("unexpected end of expression")),
      TokenKind::Symbol => Err(self.syntax("unexpected operator in expression")),
    }
  }

  fn number_literal(&self, text: &str) -> Result<RoutineExpr> {
    let clean = text.trim_end_matches(['f', 'F', 'd', 'D']);
    if clean.contains('.') || clean.contains('e') || clean.contains('E') {
      let value: f64 = clean
        .parse()
        .map_err(|_| self.syntax("invalid floating-point literal"))?;
      return Ok(RoutineExpr::Constant(OwnedDatum::Float8(value)));
    }
    let value: i128 = clean
      .parse()
      .map_err(|_| self.syntax("invalid integer literal"))?;
    if let Ok(value) = i64::try_from(value) {
      Ok(RoutineExpr::Constant(OwnedDatum::Int8(value)))
    } else {
      Ok(RoutineExpr::Constant(OwnedDatum::Int128(value.into())))
    }
  }

  fn name_expr(
    &mut self,
    name: String,
    prelude_li: &mut Vec<RoutineStmt>,
    decl_li: &mut Vec<DeclareStmt>,
  ) -> Result<RoutineExpr> {
    if let Some(value) = self.trigger_named_expr(&name)? {
      return Ok(value);
    }
    if name == "SQL" && self.eat_symbol("%") {
      return self.sql_attr();
    }
    if self.at_symbol("%") {
      return self.cursor_attr(&name);
    }
    let var = self.lookup_var(&name).cloned();
    if let Some(var) = var {
      let mut value = RoutineExpr::Variable(var.vm_name.clone().into());
      while self.at_symbol(".") || self.at_symbol("(") {
        if self.eat_symbol(".") {
          let field = self.expect_name()?;
          value = self.field_expr(&var, value, &field, prelude_li, decl_li)?;
        } else {
          let index = self.parse_index(prelude_li, decl_li)?;
          value = if var.collection {
            self.host_eval(
              HostOp::CollectionGet,
              vec![value, index],
              prelude_li,
              decl_li,
            )?
          } else {
            RoutineExpr::Index {
              base: Box::new(value),
              index: Box::new(index),
            }
          };
        }
      }
      return Ok(value);
    }
    let mut qualified = name;
    while self.eat_symbol(".") {
      qualified.push('.');
      qualified.push_str(&self.expect_name()?);
    }
    if self.at_symbol("(") {
      let arg_li = self.parse_call_arg_li(prelude_li, decl_li)?;
      return self.host_eval(
        HostOp::Call {
          name: qualified.into(),
          has_out: false,
        },
        arg_li,
        prelude_li,
        decl_li,
      );
    }
    self.host_eval(
      HostOp::Call {
        name: qualified.into(),
        has_out: false,
      },
      Vec::new(),
      prelude_li,
      decl_li,
    )
  }

  fn field_expr(
    &mut self,
    var: &VarInfo,
    base: RoutineExpr,
    field: &str,
    prelude_li: &mut Vec<RoutineStmt>,
    decl_li: &mut Vec<DeclareStmt>,
  ) -> Result<RoutineExpr> {
    if var.collection && field.eq_ignore_ascii_case("COUNT") {
      return self.host_eval(HostOp::CollectionCount, vec![base], prelude_li, decl_li);
    }
    if var.record_known {
      Ok(RoutineExpr::Field {
        base: Box::new(base),
        field: field.to_owned().into(),
      })
    } else {
      self.host_eval(
        HostOp::RecordGet(field.to_owned().into()),
        vec![base],
        prelude_li,
        decl_li,
      )
    }
  }

  fn parse_index(
    &mut self,
    prelude_li: &mut Vec<RoutineStmt>,
    decl_li: &mut Vec<DeclareStmt>,
  ) -> Result<RoutineExpr> {
    self.expect_symbol("(")?;
    let index = self.parse_expr(prelude_li, decl_li)?;
    self.expect_symbol(")")?;
    Ok(index)
  }

  fn sql_attr(&mut self) -> Result<RoutineExpr> {
    let attr = self.expect_name()?;
    match attr.as_str() {
      "FOUND" => Ok(sql_found_expr()),
      "NOTFOUND" => Ok(RoutineExpr::Not(Box::new(sql_found_expr()))),
      "ROWCOUNT" => Ok(RoutineExpr::Variable(sql_rowcount_name().into())),
      "ISOPEN" => Ok(RoutineExpr::Constant(OwnedDatum::Bool(false))),
      _ => Err(Error::Unsupported("SQL cursor attribute")),
    }
  }

  fn cursor_attr(&mut self, name: &str) -> Result<RoutineExpr> {
    let _cursor = self
      .lookup_cursor(name)
      .ok_or_else(|| Error::UndefinedCursor(name.to_owned()))?;
    self.expect_symbol("%")?;
    let attr = self.expect_name()?;
    let part = match attr.as_str() {
      "ISOPEN" => "open",
      "FOUND" => "found",
      "NOTFOUND" => {
        let found = cursor_state_name(name, "found");
        return Ok(RoutineExpr::Not(Box::new(RoutineExpr::Variable(
          found.into(),
        ))));
      }
      "ROWCOUNT" => "count",
      _ => return Err(Error::Unsupported("cursor attribute")),
    };
    Ok(RoutineExpr::Variable(cursor_state_name(name, part).into()))
  }

  fn parse_case_expr(
    &mut self,
    prelude_li: &mut Vec<RoutineStmt>,
    decl_li: &mut Vec<DeclareStmt>,
  ) -> Result<RoutineExpr> {
    let operand = if self.at_word("WHEN") {
      None
    } else {
      Some(Box::new(self.parse_expr(prelude_li, decl_li)?))
    };
    let mut when_li = Vec::new();
    while self.eat_word("WHEN") {
      let when = self.parse_expr(prelude_li, decl_li)?;
      self.expect_word("THEN")?;
      let then = self.parse_expr(prelude_li, decl_li)?;
      when_li.push(CaseWhen { when, then });
    }
    if when_li.is_empty() {
      return Err(self.syntax("CASE requires at least one WHEN arm"));
    }
    let else_expr = if self.eat_word("ELSE") {
      Some(Box::new(self.parse_expr(prelude_li, decl_li)?))
    } else {
      None
    };
    self.expect_word("END")?;
    Ok(RoutineExpr::Case {
      operand,
      when_li,
      else_expr,
    })
  }

  fn parse_call_arg_li(
    &mut self,
    prelude_li: &mut Vec<RoutineStmt>,
    decl_li: &mut Vec<DeclareStmt>,
  ) -> Result<Vec<RoutineExpr>> {
    self.expect_symbol("(")?;
    let mut arg_li = Vec::new();
    if self.eat_symbol(")") {
      return Ok(arg_li);
    }
    loop {
      arg_li.push(self.parse_expr(prelude_li, decl_li)?);
      if self.eat_symbol(",") {
        continue;
      }
      self.expect_symbol(")")?;
      break;
    }
    Ok(arg_li)
  }

  /// Lowers one typed host operation.
  pub(crate) fn host_eval(
    &mut self,
    op: HostOp,
    arg_li: Vec<RoutineExpr>,
    _prelude_li: &mut Vec<RoutineStmt>,
    _decl_li: &mut Vec<DeclareStmt>,
  ) -> Result<RoutineExpr> {
    Ok(host_expr(op, arg_li))
  }

  /// Lowering helper used by assignment to one collection element.
  pub(crate) fn collection_set(
    &mut self,
    base: RoutineExpr,
    index: RoutineExpr,
    value: RoutineExpr,
    prelude_li: &mut Vec<RoutineStmt>,
    decl_li: &mut Vec<DeclareStmt>,
  ) -> Result<RoutineExpr> {
    self.host_eval(
      HostOp::CollectionSet,
      vec![base, index, value],
      prelude_li,
      decl_li,
    )
  }
}

/// Builds one typed host expression.
pub(crate) fn host_expr(op: HostOp, arg_li: Vec<RoutineExpr>) -> RoutineExpr {
  RoutineExpr::HostExpr(Box::new(HostExpr { op, arg_li }))
}

/// `SQL%FOUND` observed through the row count the last SQL statement recorded.
fn sql_found_expr() -> RoutineExpr {
  RoutineExpr::Compare {
    op: CompareOp::Gt,
    left: Box::new(RoutineExpr::Variable(sql_rowcount_name().into())),
    right: Box::new(RoutineExpr::Constant(OwnedDatum::Int8(0))),
  }
}

fn compare(op: CompareOp, left: RoutineExpr, right: RoutineExpr) -> RoutineExpr {
  RoutineExpr::Compare {
    op,
    left: Box::new(left),
    right: Box::new(right),
  }
}

fn arithmetic(op: ArithOp, left: RoutineExpr, right: RoutineExpr) -> RoutineExpr {
  RoutineExpr::Arithmetic {
    op,
    left: Box::new(left),
    right: Box::new(right),
  }
}
