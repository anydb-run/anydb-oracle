//! Public compilation entry points and the compiled program model.

use anydb_sql_vm::{RoutineBlock, RoutineExpr};

use crate::{
  Result, compiler,
  package::{PackageBody, PackageSpec},
  trigger::CompiledTrigger,
};

/// One compiled PL/SQL program.
#[derive(Debug, Clone)]
pub enum Program {
  /// Anonymous `DECLARE ... BEGIN ... END;` block.
  Block(CompiledBlock),
  /// Stored procedure or function.
  Routine(CompiledRoutine),
  /// Package specification or package body.
  Package(PackageProgram),
  /// `CREATE [OR REPLACE] TRIGGER` statement.
  Trigger(Box<CompiledTrigger>),
}

/// One compiled package half.
#[derive(Debug, Clone)]
pub enum PackageProgram {
  /// `CREATE PACKAGE` specification.
  Spec(PackageSpec),
  /// `CREATE PACKAGE BODY` implementation.
  Body(PackageBody),
}

/// One anonymous block ready to run on the shared routine VM.
#[derive(Debug, Clone)]
pub struct CompiledBlock {
  /// Lowered entry block.
  pub block: RoutineBlock,
  /// Whether the block declares `PRAGMA AUTONOMOUS_TRANSACTION`.
  pub autonomous: bool,
}

/// Declaration kind of one stored program.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RoutineKind {
  /// `PROCEDURE`.
  Procedure,
  /// `FUNCTION`.
  Function,
}

impl RoutineKind {
  /// Whether this routine returns a scalar value.
  #[must_use]
  pub const fn is_function(self) -> bool {
    matches!(self, Self::Function)
  }
}

/// Argument passing mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParamMode {
  /// `IN` argument, the default.
  In,
  /// `OUT` argument.
  Out,
  /// `IN OUT` argument.
  InOut,
}

impl ParamMode {
  /// Whether the caller supplies a value.
  #[must_use]
  pub const fn is_input(self) -> bool {
    matches!(self, Self::In | Self::InOut)
  }

  /// Whether the routine returns a value through this parameter.
  #[must_use]
  pub const fn is_output(self) -> bool {
    matches!(self, Self::Out | Self::InOut)
  }
}

/// One compiled routine parameter.
#[derive(Debug, Clone)]
pub struct Param {
  /// Folded declaration name.
  pub name: String,
  /// Variable name bound in the routine root scope.
  pub vm_name: String,
  /// Passing mode.
  pub mode: ParamMode,
  /// `DEFAULT` or `:=` expression evaluated when the caller omits the value.
  pub default: Option<RoutineExpr>,
  /// Whether the declared type is `%ROWTYPE`.
  pub rowtype: bool,
}

/// One stored routine lowered to the shared procedural VM.
#[derive(Debug, Clone)]
pub struct CompiledRoutine {
  /// Folded routine name.
  pub name: String,
  /// Procedure or function.
  pub kind: RoutineKind,
  /// Parameters in declaration order.
  pub param_li: Vec<Param>,
  /// Entry block executed by the shared VM.
  pub block: RoutineBlock,
  /// Whether the routine declares `PRAGMA AUTONOMOUS_TRANSACTION`.
  pub autonomous: bool,
  /// Declared result type text for functions.
  pub return_type: Option<String>,
}

impl CompiledRoutine {
  /// Number of parameters the caller must supply.
  #[must_use]
  pub fn input_cnt(&self) -> usize {
    self
      .param_li
      .iter()
      .filter(|param| param.mode.is_input())
      .count()
  }
}

/// Compiles one PL/SQL unit, dispatching on its leading keyword.
///
/// # Errors
///
/// Returns [`crate::Error`] when the source is malformed, exceeds a bound or
/// uses a construct the shared VM cannot express.
pub fn compile(source: &str) -> Result<Program> {
  compiler::compile_program(source)
}

/// Compiles one anonymous block and requires the whole input to be consumed.
///
/// # Errors
///
/// Returns [`crate::Error`] for malformed or oversized input and when the
/// source is not an anonymous block.
pub fn compile_block(source: &str) -> Result<CompiledBlock> {
  compiler::compile_anon(source)
}

/// Compiles one `CREATE [OR REPLACE] PROCEDURE|FUNCTION` statement.
///
/// # Errors
///
/// Returns [`crate::Error`] for malformed or oversized input and when the
/// source is not a stored routine.
pub fn compile_routine(source: &str) -> Result<CompiledRoutine> {
  compiler::compile_routine_source(source)
}

/// Compiles one package specification or package body.
///
/// # Errors
///
/// Returns [`crate::Error`] for malformed or oversized input and when the
/// source is not a package unit.
pub fn compile_package(source: &str) -> Result<PackageProgram> {
  compiler::compile_package_source(source)
}

/// Compiles a package body against the public declarations of `spec`.
///
/// The body compiler resolves specification variables, so a body routine may
/// reference a public package variable without redeclaring it.
///
/// # Errors
///
/// Returns [`crate::Error`] for malformed or oversized input and when the
/// source is not a package body.
pub fn compile_package_body(spec: &PackageSpec, source: &str) -> Result<PackageBody> {
  compiler::compile_package_body_source(spec, source)
}

/// Compiles one `CREATE [OR REPLACE] TRIGGER` statement.
///
/// # Errors
///
/// Returns [`crate::Error`] for malformed or oversized input and when the
/// source is not an Oracle trigger.
pub fn compile_trigger(source: &str) -> Result<CompiledTrigger> {
  compiler::compile_trigger_source(source)
}
