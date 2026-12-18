//! TTC row data messages.
//!
//! Row data carries one value per selected column, each announced by a short
//! TTC length byte. The column count comes from the row header metadata, so
//! the decoder takes it as an argument instead of storing it on the wire.

use crate::{Error, Reader, Result, ttc::kind::TNS_MSG_TYPE_ROW_DATA};

/// One row of fetched values.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Row<'a> {
  /// Column values in wire order, `None` for SQL NULL.
  pub column_li: Vec<Option<&'a [u8]>>,
}

impl<'a> Row<'a> {
  /// Builds a row.
  #[inline]
  #[must_use]
  pub fn new(column_li: Vec<Option<&'a [u8]>>) -> Self {
    Self { column_li }
  }

  /// Appends this row as a TTC row data message.
  ///
  /// # Errors
  ///
  /// Returns [`Error::TtcFieldTooLarge`] when a value cannot fit its short
  /// length.
  pub fn encode_into(&self, out: &mut Vec<u8>) -> Result<()> {
    out.push(TNS_MSG_TYPE_ROW_DATA);
    for column in &self.column_li {
      match column {
        Some(value) => {
          let len = u8::try_from(value.len()).map_err(|_| Error::TtcFieldTooLarge(value.len()))?;
          out.push(len);
          out.extend_from_slice(value);
        }
        None => out.push(0),
      }
    }
    Ok(())
  }

  /// Decodes one row with a known column count.
  ///
  /// # Errors
  ///
  /// Returns [`Error::BadPacketType`] for another message or a truncation
  /// failure when a column is incomplete.
  pub fn decode(buf: &'a [u8], column_cnt: usize) -> Result<(Self, usize)> {
    let mut cursor = Reader::new(buf);
    let kind = cursor.get_u8()?;
    if kind != TNS_MSG_TYPE_ROW_DATA {
      return Err(Error::BadPacketType(kind));
    }
    let mut column_li = Vec::with_capacity(column_cnt);
    for _ in 0..column_cnt {
      let len = usize::from(cursor.get_u8()?);
      let value = if len == 0 {
        None
      } else {
        Some(cursor.get_bytes(len)?)
      };
      column_li.push(value);
    }
    Ok((Self { column_li }, cursor.position()))
  }
}

/// A sequence of rows returned by one fetch.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RowSet<'a> {
  /// Column count shared by every row.
  pub column_cnt: usize,
  /// Rows in fetch order.
  pub row_li: Vec<Row<'a>>,
}

impl<'a> RowSet<'a> {
  /// Builds a row set with an explicit column count.
  #[inline]
  #[must_use]
  pub fn new(column_cnt: usize, row_li: Vec<Row<'a>>) -> Self {
    Self { column_cnt, row_li }
  }

  /// Appends every row to `out`.
  ///
  /// # Errors
  ///
  /// Returns the failures of [`Row::encode_into`].
  pub fn encode_into(&self, out: &mut Vec<u8>) -> Result<()> {
    for row in &self.row_li {
      row.encode_into(out)?;
    }
    Ok(())
  }

  /// Decodes consecutive rows until `buf` is exhausted.
  ///
  /// # Errors
  ///
  /// Returns the failures of [`Row::decode`].
  pub fn decode(buf: &'a [u8], column_cnt: usize) -> Result<(Self, usize)> {
    let mut rest = buf;
    let mut row_li = Vec::new();
    while !rest.is_empty() {
      let (row, consumed) = Row::decode(rest, column_cnt)?;
      row_li.push(row);
      rest = &rest[consumed..];
    }
    Ok((Self { column_cnt, row_li }, buf.len()))
  }
}
