//! Data type negotiation.
//!
//! The client advertises the database and national character sets, the
//! compile-time and runtime capabilities and then a table of supported data
//! types. Every type is a triple of big-endian `u16` values: the database
//! type, its conversion type and the representation.

use crate::{
  Error, Reader, Result, TNS_CHARSET_AL32UTF8, TNS_ENCODING_CONV_LENGTH, TNS_ENCODING_MULTI_BYTE,
  ttc::kind::TNS_MSG_TYPE_DATA_TYPES,
};

/// Native representation.
pub const TNS_TYPE_REP_NATIVE: u16 = 0;
/// Universal representation.
pub const TNS_TYPE_REP_UNIVERSAL: u16 = 1;
/// Oracle number representation.
pub const TNS_TYPE_REP_ORACLE: u16 = 10;

/// Compile-time capabilities advertised by AnyDB.
pub const COMPILE_CAPS: [u8; 55] = [
  6, 0, 0, 0, 234, 24, 0, 24, 1, 1, 0, 0, 0, 0, 0, 41, 144, 3, 7, 3, 0, 1, 0, 207, 0, 0, 4, 1, 0,
  0, 0, 16, 0, 0, 12, 32, 0, 184, 0, 8, 70, 0, 0, 0, 62, 35, 0, 0, 0, 0, 0, 0, 3, 0, 4,
];

/// Runtime capabilities advertised by AnyDB.
pub const RUNTIME_CAPS: [u8; 13] = [2, 0, 0, 0, 0, 0, 5, 0, 0, 0, 0, 0, 0];

/// Oracle TTC data type (`Dty`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u16)]
pub enum Dty {
  /// Variable-length character string.
  Varchar = 1,
  /// Oracle number.
  Number = 2,
  /// Binary integer.
  BinaryInteger = 3,
  /// Binary float.
  Float = 4,
  /// Fixed character string.
  Str = 5,
  /// Variable number.
  Vnu = 6,
  /// Long character string.
  Long = 8,
  /// Variable character string.
  Vcs = 9,
  /// Rowid descriptor.
  Rowid = 11,
  /// Date and time.
  DateTime = 12,
  /// Raw bytes.
  Raw = 23,
  /// Character.
  Char = 96,
  /// Binary double.
  BinaryDouble = 101,
  /// Object.
  Object = 109,
  /// Character large object.
  Clob = 112,
  /// Binary large object.
  Blob = 113,
  /// Cursor.
  Cursor = 116,
  /// JSON.
  Json = 119,
  /// Vector.
  Vector = 127,
  /// Timestamp with local time zone.
  Timestamp = 180,
  /// Timestamp with time zone.
  TimestampTz = 181,
  /// Universal rowid.
  Urowid = 208,
  /// Timestamp with local time zone storage.
  TimestampLtz = 231,
  /// Boolean.
  Boolean = 252,
}

impl Dty {
  /// Wire discriminant of this type.
  #[inline]
  #[must_use]
  pub const fn as_u16(self) -> u16 {
    self as u16
  }

  /// Wire discriminant of this type truncated to one byte.
  #[inline]
  #[must_use]
  pub const fn as_u8(self) -> u8 {
    self as u8
  }

  /// Decodes the data types this codec interprets.
  #[inline]
  #[must_use]
  pub const fn from_u16(raw: u16) -> Option<Self> {
    match raw {
      1 => Some(Self::Varchar),
      2 => Some(Self::Number),
      3 => Some(Self::BinaryInteger),
      4 => Some(Self::Float),
      5 => Some(Self::Str),
      6 => Some(Self::Vnu),
      8 => Some(Self::Long),
      9 => Some(Self::Vcs),
      11 => Some(Self::Rowid),
      12 => Some(Self::DateTime),
      23 => Some(Self::Raw),
      96 => Some(Self::Char),
      101 => Some(Self::BinaryDouble),
      109 => Some(Self::Object),
      112 => Some(Self::Clob),
      113 => Some(Self::Blob),
      116 => Some(Self::Cursor),
      119 => Some(Self::Json),
      127 => Some(Self::Vector),
      180 => Some(Self::Timestamp),
      181 => Some(Self::TimestampTz),
      208 => Some(Self::Urowid),
      231 => Some(Self::TimestampLtz),
      252 => Some(Self::Boolean),
      _ => None,
    }
  }
}

