//! Dehydratable PL/SQL package session state.
//!
//! A package keeps mutable variables for the lifetime of one session. The
//! `IdleConnPool` may park that session and release the worker, so the values
//! are serialized into an explicit [`PackageState`] and restored on resume.
//! The wire format rides the shared [`anydb_base::WireWriter`] /
//! [`anydb_base::WireReader`] codec: integer fields are big-endian while the
//! `Float4` / `Float8` fields pass through the base codec little-endian, and
//! every variable-width field carries a `u32` length. Decoding validates every
//! length and count before allocating, which keeps a corrupt or hostile
//! payload from forcing a large allocation.

use core::str::from_utf8;
use std::collections::BTreeMap;

use anydb_base::{Error as BaseError, OwnedDatum, WireReader, WireWriter};

use crate::{Error, Result};

/// Maximum serialized package state size.
pub const MAX_PACKAGE_STATE_BYTES: usize = 1 << 20;

/// Maximum number of package variables in one state.
pub const MAX_PACKAGE_VAR_CNT: usize = 4096;

/// Maximum package or variable name length.
pub const MAX_PACKAGE_NAME_BYTES: usize = 256;

/// Maximum encoded text or byte string length.
pub const MAX_PACKAGE_TEXT_BYTES: usize = 1 << 16;

/// Format generation: the little-endian v1 layout is rejected as corrupt.
const VERSION: u8 = 2;

/// Wire magic shared by every generation of the format.
const MAGIC: [u8; 4] = *b"APLS";

/// Datum tags shared by the encoder and the decoder.
const TAG_NULL: u8 = 0;
const TAG_BOOL: u8 = 1;
const TAG_INT1: u8 = 2;
const TAG_INT2: u8 = 3;
const TAG_INT4: u8 = 4;
const TAG_INT8: u8 = 5;
const TAG_INT128: u8 = 6;
const TAG_UINT1: u8 = 7;
const TAG_UINT2: u8 = 8;
const TAG_UINT4: u8 = 9;
const TAG_UINT8: u8 = 10;
const TAG_UINT128: u8 = 11;
const TAG_FLOAT4: u8 = 12;
const TAG_FLOAT8: u8 = 13;
const TAG_TEXT: u8 = 14;
const TAG_BYTEA: u8 = 15;
const TAG_OID: u8 = 16;

/// Byte width of one shared `u32` length prefix.
const LEN_PREFIX_BYTES: usize = 4;

/// Smallest encoded variable entry: name prefix, one non-empty name byte and
/// the tag byte. `set` rejects empty names, so this bound stays exact and the
/// decode-side allocation guard needs no slack.
const MIN_VAR_ENC_BYTES: usize = 6;

/// Encoding capacity hint for one small package state.
const PACKAGE_STATE_HINT: usize = 64;

/// Serializable variables of one package instance.
#[derive(Debug, Clone, PartialEq)]
pub struct PackageState {
  name: String,
  initialized: bool,
  // Canonical encoding and `iter` promise name order, so an ordered map is
  // required here even though lookups dominate at runtime.
  var_li: BTreeMap<String, OwnedDatum>,
}

impl PackageState {
  /// Creates an empty state for `name`.
  #[must_use]
  pub fn new(name: impl Into<String>) -> Self {
    Self {
      name: name.into(),
      initialized: false,
      var_li: BTreeMap::new(),
    }
  }

  /// Package name.
  #[must_use]
  pub fn name(&self) -> &str {
    &self.name
  }

  /// Whether the package initialization block has run.
  #[must_use]
  pub fn is_initialized(&self) -> bool {
    self.initialized
  }

  /// Records that the package initialization block has run.
  pub fn set_initialized(&mut self, initialized: bool) {
    self.initialized = initialized;
  }

  /// Value of one package variable.
  #[must_use]
  pub fn get(&self, name: &str) -> Option<&OwnedDatum> {
    self.var_li.get(name)
  }

  /// Whether one package variable is stored.
  #[must_use]
  pub fn contains(&self, name: &str) -> bool {
    self.var_li.contains_key(name)
  }

