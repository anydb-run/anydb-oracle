mod support;

use anydb_oracle_sysview::{DictRow, Error, SYSTEM_VIEW_LI};
use support::{catalog, session_app, session_app_dba, session_hr, session_secret};

/// Identity columns rendered before the shared `UsageCounter` slots.
const USAGE_IDENTITY_COL_CNT: usize = 3;

fn text_column<'a>(row_li: &'a [DictRow], key: &str) -> Vec<&'a str> {
  let mut value_li: Vec<&str> = row_li
    .iter()
    .filter_map(|row| row.text_value(key))
    .collect();
  value_li.sort_unstable();
  value_li
}

#[test]
fn user_view_only_returns_owned_row() {
  let cat = catalog();
  let app_li = cat
    .view_row_li("USER_TABLES", &session_app())
    .expect("USER_TABLES");
  assert_eq!(text_column(&app_li, "TABLE_NAME"), vec!["DEPT", "EMP"]);

  let hr_li = cat
    .view_row_li("USER_TABLES", &session_hr())
    .expect("USER_TABLES");
  assert_eq!(text_column(&hr_li, "TABLE_NAME"), vec!["JOB_HISTORY"]);

  let column_li = cat
    .view_row_li("USER_TAB_COLUMNS", &session_hr())
    .expect("USER_TAB_COLUMNS");
  assert_eq!(
    text_column(&column_li, "TABLE_NAME"),
    vec!["JOB_HISTORY", "JOB_HISTORY"]
  );
}

#[test]
fn all_view_follows_schema_grant() {
  let cat = catalog();
  let app_li = cat
    .view_row_li("ALL_TABLES", &session_app())
    .expect("ALL_TABLES");
  assert_eq!(
    text_column(&app_li, "TABLE_NAME"),
    vec!["DEPT", "DUAL", "EMP", "JOB_HISTORY"]
  );

  let hr_li = cat
    .view_row_li("ALL_TABLES", &session_hr())
    .expect("ALL_TABLES");
  assert_eq!(
    text_column(&hr_li, "TABLE_NAME"),
    vec!["DUAL", "JOB_HISTORY"]
  );

  let view_li = cat
    .view_row_li("ALL_VIEWS", &session_app())
    .expect("ALL_VIEWS");
  assert_eq!(text_column(&view_li, "VIEW_NAME"), vec!["V_EMP"]);
}

#[test]
fn dba_view_requires_the_privilege() {
  let cat = catalog();
  for view in ["DBA_TABLES", "DBA_OBJECTS", "DBA_USERS"] {
    assert!(matches!(
      cat.view_row_li(view, &session_app()),
      Err(Error::DbaRequired(name)) if name == view
    ));
  }
  for view in ["V$SESSION", "V$DATABASE"] {
    assert!(matches!(
      cat.view_row_li(view, &session_app()),
      Err(Error::DbaRequired(name)) if name == view
    ));
  }
  assert!(matches!(
    cat.view_row_li("DBA_ANYDB_USAGE", &session_app()),
    Err(Error::DbaRequired(name)) if name == "DBA_ANYDB_USAGE"
  ));
}

#[test]
fn dba_view_never_crosses_the_org_boundary() {
  let cat = catalog();
  let dba_li = cat
    .view_row_li("DBA_TABLES", &session_app_dba())
    .expect("DBA_TABLES");
  assert_eq!(
    text_column(&dba_li, "TABLE_NAME"),
    vec!["DEPT", "DUAL", "EMP", "JOB_HISTORY"]
  );

  let object_li = cat
    .view_row_li("DBA_OBJECTS", &session_app_dba())
    .expect("DBA_OBJECTS");
  let object_name_li = text_column(&object_li, "OBJECT_NAME");
  assert!(object_name_li.contains(&"V_SECRET"));
  assert!(!object_name_li.contains(&"HIDDEN"));

  let secret_li = cat
    .view_row_li("DBA_TABLES", &session_secret())
    .expect("DBA_TABLES");
  assert_eq!(
    text_column(&secret_li, "TABLE_NAME"),
    vec!["DUAL", "HIDDEN"]
  );
}

