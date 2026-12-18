use anydb_base::EngineKind;
use anydb_oracle_parser::{
  ENGINE, MAX_PARSE_DEPTH, OracleParser, ParseError, ParseOpt, QUOTE_STYLE, parse_native,
};
use anydb_sql_dialect::{OracleDialect, QuoteStyle, SqlDialect};
use anydb_sql_ir::{Error as IrError, IrStmt, SqlParserSpi};

#[test]
fn parser_is_bound_to_the_oracle_dialect() {
  assert_eq!(ENGINE, EngineKind::Oracle);
  assert_eq!(QUOTE_STYLE, QuoteStyle::DoubleQuote);
  assert_eq!(QUOTE_STYLE, <OracleDialect as SqlDialect>::QUOTE_STYLE);
  assert_eq!(MAX_PARSE_DEPTH, 100);
}

#[test]
fn empty_input_produces_no_statement() {
  for sql in ["", "   ", "\n\t"] {
    assert!(parse_native(sql).expect("empty input").is_empty());
  }
}

#[test]
fn plain_query_parses_into_the_shared_ir() {
  let stmt_li = parse_native("SELECT 1 FROM DUAL").expect("a plain query parses");
  assert!(matches!(stmt_li.as_slice(), [IrStmt::Select(_)]));
  assert_eq!(OracleParser::parse_sql("SELECT 1 FROM DUAL"), Ok(stmt_li));
}

#[test]
fn scripts_split_on_semicolons_and_skip_the_block_separator() {
  let stmt_li = parse_native("SELECT 1 FROM DUAL; SELECT 2 FROM DUAL;\n/\n").expect("script");
  assert_eq!(stmt_li.len(), 2);
}

#[test]
fn default_options_are_the_explicit_defaults() {
  assert!(!ParseOpt::default().plsql);
  assert_eq!(ParseOpt::default().max_depth, 0);
  assert!(
    ParseOpt {
      plsql: true,
      max_depth: 4
    }
    .plsql
  );
}

#[test]
fn shared_ir_failures_map_onto_native_oracle_codes() {
  let err = ParseError::from(IrError::EmptyInput);
  assert_eq!(err.to_string(), "ORA-00900: invalid SQL statement");
  let err = ParseError::from(IrError::DepthLimitExceeded);
  assert_eq!(
    err.to_string(),
    "ORA-00036: maximum number of recursive SQL levels exceeded"
  );
  let err = ParseError::from(IrError::Unsupported("MERGE".into()));
  assert!(matches!(err, ParseError::NotImplemented(feature) if feature == "MERGE"));
}

#[test]
fn syntax_failures_keep_their_byte_offset() {
  let err = parse_native("SELECT 'unterminated").expect_err("unterminated literal");
  assert!(
    matches!(err, ParseError::Syntax { offset, .. } if offset == 7),
    "{err:?}"
  );
}

#[test]
fn custom_depth_option_is_honoured_through_the_trait() {
  let opt = ParseOpt {
    plsql: false,
    max_depth: 3,
  };
  assert!(OracleParser::parse_sql_with("SELECT 1 FROM DUAL", &opt).is_ok());
  assert!(matches!(
    OracleParser::parse_sql_with("SELECT (1) FROM DUAL", &opt),
    Err(IrError::DepthLimitExceeded)
  ));
}
