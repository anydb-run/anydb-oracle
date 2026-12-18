//! Oracle large object locator.

use crate::{Error, Result};

/// Locator flags stored at byte one.
pub const TNS_LOB_LOC_FLAGS_BLOB: u8 = 0x01;
/// Locator flags stored at byte one.
pub const TNS_LOB_LOC_FLAGS_VALUE_BASED: u8 = 0x20;
/// Locator flags stored at byte one.
pub const TNS_LOB_LOC_FLAGS_ABSTRACT: u8 = 0x40;
/// Locator flags stored at byte two.
pub const TNS_LOB_LOC_FLAGS_INIT: u8 = 0x08;
/// Locator offset of the first flag byte.
pub const TNS_LOB_LOC_OFFSET_FLAG_1: usize = 4;
/// Locator offset of the fixed payload.
pub const TNS_LOB_LOC_FIXED_OFFSET: usize = 16;

/// One large object locator.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LobLocator<'a> {
  /// Raw locator bytes.
  pub raw: &'a [u8],
}

impl<'a> LobLocator<'a> {
  /// Wraps raw locator bytes.
  #[inline]
  #[must_use]
  pub const fn new(raw: &'a [u8]) -> Self {
    Self { raw }
  }

  /// Whether the locator points at a binary large object.
  #[must_use]
  pub fn is_blob(&self) -> bool {
    self
      .raw
      .get(TNS_LOB_LOC_OFFSET_FLAG_1)
      .is_some_and(|flags| flags & TNS_LOB_LOC_FLAGS_BLOB != 0)
  }

  /// Whether the locator is initialised.
  #[must_use]
  pub fn is_initialised(&self) -> bool {
    self
      .raw
      .get(TNS_LOB_LOC_OFFSET_FLAG_1 + 1)
      .is_some_and(|flags| flags & TNS_LOB_LOC_FLAGS_INIT != 0)
  }

  /// Parses the fixed locator fields.
  ///
  /// # Errors
  ///
  /// Returns [`crate::Error::BadTtcLength`] when the locator is shorter than
  /// the fixed payload.
  pub fn parse(&self) -> Result<LocatorInfo> {
    let raw = self
      .raw
      .get(..TNS_LOB_LOC_FIXED_OFFSET)
      .ok_or(Error::BadTtcLength)?;
    Ok(LocatorInfo {
      version: u16::from_be_bytes([raw[2], raw[3]]),
      is_blob: raw[TNS_LOB_LOC_OFFSET_FLAG_1] & TNS_LOB_LOC_FLAGS_BLOB != 0,
      is_initialised: raw[TNS_LOB_LOC_OFFSET_FLAG_1 + 1] & TNS_LOB_LOC_FLAGS_INIT != 0,
    })
  }
}

/// Decoded fixed locator fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocatorInfo {
  /// Locator version.
  pub version: u16,
  /// Whether the object is binary.
  pub is_blob: bool,
  /// Whether the locator is initialised.
  pub is_initialised: bool,
}
