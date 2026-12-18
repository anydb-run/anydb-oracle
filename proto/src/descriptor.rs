//! Connect descriptor grammar parser.
//!
//! The parser turns the `(DESCRIPTION=(ADDRESS=...)(CONNECT_DATA=...))` text
//! into a small node tree and maps it onto [`ConnectDescriptor`]. Every value
//! borrows from the input, so parsing allocates only the node tree itself.

use core::str::from_utf8;

use crate::{
  Error, MAX_TNS_CONNECT_DATA, Result,
  connect::{Address, ConnectData},
};

/// Maximum nesting depth accepted by the descriptor parser.
///
/// The cap keeps adversarial `(A=(A=(A=...)))` payloads from exhausting the
/// stack while leaving room for every realistic descriptor shape.
const MAX_DESCRIPTOR_DEPTH: usize = 64;

/// Parsed connect descriptor.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ConnectDescriptor<'a> {
  /// Root description value, empty when the root carries only children.
  pub name: Option<&'a str>,
  /// Every `ADDRESS` entry found in the descriptor.
  pub address_li: Vec<Address<'a>>,
  /// Parsed `CONNECT_DATA` section.
  pub connect_data: Option<ConnectData<'a>>,
}

impl<'a> ConnectDescriptor<'a> {
  /// Parses one connect descriptor.
  ///
  /// # Errors
  ///
  /// Returns [`Error::ConnectDataTooLarge`] when `buf` exceeds
  /// [`MAX_TNS_CONNECT_DATA`], [`Error::BadUtf8`] for non-UTF-8 input,
  /// [`Error::BadDescriptor`] for a grammar violation and
  /// [`Error::BadDescriptor`] for nesting deeper than [`MAX_DESCRIPTOR_DEPTH`].
  pub fn parse(buf: &'a [u8]) -> Result<Self> {
    if buf.len() > MAX_TNS_CONNECT_DATA {
      return Err(Error::ConnectDataTooLarge(buf.len()));
    }
    let text = from_utf8(buf).map_err(|_| Error::BadUtf8)?;
    let root = SexpParser::new(text.as_bytes()).parse()?;
    if !root.key.eq_ignore_ascii_case("DESCRIPTION")
      && !root.key.eq_ignore_ascii_case("DESCRIPTION_LIST")
    {
      return Err(Error::BadDescriptor("root is not DESCRIPTION"));
    }
    let mut address_li = Vec::new();
    collect_address(&root, &mut address_li)?;
    let connect_data = find_descendant(&root, "CONNECT_DATA").map(ConnectData::from_node);
    Ok(Self {
      name: root.value,
      address_li,
      connect_data,
    })
  }

  /// Org selected by `SERVICE_NAME=<org>/<pdb>`.
  #[inline]
  #[must_use]
  pub fn org(&self) -> Option<&'a str> {
    self.connect_data.and_then(|data| data.org)
  }

  /// Pluggable database selected by `SERVICE_NAME=<org>/<pdb>`.
  #[inline]
  #[must_use]
  pub fn pdb(&self) -> Option<&'a str> {
    self.connect_data.and_then(|data| data.pdb)
  }

  /// Oracle system identifier selected by `(SID=...)`.
  #[inline]
  #[must_use]
  pub fn sid(&self) -> Option<&'a str> {
    self.connect_data.and_then(|data| data.sid)
  }
}

/// One node of the s-expression descriptor grammar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SexpNode<'a> {
  pub(crate) key: &'a str,
  pub(crate) value: Option<&'a str>,
  pub(crate) child_li: Vec<SexpNode<'a>>,
}

/// Depth-capped recursive-descent parser for the descriptor grammar.
struct SexpParser<'a> {
  buf: &'a [u8],
  pos: usize,
}

impl<'a> SexpParser<'a> {
  fn new(buf: &'a [u8]) -> Self {
    Self { buf, pos: 0 }
  }

