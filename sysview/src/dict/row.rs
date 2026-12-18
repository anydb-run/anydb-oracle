//! Fixed-order dictionary rows backed by owned executor cells.
//!
//! A row stores one [`OwnedDatum`] per declared column, so a scan writes
//! directly into the output order instead of building a per-row map. Values are
//! addressed by name for readability but land in the fixed column slot.

use anydb_base::OwnedDatum;

use super::column::ColumnSpec;

/// Declared columns of one relation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ColRef {
  /// Prefixed relations declare names only; every value is formatted text.
  Name(&'static [&'static str]),
  /// Fixed relations also declare a SQL type per column.
  Spec(&'static [ColumnSpec]),
}

impl ColRef {
  /// Number of declared columns.
  #[inline]
  fn len(self) -> usize {
    match self {
      Self::Name(col_li) => col_li.len(),
      Self::Spec(col_li) => col_li.len(),
    }
  }

  /// Name of one declared column.
  #[inline]
  fn name(self, index: usize) -> Option<&'static str> {
    match self {
      Self::Name(col_li) => col_li.get(index).copied(),
      Self::Spec(col_li) => col_li.get(index).map(|col| col.name),
    }
  }

  /// Slot of one declared column.
  #[inline]
  fn position(self, name: &str) -> Option<usize> {
    (0..self.len()).find(|index| self.name(*index) == Some(name))
  }
}

/// One synthesized dictionary row in the declared column order.
#[derive(Debug, Clone, PartialEq)]
pub struct DictRow {
  col: ColRef,
  cell_li: Vec<OwnedDatum>,
}

impl DictRow {
  /// Creates a row pre-filled with `NULL` for every declared column.
  #[inline]
  #[must_use]
  pub(crate) fn new(col: ColRef) -> Self {
    Self {
      col,
      cell_li: vec![OwnedDatum::Null; col.len()],
    }
  }

  /// Slot of one declared column.
  #[inline]
  fn slot(&self, name: &str) -> Option<usize> {
    self.col.position(name)
  }

  /// Writes one cell, replacing any previous value.
  #[inline]
  fn set(&mut self, name: &'static str, value: OwnedDatum) {
    if let Some(slot) = self.slot(name) {
      self.cell_li[slot] = value;
    }
  }

  /// Writes a text cell, replacing any previous value.
  #[inline]
  #[must_use]
  pub fn text(mut self, name: &'static str, value: &str) -> Self {
    self.set(name, OwnedDatum::Text(value.into()));
    self
  }

  /// Writes an owned text cell, replacing any previous value.
  #[inline]
  #[must_use]
  pub fn owned(mut self, name: &'static str, value: String) -> Self {
    self.set(name, OwnedDatum::Text(value.into()));
    self
  }

  /// Writes a text cell or `NULL`.
  #[inline]
  #[must_use]
  pub fn text_opt(self, name: &'static str, value: Option<&str>) -> Self {
    match value {
      Some(value) => self.text(name, value),
      None => self,
    }
  }

  /// Writes an exact numeric cell, replacing any previous value.
  #[inline]
  #[must_use]
  pub fn int(mut self, name: &'static str, value: i64) -> Self {
    self.set(name, OwnedDatum::Int8(value));
    self
  }

  /// Writes one pre-built cell, replacing any previous value.
  ///
  /// Rows that project a shared flattened array, such as
  /// `UsageCounter::as_datum_array`, land here without re-mapping fields.
  #[inline]
  #[must_use]
  pub fn datum(mut self, name: &'static str, value: OwnedDatum) -> Self {
    self.set(name, value);
    self
  }

  /// Writes an exact numeric cell or `NULL`.
  #[inline]
  #[must_use]
  pub fn int_opt(self, name: &'static str, value: Option<i64>) -> Self {
    match value {
      Some(value) => self.int(name, value),
      None => self,
    }
  }

  /// Returns one cell.
  #[inline]
  #[must_use]
  pub fn value(&self, name: &str) -> Option<&OwnedDatum> {
    self.slot(name).map(|slot| &self.cell_li[slot])
  }

  /// Returns one text cell.
  #[inline]
  #[must_use]
  pub fn text_value(&self, name: &str) -> Option<&str> {
    match self.value(name)? {
      OwnedDatum::Text(value) => Some(value.as_str()),
      _ => None,
    }
  }

  /// Returns one numeric cell.
  #[inline]
  #[must_use]
  pub fn int_value(&self, name: &str) -> Option<i64> {
    match self.value(name)? {
      OwnedDatum::Int8(value) => Some(*value),
      _ => None,
    }
  }

  /// Returns one unsigned numeric cell.
  #[inline]
  #[must_use]
  pub fn uint_value(&self, name: &str) -> Option<u64> {
    match self.value(name)? {
      OwnedDatum::Uint8(value) => Some(*value),
      _ => None,
    }
  }

  /// Whether one cell is absent or `NULL`.
  #[inline]
  #[must_use]
  pub fn is_null(&self, name: &str) -> bool {
    self.value(name).is_none_or(OwnedDatum::is_null)
  }

  /// Number of materialized columns.
  #[inline]
  #[must_use]
  pub fn len(&self) -> usize {
    self.cell_li.len()
  }

  /// Whether the row carries no column.
  #[inline]
  #[must_use]
  pub fn is_empty(&self) -> bool {
    self.cell_li.is_empty()
  }

  /// Iterates cells in declared column order.
  pub fn col_iter(&self) -> impl Iterator<Item = (&'static str, &OwnedDatum)> {
    self
      .cell_li
      .iter()
      .enumerate()
      .filter_map(|(index, value)| self.col.name(index).map(|name| (name, value)))
  }

  /// Consumes the row into the executor cell vector.
  #[inline]
  #[must_use]
  pub fn into_row(self) -> Vec<OwnedDatum> {
    self.cell_li
  }
}

/// Rows synthesized for one dictionary view.
pub type DictRowList = Vec<DictRow>;
