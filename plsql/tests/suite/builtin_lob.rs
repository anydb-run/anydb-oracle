//! `DBMS_LOB` character and byte locator operations.

use core::future::Future;

use anydb_oracle_plsql::{
  Error, Result,
  builtin::{
    DbmsLob, LobKind, LobValue, MAX_CHUNK_BYTES, ORA_INVALID_ARGUMENT, ORA_INVALID_LOB, OwnedPart,
  },
};

use crate::support::{MemoryLobStore, block_on};

fn ready<T>(future: impl Future<Output = Result<T>>) -> T {
  block_on(future).expect("lob call")
}

fn clob() -> (DbmsLob<MemoryLobStore>, i64) {
  let mut lob = DbmsLob::new(MemoryLobStore::new());
  let id = ready(lob.create_temporary(LobKind::Clob));
  (lob, id)
}

fn blob() -> (DbmsLob<MemoryLobStore>, i64) {
  let mut lob = DbmsLob::new(MemoryLobStore::new());
  let id = ready(lob.create_temporary(LobKind::Blob));
  (lob, id)
}

fn text_part(part: OwnedPart) -> String {
  match part {
    OwnedPart::Text(value) => value,
    OwnedPart::Raw(value) => panic!("expected text, got {value:?}"),
  }
}

fn raw_part(part: OwnedPart) -> Vec<u8> {
  match part {
    OwnedPart::Raw(value) => value,
    OwnedPart::Text(value) => panic!("expected raw, got {value:?}"),
  }
}

#[test]
fn clob_counts_utf8_characters() {
  let (mut lob, id) = clob();
  let id = u64::try_from(id).expect("locator");
  ready(lob.write_append(id, 6, &OwnedPart::Text(String::from("héllo"))));
  assert_eq!(ready(lob.get_length(id)), 5);
  assert_eq!(text_part(ready(lob.substr(id, 2, 2))), String::from("él"));
  assert_eq!(
    ready(lob.instr(id, &OwnedPart::Text(String::from("ll")), 1, 1)),
    3
  );
}

#[test]
fn clob_length_is_maintained_incrementally() {
  let (mut lob, id) = clob();
  let id = u64::try_from(id).expect("locator");
  ready(lob.write_append(id, 2, &OwnedPart::Text(String::from("日本"))));
  assert_eq!(ready(lob.get_length(id)), 2);
  ready(lob.write_append(id, 2, &OwnedPart::Text(String::from("語abc"))));
  assert_eq!(ready(lob.get_length(id)), 4);
  ready(lob.trim(id, 3));
  assert_eq!(ready(lob.get_length(id)), 3);
}

#[test]
fn invalid_utf8_length_matches_lossy_decoding() {
  let mut value = LobValue::new(LobKind::Clob);
  value
    .replace(vec![b'a', 0xff, b'b', 0x80])
    .expect("replace");
  assert_eq!(value.length(), 4);
  assert_eq!(value.as_text().chars().count(), 4);
}

#[test]
fn clob_write_read_erase_and_trim() {
  let (mut lob, id) = clob();
  let id = u64::try_from(id).expect("locator");
  ready(lob.write_append(id, 5, &OwnedPart::Text(String::from("hello"))));
  ready(lob.write(id, 2, 2, &OwnedPart::Text(String::from("XX"))));
  assert_eq!(text_part(ready(lob.read(id, 2, 1))), String::from("hX"));
  ready(lob.erase(id, 2, 1));
  assert_eq!(
    text_part(ready(lob.substr(id, 5, 1))),
    String::from("  Xlo")
  );
  ready(lob.trim(id, 3));
  assert_eq!(ready(lob.get_length(id)), 3);
}

#[test]
fn clob_append_and_compare() {
  let mut lob = DbmsLob::new(MemoryLobStore::new());
  let dest = u64::try_from(ready(lob.create_temporary(LobKind::Clob))).expect("id");
  let src = u64::try_from(ready(lob.create_temporary(LobKind::Clob))).expect("id");
  ready(lob.write_append(dest, 3, &OwnedPart::Text(String::from("abc"))));
  ready(lob.write_append(src, 2, &OwnedPart::Text(String::from("de"))));
  ready(lob.append(dest, src));
  assert_eq!(ready(lob.get_length(dest)), 5);
  assert_eq!(ready(lob.compare(dest, src, 2, 4, 1)), 0);
  assert_eq!(ready(lob.compare(src, dest, 2, 1, 1)), 1);
  assert_eq!(ready(lob.compare(dest, src, i64::MAX, 1, 1)), -1);
}

#[test]
fn temporary_lifecycle_is_enforced() {
  let (mut lob, id) = clob();
  let id = u64::try_from(id).expect("locator");
  assert!(ready(lob.is_temporary(id)));
  ready(lob.free_temporary(id));
  assert!(matches!(
    block_on(lob.get_length(id)),
    Err(Error::Builtin {
      code: ORA_INVALID_LOB,
      ..
    })
  ));
  assert!(block_on(lob.is_temporary(id)).is_err());
}

#[test]
fn blob_uses_byte_offsets() {
  let (mut lob, id) = blob();
  let id = u64::try_from(id).expect("locator");
  ready(lob.write_append(id, 3, &OwnedPart::Raw(vec![1, 2, 3])));
  assert_eq!(ready(lob.get_length(id)), 3);
  assert_eq!(raw_part(ready(lob.substr(id, 2, 2))), vec![2, 3]);
  ready(lob.write(id, 1, 1, &OwnedPart::Raw(vec![9])));
  assert_eq!(raw_part(ready(lob.read(id, 3, 1))), vec![9, 2, 3]);
  assert_eq!(ready(lob.instr(id, &OwnedPart::Raw(vec![2, 3]), 1, 1)), 2);
  assert_eq!(ready(lob.instr(id, &OwnedPart::Raw(vec![2]), 2, 1)), 2);
}

#[test]
fn one_based_offsets_are_validated() {
  let (mut lob, id) = clob();
  let id = u64::try_from(id).expect("locator");
  ready(lob.write_append(id, 1, &OwnedPart::Text(String::from("x"))));
  assert!(matches!(
    block_on(lob.read(id, 1, 0)),
    Err(Error::Builtin {
      code: ORA_INVALID_ARGUMENT,
      ..
    })
  ));
  assert!(matches!(
    block_on(lob.write(id, 1, 0, &OwnedPart::Text(String::from("y")))),
    Err(Error::Builtin {
      code: ORA_INVALID_ARGUMENT,
      ..
    })
  ));
}

#[test]
fn chunk_bounds_are_enforced() {
  let (mut lob, id) = clob();
  let id = u64::try_from(id).expect("locator");
  assert!(matches!(
    block_on(lob.substr(id, (MAX_CHUNK_BYTES + 1) as i64, 1)),
    Err(Error::Builtin {
      code: ORA_INVALID_ARGUMENT,
      ..
    })
  ));
  assert!(matches!(
    block_on(lob.write_append(id, 1, &OwnedPart::Raw(vec![0; MAX_CHUNK_BYTES + 1]))),
    Err(Error::Builtin {
      code: ORA_INVALID_ARGUMENT,
      ..
    })
  ));
}
