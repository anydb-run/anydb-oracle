mod support;

use anydb_oracle_sysview::{DictRow, Error, ORACLE_VERSION};
use support::{catalog, session_app, session_app_dba, session_hr, session_secret};

fn find_row<'a>(row_li: &'a [DictRow], key: &str, value: &str) -> &'a DictRow {
  row_li
    .iter()
    .find(|row| row.text_value(key) == Some(value))
    .expect("dictionary row")
}

#[test]
fn org_isolation_holds_for_each_session() {
  let cat = catalog();
  let hr_li = cat
    .view_row_li("ALL_TABLES", &session_hr())
    .expect("ALL_TABLES");
  let job_history = find_row(&hr_li, "TABLE_NAME", "JOB_HISTORY");
  assert_eq!(job_history.text_value("OWNER"), Some("HR"));
  assert!(
    hr_li
      .iter()
      .all(|row| row.text_value("OWNER") != Some("SECRET"))
  );

  let secret_li = cat
    .view_row_li("DBA_TABLES", &session_secret())
    .expect("DBA_TABLES");
  let hidden = find_row(&secret_li, "TABLE_NAME", "HIDDEN");
  assert_eq!(hidden.text_value("OWNER"), Some("SECRET"));
  assert!(
    secret_li
      .iter()
      .all(|row| row.text_value("TABLE_NAME") != Some("EMP"))
  );
}

#[test]
fn flyway_metadata_query_resolves() {
  let cat = catalog();
  let session = session_app();
  let table_li = cat
    .view_row_li("USER_TABLES", &session)
    .expect("USER_TABLES");
  let emp = find_row(&table_li, "TABLE_NAME", "EMP");
  assert_eq!(emp.text_value("STATUS"), Some("VALID"));
  assert_eq!(emp.text_value("TABLESPACE_NAME"), Some("USERS"));
  assert_eq!(emp.text_value("TEMPORARY"), Some("N"));

  let constraint_li = cat
    .view_row_li("ALL_CONSTRAINTS", &session)
    .expect("ALL_CONSTRAINTS");
  let pk = find_row(&constraint_li, "CONSTRAINT_NAME", "PK_EMP");
  assert_eq!(pk.text_value("CONSTRAINT_TYPE"), Some("P"));
  assert_eq!(pk.text_value("INDEX_NAME"), Some("PK_EMP"));
  assert_eq!(pk.text_value("STATUS"), Some("ENABLED"));
  assert_eq!(pk.text_value("GENERATED"), Some("USER NAME"));
  let fk = find_row(&constraint_li, "CONSTRAINT_NAME", "FK_DEPT");
  assert_eq!(fk.text_value("CONSTRAINT_TYPE"), Some("R"));
  assert_eq!(fk.text_value("DELETE_RULE"), Some("NO ACTION"));
  assert!(fk.is_null("INDEX_NAME"));
  let uk = find_row(&constraint_li, "CONSTRAINT_NAME", "UK_ENAME");
  assert_eq!(uk.text_value("GENERATED"), Some("USER NAME"));
  assert!(uk.is_null("INDEX_NAME"));

  let version_li = cat.view_row_li("V$VERSION", &session).expect("V$VERSION");
  assert!(
    version_li[0]
      .text_value("BANNER")
      .is_some_and(|banner| banner.contains("19c"))
  );
  assert_eq!(version_li[0].int_value("CON_ID"), Some(1));

  let nls_li = cat
    .view_row_li("NLS_DATABASE_PARAMETERS", &session)
    .expect("NLS_DATABASE_PARAMETERS");
  let charset = find_row(&nls_li, "PARAMETER", "NLS_CHARACTERSET");
  assert_eq!(charset.text_value("VALUE"), Some("AL32UTF8"));
}

