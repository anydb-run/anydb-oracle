use anydb_sql_ir::{
  BinaryOp, FromItem, IrExpr, IrStmt, JoinCondition, JoinKind, QueryStmt, SelectCore, SetExpr,
};

use super::{core, query, try_parse};

/// Returns the only join of a query that folds a marker.
fn only_join(query: &QueryStmt) -> (&JoinKind, &IrExpr) {
  let [
    FromItem::Join {
      kind, condition, ..
    },
  ] = core(query).from_li.as_slice()
  else {
    panic!("expected one join");
  };
  let JoinCondition::On(condition) = condition else {
    panic!("expected an ON condition");
  };
  (kind, condition.as_ref())
}

/// Returns the dotted name of a plain table factor.
fn table_name(item: &FromItem) -> String {
  match item {
    FromItem::Table { name, .. } => name.to_dotted().to_string(),
    other => panic!("expected a table, got {other:?}"),
  }
}

/// Whether the expression carries a `(+)` marker.
fn has_marker(expr: &IrExpr) -> bool {
  match expr {
    IrExpr::OuterMark { .. } => true,
    IrExpr::Prior { expr } => has_marker(expr),
    IrExpr::FuncCall(call) => {
      call.arg_li.iter().any(has_marker)
        || call.filter.as_deref().is_some_and(has_marker)
        || call.order_by_li.iter().any(|item| has_marker(&item.expr))
    }
    IrExpr::Binary { left, right, .. } => has_marker(left) || has_marker(right),
    IrExpr::Unary { expr, .. } | IrExpr::IsNull { expr, .. } | IrExpr::Cast { expr, .. } => {
      has_marker(expr)
    }
    IrExpr::Like {
      expr,
      pattern,
      escape,
      ..
    } => has_marker(expr) || has_marker(pattern) || escape.as_deref().is_some_and(has_marker),
    IrExpr::Between {
      expr, low, high, ..
    } => has_marker(expr) || has_marker(low) || has_marker(high),
    IrExpr::InList { expr, item_li, .. } => has_marker(expr) || item_li.iter().any(has_marker),
    IrExpr::InSubquery { expr, query, .. } => has_marker(expr) || query_has_marker(query),
    IrExpr::Exists { query, .. } => query_has_marker(query),
    IrExpr::Subquery(query) => query_has_marker(query),
    IrExpr::Case {
      operand,
      when_li,
      else_expr,
    } => {
      operand.as_deref().is_some_and(has_marker)
        || when_li
          .iter()
          .any(|clause| has_marker(&clause.when) || has_marker(&clause.then))
        || else_expr.as_deref().is_some_and(has_marker)
    }
    IrExpr::Row { field_li } => field_li.iter().any(has_marker),
    IrExpr::Array { elem_li } => elem_li.iter().any(has_marker),
    _ => false,
  }
}

/// Whether a query contains a marker anywhere, including nested queries.
fn query_has_marker(query: &QueryStmt) -> bool {
  if let Some(with) = &query.with
    && with.cte_li.iter().any(|cte| stmt_has_marker(&cte.query))
  {
    return true;
  }
  set_has_marker(&query.body)
    || query.order_by_li.iter().any(|item| has_marker(&item.expr))
    || query.limit.as_deref().is_some_and(has_marker)
    || query.offset.as_deref().is_some_and(has_marker)
}

/// Whether a set expression contains a marker.
fn set_has_marker(expr: &SetExpr) -> bool {
  match expr {
    SetExpr::Select(core) => core_has_marker(core),
    SetExpr::Values(row_li) => row_li.iter().flatten().any(has_marker),
    SetExpr::SetOp { left, right, .. } => set_has_marker(left) || set_has_marker(right),
  }
}

/// Whether one `SELECT` core contains a marker.
fn core_has_marker(core: &SelectCore) -> bool {
  core.item_li.iter().any(|item| has_marker(&item.expr))
    || core.from_li.iter().any(from_has_marker)
    || core.where_clause.as_deref().is_some_and(has_marker)
    || core.group_by_li.iter().any(has_marker)
    || core.having.as_deref().is_some_and(has_marker)
}

/// Whether a `FROM` factor contains a marker.
fn from_has_marker(item: &FromItem) -> bool {
  match item {
    FromItem::Table { .. } => false,
    FromItem::Subquery { query, .. } => query_has_marker(query),
    FromItem::FuncCall { arg_li, .. } => arg_li.iter().any(has_marker),
    FromItem::Join {
      left,
      right,
      condition,
      ..
    } => {
      from_has_marker(left)
        || from_has_marker(right)
        || match condition {
          JoinCondition::On(expr) => has_marker(expr),
          _ => false,
        }
    }
  }
}

