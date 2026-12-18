use anydb_oracle_err::{OracleDiag, lookup_ora};
use anydb_oracle_proto::{
  AuthKeyValue, AuthPhaseOne, AuthPhaseTwo, BindRow, ControlRequest, DataTypeDef,
  DataTypeNegotiation, Dty, Error, ExecuteRequest, LobOp, OerError, ProtocolRequest,
  ProtocolResponse, Reader, Row, RowSet, TNS_FUNC_COMMIT, TNS_FUNC_EXECUTE,
  TNS_MSG_TYPE_DATA_TYPES, TNS_MSG_TYPE_FUNCTION, TNS_MSG_TYPE_PROTOCOL, TNS_MSG_TYPE_ROW_DATA,
  TNS_TYPE_REP_ORACLE, TNS_TYPE_REP_UNIVERSAL, TransactionRequest, TtcFunction, TtcMsgKind, Writer,
};

#[test]
fn ub_integers_use_a_length_prefix() {
  let cases: &[(u32, &[u8])] = &[
    (0, &[0]),
    (5, &[1, 5]),
    (300, &[2, 1, 44]),
    (70_000, &[4, 0, 1, 17, 112]),
  ];
  for (value, expected) in cases {
    let mut buf = [0_u8; 8];
    let mut writer = Writer::new(&mut buf);
    writer.put_ub4(*value).expect("encode");
    let used = writer.finish();
    assert_eq!(&buf[..used], *expected);
    let mut reader = Reader::new(&buf[..used]);
    assert_eq!(reader.get_ub4().expect("decode"), *value);
  }
  let mut buf = [0_u8; 16];
  let mut writer = Writer::new(&mut buf);
  writer.put_ub8(u64::MAX).expect("encode");
  let used = writer.finish();
  assert_eq!(buf[0], 8);
  let mut reader = Reader::new(&buf[..used]);
  assert_eq!(reader.get_ub8().expect("decode"), u64::MAX);
}

#[test]
fn protocol_request_is_version_6_then_the_driver_name() {
  let request = ProtocolRequest::new(b"anydb");
  let mut wire = Vec::new();
  request.encode_into(&mut wire).expect("encode");
  assert_eq!(wire, b"\x01\x06\x00anydb\x00");
  let (decoded, consumed) = ProtocolRequest::decode(&wire).expect("decode");
  assert_eq!(decoded, request);
  assert_eq!(consumed, wire.len());
}

#[test]
fn protocol_response_carries_le_charset_and_capability_blocks() {
  let response = ProtocolResponse {
    server_version: 24,
    banner: b"AnyDB Oracle",
    charset_id: 873,
    server_flags: 0,
    fdo: &[0_u8; 8],
    compile_caps: &[1, 2, 3],
    runtime_caps: &[4, 5],
  };
  let mut wire = Vec::new();
  response.encode_into(&mut wire).expect("encode");
  assert_eq!(wire[0], TNS_MSG_TYPE_PROTOCOL);
  let charset_at = 1 + 1 + 1 + response.banner.len() + 1;
  assert_eq!(&wire[charset_at..charset_at + 2], &873_u16.to_le_bytes());
  let (decoded, consumed) = ProtocolResponse::decode(&wire).expect("decode");
  assert_eq!(decoded, response);
  assert_eq!(consumed, wire.len());
}

#[test]
fn data_type_negotiation_uses_big_endian_triples() {
  let negotiation = DataTypeNegotiation {
    compile_caps: vec![9, 8],
    runtime_caps: vec![7],
    data_type_li: vec![
      DataTypeDef::new(1, 1, TNS_TYPE_REP_UNIVERSAL),
      DataTypeDef::new(2, 2, TNS_TYPE_REP_ORACLE),
    ],
  };
  let mut wire = Vec::new();
  negotiation.encode_into(&mut wire).expect("encode");
  assert_eq!(wire[0], TNS_MSG_TYPE_DATA_TYPES);
  assert_eq!(&wire[1..5], &[0x69, 0x03, 0x69, 0x03]);
  assert_eq!(wire[5], 3);
  assert_eq!(&wire[7..9], &[9, 8]);
  assert_eq!(&wire[9..11], &[1, 7]);
  let triples_at = 11;
  assert_eq!(
    &wire[triples_at..triples_at + 16],
    &[
      0, 1, 0, 1, 0, 1, 0, 0, //
      0, 2, 0, 2, 0, 10, 0, 0,
    ]
  );
  assert_eq!(&wire[wire.len() - 2..], &[0, 0]);
  let (decoded, consumed) = DataTypeNegotiation::decode(&wire).expect("decode");
  assert_eq!(decoded, negotiation);
  assert_eq!(consumed, wire.len());

  let default = DataTypeNegotiation::default();
  assert_eq!(default.data_type_li.len(), 322);
  assert!(default.contains(Dty::Number));
  assert!(default.contains(Dty::Clob));
}