  /// Number of stored variables.
  #[must_use]
  pub fn len(&self) -> usize {
    self.var_li.len()
  }

  /// Whether no variable is stored.
  #[must_use]
  pub fn is_empty(&self) -> bool {
    self.var_li.is_empty()
  }

  /// Iterates stored variables in name order.
  pub fn iter(&self) -> impl Iterator<Item = (&str, &OwnedDatum)> {
    self
      .var_li
      .iter()
      .map(|(name, value)| (name.as_str(), value))
  }

  /// Stores one package variable value.
  pub fn set(&mut self, name: impl Into<String>, value: OwnedDatum) -> Result<()> {
    let name = name.into();
    // The stricter of the two fixes for the decode bound: refusing the empty
    // identifier keeps every stored name at least one byte, so no encoded
    // entry can shrink below `MIN_VAR_ENC_BYTES` and slip past the decode
    // admission check.
    if name.is_empty() {
      return Err(Error::StateCorrupt("package variable name is empty"));
    }
    if name.len() > MAX_PACKAGE_NAME_BYTES {
      return Err(Error::StateTooLarge("package variable name"));
    }
    if !self.var_li.contains_key(&name) && self.var_li.len() >= MAX_PACKAGE_VAR_CNT {
      return Err(Error::StateTooLarge("package variable count"));
    }
    self.var_li.insert(name, value);
    Ok(())
  }

  /// Encodes the state into its canonical byte form.
  pub fn encode(&self) -> Result<Vec<u8>> {
    if self.name.len() > MAX_PACKAGE_NAME_BYTES {
      return Err(Error::StateTooLarge("package name"));
    }
    if self.var_li.len() > MAX_PACKAGE_VAR_CNT {
      return Err(Error::StateTooLarge("package variable count"));
    }
    let mut wire = WireWriter::with_capacity(PACKAGE_STATE_HINT);
    wire.buf.extend_from_slice(&MAGIC);
    wire.u8(VERSION);
    write_name(&mut wire, &self.name)?;
    wire.u8(u8::from(self.initialized));
    let count = u32::try_from(self.var_li.len())
      .map_err(|_| Error::StateTooLarge("package variable count"))?;
    wire.u32(count);
    for (name, value) in &self.var_li {
      if wire.buf.len() >= MAX_PACKAGE_STATE_BYTES {
        return Err(Error::StateTooLarge("package state bytes"));
      }
      write_name(&mut wire, name)?;
      encode_datum(&mut wire, value)?;
    }
    if wire.buf.len() > MAX_PACKAGE_STATE_BYTES {
      return Err(Error::StateTooLarge("package state bytes"));
    }
    Ok(wire.buf)
  }

  /// Decodes a state produced by [`Self::encode`].
  ///
  /// A payload of an older generation — the little-endian v1 layout — is
  /// reported as corrupt instead of being migrated.
  pub fn decode(bytes: &[u8]) -> Result<Self> {
    if bytes.len() > MAX_PACKAGE_STATE_BYTES {
      return Err(Error::StateTooLarge("package state bytes"));
    }
    let mut reader = WireReader::new(bytes);
    let magic = reader.take(MAGIC.len()).map_err(state_wire)?;
    if magic != MAGIC {
      return Err(Error::StateCorrupt("bad magic"));
    }
    if reader.u8().map_err(state_wire)? != VERSION {
      return Err(Error::StateCorrupt("unsupported version"));
    }
    let name = read_name(&mut reader)?;
    let initialized = reader.bool().map_err(state_wire)?;
    // The shared codec sizes payloads through a `u32`, so the count fits
    // `usize` on every supported target.
    let count = reader.u32().map_err(state_wire)? as usize;
    if count > MAX_PACKAGE_VAR_CNT {
      return Err(Error::StateTooLarge("package variable count"));
    }
    if count.saturating_mul(MIN_VAR_ENC_BYTES) > reader.remaining() {
      return Err(Error::StateCorrupt("variable count exceeds payload"));
    }
    let mut var_li = BTreeMap::new();
    for _ in 0..count {
      let var_name = read_name(&mut reader)?;
      // `set` never stores an empty name, so a payload carrying one is not
      // canonical output and is refused instead of round-tripping.
      if var_name.is_empty() {
        return Err(Error::StateCorrupt("empty variable name"));
      }
      if var_li.contains_key(&var_name) {
        return Err(Error::StateCorrupt("duplicate variable name"));
      }
      let value = decode_datum(&mut reader)?;
      var_li.insert(var_name, value);
    }
    if !reader.is_empty() {
      return Err(Error::StateCorrupt("trailing bytes"));
    }
    Ok(Self {
      name,
      initialized,
      var_li,
    })
  }
}

