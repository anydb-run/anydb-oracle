//! Row synthesis for relational dictionary views.

use anydb_catalog::ConstraintKind;

use super::{
  ColRef, DUAL_NAME, DUAL_OWNER, DictCatalog, DictColumn, DictConstraint, DictIndex,
  DictObjectKind, DictRow, DictRowList, DictSession, DictTable, column, model::id_i64,
};
use crate::view::ViewFamily;

/// Whether `SYS.DUAL` is reachable through one visibility family.
///
/// `ALL_*` and `DBA_*` expose the PUBLIC-readable system table; `USER_*` only
/// lists objects owned by the caller and therefore omits it.
fn dual_visible(family: ViewFamily) -> bool {
  matches!(family, ViewFamily::All | ViewFamily::Dba)
}

/// One synthesized `SYS.DUAL` row for `*_TABLES`.
fn dual_table_row() -> DictRow {
  DictRow::new(ColRef::Name(column::TABLE_COL_LI))
    .text("OWNER", DUAL_OWNER)
    .text("TABLE_NAME", DUAL_NAME)
    .text("TABLESPACE_NAME", "SYSTEM")
    .text("STATUS", "VALID")
    .text("LOGGING", "YES")
    .text("DEGREE", "1")
    .text("CACHE", "N")
    .text("TABLE_LOCK", "ENABLED")
    .text("PARTITIONED", "NO")
    .text("TEMPORARY", "N")
    .text("SECONDARY", "N")
    .text("NESTED", "NO")
    .text("BUFFER_POOL", "DEFAULT")
    .text("FLASH_CACHE", "DEFAULT")
    .text("CELL_FLASH_CACHE", "DEFAULT")
    .text("ROW_MOVEMENT", "DISABLED")
    .text("GLOBAL_STATS", "NO")
    .text("USER_STATS", "NO")
    .text("SKIP_CORRUPT", "DISABLED")
    .text("MONITORING", "YES")
    .text("COMPRESSION", "DISABLED")
    .text("DROPPED", "NO")
    .text("READ_ONLY", "NO")
    .text("SEGMENT_CREATED", "YES")
    .text("RESULT_CACHE", "DEFAULT")
    .text("HAS_IDENTITY", "NO")
    .text("CONTAINER_DATA", "NO")
    .text("INMEMORY", "DISABLED")
    .text("DUPLICATED", "N")
    .text("SHARDED", "N")
    .text("EXTERNAL", "NO")
    .text("HYBRID", "NO")
    .text("CONTAINERS_DEFAULT", "NO")
    .text("CONTAINER_MAP", "NO")
    .text("EXTENDABLE_COLUMN", "NO")
    .text("HAS_SENSITIVE_COLUMN", "NO")
    .text("ADMITTANCE", "NO")
}

/// Synthesizes `*_TABLES`.
pub(crate) fn table_row_li(
  cat: &DictCatalog,
  family: ViewFamily,
  session: &DictSession,
) -> DictRowList {
  let mut row_li: DictRowList = cat
    .table_li
    .iter()
    .filter(|table| cat.table_visible(table, family, session))
    .map(|table| {
      let owner = cat.owner_name(session.org_id, session.db_id, table.schema_id);
      DictRow::new(ColRef::Name(column::TABLE_COL_LI))
        .text("OWNER", owner)
        .text("TABLE_NAME", table.name.as_str())
        .text("TABLESPACE_NAME", table.tablespace.as_str())
        .text("STATUS", "VALID")
        .text("LOGGING", "YES")
        .text(
          "DEGREE",
          if table.parallel_degree == 1 {
            "1"
          } else {
            "DEFAULT"
          },
        )
        .text("CACHE", "N")
        .text("TABLE_LOCK", "ENABLED")
        .text("PARTITIONED", "NO")
        .text("TEMPORARY", if table.temporary { "Y" } else { "N" })
        .text("SECONDARY", "N")
        .text("NESTED", "NO")
        .text("BUFFER_POOL", "DEFAULT")
        .text("FLASH_CACHE", "DEFAULT")
        .text("CELL_FLASH_CACHE", "DEFAULT")
        .text("ROW_MOVEMENT", "DISABLED")
        .text("GLOBAL_STATS", "NO")
        .text("USER_STATS", "NO")
        .text("SKIP_CORRUPT", "DISABLED")
        .text("MONITORING", "YES")
        .text(
          "COMPRESSION",
          if table.compress {
            "ENABLED"
          } else {
            "DISABLED"
          },
        )
        .text("DROPPED", "NO")
        .text("READ_ONLY", "NO")
        .text("SEGMENT_CREATED", "YES")
        .text("RESULT_CACHE", "DEFAULT")
        .text("HAS_IDENTITY", "NO")
        .text("CONTAINER_DATA", "NO")
        .text("INMEMORY", "DISABLED")
        .text("DUPLICATED", "N")
        .text("SHARDED", "N")
        .text("EXTERNAL", "NO")
        .text("HYBRID", "NO")
        .text("CONTAINERS_DEFAULT", "NO")
        .text("CONTAINER_MAP", "NO")
        .text("EXTENDABLE_COLUMN", "NO")
        .text("HAS_SENSITIVE_COLUMN", "NO")
        .text("ADMITTANCE", "NO")
    })
    .collect();
  if dual_visible(family) {
    row_li.push(dual_table_row());
  }
  row_li
}