#[test]
fn function_opcodes_match_the_reference_values() {
  assert_eq!(TNS_FUNC_COMMIT, 14);
  assert_eq!(TNS_FUNC_EXECUTE, 94);
  assert_eq!(TtcFunction::AUTH_PHASE_ONE.as_u8(), 118);
  assert_eq!(TtcFunction::AUTH_PHASE_TWO.as_u8(), 115);
  assert_eq!(TtcFunction::REEXECUTE_AND_FETCH.as_u8(), 78);
  assert_eq!(TtcFunction::PING.as_u8(), 147);
  assert_eq!(TtcFunction::LOB_OP.as_u8(), 96);
  assert_eq!(TtcFunction::CLOSE_CURSORS.as_u8(), 105);
  assert!(TtcFunction::COMMIT.is_transaction());
  assert!(!TtcFunction::PING.is_transaction());
}

#[test]
fn message_types_match_the_reference_values() {
  assert_eq!(TtcMsgKind::Protocol.as_u8(), 1);
  assert_eq!(TtcMsgKind::DataType.as_u8(), 2);
  assert_eq!(TtcMsgKind::Function.as_u8(), 3);
  assert_eq!(TtcMsgKind::Error.as_u8(), 4);
  assert_eq!(TtcMsgKind::RowHeader.as_u8(), 6);
  assert_eq!(TtcMsgKind::RowData.as_u8(), 7);
  assert_eq!(TtcMsgKind::LobData.as_u8(), 14);
  assert_eq!(TtcMsgKind::EndOfResponse.as_u8(), 29);
  assert_eq!(TtcMsgKind::FastAuth.as_u8(), 34);
}

#[test]
fn control_calls_are_a_bare_function_header() {
  let mut wire = Vec::new();
  ControlRequest::Commit
    .encode_into(&mut wire)
    .expect("commit");
  assert_eq!(
    wire,
    [
      TNS_MSG_TYPE_FUNCTION,
      TNS_FUNC_COMMIT,
      1,
      0,
      0,
      0,
      0,
      0,
      0,
      0,
      0
    ]
  );
  assert_eq!(
    ControlRequest::decode(&wire).expect("decode").0,
    ControlRequest::Commit
  );
  let mut wire = Vec::new();
  TransactionRequest::rollback()
    .encode_into(&mut wire)
    .expect("rollback");
  assert_eq!(u8::from_be_bytes([wire[1]]), 15);
}

#[test]
fn execute_request_round_trips_parse_bind_execute_and_fetch() {
  let sql = b"select 1 from dual";
  let mut request = ExecuteRequest::new(sql);
  request.fetch_pos = 7;
  request.bind_row_li = vec![BindRow::new(vec![Some(b"scott"), None])];
  let mut wire = Vec::new();
  request.encode_into(&mut wire).expect("encode");
  assert_eq!(wire[0], TNS_MSG_TYPE_FUNCTION);
  assert_eq!(wire[1], TNS_FUNC_EXECUTE);
  let (decoded, consumed) = ExecuteRequest::decode(&wire).expect("decode");
  assert_eq!(consumed, wire.len());
  assert_eq!(decoded.function, TtcFunction::EXECUTE);
  assert_eq!(decoded.sql, Some(sql.as_slice()));
  assert_eq!(decoded.fetch_pos, 7);
  assert_eq!(decoded.bind_row_li.len(), 1);
  assert_eq!(
    decoded.bind_row_li[0].column_li[0],
    Some(b"scott".as_slice())
  );
}

#[test]
fn reexecute_uses_the_short_header() {
  let mut request = ExecuteRequest::new(b"select 1 from dual");
  request.function = TtcFunction::REEXECUTE_AND_FETCH;
  request.cursor_id = 5;
  let mut wire = Vec::new();
  request.encode_into(&mut wire).expect("encode");
  assert_eq!(wire[1], 78);
  let (decoded, _) = ExecuteRequest::decode(&wire).expect("decode");
  assert_eq!(decoded.cursor_id, 5);
  assert_eq!(decoded.function, TtcFunction::REEXECUTE_AND_FETCH);
}

