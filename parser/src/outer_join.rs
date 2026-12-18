//! Legacy Oracle `(+)` outer-join lowering.
//!
//! The expression parser records every `(+)` operand as an
//! [`IrExpr::OuterMark`] node. [`lower`] splits a `SELECT ... WHERE` filter on `AND`, classifies each
//! marked predicate, rejects two-sided and unsupported markers, and rewrites
//! the `FROM` list into a left-deep join tree.
//!
//! Oracle semantics: the table whose column carries `(+)` supplies NULL rows.
//! Join predicates define directed dependencies from the base table to the
//! NULL-supplying table, so the table order is a topological order of those
//! dependencies. That order always places the marked table on the right input,
//! therefore every folded predicate becomes a `LEFT JOIN ... ON` condition.
//!
//! The companion `outer_mark` module rejects leftover markers in every clause
//! that cannot host a legacy marker, so the internal marker never leaves the
//! parser.

use core::mem::replace;

use anydb_sql_ir::{
  BinaryOp, Error as IrError, FromItem, Ident, IrExpr, JoinCondition, JoinKind, Result as IrResult,
  WindowFrameBound, WindowSpec,
};

use crate::outer_mark::contains_marker;

/// Rewritten `FROM` list and the remaining filter.
type Lowered = (Vec<FromItem>, Option<Box<IrExpr>>);

/// One classified `(+)` predicate.
struct OuterPredicate {
  /// Index of the NULL-supplying table.
  outer: usize,
  /// Index of the base table when the other operand references one.
  base: Option<usize>,
  /// Predicate with every `(+)` marker removed.
  condition: IrExpr,
}

/// Join tree order and the condition attached to each table.
struct JoinPlan {
  /// Tables in dependency order.
  order_li: Vec<usize>,
  /// Per-table `ON` condition.
  slot_li: Vec<Option<IrExpr>>,
}

/// Rewrites legacy `(+)` predicates into a join tree.
///
/// # Errors
///
/// Reports a syntax diagnostic at `offset` when a marker is two-sided,
/// references one table on both sides, appears without two base tables,
/// conflicts with an explicit ANSI join, depends on an unsupported expression,
/// or forms a dependency cycle.
pub(crate) fn lower(
  from_li: Vec<FromItem>,
  where_clause: Option<Box<IrExpr>>,
  offset: usize,
) -> IrResult<Lowered> {
  let Some(where_clause) = where_clause else {
    return Ok((from_li, None));
  };
  if !contains_marker(&where_clause) {
    return Ok((from_li, Some(where_clause)));
  }
  if from_li.len() < 2 {
    return Err(syntax(
      offset,
      "outer join operator (+) requires two tables",
    ));
  }
  if from_li
    .iter()
    .any(|item| matches!(item, FromItem::Join { .. }))
  {
    return Err(syntax(
      offset,
      "outer join operator (+) cannot combine with explicit joins",
    ));
  }
  let mut pending = vec![*where_clause];
  let mut keep_li = Vec::new();
  let mut predicate_li = Vec::new();
  // Push right first to preserve predicate order, even for a deep AND chain.
  while let Some(mut conjunct) = pending.pop() {
    if let IrExpr::Binary {
      op: BinaryOp::And,
      left,
      right,
    } = &mut conjunct
    {
      pending.push(replace(right.as_mut(), IrExpr::Null));
      pending.push(replace(left.as_mut(), IrExpr::Null));
      continue;
    }
    if !contains_marker(&conjunct) {
      keep_li.push(conjunct);
      continue;
    }
    predicate_li.push(classify(conjunct, &from_li, offset)?);
  }
  let plan = plan_joins(&from_li, &predicate_li, offset)?;
  let item_li = from_li.into_iter().map(Some).collect();
  let tree = plan.build(item_li, offset)?;
  Ok((vec![tree], join_and(keep_li)))
}

