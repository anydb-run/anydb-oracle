use anydb_sql_ir::{
  BinaryOp, InsertSource, IrExpr, IrStmt, MergeAction, MergeMatch, MergeSource, ParamRef, SetExpr,
};

use super::{parse, try_parse};

#[test]
fn single_table_insert_keeps_columns_and_rows() {
  let stmt_li = parse("INSERT INTO t (a, b) VALUES (1, 2)");
  let [IrStmt::Insert(stmt)] = stmt_li.as_slice() else {
    panic!("expected one insert");
  };
  assert_eq!(stmt.column_li.len(), 2);
  let InsertSource::RowList(row_li) = &stmt.source else {
    panic!("expected a row list");
  };
  assert_eq!(row_li[0], vec![IrExpr::Int(1), IrExpr::Int(2)]);
}

#[test]
fn insert_select_and_basic_dml_parse() {
  let stmt_li = parse("INSERT INTO t SELECT a FROM s");
  let [IrStmt::Insert(stmt)] = stmt_li.as_slice() else {
    panic!("expected one insert");
  };
  assert!(matches!(stmt.source, InsertSource::Query(_)));

  let stmt_li = parse("UPDATE t SET a = 1, b = a + 1 WHERE id = 2");
  let [IrStmt::Update(stmt)] = stmt_li.as_slice() else {
    panic!("expected one update");
  };
  assert_eq!(stmt.set_li.len(), 2);
  assert!(stmt.where_clause.is_some());

  let stmt_li = parse("DELETE FROM t WHERE id = 2");
  let [IrStmt::Delete(stmt)] = stmt_li.as_slice() else {
    panic!("expected one delete");
  };
  assert!(stmt.where_clause.is_some());
}

#[test]
fn insert_all_becomes_one_statement_per_target() {
  let stmt_li = parse(
    "INSERT ALL INTO t1 (a) VALUES (x) INTO t2 (b) VALUES (y) \
     SELECT x, y FROM src",
  );
  assert_eq!(stmt_li.len(), 2);
  for (index, expected) in ["T1", "T2"].iter().enumerate() {
    let IrStmt::Insert(stmt) = &stmt_li[index] else {
      panic!("expected an insert arm");
    };
    assert_eq!(stmt.table.to_dotted(), *expected);
    let InsertSource::Query(query) = &stmt.source else {
      panic!("expected a query source");
    };
    let SetExpr::Select(core) = &query.body else {
      panic!("expected a select core");
    };
    assert_eq!(core.from_li.len(), 1);
    assert_eq!(core.item_li.len(), 1);
  }
}

#[test]
fn insert_first_carries_its_when_and_else_guards() {
  let stmt_li = parse(
    "INSERT FIRST WHEN x > 10 THEN INTO big VALUES (x) \
     ELSE INTO small VALUES (x) SELECT x FROM src",
  );
  assert_eq!(stmt_li.len(), 2);
  let guard_li = stmt_li
    .iter()
    .map(|stmt| {
      let IrStmt::Insert(stmt) = stmt else {
        panic!("expected an insert arm");
      };
      let InsertSource::Query(query) = &stmt.source else {
        panic!("expected a query source");
      };
      let SetExpr::Select(core) = &query.body else {
        panic!("expected a select core");
      };
      core.where_clause.is_some()
    })
    .collect::<Vec<_>>();
  assert_eq!(guard_li, vec![true, true]);
}

#[test]
fn insert_first_later_when_arms_exclude_earlier_conditions() {
  let stmt_li = parse(
    "INSERT FIRST WHEN x > 0 THEN INTO first_t VALUES (x) \
     WHEN x > 10 THEN INTO second_t VALUES (x) SELECT x FROM src",
  );
  assert_eq!(stmt_li.len(), 2);
  let IrStmt::Insert(second) = &stmt_li[1] else {
    panic!("expected an insert arm");
  };
  let InsertSource::Query(query) = &second.source else {
    panic!("expected a query source");
  };
  let SetExpr::Select(core) = &query.body else {
    panic!("expected a select core");
  };
  let Some(IrExpr::Binary {
    op: BinaryOp::And,
    right,
    ..
  }) = core.where_clause.as_deref()
  else {
    panic!("expected a conjoined guard");
  };
  // The later arm runs only when the earlier condition is not `TRUE`; a `NULL`
  // earlier condition must therefore be treated like `FALSE`.
  assert!(matches!(
    right.as_ref(),
    IrExpr::Binary {
      op: BinaryOp::IsDistinctFrom,
      ..
    }
  ));
}

