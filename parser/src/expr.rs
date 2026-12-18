//! Oracle expression parser lowering onto [`anydb_sql_ir::IrExpr`].
//!
//! The Pratt loop binds `OR` < `AND` < `NOT` < comparison < `||` < `+`/`-`
//! < `*`/`/` < unary. Oracle-specific forms use typed IR nodes: `PRIOR`
//! becomes [`IrExpr::Prior`], and the legacy `(+)` marker becomes
//! [`IrExpr::OuterMark`] until the outer-join pass folds it into a join.

use core::num::NonZeroU32;

use anydb_base::SqlType;
use anydb_sql_ir::{
  BinaryOp, Error as IrError, FrameExclusion, FrameUnit, FuncCall, Ident, IrExpr, NullOrder,
  ObjectName, OrderByItem, ParamRef, Result as IrResult, SortDir, TypeName, UnaryOp, WhenClause,
  WindowFrameBound, WindowSpec,
};

use crate::{
  lexer::{Token, TokenKind},
  sql_type::parse_type,
  stmt::Parser,
};

const BP_OR: u8 = 1;
const BP_AND: u8 = 2;
const BP_NOT: u8 = 3;
const BP_CMP: u8 = 4;
const BP_CONCAT: u8 = 5;
const BP_ADD: u8 = 6;
const BP_MUL: u8 = 7;
const BP_UNARY: u8 = 8;

/// Parses one expression.
///
/// The node budget belongs to the whole statement, so nested expressions share
/// one bound and the resulting tree depth stays safe for recursive rewrites.
pub(crate) fn parse_expr(parser: &mut Parser<'_>) -> IrResult<IrExpr> {
  parse_bp(parser, 0)
}

/// Parses a comma-separated expression list.
pub(crate) fn parse_expr_li(parser: &mut Parser<'_>) -> IrResult<Vec<IrExpr>> {
  let mut expr_li = vec![parse_expr(parser)?];
  while parser.eat_symbol(",") {
    expr_li.push(parse_expr(parser)?);
  }
  Ok(expr_li)
}

/// Parses `ORDER BY` items used by queries and aggregate calls.
pub(crate) fn parse_order_li(parser: &mut Parser<'_>) -> IrResult<Vec<OrderByItem>> {
  let mut item_li = Vec::new();
  loop {
    let expr = parse_expr(parser)?;
    let direction = if parser.eat_word("ASC") {
      SortDir::Asc
    } else if parser.eat_word("DESC") {
      SortDir::Desc
    } else {
      SortDir::Default
    };
    let null_order = if parser.eat_word("NULLS") {
      if parser.eat_word("FIRST") {
        NullOrder::First
      } else if parser.eat_word("LAST") {
        NullOrder::Last
      } else {
        return parser.error("expected FIRST or LAST after NULLS");
      }
    } else {
      NullOrder::Default
    };
    item_li.push(OrderByItem {
      expr,
      direction,
      null_order,
    });
    if !parser.eat_symbol(",") {
      break;
    }
  }
  Ok(item_li)
}

/// Builds a function call expression with no modifiers.
pub(crate) fn call(name: &str, arg_li: Vec<IrExpr>) -> IrExpr {
  IrExpr::FuncCall(Box::new(FuncCall {
    name: ObjectName::simple(name),
    arg_li,
    distinct: false,
    filter: None,
    order_by_li: Vec::new(),
    over: None,
  }))
}

/// Parses one expression with the given minimum binding power.
fn parse_bp(parser: &mut Parser<'_>, min_bp: u8) -> IrResult<IrExpr> {
  parser.enter()?;
  let out = parse_bp_inner(parser, min_bp);
  parser.leave();
  out
}

/// Pratt loop body, run inside one depth level.
fn parse_bp_inner(parser: &mut Parser<'_>, min_bp: u8) -> IrResult<IrExpr> {
  let mut lhs = parse_prefix(parser)?;
  loop {
    if parser.at_word("IS") {
      if BP_CMP < min_bp {
        break;
      }
      parser.tick_expr()?;
      lhs = parse_is(parser, lhs)?;
      continue;
    }
    let (negated, special) = special_kind(parser);
    if let Some(kind) = special {
      if BP_CMP < min_bp {
        break;
      }
      parser.tick_expr()?;
      if negated {
        parser.advance();
      }
      lhs = parse_special(parser, lhs, kind, negated)?;
      continue;
    }
    let Some((op, bp)) = binary_op(parser) else {
      break;
    };
    if bp < min_bp {
      break;
    }
    parser.tick_expr()?;
    parser.advance();
    let rhs = parse_bp(parser, bp + 1)?;
    lhs = IrExpr::Binary {
      op,
      left: Box::new(lhs),
      right: Box::new(rhs),
    };
  }
  Ok(lhs)
}

