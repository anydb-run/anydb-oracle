//! AES block cipher and CBC mode with a zero IV.
//!
//! Oracle password proofs use AES-128, AES-192 or AES-256 in CBC mode with a
//! fixed zero initialisation vector. This module keeps the primitive local so
//! the protocol crate does not depend on a cipher implementation that is only
//! present for this feature.

use crate::Error;

const SBOX: [u8; 256] = [
  0x63, 0x7c, 0x77, 0x7b, 0xf2, 0x6b, 0x6f, 0xc5, 0x30, 0x01, 0x67, 0x2b, 0xfe, 0xd7, 0xab, 0x76,
  0xca, 0x82, 0xc9, 0x7d, 0xfa, 0x59, 0x47, 0xf0, 0xad, 0xd4, 0xa2, 0xaf, 0x9c, 0xa4, 0x72, 0xc0,
  0xb7, 0xfd, 0x93, 0x26, 0x36, 0x3f, 0xf7, 0xcc, 0x34, 0xa5, 0xe5, 0xf1, 0x71, 0xd8, 0x31, 0x15,
  0x04, 0xc7, 0x23, 0xc3, 0x18, 0x96, 0x05, 0x9a, 0x07, 0x12, 0x80, 0xe2, 0xeb, 0x27, 0xb2, 0x75,
  0x09, 0x83, 0x2c, 0x1a, 0x1b, 0x6e, 0x5a, 0xa0, 0x52, 0x3b, 0xd6, 0xb3, 0x29, 0xe3, 0x2f, 0x84,
  0x53, 0xd1, 0x00, 0xed, 0x20, 0xfc, 0xb1, 0x5b, 0x6a, 0xcb, 0xbe, 0x39, 0x4a, 0x4c, 0x58, 0xcf,
  0xd0, 0xef, 0xaa, 0xfb, 0x43, 0x4d, 0x33, 0x85, 0x45, 0xf9, 0x02, 0x7f, 0x50, 0x3c, 0x9f, 0xa8,
  0x51, 0xa3, 0x40, 0x8f, 0x92, 0x9d, 0x38, 0xf5, 0xbc, 0xb6, 0xda, 0x21, 0x10, 0xff, 0xf3, 0xd2,
  0xcd, 0x0c, 0x13, 0xec, 0x5f, 0x97, 0x44, 0x17, 0xc4, 0xa7, 0x7e, 0x3d, 0x64, 0x5d, 0x19, 0x73,
  0x60, 0x81, 0x4f, 0xdc, 0x22, 0x2a, 0x90, 0x88, 0x46, 0xee, 0xb8, 0x14, 0xde, 0x5e, 0x0b, 0xdb,
  0xe0, 0x32, 0x3a, 0x0a, 0x49, 0x06, 0x24, 0x5c, 0xc2, 0xd3, 0xac, 0x62, 0x91, 0x95, 0xe4, 0x79,
  0xe7, 0xc8, 0x37, 0x6d, 0x8d, 0xd5, 0x4e, 0xa9, 0x6c, 0x56, 0xf4, 0xea, 0x65, 0x7a, 0xae, 0x08,
  0xba, 0x78, 0x25, 0x2e, 0x1c, 0xa6, 0xb4, 0xc6, 0xe8, 0xdd, 0x74, 0x1f, 0x4b, 0xbd, 0x8b, 0x8a,
  0x70, 0x3e, 0xb5, 0x66, 0x48, 0x03, 0xf6, 0x0e, 0x61, 0x35, 0x57, 0xb9, 0x86, 0xc1, 0x1d, 0x9e,
  0xe1, 0xf8, 0x98, 0x11, 0x69, 0xd9, 0x8e, 0x94, 0x9b, 0x1e, 0x87, 0xe9, 0xce, 0x55, 0x28, 0xdf,
  0x8c, 0xa1, 0x89, 0x0d, 0xbf, 0xe6, 0x42, 0x68, 0x41, 0x99, 0x2d, 0x0f, 0xb0, 0x54, 0xbb, 0x16,
];

