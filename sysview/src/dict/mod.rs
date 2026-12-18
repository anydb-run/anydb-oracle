//! On-demand Oracle data-dictionary synthesis.
//!
//! One shared snapshot describes every org and database. A scan renders
//! virtual rows on demand into fixed-order [`DictRow`] values and clamps them
//! to the caller's org, pluggable database and privileges, so no per-org
//! dictionary copy table exists and no per-row column map is built.

pub(crate) mod column;
mod fixed;
mod logmnr;
mod meta;
mod model;
mod obj;
mod rel;
mod row;
mod scan;

use anydb_base::{DatabaseId, OrgId, SchemaId, Tso};
pub use fixed::{ORACLE_BANNER, ORACLE_BANNER_FULL, ORACLE_VERSION};
pub use logmnr::DictLogmnrRow;
pub use meta::{
  DictDatabase, DictObject, DictObjectKind, DictSequence, DictSession, DictSourceLine, DictSynonym,
  DictTrigger, DictUsage,
};
pub use model::{DictColumn, DictConstraint, DictIndex, DictTable, DictUser};
pub(crate) use row::ColRef;
pub use row::{DictRow, DictRowList};
pub use scan::DictScan;

use crate::{
  Error, Result, view,
  view::{DictKind, FixedKind, ResolvedView, ViewFamily},
};

/// Owner of the synthesized `DUAL` system table.
pub(crate) const DUAL_OWNER: &str = "SYS";

/// Name of the synthesized one-row system table.
pub(crate) const DUAL_NAME: &str = "DUAL";

/// Object identifier of `DUAL` in `*_OBJECTS`.
pub(crate) const DUAL_OBJECT_ID: u64 = 1;

/// Shared catalog snapshot backing every synthesized dictionary view.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DictCatalog {
  user_li: Vec<DictUser>,
  table_li: Vec<DictTable>,
  object_li: Vec<DictObject>,
  synonym_li: Vec<DictSynonym>,
  database_li: Vec<DictDatabase>,
  usage_li: Vec<DictUsage>,
  current_scn: Option<Tso>,
  logmnr_li: Vec<DictLogmnrRow>,
}

impl DictCatalog {
  /// Creates an empty snapshot.
  #[inline]
  #[must_use]
  pub fn new() -> Self {
    Self::default()
  }

  /// Adds one user.
  pub fn push_user(&mut self, user: DictUser) {
    self.user_li.push(user);
  }

  /// Adds one table.
  pub fn push_table(&mut self, table: DictTable) {
    self.table_li.push(table);
  }

  /// Adds one object-level relation.
  pub fn push_object(&mut self, object: DictObject) {
    self.object_li.push(object);
  }

  /// Adds one synonym.
  pub fn push_synonym(&mut self, synonym: DictSynonym) {
    self.synonym_li.push(synonym);
  }

  /// Adds one database.
  pub fn push_database(&mut self, database: DictDatabase) {
    self.database_li.push(database);
  }

  /// Adds one metering row.
  pub fn push_usage(&mut self, usage: DictUsage) {
    self.usage_li.push(usage);
  }

  /// Advances the database SCN watermark.
  ///
  /// `scn` must be the committed Oracle SCN projected through the identity
  /// `SCN <-> TSO` mapping owned by the replication layer. This catalog never
  /// derives an SCN from a wall clock, and a stale watermark never moves the
  /// value backwards. Returns whether the watermark advanced.
  pub fn advance_current_scn(&mut self, scn: Tso) -> bool {
    if self.current_scn.is_some_and(|current: Tso| current >= scn) {
      return false;
    }
    self.current_scn = Some(scn);
    true
  }

  /// Latest committed SCN of the outbound replication stream, if attached.
  #[inline]
  #[must_use]
  pub const fn current_scn(&self) -> Option<Tso> {
    self.current_scn
  }

  /// Adds one decoded change row, keeping rows ordered by `(SCN, RS_ID)`.
  pub fn push_logmnr_row(&mut self, row: DictLogmnrRow) {
    let key = (row.scn, row.rs_id);
    let position = self
      .logmnr_li
      .partition_point(|existing| (existing.scn, existing.rs_id) <= key);
    self.logmnr_li.insert(position, row);
  }

  /// Whether the outbound replication stream produced any change row.
  #[inline]
  #[must_use]
  pub fn has_logmnr_rows(&self) -> bool {
    !self.logmnr_li.is_empty()
  }

  /// Looks up a canonical user name inside one org database.
  ///
  /// A schema identifier is only unique inside its owning org and database,
  /// so both are part of the lookup key. Matching on the schema alone would
  /// leak another org's user name.
  #[must_use]
  pub fn user_name(&self, org_id: OrgId, db_id: DatabaseId, schema_id: SchemaId) -> Option<&str> {
    self
      .user_li
      .iter()
      .find(|user| {
        user.org_id == org_id
          && user
            .db_id
            .is_none_or(|user_db_id: DatabaseId| user_db_id == db_id)
          && user.schema_id == schema_id
      })
      .map(|user| user.name.as_str())
  }

