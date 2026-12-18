use core::num::NonZeroU32;

use anydb_oracle_parser::{ParseError, parse_native};
use anydb_sql_ir::{FromItem, IrExpr, IrStmt, ParamRef};

use super::{core, item_expr, query};

/// Returns the text of a string-literal target.
fn text_of(sql: &str) -> String {
  match &item_expr(sql) {
    IrExpr::Text(text) => text.as_str().to_owned(),
    other => panic!("expected a text literal, got {other:?}"),
  }
}

#[test]
fn alternative_quotes_accept_every_oracle_delimiter() {
  for (sql, expected) in [
    ("SELECT q'[a''b]' FROM DUAL", "a''b"),
    ("SELECT q'(a''b)' FROM DUAL", "a''b"),
    ("SELECT q'{a''b}' FROM DUAL", "a''b"),
    ("SELECT q'<a''b>' FROM DUAL", "a''b"),
    ("SELECT q'!a''b!' FROM DUAL", "a''b"),
  ] {
    assert_eq!(text_of(sql), expected, "{sql}");
  }
}

#[test]
fn unicode_alternative_delimiter_stays_on_char_boundaries() {
  assert_eq!(text_of("SELECT q'😀a''b😀' FROM DUAL"), "a''b");
}

#[test]
fn national_literals_keep_their_quote_rules() {
  assert_eq!(text_of("SELECT n'it''s' FROM DUAL"), "it's");
  assert_eq!(text_of("SELECT nq'[it''s]' FROM DUAL"), "it''s");
  assert_eq!(text_of("SELECT 'it''s' FROM DUAL"), "it's");
}

#[test]
fn quoted_identifiers_preserve_case_and_bare_names_fold_upper() {
  let quoted = query("SELECT \"MixedCase\" FROM \"Tbl\"");
  let IrExpr::Column { name, .. } = &core(&quoted).item_li[0].expr else {
    panic!("expected a column reference");
  };
  assert_eq!(name.as_str(), "MixedCase");
  assert!(name.quoted);
  let [FromItem::Table { name: table, .. }] = core(&quoted).from_li.as_slice() else {
    panic!("expected a base table");
  };
  assert_eq!(table.last().expect("table name").as_str(), "Tbl");
  assert!(table.last().expect("table name").quoted);

  let bare = query("SELECT empno FROM emp");
  let IrExpr::Column { name, .. } = &core(&bare).item_li[0].expr else {
    panic!("expected a column reference");
  };
  assert_eq!(name.as_str(), "EMPNO");
  assert!(!name.quoted);
}

#[test]
fn doubled_quotes_decode_inside_identifiers() {
  let parsed = query("SELECT \"a\"\"b\" FROM t");
  let IrExpr::Column { name, .. } = &core(&parsed).item_li[0].expr else {
    panic!("expected a column reference");
  };
  assert_eq!(name.as_str(), "a\"b");
  assert!(name.quoted);
}

#[test]
fn bind_parameters_keep_name_and_position() {
  let bind_query = query("SELECT :name, :12 FROM DUAL");
  assert_eq!(
    core(&bind_query).item_li[0].expr,
    IrExpr::Param(ParamRef::Named("name".to_owned().into()))
  );
  assert_eq!(
    core(&bind_query).item_li[1].expr,
    IrExpr::Param(ParamRef::Positional(NonZeroU32::new(12).expect("twelve")))
  );
}

#[test]
fn numeric_literals_cover_integers_decimals_and_float_suffixes() {
  let number_query = query("SELECT 42, 3.14, 1.5f, 2d FROM DUAL");
  let expr_li = &core(&number_query).item_li;
  assert_eq!(expr_li[0].expr, IrExpr::Int(42));
  assert_eq!(expr_li[1].expr, IrExpr::Numeric("3.14".to_owned().into()));
  assert_eq!(expr_li[2].expr, IrExpr::Float(1.5));
  assert_eq!(expr_li[3].expr, IrExpr::Float(2.0));
}

#[test]
fn comments_and_optimizer_hints_are_skipped_safely() {
  let sql = "SELECT /*+ INDEX(emp emp_idx) */ 1 -- trailing note\nFROM DUAL";
  assert_eq!(item_expr(sql), IrExpr::Int(1));
  assert!(core(&query(sql)).from_li.is_empty());
  let nested = "SELECT /* it's a \"note\" */ 2 FROM DUAL";
  assert_eq!(item_expr(nested), IrExpr::Int(2));
}

#[test]
fn malformed_lexical_forms_report_their_offset() {
  for sql in [
    "SELECT 'unterminated",
    "SELECT q'[unterminated",
    "SELECT \"unterminated",
    "SELECT 1 /* unterminated",
    "SELECT @",
  ] {
    let err = parse_native(sql).expect_err(sql);
    assert!(
      matches!(err, ParseError::Syntax { offset, .. } if offset >= 7),
      "{sql}: {err:?}"
    );
  }
}

#[test]
fn a_lone_slash_separator_is_not_a_statement() {
  let stmt_li = parse_native("SELECT 1 FROM DUAL;\n/\n").expect("script");
  assert!(matches!(stmt_li.as_slice(), [IrStmt::Select(_)]));
  let stmt_li = parse_native("SELECT 1 FROM DUAL;\n/\nSELECT 2 FROM DUAL;").expect("script");
  assert_eq!(stmt_li.len(), 2);
}
