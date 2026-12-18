//! Oracle `:NEW`/`:OLD` trigger compilation and `TriggerRunner` integration.

use core::{error::Error as CoreError, fmt};

use anydb_base::{
  ColId, DatabaseId, OrgId, OwnedDatum, RoleId, SchemaId, SqlType, TableId, TierPolicy,
};
use anydb_catalog::{ColumnMeta, ReplicaIdentity, TableMeta};
use anydb_oracle_plsql::{
  Error, Program, builtin::BuiltinHost, compile, compile_trigger, trigger::CompiledTrigger,
};
use anydb_sql_dialect::OracleDialect;
use anydb_trigger::{
  Action, Event, EventSet, HostFailure, Level, ReplRole, RowImage, RowView, SpillHandle,
  StackGuard, Timing, TransitionSpill, TransitionTable, TriggerHost, TriggerMeta, TriggerRunner,
  TriggerSet,
};
use hipstr::LocalHipStr;

use crate::support::{MemoryLobStore, MemoryLockStore, MockHost, block_on, builtin_host};

#[derive(Debug)]
struct TestError(String);

impl fmt::Display for TestError {
  fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
    formatter.write_str(&self.0)
  }
}

impl CoreError for TestError {}

impl HostFailure for TestError {
  fn sqlstate(&self) -> &'static str {
    "P0001"
  }
}

#[derive(Default)]
struct TestSpill {
  segment_li: Vec<Vec<u8>>,
}

impl TransitionSpill for TestSpill {
  type Error = TestError;

  async fn write(&mut self, raw: Vec<u8>) -> Result<SpillHandle, TestError> {
    self.segment_li.push(raw);
    Ok(SpillHandle((self.segment_li.len() - 1) as u64))
  }

  async fn read(&self, handle: SpillHandle) -> Result<Vec<u8>, TestError> {
    self
      .segment_li
      .get(handle.0 as usize)
      .cloned()
      .ok_or_else(|| TestError(String::from("missing segment")))
  }

  async fn discard(&mut self, _handle: SpillHandle) -> Result<(), TestError> {
    Ok(())
  }
}

struct OracleHost {
  inner: BuiltinHost<MockHost, MemoryLockStore, MemoryLobStore>,
  trigger_li: Vec<CompiledTrigger>,
  meta: TableMeta,
  target_col_li: Vec<ColId>,
}

impl OracleHost {
  fn new(trigger_li: Vec<CompiledTrigger>, meta: TableMeta) -> Self {
    Self {
      inner: builtin_host(),
      trigger_li,
      meta,
      target_col_li: Vec::new(),
    }
  }

  fn by_name(&self, name: &str) -> CompiledTrigger {
    self
      .trigger_li
      .iter()
      .find(|trigger| trigger.name == name)
      .cloned()
      .expect("trigger is registered")
  }
}

impl TriggerHost for OracleHost {
  type Error = TestError;

  async fn checkpoint(&mut self) -> Result<(), TestError> {
    Ok(())
  }

  async fn eval_when(
    &mut self,
    expr: &str,
    old: Option<&RowImage>,
    new: Option<&RowImage>,
  ) -> Result<bool, TestError> {
    let Some(trigger) = self
      .trigger_li
      .iter()
      .find(|trigger| trigger.when_text.as_deref() == Some(expr))
      .cloned()
    else {
      return Ok(true);
    };
    trigger
      .eval_when_with_target(&mut self.inner, &self.meta, old, new, &self.target_col_li)
      .await
      .map_err(|err| TestError(err.to_string()))
  }

  async fn invoke_row<S: TransitionSpill>(
    &mut self,
    meta: &TableMeta,
    trigger: &TriggerMeta,
    event: Event,
    row: RowView<'_>,
    _transition: Option<&TransitionTable<'_, S>>,
  ) -> Result<Option<RowImage>, TestError> {
    let compiled = self.by_name(trigger.name.as_str());
    compiled
      .run_row(
        &mut self.inner,
        meta,
        event,
        RowView::new(row.old, row.new),
        &[],
      )
      .await
      .map_err(|err| TestError(err.to_string()))
  }

  async fn invoke_statement<S: TransitionSpill>(
    &mut self,
    meta: &TableMeta,
    trigger: &TriggerMeta,
    event: Event,
    _transition: Option<&TransitionTable<'_, S>>,
  ) -> Result<(), TestError> {
    let compiled = self.by_name(trigger.name.as_str());
    compiled
      .run_statement(&mut self.inner, meta, event)
      .await
      .map_err(|err| TestError(err.to_string()))
  }
}

