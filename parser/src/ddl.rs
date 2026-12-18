//! Oracle DDL lowering for the statement families the shared IR models.
//!
//! `CREATE SEQUENCE`, `CREATE TABLE`, `CREATE INDEX`, `CREATE VIEW`,
//! `CREATE USER`, `ALTER TABLE`, `DROP`, `TRUNCATE`, `GRANT`, `REVOKE`,
//! `COMMENT ON`, `CREATE SYNONYM` and the session `SET` forms all lower onto
//! the shared typed nodes. Oracle physical attributes have no IR node, so they
//! are reported as unsupported instead of being read and dropped.

use anydb_sql_ir::{
  CommentStmt, CommentTarget, DdlAction, Error as IrError, IndexDef, IrStmt, ObjectName,
  Result as IrResult, SequenceDef, SynonymStmt, ViewDef,
};

use crate::{
  admin,
  stmt::Parser,
  table::{
    ddl, parse_alter_table, parse_create_table, parse_ident_li, parse_index_column_li,
    reject_physical,
  },
};

/// Parses one DDL statement and returns every IR statement it produces.
pub(crate) fn parse_ddl(parser: &mut Parser<'_>) -> IrResult<Vec<IrStmt>> {
  if parser.at_word("SET") {
    return Ok(vec![admin::parse_set(parser)?]);
  }
  if parser.eat_word("CREATE") {
    return parse_create(parser);
  }
  if parser.eat_word("ALTER") {
    return parse_alter(parser);
  }
  if parser.eat_word("DROP") {
    return parse_drop(parser);
  }
  if parser.eat_word("TRUNCATE") {
    return parse_truncate(parser);
  }
  if parser.eat_word("GRANT") {
    return Ok(vec![admin::parse_grant(parser, false)?]);
  }
  if parser.eat_word("REVOKE") {
    return Ok(vec![admin::parse_grant(parser, true)?]);
  }
  if parser.eat_word("COMMENT") {
    return Ok(vec![parse_comment(parser)?]);
  }
  parser.error("expected DDL statement")
}

/// Parses a `CREATE` statement.
fn parse_create(parser: &mut Parser<'_>) -> IrResult<Vec<IrStmt>> {
  let or_replace = if parser.eat_word("OR") {
    parser.expect_word("REPLACE")?;
    true
  } else {
    false
  };
  let public = parser.eat_word("PUBLIC");
  let unique = parser.eat_word("UNIQUE");
  let temporary = if parser.eat_word("GLOBAL") {
    parser.expect_word("TEMPORARY")?;
    true
  } else {
    parser.eat_word("TEMPORARY")
  };
  if parser.eat_word("TABLE") {
    if or_replace || public || unique {
      return parser.error("invalid CREATE TABLE modifier");
    }
    let if_not_exists = parse_if_not_exists(parser)?;
    return parse_create_table(parser, temporary, if_not_exists);
  }
  if parser.eat_word("INDEX") {
    if or_replace || public || temporary {
      return parser.error("invalid CREATE INDEX modifier");
    }
    return Ok(vec![parse_create_index(parser, unique)?]);
  }
  if parser.eat_word("VIEW") {
    if public || unique || temporary {
      return parser.error("invalid CREATE VIEW modifier");
    }
    let if_not_exists = parse_if_not_exists(parser)?;
    return Ok(vec![parse_create_view(parser, or_replace, if_not_exists)?]);
  }
  if parser.eat_word("SEQUENCE") {
    if or_replace || public || unique || temporary {
      return parser.error("invalid sequence modifier");
    }
    let name = parser.object_name()?;
    let def = parse_sequence(parser)?;
    return Ok(vec![ddl(DdlAction::CreateSequence {
      name,
      def: Box::new(def),
      if_not_exists: false,
    })]);
  }
  if parser.eat_word("SYNONYM") {
    if unique || temporary {
      return parser.error("invalid synonym modifier");
    }
    let name = parser.object_name()?;
    parser.expect_word("FOR")?;
    let target = parser.object_name()?;
    return Ok(vec![IrStmt::Synonym(Box::new(SynonymStmt::Create {
      name,
      target,
      public,
      or_replace,
    }))]);
  }
  if parser.eat_word("USER") {
    if or_replace || public || unique || temporary {
      return parser.error("invalid CREATE USER modifier");
    }
    let if_not_exists = parse_if_not_exists(parser)?;
    return Ok(vec![admin::parse_create_user(parser, if_not_exists)?]);
  }
  Err(IrError::Unsupported("Oracle CREATE statement".into()))
}

