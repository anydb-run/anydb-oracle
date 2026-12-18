//! Statement dispatch and the shared parser cursor.
//!
//! A script is tokenized once and split on `;` outside string and comment
//! forms. Oracle client scripts sometimes separate a PL/SQL block with a lone
//! `/`; the front end accepts that separator and emits no statement for it.

use anydb_sql_dialect::{OracleDialect, SqlDialect};
use anydb_sql_ir::{
  Error as IrError, HierarchyQuery, Ident, IrStmt, ObjectName, ParseGuard, Result as IrResult,
  TokenCursor, TxnStmt,
};

use crate::{
  ParseOpt, ddl, dml,
  lexer::{Token, TokenKind, decode_quoted, decode_string, tokenize},
};

/// Recursive-descent cursor over one statement token stream.
pub(crate) struct Parser<'a> {
  /// Scanned tokens of the current statement.
  cursor: TokenCursor<'a, Token<'a>>,
  /// Byte offset synthesised when the cursor runs past the stream.
  end_pos: usize,
  /// Shared recursion and expression-node budgets.
  guard: ParseGuard,
  /// Hierarchy clause parsed from the query body currently being read.
  pub(crate) hierarchy: Option<HierarchyQuery>,
}

impl<'a> Parser<'a> {
  /// Creates a parser over one statement token slice.
  pub(crate) fn new(tok_li: &'a [Token<'a>], opt: ParseOpt, end_pos: usize) -> Self {
    Self {
      cursor: TokenCursor::new(tok_li),
      end_pos,
      guard: ParseGuard::new(opt.max_depth, 0),
      hierarchy: None,
    }
  }

  /// Returns the current token.
  pub(crate) fn peek(&self) -> Token<'a> {
    self.cursor.peek().unwrap_or(Token {
      kind: TokenKind::Eof,
      text: "",
      pos: self.end_pos,
    })
  }

  /// Returns the token `ahead` positions from the cursor.
  pub(crate) fn peek_at(&self, ahead: usize) -> Token<'a> {
    self.cursor.peek_nth(ahead).unwrap_or(Token {
      kind: TokenKind::Eof,
      text: "",
      pos: self.end_pos,
    })
  }

  /// Advances over one token.
  pub(crate) fn advance(&mut self) -> Token<'a> {
    let token = self.peek();
    if token.kind != TokenKind::Eof {
      self.cursor.bump();
    }
    token
  }

  /// Whether the cursor reached the end of the statement.
  pub(crate) fn at_eof(&self) -> bool {
    self.peek().kind == TokenKind::Eof
  }

  /// Whether the current token is the bare word `word`.
  pub(crate) fn at_word(&self, word: &str) -> bool {
    let token = self.peek();
    token.kind == TokenKind::Word && token.text.eq_ignore_ascii_case(word)
  }

  /// Whether the token `ahead` positions from the cursor is the bare word.
  pub(crate) fn word_at(&self, ahead: usize, word: &str) -> bool {
    let token = self.peek_at(ahead);
    token.kind == TokenKind::Word && token.text.eq_ignore_ascii_case(word)
  }

  /// Consumes `word` when it is next.
  pub(crate) fn eat_word(&mut self, word: &str) -> bool {
    if self.at_word(word) {
      self.cursor.bump();
      return true;
    }
    false
  }

  /// Consumes `word` or reports a syntax error.
  pub(crate) fn expect_word(&mut self, word: &str) -> IrResult<()> {
    if self.eat_word(word) {
      return Ok(());
    }
    self.error(format!("expected {word}"))
  }

  /// Whether the current token is the symbol `symbol`.
  pub(crate) fn at_symbol(&self, symbol: &str) -> bool {
    let token = self.peek();
    token.kind == TokenKind::Symbol && token.text == symbol
  }

  /// Whether the token `ahead` positions from the cursor is the symbol.
  pub(crate) fn symbol_at(&self, ahead: usize, symbol: &str) -> bool {
    let token = self.peek_at(ahead);
    token.kind == TokenKind::Symbol && token.text == symbol
  }

  /// Consumes `symbol` when it is next.
  pub(crate) fn eat_symbol(&mut self, symbol: &str) -> bool {
    if self.at_symbol(symbol) {
      self.cursor.bump();
      return true;
    }
    false
  }

  /// Consumes `symbol` or reports a syntax error.
  pub(crate) fn expect_symbol(&mut self, symbol: &str) -> IrResult<()> {
    if self.eat_symbol(symbol) {
      return Ok(());
    }
    self.error(format!("expected {symbol}"))
  }

  /// Reports a syntax error at the current token.
  pub(crate) fn error<T>(&self, message: impl Into<String>) -> IrResult<T> {
    let token = self.peek();
    Err(IrError::Syntax {
      offset: token.pos,
      message: message.into(),
    })
  }

  /// Rejects any token left after a complete statement.
  pub(crate) fn expect_eof(&self) -> IrResult<()> {
    if self.at_eof() {
      return Ok(());
    }
    self.error("unexpected trailing token")
  }

  /// Raises the recursion depth or reports the budget as exhausted.
  pub(crate) fn enter(&mut self) -> IrResult<()> {
    self.guard.enter()
  }

  /// Lowers the recursion depth after a guarded call returns.
  pub(crate) fn leave(&mut self) {
    self.guard.leave();
  }

  /// Starts a fresh expression-node budget.
  pub(crate) fn reset_expr_budget(&mut self) {
    self.guard.reset_node_budget();
  }

  /// Charges one expression node to the current budget.
  pub(crate) fn tick_expr(&mut self) -> IrResult<()> {
    self.guard.tick(self.peek().pos)
  }

  /// Parses one identifier, folding unquoted names to uppercase.
  pub(crate) fn ident(&mut self) -> IrResult<Ident> {
    let token = self.peek();
    match token.kind {
      TokenKind::Word => {
        self.cursor.bump();
        let mut text = String::with_capacity(token.text.len());
        OracleDialect::fold_ident(token.text, false, &mut text);
        Ok(Ident::new(text))
      }
      TokenKind::Quoted => {
        self.cursor.bump();
        Ok(Ident::quoted(decode_quoted(token.text)))
      }
      _ => self.error("expected identifier"),
    }
  }

  /// Parses a possibly qualified object name.
  pub(crate) fn object_name(&mut self) -> IrResult<ObjectName> {
    let mut part_li = vec![self.ident()?];
    while self.eat_symbol(".") {
      part_li.push(self.ident()?);
    }
    Ok(ObjectName::new(part_li))
  }

  /// Parses a character string literal into its decoded text.
  pub(crate) fn string(&mut self) -> IrResult<String> {
    let token = self.peek();
    match token.kind {
      TokenKind::Str => {
        self.advance();
        Ok(decode_string(token.text))
      }
      TokenKind::AltStr => {
        self.advance();
        Ok(token.text.to_owned())
      }
      _ => self.error("expected string literal"),
    }
  }

  /// Parses an unsigned decimal integer.
  pub(crate) fn integer(&mut self) -> IrResult<i64> {
    let token = self.peek();
    if token.kind != TokenKind::Number {
      return self.error("expected integer");
    }
    self.cursor.bump();
    token
      .text
      .parse::<i64>()
      .map_err(|_| IrError::InvalidLiteral(token.text.to_owned()))
  }

  /// Parses an optionally signed decimal integer.
  pub(crate) fn signed_integer(&mut self) -> IrResult<i64> {
    let negative = if self.eat_symbol("-") {
      true
    } else {
      self.eat_symbol("+");
      false
    };
    let value = self.integer()?;
    Ok(if negative { -value } else { value })
  }
}

