use anydb_oracle_parser::{OracleParser, ParseError, ParseOpt, parse_native};
use anydb_sql_ir::{Error as IrError, SqlParserSpi};

use super::try_parse;

/// Wraps `1` in `level_cnt` pairs of parentheses.
fn nested_paren(level_cnt: usize) -> String {
  let mut sql = String::with_capacity(level_cnt * 2 + 1);
  for _ in 0..level_cnt {
    sql.push('(');
  }
  sql.push('1');
  for _ in 0..level_cnt {
    sql.push(')');
  }
  sql
}

/// Builds `SELECT (SELECT (... 1 ...))` nested `level_cnt` levels deep.
fn nested_select(level_cnt: usize) -> String {
  let mut sql = String::new();
  for _ in 0..level_cnt {
    sql.push_str("SELECT (");
  }
  sql.push('1');
  for _ in 0..level_cnt {
    sql.push(')');
  }
  sql
}

/// Builds a `level_cnt`-deep chain of nested CTE bodies.
fn nested_cte(level_cnt: usize) -> String {
  let mut sql = String::new();
  for _ in 0..level_cnt {
    sql.push_str("WITH c AS (");
  }
  sql.push_str("SELECT 1 FROM DUAL");
  for _ in 0..level_cnt {
    sql.push_str(") SELECT * FROM c");
  }
  sql
}

#[test]
fn deep_expression_nesting_reports_the_recursive_sql_limit() {
  let err = parse_native(&format!("SELECT {} FROM DUAL", nested_paren(400)))
    .expect_err("deep parentheses exceed the depth budget");
  assert!(err.to_string().contains("ORA-00036"), "{err:?}");
}

#[test]
fn deep_query_and_cte_nesting_are_bounded() {
  for sql in [nested_select(400), nested_cte(400)] {
    let err = parse_native(&sql).expect_err("deep nesting exceeds the depth budget");
    assert!(err.to_string().contains("ORA-00036"), "{err:?}");
  }
}

#[test]
fn deep_set_parenthesis_nesting_is_bounded() {
  let mut sql = "(".repeat(400);
  sql.push_str("SELECT 1");
  sql.push_str(&")".repeat(400));
  let err = parse_native(&sql).expect_err("deep set parentheses exceed the depth budget");
  assert!(err.to_string().contains("ORA-00036"), "{err:?}");
}

#[test]
fn oversized_expression_chains_are_rejected() {
  let mut sql = String::from("SELECT 1 FROM t WHERE 1");
  for _ in 0..2_500 {
    sql.push_str(" + 1");
  }
  let err = parse_native(&sql).expect_err("expression node budget");
  assert!(
    matches!(err, ParseError::Syntax { ref message, .. } if message.contains("node limit")),
    "{err:?}"
  );
}

#[test]
fn extreme_nesting_returns_instead_of_overflowing_the_stack() {
  let err = parse_native(&format!("SELECT {} FROM DUAL", nested_paren(20_000)))
    .expect_err("unbounded nesting must stop at the depth budget");
  assert!(err.to_string().contains("ORA-00036"), "{err:?}");
}

#[test]
fn custom_depth_budget_rejects_modest_nesting() {
  let opt = ParseOpt {
    plsql: false,
    max_depth: 4,
  };
  assert!(OracleParser::parse_sql_with("SELECT 1 FROM DUAL", &opt).is_ok());
  assert!(OracleParser::parse_sql_with("SELECT (1) FROM DUAL", &opt).is_ok());
  assert!(matches!(
    OracleParser::parse_sql_with("SELECT ((1)) FROM DUAL", &opt),
    Err(IrError::DepthLimitExceeded)
  ));
}

#[test]
fn oversized_input_and_token_streams_are_rejected() {
  let oversized = format!("SELECT '{}' FROM DUAL", "a".repeat(1_048_576));
  let err = parse_native(&oversized).expect_err("oversized input");
  assert!(
    matches!(err, ParseError::Syntax { ref message, .. } if message.contains("input limit")),
    "{err:?}"
  );

  let mut many = String::from("SELECT 1");
  for _ in 0..40_000 {
    many.push_str(" + 1");
  }
  let err = parse_native(&many).expect_err("oversized token stream");
  assert!(
    matches!(err, ParseError::Syntax { ref message, .. } if message.contains("token stream")),
    "{err:?}"
  );
}

#[test]
fn malformed_sql_never_panics() {
  for sql in [
    "SELECT",
    "SELECT FROM",
    "SELECT * FROM",
    "SELECT (1",
    "SELECT CASE WHEN 1 THEN 2",
    "SELECT 1 FROM t WHERE",
    "SELECT 1 FROM t GROUP BY",
    "INSERT INTO",
    "INSERT INTO t VALUES",
    "UPDATE t SET",
    "DELETE FROM",
    "MERGE INTO t USING s ON",
    "MERGE INTO t USING s ON (t.id = s.id) WHEN",
    "CREATE SEQUENCE",
    "CREATE PUBLIC SYNONYM s",
    "COMMENT ON TABLE t 'x'",
    "SELECT q'[unterminated",
    "SELECT :0 FROM DUAL",
    "SELECT 1.2.3 FROM DUAL",
    ")",
  ] {
    assert!(try_parse(sql).is_err(), "{sql}");
  }
}

#[test]
fn well_formed_statements_still_parse_after_error_coverage() {
  assert!(try_parse("SELECT * FROM DUAL WHERE ROWNUM <= 5").is_ok());
  assert!(try_parse("SELECT 1 FROM DUAL; SELECT 2 FROM DUAL").is_ok());
}
