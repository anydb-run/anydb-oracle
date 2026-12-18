//! Object-level and caller-session descriptors.
//!
//! These types describe catalog objects that are not ordinary tables and the
//! authenticated caller that scopes each dictionary scan.

use std::collections::BTreeSet;

use anydb_base::{DatabaseId, OrgId, RoleId, SchemaId};
use anydb_catalog::{DatabaseMeta, MetaKind, MetaObject};
use anydb_usage::UsageCounter;

use super::model::DictColumn;

/// Sequence attributes exposed by `*_SEQUENCES`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DictSequence {
  /// Minimum value.
  pub min_value: i64,
  /// Maximum value.
  pub max_value: i64,
  /// Increment between values.
  pub increment_by: i64,
  /// Whether the sequence wraps around.
  pub cycle: bool,
  /// Cached value count.
  pub cache_size: i64,
  /// Next number to allocate.
  pub last_number: i64,
}

impl DictSequence {
  /// Builds one sequence descriptor.
  #[must_use]
  pub fn new(
    min_value: i64,
    max_value: i64,
    increment_by: i64,
    cache_size: i64,
    last_number: i64,
  ) -> Self {
    Self {
      min_value,
      max_value,
      increment_by,
      cycle: false,
      cache_size,
      last_number,
    }
  }

  /// Enables cycle behaviour.
  #[must_use]
  pub fn with_cycle(mut self) -> Self {
    self.cycle = true;
    self
  }
}

impl Default for DictSequence {
  fn default() -> Self {
    Self::new(1, i64::MAX, 1, 20, 1)
  }
}

/// Trigger attributes exposed by `*_TRIGGERS`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DictTrigger {
  /// Oracle `TRIGGER_TYPE` text.
  pub trigger_type: String,
  /// Oracle `TRIGGERING_EVENT` text.
  pub triggering_event: String,
  /// Owner of the base table.
  pub table_owner: Option<String>,
  /// Base table name.
  pub table_name: Option<String>,
  /// PL/SQL body.
  pub body: Option<String>,
  /// Oracle `STATUS` text.
  pub status: String,
  /// Whether the trigger fires once per statement.
  pub fire_once: bool,
}

impl Default for DictTrigger {
  fn default() -> Self {
    Self {
      trigger_type: "BEFORE EACH ROW".to_owned(),
      triggering_event: "INSERT OR UPDATE OR DELETE".to_owned(),
      table_owner: None,
      table_name: None,
      body: None,
      status: "ENABLED".to_owned(),
      fire_once: false,
    }
  }
}

/// One source line of a stored object.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DictSourceLine {
  /// One-based line number.
  pub line: u32,
  /// Source text without the trailing newline.
  pub text: String,
}

impl DictSourceLine {
  /// Builds one source line.
  #[must_use]
  pub fn new(line: u32, text: impl Into<String>) -> Self {
    Self {
      line,
      text: text.into(),
    }
  }
}

/// Object family synthesized into `*_OBJECTS`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DictObjectKind {
  /// Ordinary table.
  Table,
  /// View.
  View,
  /// Sequence.
  Sequence,
  /// Trigger.
  Trigger,
}

impl DictObjectKind {
  /// Maps a shared catalog object kind onto an Oracle object type.
  #[must_use]
  pub fn from_meta_kind(kind: MetaKind) -> Option<Self> {
    match kind {
      MetaKind::View => Some(Self::View),
      MetaKind::Sequence => Some(Self::Sequence),
      MetaKind::Trigger => Some(Self::Trigger),
      MetaKind::Enum
      | MetaKind::Policy
      | MetaKind::Publication
      | MetaKind::Subscription
      | MetaKind::Extension => None,
    }
  }

  /// Oracle `OBJECT_TYPE` spelling.
  #[must_use]
  pub fn name(self) -> &'static str {
    match self {
      Self::Table => "TABLE",
      Self::View => "VIEW",
      Self::Sequence => "SEQUENCE",
      Self::Trigger => "TRIGGER",
    }
  }
}