/// One `*_TAB_COLUMNS` row.
fn tab_column_row<'a>(
  owner: &'a str,
  table_name: &'a str,
  col: &'a DictColumn,
  con_id: i64,
  hidden: bool,
) -> DictRow {
  let default_length = col
    .default_text
    .as_deref()
    .map(|text| i64::try_from(text.len()).unwrap_or(i64::MAX));
  DictRow::new(ColRef::Name(column::TAB_COLUMN_COL_LI))
    .text("OWNER", owner)
    .text("TABLE_NAME", table_name)
    .text("COLUMN_NAME", col.name.as_str())
    .text("DATA_TYPE", col.oracle_type_name())
    .int("DATA_LENGTH", col.data_length())
    .int_opt("DATA_PRECISION", col.precision().map(i64::from))
    .int_opt("DATA_SCALE", col.scale().map(i64::from))
    .text("NULLABLE", if col.not_null { "N" } else { "Y" })
    .int_opt("COLUMN_ID", (!hidden).then(|| i64::from(col.col_id.get())))
    .int_opt("DEFAULT_LENGTH", default_length)
    .text_opt("DATA_DEFAULT", col.default_text.as_deref())
    .int("CHAR_LENGTH", col.char_length())
    .text_opt("CHAR_USED", (col.char_length() > 0).then_some("B"))
    .text("HIDDEN_COLUMN", if hidden { "YES" } else { "NO" })
    .text("VIRTUAL_COLUMN", "NO")
    .owned(
      "QUALIFIED_COL_NAME",
      format!("{owner}.{table_name}.{}", col.name),
    )
    .text("INMEMORY", "DISABLED")
    .text("DEFAULT_ON_NULL", "NO")
    .text("IDENTITY_COLUMN", "NO")
    .int("ORIGIN_CON_ID", con_id)
}

/// Synthesizes `*_TAB_COLUMNS` across tables and views.
pub(crate) fn tab_column_row_li(
  cat: &DictCatalog,
  family: ViewFamily,
  session: &DictSession,
) -> DictRowList {
  let con_id = id_i64(session.db_id.get());
  let mut row_li = Vec::new();
  for table in cat
    .table_li
    .iter()
    .filter(|table| cat.table_visible(table, family, session))
  {
    let owner = cat.owner_name(session.org_id, session.db_id, table.schema_id);
    for col in table.column_li.iter().filter(|col| !col.dropped) {
      row_li.push(tab_column_row(
        owner,
        table.name.as_str(),
        col,
        con_id,
        false,
      ));
    }
  }
  for object in cat
    .object_li
    .iter()
    .filter(|object| object.kind == DictObjectKind::View)
    .filter(|object| cat.object_visible(object, family, session))
  {
    let owner = cat.owner_name(session.org_id, session.db_id, object.schema_id);
    for col in object.column_li.iter().filter(|col| !col.dropped) {
      row_li.push(tab_column_row(
        owner,
        object.name.as_str(),
        col,
        con_id,
        false,
      ));
    }
  }
  row_li
}