const INV_SBOX: [u8; 256] = [
  0x52, 0x09, 0x6a, 0xd5, 0x30, 0x36, 0xa5, 0x38, 0xbf, 0x40, 0xa3, 0x9e, 0x81, 0xf3, 0xd7, 0xfb,
  0x7c, 0xe3, 0x39, 0x82, 0x9b, 0x2f, 0xff, 0x87, 0x34, 0x8e, 0x43, 0x44, 0xc4, 0xde, 0xe9, 0xcb,
  0x54, 0x7b, 0x94, 0x32, 0xa6, 0xc2, 0x23, 0x3d, 0xee, 0x4c, 0x95, 0x0b, 0x42, 0xfa, 0xc3, 0x4e,
  0x08, 0x2e, 0xa1, 0x66, 0x28, 0xd9, 0x24, 0xb2, 0x76, 0x5b, 0xa2, 0x49, 0x6d, 0x8b, 0xd1, 0x25,
  0x72, 0xf8, 0xf6, 0x64, 0x86, 0x68, 0x98, 0x16, 0xd4, 0xa4, 0x5c, 0xcc, 0x5d, 0x65, 0xb6, 0x92,
  0x6c, 0x70, 0x48, 0x50, 0xfd, 0xed, 0xb9, 0xda, 0x5e, 0x15, 0x46, 0x57, 0xa7, 0x8d, 0x9d, 0x84,
  0x90, 0xd8, 0xab, 0x00, 0x8c, 0xbc, 0xd3, 0x0a, 0xf7, 0xe4, 0x58, 0x05, 0xb8, 0xb3, 0x45, 0x06,
  0xd0, 0x2c, 0x1e, 0x8f, 0xca, 0x3f, 0x0f, 0x02, 0xc1, 0xaf, 0xbd, 0x03, 0x01, 0x13, 0x8a, 0x6b,
  0x3a, 0x91, 0x11, 0x41, 0x4f, 0x67, 0xdc, 0xea, 0x97, 0xf2, 0xcf, 0xce, 0xf0, 0xb4, 0xe6, 0x73,
  0x96, 0xac, 0x74, 0x22, 0xe7, 0xad, 0x35, 0x85, 0xe2, 0xf9, 0x37, 0xe8, 0x1c, 0x75, 0xdf, 0x6e,
  0x47, 0xf1, 0x1a, 0x71, 0x1d, 0x29, 0xc5, 0x89, 0x6f, 0xb7, 0x62, 0x0e, 0xaa, 0x18, 0xbe, 0x1b,
  0xfc, 0x56, 0x3e, 0x4b, 0xc6, 0xd2, 0x79, 0x20, 0x9a, 0xdb, 0xc0, 0xfe, 0x78, 0xcd, 0x5a, 0xf4,
  0x1f, 0xdd, 0xa8, 0x33, 0x88, 0x07, 0xc7, 0x31, 0xb1, 0x12, 0x10, 0x59, 0x27, 0x80, 0xec, 0x5f,
  0x60, 0x51, 0x7f, 0xa9, 0x19, 0xb5, 0x4a, 0x0d, 0x2d, 0xe5, 0x7a, 0x9f, 0x93, 0xc9, 0x9c, 0xef,
  0xa0, 0xe0, 0x3b, 0x4d, 0xae, 0x2a, 0xf5, 0xb0, 0xc8, 0xeb, 0xbb, 0x3c, 0x83, 0x53, 0x99, 0x61,
  0x17, 0x2b, 0x04, 0x7e, 0xba, 0x77, 0xd6, 0x26, 0xe1, 0x69, 0x14, 0x63, 0x55, 0x21, 0x0c, 0x7d,
];

const RCON: [u8; 11] = [
  0x00, 0x01, 0x02, 0x04, 0x08, 0x10, 0x20, 0x40, 0x80, 0x1b, 0x36,
];

/// Expanded AES key.
#[derive(Debug, Clone)]
pub struct AesKey {
  round_key: Vec<u8>,
  rounds: usize,
}

