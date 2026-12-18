use anydb_base::{LockStrength, LockWait};
use anydb_sql_ir::{BinaryOp, FromItem, IrExpr, JoinCondition, JoinKind, SetExpr, SetOpKind};

use super::{core, query, try_parse};

#[test]
fn dual_and_implicit_single_row_queries_lose_their_from_list() {
  for sql in ["SELECT 1 FROM DUAL", "SELECT 1", "SELECT 1 FROM dual"] {
    let parsed = query(sql);
    assert!(core(&parsed).from_li.is_empty(), "{sql}");
    assert_eq!(core(&parsed).item_li[0].expr, IrExpr::Int(1), "{sql}");
  }
}

#[test]
fn pseudocolumns_stay_plain_column_references() {
  let parsed = query("SELECT ROWNUM, ROWID, LEVEL, CONNECT_BY_ISLEAF FROM emp");
  for (index, expected) in ["ROWNUM", "ROWID", "LEVEL", "CONNECT_BY_ISLEAF"]
    .iter()
    .enumerate()
  {
    let IrExpr::Column { name, .. } = &core(&parsed).item_li[index].expr else {
      panic!("expected a pseudocolumn reference");
    };
    assert_eq!(name.as_str(), *expected);
  }
}

#[test]
fn legacy_outer_join_markers_fold_into_left_joins() {
  let left = query("SELECT * FROM emp e, dept d WHERE e.deptno = d.deptno(+)");
  let [
    FromItem::Join {
      kind, condition, ..
    },
  ] = core(&left).from_li.as_slice()
  else {
    panic!("expected one join");
  };
  assert_eq!(*kind, JoinKind::Left);
  let JoinCondition::On(condition) = condition else {
    panic!("expected an ON condition");
  };
  assert!(matches!(
    condition.as_ref(),
    IrExpr::Binary {
      op: BinaryOp::Eq,
      ..
    }
  ));
  assert!(core(&left).where_clause.is_none());

  let right = query("SELECT * FROM emp e, dept d WHERE e.deptno(+) = d.deptno");
  let [FromItem::Join { kind, .. }] = core(&right).from_li.as_slice() else {
    panic!("expected one join");
  };
  assert_eq!(*kind, JoinKind::Left);
}

#[test]
fn multiple_outer_join_predicates_share_one_join() {
  let parsed = query(
    "SELECT * FROM emp e, dept d \
     WHERE e.deptno = d.deptno(+) AND e.mgr = d.mgr(+) AND e.sal > 0",
  );
  let [
    FromItem::Join {
      kind, condition, ..
    },
  ] = core(&parsed).from_li.as_slice()
  else {
    panic!("expected one join");
  };
  assert_eq!(*kind, JoinKind::Left);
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
  assert!(core(&parsed).where_clause.is_some());
}

#[test]
fn ansi_join_forms_parse_beside_legacy_markers() {
  for sql in [
    "SELECT * FROM a NATURAL JOIN b",
    "SELECT * FROM a NATURAL INNER JOIN b",
    "SELECT * FROM a NATURAL LEFT OUTER JOIN b",
    "SELECT * FROM a LEFT OUTER JOIN b ON a.id = b.id",
    "SELECT * FROM a CROSS JOIN b",
  ] {
    assert!(try_parse(sql).is_ok(), "{sql}");
  }
}

#[test]
fn quoted_dual_is_not_the_builtin_dual() {
  let parsed = query("SELECT 1 FROM \"dual\"");
  assert_eq!(core(&parsed).from_li.len(), 1);
}

#[test]
fn intersect_binds_tighter_than_union() {
  let parsed = query("SELECT a FROM t UNION SELECT a FROM s INTERSECT SELECT a FROM u");
  let SetExpr::SetOp {
    op: SetOpKind::Union,
    right,
    ..
  } = parsed.body
  else {
    panic!("expected a top-level union");
  };
  assert!(matches!(
    *right,
    SetExpr::SetOp {
      op: SetOpKind::Intersect,
      ..
    }
  ));
}

#[test]
fn two_sided_markers_are_rejected() {
  assert!(try_parse("SELECT * FROM a x, b y WHERE x.id(+) = y.id(+)").is_err());
  assert!(try_parse("SELECT * FROM a x WHERE x.id(+) = 1").is_err());
}

