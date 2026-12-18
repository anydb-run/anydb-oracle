use anydb_oracle_proto::{
  Error, NUMBER_MAX_BYTES, OracleDate, OracleTimestamp, Rowid, decode_number, encode_number,
};

#[test]
fn zero_is_the_single_byte_128() {
  assert_eq!(encode_number("0").expect("zero"), vec![128]);
  assert_eq!(decode_number(&[128]).expect("zero"), "0");
}

#[test]
fn numbers_round_trip_through_the_oracle_format() {
  for literal in [
    "1",
    "-1",
    "2",
    "123",
    "123.45",
    "-123.45",
    "0.0001",
    "0.5",
    "100000000000",
    "1e10",
    "1.5e-3",
    "99999999999999999999999999999999999999",
  ] {
    let encoded = encode_number(literal).expect(literal);
    assert!(encoded.len() <= NUMBER_MAX_BYTES);
    let decoded = decode_number(&encoded).expect(literal);
    let expected = canonical(literal);
    assert_eq!(decoded, expected, "literal {literal}");
  }
}

#[test]
fn invalid_numbers_are_rejected() {
  for literal in ["", "abc", "1.2.3", "1e", "1x", "--1"] {
    assert!(matches!(encode_number(literal), Err(Error::BadNumber(_))));
  }
  assert!(matches!(decode_number(&[]), Err(Error::BadNumber(_))));
  assert!(matches!(
    decode_number(&[0_u8; NUMBER_MAX_BYTES + 1]),
    Err(Error::BadNumber(_))
  ));
}

#[test]
fn oracle_dates_and_timestamps_round_trip() {
  let date = OracleDate {
    year: 2024,
    month: 2,
    day: 29,
    hour: 23,
    minute: 59,
    second: 58,
  };
  let wire = date.encode().expect("encode");
  assert_eq!(wire, [120, 124, 2, 29, 24, 60, 59]);
  assert_eq!(OracleDate::decode(&wire).expect("decode"), date);

  let timestamp = OracleTimestamp {
    date,
    nanosecond: 123_456_789,
  };
  let wire = timestamp.encode().expect("encode");
  assert_eq!(wire.len(), OracleTimestamp::WIRE_LEN);
  assert_eq!(OracleTimestamp::decode(&wire).expect("decode"), timestamp);

  let bad = OracleDate { month: 13, ..date };
  assert!(matches!(bad.encode(), Err(Error::BadDate(_))));
}

#[test]
fn rowid_renders_eighteen_base64_characters() {
  let rowid = Rowid {
    rba: 1,
    partition_id: 2,
    block_num: 3,
    slot_num: 4,
  };
  let text = rowid.to_text();
  assert_eq!(text.len(), 18);
  assert!(
    text
      .bytes()
      .all(|byte| anydb_oracle_proto::ROWID_BASE64_ALPHABET.contains(&byte))
  );
  let wire = rowid.encode_wire();
  let decoded = Rowid::decode_wire(&wire).expect("decode");
  assert_eq!(decoded, rowid);
}

fn canonical(literal: &str) -> String {
  // Normalise through encode/decode of a decimal produced by the test above.
  let (mantissa, exponent) = literal.split_once(['e', 'E']).unwrap_or((literal, "0"));
  let exponent: i32 = exponent.parse().unwrap_or(0);
  let negative = mantissa.starts_with('-');
  let unsigned = mantissa.trim_start_matches('-');
  let (int_part, frac_part) = unsigned.split_once('.').unwrap_or((unsigned, ""));
  let mut digits: String = format!("{int_part}{frac_part}");
  let mut point = int_part.len() as i32 + exponent;
  while digits.starts_with('0') && digits.len() > 1 {
    digits.remove(0);
    point -= 1;
  }
  while digits.ends_with('0') && digits.len() > 1 {
    digits.pop();
  }
  if digits == "0" {
    return String::from("0");
  }
  let mut out = String::new();
  if negative {
    out.push('-');
  }
  if point <= 0 {
    out.push_str("0.");
    for _ in point..0 {
      out.push('0');
    }
    out.push_str(&digits);
  } else if point as usize >= digits.len() {
    out.push_str(&digits);
    for _ in digits.len()..point as usize {
      out.push('0');
    }
  } else {
    out.push_str(&digits[..point as usize]);
    out.push('.');
    out.push_str(&digits[point as usize..]);
  }
  out
}
