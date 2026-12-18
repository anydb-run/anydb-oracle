//! r4g2 regression: package-state wire contract over the shared codec.
//!
//! Locks the v2 byte layout — big-endian integers beside the base codec's
//! little-endian float pass-through — the round trip of every supported
//! datum and the rejection of little-endian v1 payloads as corruption.

use anydb_base::OwnedDatum;
use anydb_oracle_plsql::{Error, PackageState};

#[test]
fn encoding_locks_the_v2_byte_layout() {
  let mut state = PackageState::new("P");
  state.set("F4", OwnedDatum::Float4(0.25)).expect("set");
  state.set("F8", OwnedDatum::Float8(-1.5)).expect("set");
  state.set("V", OwnedDatum::Int2(0x0102)).expect("set");
  state.set_initialized(true);
  let bytes = state.encode().expect("encode");
  let expect = [
    b'A', b'P', b'L', b'S', // magic
    2,    // format generation
    0, 0, 0, 1, b'P', // package name with a `u32` prefix
    1,    // initialized flag
    0, 0, 0, 3, // variable count with a `u32` prefix
    0, 0, 0, 2, b'F', b'4', // variable name with a `u32` prefix
    12,   // tag: float4
    0x00, 0x00, 0x80, 0x3E, // 0.25, little-endian base-codec pass-through
    0, 0, 0, 2, b'F', b'8', // variable name with a `u32` prefix
    13,   // tag: float8
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xF8, 0xBF, // -1.5, little-endian
    0, 0, 0, 1, b'V', // variable name with a `u32` prefix
    3,    // tag: int2
    0x01, 0x02, // value, big-endian
  ];
  assert_eq!(bytes, expect);
}

#[test]
fn big_endian_round_trip_preserves_every_supported_datum() {
  let mut state = PackageState::new("PKG");
  state.set("d_null", OwnedDatum::Null).expect("set");
  state.set("d_bool", OwnedDatum::Bool(true)).expect("set");
  state.set("d_int1", OwnedDatum::Int1(-3)).expect("set");
  state.set("d_int2", OwnedDatum::Int2(-300)).expect("set");
  state.set("d_int4", OwnedDatum::Int4(-70_000)).expect("set");
  state
    .set("d_int8", OwnedDatum::Int8(-5_000_000_000))
    .expect("set");
  state
    .set("d_int128", OwnedDatum::Int128((-123_i128).into()))
    .expect("set");
  state.set("d_uint1", OwnedDatum::Uint1(200)).expect("set");
  state
    .set("d_uint2", OwnedDatum::Uint2(60_000))
    .expect("set");
  state
    .set("d_uint4", OwnedDatum::Uint4(4_000_000_000))
    .expect("set");
  state
    .set("d_uint8", OwnedDatum::Uint8(u64::from(u32::MAX) + 1))
    .expect("set");
  state
    .set(
      "d_uint128",
      OwnedDatum::Uint128((u128::from(u64::MAX) + 1).into()),
    )
    .expect("set");
  state
    .set("d_float4", OwnedDatum::Float4(0.25))
    .expect("set");
  state
    .set("d_float8", OwnedDatum::Float8(-1.5))
    .expect("set");
  state
    .set("d_text", OwnedDatum::Text("sérling".into()))
    .expect("set");
  state
    .set("d_bytea", OwnedDatum::Bytea(vec![0, 1, 0xFF].into()))
    .expect("set");
  state.set("d_oid", OwnedDatum::Oid(42)).expect("set");
  state.set_initialized(true);

  let bytes = state.encode().expect("encode");
  let restored = PackageState::decode(&bytes).expect("decode");
  assert_eq!(restored, state);
  assert_eq!(restored.get("d_int2"), Some(&OwnedDatum::Int2(-300)));
  assert_eq!(
    restored.get("d_text"),
    Some(&OwnedDatum::Text("sérling".into()))
  );
  assert_eq!(restored.get("d_oid"), Some(&OwnedDatum::Oid(42)));
}

#[test]
fn legacy_v1_little_endian_payload_is_rejected() {
  // The v1 generation packed the package name as a little-endian `u16`
  // prefix; the v1 version byte must report corruption, never a migration.
  let mut legacy = Vec::new();
  legacy.extend_from_slice(b"APLS");
  legacy.push(1);
  legacy.extend_from_slice(&1_u16.to_le_bytes());
  legacy.push(b'P');
  legacy.push(0);
  legacy.extend_from_slice(&0_u16.to_le_bytes());
  assert!(matches!(
    PackageState::decode(&legacy),
    Err(Error::StateCorrupt("unsupported version"))
  ));
}

#[test]
fn unknown_magic_is_rejected() {
  let mut bytes = PackageState::new("P").encode().expect("encode");
  bytes[3] = b'X';
  assert!(matches!(
    PackageState::decode(&bytes),
    Err(Error::StateCorrupt("bad magic"))
  ));
}

#[test]
fn oversize_name_prefix_is_rejected_before_allocation() {
  let mut bytes = Vec::new();
  bytes.extend_from_slice(b"APLS");
  bytes.push(2);
  bytes.extend_from_slice(&1_u32.to_be_bytes());
  bytes.push(b'P');
  bytes.push(0);
  bytes.extend_from_slice(&1_u32.to_be_bytes());
  // A `u32` prefix beyond every declared bound must fail the bound check
  // before any allocation instead of truncating to the remaining bytes.
  bytes.extend_from_slice(&u32::MAX.to_be_bytes());
  bytes.extend_from_slice(&[b'A'; 6]);
  assert!(matches!(
    PackageState::decode(&bytes),
    Err(Error::StateTooLarge("package variable name"))
  ));
}

#[test]
fn count_without_payload_is_rejected() {
  let mut bytes = Vec::new();
  bytes.extend_from_slice(b"APLS");
  bytes.push(2);
  bytes.extend_from_slice(&1_u32.to_be_bytes());
  bytes.push(b'P');
  bytes.push(0);
  bytes.extend_from_slice(&4096_u32.to_be_bytes());
  assert!(matches!(
    PackageState::decode(&bytes),
    Err(Error::StateCorrupt("variable count exceeds payload"))
  ));
}

#[test]
fn empty_variable_name_is_rejected_on_both_sides() {
  // `set` refuses the empty identifier, so no encoded entry can shrink to
  // five bytes and the six-byte decode admission stays exact; decode mirrors
  // the rejection for a hand-crafted payload that passes the count bound.
  let mut state = PackageState::new("P");
  assert!(matches!(
    state.set("", OwnedDatum::Null),
    Err(Error::StateCorrupt("package variable name is empty"))
  ));

  let mut bytes = Vec::new();
  bytes.extend_from_slice(b"APLS");
  bytes.push(2);
  bytes.extend_from_slice(&1_u32.to_be_bytes());
  bytes.push(b'P');
  bytes.push(0);
  bytes.extend_from_slice(&1_u32.to_be_bytes());
  // One entry of exactly `MIN_VAR_ENC_BYTES` bytes: an empty `u32`-prefixed
  // name plus two filler bytes, admitted by the count bound and then refused
  // by the empty-name invariant before any value byte is read.
  bytes.extend_from_slice(&0_u32.to_be_bytes());
  bytes.extend_from_slice(&[0, 0]);
  assert!(matches!(
    PackageState::decode(&bytes),
    Err(Error::StateCorrupt("empty variable name"))
  ));
}
