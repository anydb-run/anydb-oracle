use anydb_base::SqlType;
use anydb_sql_ir::{
  BinaryOp, FrameUnit, Ident, IrExpr, SortDir, TypeMod, TypeName, WindowFrameBound,
};

use super::{core, item_expr, query};

#[test]
fn concatenation_maps_to_the_concat_operator() {
  let expr = &item_expr("SELECT a || b FROM t");
  assert!(matches!(
    expr,
    IrExpr::Binary {
      op: BinaryOp::Concat,
      ..
    }
  ));
}

#[test]
fn oracle_functions_stay_function_calls() {
  for (sql, name) in [
    ("SELECT DECODE(x, 1, 'a', 'b') FROM t", "DECODE"),
    ("SELECT NVL(x, 0) FROM t", "NVL"),
    ("SELECT NVL2(x, 1, 0) FROM t", "NVL2"),
  ] {
    let IrExpr::FuncCall(call) = &item_expr(sql) else {
      panic!("expected a function call for {sql}");
    };
    assert!(
      call.name.last().is_some_and(|part| part.as_str() == name),
      "{sql}"
    );
  }
}

#[test]
fn sequence_pseudocolumns_lower_to_nextval_and_currval() {
  for (sql, name) in [
    ("SELECT seq.NEXTVAL FROM DUAL", "nextval"),
    ("SELECT seq.CURRVAL FROM DUAL", "currval"),
  ] {
    let IrExpr::FuncCall(call) = &item_expr(sql) else {
      panic!("expected a sequence call");
    };
    assert!(call.name.last().is_some_and(|part| part.as_str() == name));
    assert_eq!(call.arg_li, vec![IrExpr::Text("SEQ".to_owned().into())]);
  }
}

#[test]
fn case_cast_and_date_literals_lower_to_shared_nodes() {
  let searched = &item_expr("SELECT CASE WHEN a > 1 THEN 'x' ELSE 'y' END FROM t");
  assert!(matches!(searched, IrExpr::Case { operand: None, .. }));
  let simple = &item_expr("SELECT CASE a WHEN 1 THEN 'x' END FROM t");
  assert!(matches!(
    simple,
    IrExpr::Case {
      operand: Some(_),
      ..
    }
  ));

  let cast = &item_expr("SELECT CAST(a AS NUMBER(8,2)) FROM t");
  match cast {
    IrExpr::Cast { to, .. } => {
      assert_eq!(to.sql_type, SqlType::Numeric);
      assert_eq!(
        to.typmod,
        TypeMod::PrecisionScale {
          precision: 8,
          scale: 2
        }
      );
    }
    other => panic!("expected a cast, got {other:?}"),
  }

  let date = &item_expr("SELECT DATE '2024-01-15' FROM DUAL");
  match date {
    IrExpr::Cast { expr, to, .. } => {
      assert_eq!(**to, TypeName::named(SqlType::Date, "DATE"));
      assert_eq!(**expr, IrExpr::Text("2024-01-15".to_owned().into()));
    }
    other => panic!("expected a date literal cast, got {other:?}"),
  }
}

#[test]
fn comparisons_cover_like_in_between_and_exists() {
  let parsed = query("SELECT a FROM t WHERE a LIKE 'x%' ESCAPE '\\'");
  let where_expr = core(&parsed).where_clause.as_deref().expect("where");
  assert!(matches!(
    where_expr,
    IrExpr::Like {
      escape: Some(_),
      ..
    }
  ));

  let parsed = query("SELECT a FROM t WHERE a NOT IN (1, 2)");
  assert!(matches!(
    core(&parsed).where_clause.as_deref(),
    Some(IrExpr::InList { negated: true, .. })
  ));

  let parsed = query("SELECT a FROM t WHERE a BETWEEN 1 AND 5");
  assert!(matches!(
    core(&parsed).where_clause.as_deref(),
    Some(IrExpr::Between { negated: false, .. })
  ));

  let parsed = query("SELECT a FROM t WHERE EXISTS (SELECT 1 FROM s)");
  assert!(matches!(
    core(&parsed).where_clause.as_deref(),
    Some(IrExpr::Exists { .. })
  ));
}

