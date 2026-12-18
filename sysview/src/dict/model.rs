//! Relational catalog snapshots consumed by the dictionary synthesizer.
//!
//! Each descriptor mirrors only the facts a dictionary view exposes. The
//! `From` implementations bind engine metadata (`TableMeta`, `OrgRole`) to
//! those descriptors without copying a second per-org catalog: rows are
//! rendered on demand from the shared snapshot.

use anydb_base::{ColId, DatabaseId, OrgId, SchemaId, SqlType, TableId};
use anydb_catalog::{
  ColumnMeta, ConstraintKind, ConstraintMeta, IndexMeta, OracleTableExt, TableMeta,
};
use anydb_org::OrgRole;

/// Converts a wide identifier into the exact numeric width of a dictionary row.
#[inline]
#[must_use]
pub(crate) fn id_i64(value: u64) -> i64 {
  i64::try_from(value).unwrap_or(i64::MAX)
}

/// One Oracle user. In Oracle a user and its schema share one identity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DictUser {
  /// Org owning the user.
  pub org_id: OrgId,
  /// Database the user is confined to, or `None` for the whole org.
  pub db_id: Option<DatabaseId>,
  /// Schema identity of the user.
  pub schema_id: SchemaId,
  /// Canonical uppercase user name.
  pub name: String,
}

impl DictUser {
  /// Builds one user descriptor.
  #[must_use]
  pub fn new(
    org_id: OrgId,
    db_id: Option<DatabaseId>,
    schema_id: SchemaId,
    name: impl Into<String>,
  ) -> Self {
    Self {
      org_id,
      db_id,
      schema_id,
      name: name.into(),
    }
  }
}

impl From<&OrgRole> for DictUser {
  fn from(role: &OrgRole) -> Self {
    Self {
      org_id: role.org_id,
      db_id: role.allowed_db_id,
      schema_id: SchemaId::new(role.role_id.get()),
      name: role.name.to_string(),
    }
  }
}

/// One table column.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DictColumn {
  /// Column identifier inside the owning object.
  pub col_id: ColId,
  /// Canonical uppercase column name.
  pub name: String,
  /// Engine-neutral declared type.
  pub sql_type: SqlType,
  /// Declared type modifier, or `-1` when absent.
  pub typmod: i32,
  /// Whether the column rejects `NULL`.
  pub not_null: bool,
  /// Dropped columns keep their slot but are hidden from introspection.
  pub dropped: bool,
  /// Default expression text.
  pub default_text: Option<String>,
  /// Column comment.
  pub comment: Option<String>,
}

impl DictColumn {
  /// Builds one plain column descriptor.
  #[must_use]
  pub fn new(col_id: u32, name: impl Into<String>, sql_type: SqlType) -> Self {
    Self {
      col_id: ColId::new(col_id),
      name: name.into(),
      sql_type,
      typmod: -1,
      not_null: false,
      dropped: false,
      default_text: None,
      comment: None,
    }
  }

  /// Sets the declared type modifier.
  #[must_use]
  pub fn with_typmod(mut self, typmod: i32) -> Self {
    self.typmod = typmod;
    self
  }

  /// Marks the column as `NOT NULL`.
  #[must_use]
  pub fn with_not_null(mut self) -> Self {
    self.not_null = true;
    self
  }

  /// Attaches a default expression.
  #[must_use]
  pub fn with_default(mut self, text: impl Into<String>) -> Self {
    self.default_text = Some(text.into());
    self
  }

  /// Attaches a column comment.
  #[must_use]
  pub fn with_comment(mut self, comment: impl Into<String>) -> Self {
    self.comment = Some(comment.into());
    self
  }

