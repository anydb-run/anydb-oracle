use std::collections::BTreeSet;

use anydb_base::SchemaId;
use anydb_catalog::MetaKind;
use anydb_oracle_sysview::{
  DUAL_VIEW_ID, DictKind, Error, FixedKind, OracleSysView, ResolvedView, SYSTEM_OBJECT_KIND,
  SYSTEM_SCHEMA_ID, SYSTEM_TABLE_LI, SYSTEM_VIEW_LI, USAGE_TABLE_ID_LI, VIEW_ID_BEGIN, ViewFamily,
  canonical_view, is_system_table, is_view_name, resolve_view, view_id,
};
use anydb_sql_dialect::{
  BILLING_VIEW_BEGIN, BILLING_VIEW_END, SysViewProviderSpi, is_billing_view_id,
  is_org_scope_view_id, is_readonly_system_id,
};
use anydb_usage::{SYS_USAGE_ENGINE_DAILY, SYS_USAGE_ENGINE_HOURLY};

#[test]
fn system_schema_is_classified_case_insensitively() {
  for schema in ["SYS", "system", "SyS"] {
    assert!(OracleSysView::is_system_schema(schema));
  }
  assert!(!OracleSysView::is_system_schema("HR"));
  assert_eq!(
    OracleSysView::system_schema_id(),
    SchemaId::new(SYSTEM_SCHEMA_ID)
  );
  assert_eq!(OracleSysView::system_schema_name(), "SYS");
  assert_eq!(OracleSysView::implicit_system_schema(), None);
}

#[test]
fn only_catalog_view_of_a_system_schema_is_a_system_relation() {
  assert!(OracleSysView::is_system_relation("sys", "all_tables"));
  assert!(OracleSysView::is_system_relation("SYSTEM", "USER_TABLES"));
  assert!(OracleSysView::is_system_relation("sys", "v$version"));
  assert!(OracleSysView::is_system_relation("sys", "dual"));
  assert!(!OracleSysView::is_system_relation("hr", "dual"));
  assert!(!OracleSysView::is_system_relation("sys", "emp"));
  assert!(!OracleSysView::is_system_relation("hr", "all_tables"));
}

#[test]
fn dual_is_a_synthesized_system_table() {
  assert_eq!(SYSTEM_TABLE_LI, ["DUAL"]);
  assert!(is_system_table("dual"));
  assert!(!is_system_table("all_tables"));
}

#[test]
fn billing_range_and_readonly_range_do_not_overlap() {
  assert!(OracleSysView::is_billing_view(BILLING_VIEW_BEGIN));
  assert!(!OracleSysView::is_billing_view(BILLING_VIEW_END + 1));
  assert!(OracleSysView::is_org_scope_view(BILLING_VIEW_BEGIN));
  assert!(!OracleSysView::is_org_scope_view(BILLING_VIEW_END));
  assert!(OracleSysView::is_readonly_system_id(1));
  assert!(!OracleSysView::is_readonly_system_id(0));
  assert!(!OracleSysView::is_typeof_fn("typeof"));
}

#[test]
fn billing_range_delegates_to_the_shared_dialect_range() {
  for id in [
    BILLING_VIEW_BEGIN - 1,
    BILLING_VIEW_BEGIN,
    BILLING_VIEW_END,
    BILLING_VIEW_END + 1,
  ] {
    assert_eq!(OracleSysView::is_billing_view(id), is_billing_view_id(id));
    assert_eq!(
      OracleSysView::is_org_scope_view(id),
      is_org_scope_view_id(id)
    );
    assert_eq!(
      OracleSysView::is_readonly_system_id(id),
      is_readonly_system_id(id)
    );
  }
}

#[test]
fn dictionary_ids_stay_outside_the_shared_metering_range() {
  assert!(!OracleSysView::is_billing_view(VIEW_ID_BEGIN));
  assert!(!OracleSysView::is_billing_view(DUAL_VIEW_ID));
  for name in SYSTEM_VIEW_LI {
    let id = view_id(name).expect("canonical view id");
    assert!(
      !OracleSysView::is_billing_view(id),
      "{name} entered the metering range"
    );
    assert!(
      !OracleSysView::is_org_scope_view(id),
      "{name} entered the org metering range"
    );
    assert!(
      !OracleSysView::is_readonly_system_id(id),
      "{name} entered the read-only system range"
    );
  }
}

