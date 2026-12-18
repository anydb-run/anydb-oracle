//! Oracle `DATE` and `TIMESTAMP` binary formats.

use crate::{Error, Result};

/// Oracle date with one-second resolution.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct OracleDate {
  /// Gregorian year.
  pub year: i32,
  /// Month from 1 to 12.
  pub month: u8,
  /// Day from 1 to 31.
  pub day: u8,
  /// Hour from 0 to 23.
  pub hour: u8,
  /// Minute from 0 to 59.
  pub minute: u8,
  /// Second from 0 to 59.
  pub second: u8,
}

impl OracleDate {
  /// Wire length of an Oracle `DATE`.
  pub const WIRE_LEN: usize = 7;

  /// Encodes the date into seven bytes.
  ///
  /// # Errors
  ///
  /// Returns [`Error::BadDate`] when a field is outside the Oracle range.
  pub fn encode(&self) -> Result<[u8; Self::WIRE_LEN]> {
    if self.year < -4712 || self.month == 0 || self.month > 12 || self.day == 0 || self.day > 31 {
      return Err(Error::BadDate("date field out of range"));
    }
    if self.hour > 23 || self.minute > 59 || self.second > 59 {
      return Err(Error::BadDate("time field out of range"));
    }
    let century = self.year / 100;
    let year = self.year % 100;
    if century + 100 < 0 || century + 100 > 255 {
      return Err(Error::BadDate("year out of range"));
    }
    Ok([
      (century + 100) as u8,
      (year + 100) as u8,
      self.month,
      self.day,
      self.hour + 1,
      self.minute + 1,
      self.second + 1,
    ])
  }

  /// Decodes seven bytes into a date.
  ///
  /// # Errors
  ///
  /// Returns [`Error::BadDate`] when a field is outside the Oracle range.
  pub fn decode(buf: &[u8]) -> Result<Self> {
    let raw = buf
      .get(..Self::WIRE_LEN)
      .ok_or(Error::BadDate("date truncated"))?;
    if raw[2] == 0 || raw[2] > 12 || raw[3] == 0 || raw[3] > 31 {
      return Err(Error::BadDate("date field out of range"));
    }
    if raw[4] == 0 || raw[4] > 24 || raw[5] == 0 || raw[5] > 60 || raw[6] == 0 || raw[6] > 60 {
      return Err(Error::BadDate("time field out of range"));
    }
    Ok(Self {
      year: i32::from(raw[0]) * 100 + i32::from(raw[1]) - 10_100,
      month: raw[2],
      day: raw[3],
      hour: raw[4] - 1,
      minute: raw[5] - 1,
      second: raw[6] - 1,
    })
  }
}

/// Oracle timestamp with nanosecond resolution.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct OracleTimestamp {
  /// Date part.
  pub date: OracleDate,
  /// Fractional second in nanoseconds.
  pub nanosecond: u32,
}

impl OracleTimestamp {
  /// Wire length of an Oracle `TIMESTAMP`.
  pub const WIRE_LEN: usize = 11;

  /// Encodes the timestamp into eleven bytes.
  ///
  /// # Errors
  ///
  /// Returns [`Error::BadDate`] when the date part is out of range or the
  /// fractional second exceeds one second.
  pub fn encode(&self) -> Result<[u8; Self::WIRE_LEN]> {
    if self.nanosecond >= 1_000_000_000 {
      return Err(Error::BadDate("fractional second out of range"));
    }
    let date = self.date.encode()?;
    let mut out = [0_u8; Self::WIRE_LEN];
    out[..OracleDate::WIRE_LEN].copy_from_slice(&date);
    out[OracleDate::WIRE_LEN..].copy_from_slice(&self.nanosecond.to_be_bytes());
    Ok(out)
  }

  /// Decodes eleven bytes into a timestamp.
  ///
  /// # Errors
  ///
  /// Returns [`Error::BadDate`] when the input is short or the fields are out
  /// of range.
  pub fn decode(buf: &[u8]) -> Result<Self> {
    let raw = buf
      .get(..Self::WIRE_LEN)
      .ok_or(Error::BadDate("timestamp truncated"))?;
    let date = OracleDate::decode(raw)?;
    let mut frac = [0_u8; 4];
    frac.copy_from_slice(&raw[OracleDate::WIRE_LEN..]);
    let nanosecond = u32::from_be_bytes(frac);
    if nanosecond >= 1_000_000_000 {
      return Err(Error::BadDate("fractional second out of range"));
    }
    Ok(Self { date, nanosecond })
  }
}