fn table(column_li: Vec<ColumnMeta>) -> TableMeta {
  TableMeta {
    org_id: OrgId::new(1),
    db_id: DatabaseId::new(1),
    schema_id: SchemaId::new(1),
    table_id: TableId::new(1),
    name: LocalHipStr::from("t"),
    pg_oid: 16_384,
    phys_table_id: 1,
    scope_id: None,
    temporary: false,
    unlogged: false,
    replica_identity: ReplicaIdentity::Default,
    relallfrozen: 0,
    table_version: 1,
    identity_col: None,
    column_li,
    constraint_li: Vec::new(),
    foreign_key_li: Vec::new(),
    index_li: Vec::new(),
    tier_policy: TierPolicy::HOT_ONLY,
    rls: false,
    force_rls: false,
    owner: RoleId::new(1),
  }
}

fn table_meta() -> TableMeta {
  table(vec![
    ColumnMeta::new(ColId::new(1), "id", SqlType::Int8),
    ColumnMeta::new(ColId::new(2), "name", SqlType::Text),
  ])
}

fn row(id: i64, name: &str) -> RowImage {
  RowImage::new(vec![OwnedDatum::Int8(id), OwnedDatum::Text(name.into())])
}

fn set_of(trigger: &CompiledTrigger, meta: &TableMeta) -> TriggerSet {
  TriggerSet::for_dialect::<OracleDialect>(vec![trigger.meta_for(meta)]).expect("trigger set")
}

#[test]
fn generic_compile_dispatches_trigger_programs() {
  let program = compile(
    "CREATE OR REPLACE TRIGGER t_bi
     BEFORE INSERT ON t
     FOR EACH ROW
     BEGIN
       NULL;
     END;",
  )
  .expect("compiles");
  match program {
    Program::Trigger(trigger) => {
      assert_eq!(trigger.name, "T_BI");
      assert_eq!(trigger.table, "T");
      assert_eq!(trigger.event_set, EventSet::INSERT);
    }
    other => panic!("unexpected program {other:?}"),
  }
}

#[test]
fn before_insert_rewrites_new() {
  let trigger = compile_trigger(
    "CREATE OR REPLACE TRIGGER t_bi
     BEFORE INSERT ON t
     FOR EACH ROW
     BEGIN
       :NEW.name := UPPER(:NEW.name);
     END;",
  )
  .expect("compiles");
  let meta = table_meta();
  let set = set_of(&trigger, &meta);
  let mut host = OracleHost::new(vec![trigger], meta.clone());
  let mut spill = TestSpill::default();
  let guard = StackGuard::new(16);
  let mut runner = TriggerRunner::<_, _, OracleDialect>::new(
    &meta,
    &set,
    &mut host,
    &mut spill,
    &guard,
    ReplRole::Origin,
  );
  let action = block_on(runner.before_row(Event::Insert, None, row(1, "bob"), &[])).expect("fires");
  match action {
    Action::Proceed(rewritten) => {
      assert_eq!(rewritten.val_li[1], OwnedDatum::Text("BOB".into()));
    }
    other => panic!("unexpected action {other:?}"),
  }
}

#[test]
fn repeated_row_firings_reuse_the_compiled_block() {
  let trigger = compile_trigger(
    "CREATE OR REPLACE TRIGGER t_bi
     BEFORE INSERT ON t
     FOR EACH ROW
     BEGIN
       :NEW.name := UPPER(:NEW.name);
     END;",
  )
  .expect("compiles");
  let meta = table_meta();
  let mut host = builtin_host();
  let first = row(1, "alpha");
  let second = row(2, "beta");
  let out_first = block_on(trigger.run_row(
    &mut host,
    &meta,
    Event::Insert,
    RowView::new(None, Some(&first)),
    &[],
  ))
  .expect("first firing")
  .expect("rewritten row");
  let out_second = block_on(trigger.run_row(
    &mut host,
    &meta,
    Event::Insert,
    RowView::new(None, Some(&second)),
    &[],
  ))
  .expect("second firing")
  .expect("rewritten row");
  assert_eq!(out_first.val_li[1], OwnedDatum::Text("ALPHA".into()));
  assert_eq!(out_second.val_li[1], OwnedDatum::Text("BETA".into()));
  assert_eq!(trigger.capture_li.len(), trigger.new_bind_li.len());
  assert!(
    trigger
      .block
      .block
      .decl_li
      .iter()
      .all(|decl| !decl.name.as_str().starts_with("$anydb$trg:"))
  );
}