impl AesKey {
  /// Expands a 16, 24 or 32 byte key.
  ///
  /// # Errors
  ///
  /// Returns [`Error::BadCrypto`] for an unsupported key length.
  pub fn new(key: &[u8]) -> Result<Self, Error> {
    let (nk, rounds) = match key.len() {
      16 => (4, 10),
      24 => (6, 12),
      32 => (8, 14),
      _ => return Err(Error::BadCrypto("AES key must be 16, 24 or 32 bytes")),
    };
    let total_words = 4 * (rounds + 1);
    let mut words = vec![0_u32; total_words];
    for index in 0..nk {
      words[index] = u32::from_be_bytes([
        key[4 * index],
        key[4 * index + 1],
        key[4 * index + 2],
        key[4 * index + 3],
      ]);
    }
    for index in nk..total_words {
      let mut temp = words[index - 1];
      if index % nk == 0 {
        temp = sub_word(temp.rotate_left(8)) ^ (u32::from(RCON[index / nk]) << 24);
      } else if nk > 6 && index % nk == 4 {
        temp = sub_word(temp);
      }
      words[index] = words[index - nk] ^ temp;
    }
    let mut round_key = Vec::with_capacity(total_words * 4);
    for word in words {
      round_key.extend_from_slice(&word.to_be_bytes());
    }
    Ok(Self { round_key, rounds })
  }

  /// Encrypts one sixteen-byte block.
  pub fn encrypt_block(&self, block: &mut [u8; 16]) {
    add_round_key(block, &self.round_key[..16]);
    for round in 1..self.rounds {
      sub_bytes(block);
      shift_rows(block);
      mix_columns(block);
      add_round_key(block, &self.round_key[16 * round..16 * round + 16]);
    }
    sub_bytes(block);
    shift_rows(block);
    add_round_key(
      block,
      &self.round_key[16 * self.rounds..16 * self.rounds + 16],
    );
  }

  /// Decrypts one sixteen-byte block.
  pub fn decrypt_block(&self, block: &mut [u8; 16]) {
    add_round_key(
      block,
      &self.round_key[16 * self.rounds..16 * self.rounds + 16],
    );
    for round in (1..self.rounds).rev() {
      inv_shift_rows(block);
      inv_sub_bytes(block);
      add_round_key(block, &self.round_key[16 * round..16 * round + 16]);
      inv_mix_columns(block);
    }
    inv_shift_rows(block);
    inv_sub_bytes(block);
    add_round_key(block, &self.round_key[..16]);
  }

  /// Encrypts `plain` in CBC mode with a zero IV and PKCS#7 padding.
  #[must_use]
  pub fn encrypt_cbc_pkcs7(&self, plain: &[u8]) -> Vec<u8> {
    let pad = 16 - plain.len() % 16;
    let mut data = Vec::with_capacity(plain.len() + pad);
    data.extend_from_slice(plain);
    data.resize(plain.len() + pad, pad as u8);
    self.encrypt_cbc(&data)
  }

  /// Encrypts `plain` in CBC mode with a zero IV and zero padding.
  #[must_use]
  pub fn encrypt_cbc_zeros(&self, plain: &[u8]) -> Vec<u8> {
    let pad = (16 - plain.len() % 16) % 16;
    let mut data = Vec::with_capacity(plain.len() + pad);
    data.extend_from_slice(plain);
    data.resize(plain.len() + pad, 0);
    self.encrypt_cbc(&data)
  }

  /// Decrypts CBC ciphertext with a zero IV, removing PKCS#7 padding.
  ///
  /// # Errors
  ///
  /// Returns [`Error::BadCrypto`] when the input is not a whole number of
  /// blocks or the padding is invalid.
  pub fn decrypt_cbc_pkcs7(&self, cipher: &[u8]) -> Result<Vec<u8>, Error> {
    let mut out = self.decrypt_cbc_raw(cipher)?;
    let pad = *out.last().ok_or(Error::BadCrypto("empty ciphertext"))? as usize;
    if pad == 0 || pad > 16 || pad > out.len() {
      return Err(Error::BadCrypto("invalid PKCS#7 padding"));
    }
    out.truncate(out.len() - pad);
    Ok(out)
  }

