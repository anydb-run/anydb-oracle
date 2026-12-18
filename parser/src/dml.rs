//! Oracle DML lowering: `INSERT`, multi-table inserts, `MERGE`, `UPDATE` and
//! `DELETE`.
//!
//! Oracle has no `INSERT ALL` node in the shared IR, so each `INTO` arm
//! becomes its own `INSERT ... SELECT` statement. `WHEN MATCHED THEN UPDATE
//! ... DELETE WHERE ...` stays one `UPDATE` arm whose `delete_where` predicate
//! the executor evaluates against the updated row, matching Oracle's
//! update-then-delete order.

use core::num::NonZeroU32;

use anydb_sql_ir::{
  Assignment, BinaryOp, DeleteStmt, FromItem, Ident, InsertSource, InsertStmt, IrExpr, IrStmt,
  MergeAction, MergeMatch, MergeSource, MergeStmt, MergeWhen, ObjectName, ParamRef, QueryStmt,
  Result as IrResult, SelectCore, SelectItem, SetExpr, TableRef, UpdateStmt,
};

use crate::{
  lexer::TokenKind,
  outer_mark::{parse_expr_checked, parse_expr_li_checked},
  stmt::Parser,
};

/// Alias used for the source subquery of a multi-table insert arm.
const SOURCE_ALIAS: &str = "ORACLE$SRC";

/// One target arm of `INSERT ALL` / `INSERT FIRST`.
struct Arm {
  /// Guard inherited from the enclosing `WHEN`/`ELSE`.
  condition: Option<IrExpr>,
  /// Target table.
  table: ObjectName,
  /// Target column list.
  column_li: Vec<Ident>,
  /// Explicit `VALUES` row when the arm carries one.
  value_li: Option<Vec<IrExpr>>,
}

/// `RETURNING` expressions and their `INTO` bind targets.
type ReturningInto = (Vec<SelectItem>, Vec<ParamRef>);

/// Parses `INSERT` or a multi-table insert and returns the emitted statements.
pub(crate) fn parse_insert(parser: &mut Parser<'_>) -> IrResult<Vec<IrStmt>> {
  parser.expect_word("INSERT")?;
  if parser.eat_word("ALL") {
    return parse_multi_insert(parser, false);
  }
  if parser.eat_word("FIRST") {
    return parse_multi_insert(parser, true);
  }
  parser.eat_word("INTO");
  let table = parser.object_name()?;
  let column_li = if parser.at_symbol("(") {
    parse_ident_li(parser)?
  } else {
    Vec::new()
  };
  let source = parse_insert_source(parser)?;
  let (returning_li, returning_into_li) = parse_returning_into(parser)?;
  Ok(vec![IrStmt::Insert(Box::new(InsertStmt {
    with: None,
    table,
    alias: None,
    column_li,
    source,
    on_conflict: None,
    returning_li,
    returning_into_li,
  }))])
}

/// Parses the row source of a single-table `INSERT`.
fn parse_insert_source(parser: &mut Parser<'_>) -> IrResult<InsertSource> {
  if parser.eat_word("VALUES") {
    return Ok(InsertSource::RowList(parse_row_li(parser)?));
  }
  if parser.at_word("SELECT") || parser.at_word("WITH") || parser.at_symbol("(") {
    return Ok(InsertSource::Query(Box::new(parser.parse_query()?)));
  }
  parser.error("expected VALUES or SELECT")
}

/// Parses a multi-table insert into one statement per target arm.
fn parse_multi_insert(parser: &mut Parser<'_>, first: bool) -> IrResult<Vec<IrStmt>> {
  let mut arm_li = Vec::new();
  let mut guard = None;
  let mut seen_li: Vec<IrExpr> = Vec::new();
  loop {
    if parser.eat_word("WHEN") {
      let condition = parse_expr_checked(parser, "INSERT condition")?;
      parser.expect_word("THEN")?;
      // INSERT FIRST takes the first matching arm only, so every later guard
      // excludes all earlier conditions.
      let next_guard = if first {
        first_guard(&condition, &seen_li)
      } else {
        condition.clone()
      };
      seen_li.push(condition);
      guard = Some(next_guard);
      continue;
    }
    if parser.eat_word("ELSE") {
      // Both INSERT ALL and INSERT FIRST run ELSE only when no WHEN matched.
      let Some(condition) = negate_or(&seen_li) else {
        return parser.error("ELSE requires a preceding WHEN");
      };
      guard = Some(condition);
      continue;
    }
    if parser.eat_word("INTO") {
      let table = parser.object_name()?;
      let column_li = if parser.at_symbol("(") {
        parse_ident_li(parser)?
      } else {
        Vec::new()
      };
      let value_li = if parser.eat_word("VALUES") {
        Some(parse_row_paren(parser)?)
      } else {
        None
      };
      arm_li.push(Arm {
        condition: guard.clone(),
        table,
        column_li,
        value_li,
      });
      continue;
    }
    break;
  }
  if arm_li.is_empty() {
    return parser.error("INSERT ALL/FIRST requires at least one INTO");
  }
  let subquery = if parser.at_eof() {
    None
  } else {
    Some(parser.parse_query()?)
  };
  let mut stmt_li = Vec::with_capacity(arm_li.len());
  for arm in arm_li {
    let Arm {
      condition,
      table,
      column_li,
      value_li,
    } = arm;
    let query = arm_query(condition, value_li, subquery.as_ref());
    stmt_li.push(IrStmt::Insert(Box::new(InsertStmt {
      with: None,
      table,
      alias: None,
      column_li,
      source: InsertSource::Query(Box::new(query)),
      on_conflict: None,
      returning_li: Vec::new(),
      returning_into_li: Vec::new(),
    })));
  }
  Ok(stmt_li)
}