/// One object-level descriptor shared by views, sequences and triggers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DictObject {
  /// Org owning the object.
  pub org_id: OrgId,
  /// Database owning the object.
  pub db_id: DatabaseId,
  /// Schema owning the object.
  pub schema_id: SchemaId,
  /// Object identifier inside the schema.
  pub object_id: u64,
  /// Canonical uppercase object name.
  pub name: String,
  /// Object family.
  pub kind: DictObjectKind,
  /// Columns when the object exposes a row type (views).
  pub column_li: Vec<DictColumn>,
  /// Source lines in declaration order.
  pub source_li: Vec<DictSourceLine>,
  /// Object comment.
  pub comment: Option<String>,
  /// Sequence attributes when `kind` is [`DictObjectKind::Sequence`].
  pub sequence: Option<DictSequence>,
  /// Trigger attributes when `kind` is [`DictObjectKind::Trigger`].
  pub trigger: Option<DictTrigger>,
  /// Oracle `STATUS` text.
  pub status: &'static str,
}

impl DictObject {
  /// Builds one object descriptor.
  #[must_use]
  pub fn new(
    org_id: OrgId,
    db_id: DatabaseId,
    schema_id: SchemaId,
    object_id: u64,
    name: impl Into<String>,
    kind: DictObjectKind,
  ) -> Self {
    Self {
      org_id,
      db_id,
      schema_id,
      object_id,
      name: name.into(),
      kind,
      column_li: Vec::new(),
      source_li: Vec::new(),
      comment: None,
      sequence: None,
      trigger: None,
      status: "VALID",
    }
  }

  /// Appends one view column.
  #[must_use]
  pub fn with_column(mut self, column: DictColumn) -> Self {
    self.column_li.push(column);
    self
  }

  /// Appends one source line.
  #[must_use]
  pub fn with_source_line(mut self, line: u32, text: impl Into<String>) -> Self {
    self.source_li.push(DictSourceLine::new(line, text));
    self
  }

  /// Attaches an object comment.
  #[must_use]
  pub fn with_comment(mut self, comment: impl Into<String>) -> Self {
    self.comment = Some(comment.into());
    self
  }

  /// Attaches sequence attributes.
  #[must_use]
  pub fn with_sequence(mut self, sequence: DictSequence) -> Self {
    self.sequence = Some(sequence);
    self
  }

  /// Attaches trigger attributes.
  #[must_use]
  pub fn with_trigger(mut self, trigger: DictTrigger) -> Self {
    self.trigger = Some(trigger);
    self
  }

  /// Builds a descriptor from shared object-level metadata.
  ///
  /// Object kinds without an Oracle dictionary projection return `None`.
  #[must_use]
  pub fn from_meta(object: &MetaObject, kind: MetaKind) -> Option<Self> {
    let kind = DictObjectKind::from_meta_kind(kind)?;
    Some(Self::new(
      object.org_id,
      object.db_id,
      object.schema_id,
      object.object_id,
      object.name.to_string(),
      kind,
    ))
  }
}

/// One synonym descriptor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DictSynonym {
  /// Org owning the synonym.
  pub org_id: OrgId,
  /// Database owning the synonym.
  pub db_id: DatabaseId,
  /// Schema owning the synonym.
  pub schema_id: SchemaId,
  /// Object identifier used by `*_OBJECTS`.
  pub object_id: u64,
  /// Canonical uppercase synonym name.
  pub name: String,
  /// Owner of the referenced object.
  pub table_owner: String,
  /// Referenced object name.
  pub table_name: String,
  /// Optional database link.
  pub db_link: Option<String>,
}