/// Comparison words that need dedicated right-hand parsing.
#[derive(Clone, Copy)]
enum Special {
  /// `[NOT] LIKE`.
  Like,
  /// `[NOT] IN`.
  In,
  /// `[NOT] BETWEEN`.
  Between,
}

/// Returns whether `NOT` precedes a special comparison and which one.
fn special_kind(parser: &Parser<'_>) -> (bool, Option<Special>) {
  if let Some(kind) = word_special(parser) {
    return (false, Some(kind));
  }
  if parser.at_word("NOT") {
    let next = parser.peek_at(1);
    if next.kind == TokenKind::Word {
      let kind = match next.text.to_ascii_uppercase().as_str() {
        "LIKE" => Some(Special::Like),
        "IN" => Some(Special::In),
        "BETWEEN" => Some(Special::Between),
        _ => None,
      };
      return (kind.is_some(), kind);
    }
  }
  (false, None)
}

/// Returns the special comparison starting at the cursor.
fn word_special(parser: &Parser<'_>) -> Option<Special> {
  if parser.at_word("LIKE") {
    Some(Special::Like)
  } else if parser.at_word("IN") {
    Some(Special::In)
  } else if parser.at_word("BETWEEN") {
    Some(Special::Between)
  } else {
    None
  }
}

/// Parses the right side of a special comparison.
fn parse_special(
  parser: &mut Parser<'_>,
  lhs: IrExpr,
  kind: Special,
  negated: bool,
) -> IrResult<IrExpr> {
  match kind {
    Special::Like => {
      parser.expect_word("LIKE")?;
      let pattern = parse_bp(parser, BP_CMP + 1)?;
      let escape = if parser.eat_word("ESCAPE") {
        Some(Box::new(parse_bp(parser, BP_CMP + 1)?))
      } else {
        None
      };
      Ok(IrExpr::Like {
        expr: Box::new(lhs),
        pattern: Box::new(pattern),
        escape,
        negated,
        case_insensitive: false,
      })
    }
    Special::In => {
      parser.expect_word("IN")?;
      parser.expect_symbol("(")?;
      if parser.at_word("SELECT") || parser.at_word("WITH") {
        let query = parser.parse_query()?;
        parser.expect_symbol(")")?;
        return Ok(IrExpr::InSubquery {
          expr: Box::new(lhs),
          query: Box::new(query),
          negated,
        });
      }
      let item_li = parse_expr_li(parser)?;
      parser.expect_symbol(")")?;
      Ok(IrExpr::InList {
        expr: Box::new(lhs),
        item_li,
        negated,
      })
    }
    Special::Between => {
      parser.expect_word("BETWEEN")?;
      let low = parse_bp(parser, BP_CMP + 1)?;
      parser.expect_word("AND")?;
      let high = parse_bp(parser, BP_CMP + 1)?;
      Ok(IrExpr::Between {
        expr: Box::new(lhs),
        low: Box::new(low),
        high: Box::new(high),
        negated,
        symmetric: false,
      })
    }
  }
}

/// Returns the infix operator at the cursor and its binding power.
fn binary_op(parser: &Parser<'_>) -> Option<(BinaryOp, u8)> {
  let token = parser.peek();
  if token.kind == TokenKind::Symbol {
    let mapped = match token.text {
      "=" => (BinaryOp::Eq, BP_CMP),
      "<>" | "!=" => (BinaryOp::NotEq, BP_CMP),
      "<" => (BinaryOp::Lt, BP_CMP),
      "<=" => (BinaryOp::LtEq, BP_CMP),
      ">" => (BinaryOp::Gt, BP_CMP),
      ">=" => (BinaryOp::GtEq, BP_CMP),
      "||" => (BinaryOp::Concat, BP_CONCAT),
      "+" => (BinaryOp::Add, BP_ADD),
      "-" => (BinaryOp::Sub, BP_ADD),
      "*" => (BinaryOp::Mul, BP_MUL),
      "/" => (BinaryOp::Div, BP_MUL),
      "%" => (BinaryOp::Rem, BP_MUL),
      _ => return None,
    };
    return Some(mapped);
  }
  if token.kind != TokenKind::Word {
    return None;
  }
  match token.text.to_ascii_uppercase().as_str() {
    "OR" => Some((BinaryOp::Or, BP_OR)),
    "AND" => Some((BinaryOp::And, BP_AND)),
    _ => None,
  }
}

