//! Oracle data-dictionary classification and name resolution.
//!
//! Oracle exposes its dictionary through public synonyms such as `ALL_TABLES`
//! and `USER_TABLES`. Every relation is synthesized from live catalog state, so
//! this module only owns the compile-time classification and the canonical
//! uppercase name table used by the row synthesizer.

use anydb_base::SchemaId;
use anydb_catalog::MetaKind;
use anydb_sql_dialect::{
  SysViewProviderSpi, is_billing_view_id, is_org_scope_view_id, is_readonly_system_id,
};
use anydb_usage::{SYS_USAGE_ENGINE_DAILY, SYS_USAGE_ENGINE_HOURLY};

use crate::{Error, Result, dict::DUAL_NAME};

/// Synthetic identifier of the primary Oracle system schema.
pub const SYSTEM_SCHEMA_ID: u64 = 2;

/// Synthesized Oracle system schemas.
pub const SYSTEM_SCHEMA_LI: [&str; 2] = ["SYS", "SYSTEM"];

/// Canonical synthesized data-dictionary views exposed by this crate.
pub const SYSTEM_VIEW_LI: [&str; 56] = [
  "USER_TABLES",
  "ALL_TABLES",
  "DBA_TABLES",
  "USER_TAB_COLUMNS",
  "ALL_TAB_COLUMNS",
  "DBA_TAB_COLUMNS",
  "USER_TAB_COLS",
  "ALL_TAB_COLS",
  "DBA_TAB_COLS",
  "USER_TAB_COMMENTS",
  "ALL_TAB_COMMENTS",
  "DBA_TAB_COMMENTS",
  "USER_COL_COMMENTS",
  "ALL_COL_COMMENTS",
  "DBA_COL_COMMENTS",
  "USER_CONSTRAINTS",
  "ALL_CONSTRAINTS",
  "DBA_CONSTRAINTS",
  "USER_CONS_COLUMNS",
  "ALL_CONS_COLUMNS",
  "DBA_CONS_COLUMNS",
  "USER_INDEXES",
  "ALL_INDEXES",
  "DBA_INDEXES",
  "USER_IND_COLUMNS",
  "ALL_IND_COLUMNS",
  "DBA_IND_COLUMNS",
  "USER_VIEWS",
  "ALL_VIEWS",
  "DBA_VIEWS",
  "USER_SEQUENCES",
  "ALL_SEQUENCES",
  "DBA_SEQUENCES",
  "USER_SYNONYMS",
  "ALL_SYNONYMS",
  "DBA_SYNONYMS",
  "USER_OBJECTS",
  "ALL_OBJECTS",
  "DBA_OBJECTS",
  "USER_USERS",
  "ALL_USERS",
  "DBA_USERS",
  "USER_SOURCE",
  "ALL_SOURCE",
  "DBA_SOURCE",
  "USER_TRIGGERS",
  "ALL_TRIGGERS",
  "DBA_TRIGGERS",
  "NLS_DATABASE_PARAMETERS",
  "NLS_SESSION_PARAMETERS",
  "V$VERSION",
  "V$SESSION",
  "V$INSTANCE",
  "V$DATABASE",
  "V$LOGMNR_CONTENTS",
  "DBA_ANYDB_USAGE",
];

/// Synthesized Oracle system tables.
pub const SYSTEM_TABLE_LI: [&str; 1] = ["DUAL"];

/// Catalog object kind backing a synthesized Oracle view.
pub const SYSTEM_OBJECT_KIND: MetaKind = MetaKind::View;

/// Usage tables projected by the Oracle metering views.
pub const USAGE_TABLE_ID_LI: [i64; 2] = [SYS_USAGE_ENGINE_HOURLY, SYS_USAGE_ENGINE_DAILY];

/// Visibility family selected by the `USER_`, `ALL_` or `DBA_` prefix.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewFamily {
  /// Only objects owned by the caller schema.
  User,
  /// Objects the caller schema owns or was granted.
  All,
  /// Every object of the caller org; requires the DBA privilege.
  Dba,
}

