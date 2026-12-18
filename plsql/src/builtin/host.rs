//! `RoutineHostSpi` adapter that dispatches Oracle built-in packages.
//!
//! A typed host operation never reaches the surrounding SQL engine when it
//! names a `DBMS_*` or `UTL_*` routine. Procedure statements arrive as
//! `CALL <name>(...)`, function calls as [`anydb_sql_vm::HostOp::Call`], and
//! `OUT`-parameter calls as the multi-value execution form. The adapter
//! evaluates the package, keeps its session state, and delegates every other
//! operation to the wrapped host unchanged.

use anydb_base::{LeaseOwnerId, OwnedDatum};
use anydb_sql_vm::{
  Diagnostic, Error as VmError, HostOp, Result as VmResult, RoutineCursorSpi, RoutineHostSpi,
  SqlState,
};

use super::{
  dispatch,
  dynsql::DbmsSql,
  lob::{DbmsLob, LobKind, LobStore, OwnedPart},
  lock::{DEFAULT_TIMEOUT_SECS, DbmsLock, LockMode, LockStore, LockTarget},
  output::DbmsOutput,
  random::{DbmsRandom, StringOpt},
  raw,
  value::{any_text, arg, conversion, int_arg, int_arg_or, raw_datum, text, text_arg, text_array},
};
use crate::{Error, Result};

/// Cursor type that can also carry one host-computed scalar row.
///
/// A built-in function has no SQL plan behind it, so the adapter asks the
/// surrounding host for a cursor over one in-memory row. The host's
/// `close_cursor` must accept such a cursor as well. This keeps the adapter
/// independent of the cursor representation, which belongs to the engine.
pub trait ScalarCursorSpi: RoutineCursorSpi {
  /// Builds a forward-only cursor over one row of values.
  fn from_scalar_row(row_li: Vec<OwnedDatum>) -> Self;
}

/// Session state of every built-in package plus the wrapped SQL host.
pub struct BuiltinHost<H: RoutineHostSpi, L: LockStore, B: LobStore> {
  inner: H,
  output: DbmsOutput,
  lob: DbmsLob<B>,
  sql: DbmsSql,
  lock: DbmsLock<L>,
  random: DbmsRandom,
}