/// Synthesizes `*_TAB_COLS` across tables and views.
///
/// Unlike `*_TAB_COLUMNS`, this family retains dropped columns: they surface
/// as hidden columns with a `NULL` `COLUMN_ID`.
pub(crate) fn tab_col_row_li(
  cat: &DictCatalog,
  family: ViewFamily,
  session: &DictSession,
) -> DictRowList {
  let con_id = id_i64(session.db_id.get());
  let mut row_li = Vec::new();
  for table in cat
    .table_li
    .iter()
    .filter(|table| cat.table_visible(table, family, session))
  {
    let owner = cat.owner_name(session.org_id, session.db_id, table.schema_id);
    for col in &table.column_li {
      row_li.push(tab_column_row(
        owner,
        table.name.as_str(),
        col,
        con_id,
        col.dropped,
      ));
    }
  }
  for object in cat
    .object_li
    .iter()
    .filter(|object| object.kind == DictObjectKind::View)
    .filter(|object| cat.object_visible(object, family, session))
  {
    let owner = cat.owner_name(session.org_id, session.db_id, object.schema_id);
    for col in &object.column_li {
      row_li.push(tab_column_row(
        owner,
        object.name.as_str(),
        col,
        con_id,
        col.dropped,
      ));
    }
  }
  row_li
}

/// Synthesizes `*_TAB_COMMENTS` across tables and views.
pub(crate) fn tab_comment_row_li(
  cat: &DictCatalog,
  family: ViewFamily,
  session: &DictSession,
) -> DictRowList {
  let con_id = id_i64(session.db_id.get());
  let mut row_li = Vec::new();
  for table in cat
    .table_li
    .iter()
    .filter(|table| cat.table_visible(table, family, session))
  {
    let owner = cat.owner_name(session.org_id, session.db_id, table.schema_id);
    row_li.push(
      DictRow::new(ColRef::Name(column::TAB_COMMENT_COL_LI))
        .text("OWNER", owner)
        .text("TABLE_NAME", table.name.as_str())
        .text("TABLE_TYPE", "TABLE")
        .text_opt("COMMENTS", table.comment.as_deref())
        .int("ORIGIN_CON_ID", con_id),
    );
  }
  for object in cat
    .object_li
    .iter()
    .filter(|object| object.kind == DictObjectKind::View)
    .filter(|object| cat.object_visible(object, family, session))
  {
    let owner = cat.owner_name(session.org_id, session.db_id, object.schema_id);
    row_li.push(
      DictRow::new(ColRef::Name(column::TAB_COMMENT_COL_LI))
        .text("OWNER", owner)
        .text("TABLE_NAME", object.name.as_str())
        .text("TABLE_TYPE", "VIEW")
        .text_opt("COMMENTS", object.comment.as_deref())
        .int("ORIGIN_CON_ID", con_id),
    );
  }
  row_li
}

/// One `*_COL_COMMENTS` row.
fn col_comment_row<'a>(
  owner: &'a str,
  table_name: &'a str,
  col: &'a DictColumn,
  con_id: i64,
) -> DictRow {
  DictRow::new(ColRef::Name(column::COL_COMMENT_COL_LI))
    .text("OWNER", owner)
    .text("TABLE_NAME", table_name)
    .text("COLUMN_NAME", col.name.as_str())
    .text_opt("COMMENTS", col.comment.as_deref())
    .int("ORIGIN_CON_ID", con_id)
}