/// Parses `CREATE [UNIQUE] INDEX name ON table (columns)`.
fn parse_create_index(parser: &mut Parser<'_>, unique: bool) -> IrResult<IrStmt> {
  let name = parser.ident()?;
  parser.expect_word("ON")?;
  let table = parser.object_name()?;
  let column_li = parse_index_column_li(parser)?;
  reject_physical(parser)?;
  if !parser.at_eof() {
    return Err(IrError::Unsupported("Oracle CREATE INDEX option".into()));
  }
  Ok(ddl(DdlAction::CreateIndex {
    def: Box::new(IndexDef {
      name: Some(name),
      table,
      column_li,
      unique,
      method: None,
    }),
    if_not_exists: false,
  }))
}

/// Parses `CREATE [OR REPLACE] VIEW name [(columns)] AS query`.
fn parse_create_view(
  parser: &mut Parser<'_>,
  or_replace: bool,
  if_not_exists: bool,
) -> IrResult<IrStmt> {
  if parser.eat_word("NO") {
    parser.expect_word("FORCE")?;
  } else {
    parser.eat_word("FORCE");
  }
  let name = parser.object_name()?;
  let column_li = if parser.at_symbol("(") {
    parse_ident_li(parser)?
  } else {
    Vec::new()
  };
  parser.expect_word("AS")?;
  let query = parser.parse_query()?;
  if parser.eat_word("WITH") {
    if parser.eat_word("CHECK") {
      parser.expect_word("OPTION")?;
    } else {
      parser.expect_word("READ")?;
      parser.expect_word("ONLY")?;
    }
  }
  Ok(ddl(DdlAction::CreateView {
    name,
    def: Box::new(ViewDef {
      query: Box::new(query),
      column_li,
      or_replace,
    }),
    if_not_exists,
  }))
}

/// Parses Oracle sequence options.
fn parse_sequence(parser: &mut Parser<'_>) -> IrResult<SequenceDef> {
  let mut def = SequenceDef::default();
  while !parser.at_eof() {
    if parser.eat_word("START") {
      parser.eat_word("WITH");
      def.start = parser.signed_integer()?;
    } else if parser.eat_word("INCREMENT") {
      parser.eat_word("BY");
      def.increment = parser.signed_integer()?;
    } else if parser.eat_word("MINVALUE") {
      def.min_value = Some(parser.signed_integer()?);
    } else if parser.eat_word("MAXVALUE") {
      def.max_value = Some(parser.signed_integer()?);
    } else if parser.eat_word("NOMINVALUE") {
      def.min_value = None;
    } else if parser.eat_word("NOMAXVALUE") {
      def.max_value = None;
    } else if parser.eat_word("CYCLE") {
      def.cycle = true;
    } else if parser.eat_word("NOCYCLE") {
      def.cycle = false;
    } else if parser.eat_word("CACHE") {
      let _ = parser.signed_integer()?;
    } else if parser.eat_word("NOCACHE") {
      // Cache sizing is session tuning the shared IR does not carry.
    } else if parser.eat_word("ORDER") || parser.eat_word("NOORDER") {
      // Sequence ordering has no shared IR option.
    } else {
      return parser.error("unexpected sequence option");
    }
  }
  Ok(def)
}

/// Parses `COMMENT ON TABLE|COLUMN|VIEW|INDEX|SCHEMA|SEQUENCE ... IS ...`.
fn parse_comment(parser: &mut Parser<'_>) -> IrResult<IrStmt> {
  parser.expect_word("ON")?;
  let target = if parser.eat_word("TABLE") {
    CommentTarget::Table(parser.object_name()?)
  } else if parser.eat_word("COLUMN") {
    let mut part_li = parser.object_name()?.part_li;
    let column = part_li.pop().ok_or_else(|| IrError::Syntax {
      offset: parser.peek().pos,
      message: "COMMENT ON COLUMN needs a column name".into(),
    })?;
    CommentTarget::Column {
      table: ObjectName::new(part_li),
      column,
    }
  } else if parser.eat_word("VIEW") {
    CommentTarget::View(parser.object_name()?)
  } else if parser.eat_word("INDEX") {
    CommentTarget::Index(parser.object_name()?)
  } else if parser.eat_word("SCHEMA") {
    CommentTarget::Schema(parser.object_name()?)
  } else if parser.eat_word("SEQUENCE") {
    CommentTarget::Sequence(parser.object_name()?)
  } else {
    return parser.error("expected COMMENT ON object class");
  };
  parser.expect_word("IS")?;
  let text = if parser.eat_word("NULL") {
    None
  } else {
    Some(parser.string()?)
  };
  Ok(IrStmt::Comment(Box::new(CommentStmt { target, text })))
}

