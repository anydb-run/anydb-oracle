//! Oracle `ORA-xxxxx` catalogue coverage and deterministic ordering.

use anydb_oracle_err::{
  ORA_CNT, ORA_CONNECT_BY_LOOP, ORA_MERGE_SOURCE_UNSTABLE, ORA_SEQUENCE_NOT_YET_DEFINED,
  format_ora_code, lookup_condition, lookup_ora, lookup_sqlstate, ora_iter,
};

/// Codes the Oracle front end, dialect policy and PL/SQL runtime emit.
const REQUIRED_ORA_LI: &[u32] = &[
  1, 18, 36, 54, 60, 600, 900, 904, 923, 932, 933, 942, 955, 1013, 1017, 1031, 1400, 1403, 1422,
  1426, 1436, 1453, 1476, 1722, 1830, 2091, 2290, 2291, 2292, 2396, 3001, 3113, 6502, 6511, 6512,
  6550, 6572, 6578, 8002, 8177, 12514, 12592, 20000, 30926,
];

/// `ORA-xxxxx` codes IvorySQL 6 (including `contrib/ivorysql_ora`) or orafce
/// reference verbatim.
const UPSTREAM_ORA_LI: &[u32] = &[
  923, 932, 1001, 1403, 1422, 1428, 1476, 1482, 1489, 1705, 1719, 1760, 1799, 1830, 1843, 1861,
  2303, 4063, 6502, 6510, 6512, 6572, 6578, 23322, 29262, 29274,
];

#[test]
fn every_required_code_is_catalogued() {
  for ora in REQUIRED_ORA_LI {
    let Some(spec) = lookup_ora(*ora) else {
      panic!("missing ORA-{ora:05}");
    };
    assert_eq!(spec.ora, *ora);
    assert_eq!(spec.code, format_ora_code(*ora));
    assert_eq!(spec.sqlstate.len(), 5, "{}", spec.code);
    assert!(!spec.message.is_empty(), "{}", spec.code);
  }
}

#[test]
fn upstream_referenced_code_is_catalogued() {
  for ora in UPSTREAM_ORA_LI {
    assert!(lookup_ora(*ora).is_some(), "missing ORA-{ora:05}");
  }
}

#[test]
fn runtime_diagnostics_have_named_codes() {
  for (ora, code) in [
    (ORA_CONNECT_BY_LOOP, "ORA-01436"),
    (ORA_SEQUENCE_NOT_YET_DEFINED, "ORA-08002"),
    (ORA_MERGE_SOURCE_UNSTABLE, "ORA-30926"),
  ] {
    let Some(spec) = lookup_ora(ora) else {
      panic!("missing {code}");
    };
    assert_eq!(spec.code, code);
    assert_eq!(spec.sqlstate.len(), 5);
  }
}

#[test]
fn sequence_prerequisite_sqlstate_resolves_to_ora_08002() {
  let Some(spec) = lookup_sqlstate("55000") else {
    panic!("missing SQLSTATE 55000");
  };
  assert_eq!(spec.ora, ORA_SEQUENCE_NOT_YET_DEFINED);
}

#[test]
fn canonical_row_keeps_its_sqlstate_and_condition() {
  let case_li = [
    (1_u32, "23000", "DUP_VAL_ON_INDEX"),
    (1403, "02000", "NO_DATA_FOUND"),
    (1422, "21000", "TOO_MANY_ROWS"),
    (1476, "22012", "ZERO_DIVIDE"),
    (1722, "22018", "INVALID_NUMBER"),
    (6502, "65000", "VALUE_ERROR"),
    (8177, "40001", ""),
    (20000, "HY000", ""),
  ];
  for (ora, sqlstate, condition) in case_li {
    let Some(spec) = lookup_ora(ora) else {
      panic!("missing ORA-{ora:05}");
    };
    assert_eq!(spec.sqlstate, sqlstate, "{}", spec.code);
    assert_eq!(spec.condition, condition, "{}", spec.code);
  }
}

#[test]
fn catalogue_is_sorted_complete_and_unique() {
  assert_eq!(ora_iter().count(), ORA_CNT);
  let mut ora_li = Vec::with_capacity(ORA_CNT);
  let mut condition_li = Vec::new();
  for spec in ora_iter() {
    assert_eq!(spec.code, format_ora_code(spec.ora));
    assert_eq!(spec.sqlstate.len(), 5, "{}", spec.code);
    assert!(
      spec
        .sqlstate
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric()),
      "{} has SQLSTATE {}",
      spec.code,
      spec.sqlstate
    );
    assert!(!spec.message.is_empty(), "{}", spec.code);
    assert!(
      spec.condition.is_empty()
        || spec
          .condition
          .bytes()
          .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b'_'),
      "{} has condition {}",
      spec.code,
      spec.condition
    );
    ora_li.push(spec.ora);
    if !spec.condition.is_empty() {
      condition_li.push(spec.condition);
    }
  }
  assert!(ora_li.is_sorted());
  let ora_cnt = ora_li.len();
  ora_li.dedup();
  assert_eq!(ora_li.len(), ora_cnt, "duplicate ORA number");
  condition_li.sort_unstable();
  let condition_cnt = condition_li.len();
  condition_li.dedup();
  assert_eq!(condition_li.len(), condition_cnt, "duplicate condition");
}

#[test]
fn sqlstate_lookup_returns_the_lowest_ora_entry() {
  let Some(integrity) = lookup_sqlstate("23000") else {
    panic!("missing SQLSTATE 23000");
  };
  assert_eq!(integrity.ora, 1);
  assert_eq!(integrity.sqlstate, "23000");
  let Some(no_data) = lookup_sqlstate("02000") else {
    panic!("missing SQLSTATE 02000");
  };
  assert_eq!(no_data.ora, 1403);
  let Some(statement) = lookup_sqlstate("42000") else {
    panic!("missing SQLSTATE 42000");
  };
  assert_eq!(statement.ora, 54);
  let Some(plsql) = lookup_sqlstate("65000") else {
    panic!("missing SQLSTATE 65000");
  };
  assert_eq!(plsql.ora, 4061);
  assert!(lookup_sqlstate("99999").is_none());
  assert!(lookup_sqlstate("2300").is_none());
  assert!(lookup_sqlstate("").is_none());
}

#[test]
fn condition_lookup_is_case_insensitive() {
  let Some(no_data) = lookup_condition("no_data_found") else {
    panic!("missing NO_DATA_FOUND");
  };
  assert_eq!(no_data.ora, 1403);
  let Some(zero) = lookup_condition("ZERO_DIVIDE") else {
    panic!("missing ZERO_DIVIDE");
  };
  assert_eq!(zero.ora, 1476);
  for spec in ora_iter().filter(|spec| !spec.condition.is_empty()) {
    let Some(upper) = lookup_condition(spec.condition) else {
      panic!("missing condition {}", spec.condition);
    };
    assert_eq!(upper.ora, spec.ora, "{}", spec.condition);
    let lower = spec.condition.to_ascii_lowercase();
    let Some(folded) = lookup_condition(&lower) else {
      panic!("missing lowercase condition {lower}");
    };
    assert_eq!(folded.ora, spec.ora, "{lower}");
  }
  assert!(lookup_condition("not_a_condition").is_none());
  assert!(lookup_condition("").is_none());
}