/// Whether a statement contains a marker.
fn stmt_has_marker(stmt: &IrStmt) -> bool {
  match stmt {
    IrStmt::Select(query) => query_has_marker(query),
    _ => false,
  }
}

#[test]
fn markers_are_rejected_outside_select_where() {
  for sql in [
    "SELECT x.id(+) FROM a x",
    "SELECT COUNT(*) FROM a x GROUP BY x.id HAVING x.id(+) > 1",
    "SELECT x.id FROM a x GROUP BY x.id(+)",
    "SELECT x.id FROM a x ORDER BY x.id(+)",
    "SELECT * FROM a x JOIN b y ON x.id = y.id(+)",
    "SELECT * FROM a x START WITH x.id(+) = 1",
    "SELECT * FROM a x CONNECT BY PRIOR x.id = x.pid(+)",
    "UPDATE t SET a = b(+) WHERE id = 1",
    "UPDATE t SET a = 1 WHERE b(+) = 2",
    "DELETE FROM t WHERE b(+) = 2",
    "INSERT INTO t (a) VALUES (b(+))",
    "SELECT * FROM a x, b y WHERE UPPER(x.name(+)) = y.name",
    "SELECT * FROM a x, b y WHERE x.id(+) + 1 = y.id",
  ] {
    assert!(try_parse(sql).is_err(), "{sql}");
  }
}

#[test]
fn markers_inside_nested_select_where_still_lower() {
  for sql in [
    "SELECT (SELECT x.id FROM a x, b y WHERE x.id = y.id(+)) FROM c",
    "SELECT * FROM t WHERE id IN (SELECT a.id FROM a, b WHERE a.id = b.id(+))",
    "SELECT * FROM (SELECT a.id FROM a, b WHERE a.id = b.id(+)) s",
    "SELECT * FROM t WHERE EXISTS (SELECT 1 FROM a, b WHERE a.id = b.id(+))",
  ] {
    let stmt_li = try_parse(sql).expect("nested marker should parse");
    assert!(!stmt_has_marker(&stmt_li[0]), "{sql}");
  }
}

#[test]
fn lowered_joins_never_keep_the_marker() {
  let stmt_li = try_parse("SELECT * FROM a x, b y WHERE x.id = y.id(+) AND 'Y' = y.flag(+)")
    .expect("query should parse");
  assert!(!stmt_has_marker(&stmt_li[0]));
}

#[test]
fn constant_predicates_join_the_marked_table() {
  let parsed = query("SELECT * FROM a x, b y WHERE x.id = y.id(+) AND y.flag(+) = 'Y'");
  let parsed_core = core(&parsed);
  assert!(parsed_core.where_clause.is_none());
  let (kind, condition) = only_join(&parsed);
  assert_eq!(*kind, JoinKind::Left);
  assert!(matches!(
    condition,
    IrExpr::Binary {
      op: BinaryOp::And,
      ..
    }
  ));
  assert!(!has_marker(condition));
}

#[test]
fn constant_on_the_left_is_attached_to_the_join() {
  let parsed = query("SELECT * FROM a x, b y WHERE 'Y' = y.flag(+)");
  let (kind, condition) = only_join(&parsed);
  assert_eq!(*kind, JoinKind::Left);
  let IrExpr::Binary { op, left, right } = condition else {
    panic!("expected a comparison");
  };
  assert_eq!(*op, BinaryOp::Eq);
  assert!(matches!(left.as_ref(), IrExpr::Text(_)));
  assert!(matches!(right.as_ref(), IrExpr::Column { .. }));
  assert!(core(&parsed).where_clause.is_none());
}

#[test]
fn is_null_and_in_predicates_join_the_marked_table() {
  let parsed = query("SELECT * FROM a x, b y WHERE y.flag(+) IS NULL");
  let (kind, condition) = only_join(&parsed);
  assert_eq!(*kind, JoinKind::Left);
  assert!(matches!(condition, IrExpr::IsNull { negated: false, .. }));

  let parsed = query("SELECT * FROM a x, b y WHERE y.flag(+) IS NOT NULL");
  let (_, condition) = only_join(&parsed);
  assert!(matches!(condition, IrExpr::IsNull { negated: true, .. }));

  let parsed = query("SELECT * FROM a x, b y WHERE y.kind(+) IN ('A', 'B')");
  let (kind, condition) = only_join(&parsed);
  assert_eq!(*kind, JoinKind::Left);
  assert!(matches!(
    condition,
    IrExpr::InList {
      negated: false,
      item_li,
      ..
    } if item_li.len() == 2
  ));
}

