//! `DBMS_LOCK` advisory locks backed by a distributed store.
//!
//! The package keeps no node-local lock state. A [`LockStore`] implementation
//! owns persistence and time: the catalog store maps each [`AdvisoryLockId`]
//! onto a `SYS_ADVISORY_LOCK` row through [`advisory_lock_key`]. The engine
//! injects that store; this crate keeps no in-process lock backend. Every
//! grant carries a [`LeaseOwnerId`] fence and a PD TSO
//! millisecond expiry, so a restarted or competing node cannot release another
//! node's lock.

use core::{
  error::Error as CoreError, fmt, future::Future, result::Result as StdResult, time::Duration,
};
use std::time::Instant;

use anydb_base::{GuardedError, LeaseOwnerId, TimeoutBudget, guarded};
use anydb_catalog::{
  AdvisoryKind, AdvisoryLock, AdvisoryLockId, SYS_ADVISORY_LOCK, advisory_lock_key,
};
use hio_sync::AbortToken;
use ihash::{HashMap, HashMapExt, HashSet, HashSetExt};

use crate::{Error, Result};

/// System table that stores advisory lease rows.
pub const ADVISORY_TABLE: i64 = SYS_ADVISORY_LOCK;

/// Highest lock identifier Oracle accepts for the numeric form.
pub const MAX_LOCK_ID: u64 = 1_073_741_823;

/// Default lease lifetime of one granted lock.
pub const DEFAULT_LOCK_TTL_MS: u64 = 60_000;

/// Default wait timeout in seconds, matching Oracle's `MAXWAIT`.
pub const DEFAULT_TIMEOUT_SECS: i64 = 32_767;

/// Maximum seconds one `SLEEP` call may request.
pub const MAX_SLEEP_MS: u64 = 3_600_000;

/// Maximum live grants of one lock.
pub const MAX_GRANT_CNT: usize = 64;

/// Maximum `ALLOCATE_UNIQUE` handles of one session.
pub const MAX_HANDLE_CNT: usize = 1_024;

/// Retries of one `RELEASE` compare-and-swap.
const MAX_RELEASE_RETRY: usize = 8;

/// Key of one advisory lock row.
#[must_use]
pub fn advisory_key(org_id: u64, db_id: u64, id: AdvisoryLockId) -> Vec<u8> {
  advisory_lock_key(org_id, db_id, id)
}

/// Projects one exclusive grant onto its catalog lease row.
#[must_use]
pub const fn exclusive_lease(grant: LockGrant, id: AdvisoryLockId) -> AdvisoryLock {
  AdvisoryLock {
    owner_id: grant.owner_id,
    expire_ts_ms: grant.expire_ts_ms,
    kind: id.kind,
    lock_id: id.value,
  }
}

/// Oracle lock mode, in its native numeric order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[repr(i64)]
pub enum LockMode {
  /// Mode 1: no lock.
  Null = 1,
  /// Mode 2: row share.
  RowShare = 2,
  /// Mode 3: row exclusive.
  RowExclusive = 3,
  /// Mode 4: share.
  Share = 4,
  /// Mode 5: share row exclusive.
  ShareRowExclusive = 5,
  /// Mode 6: exclusive.
  Exclusive = 6,
}

impl LockMode {
  /// Parses the Oracle numeric mode.
  pub const fn from_raw(raw: i64) -> Option<Self> {
    match raw {
      1 => Some(Self::Null),
      2 => Some(Self::RowShare),
      3 => Some(Self::RowExclusive),
      4 => Some(Self::Share),
      5 => Some(Self::ShareRowExclusive),
      6 => Some(Self::Exclusive),
      _ => None,
    }
  }

  /// Oracle numeric mode.
  #[must_use]
  pub const fn as_raw(self) -> i64 {
    self as i64
  }

  /// Whether the mode holds a grant at all.
  #[must_use]
  pub const fn holds(self) -> bool {
    !matches!(self, Self::Null)
  }

