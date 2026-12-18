//! `O5LOGON` and `O7LOGON` password proof generation and verification.
//!
//! The server derives a password hash from the stored verifier, encrypts a
//! random session key with it and expects the client to prove knowledge of the
//! hash by returning an encrypted session key and an encrypted password block.

use crate::{
  Error, Result,
  crypto::{AesKey, hex_upper, md5, pbkdf2_hmac_sha512, sha1, sha512},
};

/// Length of the 11g session key sent by the server.
pub const O5_SESSION_KEY_LEN: usize = 48;
/// Length of the 12c session key sent by the server.
pub const O7_SESSION_KEY_LEN: usize = 48;
/// Length of the salt prepended to a password proof.
pub const LOGON_SALT_LEN: usize = 16;
/// Length of the 11g password hash used as an AES key.
pub const O5_PASSWORD_HASH_LEN: usize = 24;
/// Length of the 12c password hash used as an AES key.
pub const O7_PASSWORD_HASH_LEN: usize = 32;
/// Length of the 12c speedy key.
pub const O7_PASSWORD_KEY_LEN: usize = 64;
/// Salt appended to the verifier when deriving the 12c password key.
pub const O7_SPEEDY_SALT: &[u8] = b"AUTH_PBKDF2_SPEEDY_KEY";

/// Derives the 11g AES key from a password and the stored verifier.
#[must_use]
pub fn o5_password_hash(password: &[u8], verifier_data: &[u8]) -> [u8; O5_PASSWORD_HASH_LEN] {
  let mut hasher = Vec::with_capacity(password.len() + verifier_data.len());
  hasher.extend_from_slice(password);
  hasher.extend_from_slice(verifier_data);
  let digest = sha1(&hasher);
  let mut out = [0_u8; O5_PASSWORD_HASH_LEN];
  out[..20].copy_from_slice(&digest);
  out
}

/// Derives the 12c PBKDF2 password key from a password and verifier.
#[must_use]
pub fn o7_password_key(password: &[u8], verifier_data: &[u8], iterations: u32) -> Vec<u8> {
  let mut salt = Vec::with_capacity(verifier_data.len() + O7_SPEEDY_SALT.len());
  salt.extend_from_slice(verifier_data);
  salt.extend_from_slice(O7_SPEEDY_SALT);
  pbkdf2_hmac_sha512(password, &salt, iterations, O7_PASSWORD_KEY_LEN)
}

/// Derives the 12c AES key from the PBKDF2 password key and verifier.
#[must_use]
pub fn o7_password_hash(password_key: &[u8], verifier_data: &[u8]) -> [u8; O7_PASSWORD_HASH_LEN] {
  let mut data = Vec::with_capacity(password_key.len() + verifier_data.len());
  data.extend_from_slice(password_key);
  data.extend_from_slice(verifier_data);
  let digest = sha512(&data);
  let mut out = [0_u8; O7_PASSWORD_HASH_LEN];
  out.copy_from_slice(&digest[..O7_PASSWORD_HASH_LEN]);
  out
}

/// Encrypts the server half of the session key with the password hash.
///
/// # Errors
///
/// Returns [`Error::BadCrypto`] for an unsupported key or plaintext length.
pub fn encrypt_session_key(password_hash: &[u8], plain: &[u8]) -> Result<String> {
  let key = AesKey::new(password_hash)?;
  Ok(hex_upper(&key.encrypt_cbc_pkcs7(plain)))
}

/// Decrypts a half session key with the password hash.
///
/// # Errors
///
/// Returns [`Error::BadCrypto`] for an unsupported key, malformed hex or
/// invalid padding.
pub fn decrypt_session_key(password_hash: &[u8], encoded: &str) -> Result<Vec<u8>> {
  let raw = hex_decode(encoded)?;
  let key = AesKey::new(password_hash)?;
  key.decrypt_cbc_pkcs7(&raw)
}

/// Combines the two session key halves for the 48-byte exchange.
#[must_use]
pub fn combine_session_key(part_a: &[u8], part_b: &[u8], key_len: usize) -> Vec<u8> {
  if part_a.len() == O5_SESSION_KEY_LEN && part_b.len() == O5_SESSION_KEY_LEN {
    let mut mixed = [0_u8; 24];
    for index in 0..24 {
      mixed[index] = part_a[16 + index] ^ part_b[16 + index];
    }
    let mut out = Vec::with_capacity(32);
    out.extend_from_slice(&md5(&mixed[..16]));
    out.extend_from_slice(&md5(&mixed[16..]));
    out.truncate(key_len);
    return out;
  }
  part_b.iter().chain(part_a).copied().collect()
}