impl<H, L, B> BuiltinHost<H, L, B>
where
  H: RoutineHostSpi,
  H::Cursor: ScalarCursorSpi,
  L: LockStore,
  B: LobStore,
{
  /// Wraps one SQL host with an explicit lease owner.
  pub fn with_owner(inner: H, lock: L, lob: B, owner_id: LeaseOwnerId) -> Self {
    Self {
      inner,
      output: DbmsOutput::new(),
      lob: DbmsLob::new(lob),
      sql: DbmsSql::new(),
      lock: DbmsLock::new(lock, owner_id),
      random: DbmsRandom::new(),
    }
  }

  /// Wrapped SQL host.
  pub const fn inner(&self) -> &H {
    &self.inner
  }

  /// Mutably borrows the wrapped SQL host.
  pub fn inner_mut(&mut self) -> &mut H {
    &mut self.inner
  }

  /// Consumes the adapter and returns the wrapped host.
  pub fn into_inner(self) -> H {
    self.inner
  }

  /// `DBMS_OUTPUT` state.
  pub const fn output(&self) -> &DbmsOutput {
    &self.output
  }

  /// Mutably borrows the `DBMS_OUTPUT` state.
  pub fn output_mut(&mut self) -> &mut DbmsOutput {
    &mut self.output
  }

  /// `DBMS_LOB` state.
  pub const fn lob(&self) -> &DbmsLob<B> {
    &self.lob
  }

  /// Mutably borrows the `DBMS_LOB` state.
  pub fn lob_mut(&mut self) -> &mut DbmsLob<B> {
    &mut self.lob
  }

  /// `DBMS_SQL` state.
  pub const fn sql(&self) -> &DbmsSql {
    &self.sql
  }

  /// Mutably borrows the `DBMS_SQL` state.
  pub fn sql_mut(&mut self) -> &mut DbmsSql {
    &mut self.sql
  }

  /// Splits the dynamic cursor table from the wrapped SQL host.
  pub fn sql_host(&mut self) -> (&mut DbmsSql, &mut H) {
    (&mut self.sql, &mut self.inner)
  }

  /// `DBMS_LOCK` state.
  pub const fn lock(&self) -> &DbmsLock<L> {
    &self.lock
  }

  /// Mutably borrows the `DBMS_LOCK` state.
  pub fn lock_mut(&mut self) -> &mut DbmsLock<L> {
    &mut self.lock
  }

  /// `DBMS_RANDOM` state.
  pub const fn random(&self) -> &DbmsRandom {
    &self.random
  }

  /// Mutably borrows the `DBMS_RANDOM` state.
  pub fn random_mut(&mut self) -> &mut DbmsRandom {
    &mut self.random
  }

  async fn call_func(&mut self, name: &str, arg_li: &[OwnedDatum]) -> Result<Option<OwnedDatum>> {
    let normalized = dispatch::normalize(name);
    let value = match normalized.as_str() {
      "DBMS_OUTPUT.GET_LINE" => match self.output.get_line() {
        Some(line) => text(line),
        None => OwnedDatum::Null,
      },
      "DBMS_OUTPUT.GET_LINES" => {
        let count = usize::try_from(int_arg_or(arg_li, 0, 0)?).unwrap_or(0);
        let line_li = self.output.get_line_batch(count);
        text_array(&line_li)?
      }
      "DBMS_LOB.GETLENGTH" => OwnedDatum::Int8(self.lob.get_length(locator(arg_li, 0)?).await?),
      "DBMS_LOB.SUBSTR" => {
        let amount = int_arg(arg_li, 1)?;
        if amount <= 0 {
          OwnedDatum::Null
        } else {
          let part = self
            .lob
            .substr(locator(arg_li, 0)?, amount, int_arg(arg_li, 2)?)
            .await?;
          part_datum(part)
        }
      }
      "DBMS_LOB.INSTR" => {
        let needle = part_of(arg(arg_li, 1))?;
        OwnedDatum::Int8(
          self
            .lob
            .instr(
              locator(arg_li, 0)?,
              &needle,
              int_arg_or(arg_li, 2, 1)?,
              int_arg_or(arg_li, 3, 1)?,
            )
            .await?,
        )
      }
      "DBMS_LOB.COMPARE" => OwnedDatum::Int8(
        self
          .lob
          .compare(
            locator(arg_li, 0)?,
            locator(arg_li, 1)?,
            int_arg_or(arg_li, 2, i64::MAX)?,
            int_arg_or(arg_li, 3, 1)?,
            int_arg_or(arg_li, 4, 1)?,
          )
          .await?,
      ),
      "DBMS_LOB.ISTEMPORARY" => OwnedDatum::Bool(self.lob.is_temporary(locator(arg_li, 0)?).await?),
      "DBMS_SQL.OPEN_CURSOR" => OwnedDatum::Int8(self.sql.open_cursor()?),
      "DBMS_SQL.IS_OPEN" => OwnedDatum::Bool(self.sql.is_open(int_arg(arg_li, 0)?)),
      "DBMS_SQL.EXECUTE" => OwnedDatum::Int8(
        self
          .sql
          .execute(&mut self.inner, int_arg(arg_li, 0)?)
          .await?,
      ),
      "DBMS_SQL.EXECUTE_AND_FETCH" => OwnedDatum::Int8(
        self
          .sql
          .execute_and_fetch(
            &mut self.inner,
            int_arg(arg_li, 0)?,
            int_arg_or(arg_li, 1, 0)? != 0,
          )
          .await?,
      ),
      "DBMS_SQL.FETCH_ROWS" => OwnedDatum::Int8(self.sql.fetch(int_arg(arg_li, 0)?)?),
      "DBMS_LOCK.REQUEST" => OwnedDatum::Int8(
        self
          .lock
          .request(
            &lock_target(arg(arg_li, 0))?,
            lock_mode(arg_li, 1)?,
            timeout_ms(arg_li)?,
            bool_arg(arg_li, 3, false)?,
          )
          .await?,
      ),
      "DBMS_LOCK.CONVERT" => OwnedDatum::Int8(
        self
          .lock
          .convert(
            &lock_target(arg(arg_li, 0))?,
            lock_mode(arg_li, 1)?,
            timeout_ms(arg_li)?,
          )
          .await?,
      ),
      "DBMS_LOCK.RELEASE" => {
        OwnedDatum::Int8(self.lock.release(&lock_target(arg(arg_li, 0))?).await?)
      }
      "DBMS_RANDOM.VALUE" => OwnedDatum::Float8(
        self
          .random
          .value(float_opt(arg_li, 0), float_opt(arg_li, 1))?,
      ),
      "DBMS_RANDOM.NORMAL" => OwnedDatum::Float8(self.random.normal()),
      "DBMS_RANDOM.STRING" => {
        let opt = StringOpt::parse(text_arg(arg_li, 0)?)?;
        let len = usize::try_from(int_arg(arg_li, 1)?)
          .map_err(|_| conversion("DBMS_RANDOM.STRING length is invalid"))?;
        text(self.random.string(opt, len)?)
      }
      name if name.starts_with("UTL_RAW.") => raw_func(name, arg_li)?,
      _ => return Ok(None),
    };
    Ok(Some(value))
  }

  async fn call_proc(&mut self, name: &str, arg_li: &[OwnedDatum]) -> Result<bool> {
    let normalized = dispatch::normalize(name);
    let handled = match normalized.as_str() {
      "DBMS_OUTPUT.ENABLE" => {
        let size = match arg(arg_li, 0) {
          OwnedDatum::Null => None,
          _ => Some(int_arg(arg_li, 0)?),
        };
        self.output.enable(size)?;
        true
      }
      "DBMS_OUTPUT.DISABLE" => {
        self.output.disable();
        true
      }
      "DBMS_OUTPUT.PUT" => {
        let value = any_text(arg(arg_li, 0))?;
        self.output.put(&value)?;
        true
      }
      "DBMS_OUTPUT.PUT_LINE" => {
        let value = any_text(arg(arg_li, 0))?;
        self.output.put_line(&value)?;
        true
      }
      "DBMS_OUTPUT.NEW_LINE" => {
        let count = usize::try_from(int_arg_or(arg_li, 0, 1)?).unwrap_or(1);
        self.output.new_line(count)?;
        true
      }
      "DBMS_LOB.FREETEMPORARY" => {
        self.lob.free_temporary(locator(arg_li, 0)?).await?;
        true
      }
      "DBMS_LOB.APPEND" => {
        self
          .lob
          .append(locator(arg_li, 0)?, locator(arg_li, 1)?)
          .await?;
        true
      }
      "DBMS_LOB.WRITE" => {
        let part = part_of(arg(arg_li, 3))?;
        self
          .lob
          .write(
            locator(arg_li, 0)?,
            int_arg(arg_li, 1)?,
            int_arg(arg_li, 2)?,
            &part,
          )
          .await?;
        true
      }
      "DBMS_LOB.WRITEAPPEND" => {
        let part = part_of(arg(arg_li, 2))?;
        self
          .lob
          .write_append(locator(arg_li, 0)?, int_arg(arg_li, 1)?, &part)
          .await?;
        true
      }
      "DBMS_LOB.ERASE" => {
        self
          .lob
          .erase(
            locator(arg_li, 0)?,
            int_arg(arg_li, 1)?,
            int_arg(arg_li, 2)?,
          )
          .await?;
        true
      }
      "DBMS_LOB.TRIM" => {
        self
          .lob
          .trim(locator(arg_li, 0)?, int_arg(arg_li, 1)?)
          .await?;
        true
      }
      "DBMS_SQL.PARSE" => {
        self.sql.parse(int_arg(arg_li, 0)?, text_arg(arg_li, 1)?)?;
        true
      }
      "DBMS_SQL.BIND_VARIABLE" => {
        self.sql.bind_variable(
          int_arg(arg_li, 0)?,
          text_arg(arg_li, 1)?,
          arg(arg_li, 2).clone(),
        )?;
        true
      }
      "DBMS_SQL.DEFINE_COLUMN" => {
        self
          .sql
          .define_column(int_arg(arg_li, 0)?, int_arg(arg_li, 1)?)?;
        true
      }
      "DBMS_SQL.CLOSE_CURSOR" => {
        self.sql.close_cursor(int_arg(arg_li, 0)?)?;
        true
      }
      "DBMS_LOCK.SLEEP" => {
        self.lock.sleep_seconds(float_arg(arg_li, 0)?).await?;
        true
      }
      "DBMS_RANDOM.SEED" => {
        match arg(arg_li, 0) {
          OwnedDatum::Text(value) => self.random.seed_text(value.as_str()),
          value => self.random.seed(int_arg_value(value)? as u64),
        }
        true
      }
      "DBMS_RANDOM.INITIALIZE" => {
        let seed = match arg(arg_li, 0) {
          OwnedDatum::Null => None,
          value => Some(int_arg_value(value)? as u64),
        };
        self.random.initialize(seed);
        true
      }
      "DBMS_RANDOM.TERMINATE" => {
        self.random.terminate();
        true
      }
      _ => false,
    };
    Ok(handled)
  }

  async fn call_out(
    &mut self,
    name: &str,
    arg_li: &[OwnedDatum],
  ) -> Result<Option<Vec<OwnedDatum>>> {
    let normalized = dispatch::normalize(name);
    let out_li = match normalized.as_str() {
      "DBMS_OUTPUT.GET_LINE" => match self.output.get_line() {
        Some(line) => vec![text(line), OwnedDatum::Int8(0)],
        None => vec![OwnedDatum::Null, OwnedDatum::Int8(1)],
      },
      "DBMS_OUTPUT.GET_LINES" => {
        let count = usize::try_from(int_arg_or(arg_li, 1, 0)?).unwrap_or(0);
        let line_li = self.output.get_line_batch(count);
        let actual = i64::try_from(line_li.len()).unwrap_or(i64::MAX);
        vec![text_array(&line_li)?, OwnedDatum::Int8(actual)]
      }
      "DBMS_LOB.CREATETEMPORARY" => {
        let kind = lob_kind(arg_li);
        vec![OwnedDatum::Int8(self.lob.create_temporary(kind).await?)]
      }
      "DBMS_LOB.READ" => {
        let part = self
          .lob
          .read(
            locator(arg_li, 0)?,
            int_arg(arg_li, 1)?,
            int_arg(arg_li, 2)?,
          )
          .await?;
        let amount = match &part {
          OwnedPart::Text(value) => value.chars().count(),
          OwnedPart::Raw(value) => value.len(),
        };
        vec![
          OwnedDatum::Int8(i64::try_from(amount).unwrap_or(i64::MAX)),
          part_datum(part),
        ]
      }
      "DBMS_SQL.COLUMN_VALUE" => {
        vec![
          self
            .sql
            .column_value(int_arg(arg_li, 0)?, int_arg(arg_li, 1)?)?,
        ]
      }
      "DBMS_LOCK.ALLOCATE_UNIQUE" => {
        let handle = self.lock.allocate_unique(text_arg(arg_li, 0)?)?;
        vec![text(handle)]
      }
      _ => return Ok(None),
    };
    Ok(Some(out_li))
  }
}