  /// Whether two modes may be held on one lock at the same time.
  #[must_use]
  pub const fn compatible(self, other: Self) -> bool {
    match (self, other) {
      (Self::Null, _) | (_, Self::Null) => true,
      (Self::Exclusive, _) | (_, Self::Exclusive) => false,
      (Self::RowShare, _) | (_, Self::RowShare) => true,
      (Self::RowExclusive, Self::RowExclusive) => true,
      (Self::RowExclusive, Self::Share | Self::ShareRowExclusive)
      | (Self::Share | Self::ShareRowExclusive, Self::RowExclusive) => false,
      (Self::Share, Self::Share) => true,
      (Self::Share, Self::ShareRowExclusive) | (Self::ShareRowExclusive, Self::Share) => false,
      (Self::ShareRowExclusive, Self::ShareRowExclusive) => false,
    }
  }
}

/// One owner's grant on a lock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LockGrant {
  /// Fencing identity of the holder.
  pub owner_id: LeaseOwnerId,
  /// Held mode.
  pub mode: LockMode,
  /// PD TSO millisecond expiry.
  pub expire_ts_ms: u64,
}

impl LockGrant {
  /// Whether the grant is still valid at `now_ms`.
  #[must_use]
  pub const fn is_live(&self, now_ms: u64) -> bool {
    self.expire_ts_ms > now_ms && self.mode.holds()
  }
}

/// All live grants of one lock.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LockState {
  /// Live grants in acquisition order.
  pub grant_li: Vec<LockGrant>,
}

impl LockState {
  /// Creates an empty state.
  #[must_use]
  pub const fn new() -> Self {
    Self {
      grant_li: Vec::new(),
    }
  }

  /// Drops expired grants, returning whether anything changed.
  pub fn prune(&mut self, now_ms: u64) -> bool {
    let before = self.grant_li.len();
    self.grant_li.retain(|grant| grant.is_live(now_ms));
    self.grant_li.len() != before
  }

  /// Whether no grant remains.
  #[must_use]
  pub fn is_empty(&self) -> bool {
    self.grant_li.is_empty()
  }

  /// Whether `mode` may be added to this state.
  #[must_use]
  pub fn accepts(&self, mode: LockMode) -> bool {
    mode == LockMode::Null
      || self
        .grant_li
        .iter()
        .all(|grant| grant.mode.compatible(mode))
  }

  /// Whether `owner_id` already holds `mode`.
  #[must_use]
  pub fn holds(&self, owner_id: LeaseOwnerId, mode: LockMode) -> bool {
    self
      .grant_li
      .iter()
      .any(|grant| grant.owner_id == owner_id && grant.mode == mode)
  }

  /// Adds or replaces one owner's grant.
  pub fn grant(&mut self, grant: LockGrant) -> Result<()> {
    if !self.accepts(grant.mode) {
      return Err(Error::builtin(54, "lock is held in an incompatible mode"));
    }
    if self.grant_li.len() >= MAX_GRANT_CNT {
      return Err(Error::builtin(54, "too many concurrent lock holders"));
    }
    self.grant_li.retain(|item| item.owner_id != grant.owner_id);
    self.grant_li.push(grant);
    Ok(())
  }

  /// Removes one owner's grant, returning whether it existed.
  pub fn release(&mut self, owner_id: LeaseOwnerId) -> bool {
    let before = self.grant_li.len();
    self.grant_li.retain(|grant| grant.owner_id != owner_id);
    self.grant_li.len() != before
  }
}

/// Distributed persistence seam of [`DbmsLock`].
pub trait LockStore {
  /// Failure reported by the backing store.
  type Error: CoreError + 'static;

  /// Current PD TSO physical time in milliseconds.
  fn now_ms(&mut self) -> impl Future<Output = StdResult<u64, Self::Error>>;

  /// Loads the current grants of one lock.
  fn load(
    &mut self,
    id: AdvisoryLockId,
  ) -> impl Future<Output = StdResult<Option<LockState>, Self::Error>>;

  /// Writes `next` when the stored state still equals `expected`.
  fn cas(
    &mut self,
    id: AdvisoryLockId,
    expected: Option<&LockState>,
    next: &LockState,
  ) -> impl Future<Output = StdResult<bool, Self::Error>>;

  /// Waits before retrying an unavailable lock.
  fn sleep_ms(&mut self, ms: u64) -> impl Future<Output = StdResult<(), Self::Error>>;

  /// Monotonic generation of the lock table, bumped after every change.
  ///
  /// Implementations backed by `engine/catalog` return the generation their
  /// [`anydb_catalog::LockWake`] tracks, so a waiter can park without polling.
  fn change_epoch(&self) -> u64 {
    0
  }