/// Appends one `u32`-prefixed UTF-8 name under every declared bound.
fn write_name(wire: &mut WireWriter, name: &str) -> Result<()> {
  if name.len() > MAX_PACKAGE_NAME_BYTES {
    return Err(Error::StateTooLarge("package variable name"));
  }
  ensure_room(wire, name.len().saturating_add(LEN_PREFIX_BYTES))?;
  wire.text(name).map_err(state_wire)
}

/// Rejects an append that would push the state past the serialized ceiling.
fn ensure_room(wire: &WireWriter, extra: usize) -> Result<()> {
  if wire.buf.len().saturating_add(extra) > MAX_PACKAGE_STATE_BYTES {
    return Err(Error::StateTooLarge("package state bytes"));
  }
  Ok(())
}

/// Appends one tagged datum value.
fn encode_datum(wire: &mut WireWriter, value: &OwnedDatum) -> Result<()> {
  match value {
    OwnedDatum::Null => wire.u8(TAG_NULL),
    OwnedDatum::Bool(inner) => {
      wire.u8(TAG_BOOL);
      wire.bool(*inner);
    }
    OwnedDatum::Int1(inner) => {
      wire.u8(TAG_INT1);
      wire.i8(*inner);
    }
    OwnedDatum::Int2(inner) => {
      wire.u8(TAG_INT2);
      wire.i16(*inner);
    }
    OwnedDatum::Int4(inner) => {
      wire.u8(TAG_INT4);
      wire.i32(*inner);
    }
    OwnedDatum::Int8(inner) => {
      wire.u8(TAG_INT8);
      wire.i64(*inner);
    }
    OwnedDatum::Int128(inner) => {
      wire.u8(TAG_INT128);
      wire.i128(inner.get());
    }
    OwnedDatum::Uint1(inner) => {
      wire.u8(TAG_UINT1);
      wire.u8(*inner);
    }
    OwnedDatum::Uint2(inner) => {
      wire.u8(TAG_UINT2);
      wire.u16(*inner);
    }
    OwnedDatum::Uint4(inner) => {
      wire.u8(TAG_UINT4);
      wire.u32(*inner);
    }
    OwnedDatum::Uint8(inner) => {
      wire.u8(TAG_UINT8);
      wire.u64(*inner);
    }
    OwnedDatum::Uint128(inner) => {
      wire.u8(TAG_UINT128);
      wire.u128(inner.get());
    }
    OwnedDatum::Float4(inner) => {
      wire.u8(TAG_FLOAT4);
      wire.f32(*inner);
    }
    OwnedDatum::Float8(inner) => {
      wire.u8(TAG_FLOAT8);
      wire.f64(*inner);
    }
    OwnedDatum::Text(text) => {
      wire.u8(TAG_TEXT);
      write_blob(wire, text.as_bytes())?;
    }
    OwnedDatum::Bytea(blob) => {
      wire.u8(TAG_BYTEA);
      write_blob(wire, blob.as_slice())?;
    }
    OwnedDatum::Oid(inner) => {
      wire.u8(TAG_OID);
      wire.u32(*inner);
    }
    _ => return Err(Error::StateDatum),
  }
  Ok(())
}

