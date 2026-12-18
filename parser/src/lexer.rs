//! Oracle token scanner.
//!
//! The scanning state machine lives in [`anydb_sql_ir::lex_util`]; this module
//! keeps only the Oracle SQL token classes and the mapping from the shared raw
//! tokens. `q'...'`/`nq'...'` alternative quotes, national `n'...'` literals,
//! `:bind` parameters, numeric suffix forms and nested comments all come from
//! the shared scanner.

use anydb_sql_ir::{Result as IrResult, lex_util};

/// Lexical class of one token.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TokenKind {
  /// Bare word: keyword or unquoted identifier.
  Word,
  /// Double-quoted identifier whose case is preserved.
  Quoted,
  /// Single-quoted literal whose body still carries doubled quotes.
  Str,
  /// Alternative-quoted literal whose body is already literal.
  AltStr,
  /// Numeric literal, optionally suffixed with `f`/`d`.
  Number,
  /// Punctuation or operator.
  Symbol,
  /// `:name` or `:1` host bind parameter.
  Param,
  /// End of the script.
  Eof,
}

/// One scanned token with its absolute byte offset in the script.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Token<'a> {
  /// Lexical class.
  pub(crate) kind: TokenKind,
  /// Token text or decoded body.
  pub(crate) text: &'a str,
  /// Byte offset of the first token byte.
  pub(crate) pos: usize,
}

/// Scans `src` into tokens terminated by [`TokenKind::Eof`].
///
/// # Errors
///
/// Returns a syntax error for an oversized script, an oversized token stream,
/// an unterminated quoted form, an unterminated block comment or an unexpected
/// character.
pub(crate) fn tokenize(src: &str) -> IrResult<Vec<Token<'_>>> {
  let raw_li = lex_util::tokenize(src, &lex_util::ORACLE_SQL)?;
  Ok(
    raw_li
      .into_iter()
      .map(|raw| Token {
        kind: kind_of(raw.kind),
        text: raw.text,
        pos: raw.pos,
      })
      .collect(),
  )
}

/// Maps one shared raw token class onto the Oracle SQL token class.
fn kind_of(kind: lex_util::RawKind) -> TokenKind {
  match kind {
    lex_util::RawKind::Word => TokenKind::Word,
    lex_util::RawKind::Quoted => TokenKind::Quoted,
    lex_util::RawKind::Str => TokenKind::Str,
    lex_util::RawKind::AltStr => TokenKind::AltStr,
    lex_util::RawKind::Number => TokenKind::Number,
    lex_util::RawKind::Symbol => TokenKind::Symbol,
    lex_util::RawKind::Param => TokenKind::Param,
    lex_util::RawKind::Eof => TokenKind::Eof,
  }
}

/// Decodes a quoted identifier body, collapsing doubled quotes.
pub(crate) fn decode_quoted(raw: &str) -> String {
  lex_util::decode_doubled(raw, '"', false)
}

/// Decodes an ordinary string literal body, collapsing doubled quotes.
pub(crate) fn decode_string(raw: &str) -> String {
  lex_util::decode_doubled(raw, '\'', false)
}
