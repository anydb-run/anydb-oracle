//! Detection and rejection of leftover `(+)` markers.
//!
//! The expression parser records a `(+)` operand as [`IrExpr::OuterMark`].
//! [`crate::outer_join`] consumes those nodes inside a `SELECT ... WHERE`
//! filter. Every other clause uses the checked parsers below, so a marker can
//! never reach the returned IR. Subqueries open a new scope and are left to
//! their own `SELECT` lowering.

use anydb_sql_ir::{
  Error as IrError, IrExpr, OrderByItem, Result as IrResult, WindowFrameBound, WindowSpec,
};

use crate::{
  expr::{parse_expr, parse_expr_li, parse_order_li},
  stmt::Parser,
};

/// Returns whether the expression carries a `(+)` marker outside a subquery.
pub(crate) fn contains_marker(expr: &IrExpr) -> bool {
  match expr {
    IrExpr::Binary { left, right, .. } => contains_marker(left) || contains_marker(right),
    IrExpr::Unary { expr, .. } | IrExpr::IsNull { expr, .. } | IrExpr::Cast { expr, .. } => {
      contains_marker(expr)
    }
    IrExpr::Like {
      expr,
      pattern,
      escape,
      ..
    } => {
      contains_marker(expr)
        || contains_marker(pattern)
        || escape.as_deref().is_some_and(contains_marker)
    }
    IrExpr::Between {
      expr, low, high, ..
    } => contains_marker(expr) || contains_marker(low) || contains_marker(high),
    IrExpr::InList { expr, item_li, .. } => {
      contains_marker(expr) || item_li.iter().any(contains_marker)
    }
    IrExpr::InSubquery { expr, .. } => contains_marker(expr),
    IrExpr::OuterMark { .. } => true,
    IrExpr::Prior { expr } => contains_marker(expr),
    IrExpr::FuncCall(call) => {
      call.arg_li.iter().any(contains_marker)
        || call.filter.as_deref().is_some_and(contains_marker)
        || call
          .order_by_li
          .iter()
          .any(|item| contains_marker(&item.expr))
        || call.over.as_deref().is_some_and(window_has_marker)
    }
    IrExpr::Case {
      operand,
      when_li,
      else_expr,
    } => {
      operand.as_deref().is_some_and(contains_marker)
        || when_li
          .iter()
          .any(|clause| contains_marker(&clause.when) || contains_marker(&clause.then))
        || else_expr.as_deref().is_some_and(contains_marker)
    }
    IrExpr::Row { field_li } => field_li.iter().any(contains_marker),
    IrExpr::Array { elem_li } => elem_li.iter().any(contains_marker),
    IrExpr::Exists { .. } | IrExpr::Subquery(_) => false,
    _ => false,
  }
}

/// Whether one window specification contains a marker.
fn window_has_marker(spec: &WindowSpec) -> bool {
  spec.partition_by_li.iter().any(contains_marker)
    || spec
      .order_by_li
      .iter()
      .any(|item| contains_marker(&item.expr))
    || spec.start.as_ref().is_some_and(bound_has_marker)
    || spec.end.as_ref().is_some_and(bound_has_marker)
}

/// Whether one window frame bound contains a marker.
fn bound_has_marker(bound: &WindowFrameBound) -> bool {
  matches!(
    bound,
    WindowFrameBound::Preceding(expr) | WindowFrameBound::Following(expr)
      if contains_marker(expr)
  )
}

/// Rejects any `(+)` marker left outside a legacy join filter.
pub(crate) fn reject_marker(expr: &IrExpr, offset: usize, clause: &str) -> IrResult<()> {
  if contains_marker(expr) {
    return Err(IrError::Syntax {
      offset,
      message: format!("outer join operator (+) is not valid in {clause}"),
    });
  }
  Ok(())
}

/// Parses one expression and rejects any legacy marker it contains.
pub(crate) fn parse_expr_checked(parser: &mut Parser<'_>, clause: &str) -> IrResult<IrExpr> {
  let offset = parser.peek().pos;
  let expr = parse_expr(parser)?;
  reject_marker(&expr, offset, clause)?;
  Ok(expr)
}

/// Parses a comma-separated expression list without legacy markers.
pub(crate) fn parse_expr_li_checked(
  parser: &mut Parser<'_>,
  clause: &str,
) -> IrResult<Vec<IrExpr>> {
  let offset = parser.peek().pos;
  let expr_li = parse_expr_li(parser)?;
  for expr in &expr_li {
    reject_marker(expr, offset, clause)?;
  }
  Ok(expr_li)
}

/// Parses `ORDER BY` items without legacy markers.
pub(crate) fn parse_order_li_checked(
  parser: &mut Parser<'_>,
  clause: &str,
) -> IrResult<Vec<OrderByItem>> {
  let offset = parser.peek().pos;
  let item_li = parse_order_li(parser)?;
  for item in &item_li {
    reject_marker(&item.expr, offset, clause)?;
  }
  Ok(item_li)
}
