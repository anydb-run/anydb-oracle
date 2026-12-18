//! Execute, re-execute and fetch requests.
//!
//! `OALL8` is not a TTC opcode. Parsing, binding, executing and fetching are
//! expressed by [`TNS_FUNC_EXECUTE`], [`TNS_FUNC_REEXECUTE`] and
//! [`TNS_FUNC_REEXECUTE_AND_FETCH`] together with the `TNS_EXEC_OPTION_*`
//! flags.

use crate::{
  Error, Reader, Result, TNS_MAX_LONG_LENGTH, Writer,
  ttc::{
    function::{TtcFunction, read_function_header, write_function_header},
    kind::TNS_MSG_TYPE_ROW_DATA,
  },
};

/// Parse the statement.
pub const TNS_EXEC_OPTION_PARSE: u32 = 0x01;
/// Bind input variables.
pub const TNS_EXEC_OPTION_BIND: u32 = 0x08;
/// Define output variables.
pub const TNS_EXEC_OPTION_DEFINE: u32 = 0x10;
/// Execute the statement.
pub const TNS_EXEC_OPTION_EXECUTE: u32 = 0x20;
/// Fetch rows.
pub const TNS_EXEC_OPTION_FETCH: u32 = 0x40;
/// Commit after executing.
pub const TNS_EXEC_OPTION_COMMIT: u32 = 0x100;
/// Commit during a re-execute.
pub const TNS_EXEC_OPTION_COMMIT_REEXECUTE: u32 = 0x1;
/// The statement has PL/SQL binds.
pub const TNS_EXEC_OPTION_PLSQL_BIND: u32 = 0x400;
/// The statement is not PL/SQL.
pub const TNS_EXEC_OPTION_NOT_PLSQL: u32 = 0x8000;
/// Describe the select list.
pub const TNS_EXEC_OPTION_DESCRIBE: u32 = 0x20000;
/// Do not use compressed fetch.
pub const TNS_EXEC_OPTION_NO_COMPRESSED_FETCH: u32 = 0x40000;
/// Collect batch errors.
pub const TNS_EXEC_OPTION_BATCH_ERRORS: u32 = 0x80000;

/// Return row counts for array DML.
pub const TNS_EXEC_FLAGS_DML_ROWCOUNTS: u32 = 0x4000;
/// The statement produces an implicit result set.
pub const TNS_EXEC_FLAGS_IMPLICIT_RESULTSET: u32 = 0x8000;
/// Do not cancel when the cursor reaches end of file.
pub const TNS_EXEC_FLAGS_NO_CANCEL_ON_EOF: u32 = 0x80;
/// The cursor is scrollable.
pub const TNS_EXEC_FLAGS_SCROLLABLE: u32 = 0x02;

/// Number of entries in the `al8i4` integer array.
pub const AL8I4_LEN: u32 = 13;
/// Default TTC field version used by this codec.
pub const TTC_FIELD_VERSION: u8 = 24;

/// One row of bind values in wire order.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BindRow<'a> {
  /// Column values, `None` for SQL NULL.
  pub column_li: Vec<Option<&'a [u8]>>,
}

impl<'a> BindRow<'a> {
  /// Builds a bind row.
  #[inline]
  #[must_use]
  pub fn new(column_li: Vec<Option<&'a [u8]>>) -> Self {
    Self { column_li }
  }
}

/// One execute, re-execute or fetch request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecuteRequest<'a> {
  /// Called function.
  pub function: TtcFunction,
  /// Execute option flags.
  pub options: u32,
  /// Cursor identifier.
  pub cursor_id: u32,
  /// Statement text, sent only on a fresh parse.
  pub sql: Option<&'a [u8]>,
  /// Number of iterations.
  pub num_iters: u32,
  /// Number of executions.
  pub num_execs: u32,
  /// Whether the statement returns rows.
  pub is_query: bool,
  /// Execute flag word.
  pub exec_flags: u32,
  /// Fetch orientation.
  pub fetch_orientation: u32,
  /// Fetch position.
  pub fetch_pos: u32,
  /// Registration identifier.
  pub registration_id: u64,
  /// Bind rows in execution order.
  pub bind_row_li: Vec<BindRow<'a>>,
  /// Packet sequence number.
  pub seq_num: u8,
}

impl<'a> ExecuteRequest<'a> {
  /// Builds a request that parses, binds, executes and fetches `sql`.
  #[must_use]
  pub fn new(sql: &'a [u8]) -> Self {
    Self {
      function: TtcFunction::EXECUTE,
      options: TNS_EXEC_OPTION_PARSE
        | TNS_EXEC_OPTION_BIND
        | TNS_EXEC_OPTION_EXECUTE
        | TNS_EXEC_OPTION_FETCH
        | TNS_EXEC_OPTION_NOT_PLSQL,
      cursor_id: 0,
      sql: Some(sql),
      num_iters: 1,
      num_execs: 1,
      is_query: true,
      exec_flags: 0,
      fetch_orientation: 0,
      fetch_pos: 0,
      registration_id: 0,
      bind_row_li: Vec::new(),
      seq_num: 1,
    }
  }

