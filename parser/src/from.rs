//! `FROM` items and ANSI join trees shared by queries and DML statements.
//!
//! Oracle legacy `(+)` predicates are not handled here: the `WHERE` parser
//! records them and [`crate::outer_join`] folds them into the join tree built
//! from this module.

use anydb_sql_ir::{FromItem, Ident, JoinCondition, JoinKind, Result as IrResult};

use crate::{
  lexer::TokenKind,
  outer_mark::{parse_expr_checked, parse_expr_li_checked},
  stmt::Parser,
};

/// Parses a comma-separated `FROM` list.
pub(crate) fn parse_from_li(parser: &mut Parser<'_>) -> IrResult<Vec<FromItem>> {
  let mut item_li = vec![parse_from_item(parser)?];
  while parser.eat_symbol(",") {
    item_li.push(parse_from_item(parser)?);
  }
  Ok(item_li)
}

/// Parses one table factor followed by explicit ANSI joins.
pub(crate) fn parse_from_item(parser: &mut Parser<'_>) -> IrResult<FromItem> {
  parser.enter()?;
  let out = parse_from_item_inner(parser);
  parser.leave();
  out
}

/// Join-tree body, run inside one depth level.
fn parse_from_item_inner(parser: &mut Parser<'_>) -> IrResult<FromItem> {
  let mut left = parse_primary(parser)?;
  while let Some((kind, natural)) = parse_join_head(parser)? {
    let right = parse_primary(parser)?;
    let condition = if natural {
      JoinCondition::Natural
    } else if parser.eat_word("ON") {
      JoinCondition::On(Box::new(parse_expr_checked(parser, "JOIN ON")?))
    } else if parser.eat_word("USING") {
      parser.expect_symbol("(")?;
      let mut column_li = vec![parser.ident()?];
      while parser.eat_symbol(",") {
        column_li.push(parser.ident()?);
      }
      parser.expect_symbol(")")?;
      JoinCondition::Using(column_li)
    } else {
      JoinCondition::None
    };
    left = FromItem::Join {
      kind,
      left: Box::new(left),
      right: Box::new(right),
      condition,
    };
  }
  Ok(left)
}

/// Parses a join keyword pair, if present.
fn parse_join_head(parser: &mut Parser<'_>) -> IrResult<Option<(JoinKind, bool)>> {
  if parser.eat_word("JOIN") {
    return Ok(Some((JoinKind::Inner, false)));
  }
  if parser.eat_word("INNER") {
    parser.expect_word("JOIN")?;
    return Ok(Some((JoinKind::Inner, false)));
  }
  if parser.eat_word("CROSS") {
    parser.expect_word("JOIN")?;
    return Ok(Some((JoinKind::Cross, false)));
  }
  if parser.eat_word("NATURAL") {
    let kind = if parser.eat_word("INNER") || parser.at_word("JOIN") {
      JoinKind::Inner
    } else {
      let kind = parse_outer_kind(parser)?;
      parser.eat_word("OUTER");
      kind
    };
    parser.expect_word("JOIN")?;
    return Ok(Some((kind, true)));
  }
  if parser.at_word("LEFT") || parser.at_word("RIGHT") || parser.at_word("FULL") {
    let kind = parse_outer_kind(parser)?;
    parser.eat_word("OUTER");
    parser.expect_word("JOIN")?;
    return Ok(Some((kind, false)));
  }
  Ok(None)
}

/// Parses `LEFT`, `RIGHT` or `FULL`.
fn parse_outer_kind(parser: &mut Parser<'_>) -> IrResult<JoinKind> {
  let kind = if parser.eat_word("LEFT") {
    JoinKind::Left
  } else if parser.eat_word("RIGHT") {
    JoinKind::Right
  } else if parser.eat_word("FULL") {
    JoinKind::Full
  } else {
    return parser.error("expected LEFT, RIGHT or FULL");
  };
  Ok(kind)
}

/// Parses one table factor without joins.
fn parse_primary(parser: &mut Parser<'_>) -> IrResult<FromItem> {
  if parser.eat_symbol("(") {
    if parser.at_word("SELECT") || parser.at_word("WITH") {
      let query = parser.parse_query()?;
      parser.expect_symbol(")")?;
      let alias = parse_alias(parser)?;
      return Ok(FromItem::Subquery {
        query: Box::new(query),
        alias,
      });
    }
    let item_li = parse_from_li(parser)?;
    parser.expect_symbol(")")?;
    let mut item_li = item_li.into_iter();
    let Some(mut item) = item_li.next() else {
      return parser.error("expected table reference");
    };
    for right in item_li {
      item = FromItem::Join {
        kind: JoinKind::Cross,
        left: Box::new(item),
        right: Box::new(right),
        condition: JoinCondition::None,
      };
    }
    if let Some(alias) = parse_alias(parser)? {
      apply_alias(&mut item, alias);
    }
    return Ok(item);
  }
  let name = parser.object_name()?;
  if parser.at_symbol("(") {
    parser.advance();
    let arg_li = if parser.at_symbol(")") {
      Vec::new()
    } else {
      parse_expr_li_checked(parser, "table function")?
    };
    parser.expect_symbol(")")?;
    let alias = parse_alias(parser)?;
    return Ok(FromItem::FuncCall {
      name,
      arg_li,
      alias,
    });
  }
  let alias = parse_alias(parser)?;
  Ok(FromItem::Table { name, alias })
}

/// Attaches an alias to a derived or parenthesised item.
fn apply_alias(item: &mut FromItem, alias: Ident) {
  match item {
    FromItem::Table { alias: slot, .. }
    | FromItem::Subquery { alias: slot, .. }
    | FromItem::FuncCall { alias: slot, .. } => *slot = Some(alias),
    FromItem::Join { .. } => {}
  }
}

/// Parses an optional table alias.
fn parse_alias(parser: &mut Parser<'_>) -> IrResult<Option<Ident>> {
  if parser.eat_word("AS") {
    return Ok(Some(parser.ident()?));
  }
  let token = parser.peek();
  if !alias_allowed(token.kind, token.text) {
    return Ok(None);
  }
  Ok(Some(parser.ident()?))
}

/// Whether a token may be a bare alias.
fn alias_allowed(kind: TokenKind, text: &str) -> bool {
  match kind {
    TokenKind::Quoted => true,
    TokenKind::Word => !is_clause_word(text),
    _ => false,
  }
}

/// Whether a bare word starts or separates a clause.
fn is_clause_word(word: &str) -> bool {
  matches!(
    word.to_ascii_uppercase().as_str(),
    "WHERE"
      | "START"
      | "CONNECT"
      | "GROUP"
      | "HAVING"
      | "ORDER"
      | "MINUS"
      | "UNION"
      | "INTERSECT"
      | "EXCEPT"
      | "FETCH"
      | "OFFSET"
      | "FOR"
      | "ON"
      | "USING"
      | "JOIN"
      | "INNER"
      | "LEFT"
      | "RIGHT"
      | "FULL"
      | "CROSS"
      | "NATURAL"
      | "SET"
      | "VALUES"
      | "RETURNING"
      | "WHEN"
      | "THEN"
      | "PARTITION"
      | "SAMPLE"
      | "PIVOT"
      | "UNPIVOT"
      | "MODEL"
      | "LOG"
      | "ONLY"
      | "WITH"
  )
}
