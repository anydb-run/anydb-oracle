//! Replication change rows projected into `V$LOGMNR_CONTENTS`.
//!
//! Rows are decoded by the Oracle replication layer from committed redo and
//! pushed into the shared [`DictCatalog`](super::DictCatalog) snapshot. The
//! catalog never invents a row: an empty stream renders an empty view.

use anydb_base::{DatabaseId, OrgId};

/// One decoded LogMiner change row owned by one org database.
///
/// Optional LogMiner cells stay empty strings and render as `NULL`, so the
/// column contract never depends on placeholder text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DictLogmnrRow {
  /// Org owning the change.
  pub org_id: OrgId,
  /// Database owning the change.
  pub db_id: DatabaseId,
  /// System change number of the change row.
  pub scn: u64,
  /// Commit system change number of the enclosing transaction.
  pub commit_scn: u64,
  /// Operation name, for example `INSERT`, `UPDATE`, `DELETE` or `DDL`.
  pub operation: String,
  /// Numeric LogMiner operation code.
  pub operation_code: i64,
  /// Owning schema of the changed segment.
  pub seg_owner: String,
  /// Changed segment name.
  pub seg_name: String,
  /// Changed table name.
  pub table_name: String,
  /// Login user of the change.
  pub username: String,
  /// Change timestamp text.
  pub timestamp: String,
  /// Commit timestamp text.
  pub commit_timestamp: String,
  /// Transaction identifier text.
  pub xid: String,
  /// Redo row identifier.
  pub row_id: String,
  /// Redo stream record identifier.
  pub rs_id: i64,
}

impl DictLogmnrRow {
  /// Builds a change row carrying the required identity cells.
  #[must_use]
  pub fn new(
    org_id: OrgId,
    db_id: DatabaseId,
    scn: u64,
    commit_scn: u64,
    operation: impl Into<String>,
    operation_code: i64,
  ) -> Self {
    Self {
      org_id,
      db_id,
      scn,
      commit_scn,
      operation: operation.into(),
      operation_code,
      seg_owner: String::new(),
      seg_name: String::new(),
      table_name: String::new(),
      username: String::new(),
      timestamp: String::new(),
      commit_timestamp: String::new(),
      xid: String::new(),
      row_id: String::new(),
      rs_id: 0,
    }
  }

  /// Sets the owning schema and changed table.
  #[must_use]
  pub fn with_table(mut self, owner: impl Into<String>, table: impl Into<String>) -> Self {
    self.table_name = table.into();
    self.seg_name = self.table_name.clone();
    self.seg_owner = owner.into();
    self
  }

  /// Sets the login user.
  #[must_use]
  pub fn with_username(mut self, username: impl Into<String>) -> Self {
    self.username = username.into();
    self
  }

  /// Sets the change timestamp text.
  #[must_use]
  pub fn with_timestamp(mut self, timestamp: impl Into<String>) -> Self {
    self.timestamp = timestamp.into();
    self
  }

  /// Sets the commit timestamp text.
  #[must_use]
  pub fn with_commit_timestamp(mut self, timestamp: impl Into<String>) -> Self {
    self.commit_timestamp = timestamp.into();
    self
  }

  /// Sets the transaction identifier text.
  #[must_use]
  pub fn with_xid(mut self, xid: impl Into<String>) -> Self {
    self.xid = xid.into();
    self
  }

  /// Sets the redo row identifier.
  #[must_use]
  pub fn with_row_id(mut self, row_id: impl Into<String>) -> Self {
    self.row_id = row_id.into();
    self
  }

  /// Sets the redo stream record identifier.
  #[must_use]
  pub fn with_rs_id(mut self, rs_id: i64) -> Self {
    self.rs_id = rs_id;
    self
  }

  /// Change timestamp or `None` when absent.
  #[must_use]
  pub fn timestamp_opt(&self) -> Option<&str> {
    non_empty(&self.timestamp)
  }

  /// Commit timestamp or `None` when absent.
  #[must_use]
  pub fn commit_timestamp_opt(&self) -> Option<&str> {
    non_empty(&self.commit_timestamp)
  }

  /// Owning schema or `None` when absent.
  #[must_use]
  pub fn seg_owner_opt(&self) -> Option<&str> {
    non_empty(&self.seg_owner)
  }

  /// Segment name or `None` when absent.
  #[must_use]
  pub fn seg_name_opt(&self) -> Option<&str> {
    non_empty(&self.seg_name)
  }

  /// Table name or `None` when absent.
  #[must_use]
  pub fn table_name_opt(&self) -> Option<&str> {
    non_empty(&self.table_name)
  }

  /// Login user or `None` when absent.
  #[must_use]
  pub fn username_opt(&self) -> Option<&str> {
    non_empty(&self.username)
  }

  /// Transaction identifier or `None` when absent.
  #[must_use]
  pub fn xid_opt(&self) -> Option<&str> {
    non_empty(&self.xid)
  }

  /// Redo row identifier or `None` when absent.
  #[must_use]
  pub fn row_id_opt(&self) -> Option<&str> {
    non_empty(&self.row_id)
  }
}

/// Borrows `value` unless it is empty.
#[inline]
fn non_empty(value: &str) -> Option<&str> {
  (!value.is_empty()).then_some(value)
}