/// Builds the `SELECT` that feeds one multi-table insert arm.
fn arm_query(
  condition: Option<IrExpr>,
  value_li: Option<Vec<IrExpr>>,
  subquery: Option<&QueryStmt>,
) -> QueryStmt {
  let from_li = match subquery {
    Some(query) => vec![FromItem::Subquery {
      query: Box::new(query.clone()),
      alias: Some(Ident::new(SOURCE_ALIAS)),
    }],
    None => Vec::new(),
  };
  let item_li = match value_li {
    Some(value_li) => value_li
      .into_iter()
      .map(|expr| SelectItem { expr, alias: None })
      .collect(),
    None => {
      let expr = if subquery.is_some() {
        IrExpr::QualifiedStar {
          qualifier_li: vec![Ident::new(SOURCE_ALIAS)],
        }
      } else {
        IrExpr::Star
      };
      vec![SelectItem { expr, alias: None }]
    }
  };
  QueryStmt {
    with: None,
    body: SetExpr::Select(Box::new(SelectCore {
      distinct: false,
      item_li,
      from_li,
      where_clause: condition.map(Box::new),
      group_by_li: Vec::new(),
      having: None,
    })),
    hierarchy: None,
    sibling_order: false,
    order_by_li: Vec::new(),
    limit: None,
    offset: None,
    locking_li: Vec::new(),
  }
}

/// Builds `condition AND <no earlier WHEN was TRUE>` for an `INSERT FIRST` arm.
fn first_guard(condition: &IrExpr, seen_li: &[IrExpr]) -> IrExpr {
  match negate_or(seen_li) {
    Some(previous) => IrExpr::Binary {
      op: BinaryOp::And,
      left: Box::new(condition.clone()),
      right: Box::new(previous),
    },
    None => condition.clone(),
  }
}

/// Builds `<no earlier WHEN was TRUE>` for a later `INSERT FIRST` or `ELSE` arm.
///
/// Oracle treats a `WHEN` condition that evaluates to `NULL` as not matched, so
/// the complement must treat `NULL` exactly like `FALSE`. `x IS DISTINCT FROM
/// TRUE` has that three-valued behaviour, while `NOT x` would propagate `NULL`
/// and silently drop every later arm.
fn negate_or(cond_li: &[IrExpr]) -> Option<IrExpr> {
  let mut iter = cond_li.iter().cloned();
  let first = iter.next()?;
  let any = iter.fold(first, |acc, item| IrExpr::Binary {
    op: BinaryOp::Or,
    left: Box::new(acc),
    right: Box::new(item),
  });
  Some(IrExpr::Binary {
    op: BinaryOp::IsDistinctFrom,
    left: Box::new(any),
    right: Box::new(IrExpr::Bool(true)),
  })
}

/// Parses a `VALUES (...), (...)` row list.
fn parse_row_li(parser: &mut Parser<'_>) -> IrResult<Vec<Vec<IrExpr>>> {
  let mut row_li = vec![parse_row_paren(parser)?];
  while parser.eat_symbol(",") {
    row_li.push(parse_row_paren(parser)?);
  }
  Ok(row_li)
}

/// Parses one parenthesised row of expressions.
fn parse_row_paren(parser: &mut Parser<'_>) -> IrResult<Vec<IrExpr>> {
  parser.expect_symbol("(")?;
  let row = if parser.at_symbol(")") {
    Vec::new()
  } else {
    parse_expr_li_checked(parser, "VALUES")?
  };
  parser.expect_symbol(")")?;
  Ok(row)
}