#[test]
fn hierarchy_clause_is_typed_on_the_query() {
  let parsed = query(
    "SELECT LEVEL, SYS_CONNECT_BY_PATH(ename, '/') FROM emp \
     START WITH mgr IS NULL CONNECT BY NOCYCLE PRIOR empno = mgr \
     ORDER SIBLINGS BY ename",
  );
  assert!(core(&parsed).where_clause.is_none());
  let hierarchy = parsed.hierarchy.as_deref().expect("typed hierarchy");
  assert!(hierarchy.start_with.is_some());
  assert!(hierarchy.nocycle);
  assert!(matches!(
    hierarchy.connect_by.as_ref(),
    IrExpr::Binary {
      op: BinaryOp::Eq,
      ..
    }
  ));
  assert!(parsed.sibling_order);
  assert_eq!(parsed.order_by_li.len(), 1);
  assert!(matches!(core(&parsed).item_li[1].expr, IrExpr::FuncCall(_)));
}

#[test]
fn connect_by_without_start_with_is_accepted() {
  let parsed = query("SELECT ename FROM emp CONNECT BY PRIOR empno = mgr");
  let hierarchy = parsed.hierarchy.as_deref().expect("typed hierarchy");
  assert!(hierarchy.start_with.is_none());
  assert!(!hierarchy.nocycle);
}

#[test]
fn fetch_and_offset_cover_every_oracle_form() {
  let simple = query("SELECT * FROM t FETCH FIRST 10 ROWS ONLY");
  assert_eq!(simple.limit.as_deref(), Some(&IrExpr::Int(10)));
  assert!(simple.offset.is_none());

  let window = query("SELECT * FROM t OFFSET 5 ROWS FETCH NEXT 3 ROWS ONLY");
  assert_eq!(window.offset.as_deref(), Some(&IrExpr::Int(5)));
  assert_eq!(window.limit.as_deref(), Some(&IrExpr::Int(3)));

  for sql in [
    "SELECT * FROM t FETCH FIRST 10 PERCENT ROWS ONLY",
    "SELECT * FROM t FETCH FIRST 10 ROWS WITH TIES",
  ] {
    let parsed = query(sql);
    let Some(IrExpr::FuncCall(call)) = parsed.limit.as_deref() else {
      panic!("expected a fetch_first call for {sql}");
    };
    assert!(
      call
        .name
        .last()
        .is_some_and(|part| part.as_str() == "fetch_first")
    );
    assert_eq!(call.arg_li[0], IrExpr::Int(10));
  }
}

#[test]
fn set_operators_map_minus_to_except() {
  for (sql, expected, all) in [
    (
      "SELECT a FROM t MINUS SELECT a FROM s",
      SetOpKind::Except,
      false,
    ),
    (
      "SELECT a FROM t UNION ALL SELECT a FROM s",
      SetOpKind::Union,
      true,
    ),
    (
      "SELECT a FROM t INTERSECT SELECT a FROM s",
      SetOpKind::Intersect,
      false,
    ),
  ] {
    let parsed = query(sql);
    let SetExpr::SetOp {
      op,
      all: parsed_all,
      ..
    } = parsed.body
    else {
      panic!("expected a set operation");
    };
    assert_eq!(op, expected);
    assert_eq!(parsed_all, all);
  }
}

#[test]
fn non_recursive_with_clause_parses_without_the_keyword() {
  let parsed = query("WITH c AS (SELECT 1 FROM DUAL) SELECT * FROM c");
  let with = parsed.with.as_deref().expect("with clause");
  assert!(!with.recursive);
  assert_eq!(with.cte_li.len(), 1);
  assert_eq!(with.cte_li[0].name.as_str(), "C");
}

#[test]
fn in_subquery_stays_an_in_subquery_node() {
  let parsed = query("SELECT a FROM t WHERE a IN (SELECT b FROM s)");
  assert!(matches!(
    core(&parsed).where_clause.as_deref(),
    Some(IrExpr::InSubquery { negated: false, .. })
  ));
}

#[test]
fn with_clause_keeps_recursion_and_cte_bindings() {
  let parsed = query(
    "WITH RECURSIVE r (n) AS (SELECT 1 FROM DUAL \
     UNION ALL SELECT n + 1 FROM r) SELECT * FROM r",
  );
  let with = parsed.with.as_deref().expect("with clause");
  assert!(with.recursive);
  assert_eq!(with.cte_li.len(), 1);
  assert_eq!(with.cte_li[0].name.as_str(), "R");
  assert_eq!(with.cte_li[0].column_li.len(), 1);
}

#[test]
fn locking_clause_and_scalar_subquery_parse() {
  let parsed = query("SELECT (SELECT MAX(x) FROM t) FROM emp FOR UPDATE OF emp.id NOWAIT");
  assert!(matches!(core(&parsed).item_li[0].expr, IrExpr::Subquery(_)));
  assert_eq!(parsed.locking_li.len(), 1);
  assert_eq!(parsed.locking_li[0].strength, LockStrength::Update);
  assert_eq!(parsed.locking_li[0].wait, LockWait::NoWait);
  assert_eq!(parsed.locking_li[0].of_li.len(), 1);
}
