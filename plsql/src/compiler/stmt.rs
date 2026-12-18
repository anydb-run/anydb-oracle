//! Statement parser and lowering onto the shared routine VM.

use core::mem::swap;

use anydb_base::OwnedDatum;
use anydb_sql_vm::{
  AssignStmt, CompareOp, DeclareStmt, DiagField, ForStmt, GetDiagStmt, IfBranch, IfStmt, LoopStmt,
  RoutineBlock, RoutineExpr, RoutinePlace, RoutineStmt, TruthValue, VarKind,
};

use super::{Bind, Compiler, VarInfo, sql_rowcount_name};
use crate::{Error, Result};

/// Builds one block from declarations and statements.
pub(crate) fn block_of(decl_li: Vec<DeclareStmt>, body_li: Vec<RoutineStmt>) -> RoutineBlock {
  RoutineBlock {
    label: None,
    decl_li,
    body_li,
    handler_li: Vec::new(),
  }
}

/// One lowered `IF` or `CASE` arm.
struct IfArm {
  cond: RoutineExpr,
  prelude_li: Vec<RoutineStmt>,
  decl_li: Vec<DeclareStmt>,
  body: RoutineBlock,
}

/// One arm plus the statements that must run before its predicate.
struct IfChain {
  prelude_li: Vec<RoutineStmt>,
  decl_li: Vec<DeclareStmt>,
  stmt: IfStmt,
}

