//! Oracle SQL front end.
//!
//! The crate implements the shared [`anydb_sql_ir::SqlParserSpi`] contract with
//! a pure-Rust lexer and recursive-descent / Pratt parser, lowering Oracle
//! statements onto the engine-neutral [`anydb_sql_ir::IrStmt`] tree without
//! changing the IR.
//!
//! Oracle forms that the shared IR does not model directly are preserved on
//! existing nodes:
//!
//! - `FROM DUAL` normalizes to an empty `FROM` list, the documented
//!   single-row source of [`anydb_sql_ir::SelectCore`].
//! - Legacy `(+)` predicates fold into `LEFT` / `RIGHT` joins; a two-sided
//!   marker is rejected.
//! - Hierarchical clauses fill the typed `QueryStmt::hierarchy` field, while
//!   `LEVEL`, `ROWNUM`, `ROWID` and `CONNECT_BY_ISLEAF` stay ordinary column
//!   references. `ORDER SIBLINGS BY` keeps its keys in the shared `ORDER BY`
//!   list and sets `QueryStmt::sibling_order`.
//! - `INSERT ALL` / `INSERT FIRST` and `MERGE` map onto the existing insert and
//!   merge nodes. A `WHEN MATCHED` update followed by `DELETE WHERE` stays one
//!   update arm carrying the post-update predicate. `INSERT FIRST` and `ELSE`
//!   guards use `IS DISTINCT FROM TRUE`, so a `NULL` condition behaves like
//!   `FALSE` instead of propagating through `NOT`.
//! - `RETURNING <expr_list> INTO <bind_list>` on `INSERT`, `UPDATE`, `DELETE`
//!   and `MERGE` keeps the returned expressions in `returning_li` and the
//!   output targets in the separate `returning_into_li` vector, so a bind
//!   target never becomes a `SELECT` column. The two lists must have the same
//!   length.
//! - `CREATE`/`DROP SYNONYM` and `COMMENT ON` lower onto the typed
//!   `IrStmt::Synonym` and `IrStmt::Comment` nodes.
//! - `CREATE`/`ALTER`/`DROP TABLE`, `CREATE`/`DROP INDEX`, `CREATE`/`DROP
//!   VIEW`, `DROP SEQUENCE`, `TRUNCATE`, `GRANT`, `REVOKE`, `CREATE USER`,
//!   `DROP USER` and `SET` / `ALTER SESSION SET` lower onto the shared DDL,
//!   account and session nodes. Oracle physical attributes such as
//!   `TABLESPACE`, `STORAGE`, `PCTFREE` and parallel degree are reported as
//!   unsupported instead of being discarded.
//!
//! Recursion is bounded by [`MAX_PARSE_DEPTH`] (overridable through
//! [`ParseOpt::max_depth`]); the lexer also caps input size and token count.

#![cfg_attr(docsrs, feature(doc_cfg))]
#![forbid(unsafe_code)]

mod admin;
mod ddl;
mod dml;
mod error;
mod expr;
mod from;
mod lexer;
mod outer_join;
mod outer_mark;
mod parser;
mod query;
mod sql_type;
mod stmt;
mod table;

pub use error::{ParseError, Result};
pub use parser::{ENGINE, MAX_PARSE_DEPTH, OracleParser, ParseOpt, QUOTE_STYLE, parse_native};