#[test]
fn metering_view_is_privileged_and_org_scoped() {
  let cat = catalog();
  let dba_li = cat
    .view_row_li("DBA_ANYDB_USAGE", &session_app_dba())
    .expect("DBA_ANYDB_USAGE");
  assert_eq!(dba_li.len(), 1);
  assert_eq!(dba_li[0].int_value("ORG_ID"), Some(7));
  assert_eq!(dba_li[0].int_value("ROLE_ID"), Some(10));
  assert_eq!(dba_li[0].uint_value("SQL_CPU_US"), Some(1_000));
  assert!(dba_li[0].value("LOGICAL_BYTE_DELTA").is_none());

  let secret_li = cat
    .view_row_li("DBA_ANYDB_USAGE", &session_secret())
    .expect("DBA_ANYDB_USAGE");
  assert_eq!(secret_li.len(), 1);
  assert_eq!(secret_li[0].int_value("ORG_ID"), Some(9));
  assert_eq!(secret_li[0].int_value("ROLE_ID"), Some(20));
}

#[test]
fn metering_rows_flatten_the_shared_counter_array() {
  let cat = catalog();
  let dba_li = cat
    .view_row_li("DBA_ANYDB_USAGE", &session_app_dba())
    .expect("DBA_ANYDB_USAGE");
  assert_eq!(dba_li.len(), 1);
  let datum_li = support::usage_counter().as_datum_array();
  // After the identity prefix the rendered cells must equal the shared engine
  // array slot for slot, proving the row carries no drifted field mapping.
  let cell_li: Vec<_> = dba_li[0].col_iter().skip(USAGE_IDENTITY_COL_CNT).collect();
  assert_eq!(cell_li.len(), datum_li.len());
  assert_eq!(cell_li[0].0, "SQL_CPU_US");
  assert_eq!(cell_li[6].0, "NET_BYTE_CNT");
  for ((name, cell), datum) in cell_li.into_iter().zip(datum_li) {
    assert_eq!(*cell, datum, "column {name} diverged from the shared array");
  }
}

#[test]
fn user_view_scopes_the_user_itself() {
  let cat = catalog();
  let user_li = cat
    .view_row_li("USER_USERS", &session_app())
    .expect("USER_USERS");
  assert_eq!(text_column(&user_li, "USERNAME"), vec!["APP"]);
  assert_eq!(user_li[0].text_value("ACCOUNT_STATUS"), Some("OPEN"));
  assert!(user_li[0].value("PROFILE").is_none());

  let all_li = cat
    .view_row_li("ALL_USERS", &session_app())
    .expect("ALL_USERS");
  assert_eq!(
    text_column(&all_li, "USERNAME"),
    vec!["APP", "HR", "REPORT"]
  );
  for private in [
    "ACCOUNT_STATUS",
    "DEFAULT_TABLESPACE",
    "TEMPORARY_TABLESPACE",
    "PROFILE",
    "PASSWORD_VERSIONS",
  ] {
    assert!(all_li[0].value(private).is_none(), "{private} leaked");
  }

  let dba_li = cat
    .view_row_li("DBA_USERS", &session_app_dba())
    .expect("DBA_USERS");
  assert_eq!(
    text_column(&dba_li, "USERNAME"),
    vec!["APP", "HR", "REPORT"]
  );
  assert_eq!(dba_li[0].text_value("PROFILE"), Some("DEFAULT"));
}

#[test]
fn every_canonical_view_is_synthesized() {
  let cat = catalog();
  let session = session_app_dba();
  for view in SYSTEM_VIEW_LI {
    let row_li = cat
      .view_row_li(view, &session)
      .unwrap_or_else(|error| panic!("{view}: {error}"));
    // Log miner rows arrive from the CDC pipeline, so the definition must not
    // fabricate a placeholder row.
    if view == "V$LOGMNR_CONTENTS" {
      assert!(row_li.is_empty(), "{view} fabricated a row");
    } else {
      assert!(!row_li.is_empty(), "{view} produced no row");
    }
  }
}

#[test]
fn unknown_view_is_rejected() {
  let cat = catalog();
  assert!(matches!(
    cat.view_row_li("ALL_MISSING", &session_app()),
    Err(Error::UnknownView(name)) if name == "ALL_MISSING"
  ));
}