/// Parses a complete script into executable statements.
pub(crate) fn parse_script(sql: &str, opt: &ParseOpt) -> IrResult<Vec<IrStmt>> {
  if sql.trim().is_empty() {
    return Ok(Vec::new());
  }
  let tok_li = tokenize(sql)?;
  let mut stmt_li = Vec::new();
  let mut chunk_start = 0usize;
  for (index, token) in tok_li.iter().enumerate() {
    if token.kind == TokenKind::Symbol && token.text == ";" {
      parse_chunk(&tok_li[chunk_start..index], token.pos, opt, &mut stmt_li)?;
      chunk_start = index + 1;
    }
  }
  let end_pos = tok_li.last().map_or(sql.len(), |token| token.pos);
  parse_chunk(&tok_li[chunk_start..], end_pos, opt, &mut stmt_li)?;
  Ok(stmt_li)
}

/// Parses one `;`-free chunk and appends its statements.
///
/// Oracle scripts may place a lone `/` on its own line after a `;` to execute a
/// block; the separator is stripped before the remaining statement is parsed.
fn parse_chunk(
  tok_li: &[Token<'_>],
  end_pos: usize,
  opt: &ParseOpt,
  stmt_li: &mut Vec<IrStmt>,
) -> IrResult<()> {
  let mut chunk = tok_li;
  loop {
    let Some(first) = chunk.iter().position(|token| token.kind != TokenKind::Eof) else {
      return Ok(());
    };
    chunk = &chunk[first..];
    if chunk[0].kind == TokenKind::Symbol && chunk[0].text == "/" {
      chunk = &chunk[1..];
      continue;
    }
    break;
  }
  let mut parser = Parser::new(chunk, *opt, end_pos);
  let mut parsed_li = parser.parse_statement_li()?;
  stmt_li.append(&mut parsed_li);
  Ok(())
}

impl Parser<'_> {
  /// Parses the single statement held by this cursor.
  fn parse_statement_li(&mut self) -> IrResult<Vec<IrStmt>> {
    if self.at_eof() {
      return Ok(Vec::new());
    }
    self.reset_expr_budget();
    let stmt_li = if self.at_word("SELECT")
      || self.at_word("WITH")
      || self.at_word("VALUES")
      || self.at_symbol("(")
    {
      let query = self.parse_query()?;
      vec![IrStmt::Select(Box::new(query))]
    } else if self.at_word("INSERT") {
      dml::parse_insert(self)?
    } else if self.at_word("UPDATE") {
      vec![IrStmt::Update(Box::new(dml::parse_update(self)?))]
    } else if self.at_word("DELETE") {
      vec![IrStmt::Delete(Box::new(dml::parse_delete(self)?))]
    } else if self.at_word("MERGE") {
      vec![IrStmt::Merge(Box::new(dml::parse_merge(self)?))]
    } else if self.at_word("CREATE")
      || self.at_word("ALTER")
      || self.at_word("DROP")
      || self.at_word("TRUNCATE")
      || self.at_word("GRANT")
      || self.at_word("REVOKE")
      || self.at_word("COMMENT")
      || self.at_word("SET")
    {
      ddl::parse_ddl(self)?
    } else if self.at_word("COMMIT")
      || self.at_word("ROLLBACK")
      || self.at_word("SAVEPOINT")
      || self.at_word("RELEASE")
    {
      vec![IrStmt::Transaction(self.parse_transaction()?)]
    } else {
      return Err(IrError::Unsupported("Oracle statement".into()));
    };
    self.expect_eof()?;
    Ok(stmt_li)
  }

  /// Parses one transaction-control statement.
  fn parse_transaction(&mut self) -> IrResult<TxnStmt> {
    if self.eat_word("COMMIT") {
      self.eat_word("WORK");
      return Ok(TxnStmt::Commit);
    }
    if self.eat_word("ROLLBACK") {
      self.eat_word("WORK");
      if self.eat_word("TO") {
        self.eat_word("SAVEPOINT");
        return Ok(TxnStmt::RollbackToSavepoint(self.ident()?));
      }
      return Ok(TxnStmt::Rollback);
    }
    if self.eat_word("SAVEPOINT") {
      return Ok(TxnStmt::Savepoint(self.ident()?));
    }
    if self.eat_word("RELEASE") {
      self.eat_word("SAVEPOINT");
      return Ok(TxnStmt::ReleaseSavepoint(self.ident()?));
    }
    self.error("invalid transaction statement")
  }
}
