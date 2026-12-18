//! Package specifications, bodies and session-scoped package state.

use anydb_base::OwnedDatum;
use anydb_sql_dialect::{OracleDialect, SqlDialect};
use anydb_sql_vm::{DeclareStmt, EvalPolicy, RoutineBlock, RoutineHostSpi, RoutineVm};
use ihash::{HashMap, HashMapExt, HashSet, HashSetExt};

use crate::{
  Error, Result,
  compile::{CompiledRoutine, Param, RoutineKind},
  run::{RunOutcome, declare, invoke_with_binding, read_var},
  state::PackageState,
};

/// One package variable declaration.
#[derive(Debug, Clone)]
pub struct PackageVar {
  /// Folded declaration name.
  pub name: String,
  /// Name bound in the VM root scope.
  pub vm_name: String,
  /// Lowered declaration.
  pub decl: DeclareStmt,
  /// Whether external callers may observe the variable.
  pub public: bool,
}

/// One routine signature declared by a package specification.
#[derive(Debug, Clone)]
pub struct RoutineSig {
  /// Folded routine name.
  pub name: String,
  /// Procedure or function.
  pub kind: RoutineKind,
  /// Declared parameters.
  pub param_li: Vec<Param>,
  /// Declared result type text.
  pub return_type: Option<String>,
}

/// `CREATE PACKAGE` specification.
#[derive(Debug, Clone)]
pub struct PackageSpec {
  /// Folded package name.
  pub name: String,
  /// Public variables.
  pub var_li: Vec<PackageVar>,
  /// Public routine signatures.
  pub routine_li: Vec<RoutineSig>,
  /// Public exception names.
  pub exception_li: Vec<String>,
}

/// `CREATE PACKAGE BODY` implementation.
#[derive(Debug, Clone)]
pub struct PackageBody {
  /// Folded package name.
  pub name: String,
  /// Body-only variables.
  pub var_li: Vec<PackageVar>,
  /// Routine bodies, both public and private.
  pub routine_li: Vec<CompiledRoutine>,
  /// Optional package initialization block.
  pub init_block: Option<RoutineBlock>,
}

/// One live package instance bound to a session.
#[derive(Debug, Clone)]
pub struct PackageRuntime {
  spec: PackageSpec,
  body: PackageBody,
  state: PackageState,
  var_li: Vec<PackageVar>,
  var_idx: HashMap<String, usize>,
  routine_idx: HashMap<String, usize>,
  public_li: HashSet<String>,
  private_li: HashSet<String>,
}

impl PackageRuntime {
  /// Binds one specification to its body.
  ///
  /// # Errors
  ///
  /// Returns an error when the names differ, a specification routine lacks a
  /// body, or a variable is declared twice.
  pub fn new(spec: PackageSpec, body: PackageBody) -> Result<Self> {
    if spec.name != body.name {
      return Err(Error::Parse {
        offset: 0,
        message: String::from("package specification and body names differ"),
      });
    }
    let body_name_li: HashSet<&str> = body
      .routine_li
      .iter()
      .map(|routine| routine.name.as_str())
      .collect();
    let mut public_li = HashSet::new();
    for sig in &spec.routine_li {
      if !body_name_li.contains(sig.name.as_str()) {
        return Err(Error::UndefinedName(sig.name.clone()));
      }
      public_li.insert(sig.name.clone());
    }
    let private_li = body
      .routine_li
      .iter()
      .filter(|routine| !public_li.contains(routine.name.as_str()))
      .map(|routine| routine.name.clone())
      .collect();
    let routine_idx: HashMap<String, usize> = body
      .routine_li
      .iter()
      .enumerate()
      .map(|(index, routine)| (routine.name.clone(), index))
      .collect();
    let mut var_li: Vec<PackageVar> = spec.var_li.clone();
    let mut var_idx = HashMap::new();
    for (index, var) in var_li.iter().enumerate() {
      var_idx.insert(var.name.clone(), index);
    }
    for var in &body.var_li {
      if var_idx.contains_key(&var.name) {
        return Err(Error::DuplicateName(var.name.clone()));
      }
      var_idx.insert(var.name.clone(), var_li.len());
      var_li.push(var.clone());
    }
    let state = PackageState::new(spec.name.clone());
    Ok(Self {
      spec,
      body,
      state,
      var_li,
      var_idx,
      routine_idx,
      public_li,
      private_li,
    })
  }