/// One negotiated data type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DataTypeDef {
  /// Database type.
  pub data_type: u16,
  /// Conversion type.
  pub conv_data_type: u16,
  /// Representation.
  pub representation: u16,
}

impl DataTypeDef {
  /// Builds one definition.
  #[inline]
  #[must_use]
  pub const fn new(data_type: u16, conv_data_type: u16, representation: u16) -> Self {
    Self {
      data_type,
      conv_data_type,
      representation,
    }
  }
}

/// Every type AnyDB advertises, in wire order.
pub const DATA_TYPES: [DataTypeDef; 322] = [
  DataTypeDef::new(1, 1, 1),
  DataTypeDef::new(2, 2, 10),
  DataTypeDef::new(8, 8, 1),
  DataTypeDef::new(12, 12, 10),
  DataTypeDef::new(23, 23, 1),
  DataTypeDef::new(24, 24, 1),
  DataTypeDef::new(25, 25, 1),
  DataTypeDef::new(26, 26, 1),
  DataTypeDef::new(27, 27, 10),
  DataTypeDef::new(28, 28, 1),
  DataTypeDef::new(29, 29, 1),
  DataTypeDef::new(30, 30, 1),
  DataTypeDef::new(31, 31, 1),
  DataTypeDef::new(32, 32, 1),
  DataTypeDef::new(33, 33, 1),
  DataTypeDef::new(10, 10, 1),
  DataTypeDef::new(11, 11, 1),
  DataTypeDef::new(40, 40, 1),
  DataTypeDef::new(41, 41, 1),
  DataTypeDef::new(117, 117, 1),
  DataTypeDef::new(120, 120, 1),
  DataTypeDef::new(290, 290, 1),
  DataTypeDef::new(291, 291, 1),
  DataTypeDef::new(292, 292, 1),
  DataTypeDef::new(293, 293, 1),
  DataTypeDef::new(294, 294, 1),
  DataTypeDef::new(298, 298, 1),
  DataTypeDef::new(299, 299, 1),
  DataTypeDef::new(300, 300, 1),
  DataTypeDef::new(301, 301, 1),
  DataTypeDef::new(302, 302, 1),
  DataTypeDef::new(303, 303, 1),
  DataTypeDef::new(304, 304, 1),
  DataTypeDef::new(305, 305, 1),
  DataTypeDef::new(306, 306, 1),
  DataTypeDef::new(307, 307, 1),
  DataTypeDef::new(308, 308, 1),
  DataTypeDef::new(309, 309, 1),
  DataTypeDef::new(310, 310, 1),
  DataTypeDef::new(311, 311, 1),
  DataTypeDef::new(312, 312, 1),
  DataTypeDef::new(313, 313, 1),
  DataTypeDef::new(315, 315, 1),
  DataTypeDef::new(316, 316, 1),
  DataTypeDef::new(317, 317, 1),
  DataTypeDef::new(318, 318, 1),
  DataTypeDef::new(319, 319, 1),
  DataTypeDef::new(320, 320, 1),
  DataTypeDef::new(321, 321, 1),
  DataTypeDef::new(322, 322, 1),
  DataTypeDef::new(323, 323, 1),
  DataTypeDef::new(327, 327, 1),
  DataTypeDef::new(328, 328, 1),
  DataTypeDef::new(329, 329, 1),
  DataTypeDef::new(331, 331, 1),
  DataTypeDef::new(333, 333, 1),
  DataTypeDef::new(334, 334, 1),
  DataTypeDef::new(335, 335, 1),
  DataTypeDef::new(336, 336, 1),
  DataTypeDef::new(337, 337, 1),
  DataTypeDef::new(338, 338, 1),
  DataTypeDef::new(339, 339, 1),
  DataTypeDef::new(340, 340, 1),
  DataTypeDef::new(341, 341, 1),
  DataTypeDef::new(342, 342, 1),
  DataTypeDef::new(343, 343, 1),
  DataTypeDef::new(344, 344, 1),
  DataTypeDef::new(345, 345, 1),
  DataTypeDef::new(346, 346, 1),
  DataTypeDef::new(348, 348, 1),
  DataTypeDef::new(349, 349, 1),
  DataTypeDef::new(354, 354, 1),
  DataTypeDef::new(355, 355, 1),
  DataTypeDef::new(359, 359, 1),
  DataTypeDef::new(363, 363, 1),
  DataTypeDef::new(380, 380, 1),
  DataTypeDef::new(381, 381, 1),
  DataTypeDef::new(382, 382, 1),
  DataTypeDef::new(383, 383, 1),
  DataTypeDef::new(384, 384, 1),
  DataTypeDef::new(385, 385, 1),
  DataTypeDef::new(386, 386, 1),
  DataTypeDef::new(387, 387, 1),
  DataTypeDef::new(388, 388, 1),
  DataTypeDef::new(389, 389, 1),
  DataTypeDef::new(390, 390, 1),
  DataTypeDef::new(391, 391, 1),
  DataTypeDef::new(393, 393, 1),
  DataTypeDef::new(394, 394, 1),
  DataTypeDef::new(395, 395, 1),
  DataTypeDef::new(396, 396, 1),
  DataTypeDef::new(397, 397, 1),
  DataTypeDef::new(398, 398, 1),
  DataTypeDef::new(399, 399, 1),
  DataTypeDef::new(400, 400, 1),
  DataTypeDef::new(401, 401, 1),
  DataTypeDef::new(404, 404, 1),
  DataTypeDef::new(405, 405, 1),
  DataTypeDef::new(406, 406, 1),
  DataTypeDef::new(407, 407, 1),
  DataTypeDef::new(413, 413, 1),
  DataTypeDef::new(414, 414, 1),
  DataTypeDef::new(415, 415, 1),
  DataTypeDef::new(416, 416, 1),
  DataTypeDef::new(417, 417, 1),
  DataTypeDef::new(418, 418, 1),
  DataTypeDef::new(419, 419, 1),
  DataTypeDef::new(420, 420, 1),
  DataTypeDef::new(421, 421, 1),
  DataTypeDef::new(422, 422, 1),
  DataTypeDef::new(423, 423, 1),
  DataTypeDef::new(424, 424, 1),
  DataTypeDef::new(425, 425, 1),
  DataTypeDef::new(426, 426, 1),
  DataTypeDef::new(427, 427, 1),
  DataTypeDef::new(429, 429, 1),
  DataTypeDef::new(430, 430, 1),
  DataTypeDef::new(431, 431, 1),
  DataTypeDef::new(432, 432, 1),
  DataTypeDef::new(433, 433, 1),
  DataTypeDef::new(449, 449, 1),
  DataTypeDef::new(450, 450, 1),
  DataTypeDef::new(454, 454, 1),
  DataTypeDef::new(455, 455, 1),
  DataTypeDef::new(456, 456, 1),
  DataTypeDef::new(457, 457, 1),
  DataTypeDef::new(458, 458, 1),
  DataTypeDef::new(459, 459, 1),
  DataTypeDef::new(460, 460, 1),
  DataTypeDef::new(461, 461, 1),
  DataTypeDef::new(462, 462, 1),
  DataTypeDef::new(463, 463, 1),
  DataTypeDef::new(466, 466, 1),
  DataTypeDef::new(467, 467, 1),
  DataTypeDef::new(468, 468, 1),
  DataTypeDef::new(469, 469, 1),
  DataTypeDef::new(470, 470, 1),
  DataTypeDef::new(471, 471, 1),
  DataTypeDef::new(472, 472, 1),
  DataTypeDef::new(473, 473, 1),
  DataTypeDef::new(474, 474, 1),
  DataTypeDef::new(475, 475, 1),
  DataTypeDef::new(476, 476, 1),
  DataTypeDef::new(477, 477, 1),
  DataTypeDef::new(478, 478, 1),
  DataTypeDef::new(479, 479, 1),
  DataTypeDef::new(480, 480, 1),
  DataTypeDef::new(481, 481, 1),
  DataTypeDef::new(482, 482, 1),
  DataTypeDef::new(483, 483, 1),
  DataTypeDef::new(484, 484, 1),
  DataTypeDef::new(485, 485, 1),
  DataTypeDef::new(486, 486, 1),
  DataTypeDef::new(490, 490, 1),
  DataTypeDef::new(491, 491, 1),
  DataTypeDef::new(492, 492, 1),
  DataTypeDef::new(493, 493, 1),
  DataTypeDef::new(494, 494, 1),
  DataTypeDef::new(495, 495, 1),
  DataTypeDef::new(496, 496, 1),
  DataTypeDef::new(498, 498, 1),
  DataTypeDef::new(499, 499, 1),
  DataTypeDef::new(500, 500, 1),
  DataTypeDef::new(501, 501, 1),
  DataTypeDef::new(502, 502, 1),
  DataTypeDef::new(509, 509, 1),
  DataTypeDef::new(510, 510, 1),
  DataTypeDef::new(513, 513, 1),
  DataTypeDef::new(514, 514, 1),
  DataTypeDef::new(516, 516, 1),
  DataTypeDef::new(517, 517, 1),
  DataTypeDef::new(518, 518, 1),
  DataTypeDef::new(519, 519, 1),
  DataTypeDef::new(520, 520, 1),
  DataTypeDef::new(521, 521, 1),
  DataTypeDef::new(522, 522, 1),
  DataTypeDef::new(523, 523, 1),
  DataTypeDef::new(524, 524, 1),
  DataTypeDef::new(525, 525, 1),
  DataTypeDef::new(526, 526, 1),
  DataTypeDef::new(527, 527, 1),
  DataTypeDef::new(528, 528, 1),
  DataTypeDef::new(529, 529, 1),
  DataTypeDef::new(530, 530, 1),
  DataTypeDef::new(531, 531, 1),
  DataTypeDef::new(532, 532, 1),
  DataTypeDef::new(533, 533, 1),
  DataTypeDef::new(534, 534, 1),
  DataTypeDef::new(535, 535, 1),
  DataTypeDef::new(536, 536, 1),
  DataTypeDef::new(537, 537, 1),
  DataTypeDef::new(538, 538, 1),
  DataTypeDef::new(539, 539, 1),
  DataTypeDef::new(540, 540, 1),
  DataTypeDef::new(541, 541, 1),
  DataTypeDef::new(542, 542, 1),
  DataTypeDef::new(543, 543, 1),
  DataTypeDef::new(560, 560, 1),
  DataTypeDef::new(565, 565, 1),
  DataTypeDef::new(572, 572, 1),
  DataTypeDef::new(573, 573, 1),
  DataTypeDef::new(574, 574, 1),
  DataTypeDef::new(575, 575, 1),
  DataTypeDef::new(576, 576, 1),
  DataTypeDef::new(578, 578, 1),
  DataTypeDef::new(563, 563, 1),
  DataTypeDef::new(564, 564, 1),
  DataTypeDef::new(579, 579, 1),
  DataTypeDef::new(580, 580, 1),
  DataTypeDef::new(581, 581, 1),
  DataTypeDef::new(582, 582, 1),
  DataTypeDef::new(583, 583, 1),
  DataTypeDef::new(584, 584, 1),
  DataTypeDef::new(585, 585, 1),
  DataTypeDef::new(3, 2, 10),
  DataTypeDef::new(4, 2, 10),
  DataTypeDef::new(5, 1, 1),
  DataTypeDef::new(6, 2, 10),
  DataTypeDef::new(7, 2, 10),
  DataTypeDef::new(9, 1, 1),
  DataTypeDef::new(15, 1, 1),
  DataTypeDef::new(39, 39, 1),
  DataTypeDef::new(68, 2, 10),
  DataTypeDef::new(91, 2, 10),
  DataTypeDef::new(94, 1, 1),
  DataTypeDef::new(95, 23, 1),
  DataTypeDef::new(96, 96, 1),
  DataTypeDef::new(97, 96, 1),
  DataTypeDef::new(100, 100, 1),
  DataTypeDef::new(101, 101, 1),
  DataTypeDef::new(102, 102, 1),
  DataTypeDef::new(104, 11, 1),
  DataTypeDef::new(106, 106, 1),
  DataTypeDef::new(108, 109, 1),
  DataTypeDef::new(109, 109, 1),
  DataTypeDef::new(110, 111, 1),
  DataTypeDef::new(111, 111, 1),
  DataTypeDef::new(112, 112, 1),
  DataTypeDef::new(113, 113, 1),
  DataTypeDef::new(114, 114, 1),
  DataTypeDef::new(115, 115, 1),
  DataTypeDef::new(116, 102, 1),
  DataTypeDef::new(119, 119, 1),
  DataTypeDef::new(198, 198, 1),
  DataTypeDef::new(146, 146, 1),
  DataTypeDef::new(152, 2, 10),
  DataTypeDef::new(153, 2, 10),
  DataTypeDef::new(154, 2, 10),
  DataTypeDef::new(155, 1, 1),
  DataTypeDef::new(156, 12, 10),
  DataTypeDef::new(172, 2, 10),
  DataTypeDef::new(178, 178, 1),
  DataTypeDef::new(179, 179, 1),
  DataTypeDef::new(180, 180, 1),
  DataTypeDef::new(181, 181, 1),
  DataTypeDef::new(182, 182, 1),
  DataTypeDef::new(183, 183, 1),
  DataTypeDef::new(184, 12, 10),
  DataTypeDef::new(185, 185, 1),
  DataTypeDef::new(186, 186, 1),
  DataTypeDef::new(187, 187, 1),
  DataTypeDef::new(188, 188, 1),
  DataTypeDef::new(189, 189, 1),
  DataTypeDef::new(190, 190, 1),
  DataTypeDef::new(195, 112, 1),
  DataTypeDef::new(196, 113, 1),
  DataTypeDef::new(197, 114, 1),
  DataTypeDef::new(208, 208, 1),
  DataTypeDef::new(231, 231, 1),
  DataTypeDef::new(232, 231, 1),
  DataTypeDef::new(233, 233, 1),
  DataTypeDef::new(241, 109, 1),
  DataTypeDef::new(252, 252, 1),
  DataTypeDef::new(590, 590, 1),
  DataTypeDef::new(591, 591, 1),
  DataTypeDef::new(592, 592, 1),
  DataTypeDef::new(613, 613, 1),
  DataTypeDef::new(614, 614, 1),
  DataTypeDef::new(615, 615, 1),
  DataTypeDef::new(616, 616, 1),
  DataTypeDef::new(611, 611, 1),
  DataTypeDef::new(612, 612, 1),
  DataTypeDef::new(593, 593, 1),
  DataTypeDef::new(594, 594, 1),
  DataTypeDef::new(595, 595, 1),
  DataTypeDef::new(596, 596, 1),
  DataTypeDef::new(597, 597, 1),
  DataTypeDef::new(598, 598, 1),
  DataTypeDef::new(599, 599, 1),
  DataTypeDef::new(600, 600, 1),
  DataTypeDef::new(601, 601, 1),
  DataTypeDef::new(602, 602, 1),
  DataTypeDef::new(603, 603, 1),
  DataTypeDef::new(604, 604, 1),
  DataTypeDef::new(605, 605, 1),
  DataTypeDef::new(622, 622, 1),
  DataTypeDef::new(623, 623, 1),
  DataTypeDef::new(624, 624, 1),
  DataTypeDef::new(625, 625, 1),
  DataTypeDef::new(626, 626, 1),
  DataTypeDef::new(627, 627, 1),
  DataTypeDef::new(628, 628, 1),
  DataTypeDef::new(629, 629, 1),
  DataTypeDef::new(630, 630, 1),
  DataTypeDef::new(631, 631, 1),
  DataTypeDef::new(632, 632, 1),
  DataTypeDef::new(637, 637, 1),
  DataTypeDef::new(638, 638, 1),
  DataTypeDef::new(636, 636, 1),
  DataTypeDef::new(639, 639, 1),
  DataTypeDef::new(663, 663, 1),
  DataTypeDef::new(640, 640, 1),
  DataTypeDef::new(652, 652, 1),
  DataTypeDef::new(646, 646, 1),
  DataTypeDef::new(647, 647, 1),
  DataTypeDef::new(127, 127, 1),
  DataTypeDef::new(660, 660, 1),
  DataTypeDef::new(661, 661, 1),
  DataTypeDef::new(665, 665, 1),
  DataTypeDef::new(668, 668, 1),
  DataTypeDef::new(669, 669, 1),
  DataTypeDef::new(670, 670, 1),
];

