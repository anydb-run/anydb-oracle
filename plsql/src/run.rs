//! Execution helpers driving compiled PL/SQL on the shared routine VM.
//!
//! Every host future completes on the owning `hio` reactor. `anydb_sql_vm`
//! implements [`RoutineHostSpi`] for `&mut H`, so the helpers hand the caller's
//! borrowed host straight to the VM and keep recorded side effects inspectable
//! without a second forwarding shell.

use core::mem;

use anydb_base::OwnedDatum;
use anydb_sql_dialect::{OracleDialect, SqlDialect};
use anydb_sql_vm::{
  AssignStmt, CallCfg, DeclareStmt, EvalPolicy, RoutineBlock, RoutineExpr, RoutineHostSpi,
  RoutineOutput, RoutinePlace, RoutineStmt, RoutineVm, VarKind, VarValue,
};

use crate::{
  Error, Result,
  compile::{CompiledBlock, CompiledRoutine},
  compiler::HIDDEN,
};

/// One root-binding triple: name, value, constant and `NOT NULL` flags.
pub(crate) type BindTuple = (String, OwnedDatum, bool, bool);

/// Result of one PL/SQL invocation.
#[derive(Debug, Clone, Default)]
pub struct RunOutcome {
  /// Frozen routine output.
  pub output: RoutineOutput,
  /// Values returned through `OUT` parameters or captured block variables.
  pub var_li: Vec<(String, OwnedDatum)>,
  /// Whether the last host statement found a row.
  pub found: bool,
  /// Row count reported by the last host statement.
  pub row_count: u64,
}

impl RunOutcome {
  /// Value of one `OUT` parameter or captured variable.
  #[must_use]
  pub fn value(&self, name: &str) -> Option<&OwnedDatum> {
    self
      .var_li
      .iter()
      .find_map(|(key, value)| (key == name).then_some(value))
  }
}

/// Runs one compiled anonymous block and captures its scalar variables.
pub async fn run_block<H: RoutineHostSpi>(
  compiled: &CompiledBlock,
  host: &mut H,
  cfg: CallCfg,
) -> Result<RunOutcome> {
  let mut block = compiled.block.clone();
  let capture_li = capture_name_li(&block);
  let mut vm = RoutineVm::<&mut H, OracleDialect>::with_dialect(host).with_call_cfg(cfg);
  for (_, capture) in &capture_li {
    declare(&mut vm, capture, OwnedDatum::Null, false, false)?;
  }
  append_capture(&mut block, &capture_li);
  let output = vm.run(&block).await?;
  let var_li = capture_li
    .iter()
    .filter_map(|(original, capture)| read_var(&vm, capture).map(|value| (original.clone(), value)))
    .collect();
  let outcome = RunOutcome {
    output,
    var_li,
    found: vm.found(),
    row_count: vm.row_count(),
  };
  Ok(outcome)
}

/// Invokes one compiled routine with positional arguments.
pub async fn invoke<H: RoutineHostSpi>(
  routine: &CompiledRoutine,
  host: &mut H,
  arg_li: &[OwnedDatum],
) -> Result<RunOutcome> {
  invoke_with_binding(routine, host, arg_li, &[], &[]).await
}

/// Invokes one compiled routine with additional package bindings.
pub(crate) async fn invoke_with_binding<H: RoutineHostSpi>(
  routine: &CompiledRoutine,
  host: &mut H,
  arg_li: &[OwnedDatum],
  bind_li: &[BindTuple],
  capture_li: &[(String, String)],
) -> Result<RunOutcome> {
  let input_cnt = routine.input_cnt();
  if arg_li.len() > input_cnt {
    return Err(Error::ArgCount {
      got: arg_li.len(),
      want: input_cnt,
    });
  }
  let mut vm = RoutineVm::<&mut H, OracleDialect>::with_dialect(host);
  for (name, value, constant, not_null) in bind_li {
    declare(&mut vm, name, value.clone(), *constant, *not_null)?;
  }
  let mut supplied = 0usize;
  for param in &routine.param_li {
    let value = if param.mode.is_input() {
      match arg_li.get(supplied) {
        Some(value) => {
          supplied += 1;
          value.clone()
        }
        None => match &param.default {
          Some(expr) => {
            expr.eval_with(vm.scope(), EvalPolicy::for_dialect::<OracleDialect>(), 0)?
          }
          None => {
            return Err(Error::ArgCount {
              got: supplied,
              want: input_cnt,
            });
          }
        },
      }
    } else {
      OwnedDatum::Null
    };
    declare(&mut vm, &param.vm_name, value, false, false)?;
  }
  let output = vm.run(&routine.block).await?;
  let mut var_li = Vec::new();
  for param in &routine.param_li {
    if param.mode.is_output()
      && let Some(value) = read_var(&vm, &param.vm_name)
    {
      var_li.push((param.name.clone(), value));
    }
  }
  for (user_name, vm_name) in capture_li {
    if let Some(value) = read_var(&vm, vm_name) {
      var_li.push((user_name.clone(), value));
    }
  }
  Ok(RunOutcome {
    output,
    var_li,
    found: vm.found(),
    row_count: vm.row_count(),
  })
}