impl DictSynonym {
  /// Builds one synonym descriptor.
  #[must_use]
  pub fn new(
    org_id: OrgId,
    db_id: DatabaseId,
    schema_id: SchemaId,
    name: impl Into<String>,
    table_owner: impl Into<String>,
    table_name: impl Into<String>,
  ) -> Self {
    Self {
      org_id,
      db_id,
      schema_id,
      object_id: 0,
      name: name.into(),
      table_owner: table_owner.into(),
      table_name: table_name.into(),
      db_link: None,
    }
  }

  /// Sets the object identifier exposed by `*_OBJECTS`.
  #[must_use]
  pub fn with_object_id(mut self, object_id: u64) -> Self {
    self.object_id = object_id;
    self
  }

  /// Attaches a database link.
  #[must_use]
  pub fn with_db_link(mut self, link: impl Into<String>) -> Self {
    self.db_link = Some(link.into());
    self
  }
}

/// One pluggable database descriptor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DictDatabase {
  /// Org owning the database.
  pub org_id: OrgId,
  /// Database identifier.
  pub db_id: DatabaseId,
  /// Canonical database name.
  pub name: String,
  /// Oracle `OPEN_MODE` text.
  pub open_mode: &'static str,
}

impl DictDatabase {
  /// Builds one database descriptor.
  #[must_use]
  pub fn new(org_id: OrgId, db_id: DatabaseId, name: impl Into<String>) -> Self {
    Self {
      org_id,
      db_id,
      name: name.into(),
      open_mode: "READ WRITE",
    }
  }

  /// Builds a descriptor from engine database metadata.
  #[must_use]
  pub fn from_meta(org_id: OrgId, meta: &DatabaseMeta) -> Self {
    Self::new(org_id, meta.db_id, meta.name.to_string())
  }
}

/// One metering row exposed by `DBA_ANYDB_USAGE`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DictUsage {
  /// Org owning the counters.
  pub org_id: OrgId,
  /// Database owning the counters.
  pub db_id: DatabaseId,
  /// Role or user that emitted the counters.
  pub role_id: RoleId,
  /// Accumulated counters.
  pub counter: UsageCounter,
}

impl DictUsage {
  /// Builds one metering row.
  #[must_use]
  pub fn new(org_id: OrgId, db_id: DatabaseId, role_id: RoleId, counter: UsageCounter) -> Self {
    Self {
      org_id,
      db_id,
      role_id,
      counter,
    }
  }
}

/// Authenticated caller of one dictionary scan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DictSession {
  /// Org of the caller.
  pub org_id: OrgId,
  /// Current pluggable database.
  pub db_id: DatabaseId,
  /// Caller schema, which is also the Oracle user.
  pub schema_id: SchemaId,
  /// Canonical uppercase user name.
  pub user_name: String,
  /// Whether the caller holds the DBA privilege.
  pub is_dba: bool,
  /// Schemas the caller may read through `ALL_*` views.
  pub accessible_schema_li: BTreeSet<SchemaId>,
}

impl DictSession {
  /// Builds one session identity without extra schema grants.
  #[must_use]
  pub fn new(
    org_id: OrgId,
    db_id: DatabaseId,
    schema_id: SchemaId,
    user_name: impl Into<String>,
  ) -> Self {
    let mut accessible_schema_li = BTreeSet::new();
    accessible_schema_li.insert(schema_id);
    Self {
      org_id,
      db_id,
      schema_id,
      user_name: user_name.into(),
      is_dba: false,
      accessible_schema_li,
    }
  }

  /// Grants the DBA privilege.
  #[must_use]
  pub fn with_dba(mut self) -> Self {
    self.is_dba = true;
    self
  }

  /// Grants read access to one additional schema.
  #[must_use]
  pub fn grant_schema(mut self, schema_id: SchemaId) -> Self {
    self.accessible_schema_li.insert(schema_id);
    self
  }

  /// Whether the caller may read objects owned by `schema_id`.
  #[must_use]
  pub fn can_access(&self, schema_id: SchemaId) -> bool {
    schema_id == self.schema_id || self.accessible_schema_li.contains(&schema_id)
  }
}
