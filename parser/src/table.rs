//! Oracle `CREATE TABLE` and `ALTER TABLE` lowering.
//!
//! Physical storage clauses (`TABLESPACE`, `STORAGE`, `PCTFREE`, parallel
//! degree and friends) have no shared IR node, so the parser reports them as
//! unsupported instead of reading and discarding them.

use anydb_sql_ir::{
  AlterTableAction, ColumnDef, ConstraintKind, DdlAction, DdlStmt, Error, Ident, IndexColumn,
  IrStmt, NullOrder, ReferentialAction, Result as IrResult, SortDir, TableConstraint, TableDef,
};

use crate::{expr::parse_expr, lexer::TokenKind, sql_type::parse_type, stmt::Parser};

/// Words introducing an Oracle physical storage clause the shared IR does not
/// model.
const PHYSICAL_WORDS: &[&str] = &[
  "TABLESPACE",
  "STORAGE",
  "PCTFREE",
  "PCTUSED",
  "INITRANS",
  "MAXTRANS",
  "LOGGING",
  "NOLOGGING",
  "PARALLEL",
  "NOPARALLEL",
  "COMPRESS",
  "NOCOMPRESS",
  "SEGMENT",
  "ORGANIZATION",
  "CACHE",
  "NOCACHE",
  "MONITORING",
  "NOMONITORING",
];

/// Rejects a physical storage clause with an explicit unsupported diagnostic.
pub(crate) fn reject_physical(parser: &Parser<'_>) -> IrResult<()> {
  let token = parser.peek();
  if token.kind == TokenKind::Word
    && PHYSICAL_WORDS
      .iter()
      .any(|word| token.text.eq_ignore_ascii_case(word))
  {
    return Err(Error::Unsupported(
      format!(
        "Oracle physical attribute {}",
        token.text.to_ascii_uppercase()
      )
      .into(),
    ));
  }
  Ok(())
}

/// Parses `CREATE [GLOBAL TEMPORARY] TABLE [IF NOT EXISTS] name (...)`.
pub(crate) fn parse_create_table(
  parser: &mut Parser<'_>,
  temporary: bool,
  if_not_exists: bool,
) -> IrResult<Vec<IrStmt>> {
  let table = parser.object_name()?;
  if !parser.at_symbol("(") {
    return Err(Error::Unsupported(
      "Oracle CREATE TABLE without a column list".into(),
    ));
  }
  parser.expect_symbol("(")?;
  let mut column_li = Vec::new();
  let mut constraint_li = Vec::new();
  loop {
    if parser.at_symbol(")") {
      break;
    }
    if parser.at_eof() {
      return parser.error("unterminated table definition");
    }
    if is_table_constraint_start(parser) {
      constraint_li.push(parse_table_constraint(parser)?);
    } else {
      let (column, inline_li) = parse_column(parser)?;
      column_li.push(column);
      constraint_li.extend(inline_li);
    }
    if !parser.eat_symbol(",") {
      break;
    }
  }
  parser.expect_symbol(")")?;
  parse_table_option_li(parser)?;
  Ok(vec![ddl(DdlAction::CreateTable {
    table,
    def: Box::new(TableDef {
      column_li,
      constraint_li,
      temporary,
    }),
    if_not_exists,
  })])
}

/// Whether the next tokens begin a table-level constraint.
fn is_table_constraint_start(parser: &Parser<'_>) -> bool {
  parser.at_word("CONSTRAINT")
    || parser.at_word("PRIMARY")
    || parser.at_word("UNIQUE")
    || parser.at_word("FOREIGN")
    || parser.at_word("CHECK")
}

