use anydb_base::OwnedDatum;
use anydb_oracle_plsql::{
  Error, MAX_PACKAGE_NAME_BYTES, MAX_PACKAGE_STATE_BYTES, MAX_PACKAGE_TEXT_BYTES,
  MAX_PACKAGE_VAR_CNT, PackageState,
};

fn encoded_state() -> Vec<u8> {
  let mut state = PackageState::new("PKG");
  state.set("A", OwnedDatum::Int8(7)).expect("set");
  state.set("B", OwnedDatum::Text("abc".into())).expect("set");
  state.set("C", OwnedDatum::Bool(true)).expect("set");
  state.set("D", OwnedDatum::Null).expect("set");
  state.set("E", OwnedDatum::Float8(1.5)).expect("set");
  state.set_initialized(true);
  state.encode().expect("encode")
}

fn header(name: &str, initialized: bool, count: u32) -> Vec<u8> {
  let mut bytes = Vec::new();
  bytes.extend_from_slice(b"APLS");
  bytes.push(2);
  bytes.extend_from_slice(
    &u32::try_from(name.len())
      .expect("name length")
      .to_be_bytes(),
  );
  bytes.extend_from_slice(name.as_bytes());
  bytes.push(u8::from(initialized));
  bytes.extend_from_slice(&count.to_be_bytes());
  bytes
}

#[test]
fn round_trip_preserves_every_variable() {
  let bytes = encoded_state();
  let state = PackageState::decode(&bytes).expect("decode");
  assert_eq!(state.name(), "PKG");
  assert!(state.is_initialized());
  assert_eq!(state.len(), 5);
  assert_eq!(state.get("A"), Some(&OwnedDatum::Int8(7)));
  assert_eq!(state.get("B"), Some(&OwnedDatum::Text("abc".into())));
  assert_eq!(state.get("C"), Some(&OwnedDatum::Bool(true)));
  assert_eq!(state.get("D"), Some(&OwnedDatum::Null));
  assert_eq!(state.get("E"), Some(&OwnedDatum::Float8(1.5)));
  let name_li: Vec<&str> = state.iter().map(|(name, _)| name).collect();
  assert_eq!(name_li, vec!["A", "B", "C", "D", "E"]);
}

#[test]
fn empty_and_bad_magic_are_rejected() {
  assert!(matches!(
    PackageState::decode(&[]),
    Err(Error::StateCorrupt(_))
  ));
  let mut bytes = encoded_state();
  bytes[0] = b'X';
  assert!(matches!(
    PackageState::decode(&bytes),
    Err(Error::StateCorrupt(_))
  ));
}

#[test]
fn truncated_payload_is_rejected() {
  let bytes = encoded_state();
  let truncated = &bytes[..bytes.len() - 3];
  assert!(matches!(
    PackageState::decode(truncated),
    Err(Error::StateCorrupt(_))
  ));
}

#[test]
fn oversized_count_is_rejected_before_allocation() {
  let count = u32::try_from(MAX_PACKAGE_VAR_CNT).expect("count") + 1;
  let bytes = header("PKG", false, count);
  assert!(matches!(
    PackageState::decode(&bytes),
    Err(Error::StateTooLarge(_))
  ));
}

#[test]
fn payload_shorter_than_count_is_rejected() {
  let mut bytes = header("PKG", false, 3);
  bytes.push(1);
  assert!(matches!(
    PackageState::decode(&bytes),
    Err(Error::StateCorrupt(_))
  ));
}

#[test]
fn oversized_name_and_text_are_rejected() {
  let mut name_buf = header("PKG", false, 1);
  name_buf.extend_from_slice(&u32::MAX.to_be_bytes());
  // The payload must satisfy the count heuristic so the name bound is the
  // failure that surfaces.
  name_buf.extend_from_slice(&[0_u8; 6]);
  assert!(matches!(
    PackageState::decode(&name_buf),
    Err(Error::StateTooLarge(_))
  ));

  let mut text_buf = header("PKG", false, 1);
  text_buf.extend_from_slice(&1u32.to_be_bytes());
  text_buf.push(b'X');
  text_buf.push(14);
  let text_len = u32::try_from(MAX_PACKAGE_TEXT_BYTES + 1).expect("text length");
  text_buf.extend_from_slice(&text_len.to_be_bytes());
  assert!(matches!(
    PackageState::decode(&text_buf),
    Err(Error::StateTooLarge(_))
  ));
}

#[test]
fn trailing_bytes_are_rejected() {
  let mut bytes = encoded_state();
  bytes.push(0);
  assert!(matches!(
    PackageState::decode(&bytes),
    Err(Error::StateCorrupt(_))
  ));
}

#[test]
fn oversized_input_is_rejected() {
  let bytes = vec![0u8; MAX_PACKAGE_STATE_BYTES + 1];
  assert!(matches!(
    PackageState::decode(&bytes),
    Err(Error::StateTooLarge(_))
  ));
}

#[test]
fn set_enforces_name_and_count_bounds() {
  let mut state = PackageState::new("PKG");
  let long_name = "A".repeat(MAX_PACKAGE_NAME_BYTES + 1);
  assert!(matches!(
    state.set(long_name, OwnedDatum::Null),
    Err(Error::StateTooLarge(_))
  ));
  for index in 0..MAX_PACKAGE_VAR_CNT {
    state
      .set(format!("V{index}"), OwnedDatum::Null)
      .expect("set within bound");
  }
  assert!(matches!(
    state.set("OVERFLOW", OwnedDatum::Null),
    Err(Error::StateTooLarge(_))
  ));
}

#[test]
fn unsupported_datum_is_rejected() {
  let mut state = PackageState::new("PKG");
  state.set("D", OwnedDatum::Date(0)).expect("set");
  assert!(matches!(state.encode(), Err(Error::StateDatum)));
}