  /// Decrypts CBC ciphertext with a zero IV, keeping every byte.
  ///
  /// # Errors
  ///
  /// Returns [`Error::BadCrypto`] when the input is not a whole number of
  /// blocks.
  pub fn decrypt_cbc_raw(&self, cipher: &[u8]) -> Result<Vec<u8>, Error> {
    if cipher.is_empty() || cipher.len() % 16 != 0 {
      return Err(Error::BadCrypto("CBC ciphertext not block aligned"));
    }
    let mut out = Vec::with_capacity(cipher.len());
    let mut prev = [0_u8; 16];
    for chunk in cipher.as_chunks::<16>().0 {
      let mut block = [0_u8; 16];
      block.copy_from_slice(chunk);
      let cipher_block = block;
      self.decrypt_block(&mut block);
      for (byte, prev_byte) in block.iter_mut().zip(prev) {
        *byte ^= prev_byte;
      }
      out.extend_from_slice(&block);
      prev = cipher_block;
    }
    Ok(out)
  }

  fn encrypt_cbc(&self, data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len());
    let mut prev = [0_u8; 16];
    for chunk in data.as_chunks::<16>().0 {
      let mut block = [0_u8; 16];
      block.copy_from_slice(chunk);
      for (byte, prev_byte) in block.iter_mut().zip(prev) {
        *byte ^= prev_byte;
      }
      self.encrypt_block(&mut block);
      out.extend_from_slice(&block);
      prev = block;
    }
    out
  }
}

fn sub_word(word: u32) -> u32 {
  let bytes = word.to_be_bytes();
  u32::from_be_bytes([
    SBOX[bytes[0] as usize],
    SBOX[bytes[1] as usize],
    SBOX[bytes[2] as usize],
    SBOX[bytes[3] as usize],
  ])
}

fn add_round_key(state: &mut [u8; 16], key: &[u8]) {
  for (byte, key_byte) in state.iter_mut().zip(key) {
    *byte ^= key_byte;
  }
}

fn sub_bytes(state: &mut [u8; 16]) {
  for byte in state.iter_mut() {
    *byte = SBOX[*byte as usize];
  }
}

fn inv_sub_bytes(state: &mut [u8; 16]) {
  for byte in state.iter_mut() {
    *byte = INV_SBOX[*byte as usize];
  }
}

fn shift_rows(state: &mut [u8; 16]) {
  let original = *state;
  for row in 0..4 {
    for column in 0..4 {
      state[4 * column + row] = original[4 * ((column + row) % 4) + row];
    }
  }
}

fn inv_shift_rows(state: &mut [u8; 16]) {
  let original = *state;
  for row in 0..4 {
    for column in 0..4 {
      state[4 * ((column + row) % 4) + row] = original[4 * column + row];
    }
  }
}

fn mix_columns(state: &mut [u8; 16]) {
  for column in 0..4 {
    let index = 4 * column;
    let a0 = state[index];
    let a1 = state[index + 1];
    let a2 = state[index + 2];
    let a3 = state[index + 3];
    state[index] = xtime(a0) ^ (xtime(a1) ^ a1) ^ a2 ^ a3;
    state[index + 1] = a0 ^ xtime(a1) ^ (xtime(a2) ^ a2) ^ a3;
    state[index + 2] = a0 ^ a1 ^ xtime(a2) ^ (xtime(a3) ^ a3);
    state[index + 3] = (xtime(a0) ^ a0) ^ a1 ^ a2 ^ xtime(a3);
  }
}

fn inv_mix_columns(state: &mut [u8; 16]) {
  for column in 0..4 {
    let index = 4 * column;
    let a0 = state[index];
    let a1 = state[index + 1];
    let a2 = state[index + 2];
    let a3 = state[index + 3];
    state[index] = mul(a0, 14) ^ mul(a1, 11) ^ mul(a2, 13) ^ mul(a3, 9);
    state[index + 1] = mul(a0, 9) ^ mul(a1, 14) ^ mul(a2, 11) ^ mul(a3, 13);
    state[index + 2] = mul(a0, 13) ^ mul(a1, 9) ^ mul(a2, 14) ^ mul(a3, 11);
    state[index + 3] = mul(a0, 11) ^ mul(a1, 13) ^ mul(a2, 9) ^ mul(a3, 14);
  }
}

fn xtime(value: u8) -> u8 {
  value.wrapping_shl(1) ^ (((value >> 7) & 1) * 0x1b)
}

fn mul(value: u8, factor: u8) -> u8 {
  let mut result = 0_u8;
  let mut value = value;
  let mut factor = factor;
  while factor != 0 {
    if factor & 1 != 0 {
      result ^= value;
    }
    value = xtime(value);
    factor >>= 1;
  }
  result
}