#[test]
fn merge_lowers_update_and_insert_arms() {
  let stmt_li = parse(
    "MERGE INTO tgt t USING src s ON (t.id = s.id) \
     WHEN MATCHED THEN UPDATE SET t.val = s.val \
     WHEN NOT MATCHED THEN INSERT (id, val) VALUES (s.id, s.val)",
  );
  let [IrStmt::Merge(stmt)] = stmt_li.as_slice() else {
    panic!("expected one merge");
  };
  assert!(matches!(stmt.source, MergeSource::Table(_)));
  assert_eq!(stmt.when_li.len(), 2);
  assert_eq!(stmt.when_li[0].match_kind, MergeMatch::Matched);
  assert!(matches!(stmt.when_li[0].action, MergeAction::Update { .. }));
  assert_eq!(stmt.when_li[1].match_kind, MergeMatch::NotMatchedByTarget);
  match &stmt.when_li[1].action {
    MergeAction::Insert {
      column_li,
      value_li,
    } => {
      assert_eq!(column_li.len(), 2);
      assert_eq!(value_li.len(), 2);
    }
    other => panic!("expected an insert action, got {other:?}"),
  }
}

#[test]
fn merge_update_delete_where_keeps_one_post_update_arm() {
  let stmt_li = parse(
    "MERGE INTO tgt t USING src s ON (t.id = s.id) \
     WHEN MATCHED THEN UPDATE SET t.val = s.val DELETE WHERE s.val IS NULL",
  );
  let [IrStmt::Merge(stmt)] = stmt_li.as_slice() else {
    panic!("expected one merge");
  };
  assert_eq!(stmt.when_li.len(), 1);
  assert!(stmt.when_li[0].condition.is_none());
  let MergeAction::Update { delete_where, .. } = &stmt.when_li[0].action else {
    panic!("expected one update action");
  };
  assert!(matches!(
    delete_where.as_deref(),
    Some(IrExpr::IsNull { negated: false, .. })
  ));
}

#[test]
fn merge_subquery_source_requires_and_keeps_its_alias() {
  let stmt_li = parse(
    "MERGE INTO tgt t USING (SELECT id, val FROM src) s ON (t.id = s.id) \
     WHEN MATCHED THEN DELETE",
  );
  let [IrStmt::Merge(stmt)] = stmt_li.as_slice() else {
    panic!("expected one merge");
  };
  match &stmt.source {
    MergeSource::Subquery { alias, .. } => assert_eq!(alias.as_str(), "S"),
    other => panic!("expected a subquery source, got {other:?}"),
  }
  assert!(matches!(stmt.when_li[0].action, MergeAction::Delete));
}

#[test]
fn merge_without_when_clause_is_rejected() {
  assert!(try_parse("MERGE INTO tgt t USING src s ON (t.id = s.id)").is_err());
}

#[test]
fn insert_all_accepts_else_into() {
  let stmt_li = parse(
    "INSERT ALL WHEN x > 10 THEN INTO big VALUES (x) \
     ELSE INTO small VALUES (x) SELECT x FROM src",
  );
  assert_eq!(stmt_li.len(), 2);
  let guard_li = stmt_li
    .iter()
    .map(|stmt| {
      let IrStmt::Insert(stmt) = stmt else {
        panic!("expected an insert arm");
      };
      let InsertSource::Query(query) = &stmt.source else {
        panic!("expected a query source");
      };
      let SetExpr::Select(core) = &query.body else {
        panic!("expected a select core");
      };
      core.where_clause.clone()
    })
    .collect::<Vec<_>>();
  assert!(guard_li[0].is_some());
  assert!(matches!(
    guard_li[1].as_deref(),
    Some(IrExpr::Binary {
      op: BinaryOp::IsDistinctFrom,
      ..
    })
  ));
}

#[test]
fn insert_all_else_requires_a_when() {
  assert!(try_parse("INSERT ALL ELSE INTO t VALUES (x) SELECT x FROM src").is_err());
}