  /// Appends the request to `out`.
  ///
  /// # Errors
  ///
  /// Returns [`Error::TtcFieldTooLarge`] when a bind value cannot fit its
  /// short length, or a truncation failure when a field is too large.
  pub fn encode_into(&self, out: &mut Vec<u8>) -> Result<()> {
    write_function_header(out, self.function, self.seq_num, 0);
    if self.function == TtcFunction::EXECUTE {
      self.encode_execute(out)
    } else {
      self.encode_reexecute(out)
    }
  }

  fn encode_execute(&self, out: &mut Vec<u8>) -> Result<()> {
    let sql = self.sql.unwrap_or(&[]);
    let mut buf = vec![0_u8; 512 + sql.len()];
    let mut writer = Writer::new(&mut buf);
    writer.put_ub4(self.options)?;
    writer.put_ub4(self.cursor_id)?;
    let sql_len = u32::try_from(sql.len()).map_err(|_| Error::TtcFieldTooLarge(sql.len()))?;
    if self.cursor_id == 0 {
      writer.put_u8(1)?;
      writer.put_ub4(sql_len)?;
    } else {
      writer.put_u8(0)?;
      writer.put_ub4(0)?;
    }
    writer.put_u8(1)?;
    writer.put_ub4(AL8I4_LEN)?;
    writer.put_u8(0)?;
    writer.put_u8(0)?;
    writer.put_ub4(0)?;
    writer.put_ub4(self.num_iters)?;
    writer.put_ub4(TNS_MAX_LONG_LENGTH)?;
    let column_cnt = self
      .bind_row_li
      .first()
      .map_or(0, |row| row.column_li.len());
    let num_params = u32::try_from(column_cnt).map_err(|_| Error::TtcFieldTooLarge(column_cnt))?;
    if num_params == 0 {
      writer.put_u8(0)?;
      writer.put_ub4(0)?;
    } else {
      writer.put_u8(1)?;
      writer.put_ub4(num_params)?;
    }
    for _ in 0..5 {
      writer.put_u8(0)?;
    }
    writer.put_u8(0)?;
    writer.put_ub4(0)?;
    writer.put_ub4(self.registration_id as u32)?;
    writer.put_u8(0)?;
    writer.put_u8(1)?;
    writer.put_u8(0)?;
    writer.put_ub4(0)?;
    writer.put_u8(0)?;
    writer.put_ub4(0)?;
    writer.put_ub4((self.registration_id >> 32) as u32)?;
    writer.put_u8(0)?;
    writer.put_ub4(0)?;
    writer.put_u8(0)?;
    writer.put_u8(0)?;
    writer.put_ub4(0)?;
    writer.put_u8(0)?;
    writer.put_ub4(0)?;
    writer.put_u8(0)?;
    writer.put_u8(0)?;
    writer.put_ub4(0)?;
    if self.cursor_id == 0 {
      writer.put_bytes_with_length(sql)?;
      writer.put_ub4(1)?;
    } else {
      writer.put_ub4(0)?;
    }
    let exec_count = if self.is_query {
      if self.cursor_id == 0 {
        0
      } else {
        self.num_iters
      }
    } else {
      self.num_execs
    };
    writer.put_ub4(exec_count)?;
    for _ in 0..6 {
      writer.put_ub4(0)?;
    }
    writer.put_ub4(u32::from(self.is_query))?;
    writer.put_ub4(0)?;
    writer.put_ub4(self.exec_flags)?;
    writer.put_ub4(self.fetch_orientation)?;
    writer.put_ub4(self.fetch_pos)?;
    writer.put_ub4(0)?;
    let used = writer.finish();
    out.extend_from_slice(&buf[..used]);
    for row in &self.bind_row_li {
      for column in &row.column_li {
        put_column(out, *column)?;
      }
    }
    Ok(())
  }

  fn encode_reexecute(&self, out: &mut Vec<u8>) -> Result<()> {
    let mut buf = vec![0_u8; 64];
    let mut writer = Writer::new(&mut buf);
    writer.put_ub4(self.cursor_id)?;
    let num_iters = if self.function == TtcFunction::REEXECUTE_AND_FETCH {
      self.num_iters
    } else {
      self.num_execs
    };
    writer.put_ub4(num_iters)?;
    let options_1 = if self.function == TtcFunction::REEXECUTE_AND_FETCH {
      TNS_EXEC_OPTION_EXECUTE
    } else {
      0
    };
    writer.put_ub4(options_1)?;
    writer.put_ub4(0)?;
    let used = writer.finish();
    out.extend_from_slice(&buf[..used]);
    for row in &self.bind_row_li {
      out.push(TNS_MSG_TYPE_ROW_DATA);
      for column in &row.column_li {
        put_column(out, *column)?;
      }
    }
    Ok(())
  }