impl<H, L, B> RoutineHostSpi for BuiltinHost<H, L, B>
where
  H: RoutineHostSpi,
  H::Cursor: ScalarCursorSpi,
  L: LockStore,
  B: LobStore,
{
  type Cursor = H::Cursor;
  type Plan = H::Plan;

  async fn prepare(&mut self, sql: &str, arg_li: &[OwnedDatum]) -> VmResult<Self::Plan> {
    self.inner.prepare(sql, arg_li).await
  }

  async fn exec_plan(&mut self, plan: &Self::Plan) -> VmResult<u64> {
    self.inner.exec_plan(plan).await
  }

  async fn open_cursor_plan(&mut self, plan: Self::Plan) -> VmResult<Self::Cursor> {
    self.inner.open_cursor_plan(plan).await
  }

  async fn exec_sql(&mut self, sql: &str, arg_li: &[OwnedDatum]) -> VmResult<u64> {
    if let Some(name) = dispatch::call_name(sql)
      && dispatch::is_package(&name)
    {
      if self.call_proc(&name, arg_li).await.map_err(vm_error)? {
        return Ok(0);
      }
      if self
        .call_func(&name, arg_li)
        .await
        .map_err(vm_error)?
        .is_some()
      {
        return Ok(0);
      }
      return Err(vm_error(unsupported(&name)));
    }
    self.inner.exec_sql(sql, arg_li).await
  }

  async fn open_cursor(&mut self, sql: &str, arg_li: &[OwnedDatum]) -> VmResult<Self::Cursor> {
    self.inner.open_cursor(sql, arg_li).await
  }

  async fn close_cursor(&mut self, cursor: Self::Cursor) -> VmResult<()> {
    self.inner.close_cursor(cursor).await
  }

  async fn eval_host_op(&mut self, op: &HostOp, arg_li: &[OwnedDatum]) -> VmResult<OwnedDatum> {
    if let HostOp::Call {
      name,
      has_out: false,
    } = op
      && dispatch::is_package(name.as_str())
    {
      return self
        .call_func(name.as_str(), arg_li)
        .await
        .map_err(vm_error)?
        .ok_or_else(|| vm_error(unsupported(name.as_str())));
    }
    self.inner.eval_host_op(op, arg_li).await
  }

  async fn exec_host_op(
    &mut self,
    op: &HostOp,
    arg_li: &[OwnedDatum],
  ) -> VmResult<Vec<OwnedDatum>> {
    if let HostOp::Call {
      name,
      has_out: true,
    } = op
      && dispatch::is_package(name.as_str())
    {
      return self
        .call_out(name.as_str(), arg_li)
        .await
        .map_err(vm_error)?
        .ok_or_else(|| vm_error(unsupported(name.as_str())));
    }
    self.inner.exec_host_op(op, arg_li).await
  }

  async fn push_savepoint(&mut self) -> VmResult<()> {
    self.inner.push_savepoint().await
  }

  async fn release_savepoint(&mut self) -> VmResult<()> {
    self.inner.release_savepoint().await
  }

  async fn rollback_savepoint(&mut self) -> VmResult<()> {
    self.inner.rollback_savepoint().await
  }

  fn savepoint_depth(&self) -> usize {
    self.inner.savepoint_depth()
  }

  async fn commit(&mut self) -> VmResult<()> {
    self.inner.commit().await?;
    self.lock.release_on_commit_grants().await.map_err(vm_error)
  }

  async fn rollback(&mut self) -> VmResult<()> {
    self.inner.rollback().await?;
    self.lock.release_on_commit_grants().await.map_err(vm_error)
  }

  async fn emit_notice(&mut self, diagnostic: Diagnostic) -> VmResult<()> {
    self.inner.emit_notice(diagnostic).await
  }

  async fn checkpoint(&mut self) -> VmResult<()> {
    self.inner.checkpoint().await
  }
}