/// Dictionary relation synthesized once per visibility family.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DictKind {
  /// `*_TABLES`.
  Table,
  /// `*_TAB_COLUMNS`.
  TabColumn,
  /// `*_TAB_COLS`, which also reports hidden and dropped columns.
  TabCol,
  /// `*_TAB_COMMENTS`.
  TabComment,
  /// `*_COL_COMMENTS`.
  ColComment,
  /// `*_CONSTRAINTS`.
  Constraint,
  /// `*_CONS_COLUMNS`.
  ConsColumn,
  /// `*_INDEXES`.
  Index,
  /// `*_IND_COLUMNS`.
  IndColumn,
  /// `*_VIEWS`.
  View,
  /// `*_SEQUENCES`.
  Sequence,
  /// `*_SYNONYMS`.
  Synonym,
  /// `*_OBJECTS`.
  Object,
  /// `*_USERS`.
  User,
  /// `*_SOURCE`.
  Source,
  /// `*_TRIGGERS`.
  Trigger,
}

/// Fixed relation whose meaning does not depend on a visibility prefix.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FixedKind {
  /// `NLS_DATABASE_PARAMETERS`.
  NlsDatabaseParameter,
  /// `NLS_SESSION_PARAMETERS`.
  NlsSessionParameter,
  /// `V$VERSION`.
  VVersion,
  /// `V$SESSION`.
  VSession,
  /// `V$INSTANCE`.
  VInstance,
  /// `V$DATABASE`.
  VDatabase,
  /// `V$LOGMNR_CONTENTS`.
  VLogmnrContents,
  /// `DBA_ANYDB_USAGE`.
  AnyDbUsage,
}

/// Resolved dictionary relation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResolvedView {
  /// A relation selected by a `USER_`/`ALL_`/`DBA_` prefix.
  Prefixed {
    /// Visibility family.
    family: ViewFamily,
    /// Relation kind.
    kind: DictKind,
  },
  /// A relation with a fixed name.
  Fixed(FixedKind),
}

/// Prefix and family pairs in resolution order.
const FAMILY_LI: [(&str, ViewFamily); 3] = [
  ("USER_", ViewFamily::User),
  ("ALL_", ViewFamily::All),
  ("DBA_", ViewFamily::Dba),
];

/// Base names shared by the three visibility families.
const BASE_LI: [(&str, DictKind); 16] = [
  ("TABLES", DictKind::Table),
  ("TAB_COLUMNS", DictKind::TabColumn),
  ("TAB_COLS", DictKind::TabCol),
  ("TAB_COMMENTS", DictKind::TabComment),
  ("COL_COMMENTS", DictKind::ColComment),
  ("CONSTRAINTS", DictKind::Constraint),
  ("CONS_COLUMNS", DictKind::ConsColumn),
  ("INDEXES", DictKind::Index),
  ("IND_COLUMNS", DictKind::IndColumn),
  ("VIEWS", DictKind::View),
  ("SEQUENCES", DictKind::Sequence),
  ("SYNONYMS", DictKind::Synonym),
  ("OBJECTS", DictKind::Object),
  ("USERS", DictKind::User),
  ("SOURCE", DictKind::Source),
  ("TRIGGERS", DictKind::Trigger),
];

/// Fixed names and their kinds.
const FIXED_LI: [(&str, FixedKind); 8] = [
  ("NLS_DATABASE_PARAMETERS", FixedKind::NlsDatabaseParameter),
  ("NLS_SESSION_PARAMETERS", FixedKind::NlsSessionParameter),
  ("V$VERSION", FixedKind::VVersion),
  ("V$SESSION", FixedKind::VSession),
  ("V$INSTANCE", FixedKind::VInstance),
  ("V$DATABASE", FixedKind::VDatabase),
  ("V$LOGMNR_CONTENTS", FixedKind::VLogmnrContents),
  ("DBA_ANYDB_USAGE", FixedKind::AnyDbUsage),
];