/// Validate the operands and consume the only permitted marker in place.
fn classify(
  mut condition: IrExpr,
  from_li: &[FromItem],
  offset: usize,
) -> IrResult<OuterPredicate> {
  let mut table_li = Vec::new();
  let mut collect = |other: &IrExpr| {
    if contains_marker(other) {
      return Err(syntax(
        offset,
        "outer join operator (+) must appear on exactly one side",
      ));
    }
    collect_table_li(other, from_li, offset, &mut table_li)
  };
  let marked = match &mut condition {
    IrExpr::Binary { op, left, right } if is_comparison(*op) => {
      if contains_marker(left) {
        collect(right)?;
        left
      } else {
        collect(left)?;
        right
      }
    }
    IrExpr::IsNull { expr, .. } => expr,
    IrExpr::Like {
      expr,
      pattern,
      escape,
      ..
    } => {
      collect(pattern)?;
      if let Some(escape) = escape {
        collect(escape)?;
      }
      expr
    }
    IrExpr::Between {
      expr, low, high, ..
    } => {
      collect(low)?;
      collect(high)?;
      expr
    }
    IrExpr::InList { expr, item_li, .. } => {
      if item_li.iter().any(contains_marker) {
        return Err(syntax(offset, "(+) must wrap the tested column of IN"));
      }
      for item in item_li {
        collect_table_li(item, from_li, offset, &mut table_li)?;
      }
      expr
    }
    _ => {
      return Err(syntax(
        offset,
        "(+) requires a comparison, LIKE, BETWEEN, IS NULL or IN predicate",
      ));
    }
  };
  let IrExpr::OuterMark { expr: operand } = marked.as_mut() else {
    return Err(syntax(offset, "(+) must wrap a column reference"));
  };
  if !matches!(operand.as_ref(), IrExpr::Column { .. }) {
    return Err(syntax(offset, "(+) must wrap a column reference"));
  }
  let outer = item_index(from_li, operand)
    .ok_or_else(|| syntax(offset, "(+) column does not resolve to a table"))?;
  let base = single_table(&table_li, offset)?;
  if base == Some(outer) {
    return Err(syntax(
      offset,
      "(+) cannot reference the same table on both sides",
    ));
  }
  **marked = replace(operand.as_mut(), IrExpr::Null);
  Ok(OuterPredicate {
    outer,
    base,
    condition,
  })
}

/// Returns whether a binary operator is a supported comparison.
fn is_comparison(op: BinaryOp) -> bool {
  matches!(
    op,
    BinaryOp::Eq | BinaryOp::NotEq | BinaryOp::Lt | BinaryOp::LtEq | BinaryOp::Gt | BinaryOp::GtEq
  )
}

/// Reduces the referenced table set to an optional single table.
fn single_table(table_li: &[usize], offset: usize) -> IrResult<Option<usize>> {
  match table_li {
    [] => Ok(None),
    [index] => Ok(Some(*index)),
    _ => Err(syntax(
      offset,
      "(+) predicate compares more than two tables",
    )),
  }
}

/// Collects every distinct table index referenced by an expression.
fn collect_table_li(
  expr: &IrExpr,
  from_li: &[FromItem],
  offset: usize,
  out_li: &mut Vec<usize>,
) -> IrResult<()> {
  match expr {
    IrExpr::Column { .. } => {
      let Some(index) = item_index(from_li, expr) else {
        return Err(syntax(
          offset,
          "(+) predicate column does not resolve to a table",
        ));
      };
      if !out_li.contains(&index) {
        out_li.push(index);
      }
    }
    IrExpr::Binary { left, right, .. } => {
      collect_table_li(left, from_li, offset, out_li)?;
      collect_table_li(right, from_li, offset, out_li)?;
    }
    IrExpr::Unary { expr, .. } | IrExpr::Cast { expr, .. } | IrExpr::IsNull { expr, .. } => {
      collect_table_li(expr, from_li, offset, out_li)?;
    }
    IrExpr::Like {
      expr,
      pattern,
      escape,
      ..
    } => {
      collect_table_li(expr, from_li, offset, out_li)?;
      collect_table_li(pattern, from_li, offset, out_li)?;
      if let Some(escape) = escape {
        collect_table_li(escape, from_li, offset, out_li)?;
      }
    }
    IrExpr::Between {
      expr, low, high, ..
    } => {
      collect_table_li(expr, from_li, offset, out_li)?;
      collect_table_li(low, from_li, offset, out_li)?;
      collect_table_li(high, from_li, offset, out_li)?;
    }
    IrExpr::InList { expr, item_li, .. } => {
      collect_table_li(expr, from_li, offset, out_li)?;
      for item in item_li {
        collect_table_li(item, from_li, offset, out_li)?;
      }
    }
    IrExpr::InSubquery { expr, .. } => {
      collect_table_li(expr, from_li, offset, out_li)?;
    }
    IrExpr::OuterMark { .. } => {
      return Err(syntax(
        offset,
        "outer join operator (+) must appear on exactly one side",
      ));
    }
    IrExpr::Prior { expr } => collect_table_li(expr, from_li, offset, out_li)?,
    IrExpr::FuncCall(call) => {
      for arg in &call.arg_li {
        collect_table_li(arg, from_li, offset, out_li)?;
      }
      if let Some(filter) = &call.filter {
        collect_table_li(filter, from_li, offset, out_li)?;
      }
      for item in &call.order_by_li {
        collect_table_li(&item.expr, from_li, offset, out_li)?;
      }
      if let Some(over) = &call.over {
        collect_window_li(over, from_li, offset, out_li)?;
      }
    }
    IrExpr::Case {
      operand,
      when_li,
      else_expr,
    } => {
      if let Some(operand) = operand {
        collect_table_li(operand, from_li, offset, out_li)?;
      }
      for clause in when_li {
        collect_table_li(&clause.when, from_li, offset, out_li)?;
        collect_table_li(&clause.then, from_li, offset, out_li)?;
      }
      if let Some(else_expr) = else_expr {
        collect_table_li(else_expr, from_li, offset, out_li)?;
      }
    }
    IrExpr::Row { field_li } => {
      for field in field_li {
        collect_table_li(field, from_li, offset, out_li)?;
      }
    }
    IrExpr::Array { elem_li } => {
      for elem in elem_li {
        collect_table_li(elem, from_li, offset, out_li)?;
      }
    }
    _ => {}
  }
  Ok(())
}

