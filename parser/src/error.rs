use core::result;
use std::borrow::Cow;

use anydb_oracle_err::Error as OracleError;
use anydb_sql_ir::Error as IrError;
use thiserror::Error;

/// Oracle parser failure.
#[derive(Debug, Error)]
pub enum ParseError {
  /// Shared Oracle diagnostic propagated from a lower layer.
  #[error(transparent)]
  Db(#[from] OracleError),
  /// Lexical or grammatical failure with its byte offset in the script.
  #[error("syntax error at byte {offset}: {message}")]
  Syntax {
    /// Byte offset of the offending token.
    offset: usize,
    /// Human-readable detail.
    message: String,
  },
  /// The statement is valid but this front end does not implement it yet.
  #[error("Oracle front end does not implement: {0}")]
  NotImplemented(String),
}

impl From<IrError> for ParseError {
  fn from(err: IrError) -> Self {
    match err {
      IrError::Unsupported(feature) => Self::NotImplemented(feature.into_owned()),
      IrError::Syntax { offset, message } => Self::Syntax { offset, message },
      IrError::InvalidIdent(message) | IrError::InvalidLiteral(message) => {
        Self::Syntax { offset: 0, message }
      }
      other => Self::Db(diagnose(&other)),
    }
  }
}

/// Maps one shared IR failure onto a native Oracle diagnostic.
fn diagnose(err: &IrError) -> OracleError {
  match err {
    IrError::EmptyInput => OracleError::Native {
      code: "ORA-00900",
      vendor_errno: 900,
      message: Cow::Borrowed("invalid SQL statement"),
    },
    IrError::DepthLimitExceeded => OracleError::Native {
      code: "ORA-00036",
      vendor_errno: 36,
      message: Cow::Borrowed("maximum number of recursive SQL levels exceeded"),
    },
    _ => OracleError::Native {
      code: "ORA-00933",
      vendor_errno: 933,
      message: Cow::Borrowed("SQL command not properly ended"),
    },
  }
}

/// Result alias carrying [`enum@ParseError`].
pub type Result<T> = result::Result<T, ParseError>;
