//! In-process LOB and advisory-lock stores used only by the test suite.
//!
//! Production code injects a transactional store instead, so these doubles
//! live in `tests/` and never leak into the crate's public surface.

use core::{error::Error as CoreError, fmt, result::Result as StdResult};
use std::{cell::RefCell, collections::BTreeMap, rc::Rc};

use anydb_catalog::AdvisoryLockId;
use anydb_oracle_plsql::{
  Error, Result,
  builtin::{LobStore, LobValue, LockState, LockStore, MAX_LOB_CNT, ORA_INVALID_ARGUMENT},
};

/// Bounded in-process locator store used by a single test session.
#[derive(Debug, Clone)]
pub struct MemoryLobStore {
  next_id: u64,
  value_li: BTreeMap<u64, LobValue>,
}

impl Default for MemoryLobStore {
  fn default() -> Self {
    Self::new()
  }
}

impl MemoryLobStore {
  /// Creates an empty store.
  #[must_use]
  pub fn new() -> Self {
    Self {
      next_id: 1,
      value_li: BTreeMap::new(),
    }
  }
}

impl LobStore for MemoryLobStore {
  async fn load(&mut self, id: u64) -> Result<Option<LobValue>> {
    Ok(self.value_li.get(&id).cloned())
  }

  async fn store(&mut self, id: u64, value: LobValue) -> Result<()> {
    if !self.value_li.contains_key(&id) && self.value_li.len() >= MAX_LOB_CNT {
      return Err(Error::Builtin {
        code: ORA_INVALID_ARGUMENT,
        message: String::from("too many live LOBs"),
      });
    }
    self.value_li.insert(id, value);
    Ok(())
  }

  async fn remove(&mut self, id: u64) -> Result<bool> {
    Ok(self.value_li.remove(&id).is_some())
  }

  async fn allocate(&mut self) -> Result<u64> {
    let id = self.next_id;
    self.next_id = self.next_id.wrapping_add(1).max(1);
    Ok(id)
  }
}

#[derive(Debug, Default)]
struct MemoryState {
  now_ms: u64,
  aborted: bool,
  epoch: u64,
  lock_li: BTreeMap<(u8, u64), LockState>,
}

/// Single-process store for tests, modelling two nodes through clones.
#[derive(Debug, Clone, Default)]
pub struct MemoryLockStore {
  state: Rc<RefCell<MemoryState>>,
}

impl MemoryLockStore {
  /// Creates an empty store at time zero.
  #[must_use]
  pub fn new() -> Self {
    Self::default()
  }

  /// Advances the shared PD TSO clock.
  pub fn advance_ms(&self, delta_ms: u64) {
    let mut state = self.state.borrow_mut();
    state.now_ms = state.now_ms.saturating_add(delta_ms);
    state.epoch = state.epoch.saturating_add(1);
  }

  /// Current shared clock.
  #[must_use]
  pub fn now(&self) -> u64 {
    self.state.borrow().now_ms
  }

  /// Marks the owning session cancelled, as an `AbortToken` would.
  pub fn set_aborted(&self, aborted: bool) {
    self.state.borrow_mut().aborted = aborted;
  }
}

impl LockStore for MemoryLockStore {
  type Error = MemoryStoreError;

  async fn now_ms(&mut self) -> StdResult<u64, Self::Error> {
    Ok(self.state.borrow().now_ms)
  }

  async fn load(&mut self, id: AdvisoryLockId) -> StdResult<Option<LockState>, Self::Error> {
    Ok(
      self
        .state
        .borrow()
        .lock_li
        .get(&(id.kind.as_u8(), id.value))
        .cloned(),
    )
  }

  async fn cas(
    &mut self,
    id: AdvisoryLockId,
    expected: Option<&LockState>,
    next: &LockState,
  ) -> StdResult<bool, Self::Error> {
    let mut state = self.state.borrow_mut();
    let key = (id.kind.as_u8(), id.value);
    let current = state.lock_li.get(&key);
    if current != expected {
      return Ok(false);
    }
    if next.is_empty() {
      state.lock_li.remove(&key);
    } else {
      state.lock_li.insert(key, next.clone());
    }
    state.epoch = state.epoch.saturating_add(1);
    Ok(true)
  }

  fn change_epoch(&self) -> u64 {
    self.state.borrow().epoch
  }

  async fn wait_for_change(
    &mut self,
    since: u64,
    max_wait_ms: u64,
  ) -> StdResult<bool, Self::Error> {
    if self.state.borrow().epoch != since {
      return Ok(true);
    }
    self.sleep_ms(max_wait_ms).await?;
    Ok(self.state.borrow().epoch != since)
  }

  async fn sleep_ms(&mut self, ms: u64) -> StdResult<(), Self::Error> {
    self.advance_ms(ms);
    Ok(())
  }

  fn is_aborted(&self) -> bool {
    self.state.borrow().aborted
  }
}

/// Failure of the in-process lock store.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemoryStoreError;

impl fmt::Display for MemoryStoreError {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    f.write_str("in-process lock store failure")
  }
}

impl CoreError for MemoryStoreError {}