/// Collects the tables referenced by one window specification.
fn collect_window_li(
  spec: &WindowSpec,
  from_li: &[FromItem],
  offset: usize,
  out_li: &mut Vec<usize>,
) -> IrResult<()> {
  for expr in &spec.partition_by_li {
    collect_table_li(expr, from_li, offset, out_li)?;
  }
  for item in &spec.order_by_li {
    collect_table_li(&item.expr, from_li, offset, out_li)?;
  }
  if let Some(bound) = &spec.start {
    collect_bound_li(bound, from_li, offset, out_li)?;
  }
  if let Some(bound) = &spec.end {
    collect_bound_li(bound, from_li, offset, out_li)?;
  }
  Ok(())
}

/// Collects the tables referenced by one window frame bound.
fn collect_bound_li(
  bound: &WindowFrameBound,
  from_li: &[FromItem],
  offset: usize,
  out_li: &mut Vec<usize>,
) -> IrResult<()> {
  match bound {
    WindowFrameBound::Preceding(expr) | WindowFrameBound::Following(expr) => {
      collect_table_li(expr, from_li, offset, out_li)
    }
    _ => Ok(()),
  }
}

/// Builds the dependency graph, rejects cycles and orders the join tree.
fn plan_joins(
  from_li: &[FromItem],
  predicate_li: &[OuterPredicate],
  offset: usize,
) -> IrResult<JoinPlan> {
  let table_cnt = from_li.len();
  let mut marked_li = vec![false; table_cnt];
  for predicate in predicate_li {
    marked_li[predicate.outer] = true;
  }
  let mut edge_li = Vec::new();
  for predicate in predicate_li {
    if let Some(base) = predicate.base {
      push_edge(&mut edge_li, base, predicate.outer);
    }
  }
  for index in 0..table_cnt {
    let mut has_constant = false;
    let mut has_table = false;
    for predicate in predicate_li {
      if predicate.outer == index {
        if predicate.base.is_some() {
          has_table = true;
        } else {
          has_constant = true;
        }
      }
    }
    if !has_constant || has_table {
      continue;
    }
    let mut source_li = Vec::new();
    for (other, &marked) in marked_li.iter().enumerate() {
      if other != index && !marked {
        source_li.push(other);
      }
    }
    if source_li.is_empty() {
      return Err(syntax(offset, "conflicting (+) outer join directions"));
    }
    for source in source_li {
      push_edge(&mut edge_li, source, index);
    }
  }
  let order_li = topo_order(table_cnt, &edge_li, offset)?;
  let mut slot_li = vec![None; table_cnt];
  for predicate in predicate_li {
    let slot = &mut slot_li[predicate.outer];
    let existing = slot.take();
    *slot = Some(match existing {
      Some(existing) => IrExpr::Binary {
        op: BinaryOp::And,
        left: Box::new(existing),
        right: Box::new(predicate.condition.clone()),
      },
      None => predicate.condition.clone(),
    });
  }
  Ok(JoinPlan { order_li, slot_li })
}

