//! Oracle session, account and privilege statements.
//!
//! `SET` and `ALTER SESSION SET` share [`SetStmt`], `CREATE USER` / `DROP USER`
//! map onto the shared account actions and `GRANT` / `REVOKE` reuse
//! [`GrantScope`]. Oracle has no `user@host` account form, so every account
//! reference carries `host: None`.

use anydb_sql_ir::{
  DdlAction, DdlStmt, Error, GrantScope, IrStmt, ObjectName, Result as IrResult, SetScope, SetStmt,
  UserIdent, UserSpec, VarAssignment,
};

use crate::{expr::parse_expr, lexer::TokenKind, stmt::Parser};

/// Parses Oracle `ALTER SESSION SET name = value` after the `ALTER` keyword.
pub(crate) fn parse_alter_session(parser: &mut Parser<'_>) -> IrResult<IrStmt> {
  parser.expect_word("SESSION")?;
  if !parser.eat_word("SET") {
    return Err(Error::Unsupported("Oracle ALTER SESSION statement".into()));
  }
  parser.eat_word("SCOPE");
  let name = parser.object_name()?;
  parser.expect_symbol("=")?;
  let value = parse_expr(parser)?;
  Ok(IrStmt::Set(SetStmt::assign(
    SetScope::Session,
    vec![VarAssignment::new(name, value)],
  )))
}

/// Parses a session `SET name = value` statement.
pub(crate) fn parse_set(parser: &mut Parser<'_>) -> IrResult<IrStmt> {
  parser.expect_word("SET")?;
  let name = parser.object_name()?;
  parser.expect_symbol("=")?;
  let value = parse_expr(parser)?;
  Ok(IrStmt::Set(SetStmt::assign(
    SetScope::Session,
    vec![VarAssignment::new(name, value)],
  )))
}

/// Parses `GRANT ... ON ... TO ...` and `REVOKE ... ON ... FROM ...`.
pub(crate) fn parse_grant(parser: &mut Parser<'_>, revoke: bool) -> IrResult<IrStmt> {
  let priv_li = parse_priv_li(parser)?;
  parser.expect_word("ON")?;
  let scope = parse_grant_scope(parser)?;
  parser.expect_word(if revoke { "FROM" } else { "TO" })?;
  let user_li = parse_user_li(parser)?;
  let with_grant_option = !revoke && parse_grant_option(parser)?;
  let action = if revoke {
    DdlAction::Revoke {
      priv_li,
      scope,
      user_li,
    }
  } else {
    DdlAction::Grant {
      priv_li,
      scope,
      user_li,
      with_grant_option,
    }
  };
  Ok(IrStmt::Ddl(Box::new(DdlStmt { action })))
}

/// Parses a comma-separated privilege list.
fn parse_priv_li(parser: &mut Parser<'_>) -> IrResult<Vec<String>> {
  let mut priv_li = Vec::new();
  loop {
    let mut word_li = Vec::new();
    while !parser.at_word("ON") && !parser.at_symbol(",") && !parser.at_eof() {
      let token = parser.peek();
      if token.kind != TokenKind::Word {
        return parser.error("expected privilege name");
      }
      parser.advance();
      word_li.push(token.text.to_ascii_uppercase());
    }
    if word_li.is_empty() {
      return parser.error("expected privilege name");
    }
    priv_li.push(word_li.join(" "));
    if !parser.eat_symbol(",") {
      break;
    }
  }
  Ok(priv_li)
}

/// Parses the `ON` scope of a privilege statement.
fn parse_grant_scope(parser: &mut Parser<'_>) -> IrResult<GrantScope> {
  if parser.eat_symbol("*") {
    parser.expect_symbol(".")?;
    parser.expect_symbol("*")?;
    return Ok(GrantScope::Global);
  }
  let mut part_li = vec![parser.ident()?];
  while parser.at_symbol(".") {
    parser.advance();
    if parser.eat_symbol("*") {
      let schema = part_li.pop().ok_or_else(|| Error::Syntax {
        offset: parser.peek().pos,
        message: "privilege scope needs a schema name".into(),
      })?;
      return Ok(GrantScope::Database(schema));
    }
    part_li.push(parser.ident()?);
  }
  Ok(GrantScope::Table(ObjectName::new(part_li)))
}

/// Parses `WITH GRANT OPTION`.
fn parse_grant_option(parser: &mut Parser<'_>) -> IrResult<bool> {
  if !parser.eat_word("WITH") {
    return Ok(false);
  }
  parser.expect_word("GRANT")?;
  parser.expect_word("OPTION")?;
  Ok(true)
}

/// Parses a comma-separated account list.
fn parse_user_li(parser: &mut Parser<'_>) -> IrResult<Vec<UserIdent>> {
  let mut user_li = vec![UserIdent {
    user: parser.ident()?,
    host: None,
  }];
  while parser.eat_symbol(",") {
    user_li.push(UserIdent {
      user: parser.ident()?,
      host: None,
    });
  }
  Ok(user_li)
}

/// Parses `CREATE USER name IDENTIFIED BY password`.
pub(crate) fn parse_create_user(parser: &mut Parser<'_>, if_not_exists: bool) -> IrResult<IrStmt> {
  let user = parser.ident()?;
  let mut password = None;
  if parser.eat_word("IDENTIFIED") {
    parser.expect_word("BY")?;
    password = Some(match parser.peek().kind {
      TokenKind::Str | TokenKind::AltStr => parser.string()?,
      TokenKind::Word => {
        let token = parser.advance();
        token.text.to_owned()
      }
      _ => return parser.error("expected password"),
    });
  }
  if !parser.at_eof() {
    return Err(Error::Unsupported(
      format!(
        "Oracle CREATE USER option {}",
        parser.peek().text.to_ascii_uppercase()
      )
      .into(),
    ));
  }
  Ok(IrStmt::Ddl(Box::new(DdlStmt {
    action: DdlAction::CreateUser {
      if_not_exists,
      user_li: vec![UserSpec {
        user,
        host: None,
        password,
      }],
    },
  })))
}

/// Parses `DROP USER name`.
pub(crate) fn parse_drop_user(parser: &mut Parser<'_>, if_exists: bool) -> IrResult<IrStmt> {
  let user_li = parse_user_li(parser)?;
  parser.eat_word("CASCADE");
  Ok(IrStmt::Ddl(Box::new(DdlStmt {
    action: DdlAction::DropUser { if_exists, user_li },
  })))
}