  /// Oracle spelling of the declared type.
  #[must_use]
  pub fn oracle_type_name(&self) -> &'static str {
    match self.sql_type {
      SqlType::Bool => "NUMBER",
      SqlType::Int2 | SqlType::Int4 | SqlType::Int8 => "NUMBER",
      SqlType::Numeric => "NUMBER",
      SqlType::Float4 => "BINARY_FLOAT",
      SqlType::Float8 => "BINARY_DOUBLE",
      SqlType::Char | SqlType::Bpchar => "CHAR",
      SqlType::Varchar | SqlType::Text | SqlType::Name => "VARCHAR2",
      SqlType::Bytea => "BLOB",
      SqlType::Date => "DATE",
      SqlType::Time | SqlType::TimeTz => "DATE",
      SqlType::Timestamp => "TIMESTAMP",
      SqlType::TimestampTz => "TIMESTAMP WITH TIME ZONE",
      SqlType::Interval => "INTERVAL DAY TO SECOND",
      SqlType::Uuid => "RAW",
      SqlType::Json => "JSON",
      SqlType::Xml => "XMLTYPE",
      SqlType::Inet | SqlType::Cidr | SqlType::MacAddr | SqlType::MacAddr8 => "VARCHAR2",
      _ => "VARCHAR2",
    }
  }

  /// Oracle `DATA_LENGTH` in bytes.
  #[must_use]
  pub fn data_length(&self) -> i64 {
    match self.sql_type {
      SqlType::Bool
      | SqlType::Int2
      | SqlType::Int4
      | SqlType::Int8
      | SqlType::Numeric
      | SqlType::Oid => 22,
      SqlType::Float4 => 4,
      SqlType::Float8 => 8,
      SqlType::Char | SqlType::Bpchar | SqlType::Varchar | SqlType::Text | SqlType::Name => {
        self.char_length()
      }
      SqlType::Date | SqlType::Time | SqlType::TimeTz => 7,
      SqlType::Timestamp | SqlType::Interval => 11,
      SqlType::TimestampTz => 13,
      SqlType::Uuid => 16,
      _ => 4000,
    }
  }

  /// Oracle `CHAR_LENGTH`, or zero for non-character types.
  #[must_use]
  pub fn char_length(&self) -> i64 {
    match self.sql_type {
      SqlType::Char | SqlType::Bpchar | SqlType::Varchar | SqlType::Text | SqlType::Name => {
        if self.typmod > 4 {
          i64::from(self.typmod - 4)
        } else if self.typmod > 0 {
          i64::from(self.typmod)
        } else {
          4000
        }
      }
      _ => 0,
    }
  }

  /// Oracle `DATA_PRECISION`, or `None` for an unconstrained number.
  #[must_use]
  pub fn precision(&self) -> Option<i32> {
    match self.sql_type {
      SqlType::Bool => Some(1),
      SqlType::Int2 => Some(5),
      SqlType::Int4 => Some(10),
      SqlType::Int8 => Some(19),
      SqlType::Numeric => self.numeric_precision(),
      _ => None,
    }
  }

  /// Oracle `DATA_SCALE`, or `None` for an unconstrained number.
  #[must_use]
  pub fn scale(&self) -> Option<i32> {
    match self.sql_type {
      SqlType::Bool | SqlType::Int2 | SqlType::Int4 | SqlType::Int8 => Some(0),
      SqlType::Numeric => self.numeric_scale(),
      _ => None,
    }
  }

  /// Decodes PostgreSQL numeric precision from the type modifier.
  ///
  /// A modifier below four means the column is an unconstrained `NUMBER`, which
  /// Oracle reports as `NULL` precision rather than a default of 38.
  fn numeric_precision(&self) -> Option<i32> {
    (self.typmod >= 4)
      .then(|| ((self.typmod - 4) >> 16) & 0xffff)
      .map(|precision| precision.max(1))
  }

  /// Decodes PostgreSQL numeric scale from the type modifier.
  ///
  /// The low 16 bits hold a signed value, so a negative scale such as
  /// `NUMBER(5, -2)` decodes as `-2` instead of `65534`.
  fn numeric_scale(&self) -> Option<i32> {
    (self.typmod >= 4).then(|| {
      let raw = (self.typmod - 4) & 0xffff;
      i32::from((raw as u16) as i16)
    })
  }
}

impl From<&ColumnMeta> for DictColumn {
  fn from(col: &ColumnMeta) -> Self {
    Self {
      col_id: col.col_id,
      name: col.name.to_string(),
      sql_type: col.pg_type,
      typmod: col.typmod,
      not_null: col.not_null,
      dropped: col.dropped,
      default_text: None,
      comment: None,
    }
  }
}

/// One table constraint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DictConstraint {
  /// Canonical uppercase constraint name.
  pub name: String,
  /// Constraint family.
  pub kind: ConstraintKind,
  /// Constrained columns in declaration order.
  pub col_id_li: Vec<ColId>,
}

impl DictConstraint {
  /// Builds one constraint descriptor.
  #[must_use]
  pub fn new(name: impl Into<String>, kind: ConstraintKind) -> Self {
    Self {
      name: name.into(),
      kind,
      col_id_li: Vec::new(),
    }
  }

  /// Appends one constrained column.
  #[must_use]
  pub fn with_column(mut self, col_id: ColId) -> Self {
    self.col_id_li.push(col_id);
    self
  }

  /// Oracle `CONSTRAINT_TYPE` character.
  #[must_use]
  pub fn oracle_type(&self) -> &'static str {
    match self.kind {
      ConstraintKind::PrimaryKey => "P",
      ConstraintKind::Unique => "U",
      ConstraintKind::ForeignKey => "R",
      ConstraintKind::Check | ConstraintKind::NotNull => "C",
      ConstraintKind::Trigger | ConstraintKind::Exclusion => "C",
    }
  }
}

impl From<&ConstraintMeta> for DictConstraint {
  fn from(meta: &ConstraintMeta) -> Self {
    Self {
      name: meta.name.to_string(),
      kind: meta.kind,
      col_id_li: meta.col_li.clone(),
    }
  }
}

/// One secondary index.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DictIndex {
  /// Object identifier used by `*_OBJECTS`.
  pub index_id: u64,
  /// Canonical uppercase index name.
  pub name: String,
  /// Whether the index enforces uniqueness.
  pub unique: bool,
  /// Key columns in index order.
  pub col_id_li: Vec<ColId>,
}

impl DictIndex {
  /// Builds one index descriptor without an object identifier.
  #[must_use]
  pub fn new(name: impl Into<String>, unique: bool) -> Self {
    Self {
      index_id: 0,
      name: name.into(),
      unique,
      col_id_li: Vec::new(),
    }
  }