  /// Package specification.
  #[must_use]
  pub fn spec(&self) -> &PackageSpec {
    &self.spec
  }

  /// Package body.
  #[must_use]
  pub fn body(&self) -> &PackageBody {
    &self.body
  }

  /// Current session state.
  #[must_use]
  pub fn state(&self) -> &PackageState {
    &self.state
  }

  /// Whether one routine is visible outside the package.
  #[must_use]
  pub fn is_public(&self, name: &str) -> bool {
    self.public_li.contains(name)
  }

  /// Whether one routine is body-private.
  #[must_use]
  pub fn is_private(&self, name: &str) -> bool {
    self.private_li.contains(name)
  }

  /// Serializes the session state for `IdleConnPool` dehydration.
  pub fn dehydrate(&self) -> Result<Vec<u8>> {
    self.state.encode()
  }

  /// Restores a dehydrated session state.
  pub fn rehydrate(&mut self, bytes: &[u8]) -> Result<()> {
    let state = PackageState::decode(bytes)?;
    if state.name() != self.spec.name {
      return Err(Error::StateCorrupt("package name mismatch"));
    }
    self.state = state;
    Ok(())
  }

  /// Runs the initialization block exactly once per session.
  pub async fn ensure_initialized<H: RoutineHostSpi>(&mut self, host: &mut H) -> Result<()> {
    if self.state.is_initialized() {
      return Ok(());
    }
    let mut vm = RoutineVm::<&mut H, OracleDialect>::with_dialect(host);
    for var in &self.var_li {
      let value = self.var_value(var, &vm)?;
      declare(
        &mut vm,
        &var.vm_name,
        value,
        var.decl.constant,
        var.decl.not_null,
      )?;
    }
    if let Some(block) = &self.body.init_block {
      vm.run(block).await?;
    }
    let mut value_li = Vec::with_capacity(self.var_li.len());
    for var in &self.var_li {
      value_li.push((var.name.clone(), read_var(&vm, &var.vm_name)));
    }
    for (name, value) in value_li {
      if let Some(value) = value {
        self.state.set(name, value)?;
      }
    }
    self.state.set_initialized(true);
    Ok(())
  }

  /// Invokes one public package routine.
  pub async fn invoke<H: RoutineHostSpi>(
    &mut self,
    name: &str,
    arg_li: &[OwnedDatum],
    host: &mut H,
  ) -> Result<RunOutcome> {
    if !self.is_public(name) {
      return Err(Error::UndefinedName(name.to_owned()));
    }
    self.ensure_initialized(host).await?;
    let index = *self
      .routine_idx
      .get(name)
      .ok_or_else(|| Error::UndefinedName(name.to_owned()))?;
    let routine = self
      .body
      .routine_li
      .get(index)
      .cloned()
      .ok_or_else(|| Error::UndefinedName(name.to_owned()))?;
    let mut bind_li = Vec::with_capacity(self.var_li.len());
    let mut capture_li = Vec::with_capacity(self.var_li.len());
    for var in &self.var_li {
      let value = self
        .state
        .get(&var.name)
        .cloned()
        .unwrap_or(OwnedDatum::Null);
      bind_li.push((
        var.vm_name.clone(),
        value,
        var.decl.constant,
        var.decl.not_null,
      ));
      capture_li.push((var.name.clone(), var.vm_name.clone()));
    }
    let outcome = invoke_with_binding(&routine, host, arg_li, &bind_li, &capture_li).await?;
    for (name, value) in &outcome.var_li {
      if self.var_idx.contains_key(name) {
        self.state.set(name.clone(), value.clone())?;
      }
    }
    Ok(outcome)
  }

  fn var_value<H: RoutineHostSpi, D: SqlDialect>(
    &self,
    var: &PackageVar,
    vm: &RoutineVm<H, D>,
  ) -> Result<OwnedDatum> {
    if let Some(value) = self.state.get(&var.name) {
      return Ok(value.clone());
    }
    match &var.decl.value {
      Some(expr) => {
        Ok(expr.eval_with(vm.scope(), EvalPolicy::for_dialect::<OracleDialect>(), 0)?)
      }
      None => Ok(OwnedDatum::Null),
    }
  }
}