#[test]
fn aggregates_and_window_specs_keep_their_modifiers() {
  let IrExpr::FuncCall(count) = &item_expr("SELECT COUNT(*) FROM t") else {
    panic!("expected a count call");
  };
  assert_eq!(count.arg_li, vec![IrExpr::Star]);

  let IrExpr::FuncCall(distinct) = &item_expr("SELECT COUNT(DISTINCT x) FROM t") else {
    panic!("expected a count call");
  };
  assert!(distinct.distinct);

  let IrExpr::FuncCall(window) =
    &item_expr("SELECT ROW_NUMBER() OVER (PARTITION BY dept ORDER BY sal DESC) FROM emp")
  else {
    panic!("expected a window call");
  };
  let spec = window.over.as_ref().expect("window spec");
  assert_eq!(spec.partition_by_li.len(), 1);
  assert_eq!(spec.order_by_li.len(), 1);
  assert_eq!(spec.order_by_li[0].direction, SortDir::Desc);
}

#[test]
fn listagg_keeps_within_group_order_and_overflow() {
  for sql in [
    "SELECT LISTAGG(x, ',') WITHIN GROUP (ORDER BY x) FROM t",
    "SELECT LISTAGG(x, ',' ON OVERFLOW ERROR) WITHIN GROUP (ORDER BY x) FROM t",
    "SELECT LISTAGG(x, ',' ON OVERFLOW TRUNCATE '...' WITH COUNT) WITHIN GROUP (ORDER BY x DESC) FROM t",
    "SELECT LISTAGG(x, ',' ON OVERFLOW TRUNCATE '...' WITHOUT COUNT) WITHIN GROUP (ORDER BY x DESC) FROM t",
  ] {
    let IrExpr::FuncCall(call) = &item_expr(sql) else {
      panic!("expected a LISTAGG call for {sql}");
    };
    assert!(
      call
        .name
        .last()
        .is_some_and(|name| name.as_str() == "LISTAGG")
    );
    assert_eq!(call.arg_li.len(), 2, "{sql}");
    assert_eq!(call.order_by_li.len(), 1, "{sql}");
    assert_eq!(
      call.order_by_li[0].expr,
      IrExpr::Column {
        qualifier_li: Vec::new(),
        name: Ident::new("X"),
      }
    );
  }
}

#[test]
fn window_frames_lower_to_the_shared_spec() {
  let IrExpr::FuncCall(call) = &item_expr(
    "SELECT SUM(x) OVER (ORDER BY y ROWS BETWEEN UNBOUNDED PRECEDING AND CURRENT ROW) FROM t",
  ) else {
    panic!("expected a window call");
  };
  let spec = call.over.as_ref().expect("window spec");
  assert_eq!(spec.unit, FrameUnit::Rows);
  assert!(matches!(
    spec.start,
    Some(WindowFrameBound::UnboundedPreceding)
  ));
  assert!(matches!(spec.end, Some(WindowFrameBound::CurrentRow)));
}

#[test]
fn quoted_sequence_like_names_stay_columns() {
  let IrExpr::Column { qualifier_li, name } = &item_expr("SELECT t.\"nextval\" FROM t") else {
    panic!("expected a column reference");
  };
  assert!(name.quoted);
  assert_eq!(name.as_str(), "nextval");
  assert_eq!(qualifier_li.len(), 1);
}

#[test]
fn boolean_and_unary_forms_parse() {
  let parsed = query("SELECT a FROM t WHERE NOT a = 1 AND b IS NOT NULL");
  let where_expr = core(&parsed).where_clause.as_deref().expect("where");
  assert!(matches!(
    where_expr,
    IrExpr::Binary {
      op: BinaryOp::And,
      ..
    }
  ));
  let IrExpr::Unary { .. } = &item_expr("SELECT -a FROM t") else {
    panic!("expected a unary expression");
  };
  let IrExpr::Row { field_li } = &item_expr("SELECT (1, 2) FROM DUAL") else {
    panic!("expected a row expression");
  };
  assert_eq!(field_li.len(), 2);
}
