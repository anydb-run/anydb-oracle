//! Oracle (IvorySQL semantics + TNS Thin) native diagnostics.
//!
//! The crate maps shared engine failures onto the `ORA-xxxxx` diagnostic a TNS
//! client expects and owns the canonical error type reused by the Oracle
//! parser, protocol, system-view, PL/SQL, replication and server crates.
//!
//! - [`OraSpec`] is one Oracle 19c/23ai catalogue definition: numeric `ORA`
//!   number, `ORA-xxxxx` spelling, SQLSTATE, PL/SQL condition and message.
//! - [`lookup_ora`], [`lookup_sqlstate`] and [`lookup_condition`] resolve the
//!   catalogue; [`format_ora_code`] renders an arbitrary numeric code.
//! - [`OracleDiag`] is a fully resolved diagnostic whose message is borrowed
//!   from the catalogue or owned when the runtime overrides it.
//! - [`validate_pragma_exception_init`] mirrors IvorySQL's
//!   `pl_exception_type.c` SQLCODE validation.
//! - [`Error`] keeps the canonical engine failure and exposes [`Error::diag`].
//!
//! The generated catalogue lives in three sorted shards per index so no source
//! file exceeds 800 lines.

#![cfg_attr(docsrs, feature(doc_cfg))]
#![forbid(unsafe_code)]

mod catalogue;
mod diag;
mod error;

pub use catalogue::{
  ANSI_NO_DATA_FOUND, ORA_CNT, ORA_CONNECT_BY_LOOP, ORA_MERGE_SOURCE_UNSTABLE,
  ORA_SEQUENCE_NOT_YET_DEFINED, OraSpec, PRAGMA_EXCLUDED_SQLCODE, PRAGMA_MIN_SQLCODE,
  lookup_condition, lookup_ora, lookup_sqlstate, ora_iter, validate_pragma_exception_init,
};
pub use diag::{OracleDiag, format_ora_code, map_base_error};
pub use error::{Error, Result};
