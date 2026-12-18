//! `DBMS_LOB` locator store and chunked operations.
//!
//! A temporary LOB is an opaque 64-bit locator held by a [`LobStore`]. `CLOB`
//! offsets and lengths count UTF-8 characters, `BLOB` offsets and lengths
//! count bytes, and Oracle's one-based offset rule is validated before every
//! access. [`LobStore`] is an asynchronous, non-`Send` session seam: the engine
//! injects a transactional store, so this crate keeps no in-memory fallback.

use core::{cmp::Ordering, future::Future};
use std::borrow::Cow;

use crate::{Error, Result};

/// Maximum bytes one locator may hold.
pub const MAX_LOB_BYTES: usize = 1 << 24;

/// Maximum bytes one read, write or append chunk may carry.
pub const MAX_CHUNK_BYTES: usize = 1 << 20;

/// Maximum live temporary locators per store.
pub const MAX_LOB_CNT: usize = 256;

/// Oracle out-of-range argument code.
pub const ORA_INVALID_ARGUMENT: u32 = 21_560;

/// Oracle invalid locator code.
pub const ORA_INVALID_LOB: u32 = 22_275;

/// Kind of one LOB locator.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LobKind {
  /// Character LOB indexed by UTF-8 characters.
  Clob,
  /// Binary LOB indexed by bytes.
  Blob,
}

/// One stored LOB value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LobValue {
  /// Character or binary kind.
  pub kind: LobKind,
  // UTF-8 bytes for a `CLOB`, raw bytes for a `BLOB`. Private so `char_cnt`
  // cannot drift from the payload.
  data: Vec<u8>,
  /// Whether `FREETEMPORARY` may release this locator.
  pub temporary: bool,
  /// Character count for a `CLOB`, maintained on every write.
  char_cnt: usize,
}

impl LobValue {
  /// Builds one empty temporary value.
  #[must_use]
  pub fn new(kind: LobKind) -> Self {
    Self {
      kind,
      data: Vec::new(),
      temporary: true,
      char_cnt: 0,
    }
  }

  /// Number of characters for a `CLOB`, bytes for a `BLOB`.
  #[must_use]
  pub fn length(&self) -> usize {
    match self.kind {
      LobKind::Clob => self.char_cnt,
      LobKind::Blob => self.data.len(),
    }
  }

  /// Borrows valid UTF-8 without copying, replacing invalid bytes otherwise.
  #[must_use]
  pub fn as_text(&self) -> Cow<'_, str> {
    String::from_utf8_lossy(&self.data)
  }

  /// Borrows the raw payload bytes.
  #[must_use]
  pub fn as_bytes(&self) -> &[u8] {
    &self.data
  }

  /// Replaces the whole payload after checking the locator size bound.
  pub fn replace(&mut self, data: Vec<u8>) -> Result<()> {
    if data.len() > MAX_LOB_BYTES {
      return Err(Error::builtin(
        ORA_INVALID_ARGUMENT,
        "LOB payload exceeds the size limit",
      ));
    }
    self.char_cnt = char_count(self.kind, &data);
    self.data = data;
    Ok(())
  }

  /// Appends another locator payload in place, updating the length counter.
  pub fn append_value(&mut self, src: &Self) -> Result<()> {
    if self.kind != src.kind {
      return Err(Error::builtin(
        ORA_INVALID_ARGUMENT,
        "LOB and source kinds differ",
      ));
    }
    if self.data.len().saturating_add(src.data.len()) > MAX_LOB_BYTES {
      return Err(Error::builtin(
        ORA_INVALID_ARGUMENT,
        "LOB payload exceeds the size limit",
      ));
    }
    self.data.extend_from_slice(&src.data);
    self.char_cnt = self.char_cnt.saturating_add(src.char_cnt);
    Ok(())
  }

  /// Appends raw bytes and their character count while checking the bound.
  fn push_bytes(&mut self, bytes: &[u8], chars: usize) -> Result<()> {
    if self.data.len().saturating_add(bytes.len()) > MAX_LOB_BYTES {
      return Err(Error::builtin(
        ORA_INVALID_ARGUMENT,
        "LOB payload exceeds the size limit",
      ));
    }
    self.data.extend_from_slice(bytes);
    self.char_cnt = self.char_cnt.saturating_add(chars);
    Ok(())
  }
}

/// Session-scoped locator storage seam.
///
/// The futures are intentionally `!Send`: a locator store stays on the task
/// that owns the session, and no cross-thread move is required.
pub trait LobStore {
  /// Loads one locator.
  fn load(&mut self, id: u64) -> impl Future<Output = Result<Option<LobValue>>>;

  /// Stores one locator.
  fn store(&mut self, id: u64, value: LobValue) -> impl Future<Output = Result<()>>;

  /// Releases one locator, returning whether it existed.
  fn remove(&mut self, id: u64) -> impl Future<Output = Result<bool>>;

