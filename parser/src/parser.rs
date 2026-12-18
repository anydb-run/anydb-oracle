//! Oracle parser marker, dialect binding and session options.

use anydb_base::EngineKind;
use anydb_sql_dialect::{OracleDialect, QuoteStyle, SqlDialect};
use anydb_sql_ir::{IrStmt, Result as IrResult, SqlParserSpi};

use crate::{Result, stmt};

/// Engine owning this front end.
pub const ENGINE: EngineKind = <OracleDialect as SqlDialect>::KIND;

/// Quote style the lexer applies to identifiers.
pub const QUOTE_STYLE: QuoteStyle = <OracleDialect as SqlDialect>::QUOTE_STYLE;

/// Default recursion budget for nested queries and expressions.
pub const MAX_PARSE_DEPTH: u16 = 100;

/// Per-session Oracle parser options.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ParseOpt {
  /// Whether a `PL/SQL` block may follow the SQL statement.
  pub plsql: bool,
  /// Recursion budget; `0` selects [`MAX_PARSE_DEPTH`].
  pub max_depth: u16,
}

/// Oracle SQL front-end marker.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct OracleParser;

impl SqlParserSpi for OracleParser {
  type ParseOpt = ParseOpt;

  fn parse_sql_with(sql: &str, opt: &Self::ParseOpt) -> IrResult<Vec<IrStmt>> {
    stmt::parse_script(sql, opt)
  }
}

/// Parses Oracle SQL with the default session options.
///
/// # Errors
///
/// Returns [`crate::ParseError`] for malformed, unsupported or over-deep input.
pub fn parse_native(sql: &str) -> Result<Vec<IrStmt>> {
  OracleParser::parse_sql(sql).map_err(Into::into)
}
