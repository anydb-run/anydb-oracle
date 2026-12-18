use core::result;

use anydb_oracle_err::{Error as OracleError, format_ora_code, lookup_ora};
use anydb_sql_vm::Error as VmError;
use thiserror::Error;

/// Oracle PL/SQL front-end failure.
#[derive(Debug, Error)]
pub enum Error {
  /// Native Oracle diagnostic propagated from a lower layer.
  #[error(transparent)]
  Db(#[from] OracleError),
  /// The shared routine VM rejected a lowered program.
  #[error(transparent)]
  Vm(#[from] VmError),
  /// Malformed PL/SQL source at a byte offset.
  #[error("PL/SQL syntax error at byte {offset}: {message}")]
  Parse {
    /// Byte offset of the offending token.
    offset: usize,
    /// Human-readable reason.
    message: String,
  },
  /// The source or token stream exceeds the configured bound.
  #[error("PL/SQL source exceeds the {kind} limit")]
  Limit {
    /// Which bound was exceeded.
    kind: &'static str,
  },
  /// The program nests deeper than [`crate::MAX_PARSE_DEPTH`].
  #[error("PL/SQL nesting exceeds the depth limit")]
  DepthLimit,
  /// The program contains a construct the shared VM cannot express yet.
  #[error("PL/SQL construct is not supported: {0}")]
  Unsupported(&'static str),
  /// One name is declared twice in the same lexical scope.
  #[error("duplicate PL/SQL name `{0}`")]
  DuplicateName(String),
  /// One referenced name has no declaration in scope.
  #[error("undefined PL/SQL name `{0}`")]
  UndefinedName(String),
  /// One referenced cursor has no declaration in scope.
  #[error("undefined PL/SQL cursor `{0}`")]
  UndefinedCursor(String),
  /// `RAISE_APPLICATION_ERROR` received a code outside -20999..=-20000.
  #[error("error number argument to raise_application_error is out of range")]
  InvalidErrorNumber,
  /// A generated diagnostic carried a malformed SQLSTATE.
  #[error("invalid SQLSTATE `{0}`")]
  InvalidSqlState(String),
  /// Serialized package state is truncated or internally inconsistent.
  #[error("corrupt package state: {0}")]
  StateCorrupt(&'static str),
  /// Serialized package state exceeds a decode bound.
  #[error("package state exceeds the {0} limit")]
  StateTooLarge(&'static str),
  /// A package state carries a datum kind the codec does not encode.
  #[error("package state does not encode this datum kind")]
  StateDatum,
  /// A caller supplied the wrong number of routine arguments.
  #[error("routine expects {want} arguments but received {got}")]
  ArgCount {
    /// Supplied argument count.
    got: usize,
    /// Declared input parameter count.
    want: usize,
  },
  /// A native Oracle diagnostic raised by a built-in package.
  #[error("ORA-{code:05}: {message}")]
  Builtin {
    /// Numeric `ORA` code.
    code: u32,
    /// Diagnostic message without the code prefix.
    message: String,
  },
  /// A trigger tried to assign `:NEW` outside a `BEFORE ... FOR EACH ROW` body.
  #[error("cannot change NEW values for this trigger type")]
  TriggerNewImmutable,
  /// A trigger tried to assign an `:OLD` field.
  #[error("cannot change the value of an OLD reference")]
  TriggerOldImmutable,
  /// A statement-level trigger referenced `:NEW` or `:OLD`.
  #[error("NEW and OLD references are not valid in a statement-level trigger")]
  TriggerRowRefStatement,
  /// A trigger body used a `:NEW`/`:OLD` reference outside a trigger.
  #[error("NEW and OLD references are only valid inside a trigger")]
  TriggerRefOutside,
}

impl Error {
  /// Builds one malformed-SQLSTATE failure.
  pub(crate) fn invalid_sqlstate(code: &str) -> Self {
    Self::InvalidSqlState(code.to_owned())
  }

  /// Builds one built-in package diagnostic.
  pub(crate) fn builtin(code: u32, message: impl Into<String>) -> Self {
    Self::Builtin {
      code,
      message: message.into(),
    }
  }

  /// Canonical `ORA-xxxxx` code a client would observe for this failure.
  ///
  /// The return type is a static string so callers can use it without
  /// allocating. A built-in code outside the catalogue shares the canonical
  /// spelling of its family; use [`Self::ora_code_text`] when the exact
  /// numeric spelling matters.
  #[must_use]
  pub fn ora_code(&self) -> &'static str {
    match self {
      Self::Db(err) => err.diag().code,
      Self::InvalidErrorNumber => "ORA-21000",
      Self::Parse { .. } | Self::Limit { .. } | Self::DepthLimit | Self::DuplicateName(_) => {
        "ORA-06550"
      }
      Self::Unsupported(_) => "ORA-00900",
      Self::UndefinedName(_) | Self::UndefinedCursor(_) => "ORA-00904",
      Self::Vm(_)
      | Self::InvalidSqlState(_)
      | Self::StateCorrupt(_)
      | Self::StateTooLarge(_)
      | Self::StateDatum => "ORA-06502",
      Self::ArgCount { .. } => "ORA-06553",
      Self::Builtin { code, .. } => builtin_ora_code(*code),
      Self::TriggerNewImmutable => "ORA-04084",
      Self::TriggerOldImmutable => "ORA-04085",
      Self::TriggerRowRefStatement => "ORA-04082",
      Self::TriggerRefOutside => "ORA-06550",
    }
  }

  /// Fully spelled `ORA-xxxxx` code, including a non-catalogue built-in code.
  #[must_use]
  pub fn ora_code_text(&self) -> String {
    match self {
      Self::Builtin { code, .. } => format_ora_code(*code),
      _ => self.ora_code().to_owned(),
    }
  }
}

/// Canonical static code of one built-in package diagnostic.
fn builtin_ora_code(code: u32) -> &'static str {
  match code {
    20_000..=20_999 => "ORA-20000",
    21_560 => "ORA-21560",
    1_008 => "ORA-01008",
    22_275 => "ORA-22275",
    _ => lookup_ora(code).map_or("ORA-06502", |spec| spec.code),
  }
}

/// Result alias carrying [`enum@Error`].
pub type Result<T> = result::Result<T, Error>;
