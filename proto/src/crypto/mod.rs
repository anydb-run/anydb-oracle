//! Cryptographic primitives used by the Oracle logon exchange.

pub mod aes;
mod sha512;

pub use aes::AesKey;
pub use sha512::sha512;

/// Computes the MD5 digest used by the 11g `O5LOGON` session key.
#[must_use]
pub fn md5(data: &[u8]) -> [u8; 16] {
  anydb_base::md5(data)
}

/// Length of a SHA-1 digest.
pub const SHA1_LEN: usize = 20;
/// Length of a SHA-512 digest.
pub const SHA512_LEN: usize = 64;
/// SHA-512 block size.
pub const SHA512_BLOCK: usize = 128;

/// Computes a SHA-1 digest.
#[must_use]
pub fn sha1(data: &[u8]) -> [u8; SHA1_LEN] {
  anydb_base::sha1(data)
}

/// Computes an HMAC-SHA-1 tag.
#[must_use]
pub fn hmac_sha1(key: &[u8], data: &[u8]) -> [u8; SHA1_LEN] {
  anydb_base::hmac_sha1(key, data)
}

/// Computes an HMAC-SHA-512 tag.
#[must_use]
pub fn hmac_sha512(key: &[u8], data: &[u8]) -> [u8; SHA512_LEN] {
  let mut block = [0_u8; SHA512_BLOCK];
  if key.len() > SHA512_BLOCK {
    block[..SHA512_LEN].copy_from_slice(&sha512(key));
  } else {
    block[..key.len()].copy_from_slice(key);
  }
  let mut inner = [0x36_u8; SHA512_BLOCK];
  for (byte, key_byte) in inner.iter_mut().zip(block) {
    *byte ^= key_byte;
  }
  let mut outer = [0x5c_u8; SHA512_BLOCK];
  for (byte, key_byte) in outer.iter_mut().zip(block) {
    *byte ^= key_byte;
  }
  let mut inner_data = Vec::with_capacity(SHA512_BLOCK + data.len());
  inner_data.extend_from_slice(&inner);
  inner_data.extend_from_slice(data);
  let inner_digest = sha512(&inner_data);
  let mut outer_data = Vec::with_capacity(SHA512_BLOCK + SHA512_LEN);
  outer_data.extend_from_slice(&outer);
  outer_data.extend_from_slice(&inner_digest);
  sha512(&outer_data)
}

/// Derives `len` bytes with PBKDF2-HMAC-SHA-512.
#[must_use]
pub fn pbkdf2_hmac_sha512(password: &[u8], salt: &[u8], iterations: u32, len: usize) -> Vec<u8> {
  let mut out = Vec::with_capacity(len);
  let mut block_index = 1_u32;
  while out.len() < len {
    let mut salt_block = Vec::with_capacity(salt.len() + 4);
    salt_block.extend_from_slice(salt);
    salt_block.extend_from_slice(&block_index.to_be_bytes());
    let mut u = hmac_sha512(password, &salt_block);
    let mut t = u;
    for _ in 1..iterations {
      u = hmac_sha512(password, &u);
      for (acc, byte) in t.iter_mut().zip(u) {
        *acc ^= byte;
      }
    }
    out.extend_from_slice(&t);
    block_index = block_index.wrapping_add(1);
  }
  out.truncate(len);
  out
}

/// Reverses the byte order of a hex string, matching Oracle's session key
/// convention.
#[must_use]
pub fn hex_upper(bytes: &[u8]) -> String {
  let mut out = String::with_capacity(bytes.len() * 2);
  for byte in bytes {
    out.push(
      char::from_digit(u32::from(byte >> 4), 16)
        .unwrap_or('0')
        .to_ascii_uppercase(),
    );
    out.push(
      char::from_digit(u32::from(byte & 0x0f), 16)
        .unwrap_or('0')
        .to_ascii_uppercase(),
    );
  }
  out
}