/// Parses `IS [NOT] NULL` and the boolean predicates of Oracle 23ai.
fn parse_is(parser: &mut Parser<'_>, lhs: IrExpr) -> IrResult<IrExpr> {
  parser.expect_word("IS")?;
  let negated = parser.eat_word("NOT");
  if parser.eat_word("NULL") {
    return Ok(IrExpr::IsNull {
      expr: Box::new(lhs),
      negated,
    });
  }
  let value = if parser.eat_word("TRUE") {
    Some(true)
  } else if parser.eat_word("FALSE") {
    Some(false)
  } else {
    None
  };
  if let Some(value) = value {
    let binary = IrExpr::Binary {
      op: BinaryOp::Eq,
      left: Box::new(lhs),
      right: Box::new(IrExpr::Bool(value)),
    };
    return Ok(if negated {
      IrExpr::Unary {
        op: UnaryOp::Not,
        expr: Box::new(binary),
      }
    } else {
      binary
    });
  }
  parser.error("expected NULL, TRUE or FALSE after IS")
}

/// Parses a prefix expression.
fn parse_prefix(parser: &mut Parser<'_>) -> IrResult<IrExpr> {
  parser.tick_expr()?;
  let token = parser.peek();
  match token.kind {
    TokenKind::Number => {
      parser.advance();
      number_expr(token.text)
    }
    TokenKind::Str | TokenKind::AltStr => Ok(IrExpr::Text(parser.string()?.into())),
    TokenKind::Param => parse_param(parser, token),
    TokenKind::Quoted => parse_column_or_call(parser),
    TokenKind::Symbol => parse_symbol_prefix(parser),
    TokenKind::Word => parse_word_prefix(parser),
    TokenKind::Eof => parser.error("expected expression"),
  }
}

/// Parses one `:name` or `:1` host bind parameter.
fn parse_param(parser: &mut Parser<'_>, token: Token<'_>) -> IrResult<IrExpr> {
  parser.advance();
  if token.text.bytes().all(|byte| byte.is_ascii_digit()) {
    let raw = token
      .text
      .parse::<u32>()
      .map_err(|_| IrError::InvalidLiteral(token.text.to_owned()))?;
    let Some(position) = NonZeroU32::new(raw) else {
      return parser.error("bind position must be positive");
    };
    return Ok(IrExpr::Param(ParamRef::Positional(position)));
  }
  Ok(IrExpr::Param(ParamRef::Named(token.text.to_owned().into())))
}

/// Parses a prefix symbol such as a unary operator or a parenthesised form.
fn parse_symbol_prefix(parser: &mut Parser<'_>) -> IrResult<IrExpr> {
  let token = parser.advance();
  match token.text {
    "(" => {
      if parser.at_word("SELECT") || parser.at_word("WITH") {
        let query = parser.parse_query()?;
        parser.expect_symbol(")")?;
        return Ok(IrExpr::Subquery(Box::new(query)));
      }
      let first = parse_expr(parser)?;
      if parser.eat_symbol(",") {
        let mut field_li = vec![first];
        loop {
          field_li.push(parse_expr(parser)?);
          if !parser.eat_symbol(",") {
            break;
          }
        }
        parser.expect_symbol(")")?;
        return Ok(IrExpr::Row { field_li });
      }
      parser.expect_symbol(")")?;
      Ok(first)
    }
    "*" => Ok(IrExpr::Star),
    "-" => {
      let expr = parse_bp(parser, BP_UNARY)?;
      Ok(IrExpr::Unary {
        op: UnaryOp::Minus,
        expr: Box::new(expr),
      })
    }
    "+" => {
      let expr = parse_bp(parser, BP_UNARY)?;
      Ok(IrExpr::Unary {
        op: UnaryOp::Plus,
        expr: Box::new(expr),
      })
    }
    _ => parser.error("unexpected operator"),
  }
}