  fn parse(mut self) -> Result<SexpNode<'a>> {
    let node = self.node(0)?;
    self.skip_space();
    if self.pos != self.buf.len() {
      return Err(Error::BadDescriptor("trailing bytes"));
    }
    Ok(node)
  }

  fn node(&mut self, depth: usize) -> Result<SexpNode<'a>> {
    if depth > MAX_DESCRIPTOR_DEPTH {
      return Err(Error::BadDescriptor("descriptor nesting too deep"));
    }
    self.skip_space();
    self.expect_open()?;
    let key = self.key_token()?;
    self.skip_space();
    let value = if self.peek() == Some(b'=') {
      self.pos += 1;
      self.skip_space();
      if self.peek() == Some(b'(') {
        None
      } else {
        Some(self.value_token()?)
      }
    } else {
      None
    };
    let mut child_li = Vec::new();
    loop {
      self.skip_space();
      match self.peek() {
        Some(b'(') => child_li.push(self.node(depth + 1)?),
        Some(b')') => {
          self.pos += 1;
          break;
        }
        Some(_) => return Err(Error::BadDescriptor("unexpected token")),
        None => return Err(Error::BadDescriptor("unbalanced parentheses")),
      }
    }
    Ok(SexpNode {
      key,
      value,
      child_li,
    })
  }

  fn expect_open(&mut self) -> Result<()> {
    if self.peek() == Some(b'(') {
      self.pos += 1;
      return Ok(());
    }
    Err(Error::BadDescriptor("expected '('"))
  }

  fn key_token(&mut self) -> Result<&'a str> {
    let start = self.pos;
    while let Some(byte) = self.peek() {
      if byte == b'=' || byte == b'(' || byte == b')' || byte.is_ascii_whitespace() {
        break;
      }
      self.pos += 1;
    }
    let raw = self
      .buf
      .get(start..self.pos)
      .ok_or(Error::BadDescriptor("truncated key"))?;
    let text = from_utf8(raw).map_err(|_| Error::BadUtf8)?;
    if text.is_empty() {
      return Err(Error::BadDescriptor("empty key"));
    }
    Ok(text)
  }

  fn value_token(&mut self) -> Result<&'a str> {
    match self.peek() {
      Some(quote @ (b'\'' | b'"')) => self.quoted_value(quote),
      _ => self.bare_value(),
    }
  }

  fn bare_value(&mut self) -> Result<&'a str> {
    let start = self.pos;
    while let Some(byte) = self.peek() {
      if byte == b'(' || byte == b')' {
        break;
      }
      self.pos += 1;
    }
    let raw = self
      .buf
      .get(start..self.pos)
      .ok_or(Error::BadDescriptor("truncated value"))?;
    let text = from_utf8(raw).map_err(|_| Error::BadUtf8)?;
    let text = text.trim();
    if text.is_empty() {
      return Err(Error::BadDescriptor("empty value"));
    }
    Ok(text)
  }

  /// Parses a quoted value opened by `quote`.
  ///
  /// A doubled quote or a backslash-escaped byte never terminates the value.
  /// The returned slice borrows the raw bytes between the outer quotes, so the
  /// escape spelling is preserved verbatim.
  fn quoted_value(&mut self, quote: u8) -> Result<&'a str> {
    self.pos += 1;
    let start = self.pos;
    loop {
      let Some(byte) = self.peek() else {
        return Err(Error::BadDescriptor("unterminated quoted value"));
      };
      if byte == b'\\' {
        self.pos += 1;
        if self.peek().is_none() {
          return Err(Error::BadDescriptor("unterminated quoted value"));
        }
        self.pos += 1;
        continue;
      }
      if byte == quote {
        if self.buf.get(self.pos + 1).copied() == Some(quote) {
          self.pos += 2;
          continue;
        }
        let raw = self
          .buf
          .get(start..self.pos)
          .ok_or(Error::BadDescriptor("truncated value"))?;
        let text = from_utf8(raw).map_err(|_| Error::BadUtf8)?;
        self.pos += 1;
        return Ok(text);
      }
      self.pos += 1;
    }
  }

  fn skip_space(&mut self) {
    while let Some(byte) = self.peek() {
      if !byte.is_ascii_whitespace() {
        break;
      }
      self.pos += 1;
    }
  }

  fn peek(&self) -> Option<u8> {
    self.buf.get(self.pos).copied()
  }
}

pub(crate) fn field<'a>(node: &SexpNode<'a>, key: &str) -> Option<&'a str> {
  node
    .child_li
    .iter()
    .find(|child| child.key.eq_ignore_ascii_case(key))
    .and_then(|child| child.value)
}

fn find_descendant<'n, 'a>(root: &'n SexpNode<'a>, key: &str) -> Option<&'n SexpNode<'a>> {
  let mut stack = Vec::new();
  stack.push(root);
  while let Some(node) = stack.pop() {
    for child in &node.child_li {
      if child.key.eq_ignore_ascii_case(key) {
        return Some(child);
      }
    }
    for child in node.child_li.iter().rev() {
      stack.push(child);
    }
  }
  None
}

fn collect_address<'a>(root: &SexpNode<'a>, out: &mut Vec<Address<'a>>) -> Result<()> {
  let mut stack: Vec<&SexpNode<'a>> = root.child_li.iter().rev().collect();
  while let Some(node) = stack.pop() {
    if node.key.eq_ignore_ascii_case("ADDRESS") {
      out.push(Address::from_node(node)?);
      continue;
    }
    for child in node.child_li.iter().rev() {
      stack.push(child);
    }
  }
  Ok(())
}
