//! `CREATE PACKAGE` and `CREATE PACKAGE BODY` parsing.

use anydb_sql_vm::{RoutineBlock, SqlState, VarKind};

use super::{Bind, Compiler, VarInfo, package_var_name};
use crate::{
  Error, Result,
  compile::RoutineKind,
  lex::TokenKind,
  package::{PackageBody, PackageSpec, PackageVar, RoutineSig},
};

impl Compiler<'_> {
  /// Parses one package specification after the `PACKAGE` keyword.
  pub(crate) fn parse_package_spec(&mut self) -> Result<PackageSpec> {
    let name = self.expect_name()?;
    self.skip_authid();
    if !self.eat_word("IS") {
      self.expect_word("AS")?;
    }
    self.package_name = Some(name.clone());
    self.push_scope();
    let mut var_li = Vec::new();
    let mut routine_li = Vec::new();
    let mut exception_li = Vec::new();
    while !self.at_word("END") {
      if self.eof() {
        return Err(self.syntax("package specification is not terminated by END"));
      }
      if self.at_word("PRAGMA") {
        self.expect_word("PRAGMA")?;
        self.parse_pragma()?;
        continue;
      }
      if self.at_word("CURSOR") {
        return Err(Error::Unsupported("package cursor"));
      }
      if self.at_word("TYPE") {
        self.parse_type_decl()?;
        continue;
      }
      if self.at_word("PROCEDURE") || self.at_word("FUNCTION") {
        let sig = self.parse_routine_sig()?;
        self.package_public_li.insert(sig.name.clone());
        routine_li.push(sig);
        continue;
      }
      if self.at_exception_decl() {
        exception_li.push(self.parse_exception_decl()?);
        continue;
      }
      var_li.push(self.parse_package_var(true)?);
    }
    self.finish_package(&name)?;
    self.pop_scope();
    self.expect_eof()?;
    Ok(PackageSpec {
      name,
      var_li,
      routine_li,
      exception_li,
    })
  }

  /// Parses one package body after the `BODY` keyword.
  pub(crate) fn parse_package_body(&mut self) -> Result<PackageBody> {
    self.parse_package_body_with_spec(None)
  }

  /// Parses one package body seeded with the public declarations of `spec`.
  pub(crate) fn parse_package_body_with_spec(
    &mut self,
    spec: Option<&PackageSpec>,
  ) -> Result<PackageBody> {
    let name = self.expect_name()?;
    self.skip_authid();
    if !self.eat_word("IS") {
      self.expect_word("AS")?;
    }
    self.package_name = Some(name.clone());
    self.push_scope();
    if let Some(spec) = spec {
      for var in &spec.var_li {
        let record_known =
          matches!(&var.decl.kind, VarKind::Record { field_li } if !field_li.is_empty());
        self.bind(
          var.name.clone(),
          Bind::Var(VarInfo {
            vm_name: var.vm_name.clone(),
            record_known,
            collection: matches!(&var.decl.kind, VarKind::Array),
          }),
        )?;
      }
    }
    let mut var_li = Vec::new();
    let mut routine_li = Vec::new();
    let mut init_block = None;
    loop {
      if self.eof() {
        return Err(self.syntax("package body is not terminated by END"));
      }
      if self.at_word("END") {
        break;
      }
      if self.at_word("BEGIN") {
        init_block = Some(self.parse_package_init()?);
        break;
      }
      if self.at_word("PRAGMA") {
        self.expect_word("PRAGMA")?;
        self.parse_pragma()?;
        continue;
      }
      if self.at_word("CURSOR") {
        return Err(Error::Unsupported("package cursor"));
      }
      if self.at_word("TYPE") {
        self.parse_type_decl()?;
        continue;
      }
      if self.at_word("PROCEDURE") || self.at_word("FUNCTION") {
        routine_li.push(self.parse_routine()?);
        continue;
      }
      if self.at_exception_decl() {
        self.parse_exception_decl()?;
        continue;
      }
      var_li.push(self.parse_package_var(false)?);
    }
    self.finish_package(&name)?;
    self.pop_scope();
    self.expect_eof()?;
    Ok(PackageBody {
      name,
      var_li,
      routine_li,
      init_block,
    })
  }

  fn at_exception_decl(&self) -> bool {
    matches!(self.cur().kind, TokenKind::Word | TokenKind::Quoted) && self.peek_word(1, "EXCEPTION")
  }

  fn parse_exception_decl(&mut self) -> Result<String> {
    let name = self.expect_name()?;
    self.expect_word("EXCEPTION")?;
    self.expect_symbol(";")?;
    self.bind(
      name.clone(),
      Bind::Exception(SqlState::ORACLE_PROGRAM_ERROR),
    )?;
    Ok(name)
  }

  fn parse_package_var(&mut self, public: bool) -> Result<PackageVar> {
    let (name, decl, info) = self.parse_variable_decl()?;
    let vm_name = package_var_name(&name);
    match self.lob_var_li.get(&name).copied() {
      Some(kind) => {
        self.lob_var_li.insert(vm_name.clone(), kind);
      }
      None => {
        self.lob_var_li.remove(&vm_name);
      }
    }
    self.bind(
      name.clone(),
      Bind::Var(VarInfo {
        vm_name: vm_name.clone(),
        ..info
      }),
    )?;
    Ok(PackageVar {
      name,
      vm_name,
      decl,
      public,
    })
  }

  fn parse_routine_sig(&mut self) -> Result<RoutineSig> {
    let kind = if self.eat_word("PROCEDURE") {
      RoutineKind::Procedure
    } else {
      self.expect_word("FUNCTION")?;
      RoutineKind::Function
    };
    let name = self.expect_name()?;
    let param_li = if self.eat_symbol("(") {
      self.parse_param_li()?
    } else {
      Vec::new()
    };
    let return_type = if kind.is_function() {
      self.expect_word("RETURN")?;
      Some(self.parse_type_text()?)
    } else {
      None
    };
    self.skip_routine_modifier();
    self.expect_symbol(";")?;
    Ok(RoutineSig {
      name,
      kind,
      param_li,
      return_type,
    })
  }

  pub(crate) fn skip_routine_modifier(&mut self) {
    loop {
      if self.eat_word("AUTHID") {
        self.eat_word("CURRENT_USER");
        self.eat_word("DEFINER");
        continue;
      }
      if self.eat_word("DETERMINISTIC")
        || self.eat_word("PIPELINED")
        || self.eat_word("PARALLEL_ENABLE")
      {
        continue;
      }
      if self.at_word("RESULT_CACHE") {
        self.bump();
        continue;
      }
      break;
    }
  }

  fn skip_authid(&mut self) {
    if self.eat_word("AUTHID") && !self.eat_word("CURRENT_USER") {
      self.eat_word("DEFINER");
    }
  }

  fn parse_package_init(&mut self) -> Result<RoutineBlock> {
    self.expect_word("BEGIN")?;
    self.push_scope();
    let mut decl_li = Vec::new();
    self.push_rowcount_decl(&mut decl_li);
    let mut body_li = Vec::new();
    while !self.at_word("EXCEPTION") && !self.at_word("END") {
      if self.eof() {
        return Err(self.syntax("package initialization block is not terminated"));
      }
      self.compile_stmt(&mut body_li, &mut decl_li)?;
    }
    let handler_li = if self.eat_word("EXCEPTION") {
      self.parse_handler_li()?
    } else {
      Vec::new()
    };
    self.pop_scope();
    Ok(RoutineBlock {
      label: None,
      decl_li,
      body_li,
      handler_li,
    })
  }

  fn finish_package(&mut self, expected: &str) -> Result<()> {
    self.expect_word("END")?;
    if self.peek_name().is_some() {
      let tag = self.expect_name()?;
      if tag != expected {
        return Err(self.syntax("mismatched package tag after END"));
      }
    }
    self.expect_symbol(";")
  }
}
