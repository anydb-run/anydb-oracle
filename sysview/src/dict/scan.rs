//! Streaming render of one dictionary relation into executor rows.
//!
//! The catalog snapshot is shared and never copied. A scan resolves one
//! relation identifier, renders rows on demand in the declared column order and
//! returns them as [`DataRow`] values, so the executor host owns no Oracle
//! dictionary type.

use anydb_base::OwnedDatum;
use anydb_exec::DataRow;

use super::{DictCatalog, DictRow, DictSession};
use crate::{
  Error, Result, view,
  view::{DictKind, ResolvedView},
};

/// One catalog snapshot plus the authenticated caller it is scanned for.
#[derive(Debug, Clone, Copy)]
pub struct DictScan<'a> {
  /// Shared catalog snapshot, never copied per query.
  pub cat: &'a DictCatalog,
  /// Caller whose org, database and privileges clamp every row.
  pub session: &'a DictSession,
}

impl<'a> DictScan<'a> {
  /// Binds one snapshot to one caller.
  #[must_use]
  pub const fn new(cat: &'a DictCatalog, session: &'a DictSession) -> Self {
    Self { cat, session }
  }

  /// Streams one relation into executor rows.
  ///
  /// `key_opt` is an optional `OBJECT_ID` point lookup. It is applied to the
  /// `*_OBJECTS` family and ignored by relations without an object identifier.
  ///
  /// # Errors
  ///
  /// Returns [`Error::UnknownView`] for an identifier outside the canonical
  /// catalogue and [`Error::DbaRequired`] when a privileged relation is read
  /// without the privilege.
  pub fn materialize_scan(&self, view_id: u32, key_opt: Option<u32>) -> Result<Vec<DataRow>> {
    if view_id == view::DUAL_VIEW_ID {
      return Ok(vec![vec![OwnedDatum::Text("X".into())]]);
    }
    let resolved =
      view::resolve_view_id(view_id).ok_or_else(|| Error::UnknownView(view_id.to_string()))?;
    let name =
      view::view_name_by_id(view_id).ok_or_else(|| Error::UnknownView(view_id.to_string()))?;
    let row_li = self.cat.view_row_li(name, self.session)?;
    Ok(render_row_li(row_li, resolved, key_opt))
  }
}

/// Applies the optional object-identifier lookup and detaches each row.
fn render_row_li(
  row_li: Vec<DictRow>,
  resolved: ResolvedView,
  key_opt: Option<u32>,
) -> Vec<DataRow> {
  let keyed = matches!(
    resolved,
    ResolvedView::Prefixed {
      kind: DictKind::Object,
      ..
    }
  );
  let key = key_opt.filter(|_| keyed).map(i64::from);
  row_li
    .into_iter()
    .filter(|row| key.is_none_or(|key| row.int_value("OBJECT_ID") == Some(key)))
    .map(DictRow::into_row)
    .collect()
}