/// Parses a word-led prefix: literal, function, case or column reference.
fn parse_word_prefix(parser: &mut Parser<'_>) -> IrResult<IrExpr> {
  if parser.peek_at(1).kind == TokenKind::Str {
    if parser.at_word("DATE") {
      parser.advance();
      return type_literal(parser, SqlType::Date, "DATE");
    }
    if parser.at_word("TIMESTAMP") {
      parser.advance();
      return type_literal(parser, SqlType::Timestamp, "TIMESTAMP");
    }
  }
  if parser.eat_word("NULL") {
    return Ok(IrExpr::Null);
  }
  if parser.eat_word("TRUE") {
    return Ok(IrExpr::Bool(true));
  }
  if parser.eat_word("FALSE") {
    return Ok(IrExpr::Bool(false));
  }
  if parser.at_word("CASE") {
    return parse_case(parser);
  }
  if parser.at_word("EXISTS") {
    parser.advance();
    parser.expect_symbol("(")?;
    let query = parser.parse_query()?;
    parser.expect_symbol(")")?;
    return Ok(IrExpr::Exists {
      query: Box::new(query),
      negated: false,
    });
  }
  if parser.at_word("NOT") {
    parser.advance();
    let expr = parse_bp(parser, BP_NOT)?;
    return Ok(IrExpr::Unary {
      op: UnaryOp::Not,
      expr: Box::new(expr),
    });
  }
  if parser.at_word("PRIOR") {
    parser.advance();
    let expr = parse_bp(parser, BP_UNARY)?;
    return Ok(IrExpr::Prior {
      expr: Box::new(expr),
    });
  }
  if parser.at_word("CAST") {
    return parse_cast(parser);
  }
  if is_niladic(parser) {
    let name = parser.ident()?;
    return Ok(call(name.as_str(), Vec::new()));
  }
  parse_column_or_call(parser)
}

/// Builds a typed literal such as `DATE '2024-01-01'`.
fn type_literal(parser: &mut Parser<'_>, sql_type: SqlType, name: &str) -> IrResult<IrExpr> {
  let text = parser.string()?;
  Ok(IrExpr::Cast {
    expr: Box::new(IrExpr::Text(text.into())),
    to: Box::new(TypeName::named(sql_type, name)),
    implicit: false,
  })
}

/// Returns whether the current word is a function callable without parentheses.
fn is_niladic(parser: &Parser<'_>) -> bool {
  if parser.symbol_at(1, "(") {
    return false;
  }
  matches!(
    parser.peek().text.to_ascii_uppercase().as_str(),
    "CURRENT_DATE"
      | "CURRENT_TIMESTAMP"
      | "CURRENT_TIME"
      | "LOCALTIMESTAMP"
      | "SYSDATE"
      | "SYSTIMESTAMP"
      | "SESSIONTIMEZONE"
      | "USER"
      | "UID"
  )
}

/// Parses `CASE` in either searched or simple form.
fn parse_case(parser: &mut Parser<'_>) -> IrResult<IrExpr> {
  parser.expect_word("CASE")?;
  let operand = if parser.at_word("WHEN") {
    None
  } else {
    Some(Box::new(parse_expr(parser)?))
  };
  let mut when_li = Vec::new();
  while parser.eat_word("WHEN") {
    let when = parse_expr(parser)?;
    parser.expect_word("THEN")?;
    let then = parse_expr(parser)?;
    when_li.push(WhenClause { when, then });
  }
  if when_li.is_empty() {
    return parser.error("CASE requires at least one WHEN arm");
  }
  let else_expr = if parser.eat_word("ELSE") {
    Some(Box::new(parse_expr(parser)?))
  } else {
    None
  };
  parser.expect_word("END")?;
  Ok(IrExpr::Case {
    operand,
    when_li,
    else_expr,
  })
}