  /// Decodes one execute or re-execute message.
  ///
  /// # Errors
  ///
  /// Returns [`Error::BadPacketType`] for another message, [`Error::BadFunction`]
  /// for a non-execute opcode, or a truncation and framing failure.
  pub fn decode(buf: &'a [u8]) -> Result<(Self, usize)> {
    let (function, seq_num, _token, head) = read_function_header(buf)?;
    if !function.is_execute() {
      return Err(Error::BadFunction(function.as_u8()));
    }
    let mut reader = Reader::new(&buf[head..]);
    if function == TtcFunction::EXECUTE {
      let (mut request, consumed) = Self::decode_execute(&mut reader, seq_num)?;
      request.function = function;
      Ok((request, head + consumed))
    } else {
      let cursor_id = reader.get_ub4()?;
      let num_iters = reader.get_ub4()?;
      let _options_1 = reader.get_ub4()?;
      let _options_2 = reader.get_ub4()?;
      let mut bind_row_li = Vec::new();
      while !reader.is_empty() {
        let kind = reader.get_u8()?;
        if kind != TNS_MSG_TYPE_ROW_DATA {
          return Err(Error::BadPacketType(kind));
        }
        bind_row_li.push(BindRow::new(Vec::new()));
      }
      Ok((
        Self {
          function,
          options: 0,
          cursor_id,
          sql: None,
          num_iters,
          num_execs: num_iters,
          is_query: function == TtcFunction::REEXECUTE_AND_FETCH,
          exec_flags: 0,
          fetch_orientation: 0,
          fetch_pos: 0,
          registration_id: 0,
          bind_row_li,
          seq_num,
        },
        head + reader.position(),
      ))
    }
  }

  fn decode_execute(reader: &mut Reader<'a>, seq_num: u8) -> Result<(Self, usize)> {
    let options = reader.get_ub4()?;
    let cursor_id = reader.get_ub4()?;
    let pointer = reader.get_u8()?;
    let sql_len = reader.get_ub4()?;
    reader.get_u8()?;
    let al8i4_len = reader.get_ub4()?;
    if al8i4_len != AL8I4_LEN {
      return Err(Error::MalformedPacket("unexpected al8i4 length"));
    }
    reader.get_u8()?;
    reader.get_u8()?;
    reader.get_ub4()?;
    let num_iters = reader.get_ub4()?;
    reader.get_ub4()?;
    reader.get_u8()?;
    let num_params = reader.get_ub4()?;
    for _ in 0..5 {
      reader.get_u8()?;
    }
    reader.get_u8()?;
    reader.get_ub4()?;
    let registration_id_lsb = reader.get_ub4()?;
    reader.get_u8()?;
    reader.get_u8()?;
    reader.get_u8()?;
    reader.get_ub4()?;
    reader.get_u8()?;
    reader.get_ub4()?;
    let registration_id_msb = reader.get_ub4()?;
    reader.get_u8()?;
    reader.get_ub4()?;
    reader.get_u8()?;
    reader.get_u8()?;
    reader.get_ub4()?;
    reader.get_u8()?;
    reader.get_ub4()?;
    reader.get_u8()?;
    reader.get_u8()?;
    reader.get_ub4()?;
    let sql = if pointer == 1 {
      Some(reader.get_bytes_with_length()?)
    } else {
      let _ = sql_len;
      None
    };
    let parsed = reader.get_ub4()?;
    let exec_count = reader.get_ub4()?;
    for _ in 0..6 {
      reader.get_ub4()?;
    }
    let is_query = reader.get_ub4()? != 0;
    reader.get_ub4()?;
    let exec_flags = reader.get_ub4()?;
    let fetch_orientation = reader.get_ub4()?;
    let fetch_pos = reader.get_ub4()?;
    reader.get_ub4()?;
    let _ = (parsed, exec_count);
    let mut bind_row_li = Vec::new();
    if num_params > 0 {
      let mut row = BindRow::default();
      while row.column_li.len() < num_params as usize && !reader.is_empty() {
        row.column_li.push(Some(reader.get_bytes_with_length()?));
      }
      bind_row_li.push(row);
    }
    Ok((
      Self {
        function: TtcFunction::EXECUTE,
        options,
        cursor_id,
        sql,
        num_iters,
        num_execs: exec_count,
        is_query,
        exec_flags,
        fetch_orientation,
        fetch_pos,
        registration_id: (u64::from(registration_id_msb) << 32) | u64::from(registration_id_lsb),
        bind_row_li,
        seq_num,
      },
      reader.position(),
    ))
  }
}

fn put_column(out: &mut Vec<u8>, value: Option<&[u8]>) -> Result<()> {
  match value {
    Some(bytes) => {
      let len = u8::try_from(bytes.len()).map_err(|_| Error::TtcFieldTooLarge(bytes.len()))?;
      out.push(len);
      out.extend_from_slice(bytes);
    }
    None => out.push(0),
  }
  Ok(())
}
