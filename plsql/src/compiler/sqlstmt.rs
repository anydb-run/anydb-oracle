//! Statement-level SQL, `RAISE`, `EXECUTE IMMEDIATE` and `RETURN` lowering.

use anydb_base::OwnedDatum;
use anydb_sql_vm::{
  DeclareStmt, Diagnostic, ExecuteStmt, HostOp, HostOpStmt, RaiseFormat, RaiseLevel, RaiseOption,
  RaiseStmt, RoutineExpr, RoutineStmt, SqlSource,
};

use super::{Bind, Compiler, decl::exception_state, stmt::push_rowcount_get};
use crate::{Error, Result};

impl Compiler<'_> {
  /// Parses `RAISE_APPLICATION_ERROR(code, message [, keep])`.
  pub(crate) fn compile_raise_app(
    &mut self,
    body_li: &mut Vec<RoutineStmt>,
    decl_li: &mut Vec<DeclareStmt>,
  ) -> Result<()> {
    self.expect_word("RAISE_APPLICATION_ERROR")?;
    self.expect_symbol("(")?;
    let mut code_li = Vec::new();
    let code_expr = self.parse_expr(&mut code_li, decl_li)?;
    let code =
      const_i64(&code_expr).ok_or(Error::Unsupported("dynamic RAISE_APPLICATION_ERROR code"))?;
    if !(-20_999..=-20_000).contains(&code) {
      return Err(Error::InvalidErrorNumber);
    }
    self.expect_symbol(",")?;
    let message = self.parse_expr(&mut code_li, decl_li)?;
    if self.eat_symbol(",") {
      let _keep = self.parse_expr(&mut code_li, decl_li)?;
    }
    self.expect_symbol(")")?;
    self.expect_symbol(";")?;
    body_li.extend(code_li);
    let state = exception_state(i32::try_from(code).unwrap_or(-20_000))?;
    let diagnostic = Diagnostic::new(state, "user application error");
    body_li.push(RoutineStmt::Raise(Box::new(RaiseStmt {
      level: RaiseLevel::Exception,
      format: RaiseFormat::Message,
      condition: Some(diagnostic),
      message: None,
      arg_li: Vec::new(),
      using_li: vec![(RaiseOption::Message, message)],
    })));
    Ok(())
  }

  /// Parses `RAISE [name]`.
  pub(crate) fn compile_raise(&mut self, body_li: &mut Vec<RoutineStmt>) -> Result<()> {
    self.expect_word("RAISE")?;
    if self.eat_symbol(";") {
      body_li.push(RoutineStmt::Rethrow);
      return Ok(());
    }
    let name = self.expect_name()?;
    let state = match self.lookup(&name) {
      Some(Bind::Exception(state)) => *state,
      Some(Bind::Var(_) | Bind::Cursor(_)) | None => {
        return Err(Error::UndefinedName(name));
      }
    };
    self.expect_symbol(";")?;
    let diagnostic = Diagnostic::new(state, name);
    body_li.push(RoutineStmt::Raise(Box::new(RaiseStmt::exception(
      diagnostic,
    ))));
    Ok(())
  }

  /// Parses `EXECUTE IMMEDIATE ... [INTO ...] [USING ...]`.
  pub(crate) fn compile_execute_immediate(
    &mut self,
    body_li: &mut Vec<RoutineStmt>,
    decl_li: &mut Vec<DeclareStmt>,
  ) -> Result<()> {
    self.expect_word("EXECUTE")?;
    self.expect_word("IMMEDIATE")?;
    let mut prelude_li = Vec::new();
    let sql = self.parse_expr(&mut prelude_li, decl_li)?;
    let mut into_li = Vec::new();
    let mut strict = false;
    if self.eat_word("INTO") {
      if self.eat_word("BULK") {
        return Err(Error::Unsupported("EXECUTE IMMEDIATE BULK COLLECT"));
      }
      strict = true;
      loop {
        into_li.push(self.parse_place(&mut prelude_li, decl_li)?);
        if !self.eat_symbol(",") {
          break;
        }
      }
    }
    let mut arg_li = Vec::new();
    if self.eat_word("USING") {
      loop {
        arg_li.push(self.parse_expr(&mut prelude_li, decl_li)?);
        if !self.eat_symbol(",") {
          break;
        }
      }
    }
    self.expect_symbol(";")?;
    body_li.extend(prelude_li);
    body_li.push(RoutineStmt::Execute(Box::new(ExecuteStmt {
      source: SqlSource::Dynamic(Box::new(sql)),
      arg_li,
      into_li,
      strict,
    })));
    push_rowcount_get(body_li);
    Ok(())
  }

  /// Parses one `RETURN [expr]`.
  pub(crate) fn compile_return(
    &mut self,
    body_li: &mut Vec<RoutineStmt>,
    decl_li: &mut Vec<DeclareStmt>,
  ) -> Result<()> {
    self.expect_word("RETURN")?;
    if self.eat_symbol(";") {
      body_li.push(RoutineStmt::Return(None));
      return Ok(());
    }
    let mut prelude_li = Vec::new();
    let value = self.parse_expr(&mut prelude_li, decl_li)?;
    self.expect_symbol(";")?;
    body_li.extend(prelude_li);
    body_li.push(RoutineStmt::Return(Some(Box::new(value))));
    Ok(())
  }

  /// Parses one `SELECT ... INTO` or `SELECT ... BULK COLLECT INTO`.
  pub(crate) fn compile_select(
    &mut self,
    body_li: &mut Vec<RoutineStmt>,
    decl_li: &mut Vec<DeclareStmt>,
  ) -> Result<()> {
    let rendered = self.render_select(body_li, decl_li)?;
    if rendered.bulk {
      let Some(coll) = rendered.into_li.first() else {
        return Err(self.syntax("BULK COLLECT requires a target"));
      };
      let mut arg_li = Vec::new();
      let has_limit = rendered.limit.is_some();
      if let Some(limit) = &rendered.limit {
        arg_li.push(limit.clone());
      }
      arg_li.extend(rendered.arg_li);
      body_li.push(RoutineStmt::HostOp(Box::new(HostOpStmt {
        op: HostOp::BulkCollect {
          sql: rendered.sql.into(),
          has_limit,
        },
        arg_li,
        into_li: vec![coll.clone()],
      })));
      let coll = coll.clone();
      return self.finish_bulk(body_li, decl_li, &coll, None);
    }
    let strict = !rendered.into_li.is_empty();
    body_li.push(RoutineStmt::Execute(Box::new(ExecuteStmt {
      source: SqlSource::Static(rendered.sql.into()),
      arg_li: rendered.arg_li,
      into_li: rendered.into_li,
      strict,
    })));
    push_rowcount_get(body_li);
    Ok(())
  }

  /// Parses one DML statement.
  pub(crate) fn compile_dml(
    &mut self,
    body_li: &mut Vec<RoutineStmt>,
    decl_li: &mut Vec<DeclareStmt>,
  ) -> Result<()> {
    let rendered = self.render_dml(body_li, decl_li)?;
    body_li.push(RoutineStmt::Execute(Box::new(ExecuteStmt {
      source: SqlSource::Static(rendered.sql.into()),
      arg_li: rendered.arg_li,
      into_li: Vec::new(),
      strict: false,
    })));
    push_rowcount_get(body_li);
    Ok(())
  }
}

fn const_i64(expr: &RoutineExpr) -> Option<i64> {
  match expr {
    RoutineExpr::Constant(OwnedDatum::Int1(value)) => Some(i64::from(*value)),
    RoutineExpr::Constant(OwnedDatum::Int2(value)) => Some(i64::from(*value)),
    RoutineExpr::Constant(OwnedDatum::Int4(value)) => Some(i64::from(*value)),
    RoutineExpr::Constant(OwnedDatum::Int8(value)) => Some(*value),
    RoutineExpr::Constant(OwnedDatum::Int128(value)) => i64::try_from(value.get()).ok(),
    RoutineExpr::Negate(inner) => const_i64(inner).map(|value| -value),
    _ => None,
  }
}
