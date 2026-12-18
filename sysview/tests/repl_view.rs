mod support;

use anydb_base::Tso;
use anydb_oracle_sysview::{DictLogmnrRow, Error};
use support::{
  DB, ORG, OTHER_ORG, catalog, session_app, session_app_dba, session_hr, session_secret,
};

/// Columns declared by the `V$LOGMNR_CONTENTS` contract.
const LOGMNR_COL_CNT: usize = 49;

/// Columns declared by the `V$DATABASE` contract.
const DATABASE_COL_CNT: usize = 26;

fn insert_row(scn: u64, rs_id: i64) -> DictLogmnrRow {
  DictLogmnrRow::new(ORG, DB, scn, scn + 3, "INSERT", 1)
    .with_table("APP", "EMP")
    .with_username("APP")
    .with_xid("1.2.3")
    .with_rs_id(rs_id)
}

#[test]
fn current_scn_follows_the_outbound_mapping_monotonically() {
  let mut cat = catalog();
  assert_eq!(cat.current_scn(), None);

  assert!(cat.advance_current_scn(Tso::new(21)));
  assert!(!cat.advance_current_scn(Tso::new(21)));
  assert!(cat.advance_current_scn(Tso::new(34)));
  assert!(!cat.advance_current_scn(Tso::new(30)));
  assert_eq!(cat.current_scn(), Some(Tso::new(34)));

  let row_li = cat
    .view_row_li("V$DATABASE", &session_app_dba())
    .expect("V$DATABASE");
  assert_eq!(row_li.len(), 1);
  assert_eq!(row_li[0].int_value("CURRENT_SCN"), Some(34));
  assert_eq!(row_li[0].clone().into_row().len(), DATABASE_COL_CNT);
}

#[test]
fn current_scn_is_null_until_the_stream_reports_one() {
  let cat = catalog();
  let row_li = cat
    .view_row_li("V$DATABASE", &session_app_dba())
    .expect("V$DATABASE");
  assert_eq!(row_li.len(), 1);
  assert_eq!(row_li[0].int_value("CURRENT_SCN"), None);
}

#[test]
fn logmnr_rows_require_the_dba_privilege() {
  let mut cat = catalog();
  cat.push_logmnr_row(insert_row(21, 7));
  assert!(matches!(
    cat.view_row_li("V$LOGMNR_CONTENTS", &session_app()),
    Err(Error::DbaRequired(name)) if name == "V$LOGMNR_CONTENTS"
  ));
  assert!(matches!(
    cat.view_row_li("V$LOGMNR_CONTENTS", &session_hr()),
    Err(Error::DbaRequired(name)) if name == "V$LOGMNR_CONTENTS"
  ));
}

#[test]
fn logmnr_rows_never_cross_the_org_boundary() {
  let mut cat = catalog();
  cat.push_logmnr_row(insert_row(21, 7));
  cat.push_logmnr_row(
    DictLogmnrRow::new(OTHER_ORG, DB, 22, 25, "DELETE", 2).with_table("SECRET", "HIDDEN"),
  );

  let row_li = cat
    .view_row_li("V$LOGMNR_CONTENTS", &session_app_dba())
    .expect("V$LOGMNR_CONTENTS");
  assert_eq!(row_li.len(), 1);
  assert_eq!(row_li[0].int_value("SCN"), Some(21));
  assert_eq!(row_li[0].text_value("OPERATION"), Some("INSERT"));
  assert_eq!(row_li[0].int_value("OPERATION_CODE"), Some(1));
  assert_eq!(row_li[0].int_value("COMMIT_SCN"), Some(24));
  assert_eq!(row_li[0].text_value("SEG_OWNER"), Some("APP"));
  assert_eq!(row_li[0].text_value("SEG_NAME"), Some("EMP"));
  assert_eq!(row_li[0].text_value("TABLE_NAME"), Some("EMP"));
  assert_eq!(row_li[0].text_value("USERNAME"), Some("APP"));
  assert_eq!(row_li[0].text_value("XID"), Some("1.2.3"));
  assert_eq!(row_li[0].int_value("RS_ID"), Some(7));
  assert_eq!(row_li[0].int_value("ROLLBACK"), Some(0));
  assert_eq!(row_li[0].clone().into_row().len(), LOGMNR_COL_CNT);

  let secret_li = cat
    .view_row_li("V$LOGMNR_CONTENTS", &session_secret())
    .expect("V$LOGMNR_CONTENTS");
  assert_eq!(secret_li.len(), 1);
  assert_eq!(secret_li[0].text_value("TABLE_NAME"), Some("HIDDEN"));
}

#[test]
fn logmnr_rows_stay_ordered_and_render_unset_cells_as_null() {
  let mut cat = catalog();
  cat.push_logmnr_row(insert_row(40, 2));
  cat.push_logmnr_row(insert_row(12, 9));
  cat.push_logmnr_row(insert_row(12, 3));

  let row_li = cat
    .view_row_li("V$LOGMNR_CONTENTS", &session_app_dba())
    .expect("V$LOGMNR_CONTENTS");
  let scn_li: Vec<Option<i64>> = row_li.iter().map(|row| row.int_value("SCN")).collect();
  assert_eq!(scn_li, [Some(12), Some(12), Some(40)]);
  assert_eq!(row_li[0].int_value("RS_ID"), Some(3));
  assert_eq!(row_li[1].int_value("RS_ID"), Some(9));
  assert_eq!(row_li[0].text_value("TIMESTAMP"), None);
  assert_eq!(row_li[0].text_value("ROW_ID"), None);
}

#[test]
fn logmnr_view_stays_empty_without_an_attached_stream() {
  let cat = catalog();
  assert!(!cat.has_logmnr_rows());
  let row_li = cat
    .view_row_li("V$LOGMNR_CONTENTS", &session_app_dba())
    .expect("V$LOGMNR_CONTENTS");
  assert!(row_li.is_empty());
}