#[test]
fn auth_phase_two_round_trips_two_length_fields() {
  let message = AuthPhaseTwo {
    user: b"scott",
    auth_mode: 0x101,
    key_value_li: vec![
      AuthKeyValue::new(b"AUTH_SESSKEY", b"ABCDEF", 1),
      AuthKeyValue::new(b"SESSION_CLIENT_CHARSET", b"873", 0),
    ],
    seq_num: 2,
  };
  let mut wire = Vec::new();
  message.encode_into(&mut wire).expect("encode");
  assert_eq!(wire[0], TNS_MSG_TYPE_FUNCTION);
  assert_eq!(wire[1], 115);
  let (decoded, consumed) = AuthPhaseTwo::decode(&wire).expect("decode");
  assert_eq!(decoded, message);
  assert_eq!(consumed, wire.len());
}

#[test]
fn auth_phase_one_round_trips() {
  let message = AuthPhaseOne {
    user: b"scott",
    auth_mode: 1,
    key_value_li: vec![AuthKeyValue::new(b"AUTH_TERMINAL", b"pts/0", 0)],
    seq_num: 1,
  };
  let mut wire = Vec::new();
  message.encode_into(&mut wire).expect("encode");
  assert_eq!(wire[1], 118);
  assert_eq!(AuthPhaseOne::decode(&wire).expect("decode").0, message);
}

#[test]
fn lob_read_round_trips() {
  let op = LobOp::read(b"locator-bytes", 4096, 8192);
  let mut wire = Vec::new();
  op.encode_into(&mut wire).expect("encode");
  assert_eq!(wire[0], TNS_MSG_TYPE_FUNCTION);
  assert_eq!(wire[1], 96);
  let (decoded, consumed) = LobOp::decode(&wire).expect("decode");
  assert_eq!(decoded, op);
  assert_eq!(consumed, wire.len());
}

#[test]
fn lob_write_round_trips_with_a_data_chunk() {
  let op = LobOp::write(b"locator", 0, b"payload");
  let mut wire = Vec::new();
  op.encode_into(&mut wire).expect("encode");
  let (decoded, _) = LobOp::decode(&wire).expect("decode");
  assert_eq!(decoded.data, Some(b"payload".as_slice()));
  assert_eq!(decoded.amount, Some(7));
}

#[test]
fn row_data_round_trips_with_null_and_known_column_count() {
  let row = Row::new(vec![Some(b"1"), None, Some(b"alpha")]);
  let mut wire = Vec::new();
  row.encode_into(&mut wire).expect("encode");
  assert_eq!(wire[0], TNS_MSG_TYPE_ROW_DATA);
  let (decoded, consumed) = Row::decode(&wire, 3).expect("decode");
  assert_eq!(decoded, row);
  assert_eq!(consumed, wire.len());

  let set = RowSet::new(
    2,
    vec![
      Row::new(vec![Some(b"a"), Some(b"b")]),
      Row::new(vec![None, None]),
    ],
  );
  let mut wire = Vec::new();
  set.encode_into(&mut wire).expect("encode");
  assert_eq!(RowSet::decode(&wire, 2).expect("decode").0.row_li.len(), 2);
}

#[test]
fn error_message_round_trips_an_ora_diagnostic() {
  let spec = lookup_ora(942).expect("ORA-00942");
  let diag = OracleDiag::from_spec(spec);
  let error = OerError::from_diag(&diag);
  assert_eq!(error.code(), "ORA-00942");
  let mut wire = Vec::new();
  error.encode_into(&mut wire).expect("encode");
  let (decoded, consumed) = OerError::decode(&wire).expect("decode");
  assert_eq!(decoded, error);
  assert_eq!(consumed, wire.len());
  assert_eq!(decoded.message, "table or view does not exist");
}

#[test]
fn data_type_decode_rejects_a_non_triple_definition() {
  let mut wire = Vec::new();
  wire.push(TNS_MSG_TYPE_DATA_TYPES);
  wire.extend_from_slice(&[0x69, 0x03, 0x69, 0x03, 0x03]);
  wire.extend_from_slice(&[1, 5]);
  wire.extend_from_slice(&[0, 1, 0, 1, 0, 0, 0, 9]);
  wire.extend_from_slice(&[0, 0]);
  assert!(matches!(
    DataTypeNegotiation::decode(&wire),
    Err(Error::MalformedPacket(_))
  ));
  assert!(matches!(
    ProtocolRequest::decode(&[9, 6]),
    Err(Error::BadPacketType(9))
  ));
}