  /// Allocates a fresh locator identifier.
  fn allocate(&mut self) -> impl Future<Output = Result<u64>>;
}

/// One session's `DBMS_LOB` package state.
#[derive(Debug, Clone)]
pub struct DbmsLob<B: LobStore> {
  store: B,
}

impl<B: LobStore> DbmsLob<B> {
  /// Binds a session locator store.
  pub const fn new(store: B) -> Self {
    Self { store }
  }

  /// Borrows the underlying store.
  pub const fn store(&self) -> &B {
    &self.store
  }

  /// Mutably borrows the underlying store.
  pub fn store_mut(&mut self) -> &mut B {
    &mut self.store
  }

  /// Creates one temporary locator and returns its handle.
  pub async fn create_temporary(&mut self, kind: LobKind) -> Result<i64> {
    let id = self.store.allocate().await?;
    self.store.store(id, LobValue::new(kind)).await?;
    locator_of(id)
  }

  /// Releases one temporary locator.
  pub async fn free_temporary(&mut self, id: u64) -> Result<()> {
    match self.store.load(id).await? {
      Some(value) if value.temporary => {
        self.store.remove(id).await?;
        Ok(())
      }
      Some(_) => Err(Error::builtin(ORA_INVALID_LOB, "LOB is not temporary")),
      None => Err(Error::builtin(ORA_INVALID_LOB, "invalid LOB locator")),
    }
  }

  /// Whether one locator refers to a live temporary value.
  pub async fn is_temporary(&mut self, id: u64) -> Result<bool> {
    Ok(self.require(id).await?.temporary)
  }

  /// Length in characters for a `CLOB` and bytes for a `BLOB`.
  pub async fn get_length(&mut self, id: u64) -> Result<i64> {
    let value = self.require(id).await?;
    i64::try_from(value.length()).map_err(|_| Error::builtin(ORA_INVALID_ARGUMENT, "LOB too long"))
  }

  /// One-based substring with a character or byte count.
  pub async fn substr(&mut self, id: u64, amount: i64, offset: i64) -> Result<OwnedPart> {
    let value = self.require(id).await?;
    let amount = checked_amount(amount)?;
    if amount > MAX_CHUNK_BYTES {
      return Err(Error::builtin(
        ORA_INVALID_ARGUMENT,
        "read chunk exceeds the size limit",
      ));
    }
    let offset = checked_offset(offset)?;
    match value.kind {
      LobKind::Blob => {
        let start = offset.saturating_sub(1).min(value.data.len());
        let end = start.saturating_add(amount).min(value.data.len());
        Ok(OwnedPart::Raw(
          value.data.get(start..end).unwrap_or(&[]).to_vec(),
        ))
      }
      LobKind::Clob => {
        let text = value.as_text();
        let part: String = text.chars().skip(offset - 1).take(amount).collect();
        Ok(OwnedPart::Text(part))
      }
    }
  }

  /// One-based position of `needle` inside the LOB, or `0` when absent.
  pub async fn instr(&mut self, id: u64, needle: &OwnedPart, offset: i64, nth: i64) -> Result<i64> {
    let value = self.require(id).await?;
    let offset = checked_offset(offset)?;
    let nth = usize::try_from(nth.max(1)).unwrap_or(1);
    match (value.kind, needle) {
      (LobKind::Clob, OwnedPart::Text(needle)) => {
        let text = value.as_text();
        let tail: String = text.chars().skip(offset - 1).collect();
        let position = nth_match(&tail, needle, nth);
        Ok(position.map_or(0, |pos| {
          let prefix: String = tail.chars().take(pos).collect();
          (offset + prefix.chars().count()) as i64
        }))
      }
      (LobKind::Blob, OwnedPart::Raw(needle)) => {
        let start = offset.saturating_sub(1).min(value.data.len());
        let position = nth_match_bytes(&value.data[start..], needle, nth);
        Ok(position.map_or(0, |pos| (start + pos + 1) as i64))
      }
      _ => Err(Error::builtin(
        ORA_INVALID_ARGUMENT,
        "LOB and pattern kinds differ",
      )),
    }
  }

  /// Appends a whole source LOB to a destination LOB.
  pub async fn append(&mut self, dest: u64, src: u64) -> Result<()> {
    let source = self.require(src).await?;
    let mut target = self.require(dest).await?;
    target.append_value(&source)?;
    self.store.store(dest, target).await
  }