/// Derives the 12c session key from both halves.
#[must_use]
pub fn o7_session_key(
  part_a: &[u8],
  part_b: &[u8],
  csk_salt: &[u8],
  sder_count: u32,
  key_len: usize,
) -> Vec<u8> {
  let mut temp = Vec::with_capacity(key_len * 2);
  temp.extend_from_slice(&part_b[..key_len.min(part_b.len())]);
  temp.extend_from_slice(&part_a[..key_len.min(part_a.len())]);
  let encoded = hex_upper(&temp);
  pbkdf2_hmac_sha512(encoded.as_bytes(), csk_salt, sder_count, key_len)
}

/// Encrypts `salt || password` under the session key.
///
/// # Errors
///
/// Returns [`Error::BadCrypto`] for an unsupported session key length.
pub fn encrypt_password(session_key: &[u8], salt: &[u8], password: &[u8]) -> Result<String> {
  let key = AesKey::new(session_key)?;
  let mut plain = Vec::with_capacity(salt.len() + password.len());
  plain.extend_from_slice(salt);
  plain.extend_from_slice(password);
  Ok(hex_upper(&key.encrypt_cbc_pkcs7(&plain)))
}

/// Encrypts the 12c speedy key under the session key.
///
/// # Errors
///
/// Returns [`Error::BadCrypto`] for an unsupported session key length.
pub fn encrypt_speedy_key(session_key: &[u8], salt: &[u8], password_key: &[u8]) -> Result<String> {
  let key = AesKey::new(session_key)?;
  let mut plain = Vec::with_capacity(salt.len() + password_key.len());
  plain.extend_from_slice(salt);
  plain.extend_from_slice(password_key);
  let encrypted = key.encrypt_cbc_pkcs7(&plain);
  Ok(hex_upper(&encrypted[..80.min(encrypted.len())]))
}

/// Client side of the 11g exchange.
///
/// Returns the encoded client session key and the combined session key.
///
/// # Errors
///
/// Returns [`Error::BadCrypto`] for a malformed server key.
pub fn o5_client_session(
  password_hash: &[u8],
  server_key_hex: &str,
  client_part_b: &[u8],
) -> Result<(String, Vec<u8>)> {
  let part_a = decrypt_session_key(password_hash, server_key_hex)?;
  let client_key = encrypt_session_key(password_hash, client_part_b)?;
  let session_key = combine_session_key(&part_a, client_part_b, O5_PASSWORD_HASH_LEN);
  Ok((client_key, session_key))
}

/// Server side of the 11g exchange.
///
/// # Errors
///
/// Returns [`Error::BadCrypto`] for a malformed client key.
pub fn o5_server_session(
  password_hash: &[u8],
  server_part_a: &[u8],
  client_key_hex: &str,
) -> Result<Vec<u8>> {
  let part_b = decrypt_session_key(password_hash, client_key_hex)?;
  Ok(combine_session_key(
    server_part_a,
    &part_b,
    O5_PASSWORD_HASH_LEN,
  ))
}

/// Verifies the 11g client password proof.
///
/// # Errors
///
/// Returns [`Error::BadCrypto`] when the session key or proof is malformed.
pub fn verify_o5_proof(
  password_hash: &[u8],
  server_part_a: &[u8],
  client_key_hex: &str,
  password_hex: &str,
  expected_salt: &[u8],
) -> Result<bool> {
  let session_key = o5_server_session(password_hash, server_part_a, client_key_hex)?;
  let key = AesKey::new(&session_key)?;
  let raw = hex_decode(password_hex)?;
  let plain = key.decrypt_cbc_pkcs7(&raw)?;
  Ok(plain.len() >= LOGON_SALT_LEN && &plain[..LOGON_SALT_LEN] == expected_salt)
}

/// Verifies the client proof by decrypting the password block and reporting
/// the plaintext, which the caller compares with the stored password.
///
/// # Errors
///
/// Returns [`Error::BadCrypto`] when the session key or proof is malformed.
pub fn decrypt_password_proof(session_key: &[u8], password_hex: &str) -> Result<Vec<u8>> {
  let key = AesKey::new(session_key)?;
  let raw = hex_decode(password_hex)?;
  key.decrypt_cbc_pkcs7(&raw)
}

/// Decodes a hexadecimal string.
///
/// # Errors
///
/// Returns [`Error::BadCrypto`] for an odd length or a non-hex digit.
pub fn hex_decode(encoded: &str) -> Result<Vec<u8>> {
  if encoded.len() % 2 != 0 {
    return Err(Error::BadCrypto("hex string has odd length"));
  }
  let bytes = encoded.as_bytes();
  let mut out = Vec::with_capacity(encoded.len() / 2);
  for pair in bytes.as_chunks::<2>().0 {
    let hi = hex_value(pair[0])?;
    let lo = hex_value(pair[1])?;
    out.push((hi << 4) | lo);
  }
  Ok(out)
}

fn hex_value(byte: u8) -> Result<u8> {
  match byte {
    b'0'..=b'9' => Ok(byte - b'0'),
    b'a'..=b'f' => Ok(byte - b'a' + 10),
    b'A'..=b'F' => Ok(byte - b'A' + 10),
    _ => Err(Error::BadCrypto("non-hex digit")),
  }
}