fn vm_error(err: Error) -> VmError {
  VmError::host(Diagnostic::new(
    SqlState::ORACLE_PROGRAM_ERROR,
    err.to_string().as_str(),
  ))
}

fn unsupported(name: &str) -> Error {
  Error::builtin(900, format!("unsupported package routine {name}"))
}

fn locator(arg_li: &[OwnedDatum], index: usize) -> Result<u64> {
  let raw = int_arg(arg_li, index)?;
  u64::try_from(raw).map_err(|_| Error::builtin(22_275, "invalid LOB locator"))
}

fn part_of(value: &OwnedDatum) -> Result<OwnedPart> {
  match value {
    OwnedDatum::Text(inner) => Ok(OwnedPart::Text(inner.as_str().to_owned())),
    OwnedDatum::Bytea(inner) => Ok(OwnedPart::Raw(inner.as_slice().to_vec())),
    OwnedDatum::Null => Err(conversion("NULL is not a LOB fragment")),
    _ => Err(conversion("value is not a LOB fragment")),
  }
}

fn part_datum(part: OwnedPart) -> OwnedDatum {
  match part {
    OwnedPart::Text(value) => text(value),
    OwnedPart::Raw(value) => raw_datum(value),
  }
}

fn lob_kind(arg_li: &[OwnedDatum]) -> LobKind {
  match arg_li.last() {
    Some(OwnedDatum::Text(value)) if value.eq_ignore_ascii_case("BLOB") => LobKind::Blob,
    Some(OwnedDatum::Bytea(_)) => LobKind::Blob,
    _ => LobKind::Clob,
  }
}