/// Parses `CAST(expr AS type)`.
fn parse_cast(parser: &mut Parser<'_>) -> IrResult<IrExpr> {
  parser.expect_word("CAST")?;
  parser.expect_symbol("(")?;
  let expr = parse_expr(parser)?;
  parser.expect_word("AS")?;
  let to = parse_type(parser)?;
  parser.expect_symbol(")")?;
  Ok(IrExpr::Cast {
    expr: Box::new(expr),
    to: Box::new(to),
    implicit: false,
  })
}

/// Parses a column reference, sequence pseudocolumn or function call.
fn parse_column_or_call(parser: &mut Parser<'_>) -> IrResult<IrExpr> {
  let mut part_li = vec![parser.ident()?];
  loop {
    if !parser.eat_symbol(".") {
      break;
    }
    if parser.eat_symbol("*") {
      return Ok(IrExpr::QualifiedStar {
        qualifier_li: part_li,
      });
    }
    let part = parser.ident()?;
    let upper = part.as_str().to_ascii_uppercase();
    if !part.quoted
      && (upper == "NEXTVAL" || upper == "CURRVAL")
      && !parser.at_symbol("(")
      && !parser.at_symbol("(+)")
    {
      let sequence = ObjectName::new(part_li).to_dotted();
      let name = if upper == "NEXTVAL" {
        "nextval"
      } else {
        "currval"
      };
      return Ok(call(name, vec![IrExpr::Text(sequence.into())]));
    }
    part_li.push(part);
  }
  if parser.eat_symbol("(+)") {
    let column = build_column(parser, part_li)?;
    return Ok(IrExpr::OuterMark {
      expr: Box::new(column),
    });
  }
  if parser.at_symbol("(") {
    parser.advance();
    return parse_call_after_open(parser, part_li);
  }
  build_column(parser, part_li)
}

/// Builds a column reference from its qualified parts.
fn build_column(parser: &Parser<'_>, mut part_li: Vec<Ident>) -> IrResult<IrExpr> {
  let Some(name) = part_li.pop() else {
    return parser.error("expected column reference");
  };
  Ok(IrExpr::Column {
    qualifier_li: part_li,
    name,
  })
}

/// Parses a function argument list after its opening parenthesis.
fn parse_call_after_open(parser: &mut Parser<'_>, part_li: Vec<Ident>) -> IrResult<IrExpr> {
  let distinct = parser.eat_word("DISTINCT") || parser.eat_word("UNIQUE");
  let mut arg_li = Vec::new();
  if !parser.at_symbol(")") {
    arg_li.push(parse_expr(parser)?);
    while parser.eat_symbol(",") {
      arg_li.push(parse_expr(parser)?);
    }
  }
  let mut order_by_li = if parser.eat_word("ORDER") {
    parser.expect_word("BY")?;
    parse_order_li(parser)?
  } else {
    Vec::new()
  };
  // Oracle places `ON OVERFLOW` inside the argument list, after the optional
  // delimiter. Both overflow policies are accepted and do not alter the IR.
  if parser.at_word("ON") {
    parse_overflow(parser)?;
  }
  parser.expect_symbol(")")?;
  // `LISTAGG(...) WITHIN GROUP (ORDER BY ...)` carries its ordering outside
  // the argument list.
  if parser.eat_word("WITHIN") {
    parser.expect_word("GROUP")?;
    parser.expect_symbol("(")?;
    parser.expect_word("ORDER")?;
    parser.expect_word("BY")?;
    order_by_li = parse_order_li(parser)?;
    parser.expect_symbol(")")?;
  }
  if parser.at_word("ON") {
    parse_overflow(parser)?;
  }
  let filter = if parser.eat_word("FILTER") {
    parser.expect_symbol("(")?;
    parser.expect_word("WHERE")?;
    let predicate = parse_expr(parser)?;
    parser.expect_symbol(")")?;
    Some(Box::new(predicate))
  } else {
    None
  };
  let over = parse_over(parser)?;
  Ok(IrExpr::FuncCall(Box::new(FuncCall {
    name: ObjectName::new(part_li),
    arg_li,
    distinct,
    filter,
    order_by_li,
    over,
  })))
}