  /// Waits until the lock table changes or `max_wait_ms` elapses.
  ///
  /// The default sleeps once and reports `false`. A store that owns a
  /// [`anydb_catalog::LockWake`] overrides this with one race between the wake
  /// notification and the bounded sleep, never a polling loop.
  fn wait_for_change(
    &mut self,
    since: u64,
    max_wait_ms: u64,
  ) -> impl Future<Output = StdResult<bool, Self::Error>> {
    async move {
      let _ = since;
      self.sleep_ms(max_wait_ms).await?;
      Ok(false)
    }
  }

  /// Cancellation token observed while sleeping, when the store has one.
  fn abort_token(&self) -> Option<AbortToken> {
    None
  }

  /// Whether the owning session was cancelled.
  fn is_aborted(&self) -> bool {
    false
  }
}

/// One session's `DBMS_LOCK` package state.
#[derive(Debug, Clone)]
pub struct DbmsLock<L: LockStore> {
  store: L,
  owner_id: LeaseOwnerId,
  handle_li: HashMap<String, u64>,
  commit_li: HashSet<(u8, u64)>,
  ttl_ms: u64,
}

impl<L: LockStore> DbmsLock<L> {
  /// Binds one session owner to a distributed store.
  pub fn new(store: L, owner_id: LeaseOwnerId) -> Self {
    Self {
      store,
      owner_id,
      handle_li: HashMap::new(),
      commit_li: HashSet::new(),
      ttl_ms: DEFAULT_LOCK_TTL_MS,
    }
  }

  /// Overrides the lease lifetime used by subsequent grants.
  pub fn set_ttl_ms(&mut self, ttl_ms: u64) {
    self.ttl_ms = ttl_ms.max(1);
  }

  /// Fencing identity of this session.
  #[must_use]
  pub const fn owner_id(&self) -> LeaseOwnerId {
    self.owner_id
  }

  /// Borrows the backing store.
  pub const fn store(&self) -> &L {
    &self.store
  }

  /// Mutably borrows the backing store.
  pub fn store_mut(&mut self) -> &mut L {
    &mut self.store
  }

  /// `ALLOCATE_UNIQUE`: maps a stable name to a printable handle.
  pub fn allocate_unique(&mut self, name: &str) -> Result<String> {
    if name.is_empty() || name.len() > 128 {
      return Err(Error::builtin(6_502, "invalid lock name"));
    }
    let raw = name_hash(name);
    let handle = format!("{raw:016x}");
    if !self.handle_li.contains_key(&handle) && self.handle_li.len() >= MAX_HANDLE_CNT {
      return Err(Error::builtin(6_502, "too many allocated lock handles"));
    }
    self.handle_li.insert(handle.clone(), raw);
    Ok(handle)
  }

  /// `REQUEST`: acquires one lock, returning Oracle's status code.
  pub async fn request(
    &mut self,
    target: &LockTarget,
    mode: LockMode,
    timeout_ms: i64,
    release_on_commit: bool,
  ) -> Result<i64> {
    let id = self.resolve(target)?;
    if mode == LockMode::Null {
      return Ok(0);
    }
    let deadline = self.now().await?.saturating_add(nonneg(timeout_ms));
    let mut epoch = self.store.change_epoch();
    loop {
      self.check_abort()?;
      match self.try_grant(id, mode).await? {
        GrantOutcome::Granted => {
          if release_on_commit {
            self.commit_li.insert((id.kind.as_u8(), id.value));
          }
          return Ok(0);
        }
        GrantOutcome::AlreadyHeld => return Ok(4),
        GrantOutcome::Busy(expire_ts_ms) => {
          let now = self.now().await?;
          if now >= deadline {
            return Ok(1);
          }
          let wake_at = expire_ts_ms.map_or(deadline, |expire| expire.min(deadline));
          let wait = wake_at.saturating_sub(now).max(1);
          if self
            .store
            .wait_for_change(epoch, wait)
            .await
            .map_err(store_error)?
          {
            epoch = self.store.change_epoch();
          }
        }
      }
    }
  }