fn float_arg(arg_li: &[OwnedDatum], index: usize) -> Result<f64> {
  match arg(arg_li, index) {
    OwnedDatum::Float4(value) => Ok(f64::from(*value)),
    OwnedDatum::Float8(value) => Ok(*value),
    value => Ok(int_arg_value(value)? as f64),
  }
}

fn float_opt(arg_li: &[OwnedDatum], index: usize) -> Option<f64> {
  match arg(arg_li, index) {
    OwnedDatum::Null => None,
    value => match value {
      OwnedDatum::Float4(inner) => Some(f64::from(*inner)),
      OwnedDatum::Float8(inner) => Some(*inner),
      other => int_arg_value(other).ok().map(|raw| raw as f64),
    },
  }
}

fn int_arg_value(value: &OwnedDatum) -> Result<i64> {
  match value {
    OwnedDatum::Int1(inner) => Ok(i64::from(*inner)),
    OwnedDatum::Int2(inner) => Ok(i64::from(*inner)),
    OwnedDatum::Int4(inner) => Ok(i64::from(*inner)),
    OwnedDatum::Int8(inner) => Ok(*inner),
    OwnedDatum::Uint1(inner) => Ok(i64::from(*inner)),
    OwnedDatum::Uint2(inner) => Ok(i64::from(*inner)),
    OwnedDatum::Uint4(inner) => Ok(i64::from(*inner)),
    OwnedDatum::Uint8(inner) => i64::try_from(*inner).map_err(|_| conversion("number overflow")),
    OwnedDatum::Float4(inner) if inner.is_finite() => Ok(*inner as i64),
    OwnedDatum::Float8(inner) if inner.is_finite() => Ok(*inner as i64),
    _ => Err(conversion("value is not a number")),
  }
}