#[test]
fn liquibase_metadata_query_resolves() {
  let cat = catalog();
  let session = session_app();

  let view_li = cat.view_row_li("ALL_VIEWS", &session).expect("ALL_VIEWS");
  let view = find_row(&view_li, "VIEW_NAME", "V_EMP");
  let text = view.text_value("TEXT").expect("view text");
  assert!(text.contains("SELECT EMPNO"));
  assert!(text.contains("FROM EMP"));
  assert!(view.int_value("TEXT_LENGTH").is_some_and(|len| len > 0));

  let index_li = cat
    .view_row_li("ALL_INDEXES", &session)
    .expect("ALL_INDEXES");
  let unique = find_row(&index_li, "INDEX_NAME", "PK_EMP");
  assert_eq!(unique.text_value("UNIQUENESS"), Some("UNIQUE"));
  assert_eq!(unique.text_value("CONSTRAINT_INDEX"), Some("YES"));
  let normal = find_row(&index_li, "INDEX_NAME", "IDX_EMP_NAME");
  assert_eq!(normal.text_value("UNIQUENESS"), Some("NONUNIQUE"));
  assert_eq!(normal.text_value("CONSTRAINT_INDEX"), Some("NO"));
  assert_eq!(normal.text_value("TABLE_NAME"), Some("EMP"));

  let ind_li = cat
    .view_row_li("ALL_IND_COLUMNS", &session)
    .expect("ALL_IND_COLUMNS");
  let ind = find_row(&ind_li, "INDEX_NAME", "IDX_EMP_NAME");
  assert_eq!(ind.text_value("COLUMN_NAME"), Some("ENAME"));
  assert_eq!(ind.int_value("COLUMN_POSITION"), Some(1));
  assert_eq!(ind.text_value("DESCEND"), Some("ASC"));

  let seq_li = cat
    .view_row_li("ALL_SEQUENCES", &session)
    .expect("ALL_SEQUENCES");
  let seq = find_row(&seq_li, "SEQUENCE_NAME", "SEQ_EMP");
  assert_eq!(seq.int_value("MIN_VALUE"), Some(1));
  assert_eq!(seq.int_value("MAX_VALUE"), Some(1_000_000));
  assert_eq!(seq.int_value("INCREMENT_BY"), Some(1));
  assert_eq!(seq.int_value("LAST_NUMBER"), Some(42));
  assert_eq!(seq.text_value("CYCLE_FLAG"), Some("N"));
}

#[test]
fn hibernate_metadata_query_resolves() {
  let cat = catalog();
  let session = session_app();

  let column_li = cat
    .view_row_li("ALL_TAB_COLUMNS", &session)
    .expect("ALL_TAB_COLUMNS");
  let empno = column_li
    .iter()
    .find(|row| {
      row.text_value("TABLE_NAME") == Some("EMP") && row.text_value("COLUMN_NAME") == Some("EMPNO")
    })
    .expect("EMPNO");
  assert_eq!(empno.text_value("DATA_TYPE"), Some("NUMBER"));
  assert_eq!(empno.text_value("NULLABLE"), Some("N"));
  assert_eq!(empno.int_value("DATA_PRECISION"), Some(4));
  assert_eq!(empno.int_value("DATA_SCALE"), Some(0));
  assert_eq!(empno.int_value("COLUMN_ID"), Some(1));
  assert_eq!(empno.int_value("ORIGIN_CON_ID"), Some(1));

  let ename = column_li
    .iter()
    .find(|row| {
      row.text_value("TABLE_NAME") == Some("EMP") && row.text_value("COLUMN_NAME") == Some("ENAME")
    })
    .expect("ENAME");
  assert_eq!(ename.text_value("DATA_TYPE"), Some("VARCHAR2"));
  assert_eq!(ename.text_value("NULLABLE"), Some("Y"));
  assert_eq!(ename.int_value("DATA_LENGTH"), Some(20));
  assert_eq!(ename.int_value("CHAR_LENGTH"), Some(20));

  let sal = column_li
    .iter()
    .find(|row| {
      row.text_value("TABLE_NAME") == Some("EMP") && row.text_value("COLUMN_NAME") == Some("SAL")
    })
    .expect("SAL");
  assert_eq!(sal.int_value("DATA_PRECISION"), Some(7));
  assert_eq!(sal.int_value("DATA_SCALE"), Some(2));

  let comment_li = cat
    .view_row_li("ALL_TAB_COMMENTS", &session)
    .expect("ALL_TAB_COMMENTS");
  let emp = find_row(&comment_li, "TABLE_NAME", "EMP");
  assert_eq!(emp.text_value("TABLE_TYPE"), Some("TABLE"));
  assert_eq!(emp.text_value("COMMENTS"), Some("Employee master"));

  let col_comment_li = cat
    .view_row_li("ALL_COL_COMMENTS", &session)
    .expect("ALL_COL_COMMENTS");
  let empno_comment = col_comment_li
    .iter()
    .find(|row| {
      row.text_value("TABLE_NAME") == Some("EMP") && row.text_value("COLUMN_NAME") == Some("EMPNO")
    })
    .expect("EMPNO comment");
  assert_eq!(
    empno_comment.text_value("COMMENTS"),
    Some("Employee number")
  );

  let cons_col_li = cat
    .view_row_li("ALL_CONS_COLUMNS", &session)
    .expect("ALL_CONS_COLUMNS");
  let pk_col = find_row(&cons_col_li, "CONSTRAINT_NAME", "PK_EMP");
  assert_eq!(pk_col.text_value("COLUMN_NAME"), Some("EMPNO"));
  assert_eq!(pk_col.int_value("POSITION"), Some(1));
}

