//! Assignment, record/collection target and procedure-call lowering.

use anydb_base::OwnedDatum;
use anydb_sql_vm::{
  AssignStmt, DeclareStmt, ExecuteStmt, HostOp, HostOpStmt, RoutineExpr, RoutinePlace, RoutineStmt,
  SqlSource,
};

use super::{Compiler, stmt::assign};
use crate::{
  Result,
  builtin::{LobKind, normalize, proc_out_mask},
  lex::TokenKind,
};

/// Assignment target shape.
enum Target {
  Place(RoutinePlace),
  OpaqueField { rec: String, field: String },
  OpaqueIndex { coll: String, index: RoutineExpr },
}

impl Compiler<'_> {
  /// Lowers one assignment or procedure-call statement.
  pub(crate) fn compile_assign_or_call(
    &mut self,
    body_li: &mut Vec<RoutineStmt>,
    decl_li: &mut Vec<DeclareStmt>,
  ) -> Result<()> {
    let start = self.pos;
    let mut prelude_li = Vec::new();
    let mut target_decl = Vec::new();
    let target = self.parse_target(&mut prelude_li, &mut target_decl)?;
    if let Some(target) = target
      && self.eat_symbol(":=")
    {
      let mut value_prelude = Vec::new();
      let value = self.parse_expr(&mut value_prelude, decl_li)?;
      self.expect_symbol(";")?;
      decl_li.extend(target_decl);
      body_li.extend(prelude_li);
      body_li.extend(value_prelude);
      self.push_assign(body_li, decl_li, target, value)?;
      return Ok(());
    }
    self.pos = start;
    self.compile_call(body_li, decl_li)
  }

  fn parse_target(
    &mut self,
    prelude_li: &mut Vec<RoutineStmt>,
    decl_li: &mut Vec<DeclareStmt>,
  ) -> Result<Option<Target>> {
    if self.at_symbol(":") {
      return self.trigger_place().map(|place| Some(Target::Place(place)));
    }
    if !matches!(self.cur().kind, TokenKind::Word | TokenKind::Quoted) {
      return Ok(None);
    }
    let name = self.expect_name()?;
    let Some(var) = self.lookup_var(&name).cloned() else {
      return Ok(None);
    };
    let mut place = RoutinePlace::Variable(var.vm_name.clone().into());
    loop {
      if self.eat_symbol(".") {
        let field = self.expect_name()?;
        if !var.record_known {
          return Ok(Some(Target::OpaqueField {
            rec: var.vm_name,
            field,
          }));
        }
        place = RoutinePlace::Field {
          base: Box::new(place),
          field: field.into(),
        };
      } else if self.eat_symbol("(") {
        let index = self.parse_expr(prelude_li, decl_li)?;
        self.expect_symbol(")")?;
        if var.collection {
          return Ok(Some(Target::OpaqueIndex {
            coll: var.vm_name,
            index,
          }));
        }
        place = RoutinePlace::Index {
          base: Box::new(place),
          index: Box::new(index),
        };
      } else {
        break;
      }
    }
    Ok(Some(Target::Place(place)))
  }

  fn push_assign(
    &mut self,
    body_li: &mut Vec<RoutineStmt>,
    decl_li: &mut Vec<DeclareStmt>,
    target: Target,
    value: RoutineExpr,
  ) -> Result<()> {
    match target {
      Target::Place(place) => {
        body_li.push(RoutineStmt::Assign(Box::new(AssignStmt { place, value })));
      }
      Target::OpaqueField { rec, field } => {
        let updated = self.host_eval(
          HostOp::RecordSet(field.into()),
          vec![RoutineExpr::Variable(rec.clone().into()), value],
          body_li,
          decl_li,
        )?;
        body_li.push(assign(&rec, updated));
      }
      Target::OpaqueIndex { coll, index } => {
        let updated = self.collection_set(
          RoutineExpr::Variable(coll.clone().into()),
          index,
          value,
          body_li,
          decl_li,
        )?;
        body_li.push(assign(&coll, updated));
      }
    }
    Ok(())
  }

  fn compile_call(
    &mut self,
    body_li: &mut Vec<RoutineStmt>,
    decl_li: &mut Vec<DeclareStmt>,
  ) -> Result<()> {
    let mut name = self.expect_name()?;
    while self.eat_symbol(".") {
      name.push('.');
      name.push_str(&self.expect_name()?);
    }
    let out_mask = proc_out_mask(&name);
    let mut arg_li = Vec::new();
    let mut into_li = Vec::new();
    if self.eat_symbol("(") && !self.eat_symbol(")") {
      let mut index = 0_usize;
      loop {
        let is_out = out_mask.is_some_and(|mask| mask.get(index).copied().unwrap_or(false));
        if is_out {
          let place = self.parse_place(body_li, decl_li)?;
          arg_li.push(place_value(&place));
          into_li.push(place);
        } else {
          arg_li.push(self.parse_expr(body_li, decl_li)?);
        }
        index = index.saturating_add(1);
        if self.eat_symbol(",") {
          continue;
        }
        self.expect_symbol(")")?;
        break;
      }
    }
    self.expect_symbol(";")?;
    if !into_li.is_empty() {
      if normalize(&name) == "DBMS_LOB.CREATETEMPORARY" {
        let kind = into_li
          .first()
          .and_then(|place| match place {
            RoutinePlace::Variable(vm_name) => self.lob_var_li.get(vm_name.as_str()).copied(),
            RoutinePlace::Field { .. } | RoutinePlace::Index { .. } => None,
          })
          .unwrap_or(LobKind::Clob);
        let tag = match kind {
          LobKind::Blob => "BLOB",
          LobKind::Clob => "CLOB",
        };
        arg_li.push(RoutineExpr::Constant(OwnedDatum::Text(tag.into())));
      }
      body_li.push(RoutineStmt::HostOp(Box::new(HostOpStmt {
        op: HostOp::Call {
          name: name.into(),
          has_out: true,
        },
        arg_li,
        into_li,
      })));
      return Ok(());
    }
    let mut sql = format!("CALL {name}");
    if !arg_li.is_empty() {
      sql.push('(');
      for index in 1..=arg_li.len() {
        if index > 1 {
          sql.push_str(", ");
        }
        sql.push('$');
        sql.push_str(index.to_string().as_str());
      }
      sql.push(')');
    }
    body_li.push(RoutineStmt::Execute(Box::new(ExecuteStmt {
      source: SqlSource::Static(sql.into()),
      arg_li,
      into_li: Vec::new(),
      strict: false,
    })));
    Ok(())
  }
}

/// Current value expression of an `IN OUT` place.
fn place_value(place: &RoutinePlace) -> RoutineExpr {
  match place {
    RoutinePlace::Variable(name) => RoutineExpr::Variable(name.clone()),
    RoutinePlace::Field { base, field } => RoutineExpr::Field {
      base: Box::new(place_value(base)),
      field: field.clone(),
    },
    RoutinePlace::Index { base, index } => RoutineExpr::Index {
      base: Box::new(place_value(base)),
      index: index.clone(),
    },
  }
}