/// Parses the clause list after the closing `)` of a table definition.
fn parse_table_option_li(parser: &mut Parser<'_>) -> IrResult<()> {
  loop {
    if parser.at_eof() {
      return Ok(());
    }
    reject_physical(parser)?;
    if parser.eat_word("ENABLE") || parser.eat_word("DISABLE") {
      // Constraint validation state has no shared IR node.
      let _ = parser.eat_word("ROW");
      let _ = parser.eat_word("MOVEMENT");
      continue;
    }
    if parser.eat_word("AS") {
      return Err(Error::Unsupported("Oracle CREATE TABLE AS SELECT".into()));
    }
    return Err(Error::Unsupported(
      format!(
        "Oracle table option {}",
        parser.peek().text.to_ascii_uppercase()
      )
      .into(),
    ));
  }
}

/// Parses one column definition and the constraints it declares inline.
fn parse_column(parser: &mut Parser<'_>) -> IrResult<(ColumnDef, Vec<TableConstraint>)> {
  let name = parser.ident()?;
  let type_name = parse_type(parser)?;
  let mut def = ColumnDef {
    name: name.clone(),
    type_name,
    nullable: true,
    default: None,
    comment: None,
  };
  let mut constraint_li = Vec::new();
  let mut pending_name: Option<Ident> = None;
  loop {
    if parser.at_symbol(",") || parser.at_symbol(")") || parser.at_eof() {
      break;
    }
    reject_physical(parser)?;
    if parser.eat_word("CONSTRAINT") {
      pending_name = Some(parser.ident()?);
    } else if parser.eat_word("NOT") {
      parser.expect_word("NULL")?;
      def.nullable = false;
    } else if parser.eat_word("NULL") {
      def.nullable = true;
    } else if parser.eat_word("DEFAULT") {
      def.default = Some(parse_expr(parser)?);
    } else if parser.eat_word("PRIMARY") {
      parser.expect_word("KEY")?;
      def.nullable = false;
      constraint_li.push(TableConstraint {
        name: pending_name.take(),
        kind: ConstraintKind::PrimaryKey(vec![name.clone()]),
      });
    } else if parser.eat_word("UNIQUE") {
      constraint_li.push(TableConstraint {
        name: pending_name.take(),
        kind: ConstraintKind::Unique(vec![name.clone()]),
      });
    } else if parser.eat_word("CHECK") {
      parser.expect_symbol("(")?;
      let expr = parse_expr(parser)?;
      parser.expect_symbol(")")?;
      parser.eat_word("ENABLE");
      parser.eat_word("DISABLE");
      constraint_li.push(TableConstraint {
        name: pending_name.take(),
        kind: ConstraintKind::Check(expr),
      });
    } else if parser.eat_word("REFERENCES") {
      let mut constraint = parse_reference(parser, vec![name.clone()])?;
      constraint.name = pending_name.take();
      constraint_li.push(constraint);
    } else if parser.eat_word("GENERATED") {
      return Err(Error::Unsupported("Oracle identity column".into()));
    } else if parser.eat_word("ENABLE") || parser.eat_word("DISABLE") {
    } else {
      return parser.error("unexpected column attribute");
    }
  }
  Ok((def, constraint_li))
}

/// Parses one table-level constraint.
fn parse_table_constraint(parser: &mut Parser<'_>) -> IrResult<TableConstraint> {
  let mut name = None;
  if parser.eat_word("CONSTRAINT") {
    name = Some(parser.ident()?);
  }
  if parser.eat_word("PRIMARY") {
    parser.expect_word("KEY")?;
    let column_li = parse_ident_li(parser)?;
    parser.eat_word("ENABLE");
    parser.eat_word("DISABLE");
    return Ok(TableConstraint {
      name,
      kind: ConstraintKind::PrimaryKey(column_li),
    });
  }
  if parser.eat_word("UNIQUE") {
    let column_li = parse_ident_li(parser)?;
    parser.eat_word("ENABLE");
    parser.eat_word("DISABLE");
    return Ok(TableConstraint {
      name,
      kind: ConstraintKind::Unique(column_li),
    });
  }
  if parser.eat_word("FOREIGN") {
    parser.expect_word("KEY")?;
    let column_li = parse_ident_li(parser)?;
    let mut constraint = parse_reference(parser, column_li)?;
    constraint.name = name;
    return Ok(constraint);
  }
  if parser.eat_word("CHECK") {
    parser.expect_symbol("(")?;
    let expr = parse_expr(parser)?;
    parser.expect_symbol(")")?;
    parser.eat_word("ENABLE");
    parser.eat_word("DISABLE");
    return Ok(TableConstraint {
      name,
      kind: ConstraintKind::Check(expr),
    });
  }
  parser.error("expected table constraint")
}