  /// Overwrites `amount` characters or bytes starting at one-based `offset`.
  pub async fn write(&mut self, id: u64, amount: i64, offset: i64, part: &OwnedPart) -> Result<()> {
    let mut value = self.require(id).await?;
    let amount = checked_amount(amount)?;
    let offset = checked_offset(offset)?;
    let chunk = part.as_raw(value.kind)?;
    if chunk.len() > MAX_CHUNK_BYTES {
      return Err(Error::builtin(
        ORA_INVALID_ARGUMENT,
        "WRITE chunk exceeds the size limit",
      ));
    }
    match value.kind {
      LobKind::Clob => {
        let text = String::from_utf8_lossy(&chunk);
        let chunk_li: Vec<char> = text.chars().take(amount).collect();
        let mut char_li: Vec<char> = value.as_text().chars().collect();
        let start = offset - 1;
        let end = start.saturating_add(chunk_li.len());
        if end > MAX_LOB_BYTES {
          return Err(Error::builtin(
            ORA_INVALID_ARGUMENT,
            "LOB payload exceeds the size limit",
          ));
        }
        if char_li.len() < end {
          char_li.resize(end, ' ');
        }
        for (index, ch) in chunk_li.into_iter().enumerate() {
          if let Some(slot) = char_li.get_mut(start.saturating_add(index)) {
            *slot = ch;
          }
        }
        let data = char_li.into_iter().collect::<String>().into_bytes();
        value.replace(data)?;
      }
      LobKind::Blob => {
        let take = chunk.len().min(amount);
        let mut data = value.data.clone();
        pad_to(
          &mut data,
          LobKind::Blob,
          offset.saturating_sub(1).saturating_add(take),
        )?;
        let start = offset - 1;
        let end = start.saturating_add(take);
        if end > data.len() {
          pad_to(&mut data, LobKind::Blob, end)?;
        }
        if let Some(slot) = data.get_mut(start..end) {
          slot.copy_from_slice(chunk.get(..take).unwrap_or(&chunk));
        }
        value.replace(data)?;
      }
    }
    self.store.store(id, value).await
  }

  /// Appends one chunk to a LOB.
  pub async fn write_append(&mut self, id: u64, amount: i64, part: &OwnedPart) -> Result<()> {
    let mut value = self.require(id).await?;
    let amount = checked_amount(amount)?;
    let chunk = part.as_raw(value.kind)?;
    if chunk.len() > MAX_CHUNK_BYTES {
      return Err(Error::builtin(
        ORA_INVALID_ARGUMENT,
        "WRITEAPPEND chunk exceeds the size limit",
      ));
    }
    let (take_byte, add_chars) = match value.kind {
      LobKind::Blob => {
        let take = chunk.len().min(amount);
        (take, take)
      }
      LobKind::Clob => {
        let text = String::from_utf8_lossy(&chunk);
        let prefix: String = text.chars().take(amount).collect();
        (prefix.len(), prefix.chars().count())
      }
    };
    let bytes = chunk.get(..take_byte).unwrap_or(&chunk);
    value.push_bytes(bytes, add_chars)?;
    self.store.store(id, value).await
  }

  /// Reads up to `amount` characters or bytes from one-based `offset`.
  pub async fn read(&mut self, id: u64, amount: i64, offset: i64) -> Result<OwnedPart> {
    self.substr(id, amount, offset).await
  }

  /// Replaces a range with spaces (CLOB) or zero bytes (BLOB).
  pub async fn erase(&mut self, id: u64, amount: i64, offset: i64) -> Result<()> {
    let part = fill_part(self.require(id).await?.kind, amount)?;
    self.write(id, amount, offset, &part).await
  }

  /// Truncates a LOB to `new_len` characters or bytes.
  pub async fn trim(&mut self, id: u64, new_len: i64) -> Result<()> {
    let mut value = self.require(id).await?;
    let new_len = checked_amount(new_len)?;
    let data = match value.kind {
      LobKind::Blob => {
        let end = new_len.min(value.data.len());
        value.data.get(..end).unwrap_or(&[]).to_vec()
      }
      LobKind::Clob => {
        let text = value.as_text();
        text.chars().take(new_len).collect::<String>().into_bytes()
      }
    };
    value.replace(data)?;
    self.store.store(id, value).await
  }

  /// Compares two LOBs over `amount` characters or bytes.
  pub async fn compare(
    &mut self,
    left: u64,
    right: u64,
    amount: i64,
    left_offset: i64,
    right_offset: i64,
  ) -> Result<i64> {
    let left_part = self.window_part(left, amount, left_offset).await?;
    let right_part = self.window_part(right, amount, right_offset).await?;
    Ok(match (left_part, right_part) {
      (OwnedPart::Text(left), OwnedPart::Text(right)) => {
        left.as_str().cmp(right.as_str()).ordinal()
      }
      (OwnedPart::Raw(left), OwnedPart::Raw(right)) => left.cmp(&right).ordinal(),
      _ => {
        return Err(Error::builtin(
          ORA_INVALID_ARGUMENT,
          "LOB and comparison kinds differ",
        ));
      }
    })
  }

