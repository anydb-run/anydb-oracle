//! Oracle PL/SQL front end.
//!
//! The crate implements a bounded pure-Rust PL/SQL lexer and recursive-descent
//! compiler that lowers anonymous blocks, stored routines, cursors, exception
//! handlers and packages onto the shared async `!Send`
//! [`anydb_sql_vm::RoutineVm`]. Expression semantics come from
//! [`anydb_sql_dialect::OracleDialect`], while session-scoped package variables
//! live in an explicit dehydratable [`PackageState`].
//!
//! Oracle builtins, opaque collections and record fields that the shared VM
//! does not model are delegated through typed
//! [`anydb_sql_vm::HostOp`](anydb_sql_vm::HostOp) values handled by
//! [`anydb_sql_vm::RoutineHostSpi::eval_host_op`].

#![cfg_attr(docsrs, feature(doc_cfg))]
#![forbid(unsafe_code)]

pub mod builtin;
mod compile;
mod compiler;
mod error;
mod lex;
mod package;
mod plsql;
mod run;
mod state;
pub mod trigger;

pub use compile::{
  CompiledBlock, CompiledRoutine, PackageProgram, Param, ParamMode, Program, RoutineKind, compile,
  compile_block, compile_package, compile_package_body, compile_routine, compile_trigger,
};
pub use compiler::MAX_PARSE_DEPTH;
pub use error::{Error, Result};
pub use lex::{MAX_INPUT_BYTES, MAX_TOKEN_CNT};
pub use package::{PackageBody, PackageRuntime, PackageSpec, PackageVar, RoutineSig};
pub use plsql::{
  ENGINE, OraclePlsql, OracleRoutineVm, TRIGGER_META_KIND, is_routine_sql, routine_vm,
  trigger_dispatch,
};
pub use run::{RunOutcome, invoke, run_block};
pub use state::{
  MAX_PACKAGE_NAME_BYTES, MAX_PACKAGE_STATE_BYTES, MAX_PACKAGE_TEXT_BYTES, MAX_PACKAGE_VAR_CNT,
  PackageState,
};