/// Parses an optional `RETURNING <expr_list> INTO <bind_list>` clause.
///
/// The two lists are returned separately so the output bind targets never
/// become ordinary `SELECT` columns. Their lengths must match, because Oracle
/// assigns one returned expression to each bind variable.
fn parse_returning_into(parser: &mut Parser<'_>) -> IrResult<ReturningInto> {
  if !parser.eat_word("RETURNING") {
    return Ok((Vec::new(), Vec::new()));
  }
  let mut item_li = Vec::new();
  loop {
    let expr = parse_expr_checked(parser, "RETURNING")?;
    item_li.push(SelectItem { expr, alias: None });
    if !parser.eat_symbol(",") {
      break;
    }
  }
  parser.expect_word("INTO")?;
  let bind_li = parse_bind_li(parser)?;
  if item_li.len() != bind_li.len() {
    return parser.error(format!(
      "RETURNING list has {} items but INTO list has {} binds",
      item_li.len(),
      bind_li.len()
    ));
  }
  Ok((item_li, bind_li))
}

/// Parses the `:name` or `:n` bind targets of a `RETURNING ... INTO` clause.
fn parse_bind_li(parser: &mut Parser<'_>) -> IrResult<Vec<ParamRef>> {
  let mut bind_li = Vec::new();
  loop {
    let token = parser.peek();
    if token.kind != TokenKind::Param {
      return parser.error("expected bind variable");
    }
    parser.advance();
    bind_li.push(bind_target(parser, token.text)?);
    if !parser.eat_symbol(",") {
      break;
    }
  }
  Ok(bind_li)
}

/// Decodes one `:name` or `:n` token into a bind reference.
fn bind_target(parser: &Parser<'_>, text: &str) -> IrResult<ParamRef> {
  if !text.bytes().all(|byte| byte.is_ascii_digit()) {
    return Ok(ParamRef::Named(text.to_owned().into()));
  }
  let Ok(raw) = text.parse::<u32>() else {
    return parser.error("invalid bind position");
  };
  let Some(position) = NonZeroU32::new(raw) else {
    return parser.error("bind position must be positive");
  };
  Ok(ParamRef::Positional(position))
}

/// Parses `UPDATE` without a `FROM` clause.
pub(crate) fn parse_update(parser: &mut Parser<'_>) -> IrResult<UpdateStmt> {
  parser.expect_word("UPDATE")?;
  let table = parser.object_name()?;
  let alias = parse_optional_alias(parser)?;
  parser.expect_word("SET")?;
  let set_li = parse_assignment_li(parser)?;
  let where_clause = if parser.eat_word("WHERE") {
    Some(Box::new(parse_expr_checked(parser, "UPDATE")?))
  } else {
    None
  };
  let (returning_li, returning_into_li) = parse_returning_into(parser)?;
  Ok(UpdateStmt {
    with: None,
    table,
    alias,
    set_li,
    from_li: Vec::new(),
    where_clause,
    returning_li,
    returning_into_li,
  })
}

/// Parses `DELETE [FROM] table [alias] [WHERE ...]`.
pub(crate) fn parse_delete(parser: &mut Parser<'_>) -> IrResult<DeleteStmt> {
  parser.expect_word("DELETE")?;
  parser.eat_word("FROM");
  let table = parser.object_name()?;
  let alias = parse_optional_alias(parser)?;
  let where_clause = if parser.eat_word("WHERE") {
    Some(Box::new(parse_expr_checked(parser, "DELETE")?))
  } else {
    None
  };
  let (returning_li, returning_into_li) = parse_returning_into(parser)?;
  Ok(DeleteStmt {
    with: None,
    table,
    alias,
    using_li: Vec::new(),
    where_clause,
    returning_li,
    returning_into_li,
  })
}

/// Parses `MERGE INTO ... USING ... ON ... WHEN ...`.
pub(crate) fn parse_merge(parser: &mut Parser<'_>) -> IrResult<MergeStmt> {
  parser.expect_word("MERGE")?;
  parser.expect_word("INTO")?;
  let target = TableRef {
    name: parser.object_name()?,
    alias: parse_optional_alias(parser)?,
  };
  parser.expect_word("USING")?;
  let source = parse_merge_source(parser)?;
  parser.expect_word("ON")?;
  let on = parse_expr_checked(parser, "MERGE ON")?;
  let mut when_li = Vec::new();
  while parser.eat_word("WHEN") {
    parse_merge_when(parser, &mut when_li)?;
  }
  if when_li.is_empty() {
    return parser.error("MERGE requires at least one WHEN clause");
  }
  let (returning_li, returning_into_li) = parse_returning_into(parser)?;
  Ok(MergeStmt {
    with: None,
    target,
    source,
    on,
    when_li,
    returning_li,
    returning_into_li,
  })
}