/// Data type negotiation advertised by one peer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataTypeNegotiation {
  /// Compile-time capability bytes.
  pub compile_caps: Vec<u8>,
  /// Runtime capability bytes.
  pub runtime_caps: Vec<u8>,
  /// Advertised type definitions in wire order.
  pub data_type_li: Vec<DataTypeDef>,
}

impl Default for DataTypeNegotiation {
  fn default() -> Self {
    Self {
      compile_caps: COMPILE_CAPS.to_vec(),
      runtime_caps: RUNTIME_CAPS.to_vec(),
      data_type_li: DATA_TYPES.to_vec(),
    }
  }
}

impl DataTypeNegotiation {
  /// Whether the peer advertised `dty`.
  #[must_use]
  pub fn contains(&self, dty: Dty) -> bool {
    let raw = dty.as_u16();
    self.data_type_li.iter().any(|def| def.data_type == raw)
  }

  /// Appends the negotiation message to `out`.
  ///
  /// # Errors
  ///
  /// Returns [`Error::TtcFieldTooLarge`] when a capability list cannot fit its
  /// short length, or a truncation failure when a definition is incomplete.
  pub fn encode_into(&self, out: &mut Vec<u8>) -> Result<()> {
    out.push(TNS_MSG_TYPE_DATA_TYPES);
    out.extend_from_slice(&TNS_CHARSET_AL32UTF8.to_le_bytes());
    out.extend_from_slice(&TNS_CHARSET_AL32UTF8.to_le_bytes());
    out.push(TNS_ENCODING_MULTI_BYTE | TNS_ENCODING_CONV_LENGTH);
    write_short_bytes(out, &self.compile_caps)?;
    write_short_bytes(out, &self.runtime_caps)?;
    for def in &self.data_type_li {
      out.extend_from_slice(&def.data_type.to_be_bytes());
      out.extend_from_slice(&def.conv_data_type.to_be_bytes());
      out.extend_from_slice(&def.representation.to_be_bytes());
      out.extend_from_slice(&0_u16.to_be_bytes());
    }
    out.extend_from_slice(&0_u16.to_be_bytes());
    Ok(())
  }