/// Zero-sized Oracle system-view provider.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct OracleSysView;

impl SysViewProviderSpi for OracleSysView {
  fn is_system_schema(schema: &str) -> bool {
    SYSTEM_SCHEMA_LI
      .iter()
      .any(|name| schema.eq_ignore_ascii_case(name))
  }

  fn implicit_system_schema() -> Option<&'static str> {
    None
  }

  fn system_schema_id() -> SchemaId {
    SchemaId::new(SYSTEM_SCHEMA_ID)
  }

  fn system_schema_name() -> &'static str {
    "SYS"
  }

  fn is_system_relation(schema: &str, name: &str) -> bool {
    Self::is_system_schema(schema) && (is_view_name(name) || is_system_table(name))
  }

  fn is_billing_view(view_id: u32) -> bool {
    is_billing_view_id(view_id)
  }

  fn is_org_scope_view(view_id: u32) -> bool {
    is_org_scope_view_id(view_id)
  }

  fn is_readonly_system_id(id: u32) -> bool {
    is_readonly_system_id(id)
  }

  fn is_typeof_fn(_name: &str) -> bool {
    false
  }
}

/// Whether `name` is one of the canonical synthesized dictionary views.
#[must_use]
pub fn is_view_name(name: &str) -> bool {
  SYSTEM_VIEW_LI
    .iter()
    .any(|view| name.eq_ignore_ascii_case(view))
}

/// Whether `name` is one of the synthesized system tables.
#[must_use]
pub fn is_system_table(name: &str) -> bool {
  SYSTEM_TABLE_LI
    .iter()
    .any(|table| name.eq_ignore_ascii_case(table))
}

/// Resolves a synthesized data-dictionary view name.
///
/// # Errors
///
/// Returns [`Error::UnknownView`] for names outside the canonical catalogue.
pub fn canonical_view(name: &str) -> Result<&'static str> {
  SYSTEM_VIEW_LI
    .iter()
    .copied()
    .find(|view| name.eq_ignore_ascii_case(view))
    .ok_or_else(|| Error::UnknownView(name.to_owned()))
}

/// Resolves one name into its visibility family and relation kind.
///
/// Fixed names are matched first so `DBA_ANYDB_USAGE` is never mistaken for a
/// `DBA_`-prefixed base relation.
///
/// # Errors
///
/// Returns [`Error::UnknownView`] for names outside the canonical catalogue.
pub fn resolve_view(name: &str) -> Result<ResolvedView> {
  for (fixed, kind) in FIXED_LI {
    if name.eq_ignore_ascii_case(fixed) {
      return Ok(ResolvedView::Fixed(kind));
    }
  }
  for (prefix, family) in FAMILY_LI {
    let Some(base) = strip_prefix_ci(name, prefix) else {
      continue;
    };
    for (base_name, kind) in BASE_LI {
      if base.eq_ignore_ascii_case(base_name) {
        return Ok(ResolvedView::Prefixed { family, kind });
      }
    }
  }
  Err(Error::UnknownView(name.to_owned()))
}

/// Strips an ASCII prefix case-insensitively without allocating.
fn strip_prefix_ci<'a>(name: &'a str, prefix: &str) -> Option<&'a str> {
  let len = prefix.len();
  let head = name.as_bytes().get(..len)?;
  if head.eq_ignore_ascii_case(prefix.as_bytes()) {
    name.get(len..)
  } else {
    None
  }
}

/// First identifier assigned to a synthesized Oracle dictionary relation.
pub const VIEW_ID_BEGIN: u32 = 0x4000;

/// First identifier assigned to a prefixed relation.
const PREFIXED_VIEW_ID_BEGIN: u32 = VIEW_ID_BEGIN + 0x100;

/// Identifier of the synthesized `DUAL` system table.
pub const DUAL_VIEW_ID: u32 = VIEW_ID_BEGIN + 0x200;