  /// `CONVERT`: changes the mode of an existing grant.
  pub async fn convert(
    &mut self,
    target: &LockTarget,
    mode: LockMode,
    timeout_ms: i64,
  ) -> Result<i64> {
    let id = self.resolve(target)?;
    let deadline = self.now().await?.saturating_add(nonneg(timeout_ms));
    let mut epoch = self.store.change_epoch();
    loop {
      self.check_abort()?;
      let now = self.now().await?;
      let current = self.load(id).await?;
      let mut state = current.clone().unwrap_or_default();
      state.prune(now);
      if !state
        .grant_li
        .iter()
        .any(|grant| grant.owner_id == self.owner_id)
      {
        return Ok(4);
      }
      let other_li = LockState {
        grant_li: state
          .grant_li
          .iter()
          .filter(|grant| grant.owner_id != self.owner_id)
          .copied()
          .collect(),
      };
      if other_li.accepts(mode) {
        state
          .grant_li
          .retain(|grant| grant.owner_id != self.owner_id);
        if mode.holds() {
          state.grant_li.push(LockGrant {
            owner_id: self.owner_id,
            mode,
            expire_ts_ms: now.saturating_add(self.ttl_ms),
          });
        }
        if self.cas(id, current.as_ref(), &state).await? {
          return Ok(0);
        }
        continue;
      }
      let wake_at = other_li
        .grant_li
        .iter()
        .map(|grant| grant.expire_ts_ms)
        .min()
        .map_or(deadline, |expire| expire.min(deadline));
      if now >= deadline {
        return Ok(1);
      }
      let wait = wake_at.saturating_sub(now).max(1);
      if self
        .store
        .wait_for_change(epoch, wait)
        .await
        .map_err(store_error)?
      {
        epoch = self.store.change_epoch();
      }
    }
  }

  /// `RELEASE`: drops every grant owned by this session.
  pub async fn release(&mut self, target: &LockTarget) -> Result<i64> {
    let id = self.resolve(target)?;
    let status = self.release_id(id).await?;
    if status == 0 {
      self.commit_li.remove(&(id.kind.as_u8(), id.value));
    }
    Ok(status)
  }

  /// Releases every grant that asked to be freed on commit or rollback.
  pub async fn release_on_commit_grants(&mut self) -> Result<()> {
    let key_li: Vec<(u8, u64)> = self.commit_li.iter().copied().collect();
    self.commit_li.clear();
    for (kind, value) in key_li {
      let Some(kind) = AdvisoryKind::from_repr(kind) else {
        continue;
      };
      self.drop_grant(AdvisoryLockId::new(kind, value)).await?;
    }
    Ok(())
  }

  async fn release_id(&mut self, id: AdvisoryLockId) -> Result<i64> {
    for _ in 0..MAX_RELEASE_RETRY {
      self.check_abort()?;
      let now = self.now().await?;
      let current = self.load(id).await?;
      let mut state = current.clone().unwrap_or_default();
      state.prune(now);
      if !state
        .grant_li
        .iter()
        .any(|grant| grant.owner_id == self.owner_id)
      {
        return Ok(4);
      }
      state.release(self.owner_id);
      if self.cas(id, current.as_ref(), &state).await? {
        return Ok(0);
      }
    }
    Ok(1)
  }

  /// Drops one grant without abort checks, for transaction-end cleanup.
  async fn drop_grant(&mut self, id: AdvisoryLockId) -> Result<()> {
    for _ in 0..MAX_RELEASE_RETRY {
      let now = self.now().await?;
      let current = self.load(id).await?;
      let mut state = current.clone().unwrap_or_default();
      state.prune(now);
      if !state
        .grant_li
        .iter()
        .any(|grant| grant.owner_id == self.owner_id)
      {
        return Ok(());
      }
      state.release(self.owner_id);
      if self.cas(id, current.as_ref(), &state).await? {
        return Ok(());
      }
    }
    Ok(())
  }

  /// `SLEEP`: waits for a bounded number of seconds.
  pub async fn sleep_seconds(&mut self, seconds: f64) -> Result<()> {
    if !seconds.is_finite() || seconds < 0.0 {
      return Err(Error::builtin(6_502, "invalid sleep duration"));
    }
    let ms = (seconds * 1000.0).round() as u64;
    if ms > MAX_SLEEP_MS {
      return Err(Error::builtin(6_502, "sleep duration is out of range"));
    }
    self.check_abort()?;
    if let Some(token) = self.store.abort_token() {
      let budget = TimeoutBudget::empty().with_lock_deadline(Some(
        Instant::now() + Duration::from_millis(ms.min(MAX_SLEEP_MS)),
      ));
      let op = async { self.store.sleep_ms(ms).await.map_err(store_error) };
      return match guarded(op, budget, &token).await {
        Ok(()) => Ok(()),
        Err(GuardedError::Aborted) => Err(Error::builtin(
          1013,
          "user requested cancel of current operation",
        )),
        Err(GuardedError::Expired(_)) => Err(Error::builtin(6_502, "sleep was interrupted")),
        Err(GuardedError::Inner(err)) => Err(err),
      };
    }
    self.sleep(ms).await
  }