/// Synthesizes `*_COL_COMMENTS` across tables and views.
pub(crate) fn col_comment_row_li(
  cat: &DictCatalog,
  family: ViewFamily,
  session: &DictSession,
) -> DictRowList {
  let con_id = id_i64(session.db_id.get());
  let mut row_li = Vec::new();
  for table in cat
    .table_li
    .iter()
    .filter(|table| cat.table_visible(table, family, session))
  {
    let owner = cat.owner_name(session.org_id, session.db_id, table.schema_id);
    for col in table.column_li.iter().filter(|col| !col.dropped) {
      row_li.push(col_comment_row(owner, table.name.as_str(), col, con_id));
    }
  }
  for object in cat
    .object_li
    .iter()
    .filter(|object| object.kind == DictObjectKind::View)
    .filter(|object| cat.object_visible(object, family, session))
  {
    let owner = cat.owner_name(session.org_id, session.db_id, object.schema_id);
    for col in object.column_li.iter().filter(|col| !col.dropped) {
      row_li.push(col_comment_row(owner, object.name.as_str(), col, con_id));
    }
  }
  row_li
}

/// Oracle `GENERATED` spelling for a system-named or user-named constraint.
fn constraint_generated(constraint_name: &str) -> &'static str {
  if constraint_name.starts_with("SYS_C") {
    "GENERATED NAME"
  } else {
    "USER NAME"
  }
}

/// Backing index of one keyed constraint, when the table carries one.
fn constraint_index<'a>(
  table: &'a DictTable,
  constraint: &DictConstraint,
) -> Option<&'a DictIndex> {
  let keyed = matches!(
    constraint.kind,
    ConstraintKind::PrimaryKey | ConstraintKind::Unique
  );
  if !keyed {
    return None;
  }
  table
    .index_li
    .iter()
    .find(|index| index.name == constraint.name)
}

/// Synthesizes `*_CONSTRAINTS`.
pub(crate) fn constraint_row_li(
  cat: &DictCatalog,
  family: ViewFamily,
  session: &DictSession,
) -> DictRowList {
  let con_id = id_i64(session.db_id.get());
  let mut row_li = Vec::new();
  for table in cat
    .table_li
    .iter()
    .filter(|table| cat.table_visible(table, family, session))
  {
    let owner = cat.owner_name(session.org_id, session.db_id, table.schema_id);
    for constraint in &table.constraint_li {
      let index = constraint_index(table, constraint);
      row_li.push(
        DictRow::new(ColRef::Name(column::CONSTRAINT_COL_LI))
          .text("OWNER", owner)
          .text("CONSTRAINT_NAME", constraint.name.as_str())
          .text("CONSTRAINT_TYPE", constraint.oracle_type())
          .text("TABLE_NAME", table.name.as_str())
          .text_opt(
            "DELETE_RULE",
            (constraint.kind == ConstraintKind::ForeignKey).then_some("NO ACTION"),
          )
          .text("STATUS", "ENABLED")
          .text("DEFERRABLE", "NOT DEFERRABLE")
          .text("DEFERRED", "IMMEDIATE")
          .text("VALIDATED", "VALIDATED")
          .text("GENERATED", constraint_generated(constraint.name.as_str()))
          .text_opt("INDEX_OWNER", index.map(|_| owner))
          .text_opt("INDEX_NAME", index.map(|index| index.name.as_str()))
          .int("ORIGIN_CON_ID", con_id),
      );
    }
  }
  row_li
}

/// Synthesizes `*_CONS_COLUMNS`.
pub(crate) fn cons_column_row_li(
  cat: &DictCatalog,
  family: ViewFamily,
  session: &DictSession,
) -> DictRowList {
  let mut row_li = Vec::new();
  for table in cat
    .table_li
    .iter()
    .filter(|table| cat.table_visible(table, family, session))
  {
    push_cons_column_row(&mut row_li, cat, table, session);
  }
  row_li
}

/// Appends the constrained columns of one table.
fn push_cons_column_row<'a>(
  row_li: &mut DictRowList,
  cat: &'a DictCatalog,
  table: &'a DictTable,
  session: &DictSession,
) {
  let owner = cat.owner_name(session.org_id, session.db_id, table.schema_id);
  let con_id = id_i64(session.db_id.get());
  for constraint in &table.constraint_li {
    for (position, col_id) in constraint.col_id_li.iter().enumerate() {
      let Some(col) = table.column(*col_id) else {
        continue;
      };
      row_li.push(
        DictRow::new(ColRef::Name(column::CONS_COLUMN_COL_LI))
          .text("OWNER", owner)
          .text("CONSTRAINT_NAME", constraint.name.as_str())
          .text("TABLE_NAME", table.name.as_str())
          .text("COLUMN_NAME", col.name.as_str())
          .int("POSITION", i64::try_from(position + 1).unwrap_or(i64::MAX))
          .int("ORIGIN_CON_ID", con_id),
      );
    }
  }
}