  /// Renders the rows of one dictionary view for the authenticated caller.
  ///
  /// # Errors
  ///
  /// Returns [`Error::UnknownView`] for an unknown name and
  /// [`Error::DbaRequired`] when a `DBA_*` view, `V$SESSION`, `V$DATABASE` or
  /// the metering view is read without the privilege.
  pub fn view_row_li(&self, name: &str, session: &DictSession) -> Result<DictRowList> {
    match view::resolve_view(name)? {
      ResolvedView::Prefixed { family, kind } => {
        if family == ViewFamily::Dba && !session.is_dba {
          return Err(Error::DbaRequired(name.to_owned()));
        }
        Ok(self.prefixed_row_li(kind, family, session))
      }
      ResolvedView::Fixed(kind) => {
        let privileged = matches!(
          kind,
          FixedKind::VSession
            | FixedKind::VDatabase
            | FixedKind::VLogmnrContents
            | FixedKind::AnyDbUsage
        );
        if privileged && !session.is_dba {
          return Err(Error::DbaRequired(name.to_owned()));
        }
        Ok(self.fixed_row_li(kind, session))
      }
    }
  }

  /// Dispatches one prefixed relation.
  fn prefixed_row_li(
    &self,
    kind: DictKind,
    family: ViewFamily,
    session: &DictSession,
  ) -> DictRowList {
    match kind {
      DictKind::Table => rel::table_row_li(self, family, session),
      DictKind::TabColumn => rel::tab_column_row_li(self, family, session),
      DictKind::TabCol => rel::tab_col_row_li(self, family, session),
      DictKind::TabComment => rel::tab_comment_row_li(self, family, session),
      DictKind::ColComment => rel::col_comment_row_li(self, family, session),
      DictKind::Constraint => rel::constraint_row_li(self, family, session),
      DictKind::ConsColumn => rel::cons_column_row_li(self, family, session),
      DictKind::Index => rel::index_row_li(self, family, session),
      DictKind::IndColumn => rel::ind_column_row_li(self, family, session),
      DictKind::View => obj::view_row_li(self, family, session),
      DictKind::Sequence => obj::sequence_row_li(self, family, session),
      DictKind::Synonym => obj::synonym_row_li(self, family, session),
      DictKind::Object => obj::object_row_li(self, family, session),
      DictKind::User => obj::user_row_li(self, family, session),
      DictKind::Source => obj::source_row_li(self, family, session),
      DictKind::Trigger => obj::trigger_row_li(self, family, session),
    }
  }

  /// Dispatches one fixed relation.
  fn fixed_row_li(&self, kind: FixedKind, session: &DictSession) -> DictRowList {
    match kind {
      FixedKind::NlsDatabaseParameter => fixed::nls_database_row_li(),
      FixedKind::NlsSessionParameter => fixed::nls_session_row_li(),
      FixedKind::VVersion => fixed::v_version_row_li(session),
      FixedKind::VSession => fixed::v_session_row_li(session),
      FixedKind::VInstance => fixed::v_instance_row_li(session),
      FixedKind::VDatabase => fixed::v_database_row_li(self, session),
      FixedKind::VLogmnrContents => fixed::v_logmnr_contents_row_li(self, session),
      FixedKind::AnyDbUsage => fixed::anydb_usage_row_li(self, session),
    }
  }

  /// Canonical owner name inside the caller's org database, or an empty
  /// string when the schema is unknown.
  #[must_use]
  pub(crate) fn owner_name(&self, org_id: OrgId, db_id: DatabaseId, schema_id: SchemaId) -> &str {
    self.user_name(org_id, db_id, schema_id).unwrap_or_default()
  }

  /// Whether one table passes the org, database and family filters.
  #[must_use]
  pub(crate) fn table_visible(
    &self,
    table: &DictTable,
    family: ViewFamily,
    session: &DictSession,
  ) -> bool {
    table.org_id == session.org_id
      && table.db_id == session.db_id
      && family_allows(family, session, table.schema_id)
  }

  /// Whether one object passes the org, database and family filters.
  #[must_use]
  pub(crate) fn object_visible(
    &self,
    object: &DictObject,
    family: ViewFamily,
    session: &DictSession,
  ) -> bool {
    object.org_id == session.org_id
      && object.db_id == session.db_id
      && family_allows(family, session, object.schema_id)
  }

  /// Whether one synonym passes the org, database and family filters.
  #[must_use]
  pub(crate) fn synonym_visible(
    &self,
    synonym: &DictSynonym,
    family: ViewFamily,
    session: &DictSession,
  ) -> bool {
    synonym.org_id == session.org_id
      && synonym.db_id == session.db_id
      && family_allows(family, session, synonym.schema_id)
  }

  /// Whether one user passes the org and family filters.
  #[must_use]
  pub(crate) fn user_visible(
    &self,
    user: &DictUser,
    family: ViewFamily,
    session: &DictSession,
  ) -> bool {
    user.org_id == session.org_id
      && user
        .db_id
        .is_none_or(|db_id: DatabaseId| db_id == session.db_id)
      && match family {
        ViewFamily::User => user.schema_id == session.schema_id,
        ViewFamily::All | ViewFamily::Dba => true,
      }
  }

  /// Whether one metering row belongs to the caller's org and database.
  #[must_use]
  pub(crate) fn usage_visible(&self, usage: &DictUsage, session: &DictSession) -> bool {
    usage.org_id == session.org_id && usage.db_id == session.db_id
  }

  /// First database of the caller's org and database.
  #[must_use]
  pub(crate) fn database(&self, session: &DictSession) -> Option<&DictDatabase> {
    self
      .database_li
      .iter()
      .find(|database| database.org_id == session.org_id && database.db_id == session.db_id)
  }
}

/// Applies a visibility family to one owning schema.
fn family_allows(family: ViewFamily, session: &DictSession, schema_id: SchemaId) -> bool {
  match family {
    ViewFamily::User => schema_id == session.schema_id,
    ViewFamily::All => session.can_access(schema_id),
    ViewFamily::Dba => true,
  }
}