impl Compiler<'_> {
  /// Parses and lowers one statement, appending prelude statements to `body_li`.
  pub(crate) fn compile_stmt(
    &mut self,
    body_li: &mut Vec<RoutineStmt>,
    decl_li: &mut Vec<DeclareStmt>,
  ) -> Result<()> {
    self.guarded(|this| {
      this.node()?;
      this.compile_stmt_inner(body_li, decl_li)
    })
  }

  fn compile_stmt_inner(
    &mut self,
    body_li: &mut Vec<RoutineStmt>,
    decl_li: &mut Vec<DeclareStmt>,
  ) -> Result<()> {
    if self.eat_symbol(";") {
      return Ok(());
    }
    if self.eat_symbol("<<") {
      return self.compile_labeled(body_li, decl_li);
    }
    if self.eat_word("NULL") {
      self.expect_symbol(";")?;
      return Ok(());
    }
    if self.at_word("BEGIN") || self.at_word("DECLARE") {
      let block = self.compile_nested_block()?;
      body_li.push(RoutineStmt::Block(Box::new(block)));
      return Ok(());
    }
    if self.at_word("IF") {
      return self.compile_if(body_li, decl_li);
    }
    if self.at_word("CASE") {
      return self.compile_case_stmt(body_li, decl_li);
    }
    if self.at_word("LOOP") {
      return self.compile_loop(body_li, decl_li);
    }
    if self.at_word("WHILE") {
      return self.compile_while(body_li, decl_li);
    }
    if self.at_word("FOR") {
      return self.compile_for(body_li, decl_li);
    }
    if self.at_word("EXIT") {
      return self.compile_exit(body_li, decl_li);
    }
    if self.at_word("CONTINUE") {
      return self.compile_continue(body_li, decl_li);
    }
    if self.at_word("GOTO") {
      return Err(Error::Unsupported("GOTO"));
    }
    if self.at_word("OPEN") {
      return self.compile_open(body_li, decl_li);
    }
    if self.at_word("FETCH") {
      return self.compile_fetch(body_li, decl_li);
    }
    if self.at_word("CLOSE") {
      return self.compile_close(body_li);
    }
    if self.at_word("RAISE_APPLICATION_ERROR") {
      return self.compile_raise_app(body_li, decl_li);
    }
    if self.at_word("RAISE") {
      return self.compile_raise(body_li);
    }
    if self.at_word("EXECUTE") && self.peek_word(1, "IMMEDIATE") {
      return self.compile_execute_immediate(body_li, decl_li);
    }
    if self.eat_word("COMMIT") {
      self.expect_symbol(";")?;
      body_li.push(RoutineStmt::Commit);
      return Ok(());
    }
    if self.eat_word("ROLLBACK") {
      self.expect_symbol(";")?;
      body_li.push(RoutineStmt::Rollback);
      return Ok(());
    }
    if self.at_word("RETURN") {
      return self.compile_return(body_li, decl_li);
    }
    if self.at_word("SELECT") || self.at_word("WITH") {
      return self.compile_select(body_li, decl_li);
    }
    if self.at_any_word(&["INSERT", "UPDATE", "DELETE", "MERGE"]) {
      return self.compile_dml(body_li, decl_li);
    }
    if self.at_word("PRAGMA") || self.at_word("DECLARE") || self.at_word("EXCEPTION") {
      return Err(self.syntax("unexpected declaration keyword in a statement list"));
    }
    self.compile_assign_or_call(body_li, decl_li)
  }

  fn compile_labeled(
    &mut self,
    body_li: &mut Vec<RoutineStmt>,
    decl_li: &mut Vec<DeclareStmt>,
  ) -> Result<()> {
    let label = self.expect_name()?;
    self.expect_symbol(">>")?;
    if !self.at_any_word(&["LOOP", "WHILE", "FOR", "BEGIN", "DECLARE"]) {
      return Err(self.syntax("a label must prefix a loop or block"));
    }
    self.pending_label = Some(label);
    let mut inner_body = Vec::new();
    let mut inner_decl = Vec::new();
    let result = self.compile_stmt(&mut inner_body, &mut inner_decl);
    let leftover = self.pending_label.take();
    result?;
    decl_li.extend(inner_decl);
    match leftover {
      Some(label) => {
        let mut block = block_of(Vec::new(), inner_body);
        block.label = Some(label.into());
        body_li.push(RoutineStmt::Block(Box::new(block)));
      }
      None => body_li.extend(inner_body),
    }
    Ok(())
  }

  pub(crate) fn compile_body_until(&mut self, stop_li: &[&str]) -> Result<RoutineBlock> {
    let mut decl_li = Vec::new();
    let mut body_li = Vec::new();
    while !self.at_any_word(stop_li) && !self.eof() {
      self.compile_stmt(&mut body_li, &mut decl_li)?;
    }
    if self.eof() {
      return Err(self.syntax("statement list is not terminated"));
    }
    Ok(block_of(decl_li, body_li))
  }

  fn compile_if(
    &mut self,
    body_li: &mut Vec<RoutineStmt>,
    decl_li: &mut Vec<DeclareStmt>,
  ) -> Result<()> {
    let chain = self.parse_if_chain(true)?;
    decl_li.extend(chain.decl_li);
    body_li.extend(chain.prelude_li);
    body_li.push(RoutineStmt::If(Box::new(chain.stmt)));
    Ok(())
  }

  fn parse_if_chain(&mut self, top: bool) -> Result<IfChain> {
    self.enter()?;
    let result = self.parse_if_chain_inner(top);
    self.leave();
    result
  }

  fn parse_if_chain_inner(&mut self, top: bool) -> Result<IfChain> {
    self.bump();
    let mut prelude_li = Vec::new();
    let mut decl_li = Vec::new();
    let cond = self.parse_expr(&mut prelude_li, &mut decl_li)?;
    self.expect_word("THEN")?;
    let body = self.compile_body_until(&["ELSIF", "ELSE", "END"])?;
    let else_block = if self.at_word("ELSIF") {
      let next = self.parse_if_chain(false)?;
      let mut body_li = next.prelude_li;
      body_li.push(RoutineStmt::If(Box::new(next.stmt)));
      Some(Box::new(block_of(next.decl_li, body_li)))
    } else if self.eat_word("ELSE") {
      Some(Box::new(self.compile_body_until(&["END"])?))
    } else {
      None
    };
    if top {
      self.expect_word("END")?;
      self.expect_word("IF")?;
      self.expect_symbol(";")?;
    }
    Ok(IfChain {
      prelude_li,
      decl_li,
      stmt: IfStmt {
        branch_li: vec![IfBranch {
          condition: cond,
          body: Box::new(body),
        }],
        else_block,
      },
    })
  }

  fn compile_case_stmt(
    &mut self,
    body_li: &mut Vec<RoutineStmt>,
    decl_li: &mut Vec<DeclareStmt>,
  ) -> Result<()> {
    self.expect_word("CASE")?;
    let mut operand = None;
    let mut operand_prelude = Vec::new();
    let mut operand_decl = Vec::new();
    if !self.at_word("WHEN") {
      operand = Some(self.parse_expr(&mut operand_prelude, &mut operand_decl)?);
    }
    let mut arm_li = Vec::new();
    while self.eat_word("WHEN") {
      let mut prelude_li = Vec::new();
      let mut arm_decl = Vec::new();
      let when = self.parse_expr(&mut prelude_li, &mut arm_decl)?;
      self.expect_word("THEN")?;
      let body = self.compile_body_until(&["WHEN", "ELSE", "END"])?;
      let cond = match &operand {
        Some(operand) => RoutineExpr::Compare {
          op: CompareOp::Eq,
          left: Box::new(operand.clone()),
          right: Box::new(when),
        },
        None => when,
      };
      arm_li.push(IfArm {
        cond,
        prelude_li,
        decl_li: arm_decl,
        body,
      });
    }
    if arm_li.is_empty() {
      return Err(self.syntax("CASE requires at least one WHEN arm"));
    }
    let else_block = if self.eat_word("ELSE") {
      Some(self.compile_body_until(&["END"])?)
    } else {
      None
    };
    self.expect_word("END")?;
    self.eat_word("CASE");
    self.expect_symbol(";")?;
    if let Some(first) = arm_li.first_mut() {
      let mut prelude = operand_prelude;
      prelude.append(&mut first.prelude_li);
      first.prelude_li = prelude;
      let mut extra = operand_decl;
      extra.append(&mut first.decl_li);
      first.decl_li = extra;
    }
    let chain = chain_from(arm_li, else_block);
    decl_li.extend(chain.decl_li);
    body_li.extend(chain.prelude_li);
    body_li.push(RoutineStmt::If(Box::new(chain.stmt)));
    Ok(())
  }

  fn compile_loop(
    &mut self,
    body_li: &mut Vec<RoutineStmt>,
    _decl_li: &mut Vec<DeclareStmt>,
  ) -> Result<()> {
    let label = self.pending_label.take();
    self.expect_word("LOOP")?;
    let body = self.compile_body_until(&["END"])?;
    self.expect_word("END")?;
    self.expect_word("LOOP")?;
    if self.peek_name().is_some() {
      self.bump();
    }
    self.expect_symbol(";")?;
    body_li.push(RoutineStmt::Loop(Box::new(LoopStmt {
      label: label.map(Into::into),
      body: Box::new(body),
    })));
    Ok(())
  }

  fn compile_while(
    &mut self,
    body_li: &mut Vec<RoutineStmt>,
    decl_li: &mut Vec<DeclareStmt>,
  ) -> Result<()> {
    let label = self.pending_label.take();
    self.expect_word("WHILE")?;
    let mut prelude_li = Vec::new();
    let cond = self.parse_expr(&mut prelude_li, decl_li)?;
    self.expect_word("LOOP")?;
    let user_body = self.compile_body_until(&["END"])?;
    self.expect_word("END")?;
    self.expect_word("LOOP")?;
    if self.peek_name().is_some() {
      self.bump();
    }
    self.expect_symbol(";")?;
    let mut inner_li = prelude_li;
    // `SQL NULL` is not `TRUE`, so an unknown predicate must exit the loop.
    let exit = RoutineExpr::IsTruth {
      expr: Box::new(cond),
      expected: TruthValue::True,
      negated: true,
    };
    inner_li.push(RoutineStmt::If(Box::new(IfStmt {
      branch_li: vec![IfBranch {
        condition: exit,
        body: Box::new(block_of(
          Vec::new(),
          vec![RoutineStmt::Exit { label: None }],
        )),
      }],
      else_block: None,
    })));
    inner_li.extend(user_body.body_li);
    let inner_decl = user_body.decl_li;
    body_li.push(RoutineStmt::Loop(Box::new(LoopStmt {
      label: label.map(Into::into),
      body: Box::new(block_of(inner_decl, inner_li)),
    })));
    Ok(())
  }

  fn compile_for(
    &mut self,
    body_li: &mut Vec<RoutineStmt>,
    decl_li: &mut Vec<DeclareStmt>,
  ) -> Result<()> {
    let label = self.pending_label.take();
    self.expect_word("FOR")?;
    let var = self.expect_name()?;
    self.expect_word("IN")?;
    let reverse = self.eat_word("REVERSE");
    if self.at_symbol("(") {
      self.bump();
      let cursor = self.render_for_select()?;
      return self.compile_for_cursor(body_li, decl_li, &var, cursor, label);
    }
    let cursor = self
      .peek_name()
      .and_then(|name| self.lookup_cursor(&name).cloned());
    if let Some(cursor) = cursor {
      self.bump();
      return self.compile_for_cursor(body_li, decl_li, &var, cursor, label);
    }
    let mut prelude_li = Vec::new();
    let mut from = self.parse_expr(&mut prelude_li, decl_li)?;
    self.expect_symbol("..")?;
    let mut to = self.parse_expr(&mut prelude_li, decl_li)?;
    let step = if self.eat_word("BY") {
      Some(self.parse_expr(&mut prelude_li, decl_li)?)
    } else {
      None
    };
    self.expect_word("LOOP")?;
    self.push_scope();
    let info = VarInfo {
      vm_name: var.clone(),
      record_known: false,
      collection: false,
    };
    self.bind(var.clone(), Bind::Var(info))?;
    let body = self.compile_body_until(&["END"])?;
    self.pop_scope();
    self.expect_word("END")?;
    self.expect_word("LOOP")?;
    if self.peek_name().is_some() {
      self.bump();
    }
    self.expect_symbol(";")?;
    if reverse {
      swap(&mut from, &mut to);
    }
    body_li.extend(prelude_li);
    body_li.push(RoutineStmt::For(Box::new(ForStmt {
      label: label.map(Into::into),
      var: var.into(),
      from,
      to,
      step,
      reverse,
      body: Box::new(body),
    })));
    Ok(())
  }

  fn compile_exit(
    &mut self,
    body_li: &mut Vec<RoutineStmt>,
    decl_li: &mut Vec<DeclareStmt>,
  ) -> Result<()> {
    self.expect_word("EXIT")?;
    let label = if self.peek_name().is_some() && !self.at_word("WHEN") {
      Some(self.expect_name()?)
    } else {
      None
    };
    if self.eat_word("WHEN") {
      let mut prelude_li = Vec::new();
      let cond = self.parse_expr(&mut prelude_li, decl_li)?;
      self.expect_symbol(";")?;
      body_li.extend(prelude_li);
      body_li.push(RoutineStmt::If(Box::new(IfStmt {
        branch_li: vec![IfBranch {
          condition: cond,
          body: Box::new(block_of(
            Vec::new(),
            vec![RoutineStmt::Exit {
              label: label.map(Into::into),
            }],
          )),
        }],
        else_block: None,
      })));
      return Ok(());
    }
    self.expect_symbol(";")?;
    body_li.push(RoutineStmt::Exit {
      label: label.map(Into::into),
    });
    Ok(())
  }

  fn compile_continue(
    &mut self,
    body_li: &mut Vec<RoutineStmt>,
    decl_li: &mut Vec<DeclareStmt>,
  ) -> Result<()> {
    self.expect_word("CONTINUE")?;
    let label = if self.peek_name().is_some() && !self.at_word("WHEN") {
      Some(self.expect_name()?)
    } else {
      None
    };
    if self.eat_word("WHEN") {
      let mut prelude_li = Vec::new();
      let cond = self.parse_expr(&mut prelude_li, decl_li)?;
      self.expect_symbol(";")?;
      body_li.extend(prelude_li);
      body_li.push(RoutineStmt::If(Box::new(IfStmt {
        branch_li: vec![IfBranch {
          condition: cond,
          body: Box::new(block_of(
            Vec::new(),
            vec![RoutineStmt::Continue {
              label: label.map(Into::into),
            }],
          )),
        }],
        else_block: None,
      })));
      return Ok(());
    }
    self.expect_symbol(";")?;
    body_li.push(RoutineStmt::Continue {
      label: label.map(Into::into),
    });
    Ok(())
  }
}