/// Parses `REFERENCES table [(columns)] [ON DELETE|UPDATE action]`.
fn parse_reference(parser: &mut Parser<'_>, column_li: Vec<Ident>) -> IrResult<TableConstraint> {
  let table = parser.object_name()?;
  let ref_column_li = if parser.at_symbol("(") {
    parse_ident_li(parser)?
  } else {
    Vec::new()
  };
  let mut on_delete = None;
  let mut on_update = None;
  while parser.eat_word("ON") {
    if parser.eat_word("DELETE") {
      on_delete = Some(parse_referential_action(parser)?);
    } else if parser.eat_word("UPDATE") {
      on_update = Some(parse_referential_action(parser)?);
    } else {
      return parser.error("expected DELETE or UPDATE");
    }
  }
  Ok(TableConstraint {
    name: None,
    kind: ConstraintKind::ForeignKey {
      column_li,
      table,
      ref_column_li,
      on_delete,
      on_update,
    },
  })
}

/// Parses one referential action.
fn parse_referential_action(parser: &mut Parser<'_>) -> IrResult<ReferentialAction> {
  if parser.eat_word("CASCADE") {
    return Ok(ReferentialAction::Cascade);
  }
  if parser.eat_word("SET") {
    if parser.eat_word("NULL") {
      return Ok(ReferentialAction::SetNull);
    }
    parser.expect_word("DEFAULT")?;
    return Ok(ReferentialAction::SetDefault);
  }
  if parser.eat_word("NO") {
    parser.expect_word("ACTION")?;
    return Ok(ReferentialAction::NoAction);
  }
  parser.error("expected referential action")
}