#[test]
fn when_clause_uses_unprefixed_columns() {
  let trigger = compile_trigger(
    "CREATE OR REPLACE TRIGGER t_bi
     BEFORE INSERT ON t
     FOR EACH ROW
     WHEN (NEW.name = 'bob')
     BEGIN
       :NEW.name := 'hit';
     END;",
  )
  .expect("compiles");
  let meta = table_meta();
  let set = set_of(&trigger, &meta);
  let mut host = OracleHost::new(vec![trigger], meta.clone());
  let mut spill = TestSpill::default();
  let guard = StackGuard::new(16);
  let mut runner = TriggerRunner::<_, _, OracleDialect>::new(
    &meta,
    &set,
    &mut host,
    &mut spill,
    &guard,
    ReplRole::Origin,
  );
  let skipped =
    block_on(runner.before_row(Event::Insert, None, row(1, "alice"), &[])).expect("fires");
  match skipped {
    Action::Proceed(rewritten) => {
      assert_eq!(rewritten.val_li[1], OwnedDatum::Text("alice".into()));
    }
    other => panic!("unexpected action {other:?}"),
  }
  let fired = block_on(runner.before_row(Event::Insert, None, row(2, "bob"), &[])).expect("fires");
  match fired {
    Action::Proceed(rewritten) => {
      assert_eq!(rewritten.val_li[1], OwnedDatum::Text("hit".into()));
    }
    other => panic!("unexpected action {other:?}"),
  }
}

#[test]
fn referencing_aliases_bind_old_and_new() {
  let trigger = compile_trigger(
    "CREATE OR REPLACE TRIGGER t_bu
     BEFORE UPDATE ON t
     REFERENCING OLD AS o NEW AS n
     FOR EACH ROW
     BEGIN
       :n.name := :o.name || '!';
     END;",
  )
  .expect("compiles");
  let meta = table_meta();
  let set = set_of(&trigger, &meta);
  let mut host = OracleHost::new(vec![trigger], meta.clone());
  let mut spill = TestSpill::default();
  let guard = StackGuard::new(16);
  let mut runner = TriggerRunner::<_, _, OracleDialect>::new(
    &meta,
    &set,
    &mut host,
    &mut spill,
    &guard,
    ReplRole::Origin,
  );
  let old = row(1, "old");
  let new = row(1, "new");
  let action = block_on(runner.before_row(Event::Update, Some(&old), new, &[])).expect("fires");
  match action {
    Action::Proceed(rewritten) => {
      assert_eq!(rewritten.val_li[1], OwnedDatum::Text("old!".into()));
    }
    other => panic!("unexpected action {other:?}"),
  }
}

#[test]
fn when_updating_column_uses_the_set_list() {
  let trigger = compile_trigger(
    "CREATE OR REPLACE TRIGGER t_bu
     BEFORE UPDATE ON t
     FOR EACH ROW
     WHEN (UPDATING('name'))
     BEGIN
       :NEW.name := 'U';
     END;",
  )
  .expect("compiles");
  let meta = table_meta();
  let set = set_of(&trigger, &meta);
  let mut host = OracleHost::new(vec![trigger], meta.clone());
  host.target_col_li = vec![ColId::new(2)];
  let mut spill = TestSpill::default();
  let guard = StackGuard::new(16);
  let mut runner = TriggerRunner::<_, _, OracleDialect>::new(
    &meta,
    &set,
    &mut host,
    &mut spill,
    &guard,
    ReplRole::Origin,
  );
  let old = row(1, "same");
  let new = row(1, "same");
  let action =
    block_on(runner.before_row(Event::Update, Some(&old), new, &[ColId::new(2)])).expect("fires");
  match action {
    Action::Proceed(rewritten) => {
      assert_eq!(rewritten.val_li[1], OwnedDatum::Text("U".into()));
    }
    other => panic!("unexpected action {other:?}"),
  }
}