/// Parses `ALTER TABLE` and `ALTER SESSION`.
fn parse_alter(parser: &mut Parser<'_>) -> IrResult<Vec<IrStmt>> {
  if parser.at_word("SESSION") {
    return Ok(vec![admin::parse_alter_session(parser)?]);
  }
  if parser.eat_word("TABLE") {
    return Ok(vec![parse_alter_table(parser)?]);
  }
  Err(IrError::Unsupported("Oracle ALTER statement".into()))
}

/// Parses a `DROP` statement.
fn parse_drop(parser: &mut Parser<'_>) -> IrResult<Vec<IrStmt>> {
  if parser.at_word("PUBLIC") || parser.at_word("SYNONYM") {
    let public = parser.eat_word("PUBLIC");
    parser.expect_word("SYNONYM")?;
    let if_exists = parse_if_exists(parser)?;
    let name = parser.object_name()?;
    return Ok(vec![IrStmt::Synonym(Box::new(SynonymStmt::DropSynonym {
      name,
      public,
      if_exists,
    }))]);
  }
  if parser.eat_word("TABLE") {
    let if_exists = parse_if_exists(parser)?;
    let table_li = parse_object_li(parser)?;
    let cascade = parse_cascade_constraints(parser)?;
    parser.eat_word("PURGE");
    return Ok(vec![ddl(DdlAction::DropTable {
      table_li,
      if_exists,
      cascade,
    })]);
  }
  if parser.eat_word("INDEX") {
    let if_exists = parse_if_exists(parser)?;
    let index_li = parse_object_li(parser)?;
    return Ok(vec![ddl(DdlAction::DropIndex {
      index_li,
      if_exists,
      cascade: false,
    })]);
  }
  if parser.eat_word("VIEW") {
    let if_exists = parse_if_exists(parser)?;
    let view_li = parse_object_li(parser)?;
    let cascade = parse_cascade_constraints(parser)?;
    return Ok(vec![ddl(DdlAction::DropView {
      view_li,
      if_exists,
      cascade,
    })]);
  }
  if parser.eat_word("SEQUENCE") {
    let if_exists = parse_if_exists(parser)?;
    let sequence_li = parse_object_li(parser)?;
    return Ok(vec![ddl(DdlAction::DropSequence {
      sequence_li,
      if_exists,
      cascade: false,
    })]);
  }
  if parser.eat_word("USER") {
    let if_exists = parse_if_exists(parser)?;
    return Ok(vec![admin::parse_drop_user(parser, if_exists)?]);
  }
  Err(IrError::Unsupported("Oracle DROP statement".into()))
}

/// Parses `TRUNCATE [TABLE] name [PRESERVE MATERIALIZED VIEW LOG | PURGE ...]`.
fn parse_truncate(parser: &mut Parser<'_>) -> IrResult<Vec<IrStmt>> {
  parser.eat_word("TABLE");
  let table_li = parse_object_li(parser)?;
  if parser.eat_word("PRESERVE") {
    return Err(IrError::Unsupported(
      "Oracle TRUNCATE PRESERVE MATERIALIZED VIEW LOG".into(),
    ));
  }
  if parser.eat_word("PURGE") {
    while !parser.at_eof() {
      parser.advance();
    }
  }
  Ok(vec![ddl(DdlAction::Truncate {
    table_li,
    restart_identity: false,
  })])
}

/// Parses a comma-separated object name list.
fn parse_object_li(parser: &mut Parser<'_>) -> IrResult<Vec<ObjectName>> {
  let mut name_li = vec![parser.object_name()?];
  while parser.eat_symbol(",") {
    name_li.push(parser.object_name()?);
  }
  Ok(name_li)
}

/// Parses `CASCADE CONSTRAINTS`.
fn parse_cascade_constraints(parser: &mut Parser<'_>) -> IrResult<bool> {
  if !parser.eat_word("CASCADE") {
    return Ok(false);
  }
  parser.expect_word("CONSTRAINTS")?;
  Ok(true)
}

/// Parses `IF NOT EXISTS`.
fn parse_if_not_exists(parser: &mut Parser<'_>) -> IrResult<bool> {
  if !parser.eat_word("IF") {
    return Ok(false);
  }
  parser.expect_word("NOT")?;
  parser.expect_word("EXISTS")?;
  Ok(true)
}

/// Parses `IF EXISTS`.
fn parse_if_exists(parser: &mut Parser<'_>) -> IrResult<bool> {
  if !parser.eat_word("IF") {
    return Ok(false);
  }
  parser.expect_word("EXISTS")?;
  Ok(true)
}