  /// Sets the object identifier exposed by `*_OBJECTS`.
  #[must_use]
  pub fn with_index_id(mut self, index_id: u64) -> Self {
    self.index_id = index_id;
    self
  }

  /// Appends one key column.
  #[must_use]
  pub fn with_column(mut self, col_id: ColId) -> Self {
    self.col_id_li.push(col_id);
    self
  }
}

impl From<&IndexMeta> for DictIndex {
  fn from(meta: &IndexMeta) -> Self {
    Self {
      index_id: meta.index_id.get(),
      name: meta.name.to_string(),
      unique: meta.unique,
      col_id_li: meta.key_col_li.clone(),
    }
  }
}

/// One table descriptor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DictTable {
  /// Org owning the table.
  pub org_id: OrgId,
  /// Database owning the table.
  pub db_id: DatabaseId,
  /// Schema owning the table.
  pub schema_id: SchemaId,
  /// Logical table identifier.
  pub table_id: TableId,
  /// Canonical uppercase table name.
  pub name: String,
  /// Columns in declaration order.
  pub column_li: Vec<DictColumn>,
  /// Constraints.
  pub constraint_li: Vec<DictConstraint>,
  /// Secondary indexes.
  pub index_li: Vec<DictIndex>,
  /// Whether the table is temporary.
  pub temporary: bool,
  /// Target tablespace.
  pub tablespace: String,
  /// Whether table compression is enabled.
  pub compress: bool,
  /// Requested parallel degree.
  pub parallel_degree: u16,
  /// Table comment.
  pub comment: Option<String>,
}

impl DictTable {
  /// Builds one table descriptor with Oracle defaults.
  #[must_use]
  pub fn new(
    org_id: OrgId,
    db_id: DatabaseId,
    schema_id: SchemaId,
    table_id: TableId,
    name: impl Into<String>,
  ) -> Self {
    Self {
      org_id,
      db_id,
      schema_id,
      table_id,
      name: name.into(),
      column_li: Vec::new(),
      constraint_li: Vec::new(),
      index_li: Vec::new(),
      temporary: false,
      tablespace: "USERS".to_owned(),
      compress: false,
      parallel_degree: 1,
      comment: None,
    }
  }

  /// Appends one column.
  #[must_use]
  pub fn with_column(mut self, column: DictColumn) -> Self {
    self.column_li.push(column);
    self
  }

  /// Appends one constraint.
  #[must_use]
  pub fn with_constraint(mut self, constraint: DictConstraint) -> Self {
    self.constraint_li.push(constraint);
    self
  }

  /// Appends one index.
  #[must_use]
  pub fn with_index(mut self, index: DictIndex) -> Self {
    self.index_li.push(index);
    self
  }

  /// Marks the table as temporary.
  #[must_use]
  pub fn with_temporary(mut self) -> Self {
    self.temporary = true;
    self
  }

  /// Selects the target tablespace.
  #[must_use]
  pub fn with_tablespace(mut self, tablespace: impl Into<String>) -> Self {
    self.tablespace = tablespace.into();
    self
  }

  /// Sets table compression.
  #[must_use]
  pub fn with_compress(mut self, compress: bool) -> Self {
    self.compress = compress;
    self
  }

  /// Sets the requested parallel degree.
  #[must_use]
  pub fn with_parallel_degree(mut self, degree: u16) -> Self {
    self.parallel_degree = degree;
    self
  }

  /// Attaches a table comment.
  #[must_use]
  pub fn with_comment(mut self, comment: impl Into<String>) -> Self {
    self.comment = Some(comment.into());
    self
  }

  /// Looks up one column by identifier.
  #[must_use]
  pub fn column(&self, col_id: ColId) -> Option<&DictColumn> {
    self.column_li.iter().find(|col| col.col_id == col_id)
  }

  /// Builds a descriptor from engine catalog metadata.
  #[must_use]
  pub fn from_meta(meta: &TableMeta) -> Self {
    Self {
      org_id: meta.org_id,
      db_id: meta.db_id,
      schema_id: meta.schema_id,
      table_id: meta.table_id,
      name: meta.name.to_string(),
      column_li: meta.column_li.iter().map(DictColumn::from).collect(),
      constraint_li: meta
        .constraint_li
        .iter()
        .map(DictConstraint::from)
        .collect(),
      index_li: meta.index_li.iter().map(DictIndex::from).collect(),
      temporary: meta.temporary,
      tablespace: "USERS".to_owned(),
      compress: false,
      parallel_degree: 1,
      comment: None,
    }
  }

  /// Builds a descriptor and applies the Oracle dialect trailer.
  #[must_use]
  pub fn from_meta_with_ext(meta: &TableMeta, ext: &OracleTableExt) -> Self {
    let mut table = Self::from_meta(meta);
    if !ext.tablespace.is_empty() {
      table.tablespace = ext.tablespace.to_string();
    }
    table.compress = ext.compress;
    table.parallel_degree = ext.parallel_degree;
    table
  }
}