/// Adds an edge unless the same dependency is already present.
fn push_edge(edge_li: &mut Vec<(usize, usize)>, from: usize, to: usize) {
  let edge = (from, to);
  if !edge_li.contains(&edge) {
    edge_li.push(edge);
  }
}

/// Orders tables so every base table precedes the table it outer-joins.
fn topo_order(table_cnt: usize, edge_li: &[(usize, usize)], offset: usize) -> IrResult<Vec<usize>> {
  let mut indegree_li = vec![0usize; table_cnt];
  let mut next_li: Vec<Vec<usize>> = vec![Vec::new(); table_cnt];
  for &(from, to) in edge_li {
    indegree_li[to] += 1;
    next_li[from].push(to);
  }
  let mut done_li = vec![false; table_cnt];
  let mut order_li = Vec::with_capacity(table_cnt);
  while order_li.len() < table_cnt {
    let next = (0..table_cnt).find(|&index| !done_li[index] && indegree_li[index] == 0);
    let Some(index) = next else {
      return Err(syntax(offset, "(+) outer joins form a dependency cycle"));
    };
    done_li[index] = true;
    order_li.push(index);
    for &child in &next_li[index] {
      indegree_li[child] -= 1;
    }
  }
  Ok(order_li)
}

impl JoinPlan {
  /// Builds the left-deep join tree in dependency order.
  fn build(mut self, mut item_li: Vec<Option<FromItem>>, offset: usize) -> IrResult<FromItem> {
    let mut order = self.order_li.into_iter();
    let Some(first) = order.next() else {
      return Err(syntax(
        offset,
        "outer join operator (+) requires two tables",
      ));
    };
    let Some(first_item) = item_li.get_mut(first).and_then(Option::take) else {
      return Err(syntax(offset, "invalid outer join plan"));
    };
    let mut tree = first_item;
    for index in order {
      let Some(right) = item_li.get_mut(index).and_then(Option::take) else {
        return Err(syntax(offset, "invalid outer join plan"));
      };
      let (kind, condition) = match self.slot_li[index].take() {
        Some(condition) => (JoinKind::Left, JoinCondition::On(Box::new(condition))),
        None => (JoinKind::Cross, JoinCondition::None),
      };
      tree = FromItem::Join {
        kind,
        left: Box::new(tree),
        right: Box::new(right),
        condition,
      };
    }
    Ok(tree)
  }
}

/// Resolves a column qualifier to a table factor index.
fn item_index(from_li: &[FromItem], expr: &IrExpr) -> Option<usize> {
  let IrExpr::Column { qualifier_li, .. } = expr else {
    return None;
  };
  let qualifier = qualifier_li.last()?;
  from_li.iter().position(|item| item_match(item, qualifier))
}

/// Whether a table factor is named or aliased as `qualifier`.
fn item_match(item: &FromItem, qualifier: &Ident) -> bool {
  match item {
    FromItem::Table { name, alias } => match alias {
      Some(alias) => alias.as_str() == qualifier.as_str(),
      None => name
        .last()
        .is_some_and(|part| part.as_str() == qualifier.as_str()),
    },
    FromItem::Subquery { alias, .. } | FromItem::FuncCall { alias, .. } => alias
      .as_ref()
      .is_some_and(|alias| alias.as_str() == qualifier.as_str()),
    FromItem::Join { .. } => false,
  }
}

/// Conjoins the remaining conjuncts back into one predicate.
fn join_and(item_li: Vec<IrExpr>) -> Option<Box<IrExpr>> {
  let mut iter = item_li.into_iter();
  let first = iter.next()?;
  Some(Box::new(iter.fold(first, |acc, item| IrExpr::Binary {
    op: BinaryOp::And,
    left: Box::new(acc),
    right: Box::new(item),
  })))
}

/// Builds a syntax error at `offset`.
fn syntax(offset: usize, message: &str) -> IrError {
  IrError::Syntax {
    offset,
    message: message.to_owned(),
  }
}