#[test]
fn sqlalchemy_metadata_query_resolves() {
  let cat = catalog();
  let session = session_app();

  let synonym_li = cat
    .view_row_li("ALL_SYNONYMS", &session)
    .expect("ALL_SYNONYMS");
  let synonym = find_row(&synonym_li, "SYNONYM_NAME", "EMP_SYN");
  assert_eq!(synonym.text_value("TABLE_OWNER"), Some("APP"));
  assert_eq!(synonym.text_value("TABLE_NAME"), Some("EMP"));
  assert!(synonym.is_null("DB_LINK"));

  let source_li = cat.view_row_li("ALL_SOURCE", &session).expect("ALL_SOURCE");
  assert_eq!(source_li.len(), 3);
  let source = source_li
    .iter()
    .find(|row| row.int_value("LINE") == Some(1))
    .expect("first source line");
  assert_eq!(source.text_value("NAME"), Some("TRG_EMP"));
  assert_eq!(source.text_value("TYPE"), Some("TRIGGER"));
  assert_eq!(source.text_value("TEXT"), Some("BEGIN"));

  let object_li = cat
    .view_row_li("ALL_OBJECTS", &session)
    .expect("ALL_OBJECTS");
  let table = find_row(&object_li, "OBJECT_NAME", "EMP");
  assert_eq!(table.text_value("OBJECT_TYPE"), Some("TABLE"));
  assert_eq!(table.int_value("OBJECT_ID"), Some(1001));
  assert_eq!(table.int_value("DATA_OBJECT_ID"), Some(1001));
  let view = find_row(&object_li, "OBJECT_NAME", "V_EMP");
  assert_eq!(view.text_value("OBJECT_TYPE"), Some("VIEW"));
  let seq = find_row(&object_li, "OBJECT_NAME", "SEQ_EMP");
  assert_eq!(seq.text_value("OBJECT_TYPE"), Some("SEQUENCE"));
  let trigger = find_row(&object_li, "OBJECT_NAME", "TRG_EMP");
  assert_eq!(trigger.text_value("OBJECT_TYPE"), Some("TRIGGER"));
  let index = find_row(&object_li, "OBJECT_NAME", "PK_EMP");
  assert_eq!(index.text_value("OBJECT_TYPE"), Some("INDEX"));
  assert_eq!(index.int_value("OBJECT_ID"), Some(5001));
  let synonym = find_row(&object_li, "OBJECT_NAME", "EMP_SYN");
  assert_eq!(synonym.text_value("OBJECT_TYPE"), Some("SYNONYM"));
  assert_eq!(synonym.int_value("OBJECT_ID"), Some(4001));
  let dual = find_row(&object_li, "OBJECT_NAME", "DUAL");
  assert_eq!(dual.text_value("OWNER"), Some("SYS"));
  assert_eq!(dual.text_value("OBJECT_TYPE"), Some("TABLE"));

  let user_li = cat.view_row_li("ALL_USERS", &session).expect("ALL_USERS");
  assert_eq!(user_li.len(), 3);
}