/// Identifier of one canonical dictionary view or `DUAL`.
///
/// Fixed relations occupy a small block, prefixed relations encode their kind
/// and visibility family, and `DUAL` has its own identifier. The layout matches
/// [`view_name_by_id`] and never overlaps the billing range.
#[must_use]
pub fn view_id(name: &str) -> Option<u32> {
  if name.eq_ignore_ascii_case("DUAL") {
    return Some(DUAL_VIEW_ID);
  }
  let resolved = resolve_view(name).ok()?;
  Some(match resolved {
    ResolvedView::Fixed(kind) => VIEW_ID_BEGIN + fixed_index(kind),
    ResolvedView::Prefixed { family, kind } => {
      PREFIXED_VIEW_ID_BEGIN + kind_index(kind) * 3 + family_index(family)
    }
  })
}

/// Canonical name of one synthesized relation identifier.
#[must_use]
pub fn view_name_by_id(id: u32) -> Option<&'static str> {
  if id == DUAL_VIEW_ID {
    return Some(DUAL_NAME);
  }
  if let Some(kind) = fixed_by_id(id) {
    return FIXED_LI
      .iter()
      .find(|(_, candidate)| *candidate == kind)
      .map(|(name, _)| *name);
  }
  let resolved = prefixed_by_id(id)?;
  SYSTEM_VIEW_LI
    .iter()
    .copied()
    .find(|name| resolve_view(name).ok() == Some(resolved))
}

/// Resolves one synthesized view identifier.
#[must_use]
pub fn resolve_view_id(id: u32) -> Option<ResolvedView> {
  fixed_by_id(id)
    .map(ResolvedView::Fixed)
    .or_else(|| prefixed_by_id(id))
}

/// Fixed kind at one identifier, if any.
fn fixed_by_id(id: u32) -> Option<FixedKind> {
  let index = usize::try_from(id.checked_sub(VIEW_ID_BEGIN)?).ok()?;
  FIXED_LI.get(index).map(|(_, kind)| *kind)
}

/// Prefixed relation at one identifier, if any.
fn prefixed_by_id(id: u32) -> Option<ResolvedView> {
  let offset = id.checked_sub(PREFIXED_VIEW_ID_BEGIN)?;
  let (kind, family) = (offset / 3, offset % 3);
  let kind = BASE_LI.get(usize::try_from(kind).ok()?)?.1;
  let family = FAMILY_LI.get(usize::try_from(family).ok()?)?.1;
  Some(ResolvedView::Prefixed { family, kind })
}

/// Position of one fixed kind in [`FIXED_LI`].
const fn fixed_index(kind: FixedKind) -> u32 {
  match kind {
    FixedKind::NlsDatabaseParameter => 0,
    FixedKind::NlsSessionParameter => 1,
    FixedKind::VVersion => 2,
    FixedKind::VSession => 3,
    FixedKind::VInstance => 4,
    FixedKind::VDatabase => 5,
    FixedKind::VLogmnrContents => 6,
    FixedKind::AnyDbUsage => 7,
  }
}

/// Position of one prefixed kind in [`BASE_LI`].
const fn kind_index(kind: DictKind) -> u32 {
  match kind {
    DictKind::Table => 0,
    DictKind::TabColumn => 1,
    DictKind::TabCol => 2,
    DictKind::TabComment => 3,
    DictKind::ColComment => 4,
    DictKind::Constraint => 5,
    DictKind::ConsColumn => 6,
    DictKind::Index => 7,
    DictKind::IndColumn => 8,
    DictKind::View => 9,
    DictKind::Sequence => 10,
    DictKind::Synonym => 11,
    DictKind::Object => 12,
    DictKind::User => 13,
    DictKind::Source => 14,
    DictKind::Trigger => 15,
  }
}

/// Position of one visibility family in [`FAMILY_LI`].
const fn family_index(family: ViewFamily) -> u32 {
  match family {
    ViewFamily::User => 0,
    ViewFamily::All => 1,
    ViewFamily::Dba => 2,
  }
}