  /// Cuts a comparison window, clamping the request to the remaining length.
  async fn window_part(&mut self, id: u64, amount: i64, offset: i64) -> Result<OwnedPart> {
    let total = self.get_length(id).await?;
    let offset = checked_offset(offset)?;
    let consumed = i64::try_from(offset.saturating_sub(1)).unwrap_or(i64::MAX);
    let remaining = total.saturating_sub(consumed).max(0);
    let take = amount.min(remaining).min(MAX_CHUNK_BYTES as i64);
    self
      .substr(
        id,
        take,
        i64::try_from(offset)
          .map_err(|_| Error::builtin(ORA_INVALID_ARGUMENT, "offset overflow"))?,
      )
      .await
  }

  async fn require(&mut self, id: u64) -> Result<LobValue> {
    self
      .store
      .load(id)
      .await?
      .ok_or_else(|| Error::builtin(ORA_INVALID_LOB, "invalid LOB locator"))
  }
}

/// Counts characters exactly as `as_text` would decode the payload.
fn char_count(kind: LobKind, data: &[u8]) -> usize {
  match kind {
    LobKind::Clob => String::from_utf8_lossy(data).chars().count(),
    LobKind::Blob => data.len(),
  }
}

/// One LOB fragment returned by `SUBSTR`, `READ` or `COLUMN_VALUE`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OwnedPart {
  /// `CLOB` fragment.
  Text(String),
  /// `BLOB` fragment.
  Raw(Vec<u8>),
}

impl OwnedPart {
  /// Encodes the fragment as its kind-specific bytes.
  pub fn as_raw(&self, kind: LobKind) -> Result<Vec<u8>> {
    match (kind, self) {
      (LobKind::Clob, Self::Text(value)) => Ok(value.as_bytes().to_vec()),
      (LobKind::Blob, Self::Raw(value)) => Ok(value.clone()),
      _ => Err(Error::builtin(
        ORA_INVALID_ARGUMENT,
        "LOB and fragment kinds differ",
      )),
    }
  }
}

fn locator_of(id: u64) -> Result<i64> {
  i64::try_from(id).map_err(|_| Error::builtin(ORA_INVALID_LOB, "LOB locator overflow"))
}

fn checked_amount(raw: i64) -> Result<usize> {
  usize::try_from(raw).map_err(|_| Error::builtin(ORA_INVALID_ARGUMENT, "amount is out of range"))
}

fn checked_offset(raw: i64) -> Result<usize> {
  if raw < 1 {
    return Err(Error::builtin(
      ORA_INVALID_ARGUMENT,
      "offset is out of range",
    ));
  }
  usize::try_from(raw).map_err(|_| Error::builtin(ORA_INVALID_ARGUMENT, "offset is out of range"))
}

fn fill_part(kind: LobKind, amount: i64) -> Result<OwnedPart> {
  let amount = checked_amount(amount)?;
  if amount > MAX_CHUNK_BYTES {
    return Err(Error::builtin(
      ORA_INVALID_ARGUMENT,
      "ERASE chunk exceeds the size limit",
    ));
  }
  match kind {
    LobKind::Clob => Ok(OwnedPart::Text(" ".repeat(amount))),
    LobKind::Blob => Ok(OwnedPart::Raw(vec![0; amount])),
  }
}

fn pad_to(data: &mut Vec<u8>, kind: LobKind, len: usize) -> Result<()> {
  if data.len() >= len {
    return Ok(());
  }
  if len > MAX_LOB_BYTES {
    return Err(Error::builtin(
      ORA_INVALID_ARGUMENT,
      "LOB payload exceeds the size limit",
    ));
  }
  let fill = match kind {
    LobKind::Clob => b' ',
    LobKind::Blob => 0,
  };
  data.resize(len, fill);
  Ok(())
}

fn nth_match(haystack: &str, needle: &str, nth: usize) -> Option<usize> {
  if needle.is_empty() {
    return None;
  }
  let mut found = 0;
  for (index, _) in haystack.match_indices(needle) {
    found += 1;
    if found == nth {
      return Some(haystack.get(..index)?.chars().count());
    }
  }
  None
}

fn nth_match_bytes(haystack: &[u8], needle: &[u8], nth: usize) -> Option<usize> {
  if needle.is_empty() || needle.len() > haystack.len() {
    return None;
  }
  let mut found = 0;
  for (index, window) in haystack.windows(needle.len()).enumerate() {
    if window == needle {
      found += 1;
      if found == nth {
        return Some(index);
      }
    }
  }
  None
}

/// `Ordering` to the `-1/0/1` integer Oracle returns.
trait OrderingOrdinal {
  fn ordinal(self) -> i64;
}

impl OrderingOrdinal for Ordering {
  fn ordinal(self) -> i64 {
    match self {
      Ordering::Less => -1,
      Ordering::Equal => 0,
      Ordering::Greater => 1,
    }
  }
}
