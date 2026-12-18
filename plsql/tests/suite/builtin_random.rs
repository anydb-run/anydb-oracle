//! `DBMS_RANDOM` determinism, ranges and bounded strings.

use anydb_oracle_plsql::{
  Error,
  builtin::{DbmsRandom, MAX_STRING_LEN, StringOpt},
};

#[test]
fn same_seed_replays_the_same_stream() {
  let mut left = DbmsRandom::new();
  let mut right = DbmsRandom::new();
  left.seed(42);
  right.seed(42);
  for _ in 0..16 {
    assert_eq!(left.next_u64(), right.next_u64());
  }
}

#[test]
fn seed_text_is_stable() {
  let mut left = DbmsRandom::new();
  let mut right = DbmsRandom::new();
  left.seed_text("oracle");
  right.seed_text("oracle");
  assert_eq!(left.next_f64().to_bits(), right.next_f64().to_bits());
}

#[test]
fn value_stays_inside_the_requested_range() {
  let mut random = DbmsRandom::new();
  for _ in 0..64 {
    let value = random.value(None, None).expect("default range");
    assert!((0.0..1.0).contains(&value));
    let value = random.value(Some(-5.0), Some(5.0)).expect("bounded");
    assert!((-5.0..5.0).contains(&value));
  }
  assert!(random.value(Some(5.0), Some(-5.0)).is_err());
}

#[test]
fn normal_is_deterministic() {
  let mut left = DbmsRandom::new();
  let mut right = DbmsRandom::new();
  for _ in 0..8 {
    assert_eq!(left.normal().to_bits(), right.normal().to_bits());
  }
}

#[test]
fn string_honours_the_character_class() {
  let mut random = DbmsRandom::new();
  let upper = random.string(StringOpt::Upper, 32).expect("upper");
  assert!(upper.chars().all(|ch| ch.is_ascii_uppercase()));
  let lower = random.string(StringOpt::Lower, 32).expect("lower");
  assert!(lower.chars().all(|ch| ch.is_ascii_lowercase()));
  let alpha = random.string(StringOpt::Alpha, 32).expect("alpha");
  assert!(alpha.chars().all(|ch| ch.is_ascii_alphabetic()));
  let alnum = random.string(StringOpt::Alnum, 32).expect("alnum");
  assert!(alnum.chars().all(|ch| ch.is_ascii_alphanumeric()));
  let printable = random.string(StringOpt::Printable, 64).expect("printable");
  assert!(
    printable
      .chars()
      .all(|ch| ch.is_ascii_graphic() || ch == ' ')
  );
}

#[test]
fn string_bounds_are_enforced() {
  let mut random = DbmsRandom::new();
  assert!(matches!(
    random.string(StringOpt::Upper, 0),
    Err(Error::Builtin { code: 6_502, .. })
  ));
  assert!(matches!(
    random.string(StringOpt::Upper, MAX_STRING_LEN + 1),
    Err(Error::Builtin { code: 6_502, .. })
  ));
  assert!(matches!(
    StringOpt::parse("z"),
    Err(Error::Builtin { code: 6_502, .. })
  ));
}

#[test]
fn initialize_accepts_an_explicit_seed() {
  let mut random = DbmsRandom::new();
  random.initialize(Some(11));
  let mut reference = DbmsRandom::new();
  reference.seed(11);
  assert_eq!(random.next_u64(), reference.next_u64());
}

#[test]
fn initialize_and_terminate_restore_the_default_seed() {
  let mut random = DbmsRandom::new();
  random.seed(7);
  let _ = random.next_u64();
  random.initialize(None);
  let mut first = DbmsRandom::new();
  assert_eq!(random.next_u64(), first.next_u64());
  random.seed(9);
  let _ = random.next_u64();
  random.terminate();
  let mut second = DbmsRandom::new();
  assert_eq!(random.next_u64(), second.next_u64());
}
