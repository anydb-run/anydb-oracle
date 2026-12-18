use anydb_base::EngineKind;
use anydb_oracle_proto::{
  DEFAULT_PORT, ENGINE, Error, MAX_TNS_PACKET, TNS_CONNECT, TNS_DATA,
  TNS_DATA_FLAGS_END_OF_REQUEST, TNS_DATA_FLAGS_END_OF_RESPONSE, TNS_DATA_HEADER_LEN,
  TNS_HEADER_LEN, TNS_NULL, TNS_VERSION_MIN_LARGE_SDU, TnsDataPacket, TnsHeader, TnsKind,
  TnsPacket, encode_packet, fragment_into, split_packet, split_packet_checked,
  split_packet_version, write_packet, write_packet_version,
};

#[test]
fn modern_header_stores_a_32_bit_length() {
  let header = TnsHeader::new(TNS_CONNECT, 74_u32);
  let mut buf = [0_u8; TNS_HEADER_LEN];
  header.encode(&mut buf).expect("encode");
  assert_eq!(buf, [0, 0, 0, 74, 1, 0, 0, 0]);
  let decoded = TnsHeader::parse(&buf).expect("parse");
  assert_eq!(decoded, header);
  assert_eq!(decoded.total_len, 74);
}

#[test]
fn legacy_header_stores_a_16_bit_length_and_checksum() {
  let header = TnsHeader {
    total_len: anydb_oracle_proto::TnsLen(74),
    checksum: 0x1234,
    kind: TNS_CONNECT,
    flags: 0,
    header_checksum: 0,
  };
  let mut buf = [0_u8; TNS_HEADER_LEN];
  header
    .encode_version(&mut buf, TNS_VERSION_MIN_LARGE_SDU - 1)
    .expect("encode");
  assert_eq!(buf, [0, 74, 0x12, 0x34, 1, 0, 0, 0]);
  let decoded = TnsHeader::parse_version(&buf, TNS_VERSION_MIN_LARGE_SDU - 1).expect("parse");
  assert_eq!(decoded.total_len, 74);
  assert_eq!(decoded.checksum, 0x1234);
  assert_eq!(decoded.kind, TNS_CONNECT);
}

#[test]
fn data_packets_carry_a_flag_word_after_the_header() {
  let mut wire = Vec::new();
  write_packet_version(
    TnsKind::Data,
    TNS_DATA_FLAGS_END_OF_RESPONSE,
    b"abc",
    anydb_oracle_proto::TNS_VERSION_DESIRED,
    &mut wire,
  )
  .expect("write");
  assert_eq!(wire.len(), TNS_DATA_HEADER_LEN + 3);
  assert_eq!(&wire[..4], &(13_u32).to_be_bytes());
  assert_eq!(&wire[4..8], &[TNS_DATA, 0, 0, 0]);
  assert_eq!(&wire[8..10], &TNS_DATA_FLAGS_END_OF_RESPONSE.to_be_bytes());
  let packet =
    TnsDataPacket::decode(&wire, anydb_oracle_proto::TNS_VERSION_DESIRED).expect("decode");
  assert_eq!(packet.data_flags, TNS_DATA_FLAGS_END_OF_RESPONSE);
  assert_eq!(packet.body, b"abc");
  let (_, body) = split_packet(&wire).expect("split");
  assert_eq!(&body[2..], b"abc");
}

#[test]
fn data_packet_rejects_the_wrong_kind() {
  let wire = encode_packet(TnsKind::Connect, b"x").expect("packet");
  assert!(matches!(
    TnsDataPacket::decode(&wire, anydb_oracle_proto::TNS_VERSION_DESIRED),
    Err(Error::BadPacketType(TNS_CONNECT))
  ));
}

#[test]
fn empty_null_packet_round_trips() {
  let wire = encode_packet(TnsKind::Null, b"").expect("packet");
  assert_eq!(wire, [0, 0, 0, 8, TNS_NULL, 0, 0, 0]);
  let packet = TnsPacket::decode(&wire).expect("decode");
  assert_eq!(packet.header.total_len.get(), 8);
  assert_eq!(packet.body, b"");
}

