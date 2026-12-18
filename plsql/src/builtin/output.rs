//! `DBMS_OUTPUT` session buffer.
//!
//! Oracle bounds the buffer in bytes and reports an overflow only when a
//! message would cross the limit. The buffer stays disabled until `ENABLE`,
//! and writes are silently dropped while it is disabled.

use crate::{Error, Result};

/// Oracle's default buffer size in bytes.
pub const DEFAULT_BUFFER_BYTES: usize = 20_000;

/// Hard safety cap on an `ENABLE(size)` request.
pub const MAX_BUFFER_BYTES: usize = 1 << 20;

/// Oracle overflow error code.
const ORA_BUFFER_OVERFLOW: u32 = 20_000;

/// One session's `DBMS_OUTPUT` state.
#[derive(Debug, Clone)]
pub struct DbmsOutput {
  enabled: bool,
  limit: usize,
  buf: String,
}

impl Default for DbmsOutput {
  fn default() -> Self {
    Self::new()
  }
}

impl DbmsOutput {
  /// Creates a disabled buffer with the default limit.
  #[must_use]
  pub fn new() -> Self {
    Self {
      enabled: false,
      limit: DEFAULT_BUFFER_BYTES,
      buf: String::new(),
    }
  }

  /// Whether writes are captured.
  #[must_use]
  pub const fn is_enabled(&self) -> bool {
    self.enabled
  }

  /// Current byte limit.
  #[must_use]
  pub const fn limit(&self) -> usize {
    self.limit
  }

  /// Number of buffered bytes.
  #[must_use]
  pub fn len(&self) -> usize {
    self.buf.len()
  }

  /// Whether the buffer is empty.
  #[must_use]
  pub fn is_empty(&self) -> bool {
    self.buf.is_empty()
  }

  /// Current buffer contents without draining.
  #[must_use]
  pub fn contents(&self) -> &str {
    &self.buf
  }

  /// Enables output with an optional size, rejecting a non-positive or
  /// oversized request.
  pub fn enable(&mut self, size: Option<i64>) -> Result<()> {
    let limit = match size {
      None => DEFAULT_BUFFER_BYTES,
      Some(raw) => {
        let requested =
          usize::try_from(raw).map_err(|_| Error::builtin(ORA_BUFFER_OVERFLOW, "invalid size"))?;
        if requested == 0 || requested > MAX_BUFFER_BYTES {
          return Err(Error::builtin(
            ORA_BUFFER_OVERFLOW,
            "ORU-10027: invalid buffer size",
          ));
        }
        requested
      }
    };
    self.enabled = true;
    self.limit = limit;
    Ok(())
  }

  /// Disables output and releases the buffered bytes.
  pub fn disable(&mut self) {
    self.enabled = false;
    self.buf.clear();
  }

  /// Appends text without a line terminator.
  pub fn put(&mut self, value: &str) -> Result<()> {
    if !self.enabled {
      return Ok(());
    }
    self.append(value)
  }

  /// Appends text followed by one newline.
  pub fn put_line(&mut self, value: &str) -> Result<()> {
    if !self.enabled {
      return Ok(());
    }
    let extra = value.len().saturating_add(1);
    if self.buf.len().saturating_add(extra) > self.limit {
      return Err(self.overflow());
    }
    self.buf.push_str(value);
    self.buf.push('\n');
    Ok(())
  }

  /// Appends `cnt` newlines, defaulting to one.
  pub fn new_line(&mut self, cnt: usize) -> Result<()> {
    if !self.enabled {
      return Ok(());
    }
    if self.buf.len().saturating_add(cnt) > self.limit {
      return Err(self.overflow());
    }
    for _ in 0..cnt {
      self.buf.push('\n');
    }
    Ok(())
  }

  /// Removes and returns one complete line, or `None` when the buffer holds
  /// no terminator yet.
  pub fn get_line(&mut self) -> Option<String> {
    let end = self.buf.find('\n')?;
    let line = self.buf[..end].to_owned();
    self.buf.drain(..=end);
    Some(line)
  }

  /// Removes up to `count` complete lines.
  pub fn get_line_batch(&mut self, count: usize) -> Vec<String> {
    let mut line_li = Vec::new();
    while line_li.len() < count {
      let Some(line) = self.get_line() else {
        break;
      };
      line_li.push(line);
    }
    line_li
  }

  fn append(&mut self, value: &str) -> Result<()> {
    if self.buf.len().saturating_add(value.len()) > self.limit {
      return Err(self.overflow());
    }
    self.buf.push_str(value);
    Ok(())
  }

  fn overflow(&self) -> Error {
    Error::builtin(
      ORA_BUFFER_OVERFLOW,
      format!("ORU-10027: buffer overflow, limit of {} bytes", self.limit),
    )
  }
}
