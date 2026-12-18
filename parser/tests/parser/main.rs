//! Oracle SQL parser integration test suite.

mod ddl;
mod depth;
mod dml;
mod expr;
mod lexer;
mod outer_join;
mod parser;
mod select;
mod types;

use anydb_oracle_parser::OracleParser;
use anydb_sql_ir::{IrExpr, IrStmt, QueryStmt, Result, SelectCore, SetExpr, SqlParserSpi};

fn try_parse(sql: &str) -> Result<Vec<IrStmt>> {
  OracleParser::parse_sql(sql)
}

fn parse(sql: &str) -> Vec<IrStmt> {
  try_parse(sql).unwrap_or_else(|err| panic!("{sql}: {err:?}"))
}

fn query(sql: &str) -> QueryStmt {
  let mut statements = parse(sql);
  let Some(IrStmt::Select(query)) = statements.pop() else {
    panic!("expected SELECT: {sql}");
  };
  *query
}

fn core(query: &QueryStmt) -> &SelectCore {
  let SetExpr::Select(core) = &query.body else {
    panic!("expected a select core");
  };
  core
}

fn item_expr(sql: &str) -> IrExpr {
  let SetExpr::Select(core) = query(sql).body else {
    panic!("expected SELECT: {sql}");
  };
  core.item_li.into_iter().next().expect("select target").expr
}