#[test]
fn truncated_and_oversized_packets_are_rejected() {
  assert!(matches!(
    TnsHeader::parse(&[0_u8; 7]),
    Err(Error::ShortHeader(7))
  ));
  let mut wire = [0_u8; TNS_HEADER_LEN];
  TnsHeader::new(TNS_DATA, 17_u16)
    .encode(&mut wire)
    .expect("encode");
  assert!(matches!(
    split_packet(&wire),
    Err(Error::TruncatedPacket { need: 17, got: 8 })
  ));
  let mut short = [0_u8; TNS_HEADER_LEN];
  short[..4].copy_from_slice(&7_u32.to_be_bytes());
  assert!(matches!(TnsHeader::parse(&short), Err(Error::BadLength(7))));
  assert!(matches!(
    TnsHeader::new(TNS_DATA, 7_u16).encode(&mut [0_u8; TNS_HEADER_LEN]),
    Err(Error::BadLength(7))
  ));
}

#[test]
fn unknown_packet_kind_is_rejected() {
  let wire = TnsHeader::new(0x7f, 8_u16);
  let mut buf = [0_u8; TNS_HEADER_LEN];
  wire.encode(&mut buf).expect("encode");
  assert!(matches!(
    split_packet_checked(&buf),
    Err(Error::BadPacketType(0x7f))
  ));
}

#[test]
fn fragmentation_splits_payload_at_the_sdu() {
  let payload = vec![0x5a_u8; 20_000];
  let mut out = Vec::new();
  let cnt = fragment_into(TnsKind::Data, &payload, 8192, &mut out).expect("fragment");
  assert_eq!(cnt, 3);
  let mut rest = out.as_slice();
  let mut joined = Vec::new();
  while !rest.is_empty() {
    let (header, body) = split_packet(rest).expect("complete fragment");
    assert_eq!(header.kind, TNS_DATA);
    assert!(usize::from(header.total_len) <= 8192);
    joined.extend_from_slice(&body[2..]);
    rest = &rest[usize::from(header.total_len)..];
  }
  assert_eq!(joined, payload);
}

#[test]
fn packet_length_ceiling_is_enforced() {
  let payload = vec![0_u8; MAX_TNS_PACKET];
  assert!(matches!(
    encode_packet(TnsKind::Data, &payload),
    Err(Error::PacketTooLarge { .. })
  ));
}

#[test]
fn engine_and_port_follow_the_oracle_engine() {
  assert_eq!(ENGINE, EngineKind::Oracle);
  assert_eq!(DEFAULT_PORT, 1521);
}

#[test]
fn legacy_and_modern_split_read_their_own_length_field() {
  let mut modern = [0_u8; TNS_HEADER_LEN];
  TnsHeader::new(TNS_NULL, 8_u16)
    .encode(&mut modern)
    .expect("encode");
  assert_eq!(
    split_packet_version(&modern, 319)
      .expect("modern")
      .0
      .total_len,
    8
  );
  let mut legacy = [0_u8; TNS_HEADER_LEN];
  TnsHeader::new(TNS_NULL, 8_u16)
    .encode_version(&mut legacy, 300)
    .expect("encode legacy");
  assert_eq!(
    split_packet_version(&legacy, 300)
      .expect("legacy")
      .0
      .total_len,
    8
  );
}

#[test]
fn data_end_of_request_flag_is_exposed() {
  let mut out = Vec::new();
  write_packet_version(
    TnsKind::Data,
    TNS_DATA_FLAGS_END_OF_REQUEST,
    b"{}",
    anydb_oracle_proto::TNS_VERSION_DESIRED,
    &mut out,
  )
  .expect("write");
  assert_eq!(
    u16::from_be_bytes([out[8], out[9]]),
    TNS_DATA_FLAGS_END_OF_REQUEST
  );
  let mut plain = Vec::new();
  write_packet(TnsKind::Data, b"{}", &mut plain).expect("write");
  assert_eq!(u16::from_be_bytes([plain[8], plain[9]]), 0);
}