  /// Decodes one negotiation message and reports the bytes consumed.
  ///
  /// # Errors
  ///
  /// Returns [`Error::BadPacketType`] for another message, or a truncation and
  /// framing failure for a malformed field.
  pub fn decode(buf: &[u8]) -> Result<(Self, usize)> {
    let mut reader = Reader::new(buf);
    let kind = reader.get_u8()?;
    if kind != TNS_MSG_TYPE_DATA_TYPES {
      return Err(Error::BadPacketType(kind));
    }
    reader.get_bytes(4)?;
    reader.get_u8()?;
    let compile_caps = reader.get_bytes_with_length()?.to_vec();
    let runtime_caps = reader.get_bytes_with_length()?.to_vec();
    let mut data_type_li = Vec::new();
    loop {
      let data_type = reader.get_u16()?;
      if data_type == 0 {
        break;
      }
      let conv_data_type = reader.get_u16()?;
      let representation = reader.get_u16()?;
      let reserved = reader.get_u16()?;
      if reserved != 0 || conv_data_type == 0 {
        return Err(Error::MalformedPacket(
          "data type definition is not a triple",
        ));
      }
      data_type_li.push(DataTypeDef::new(data_type, conv_data_type, representation));
    }
    Ok((
      Self {
        compile_caps,
        runtime_caps,
        data_type_li,
      },
      reader.position(),
    ))
  }
}

fn write_short_bytes(out: &mut Vec<u8>, src: &[u8]) -> Result<()> {
  let len = u8::try_from(src.len()).map_err(|_| Error::TtcFieldTooLarge(src.len()))?;
  out.push(len);
  out.extend_from_slice(src);
  Ok(())
}
