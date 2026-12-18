use anydb_oracle_proto::{
  AesKey, LOGON_SALT_LEN, O5_PASSWORD_HASH_LEN, O7_PASSWORD_HASH_LEN, combine_session_key,
  crypto::{hex_upper, sha512},
  decrypt_password_proof, encrypt_password, encrypt_session_key, encrypt_speedy_key, hex_decode,
  o5_client_session, o5_password_hash, o5_server_session, o7_password_hash, o7_password_key,
  o7_session_key, verify_o5_proof,
};

#[test]
fn sha512_matches_the_fips_180_vector() {
  let digest = sha512(b"abc");
  assert_eq!(
    hex_upper(&digest),
    "DDAF35A193617ABACC417349AE20413112E6FA4E89A97EA20A9EEEE64B55D39A2192992A274FC1A836BA3C23A3FEEBBD454D4423643CE80E2A9AC94FA54CA49F"
  );
}

#[test]
fn aes_128_matches_the_fips_197_vector() {
  let key = hex_decode("000102030405060708090a0b0c0d0e0f").expect("key");
  let mut block = [0_u8; 16];
  block.copy_from_slice(&hex_decode("00112233445566778899aabbccddeeff").expect("plain"));
  let aes = AesKey::new(&key).expect("expand");
  aes.encrypt_block(&mut block);
  assert_eq!(
    block.to_vec(),
    hex_decode("69c4e0d86a7b0430d8cdb78070b4c55a").expect("cipher")
  );
  aes.decrypt_block(&mut block);
  assert_eq!(
    block.to_vec(),
    hex_decode("00112233445566778899aabbccddeeff").expect("plain")
  );
}

#[test]
fn aes_cbc_zero_iv_round_trips_pkcs7() {
  let key = AesKey::new(&[7_u8; 32]).expect("key");
  let cipher = key.encrypt_cbc_pkcs7(b"a password longer than one block");
  assert_eq!(cipher.len() % 16, 0);
  let plain = key.decrypt_cbc_pkcs7(&cipher).expect("decrypt");
  assert_eq!(plain, b"a password longer than one block");
}

#[test]
fn o5_client_and_server_agree_on_the_session_key() {
  let verifier_data = hex_decode("0123456789abcdef0011223344556677").expect("verifier");
  let password = b"secret";
  let password_hash = o5_password_hash(password, &verifier_data);
  assert_eq!(password_hash.len(), O5_PASSWORD_HASH_LEN);

  let server_part_a = vec![0x11_u8; 48];
  let server_key = encrypt_session_key(&password_hash, &server_part_a).expect("server key");
  let client_part_b = vec![0x22_u8; 48];
  let (client_key, client_session) =
    o5_client_session(&password_hash, &server_key, &client_part_b).expect("client");
  let server_session =
    o5_server_session(&password_hash, &server_part_a, &client_key).expect("server");
  assert_eq!(client_session, server_session);
  assert_eq!(
    server_session,
    combine_session_key(&server_part_a, &client_part_b, O5_PASSWORD_HASH_LEN)
  );
}

#[test]
fn o5_server_verifies_the_encrypted_password_block() {
  let verifier_data = b"verifier";
  let password_hash = o5_password_hash(b"secret", verifier_data);
  let server_part_a = vec![3_u8; 48];
  let server_key = encrypt_session_key(&password_hash, &server_part_a).expect("server key");
  let client_part_b = vec![4_u8; 48];
  let (client_key, session_key) =
    o5_client_session(&password_hash, &server_key, &client_part_b).expect("client");
  let salt = [9_u8; LOGON_SALT_LEN];
  let proof = encrypt_password(&session_key, &salt, b"secret").expect("proof");
  assert!(
    verify_o5_proof(&password_hash, &server_part_a, &client_key, &proof, &salt).expect("verify")
  );
  assert!(
    !verify_o5_proof(
      &password_hash,
      &server_part_a,
      &client_key,
      &proof,
      &[0_u8; 16]
    )
    .expect("verify")
  );
  let plain = decrypt_password_proof(&session_key, &proof).expect("decrypt");
  assert_eq!(&plain[..LOGON_SALT_LEN], &salt);
  assert_eq!(&plain[LOGON_SALT_LEN..], b"secret");
}

#[test]
fn o7_password_key_uses_pbkdf2_and_sha512() {
  let verifier_data = hex_decode("aabbccddeeff0011").expect("verifier");
  let password_key = o7_password_key(b"secret", &verifier_data, 4096);
  assert_eq!(password_key.len(), 64);
  let password_hash = o7_password_hash(&password_key, &verifier_data);
  assert_eq!(password_hash.len(), O7_PASSWORD_HASH_LEN);

  let part_a = vec![0x55_u8; 48];
  let part_b = vec![0x66_u8; 48];
  let session_key = o7_session_key(&part_a, &part_b, b"csk-salt", 2048, 32);
  assert_eq!(session_key.len(), 32);
  let speedy =
    encrypt_speedy_key(&session_key, b"speedy-salt-1234", &password_key).expect("speedy");
  assert!(!speedy.is_empty());
}

#[test]
fn hex_decoder_rejects_odd_and_non_hex_input() {
  assert!(anydb_oracle_proto::hex_decode("abc").is_err());
  assert!(anydb_oracle_proto::hex_decode("zz").is_err());
  assert_eq!(
    anydb_oracle_proto::hex_decode("00FF").expect("hex"),
    vec![0, 255]
  );
}