#[test]
fn inserting_and_updating_predicates_select_the_branch() {
  let trigger = compile_trigger(
    "CREATE OR REPLACE TRIGGER t_biu
     BEFORE INSERT OR UPDATE ON t
     FOR EACH ROW
     BEGIN
       IF INSERTING THEN
         :NEW.name := 'I';
       ELSIF UPDATING THEN
         :NEW.name := 'U';
       END IF;
     END;",
  )
  .expect("compiles");
  let meta = table_meta();
  let set = set_of(&trigger, &meta);
  let mut host = OracleHost::new(vec![trigger], meta.clone());
  let mut spill = TestSpill::default();
  let guard = StackGuard::new(16);
  let mut runner = TriggerRunner::<_, _, OracleDialect>::new(
    &meta,
    &set,
    &mut host,
    &mut spill,
    &guard,
    ReplRole::Origin,
  );
  let inserted =
    block_on(runner.before_row(Event::Insert, None, row(1, "x"), &[])).expect("insert");
  match inserted {
    Action::Proceed(rewritten) => {
      assert_eq!(rewritten.val_li[1], OwnedDatum::Text("I".into()));
    }
    other => panic!("unexpected action {other:?}"),
  }
  let old = row(1, "x");
  let updated =
    block_on(runner.before_row(Event::Update, Some(&old), row(1, "x"), &[])).expect("update");
  match updated {
    Action::Proceed(rewritten) => {
      assert_eq!(rewritten.val_li[1], OwnedDatum::Text("U".into()));
    }
    other => panic!("unexpected action {other:?}"),
  }
}

#[test]
fn updating_of_column_is_resolved_into_the_descriptor() {
  let trigger = compile_trigger(
    "CREATE OR REPLACE TRIGGER t_bu
     BEFORE UPDATE OF name ON t
     FOR EACH ROW
     BEGIN
       NULL;
     END;",
  )
  .expect("compiles");
  let meta = table_meta();
  let descriptor = trigger.meta_for(&meta);
  assert_eq!(descriptor.update_col_li, vec![ColId::new(2)]);
  assert_eq!(trigger.update_col_li, vec![String::from("NAME")]);
  assert_eq!(descriptor.level, Level::Row);
  assert_eq!(descriptor.timing, Timing::Before);
}

#[test]
fn declare_initializer_can_reference_new_values() {
  let trigger = compile_trigger(
    "CREATE OR REPLACE TRIGGER t_bi
     BEFORE INSERT ON t
     FOR EACH ROW
     DECLARE
       v NUMBER := :NEW.id;
     BEGIN
       :NEW.id := v + 1;
     END;",
  )
  .expect("compiles");
  let meta = table_meta();
  let set = set_of(&trigger, &meta);
  let mut host = OracleHost::new(vec![trigger], meta.clone());
  let mut spill = TestSpill::default();
  let guard = StackGuard::new(16);
  let mut runner = TriggerRunner::<_, _, OracleDialect>::new(
    &meta,
    &set,
    &mut host,
    &mut spill,
    &guard,
    ReplRole::Origin,
  );
  let action = block_on(runner.before_row(Event::Insert, None, row(5, "x"), &[])).expect("fires");
  match action {
    Action::Proceed(rewritten) => {
      assert_eq!(rewritten.val_li[0], OwnedDatum::Int8(6));
    }
    other => panic!("unexpected action {other:?}"),
  }
}

#[test]
fn statement_level_rejects_row_references() {
  let error = compile_trigger(
    "CREATE OR REPLACE TRIGGER t_bs
     AFTER INSERT ON t
     BEGIN
       :NEW.id := 1;
     END;",
  )
  .expect_err("row reference is rejected");
  assert!(matches!(error, Error::TriggerRowRefStatement));
}

#[test]
fn after_trigger_rejects_new_assignments() {
  let error = compile_trigger(
    "CREATE OR REPLACE TRIGGER t_ai
     AFTER INSERT ON t
     FOR EACH ROW
     BEGIN
       :NEW.name := 'x';
     END;",
  )
  .expect_err("AFTER write is rejected");
  assert!(matches!(error, Error::TriggerNewImmutable));
}

#[test]
fn delete_trigger_rejects_new_assignments() {
  let error = compile_trigger(
    "CREATE OR REPLACE TRIGGER t_bd
     BEFORE DELETE ON t
     FOR EACH ROW
     BEGIN
       :NEW.name := 'x';
     END;",
  )
  .expect_err("DELETE has no NEW row");
  assert!(matches!(error, Error::TriggerNewImmutable));
}

#[test]
fn old_reference_is_never_writable() {
  let error = compile_trigger(
    "CREATE OR REPLACE TRIGGER t_bu
     BEFORE UPDATE ON t
     FOR EACH ROW
     BEGIN
       :OLD.name := 'x';
     END;",
  )
  .expect_err("OLD write is rejected");
  assert!(matches!(error, Error::TriggerOldImmutable));
}

