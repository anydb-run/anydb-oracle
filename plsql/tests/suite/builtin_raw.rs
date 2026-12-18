//! `UTL_RAW` byte-string functions.

use anydb_base::OwnedDatum;
use anydb_oracle_plsql::{Error, builtin::raw};

fn text(value: &str) -> OwnedDatum {
  OwnedDatum::Text(value.into())
}

fn raw(value: &[u8]) -> OwnedDatum {
  OwnedDatum::Bytea(value.into())
}

fn as_bytes(value: &OwnedDatum) -> Vec<u8> {
  match value {
    OwnedDatum::Bytea(inner) => inner.as_slice().to_vec(),
    OwnedDatum::Text(inner) => inner.as_str().as_bytes().to_vec(),
    other => panic!("not a raw value: {other:?}"),
  }
}

fn as_int(value: &OwnedDatum) -> i64 {
  match value {
    OwnedDatum::Int8(inner) => *inner,
    other => panic!("not an integer: {other:?}"),
  }
}

#[test]
fn cast_round_trips_between_text_and_raw() {
  let encoded = raw::cast_to_raw(&text("abc")).expect("cast to raw");
  assert_eq!(as_bytes(&encoded), b"abc");
  let decoded = raw::cast_to_varchar2(&encoded).expect("cast to varchar2");
  assert_eq!(decoded, text("abc"));
}

#[test]
fn concat_length_and_substr_follow_oracle_rules() {
  let joined = raw::concat(&raw(b"ab"), &raw(b"cd")).expect("concat");
  assert_eq!(as_bytes(&joined), b"abcd");
  assert_eq!(as_int(&raw::length(&joined).expect("length")), 4);
  let part = raw::substr(&joined, 2, Some(2)).expect("substr");
  assert_eq!(as_bytes(&part), b"bc");
  let tail = raw::substr(&joined, -2, Some(1)).expect("negative offset");
  assert_eq!(as_bytes(&tail), b"c");
  assert!(raw::substr(&joined, 0, None).is_err());
  assert!(raw::substr(&joined, 9, None).is_err());
  assert!(raw::substr(&joined, 1, Some(9)).is_err());
}

#[test]
fn bitwise_operations_pad_the_shorter_operand() {
  let left = raw(&[0b1010_0000]);
  let right = raw(&[0b0000_1100, 0b1111_1111]);
  assert_eq!(
    as_bytes(&raw::bit_and(&left, &right).expect("and")),
    vec![0, 0]
  );
  assert_eq!(
    as_bytes(&raw::bit_or(&left, &right).expect("or")),
    vec![0b1010_1100, 0b1111_1111]
  );
  assert_eq!(
    as_bytes(&raw::bit_xor(&left, &right).expect("xor")),
    vec![0b1010_1100, 0b1111_1111]
  );
  assert_eq!(
    as_bytes(&raw::bit_complement(&raw(&[0, 255])).expect("complement")),
    vec![255, 0]
  );
}

#[test]
fn compare_reverse_and_copies_are_stable() {
  assert_eq!(
    as_int(&raw::compare(&raw(b"abc"), &raw(b"abd"), None).expect("compare")),
    3
  );
  assert_eq!(
    as_int(&raw::compare(&raw(b"abc"), &raw(b"abc"), None).expect("compare")),
    0
  );
  assert_eq!(
    as_int(&raw::compare(&raw(b"abd"), &raw(b"abc"), None).expect("compare")),
    3
  );
  assert_eq!(
    as_int(&raw::compare(&raw(b"a"), &raw(b"a\x00"), None).expect("padded compare")),
    0
  );
  assert_eq!(
    as_int(&raw::compare(&raw(b"a"), &raw(b"a\x01"), None).expect("padded compare")),
    2
  );
  assert_eq!(
    as_bytes(&raw::reverse(&raw(b"abc")).expect("reverse")),
    b"cba"
  );
  assert_eq!(
    as_bytes(&raw::repeat(&raw(b"ab"), 3).expect("repeat")),
    b"ababab"
  );
  assert!(matches!(
    raw::repeat(&raw(b"ab"), -1),
    Err(Error::Builtin { code: 6_502, .. })
  ));
}

#[test]
fn binary_integer_casts_use_four_bytes() {
  let encoded = raw::cast_from_binary_integer(&OwnedDatum::Int8(-2)).expect("encode");
  assert_eq!(as_bytes(&encoded), (-2_i32).to_be_bytes());
  assert_eq!(
    as_int(&raw::cast_to_binary_integer(&encoded).expect("decode")),
    -2
  );
  assert!(raw::cast_to_binary_integer(&raw(b"ab")).is_err());
}