/// Whether one index backs a keyed constraint of the same table.
fn constraint_backed_index(table: &DictTable, index: &DictIndex) -> bool {
  table.constraint_li.iter().any(|constraint| {
    matches!(
      constraint.kind,
      ConstraintKind::PrimaryKey | ConstraintKind::Unique
    ) && constraint.name == index.name
  })
}

/// Synthesizes `*_INDEXES`.
pub(crate) fn index_row_li(
  cat: &DictCatalog,
  family: ViewFamily,
  session: &DictSession,
) -> DictRowList {
  let mut row_li = Vec::new();
  for table in cat
    .table_li
    .iter()
    .filter(|table| cat.table_visible(table, family, session))
  {
    let owner = cat.owner_name(session.org_id, session.db_id, table.schema_id);
    for index in &table.index_li {
      row_li.push(
        DictRow::new(ColRef::Name(column::INDEX_COL_LI))
          .text("OWNER", owner)
          .text("INDEX_NAME", index.name.as_str())
          .text("INDEX_TYPE", "NORMAL")
          .text("TABLE_OWNER", owner)
          .text("TABLE_NAME", table.name.as_str())
          .text("TABLE_TYPE", "TABLE")
          .text(
            "UNIQUENESS",
            if index.unique { "UNIQUE" } else { "NONUNIQUE" },
          )
          .text(
            "COMPRESSION",
            if table.compress {
              "ENABLED"
            } else {
              "DISABLED"
            },
          )
          .text("TABLESPACE_NAME", table.tablespace.as_str())
          .text("LOGGING", "YES")
          .text("STATUS", "VALID")
          .text("PARTITIONED", "NO")
          .text("TEMPORARY", "N")
          .text("GENERATED", "N")
          .text("SECONDARY", "N")
          .text("BUFFER_POOL", "DEFAULT")
          .text("FLASH_CACHE", "DEFAULT")
          .text("CELL_FLASH_CACHE", "DEFAULT")
          .text("GLOBAL_STATS", "NO")
          .text("USER_STATS", "NO")
          .text("DROPPED", "NO")
          .text("VISIBILITY", "VISIBLE")
          .text("SEGMENT_CREATED", "YES")
          .text("ORPHANED_ENTRIES", "NO")
          .text("INDEXING", "YES")
          .text("AUTO", "N")
          .text(
            "CONSTRAINT_INDEX",
            if constraint_backed_index(table, index) {
              "YES"
            } else {
              "NO"
            },
          ),
      );
    }
  }
  row_li
}

/// Synthesizes `*_IND_COLUMNS`.
pub(crate) fn ind_column_row_li(
  cat: &DictCatalog,
  family: ViewFamily,
  session: &DictSession,
) -> DictRowList {
  let mut row_li = Vec::new();
  for table in cat
    .table_li
    .iter()
    .filter(|table| cat.table_visible(table, family, session))
  {
    let owner = cat.owner_name(session.org_id, session.db_id, table.schema_id);
    for index in &table.index_li {
      for (position, col_id) in index.col_id_li.iter().enumerate() {
        let Some(col) = table.column(*col_id) else {
          continue;
        };
        row_li.push(
          DictRow::new(ColRef::Name(column::IND_COLUMN_COL_LI))
            .text("INDEX_OWNER", owner)
            .text("INDEX_NAME", index.name.as_str())
            .text("TABLE_OWNER", owner)
            .text("TABLE_NAME", table.name.as_str())
            .text("COLUMN_NAME", col.name.as_str())
            .int(
              "COLUMN_POSITION",
              i64::try_from(position + 1).unwrap_or(i64::MAX),
            )
            .int("COLUMN_LENGTH", col.data_length())
            .int("CHAR_LENGTH", col.char_length())
            .text("DESCEND", "ASC"),
        );
      }
    }
  }
  row_li
}