/// Appends one `u32`-prefixed byte string under the text ceiling.
fn write_blob(wire: &mut WireWriter, raw: &[u8]) -> Result<()> {
  if raw.len() > MAX_PACKAGE_TEXT_BYTES {
    return Err(Error::StateTooLarge("package text bytes"));
  }
  ensure_room(wire, raw.len().saturating_add(LEN_PREFIX_BYTES))?;
  wire.raw(raw).map_err(state_wire)
}

/// Reads one `u32`-prefixed UTF-8 name under the declared bound.
///
/// The bound is checked against the declared length before the slice is
/// taken, so an oversized prefix reports a size failure instead of a
/// truncated payload, and no allocation happens before either check passes.
fn read_name(reader: &mut WireReader<'_>) -> Result<String> {
  let len = reader.u32().map_err(state_wire)? as usize;
  if len > MAX_PACKAGE_NAME_BYTES {
    return Err(Error::StateTooLarge("package variable name"));
  }
  let raw = reader.take(len).map_err(state_wire)?;
  from_utf8(raw)
    .map(str::to_owned)
    .map_err(|_| Error::StateCorrupt("name is not UTF-8"))
}

/// Reads one `u32`-prefixed byte string under the text ceiling.
///
/// The ceiling is checked against the declared length before the slice is
/// taken, so an oversized prefix reports a size failure instead of a
/// truncated payload, and no allocation happens before either check passes.
fn read_blob<'b>(reader: &mut WireReader<'b>) -> Result<&'b [u8]> {
  let len = reader.u32().map_err(state_wire)? as usize;
  if len > MAX_PACKAGE_TEXT_BYTES {
    return Err(Error::StateTooLarge("package text bytes"));
  }
  reader.take(len).map_err(state_wire)
}

/// Reads one tagged datum value.
fn decode_datum(reader: &mut WireReader<'_>) -> Result<OwnedDatum> {
  let tag = reader.u8().map_err(state_wire)?;
  let value = match tag {
    TAG_NULL => OwnedDatum::Null,
    TAG_BOOL => OwnedDatum::Bool(reader.bool().map_err(state_wire)?),
    TAG_INT1 => OwnedDatum::Int1(reader.i8().map_err(state_wire)?),
    TAG_INT2 => OwnedDatum::Int2(reader.i16().map_err(state_wire)?),
    TAG_INT4 => OwnedDatum::Int4(reader.i32().map_err(state_wire)?),
    TAG_INT8 => OwnedDatum::Int8(reader.i64().map_err(state_wire)?),
    TAG_INT128 => OwnedDatum::Int128(reader.i128().map_err(state_wire)?.into()),
    TAG_UINT1 => OwnedDatum::Uint1(reader.u8().map_err(state_wire)?),
    TAG_UINT2 => OwnedDatum::Uint2(reader.u16().map_err(state_wire)?),
    TAG_UINT4 => OwnedDatum::Uint4(reader.u32().map_err(state_wire)?),
    TAG_UINT8 => OwnedDatum::Uint8(reader.u64().map_err(state_wire)?),
    TAG_UINT128 => OwnedDatum::Uint128(reader.u128().map_err(state_wire)?.into()),
    TAG_FLOAT4 => OwnedDatum::Float4(reader.f32().map_err(state_wire)?),
    TAG_FLOAT8 => OwnedDatum::Float8(reader.f64().map_err(state_wire)?),
    TAG_TEXT => {
      let raw = read_blob(reader)?;
      let text = from_utf8(raw)
        .map_err(|_| Error::StateCorrupt("text is not UTF-8"))?
        .to_owned();
      OwnedDatum::Text(text.into())
    }
    TAG_BYTEA => OwnedDatum::Bytea(read_blob(reader)?.to_vec().into()),
    TAG_OID => OwnedDatum::Oid(reader.u32().map_err(state_wire)?),
    _ => return Err(Error::StateCorrupt("unknown datum tag")),
  };
  Ok(value)
}

/// Maps one shared wire failure into the package-state vocabulary.
fn state_wire(err: BaseError) -> Error {
  match err {
    BaseError::Codec(reason) => Error::StateCorrupt(reason),
    _ => Error::StateCorrupt("package state wire"),
  }
}