fn chain_from(arm_li: Vec<IfArm>, else_block: Option<RoutineBlock>) -> IfChain {
  let mut rev = arm_li.into_iter().rev();
  let Some(last) = rev.next() else {
    return IfChain {
      prelude_li: Vec::new(),
      decl_li: Vec::new(),
      stmt: IfStmt {
        branch_li: Vec::new(),
        else_block: else_block.map(Box::new),
      },
    };
  };
  let mut chain = build_arm(last, else_block);
  for arm in rev {
    let mut body_li = chain.prelude_li;
    body_li.push(RoutineStmt::If(Box::new(chain.stmt)));
    let else_block = Some(block_of(chain.decl_li, body_li));
    chain = build_arm(arm, else_block);
  }
  chain
}

fn build_arm(arm: IfArm, else_block: Option<RoutineBlock>) -> IfChain {
  IfChain {
    prelude_li: arm.prelude_li,
    decl_li: arm.decl_li,
    stmt: IfStmt {
      branch_li: vec![IfBranch {
        condition: arm.cond,
        body: Box::new(arm.body),
      }],
      else_block: else_block.map(Box::new),
    },
  }
}

pub(crate) fn assign(name: &str, value: RoutineExpr) -> RoutineStmt {
  RoutineStmt::Assign(Box::new(AssignStmt {
    place: RoutinePlace::Variable(name.to_owned().into()),
    value,
  }))
}

pub(crate) fn hidden_null(name: String) -> DeclareStmt {
  DeclareStmt {
    name: name.into(),
    kind: VarKind::Scalar,
    value: Some(RoutineExpr::Constant(OwnedDatum::Null)),
    constant: false,
    not_null: false,
  }
}

pub(crate) fn hidden_bool(name: String, value: bool) -> DeclareStmt {
  DeclareStmt {
    name: name.into(),
    kind: VarKind::Scalar,
    value: Some(RoutineExpr::Constant(OwnedDatum::Bool(value))),
    constant: false,
    not_null: false,
  }
}

pub(crate) fn hidden_int(name: String, value: i64) -> DeclareStmt {
  DeclareStmt {
    name: name.into(),
    kind: VarKind::Scalar,
    value: Some(RoutineExpr::Constant(OwnedDatum::Int8(value))),
    constant: false,
    not_null: false,
  }
}

pub(crate) fn push_rowcount_get(body_li: &mut Vec<RoutineStmt>) {
  body_li.push(RoutineStmt::GetDiag(Box::new(GetDiagStmt {
    stacked: false,
    item_li: vec![(
      DiagField::RowCount,
      RoutinePlace::Variable(sql_rowcount_name().into()),
    )],
  })));
}