  async fn try_grant(&mut self, id: AdvisoryLockId, mode: LockMode) -> Result<GrantOutcome> {
    let now = self.now().await?;
    let current = self.load(id).await?;
    let mut state = current.clone().unwrap_or_default();
    state.prune(now);
    if state
      .grant_li
      .iter()
      .any(|grant| grant.owner_id == self.owner_id)
    {
      return Ok(GrantOutcome::AlreadyHeld);
    }
    let next = if state.accepts(mode) {
      let mut next = state.clone();
      next.grant(LockGrant {
        owner_id: self.owner_id,
        mode,
        expire_ts_ms: now.saturating_add(self.ttl_ms),
      })?;
      next
    } else {
      return Ok(GrantOutcome::Busy(earliest_expiry(&state)));
    };
    if self.cas(id, current.as_ref(), &next).await? {
      Ok(GrantOutcome::Granted)
    } else {
      Ok(GrantOutcome::Busy(earliest_expiry(&state)))
    }
  }

  async fn load(&mut self, id: AdvisoryLockId) -> Result<Option<LockState>> {
    self.store.load(id).await.map_err(store_error)
  }

  async fn cas(
    &mut self,
    id: AdvisoryLockId,
    expected: Option<&LockState>,
    next: &LockState,
  ) -> Result<bool> {
    self
      .store
      .cas(id, expected, next)
      .await
      .map_err(store_error)
  }

  async fn now(&mut self) -> Result<u64> {
    self.store.now_ms().await.map_err(store_error)
  }

  async fn sleep(&mut self, ms: u64) -> Result<()> {
    self.store.sleep_ms(ms).await.map_err(store_error)
  }

  fn check_abort(&self) -> Result<()> {
    if self.store.is_aborted() {
      return Err(Error::builtin(
        1013,
        "user requested cancel of current operation",
      ));
    }
    Ok(())
  }

  fn resolve(&self, target: &LockTarget) -> Result<AdvisoryLockId> {
    let value = match target {
      LockTarget::Id(id) => {
        let raw = u64::try_from(*id).map_err(|_| Error::builtin(6_502, "invalid lock id"))?;
        if raw == 0 || raw > MAX_LOCK_ID {
          return Err(Error::builtin(6_502, "lock id is out of range"));
        }
        raw
      }
      LockTarget::Handle(handle) => self
        .handle_li
        .get(handle)
        .copied()
        .or_else(|| u64::from_str_radix(handle, 16).ok())
        .filter(|value| *value > 0 && *value <= MAX_LOCK_ID)
        .ok_or_else(|| Error::builtin(6_502, "invalid lock handle"))?,
    };
    Ok(AdvisoryLockId::new(AdvisoryKind::Big, value))
  }
}

/// Numeric id or allocated handle accepted by `REQUEST`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LockTarget {
  /// Numeric lock identifier.
  Id(i64),
  /// Handle returned by `ALLOCATE_UNIQUE`.
  Handle(String),
}

enum GrantOutcome {
  Granted,
  AlreadyHeld,
  Busy(Option<u64>),
}

/// Earliest live grant expiry of one lock state.
fn earliest_expiry(state: &LockState) -> Option<u64> {
  state.grant_li.iter().map(|grant| grant.expire_ts_ms).min()
}

fn nonneg(value: i64) -> u64 {
  u64::try_from(value).unwrap_or(0)
}

fn store_error(err: impl fmt::Display) -> Error {
  Error::builtin(600, format!("distributed lock store: {err}"))
}

fn name_hash(name: &str) -> u64 {
  let mut hash = 0xcbf2_9ce4_8422_2325_u64;
  for byte in name.as_bytes() {
    hash ^= u64::from(*byte);
    hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
  }
  hash % MAX_LOCK_ID + 1
}