/// Parses a parenthesised identifier list.
pub(crate) fn parse_ident_li(parser: &mut Parser<'_>) -> IrResult<Vec<Ident>> {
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

/// Parses one index key with its optional direction and null order.
pub(crate) fn parse_index_column_li(parser: &mut Parser<'_>) -> IrResult<Vec<IndexColumn>> {
  parser.expect_symbol("(")?;
  let mut column_li = Vec::new();
  loop {
    let expr = parse_expr(parser)?;
    let direction = if parser.eat_word("DESC") {
      SortDir::Desc
    } else {
      parser.eat_word("ASC");
      SortDir::Asc
    };
    let null_order = if parser.eat_word("NULLS") {
      if parser.eat_word("FIRST") {
        NullOrder::First
      } else {
        parser.expect_word("LAST")?;
        NullOrder::Last
      }
    } else {
      NullOrder::Default
    };
    column_li.push(IndexColumn {
      expr,
      direction,
      null_order,
    });
    if !parser.eat_symbol(",") {
      break;
    }
  }
  parser.expect_symbol(")")?;
  Ok(column_li)
}

/// Parses `ALTER TABLE name <action> [, <action>]`.
pub(crate) fn parse_alter_table(parser: &mut Parser<'_>) -> IrResult<IrStmt> {
  let table = parser.object_name()?;
  let mut action_li = Vec::new();
  loop {
    action_li.extend(parse_alter_action(parser)?);
    if !parser.eat_symbol(",") {
      break;
    }
  }
  Ok(ddl(DdlAction::AlterTable { table, action_li }))
}

/// Parses one `ALTER TABLE` action.
fn parse_alter_action(parser: &mut Parser<'_>) -> IrResult<Vec<AlterTableAction>> {
  if parser.eat_word("ADD") {
    parser.eat_word("COLUMN");
    if parser.eat_symbol("(") {
      let mut action_li = Vec::new();
      loop {
        if parser.at_symbol(")") {
          parser.advance();
          break;
        }
        if is_table_constraint_start(parser) {
          action_li.push(AlterTableAction::AddConstraint(parse_table_constraint(
            parser,
          )?));
        } else {
          action_li.extend(add_column_action(parser)?);
        }
        if !parser.eat_symbol(",") {
          parser.expect_symbol(")")?;
          break;
        }
      }
      return Ok(action_li);
    }
    if is_table_constraint_start(parser) {
      return Ok(vec![AlterTableAction::AddConstraint(
        parse_table_constraint(parser)?,
      )]);
    }
    return add_column_action(parser);
  }
  if parser.eat_word("DROP") {
    if parser.eat_word("CONSTRAINT") {
      let name = parser.ident()?;
      parser.eat_word("CASCADE");
      return Ok(vec![AlterTableAction::DropConstraint {
        name,
        if_exists: false,
      }]);
    }
    if parser.eat_word("COLUMN") {
      let name = parser.ident()?;
      parser.eat_word("CASCADE");
      parser.expect_word("CONSTRAINTS")?;
      return Ok(vec![AlterTableAction::DropColumn {
        name,
        if_exists: false,
      }]);
    }
    return Err(Error::Unsupported("Oracle ALTER TABLE DROP form".into()));
  }
  if parser.eat_word("MODIFY") {
    parser.eat_word("COLUMN");
    if parser.at_symbol("(") {
      parser.advance();
      let mut action_li = Vec::new();
      loop {
        if parser.at_symbol(")") {
          parser.advance();
          break;
        }
        action_li.extend(modify_column_action(parser)?);
        if !parser.eat_symbol(",") {
          parser.expect_symbol(")")?;
          break;
        }
      }
      return Ok(action_li);
    }
    return modify_column_action(parser);
  }
  if parser.eat_word("RENAME") {
    if parser.eat_word("COLUMN") {
      let from = parser.ident()?;
      parser.expect_word("TO")?;
      let to = parser.ident()?;
      return Ok(vec![AlterTableAction::RenameColumn { from, to }]);
    }
    parser.expect_word("TO")?;
    let to = parser.object_name()?;
    return Ok(vec![AlterTableAction::RenameTable { to }]);
  }
  parser.error("unsupported ALTER TABLE action")
}

/// Parses one added column definition and its inline constraints.
fn add_column_action(parser: &mut Parser<'_>) -> IrResult<Vec<AlterTableAction>> {
  let (def, constraint_li) = parse_column(parser)?;
  let mut action_li = vec![AlterTableAction::AddColumn(Box::new(def))];
  action_li.extend(
    constraint_li
      .into_iter()
      .map(AlterTableAction::AddConstraint),
  );
  Ok(action_li)
}

/// Parses one `MODIFY` column definition.
fn modify_column_action(parser: &mut Parser<'_>) -> IrResult<Vec<AlterTableAction>> {
  let (def, constraint_li) = parse_column(parser)?;
  let mut action_li = vec![AlterTableAction::AlterColumnType {
    name: def.name.clone(),
    type_name: def.type_name,
  }];
  if def.nullable {
    action_li.push(AlterTableAction::DropNotNull {
      name: def.name.clone(),
    });
  } else {
    action_li.push(AlterTableAction::SetNotNull {
      name: def.name.clone(),
    });
  }
  if let Some(value) = def.default {
    action_li.push(AlterTableAction::SetDefault {
      name: def.name,
      value,
    });
  }
  action_li.extend(
    constraint_li
      .into_iter()
      .map(AlterTableAction::AddConstraint),
  );
  Ok(action_li)
}

/// Wraps one DDL action into a statement.
pub(crate) fn ddl(action: DdlAction) -> IrStmt {
  IrStmt::Ddl(Box::new(DdlStmt { action }))
}