/// Parses the `USING` input of a `MERGE`.
fn parse_merge_source(parser: &mut Parser<'_>) -> IrResult<MergeSource> {
  if parser.at_symbol("(") && (parser.word_at(1, "SELECT") || parser.word_at(1, "WITH")) {
    parser.expect_symbol("(")?;
    let query = parser.parse_query()?;
    parser.expect_symbol(")")?;
    let Some(alias) = parse_optional_alias(parser)? else {
      return parser.error("MERGE subquery requires an alias");
    };
    return Ok(MergeSource::Subquery {
      query: Box::new(query),
      alias,
    });
  }
  Ok(MergeSource::Table(TableRef {
    name: parser.object_name()?,
    alias: parse_optional_alias(parser)?,
  }))
}

/// Parses one `WHEN MATCHED` or `WHEN NOT MATCHED` arm.
fn parse_merge_when(parser: &mut Parser<'_>, when_li: &mut Vec<MergeWhen>) -> IrResult<()> {
  let matched = if parser.eat_word("MATCHED") {
    true
  } else if parser.eat_word("NOT") {
    parser.expect_word("MATCHED")?;
    false
  } else {
    return parser.error("expected MATCHED or NOT MATCHED");
  };
  parser.expect_word("THEN")?;
  if !matched {
    parser.expect_word("INSERT")?;
    let column_li = if parser.at_symbol("(") {
      parse_ident_li(parser)?
    } else {
      Vec::new()
    };
    parser.expect_word("VALUES")?;
    let value_li = parse_row_paren(parser)?;
    when_li.push(MergeWhen {
      match_kind: MergeMatch::NotMatchedByTarget,
      condition: None,
      action: MergeAction::Insert {
        column_li,
        value_li,
      },
    });
    return Ok(());
  }
  if parser.eat_word("UPDATE") {
    parser.expect_word("SET")?;
    let set_li = parse_assignment_li(parser)?;
    let delete_where = if parser.eat_word("DELETE") {
      parser.expect_word("WHERE")?;
      Some(Box::new(parse_expr_checked(parser, "MERGE DELETE WHERE")?))
    } else {
      None
    };
    // Oracle updates every matched row first and then deletes the updated rows
    // that satisfy `DELETE WHERE`; the action keeps the post-update predicate so
    // the executor can evaluate it against the updated row under three-valued
    // logic instead of desugaring it into a pre-update delete arm.
    when_li.push(MergeWhen {
      match_kind: MergeMatch::Matched,
      condition: None,
      action: MergeAction::Update {
        set_li,
        delete_where,
      },
    });
    return Ok(());
  }
  if parser.eat_word("DELETE") {
    when_li.push(MergeWhen {
      match_kind: MergeMatch::Matched,
      condition: None,
      action: MergeAction::Delete,
    });
    return Ok(());
  }
  parser.error("expected UPDATE or DELETE after WHEN MATCHED THEN")
}

/// Parses `target = value` assignments.
fn parse_assignment_li(parser: &mut Parser<'_>) -> IrResult<Vec<Assignment>> {
  let mut assignment_li = Vec::new();
  loop {
    let mut target = parser.ident()?;
    while parser.eat_symbol(".") {
      target = parser.ident()?;
    }
    parser.expect_symbol("=")?;
    let value = parse_expr_checked(parser, "SET")?;
    assignment_li.push(Assignment { target, value });
    if !parser.eat_symbol(",") {
      break;
    }
  }
  Ok(assignment_li)
}

/// Parses a parenthesised identifier list.
fn parse_ident_li(parser: &mut Parser<'_>) -> IrResult<Vec<Ident>> {
  parser.expect_symbol("(")?;
  if parser.at_symbol(")") {
    parser.advance();
    return Ok(Vec::new());
  }
  let mut ident_li = vec![parser.ident()?];
  while parser.eat_symbol(",") {
    ident_li.push(parser.ident()?);
  }
  parser.expect_symbol(")")?;
  Ok(ident_li)
}

/// Parses an optional alias that stops before the next clause keyword.
fn parse_optional_alias(parser: &mut Parser<'_>) -> IrResult<Option<Ident>> {
  if parser.eat_word("AS") {
    return Ok(Some(parser.ident()?));
  }
  let token = parser.peek();
  let allowed = match token.kind {
    TokenKind::Quoted => true,
    TokenKind::Word => !is_clause_word(token.text),
    _ => false,
  };
  if allowed {
    return Ok(Some(parser.ident()?));
  }
  Ok(None)
}

/// Whether a bare word starts a clause that ends an alias.
fn is_clause_word(word: &str) -> bool {
  matches!(
    word.to_ascii_uppercase().as_str(),
    "SET"
      | "VALUES"
      | "WHERE"
      | "USING"
      | "ON"
      | "WHEN"
      | "RETURNING"
      | "DELETE"
      | "INSERT"
      | "UPDATE"
  )
}
