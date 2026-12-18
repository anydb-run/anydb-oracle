use core::num::NonZeroU32;

use anydb_base::{
  ColId, DatabaseId, IndexId, OrgId, RoleId, SchemaId, SqlType, TableId, TierPolicy,
};
use anydb_catalog::{
  ColumnMeta, ConstraintKind, ConstraintMeta, IndexMeta, MetaKind, MetaObject, OracleTableExt,
  ReplicaIdentity, TableMeta,
};
use anydb_oracle_sysview::{DictObject, DictObjectKind, DictTable};

fn table_meta() -> TableMeta {
  TableMeta {
    org_id: OrgId::new(7),
    db_id: DatabaseId::new(1),
    schema_id: SchemaId::new(10),
    table_id: TableId::new(1001),
    name: "EMP".into(),
    pg_oid: 42,
    phys_table_id: 1001,
    scope_id: None,
    temporary: false,
    unlogged: false,
    replica_identity: ReplicaIdentity::default(),
    relallfrozen: 0,
    table_version: 1,
    identity_col: None,
    column_li: vec![ColumnMeta::new(ColId::new(1), "EMPNO", SqlType::Numeric)],
    foreign_key_li: Vec::new(),
    constraint_li: vec![ConstraintMeta {
      name: "PK_EMP".into(),
      pg_oid: NonZeroU32::new(43).expect("non-zero test OID"),
      kind: ConstraintKind::PrimaryKey,
      conenforced: true,
      conperiod: false,
      convalidated: true,
      col_li: vec![ColId::new(1)],
      expr_raw: None,
    }],
    index_li: vec![IndexMeta {
      unique: true,
      ..IndexMeta::new(IndexId::new(1), "PK_EMP", 44, vec![ColId::new(1)])
    }],
    tier_policy: TierPolicy::HOT_ONLY,
    rls: false,
    force_rls: false,
    owner: RoleId::new(10),
  }
}

#[test]
fn table_metadata_binds_to_the_dictionary_descriptor() {
  let meta = table_meta();
  let table = DictTable::from_meta(&meta);
  assert_eq!(table.name, "EMP");
  assert_eq!(table.tablespace, "USERS");
  assert_eq!(table.column_li.len(), 1);
  assert_eq!(table.column_li[0].name, "EMPNO");
  assert_eq!(table.constraint_li.len(), 1);
  assert_eq!(table.constraint_li[0].oracle_type(), "P");
  assert_eq!(table.constraint_li[0].col_id_li, vec![ColId::new(1)]);
  assert_eq!(table.index_li.len(), 1);
  assert_eq!(table.index_li[0].index_id, 1);
  assert!(table.index_li[0].unique);
  assert_eq!(table.index_li[0].col_id_li, vec![ColId::new(1)]);
}

#[test]
fn oracle_trailer_overrides_tablespace_and_compression() {
  let meta = table_meta();
  let ext = OracleTableExt {
    tablespace: "ANYDATA".into(),
    pdb_id: 1,
    compress: true,
    parallel_degree: 4,
  };
  let table = DictTable::from_meta_with_ext(&meta, &ext);
  assert_eq!(table.tablespace, "ANYDATA");
  assert!(table.compress);
  assert_eq!(table.parallel_degree, 4);
}

#[test]
fn object_metadata_maps_supported_kind_only() {
  let object = MetaObject {
    org_id: OrgId::new(7),
    db_id: DatabaseId::new(1),
    schema_id: SchemaId::new(10),
    object_id: 3001,
    name: "V_EMP".into(),
    pg_oid: 0,
    version: 1,
    payload: Vec::new(),
  };
  let view = DictObject::from_meta(&object, MetaKind::View).expect("view");
  assert_eq!(view.name, "V_EMP");
  assert_eq!(view.kind, DictObjectKind::View);
  assert_eq!(view.object_id, 3001);
  assert!(DictObject::from_meta(&object, MetaKind::Extension).is_none());
  assert!(DictObject::from_meta(&object, MetaKind::Publication).is_none());
}
