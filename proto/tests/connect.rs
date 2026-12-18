use anydb_oracle_proto::{
  ACCEPT_HEADER_LEN, ACCEPT_TRAILER_LEN, AcceptPacket, CONNECT_DATA_OFFSET, CONNECT_HEADER_LEN,
  ConnectData, ConnectDescriptor, ConnectHeader, ConnectPacket, Error, MAX_TNS_CONNECT_DATA,
  RedirectPacket, RefusePacket, TNS_HEADER_LEN, TNS_VERSION_DESIRED, TNS_VERSION_MIN_OOB_CHECK,
  TnsKind, decode_redirect, decode_refuse, encode_redirect, encode_refuse, parse_user_at_org,
  split_packet, split_packet_kind, split_service_name,
};

const DESCRIPTOR: &[u8] = b"(DESCRIPTION=(ADDRESS_LIST=(ADDRESS=(PROTOCOL=TCP)(HOST=db.local)(PORT=1521)))(CONNECT_DATA=(SERVICE_NAME=acme/pdb1)(SERVER=DEDICATED)))";

#[test]
fn connect_fixed_block_is_66_bytes_and_offsets_the_descriptor_at_74() {
  assert_eq!(CONNECT_HEADER_LEN, 66);
  assert_eq!(CONNECT_DATA_OFFSET, 74);
  let packet = ConnectPacket::new(DESCRIPTOR).expect("connect");
  let mut wire = Vec::new();
  packet.encode_into(&mut wire).expect("encode");
  let (header, _) = split_packet(&wire).expect("split");
  assert_eq!(header.kind, TnsKind::Connect.as_u8());
  assert_eq!(
    usize::from(header.total_len),
    TNS_HEADER_LEN + CONNECT_HEADER_LEN + DESCRIPTOR.len()
  );
  // Offset field lives at byte 18 of the block, byte 26 of the packet.
  assert_eq!(
    u16::from_be_bytes([wire[26], wire[27]]),
    CONNECT_DATA_OFFSET
  );
  assert_eq!(&wire[74..], DESCRIPTOR);
  let decoded = ConnectPacket::decode(&wire).expect("decode");
  assert_eq!(decoded, packet);
  assert_eq!(decoded.header.version, TNS_VERSION_DESIRED);
  assert_eq!(decoded.header.version_min, 300);
  assert_eq!(decoded.header.protocol_characteristics, 0x4f98);
  assert_eq!(decoded.header.value_of_1, 1);
  assert_eq!(decoded.header.sdu, 8192);
  assert_eq!(decoded.header.sdu_large, 8192);
  assert_eq!(decoded.connect_data, DESCRIPTOR);
}

#[test]
fn connect_block_rejects_a_descriptor_offset_inside_the_block() {
  let mut block = [0_u8; CONNECT_HEADER_LEN];
  ConnectHeader::default()
    .encode_into(&mut block)
    .expect("encode");
  block[18..20].copy_from_slice(&10_u16.to_be_bytes());
  assert!(matches!(
    ConnectHeader::decode(&block),
    Err(Error::BadConnectOffset(10))
  ));
}

#[test]
fn accept_reads_flags2_only_from_version_318() {
  assert_eq!(ACCEPT_HEADER_LEN, 28);
  assert_eq!(ACCEPT_TRAILER_LEN, 9);
  let modern = AcceptPacket {
    version: TNS_VERSION_MIN_OOB_CHECK,
    protocol_options: 1,
    flags1: 0,
    sdu: 65535,
    flags2: Some(0x0200_0000),
  };
  let mut wire = Vec::new();
  modern.encode_into(&mut wire).expect("encode");
  assert_eq!(
    wire.len(),
    TNS_HEADER_LEN + ACCEPT_HEADER_LEN + ACCEPT_TRAILER_LEN
  );
  assert_eq!(
    u32::from_be_bytes([wire[0], wire[1], wire[2], wire[3]]),
    wire.len() as u32
  );
  let decoded = AcceptPacket::decode(&wire).expect("decode");
  assert_eq!(decoded, modern);
  assert!(decoded.supports_end_of_response());
  assert!(!decoded.supports_fast_auth());

  let old = AcceptPacket {
    version: TNS_VERSION_MIN_OOB_CHECK - 1,
    flags2: None,
    ..modern
  };
  let mut wire = Vec::new();
  old.encode_into(&mut wire).expect("encode old");
  assert_eq!(wire.len(), TNS_HEADER_LEN + ACCEPT_HEADER_LEN);
  assert_eq!(AcceptPacket::decode(&wire).expect("decode old"), old);
}