#[test]
fn insert_all_else_excludes_every_when_branch() {
  let stmt_li = parse(
    "INSERT ALL WHEN x > 10 THEN INTO big VALUES (x) \
     WHEN x > 20 THEN INTO huge VALUES (x) \
     ELSE INTO small VALUES (x) SELECT x FROM src",
  );
  assert_eq!(stmt_li.len(), 3);
  let IrStmt::Insert(else_arm) = &stmt_li[2] else {
    panic!("expected the ELSE arm");
  };
  let InsertSource::Query(query) = &else_arm.source else {
    panic!("expected a query source");
  };
  let SetExpr::Select(core) = &query.body else {
    panic!("expected a select core");
  };
  let Some(IrExpr::Binary {
    op: BinaryOp::IsDistinctFrom,
    left,
    right,
  }) = core.where_clause.as_deref()
  else {
    panic!("expected a three-valued negation guard");
  };
  assert!(matches!(
    left.as_ref(),
    IrExpr::Binary {
      op: BinaryOp::Or,
      ..
    }
  ));
  // `NULL` must be treated as "not matched" just like `FALSE`.
  assert_eq!(right.as_ref(), &IrExpr::Bool(true));
}

/// Extracts the bind target text of one `RETURNING ... INTO` list.
fn named_bind_li(stmt: &IrStmt) -> Vec<String> {
  let bind_li = match stmt {
    IrStmt::Insert(stmt) => &stmt.returning_into_li,
    IrStmt::Update(stmt) => &stmt.returning_into_li,
    IrStmt::Delete(stmt) => &stmt.returning_into_li,
    IrStmt::Merge(stmt) => &stmt.returning_into_li,
    _ => panic!("expected a data-modifying statement"),
  };
  bind_li
    .iter()
    .map(|bind| match bind {
      ParamRef::Named(name) => name.to_string(),
      ParamRef::Positional(position) => position.to_string(),
    })
    .collect()
}

#[test]
fn insert_returning_into_keeps_expressions_and_binds_apart() {
  let stmt_li = parse("INSERT INTO t (a, b) VALUES (1, 2) RETURNING a, b + 1 INTO :x, :y");
  let [IrStmt::Insert(stmt)] = stmt_li.as_slice() else {
    panic!("expected one insert");
  };
  assert_eq!(stmt.returning_li.len(), 2);
  assert!(matches!(stmt.returning_li[1].expr, IrExpr::Binary { .. }));
  assert_eq!(named_bind_li(&stmt_li[0]), vec!["x", "y"]);
}

#[test]
fn update_and_delete_returning_into_parse() {
  let stmt_li = parse("UPDATE t SET a = a + 1 WHERE id = :id RETURNING a, b INTO :x, :y");
  let [IrStmt::Update(stmt)] = stmt_li.as_slice() else {
    panic!("expected one update");
  };
  assert_eq!(stmt.returning_li.len(), 2);
  assert_eq!(named_bind_li(&stmt_li[0]), vec!["x", "y"]);

  let stmt_li = parse("DELETE FROM t WHERE id = :id RETURNING ROWID INTO :r");
  let [IrStmt::Delete(stmt)] = stmt_li.as_slice() else {
    panic!("expected one delete");
  };
  assert_eq!(stmt.returning_li.len(), 1);
  assert_eq!(named_bind_li(&stmt_li[0]), vec!["r"]);
  assert!(matches!(
    &stmt.returning_li[0].expr,
    IrExpr::Column { name, .. } if name.as_str() == "ROWID"
  ));
}

#[test]
fn merge_returning_into_parse() {
  let stmt_li = parse(
    "MERGE INTO tgt t USING src s ON (t.id = s.id) \
     WHEN MATCHED THEN UPDATE SET v = s.v RETURNING t.id INTO :id",
  );
  let [IrStmt::Merge(stmt)] = stmt_li.as_slice() else {
    panic!("expected one merge");
  };
  assert_eq!(stmt.returning_li.len(), 1);
  assert_eq!(named_bind_li(&stmt_li[0]), vec!["id"]);
}

#[test]
fn returning_into_accepts_positional_binds() {
  let stmt_li = parse("DELETE FROM t RETURNING a, b INTO :1, :2");
  assert_eq!(named_bind_li(&stmt_li[0]), vec!["1", "2"]);
}

#[test]
fn returning_into_count_mismatch_is_rejected() {
  let error = try_parse("DELETE FROM t RETURNING a, b INTO :x").expect_err("count mismatch");
  assert!(error.to_string().contains("RETURNING list has 2 items"));
  let error = try_parse("DELETE FROM t RETURNING a INTO :x, :y").expect_err("count mismatch");
  assert!(error.to_string().contains("INTO list has 2 binds"));
}

#[test]
fn returning_without_into_or_bind_target_is_rejected() {
  assert!(try_parse("DELETE FROM t RETURNING a").is_err());
  assert!(try_parse("DELETE FROM t RETURNING a INTO plain").is_err());
}