#[test]
fn dbeaver_probe_resolves() {
  let cat = catalog();
  let dba = session_app_dba();
  let user = session_app();

  let instance_li = cat.view_row_li("V$INSTANCE", &user).expect("V$INSTANCE");
  let instance = &instance_li[0];
  assert_eq!(instance.text_value("STATUS"), Some("OPEN"));
  assert_eq!(instance.text_value("VERSION"), Some(ORACLE_VERSION));
  assert_eq!(instance.text_value("DATABASE_STATUS"), Some("ACTIVE"));
  assert_eq!(instance.int_value("CON_ID"), Some(1));

  for view in ["V$DATABASE", "V$SESSION"] {
    assert!(matches!(
      cat.view_row_li(view, &user),
      Err(Error::DbaRequired(name)) if name == view
    ));
  }

  let database_li = cat.view_row_li("V$DATABASE", &dba).expect("V$DATABASE");
  let database = &database_li[0];
  assert_eq!(database.text_value("NAME"), Some("ORCL"));
  assert_eq!(database.text_value("OPEN_MODE"), Some("READ WRITE"));
  assert_eq!(database.int_value("DBID"), Some(1));
  assert_eq!(database.int_value("CON_ID"), Some(1));

  let session_li = cat.view_row_li("V$SESSION", &dba).expect("V$SESSION");
  let caller = &session_li[0];
  assert_eq!(caller.text_value("USERNAME"), Some("APP"));
  assert_eq!(caller.text_value("SCHEMANAME"), Some("APP"));
  assert_eq!(caller.text_value("STATUS"), Some("ACTIVE"));
  assert_eq!(caller.int_value("CON_ID"), Some(1));

  let db_nls_li = cat
    .view_row_li("NLS_DATABASE_PARAMETERS", &user)
    .expect("NLS_DATABASE_PARAMETERS");
  let db_date = find_row(&db_nls_li, "PARAMETER", "NLS_DATE_FORMAT");
  assert_eq!(db_date.text_value("VALUE"), Some("DD-MON-RR"));
  let session_nls_li = cat
    .view_row_li("NLS_SESSION_PARAMETERS", &user)
    .expect("NLS_SESSION_PARAMETERS");
  let session_date = find_row(&session_nls_li, "PARAMETER", "NLS_DATE_FORMAT");
  assert_eq!(
    session_date.text_value("VALUE"),
    Some("YYYY-MM-DD HH24:MI:SS")
  );

  let object_li = cat.view_row_li("DBA_OBJECTS", &dba).expect("DBA_OBJECTS");
  assert!(
    object_li
      .iter()
      .any(|row| row.text_value("OBJECT_NAME") == Some("V_SECRET"))
  );
  assert!(
    !object_li
      .iter()
      .any(|row| row.text_value("OBJECT_NAME") == Some("HIDDEN"))
  );

  let table_li = cat.view_row_li("DBA_TABLES", &dba).expect("DBA_TABLES");
  assert_eq!(table_li.len(), 4);
  assert_eq!(
    find_row(&table_li, "TABLE_NAME", "DUAL").text_value("OWNER"),
    Some("SYS")
  );

  let usage_li = cat
    .view_row_li("DBA_ANYDB_USAGE", &dba)
    .expect("DBA_ANYDB_USAGE");
  let usage = &usage_li[0];
  assert_eq!(usage.int_value("ORG_ID"), Some(7));
  assert_eq!(usage.int_value("DB_ID"), Some(1));
  assert_eq!(usage.int_value("ROLE_ID"), Some(10));
  assert_eq!(usage.uint_value("READ_OP_CNT"), Some(3));
  assert_eq!(usage.uint_value("WRITE_OP_CNT"), Some(4));
}