#[test]
fn accept_rejects_trailing_bytes() {
  let accept = AcceptPacket::default();
  let mut wire = Vec::new();
  accept.encode_into(&mut wire).expect("encode");
  wire.push(0);
  // The TNS length still covers the appended byte.
  let total = wire.len() as u32;
  wire[..4].copy_from_slice(&total.to_be_bytes());
  assert!(matches!(
    AcceptPacket::decode(&wire),
    Err(Error::MalformedPacket(_))
  ));
}

#[test]
fn refuse_carries_the_listener_message_and_error_code() {
  let packet = RefusePacket::new(b"(DESCRIPTION=(ERR=12514)(VSNNUM=1))");
  let mut wire = Vec::new();
  packet.encode_into(&mut wire).expect("encode");
  let decoded = RefusePacket::decode(&wire).expect("decode");
  assert_eq!(decoded, packet);
  assert_eq!(decoded.error_code(), Some(12514));
  assert_eq!(decode_refuse(&wire).expect("refuse"), packet.message);

  let mut wire = Vec::new();
  encode_refuse(b"listener busy", &mut wire).expect("encode");
  assert_eq!(decode_refuse(&wire).expect("refuse"), b"listener busy");
  assert_eq!(
    RefusePacket::decode(&wire).expect("decode").error_code(),
    None
  );
}

#[test]
fn redirect_has_its_own_two_byte_length_prefix() {
  let packet = RedirectPacket::new(DESCRIPTOR);
  let mut wire = Vec::new();
  packet.encode_into(&mut wire).expect("encode");
  assert_eq!(&wire[8..10], &(DESCRIPTOR.len() as u16).to_be_bytes());
  let (_, payload) = split_packet_kind(&wire, TnsKind::Redirect).expect("split");
  assert_eq!(&payload[2..], DESCRIPTOR);
  assert_eq!(RedirectPacket::decode(&wire).expect("decode"), packet);
  assert_eq!(decode_redirect(&wire).expect("redirect"), DESCRIPTOR);

  let mut wire = Vec::new();
  encode_redirect(DESCRIPTOR, &mut wire).expect("encode");
  assert_eq!(decode_redirect(&wire).expect("redirect"), DESCRIPTOR);
}

#[test]
fn descriptor_grammar_is_unchanged() {
  let descriptor = ConnectDescriptor::parse(DESCRIPTOR).expect("parse");
  assert_eq!(descriptor.address_li.len(), 1);
  assert_eq!(descriptor.address_li[0].host, Some("db.local"));
  assert_eq!(
    descriptor.connect_data,
    Some(ConnectData {
      service_name: Some("acme/pdb1"),
      sid: None,
      server: Some("DEDICATED"),
      org: Some("acme"),
      pdb: Some("pdb1"),
    })
  );
  assert_eq!(descriptor.org(), Some("acme"));
}

#[test]
fn descriptor_rejects_malformed_input() {
  for raw in [
    &b"(DESCRIPTION=(ADDRESS=(PROTOCOL=TCP)"[..],
    b"(FOO=BAR)",
    b"(DESCRIPTION=(ADDRESS=(PROTOCOL=TCP)(HOST=h)(PORT=not-a-port)))",
  ] {
    assert!(matches!(
      ConnectDescriptor::parse(raw),
      Err(Error::BadDescriptor(_))
    ));
  }
  let oversized = vec![b'x'; MAX_TNS_CONNECT_DATA + 1];
  assert!(matches!(
    ConnectDescriptor::parse(&oversized),
    Err(Error::ConnectDataTooLarge(_))
  ));
}

#[test]
fn login_and_service_name_helpers_round_trip() {
  assert_eq!(split_service_name("acme/pdb1"), ("acme", Some("pdb1")));
  assert_eq!(split_service_name("acme"), ("acme", None));
  let login = parse_user_at_org("scott@acme").expect("login");
  assert_eq!(login.user, "scott");
  assert_eq!(login.org, Some("acme"));
  assert!(matches!(
    parse_user_at_org(""),
    Err(Error::BadLogin("empty login name"))
  ));
}