#[test]
fn canonical_view_resolves_known_name_only() {
  assert_eq!(canonical_view("all_tables").ok(), Some("ALL_TABLES"));
  assert_eq!(canonical_view("v$session").ok(), Some("V$SESSION"));
  assert_eq!(
    canonical_view("dba_anydb_usage").ok(),
    Some("DBA_ANYDB_USAGE")
  );
  assert!(matches!(
    canonical_view("v$missing"),
    Err(Error::UnknownView(name)) if name == "v$missing"
  ));
}

#[test]
fn canonical_catalogue_covers_every_family() {
  let base_li = [
    "TABLES",
    "TAB_COLUMNS",
    "TAB_COLS",
    "TAB_COMMENTS",
    "COL_COMMENTS",
    "CONSTRAINTS",
    "CONS_COLUMNS",
    "INDEXES",
    "IND_COLUMNS",
    "VIEWS",
    "SEQUENCES",
    "SYNONYMS",
    "OBJECTS",
    "USERS",
    "SOURCE",
    "TRIGGERS",
  ];
  let fixed_li = [
    "NLS_DATABASE_PARAMETERS",
    "NLS_SESSION_PARAMETERS",
    "V$VERSION",
    "V$SESSION",
    "V$INSTANCE",
    "V$DATABASE",
    "V$LOGMNR_CONTENTS",
    "DBA_ANYDB_USAGE",
  ];
  let mut expected_li = Vec::new();
  for family in ["USER", "ALL", "DBA"] {
    for base in base_li {
      expected_li.push(format!("{family}_{base}"));
    }
  }
  for fixed in fixed_li {
    expected_li.push(fixed.to_owned());
  }
  assert_eq!(expected_li.len(), SYSTEM_VIEW_LI.len());
  let unique: BTreeSet<&str> = SYSTEM_VIEW_LI.iter().copied().collect();
  assert_eq!(unique.len(), SYSTEM_VIEW_LI.len());
  for name in expected_li {
    assert!(
      SYSTEM_VIEW_LI.contains(&name.as_str()),
      "missing canonical view {name}"
    );
    assert!(is_view_name(&name));
  }
}

#[test]
fn resolver_classifies_prefix_and_fixed_name() {
  assert_eq!(
    resolve_view("user_tables").ok(),
    Some(ResolvedView::Prefixed {
      family: ViewFamily::User,
      kind: DictKind::Table,
    })
  );
  assert_eq!(
    resolve_view("ALL_TAB_COLUMNS").ok(),
    Some(ResolvedView::Prefixed {
      family: ViewFamily::All,
      kind: DictKind::TabColumn,
    })
  );
  assert_eq!(
    resolve_view("DBA_IND_COLUMNS").ok(),
    Some(ResolvedView::Prefixed {
      family: ViewFamily::Dba,
      kind: DictKind::IndColumn,
    })
  );
  assert_eq!(
    resolve_view("dba_anydb_usage").ok(),
    Some(ResolvedView::Fixed(FixedKind::AnyDbUsage))
  );
  assert_eq!(
    resolve_view("V$VERSION").ok(),
    Some(ResolvedView::Fixed(FixedKind::VVersion))
  );
  assert!(matches!(
    resolve_view("ALL_MISSING"),
    Err(Error::UnknownView(name)) if name == "ALL_MISSING"
  ));
  assert!(matches!(
    resolve_view("USER_ANYDB_USAGE"),
    Err(Error::UnknownView(_))
  ));
}

#[test]
fn system_view_and_metering_table_are_wired_to_the_shared_catalog() {
  assert_eq!(SYSTEM_OBJECT_KIND, MetaKind::View);
  assert_eq!(
    USAGE_TABLE_ID_LI,
    [SYS_USAGE_ENGINE_HOURLY, SYS_USAGE_ENGINE_DAILY]
  );
}
