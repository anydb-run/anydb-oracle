use anydb_oracle_server::{Error, PG_PROTOCOL_V3, PG_SSL_REQUEST, WireProtocol, classify};

/// Builds a prefix with a TNS CONNECT kind byte at offset 4.
fn tns_prefix() -> [u8; 8] {
  let mut prefix = [0_u8; 8];
  prefix[0..4].copy_from_slice(&64_u32.to_be_bytes());
  prefix[4] = 1;
  prefix
}

/// Builds a prefix with `word` at offset 4.
fn pg_prefix(word: u32) -> [u8; 8] {
  let mut prefix = [0_u8; 8];
  prefix[0..4].copy_from_slice(&64_u32.to_be_bytes());
  prefix[4..8].copy_from_slice(&word.to_be_bytes());
  prefix
}

#[test]
fn tns_connect_is_classified_by_offset_four() {
  assert!(matches!(classify(&tns_prefix()), Ok(WireProtocol::Tns)));
}

#[test]
fn pg_startup_and_ssl_request_are_classified() {
  assert!(matches!(
    classify(&pg_prefix(PG_PROTOCOL_V3)),
    Ok(WireProtocol::Pg)
  ));
  assert!(matches!(
    classify(&pg_prefix(PG_SSL_REQUEST)),
    Ok(WireProtocol::Pg)
  ));
}

#[test]
fn unknown_first_packet_is_rejected() {
  assert!(matches!(
    classify(&pg_prefix(0x1234_5678)),
    Err(Error::Protocol(_))
  ));
  assert!(matches!(classify(&[0_u8; 4]), Err(Error::Protocol(_))));
  let mut bad = tns_prefix();
  bad[0..4].copy_from_slice(&1_u32.to_be_bytes());
  assert!(matches!(classify(&bad), Err(Error::Protocol(_))));
}

#[test]
fn protocol_byte_round_trips() {
  for protocol in [WireProtocol::Tns, WireProtocol::Pg] {
    assert_eq!(WireProtocol::from_u8(protocol.as_u8()), Some(protocol));
  }
  assert_eq!(WireProtocol::from_u8(0), None);
}