#[test]
fn before_delete_runs_without_suppressing_the_row() {
  let trigger = compile_trigger(
    "CREATE OR REPLACE TRIGGER t_bd
     BEFORE DELETE ON t
     FOR EACH ROW
     WHEN (OLD.name = 'keep')
     BEGIN
       NULL;
     END;",
  )
  .expect("compiles");
  let meta = table_meta();
  let set = set_of(&trigger, &meta);
  let mut host = OracleHost::new(vec![trigger], meta.clone());
  let mut spill = TestSpill::default();
  let guard = StackGuard::new(16);
  let mut runner = TriggerRunner::<_, _, OracleDialect>::new(
    &meta,
    &set,
    &mut host,
    &mut spill,
    &guard,
    ReplRole::Origin,
  );
  let old = row(1, "keep");
  let action = block_on(runner.before_delete(&old)).expect("fires");
  assert_eq!(action, Action::Continue);
}

#[test]
fn trigger_body_binds_new_columns_into_sql() {
  let trigger = compile_trigger(
    "CREATE OR REPLACE TRIGGER t_ai
     AFTER INSERT ON t
     FOR EACH ROW
     BEGIN
       INSERT INTO log VALUES (:NEW.id);
     END;",
  )
  .expect("compiles");
  let meta = table_meta();
  let set = set_of(&trigger, &meta);
  let mut host = OracleHost::new(vec![trigger], meta.clone());
  let mut spill = TestSpill::default();
  let guard = StackGuard::new(16);
  let mut runner = TriggerRunner::<_, _, OracleDialect>::new(
    &meta,
    &set,
    &mut host,
    &mut spill,
    &guard,
    ReplRole::Origin,
  );
  let new = row(7, "x");
  block_on(runner.after_row(Event::Insert, None, Some(&new), &[], None)).expect("fires");
  drop(runner);
  let (sql, arg_li) = host.inner.inner().exec_li.last().expect("logged statement");
  assert!(sql.contains("INSERT INTO log"));
  assert_eq!(arg_li, &vec![OwnedDatum::Int8(7)]);
}

#[test]
fn statement_trigger_runs_builtin_output() {
  let trigger = compile_trigger(
    "CREATE OR REPLACE TRIGGER t_ais
     AFTER INSERT ON t
     BEGIN
       DBMS_OUTPUT.ENABLE;
       DBMS_OUTPUT.PUT_LINE('stmt');
     END;",
  )
  .expect("compiles");
  let meta = table_meta();
  let set = set_of(&trigger, &meta);
  let mut host = OracleHost::new(vec![trigger], meta.clone());
  let mut spill = TestSpill::default();
  let guard = StackGuard::new(16);
  let mut runner = TriggerRunner::<_, _, OracleDialect>::new(
    &meta,
    &set,
    &mut host,
    &mut spill,
    &guard,
    ReplRole::Origin,
  );
  block_on(runner.fire_statement(Timing::After, Event::Insert, &[], None)).expect("fires");
  assert_eq!(host.inner.output().contents(), "stmt\n");
}

#[test]
fn deleting_predicate_selects_the_delete_branch() {
  let trigger = compile_trigger(
    "CREATE OR REPLACE TRIGGER t_bd
     BEFORE DELETE ON t
     FOR EACH ROW
     BEGIN
       IF DELETING THEN
         DBMS_OUTPUT.ENABLE;
         DBMS_OUTPUT.PUT_LINE('deleting');
       END IF;
     END;",
  )
  .expect("compiles");
  let meta = table_meta();
  let set = set_of(&trigger, &meta);
  let mut host = OracleHost::new(vec![trigger], meta.clone());
  let mut spill = TestSpill::default();
  let guard = StackGuard::new(16);
  let mut runner = TriggerRunner::<_, _, OracleDialect>::new(
    &meta,
    &set,
    &mut host,
    &mut spill,
    &guard,
    ReplRole::Origin,
  );
  let old = row(1, "gone");
  let action = block_on(runner.before_delete(&old)).expect("fires");
  assert_eq!(action, Action::Continue);
  drop(runner);
  assert_eq!(host.inner.output().contents(), "deleting\n");
}

#[test]
fn when_on_statement_trigger_is_rejected() {
  let error = compile_trigger(
    "CREATE OR REPLACE TRIGGER t_bs
     AFTER INSERT ON t
     WHEN (NEW.name = 'x')
     BEGIN
       NULL;
     END;",
  )
  .expect_err("statement WHEN is rejected");
  assert!(matches!(error, Error::Parse { .. }));
}