/// Declares one root-scope scalar.
pub(crate) fn declare<H: RoutineHostSpi, D: SqlDialect>(
  vm: &mut RoutineVm<H, D>,
  name: &str,
  value: OwnedDatum,
  constant: bool,
  not_null: bool,
) -> Result<()> {
  vm.scope_mut()
    .declare(name.to_owned(), VarValue::Scalar(value), constant, not_null)
    .map(|_| ())
    .map_err(Error::from)
}

/// Reads one root-scope scalar.
pub(crate) fn read_var<H: RoutineHostSpi, D: SqlDialect>(
  vm: &RoutineVm<H, D>,
  name: &str,
) -> Option<OwnedDatum> {
  match vm.scope().lookup(name) {
    Some(VarValue::Scalar(value)) => Some(value.clone()),
    Some(VarValue::Null) => Some(OwnedDatum::Null),
    Some(VarValue::Record(_) | VarValue::Array(_)) | None => None,
  }
}

fn capture_name_li(block: &RoutineBlock) -> Vec<(String, String)> {
  block
    .decl_li
    .iter()
    .enumerate()
    .filter(|(_, decl)| is_scalar(decl) && !decl.name.as_str().starts_with(HIDDEN))
    .map(|(index, decl)| {
      (
        decl.name.as_str().to_owned(),
        format!("{HIDDEN}cap:{index}"),
      )
    })
    .collect()
}

fn is_scalar(decl: &DeclareStmt) -> bool {
  matches!(decl.kind, VarKind::Scalar)
}

pub(crate) fn append_capture(block: &mut RoutineBlock, capture_li: &[(String, String)]) {
  if capture_li.is_empty() {
    return;
  }
  // Copy before every `RETURN`, because leaving the routine skips the
  // end-of-block copies below.
  inject_capture_block(block, capture_li);
  append_capture_body(&mut block.body_li, capture_li);
  for handler in &mut block.handler_li {
    append_capture_body(&mut handler.body.body_li, capture_li);
  }
}

fn inject_capture_block(block: &mut RoutineBlock, capture_li: &[(String, String)]) {
  inject_capture_body(&mut block.body_li, capture_li);
  for handler in &mut block.handler_li {
    inject_capture_block(&mut handler.body, capture_li);
  }
}

fn inject_capture_body(body_li: &mut Vec<RoutineStmt>, capture_li: &[(String, String)]) {
  let stmt_li = mem::take(body_li);
  let mut out_li = Vec::with_capacity(stmt_li.len().saturating_add(capture_li.len()));
  for mut stmt in stmt_li {
    instrument_stmt(&mut stmt, capture_li);
    if matches!(stmt, RoutineStmt::Return(_)) {
      append_capture_body(&mut out_li, capture_li);
    }
    out_li.push(stmt);
  }
  *body_li = out_li;
}

fn instrument_stmt(stmt: &mut RoutineStmt, capture_li: &[(String, String)]) {
  match stmt {
    RoutineStmt::If(if_stmt) => {
      for branch in &mut if_stmt.branch_li {
        inject_capture_block(&mut branch.body, capture_li);
      }
      if let Some(block) = &mut if_stmt.else_block {
        inject_capture_block(block, capture_li);
      }
    }
    RoutineStmt::While(while_stmt) => inject_capture_block(&mut while_stmt.body, capture_li),
    RoutineStmt::Loop(loop_stmt) => inject_capture_block(&mut loop_stmt.body, capture_li),
    RoutineStmt::For(for_stmt) => inject_capture_block(&mut for_stmt.body, capture_li),
    RoutineStmt::Block(block) => inject_capture_block(block, capture_li),
    _ => {}
  }
}

fn append_capture_body(body_li: &mut Vec<RoutineStmt>, capture_li: &[(String, String)]) {
  for (original, capture) in capture_li {
    body_li.push(RoutineStmt::Assign(Box::new(AssignStmt {
      place: RoutinePlace::Variable(capture.to_owned().into()),
      value: RoutineExpr::Variable(original.to_owned().into()),
    })));
  }
}