/// Parses the optional `ON OVERFLOW ERROR|TRUNCATE` clause.
fn parse_overflow(parser: &mut Parser<'_>) -> IrResult<()> {
  parser.expect_word("ON")?;
  parser.expect_word("OVERFLOW")?;
  if parser.eat_word("ERROR") {
    return Ok(());
  }
  parser.expect_word("TRUNCATE")?;
  if parser.peek().kind == TokenKind::Str {
    let _fill = parser.string()?;
  }
  if parser.eat_word("WITHOUT") || parser.eat_word("WITH") {
    parser.expect_word("COUNT")?;
  }
  Ok(())
}

/// Parses an optional `OVER (...)` window specification.
fn parse_over(parser: &mut Parser<'_>) -> IrResult<Option<Box<WindowSpec>>> {
  if !parser.eat_word("OVER") {
    return Ok(None);
  }
  parser.expect_symbol("(")?;
  let mut spec = WindowSpec::default();
  if parser.eat_word("PARTITION") {
    parser.expect_word("BY")?;
    spec.partition_by_li = parse_expr_li(parser)?;
  }
  if parser.eat_word("ORDER") {
    parser.expect_word("BY")?;
    spec.order_by_li = parse_order_li(parser)?;
  }
  parse_window_frame(parser, &mut spec)?;
  parser.expect_symbol(")")?;
  Ok(Some(Box::new(spec)))
}

/// Parses an optional `ROWS|RANGE|GROUPS` frame and its exclusion.
fn parse_window_frame(parser: &mut Parser<'_>, spec: &mut WindowSpec) -> IrResult<()> {
  spec.unit = if parser.eat_word("ROWS") {
    FrameUnit::Rows
  } else if parser.eat_word("RANGE") {
    FrameUnit::Range
  } else if parser.eat_word("GROUPS") {
    FrameUnit::Groups
  } else {
    return Ok(());
  };
  if parser.eat_word("BETWEEN") {
    spec.start = Some(parse_frame_bound(parser)?);
    parser.expect_word("AND")?;
    spec.end = Some(parse_frame_bound(parser)?);
  } else {
    spec.start = Some(parse_frame_bound(parser)?);
  }
  spec.exclusion = if parser.eat_word("EXCLUDE") {
    if parser.eat_word("CURRENT") {
      parser.expect_word("ROW")?;
      FrameExclusion::CurrentRow
    } else if parser.eat_word("GROUP") {
      FrameExclusion::Group
    } else if parser.eat_word("TIES") {
      FrameExclusion::Ties
    } else {
      parser.expect_word("NO")?;
      parser.expect_word("OTHERS")?;
      FrameExclusion::NoOthers
    }
  } else {
    FrameExclusion::NoOthers
  };
  Ok(())
}

/// Parses one window frame bound.
fn parse_frame_bound(parser: &mut Parser<'_>) -> IrResult<WindowFrameBound> {
  if parser.eat_word("UNBOUNDED") {
    return if parser.eat_word("PRECEDING") {
      Ok(WindowFrameBound::UnboundedPreceding)
    } else {
      parser.expect_word("FOLLOWING")?;
      Ok(WindowFrameBound::UnboundedFollowing)
    };
  }
  if parser.eat_word("CURRENT") {
    parser.expect_word("ROW")?;
    return Ok(WindowFrameBound::CurrentRow);
  }
  let expr = parse_expr(parser)?;
  if parser.eat_word("PRECEDING") {
    return Ok(WindowFrameBound::Preceding(Box::new(expr)));
  }
  parser.expect_word("FOLLOWING")?;
  Ok(WindowFrameBound::Following(Box::new(expr)))
}

/// Converts a numeric literal token into an IR literal.
fn number_expr(text: &str) -> IrResult<IrExpr> {
  if let Some(last) = text.as_bytes().last()
    && matches!(last, b'f' | b'F' | b'd' | b'D')
  {
    let body = &text[..text.len() - 1];
    return body
      .parse::<f64>()
      .map(IrExpr::Float)
      .map_err(|_| IrError::InvalidLiteral(text.to_owned()));
  }
  if text.contains('.') || text.contains('e') || text.contains('E') {
    return Ok(IrExpr::Numeric(text.to_owned().into()));
  }
  if let Ok(value) = text.parse::<i128>() {
    return Ok(IrExpr::Int(value));
  }
  match text.parse::<u128>() {
    Ok(value) => Ok(IrExpr::Uint(value)),
    Err(_) => Ok(IrExpr::Numeric(text.to_owned().into())),
  }
}