fn lock_target(value: &OwnedDatum) -> Result<LockTarget> {
  match value {
    OwnedDatum::Text(inner) => Ok(LockTarget::Handle(inner.as_str().to_owned())),
    other => Ok(LockTarget::Id(int_arg_value(other)?)),
  }
}

fn lock_mode(arg_li: &[OwnedDatum], index: usize) -> Result<LockMode> {
  let raw = int_arg_or(arg_li, index, LockMode::Exclusive.as_raw())?;
  LockMode::from_raw(raw).ok_or_else(|| conversion("invalid lock mode"))
}

/// Converts the Oracle seconds timeout to the package's millisecond budget.
fn timeout_ms(arg_li: &[OwnedDatum]) -> Result<i64> {
  let seconds = int_arg_or(arg_li, 2, DEFAULT_TIMEOUT_SECS)?;
  Ok(seconds.saturating_mul(1_000))
}

fn bool_arg(arg_li: &[OwnedDatum], index: usize, fallback: bool) -> Result<bool> {
  match arg(arg_li, index) {
    OwnedDatum::Null => Ok(fallback),
    OwnedDatum::Bool(value) => Ok(*value),
    value => Ok(int_arg_value(value)? != 0),
  }
}

fn raw_func(name: &str, arg_li: &[OwnedDatum]) -> Result<OwnedDatum> {
  let value = match name {
    "UTL_RAW.CAST_TO_RAW" => raw::cast_to_raw(arg(arg_li, 0))?,
    "UTL_RAW.CAST_TO_VARCHAR2" => raw::cast_to_varchar2(arg(arg_li, 0))?,
    "UTL_RAW.CONCAT" => raw::concat(arg(arg_li, 0), arg(arg_li, 1))?,
    "UTL_RAW.LENGTH" => raw::length(arg(arg_li, 0))?,
    "UTL_RAW.SUBSTR" => {
      let pos = int_arg(arg_li, 1)?;
      let len = match arg(arg_li, 2) {
        OwnedDatum::Null => None,
        _ => Some(int_arg(arg_li, 2)?),
      };
      raw::substr(arg(arg_li, 0), pos, len)?
    }
    "UTL_RAW.BIT_AND" => raw::bit_and(arg(arg_li, 0), arg(arg_li, 1))?,
    "UTL_RAW.BIT_OR" => raw::bit_or(arg(arg_li, 0), arg(arg_li, 1))?,
    "UTL_RAW.BIT_XOR" => raw::bit_xor(arg(arg_li, 0), arg(arg_li, 1))?,
    "UTL_RAW.BIT_COMPLEMENT" => raw::bit_complement(arg(arg_li, 0))?,
    "UTL_RAW.COMPARE" => {
      let pad = int_arg_or(arg_li, 2, 0)?;
      let pad = u8::try_from(pad & 0xff).unwrap_or(0);
      raw::compare(arg(arg_li, 0), arg(arg_li, 1), Some(pad))?
    }
    "UTL_RAW.REVERSE" => raw::reverse(arg(arg_li, 0))?,
    "UTL_RAW.COPIES" => raw::repeat(arg(arg_li, 0), int_arg(arg_li, 1)?)?,
    "UTL_RAW.CAST_FROM_BINARY_INTEGER" => raw::cast_from_binary_integer(arg(arg_li, 0))?,
    "UTL_RAW.CAST_TO_BINARY_INTEGER" => raw::cast_to_binary_integer(arg(arg_li, 0))?,
    _ => {
      return Err(Error::builtin(
        900,
        format!("unsupported package routine {name}"),
      ));
    }
  };
  Ok(value)
}