#[test]
fn like_and_between_predicates_join_the_marked_table() {
  let parsed = query("SELECT * FROM a x, b y WHERE y.flag(+) LIKE 'A%'");
  let (kind, condition) = only_join(&parsed);
  assert_eq!(*kind, JoinKind::Left);
  assert!(matches!(condition, IrExpr::Like { negated: false, .. }));

  let parsed = query("SELECT * FROM a x, b y WHERE y.kind(+) BETWEEN 1 AND 5");
  let (kind, condition) = only_join(&parsed);
  assert_eq!(*kind, JoinKind::Left);
  assert!(matches!(condition, IrExpr::Between { negated: false, .. }));
}

#[test]
fn constant_only_predicate_still_forms_a_left_join() {
  let parsed = query("SELECT * FROM a x, b y WHERE y.flag(+) = 'Y'");
  let (kind, condition) = only_join(&parsed);
  assert_eq!(*kind, JoinKind::Left);
  assert!(matches!(
    condition,
    IrExpr::Binary {
      op: BinaryOp::Eq,
      ..
    }
  ));
}

#[test]
fn two_sided_markers_are_still_rejected() {
  assert!(try_parse("SELECT * FROM a x, b y WHERE x.id(+) = y.id(+)").is_err());
}

#[test]
fn later_base_table_is_ordered_before_the_marked_table() {
  let parsed = query("SELECT * FROM b, a WHERE a.id = b.id(+)");
  let [
    FromItem::Join {
      kind,
      left,
      right,
      condition,
    },
  ] = core(&parsed).from_li.as_slice()
  else {
    panic!("expected one join");
  };
  assert_eq!(*kind, JoinKind::Left);
  assert_eq!(table_name(left), "A");
  assert_eq!(table_name(right), "B");
  assert!(matches!(condition, JoinCondition::On(_)));
}

#[test]
fn one_outer_table_can_join_from_several_bases() {
  let parsed = query("SELECT * FROM a, b, c WHERE a.id = c.id(+) AND b.id = c.bid(+)");
  let [
    FromItem::Join {
      kind,
      left,
      right,
      condition,
    },
  ] = core(&parsed).from_li.as_slice()
  else {
    panic!("expected one join");
  };
  assert_eq!(*kind, JoinKind::Left);
  assert_eq!(table_name(right), "C");
  let FromItem::Join {
    kind: inner_kind,
    left: inner_left,
    right: inner_right,
    ..
  } = left.as_ref()
  else {
    panic!("expected a nested join");
  };
  assert_eq!(*inner_kind, JoinKind::Cross);
  assert_eq!(table_name(inner_left), "A");
  assert_eq!(table_name(inner_right), "B");
  let JoinCondition::On(condition) = condition else {
    panic!("expected an ON condition");
  };
  assert!(matches!(
    condition.as_ref(),
    IrExpr::Binary {
      op: BinaryOp::And,
      ..
    }
  ));
}

#[test]
fn dependency_order_follows_the_edges_not_the_from_list() {
  let parsed = query("SELECT * FROM a, c, b WHERE a.id = c.id(+) AND b.id = c.bid(+)");
  let [
    FromItem::Join {
      kind, left, right, ..
    },
  ] = core(&parsed).from_li.as_slice()
  else {
    panic!("expected one join");
  };
  assert_eq!(*kind, JoinKind::Left);
  assert_eq!(table_name(right), "C");
  let FromItem::Join {
    left: inner_left,
    right: inner_right,
    ..
  } = left.as_ref()
  else {
    panic!("expected a nested join");
  };
  assert_eq!(table_name(inner_left), "A");
  assert_eq!(table_name(inner_right), "B");
}

#[test]
fn mixed_direction_chain_lowers_cleanly() {
  for sql in [
    "SELECT * FROM a, b, c WHERE a.id = c.id(+) AND c.bid = b.id(+)",
    "SELECT * FROM a, c, b WHERE a.id = c.id(+) AND c.bid = b.id(+)",
  ] {
    let stmt_li = try_parse(sql).expect("chain should parse");
    assert!(!stmt_has_marker(&stmt_li[0]), "{sql}");
  }
}

#[test]
fn dependency_cycles_are_rejected() {
  assert!(try_parse("SELECT * FROM a, b WHERE a.id = b.id(+) AND b.id = a.id(+)").is_err());
  assert!(try_parse("SELECT * FROM a x, b y WHERE x.id = y.id(+) AND y.id = x.id(+)").is_err());
}
