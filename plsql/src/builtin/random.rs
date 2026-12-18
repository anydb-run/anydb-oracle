//! `DBMS_RANDOM` deterministic generator.
//!
//! Oracle seeds a session generator and lets callers reseed it. AnyDB keeps a
//! pure-Rust SplitMix64 stream so a test can reproduce every value from the
//! same seed without touching an operating-system random source.

use core::f64::consts::TAU;

use crate::{Error, Result};

/// Seed used before an explicit `SEED` or `INITIALIZE`.
pub const DEFAULT_SEED: u64 = 0x9e37_79b9_7f4a_7c15;

/// Maximum bytes one `STRING` call may produce.
pub const MAX_STRING_LEN: usize = 8_192;

const GOLDEN_GAMMA: u64 = 0x9e37_79b9_7f4a_7c15;

/// Character class requested by `DBMS_RANDOM.STRING`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StringOpt {
  /// `u`: upper-case letters.
  Upper,
  /// `l`: lower-case letters.
  Lower,
  /// `a`: mixed-case letters.
  Alpha,
  /// `x`: upper-case letters and digits.
  Alnum,
  /// `p`: printable ASCII.
  Printable,
}

impl StringOpt {
  /// Parses the one-character option, case-insensitively.
  pub fn parse(raw: &str) -> Result<Self> {
    match raw.as_bytes() {
      [byte] if byte.eq_ignore_ascii_case(&b'u') => Ok(Self::Upper),
      [byte] if byte.eq_ignore_ascii_case(&b'l') => Ok(Self::Lower),
      [byte] if byte.eq_ignore_ascii_case(&b'a') => Ok(Self::Alpha),
      [byte] if byte.eq_ignore_ascii_case(&b'x') => Ok(Self::Alnum),
      [byte] if byte.eq_ignore_ascii_case(&b'p') => Ok(Self::Printable),
      _ => Err(Error::builtin(6_502, "invalid DBMS_RANDOM.STRING option")),
    }
  }

  /// Byte alphabet this option draws from.
  fn alphabet(self) -> &'static [u8] {
    match self {
      Self::Upper => b"ABCDEFGHIJKLMNOPQRSTUVWXYZ",
      Self::Lower => b"abcdefghijklmnopqrstuvwxyz",
      Self::Alpha => b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz",
      Self::Alnum => b"ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789",
      Self::Printable => b" !\"#$%&'()*+,-./0123456789:;<=>?@ABCDEFGHIJKLMNOPQRSTUVWXYZ[\\]^_`abcdefghijklmnopqrstuvwxyz{|}~",
    }
  }
}

/// Deterministic SplitMix64 stream.
#[derive(Debug, Clone)]
pub struct DbmsRandom {
  state: u64,
  spare: Option<f64>,
}

impl Default for DbmsRandom {
  fn default() -> Self {
    Self::new()
  }
}

impl DbmsRandom {
  /// Creates a generator seeded with [`DEFAULT_SEED`].
  #[must_use]
  pub const fn new() -> Self {
    Self {
      state: DEFAULT_SEED,
      spare: None,
    }
  }

  /// Reseeds the stream from one 64-bit value.
  pub fn seed(&mut self, seed: u64) {
    self.state = seed;
    self.spare = None;
  }

  /// Reseeds the stream from text, mixing every byte.
  pub fn seed_text(&mut self, value: &str) {
    let mut seed = 0xcbf2_9ce4_8422_2325_u64;
    for byte in value.as_bytes() {
      seed ^= u64::from(*byte);
      seed = seed.wrapping_mul(0x0000_0100_0000_01b3);
    }
    self.seed(seed);
  }

  /// Reseeds with an explicit or default seed, matching `INITIALIZE(val)`.
  pub fn initialize(&mut self, seed: Option<u64>) {
    self.seed(seed.unwrap_or(DEFAULT_SEED));
  }

  /// Restores the default state, matching `TERMINATE`.
  pub fn terminate(&mut self) {
    self.seed(DEFAULT_SEED);
  }

  /// Next 64-bit draw.
  pub fn next_u64(&mut self) -> u64 {
    self.state = self.state.wrapping_add(GOLDEN_GAMMA);
    let mut value = self.state;
    value = (value ^ (value >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    value = (value ^ (value >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    value ^ (value >> 31)
  }

  /// Uniform value in `[0, 1)`.
  pub fn next_f64(&mut self) -> f64 {
    let raw = self.next_u64() >> 11;
    raw as f64 * (1.0 / (1_u64 << 53) as f64)
  }

  /// `VALUE` with an optional inclusive lower bound and exclusive upper bound.
  pub fn value(&mut self, low: Option<f64>, high: Option<f64>) -> Result<f64> {
    let (low, high) = match (low, high) {
      (None, None) => (0.0, 1.0),
      (Some(low), None) => (0.0, low),
      (Some(low), Some(high)) => (low, high),
      (None, Some(high)) => (0.0, high),
    };
    if !low.is_finite() || !high.is_finite() || low > high {
      return Err(Error::builtin(6_502, "invalid DBMS_RANDOM.VALUE range"));
    }
    Ok(low + (high - low) * self.next_f64())
  }

  /// Standard normal draw using a cached Box-Muller pair.
  pub fn normal(&mut self) -> f64 {
    if let Some(value) = self.spare.take() {
      return value;
    }
    let mut left = self.next_f64();
    if left <= f64::EPSILON {
      left = f64::EPSILON;
    }
    let right = self.next_f64();
    let radius = (-2.0 * left.ln()).sqrt();
    let angle = TAU * right;
    self.spare = Some(radius * angle.sin());
    radius * angle.cos()
  }

  /// Random string from `opt` with the requested length.
  pub fn string(&mut self, opt: StringOpt, len: usize) -> Result<String> {
    if len == 0 || len > MAX_STRING_LEN {
      return Err(Error::builtin(
        6_502,
        "DBMS_RANDOM.STRING length is out of range",
      ));
    }
    let alphabet = opt.alphabet();
    let mut out = String::with_capacity(len);
    for _ in 0..len {
      let index = (self.next_u64() % alphabet.len() as u64) as usize;
      let byte = alphabet.get(index).copied().unwrap_or(b'A');
      out.push(char::from(byte));
    }
    Ok(out)
  }
}
