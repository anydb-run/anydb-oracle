//! Oracle PL/SQL token scanner.
//!
//! The scanning state machine lives in [`anydb_sql_ir::lex_util`]; this module
//! keeps only the PL/SQL token classes, the PL/SQL symbol configuration and the
//! mapping from shared raw tokens onto native diagnostics.

use anydb_sql_ir::{Error as AnydbSqlIrError, lex_util};

use crate::{Result, error::Error};

/// Maximum accepted PL/SQL source length in bytes.
pub const MAX_INPUT_BYTES: usize = lex_util::DEFAULT_MAX_INPUT_BYTES;

/// Maximum token count accepted for one compilation unit.
pub const MAX_TOKEN_CNT: usize = lex_util::DEFAULT_MAX_TOKEN_CNT;

/// Lexical class of one token.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TokenKind {
  /// Bare word: keyword or unquoted identifier.
  Word,
  /// Double-quoted identifier whose case is preserved.
  Quoted,
  /// Single-quoted literal whose body still carries doubled quotes.
  Str,
  /// Alternative-quoted literal whose body is already literal text.
  QStr,
  /// Numeric literal.
  Number,
  /// Punctuation or operator.
  Symbol,
  /// End of the compilation unit.
  Eof,
}

/// One scanned token with its absolute byte span.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Token<'a> {
  /// Lexical class.
  pub(crate) kind: TokenKind,
  /// Token text: source slice for words and numbers, decoded body for strings
  /// and quoted identifiers, symbol spelling for punctuation.
  pub(crate) text: &'a str,
  /// Byte offset of the first token byte.
  pub(crate) pos: usize,
  /// Byte offset one past the last token byte.
  pub(crate) end: usize,
}

/// Scans `src` into tokens terminated by [`TokenKind::Eof`].
pub(crate) fn tokenize(src: &str) -> Result<Vec<Token<'_>>> {
  let raw_li = lex_util::tokenize(src, &lex_util::ORACLE_PLSQL).map_err(map_error)?;
  Ok(
    raw_li
      .into_iter()
      .map(|raw| Token {
        kind: kind_of(raw.kind),
        text: raw.text,
        pos: raw.pos,
        end: raw.end,
      })
      .collect(),
  )
}

/// Maps one shared raw token class onto the PL/SQL token class.
fn kind_of(kind: lex_util::RawKind) -> TokenKind {
  match kind {
    lex_util::RawKind::Word => TokenKind::Word,
    lex_util::RawKind::Quoted => TokenKind::Quoted,
    lex_util::RawKind::Str | lex_util::RawKind::Param => TokenKind::Str,
    lex_util::RawKind::AltStr => TokenKind::QStr,
    lex_util::RawKind::Number => TokenKind::Number,
    lex_util::RawKind::Symbol => TokenKind::Symbol,
    lex_util::RawKind::Eof => TokenKind::Eof,
  }
}

/// Maps one shared lexical failure onto a native PL/SQL diagnostic.
fn map_error(err: anydb_sql_ir::Error) -> Error {
  match err {
    AnydbSqlIrError::Syntax { message, .. } if message.contains("token stream") => {
      Error::Limit { kind: "token" }
    }
    AnydbSqlIrError::Syntax { message, .. } if message.contains("input limit") => Error::Limit {
      kind: "source byte",
    },
    AnydbSqlIrError::Syntax { offset, message } => Error::Parse { offset, message },
    other => Error::Parse {
      offset: 0,
      message: other.to_string(),
    },
  }
}

/// Collapses a doubled quote inside a quoted body.
pub(crate) fn decode_quoted(raw: &str) -> String {
  lex_util::decode_doubled(raw, '"', false)
}

/// Collapses a doubled quote inside a string literal body.
pub(crate) fn decode_string(raw: &str) -> String {
  lex_util::decode_doubled(raw, '\'', false)
}
