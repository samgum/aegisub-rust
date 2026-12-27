//! Character encoding detection, conversion, and complete ISO-6937-2 codec.
//!
//! Faithful port of `libaegisub/common/charset.cpp` and `libaegisub/common/charset_6937.cpp`.

use std::collections::HashMap;
use std::fs::File;
use std::io::Read;
use std::path::Path;

use chardetng::EncodingDetector;
use encoding_rs::Encoding;
use once_cell::sync::Lazy;

use crate::{Error, Result};

/// Maximum file size (100 MiB) before classifying as binary.
pub const MAX_TEXT_FILE_SIZE: u64 = 100 * 1024 * 1024;

/// Reason why [`detect_encoding`] chose its result.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DetectReason {
    /// Matched a known byte-order mark or magic header (UTF-8/16/32 BOM or EBML).
    Signature,
    /// Exceeded 100 MiB file size limit.
    SizeHeuristic,
    /// Exceeded control-byte ratio (> 1/8 of inspected bytes).
    BinaryHeuristic,
    /// Content is valid UTF-8.
    ValidUtf8,
    /// Detected by statistical character encoding detector (`chardetng`).
    Chardet,
    /// Fallback to UTF-8.
    Utf8Fallback,
}

/// Detect the character encoding of an in-memory byte slice.
///
/// Returns `(encoding_name, reason)` where `encoding_name` is lowercase canonical
/// (e.g. `"utf-8"`, `"utf-16le"`, `"utf-32be"`, `"shift_jis"`, `"binary"`).
pub fn detect_encoding(bytes: &[u8]) -> (String, DetectReason) {
    if bytes.len() >= 4 {
        if bytes.starts_with(&[0x00, 0x00, 0xFE, 0xFF]) {
            return ("utf-32be".to_string(), DetectReason::Signature);
        }
        if bytes.starts_with(&[0xFF, 0xFE, 0x00, 0x00]) {
            return ("utf-32le".to_string(), DetectReason::Signature);
        }
        if bytes.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]) {
            // EBML / Matroska
            return ("binary".to_string(), DetectReason::Signature);
        }
    }
    if bytes.len() >= 3 && bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        return ("utf-8".to_string(), DetectReason::Signature);
    }
    if bytes.len() >= 2 {
        if bytes.starts_with(&[0xFE, 0xFF]) {
            return ("utf-16be".to_string(), DetectReason::Signature);
        }
        if bytes.starts_with(&[0xFF, 0xFE]) {
            return ("utf-16le".to_string(), DetectReason::Signature);
        }
    }

    if (bytes.len() as u64) > MAX_TEXT_FILE_SIZE {
        return ("binary".to_string(), DetectReason::SizeHeuristic);
    }

    // Check binary heuristic in 4096-byte chunks matching upstream charset.cpp
    let mut binaryish: u64 = 0;
    let mut offset: u64 = 0;
    for chunk in bytes.chunks(4096) {
        offset += chunk.len() as u64;
        for &b in chunk {
            if b < 32 && b != b'\r' && b != b'\n' && b != b'\t' {
                binaryish += 1;
            }
        }
        if binaryish > offset / 8 {
            return ("binary".to_string(), DetectReason::BinaryHeuristic);
        }
    }

    if std::str::from_utf8(bytes).is_ok() {
        return ("utf-8".to_string(), DetectReason::ValidUtf8);
    }

    let mut detector = EncodingDetector::new();
    detector.feed(bytes, true);
    let enc = detector.guess(None, true);
    (enc.name().to_ascii_lowercase(), DetectReason::Chardet)
}

/// Detect the character encoding of a file on disk without reading huge files into memory.
pub fn detect_encoding_file(path: &Path) -> Result<(String, DetectReason)> {
    let mut file = File::open(path)?;
    let size = file.metadata()?.len();
    if size > MAX_TEXT_FILE_SIZE {
        return Ok(("binary".to_string(), DetectReason::SizeHeuristic));
    }

    let mut data = Vec::with_capacity(size as usize);
    file.read_to_end(&mut data)?;
    Ok(detect_encoding(&data))
}

fn is_iso6937_label(label: &str) -> bool {
    let norm = label.trim().to_ascii_lowercase();
    matches!(
        norm.as_str(),
        "iso-6937" | "iso-6937-2" | "iso6937" | "iso_6937-2-25" | "iso-6937-2-25"
    )
}

/// Decode `bytes` from the specified encoding into a Rust UTF-8 `String`.
///
/// Supports all `encoding_rs` charsets, `utf-32le` / `utf-32be`, and `iso-6937-2`.
pub fn decode_bytes(bytes: &[u8], encoding: &str) -> Result<String> {
    let norm = encoding.trim().to_ascii_lowercase();
    if norm == "binary" {
        return Err(Error::Encoding("cannot decode binary stream as text".into()));
    }
    if is_iso6937_label(&norm) {
        return iso6937_decode(bytes);
    }
    if norm == "utf-32be" || norm == "utf32be" {
        return decode_utf32(bytes, true);
    }
    if norm == "utf-32le" || norm == "utf32le" {
        return decode_utf32(bytes, false);
    }

    let enc = Encoding::for_label(norm.as_bytes())
        .ok_or_else(|| Error::Encoding(format!("unsupported encoding: {encoding}")))?;

    let (cow, _actual_enc, _had_errors) = enc.decode(bytes);
    Ok(cow.into_owned())
}

/// Encode a Rust UTF-8 string into `encoding`.
///
/// Supports all `encoding_rs` charsets, `utf-32le` / `utf-32be`, and `iso-6937-2`.
pub fn encode_string(text: &str, encoding: &str) -> Result<Vec<u8>> {
    let norm = encoding.trim().to_ascii_lowercase();
    if norm == "binary" {
        return Err(Error::Encoding("cannot encode text as binary".into()));
    }
    if is_iso6937_label(&norm) {
        return iso6937_encode(text, true);
    }
    if norm == "utf-32be" || norm == "utf32be" {
        let mut out = Vec::with_capacity(text.chars().count() * 4);
        for c in text.chars() {
            out.extend_from_slice(&(c as u32).to_be_bytes());
        }
        return Ok(out);
    }
    if norm == "utf-32le" || norm == "utf32le" {
        let mut out = Vec::with_capacity(text.chars().count() * 4);
        for c in text.chars() {
            out.extend_from_slice(&(c as u32).to_le_bytes());
        }
        return Ok(out);
    }
    if norm == "utf-16be" || norm == "utf16be" {
        let mut out = Vec::with_capacity(text.len() * 2);
        for unit in text.encode_utf16() {
            out.extend_from_slice(&unit.to_be_bytes());
        }
        return Ok(out);
    }
    if norm == "utf-16le" || norm == "utf16le" {
        let mut out = Vec::with_capacity(text.len() * 2);
        for unit in text.encode_utf16() {
            out.extend_from_slice(&unit.to_le_bytes());
        }
        return Ok(out);
    }

    let enc = Encoding::for_label(norm.as_bytes())
        .ok_or_else(|| Error::Encoding(format!("unsupported encoding: {encoding}")))?;
    let (cow, _actual_enc, _had_unmappable) = enc.encode(text);
    Ok(cow.into_owned())
}

fn decode_utf32(bytes: &[u8], big_endian: bool) -> Result<String> {
    let slice = if big_endian && bytes.starts_with(&[0x00, 0x00, 0xFE, 0xFF]) {
        &bytes[4..]
    } else if !big_endian && bytes.starts_with(&[0xFF, 0xFE, 0x00, 0x00]) {
        &bytes[4..]
    } else {
        bytes
    };

    let mut out = String::with_capacity(slice.len() / 4);
    for chunk in slice.chunks(4) {
        if chunk.len() < 4 {
            out.push(char::REPLACEMENT_CHARACTER);
            break;
        }
        let arr = [chunk[0], chunk[1], chunk[2], chunk[3]];
        let cp = if big_endian {
            u32::from_be_bytes(arr)
        } else {
            u32::from_le_bytes(arr)
        };
        out.push(char::from_u32(cp).unwrap_or(char::REPLACEMENT_CHARACTER));
    }
    Ok(out)
}

// ============================================================================
// Complete ISO-6937-2 Table (exact port of libaegisub/common/charset_6937.cpp)
// ============================================================================

/// ISO-6937-2 encoded values for Unicode codepoints `0x0000..=0x017E` (383 entries).
/// A value `<= 0xFF` is a 1-byte sequence; a value `> 0xFF` is a 2-byte sequence
/// `(hi = (v >> 8) as u8, lo = (v & 0xFF) as u8)`. `0` (for non-NUL) means unmappable.
const ISO6937_CODEPOINTS: [u16; 383] = [
    0x00,   0x01,   0x02,   0x03,   0x04,
    0x05,   0x06,   0x07,   0x08,   0x09,
    0x0A,   0x0B,   0x0C,   0x0D,   0x0E,
    0x0F,   0x10,   0x11,   0x12,   0x13,
    0x14,   0x15,   0x16,   0x17,   0x18,
    0x19,   0x1A,   0x1B,   0x1C,   0x1D,
    0x1E,   0x1F,   0x20,   0x21,   0x22,
    0x23,   0x24,   0x25,   0x26,   0x27,
    0x28,   0x29,   0x2A,   0x2B,   0x2C,
    0x2D,   0x2E,   0x2F,   0x30,   0x31,
    0x32,   0x33,   0x34,   0x35,   0x36,
    0x37,   0x38,   0x39,   0x3A,   0x3B,
    0x3C,   0x3D,   0x3E,   0x3F,   0x40,
    0x41,   0x42,   0x43,   0x44,   0x45,
    0x46,   0x47,   0x48,   0x49,   0x4A,
    0x4B,   0x4C,   0x4D,   0x4E,   0x4F,
    0x50,   0x51,   0x52,   0x53,   0x54,
    0x55,   0x56,   0x57,   0x58,   0x59,
    0x5A,   0x5B,   0x5C,   0x5D,   0x5E,
    0x5F,   0x60,   0x61,   0x62,   0x63,
    0x64,   0x65,   0x66,   0x67,   0x68,
    0x69,   0x6A,   0x6B,   0x6C,   0x6D,
    0x6E,   0x6F,   0x70,   0x71,   0x72,
    0x73,   0x74,   0x75,   0x76,   0x77,
    0x78,   0x79,   0x7A,   0x7B,   0x7C,
    0x7D,   0x7E,   0x7F,   0x80,   0x81,
    0x82,   0x83,   0x84,   0x85,   0x86,
    0x87,   0x88,   0x89,   0x8A,   0x8B,
    0x8C,   0x8D,   0x8E,   0x8F,   0x90,
    0x91,   0x92,   0x93,   0x94,   0x95,
    0x96,   0x97,   0x98,   0x99,   0x9A,
    0x9B,   0x9C,   0x9D,   0x9E,   0x9F,
    0xA0,   0xA1,   0xA2,   0xA3,   0xA8,
    0xA5,   0x00,   0xA7,   0xC820, 0xD3,
    0xE3,   0xAB,   0x00,   0x00,   0xD2,
    0xC520, 0xB0,   0xB1,   0xB2,   0xB3,
    0xC220, 0xB5,   0xB6,   0xB7,   0xCB20,
    0xD1,   0xEB,   0xBB,   0xBC,   0xBD,
    0xBE,   0xBF,   0xC141, 0xC241, 0xC341,
    0xC441, 0xC841, 0xCA41, 0xE1,   0xCB43,
    0xC145, 0xC245, 0xC345, 0xC845, 0xC149,
    0xC249, 0xC349, 0xC849, 0xE2,   0xC44E,
    0xC14F, 0xC24F, 0xC34F, 0xC44F, 0xC84F,
    0xB4,   0xE9,   0xC155, 0xC255, 0xC355,
    0xC855, 0xC259, 0xEC,   0xFB,   0xC161,
    0xC261, 0xC361, 0xC461, 0xC861, 0xCA61,
    0xF1,   0xCB63, 0xC165, 0xC265, 0xC365,
    0xC865, 0xC169, 0xC269, 0xC369, 0xC869,
    0xF3,   0xC46E, 0xC16F, 0xC26F, 0xC36F,
    0xC46F, 0xC86F, 0xB8,   0xF9,   0xC175,
    0xC275, 0xC375, 0xC875, 0xC279, 0xFC,
    0xC879, 0xC541, 0xC561, 0xC641, 0xC661,
    0xCE41, 0xCE61, 0xC243, 0xC263, 0xC343,
    0xC363, 0xC743, 0xC763, 0xCF43, 0xCF63,
    0xCF44, 0xCF64, 0x00,   0xF2,   0xC545,
    0xC565, 0x00,   0x00,   0xC745, 0xC765,
    0xCE45, 0xCE65, 0xCF45, 0xCF65, 0xC347,
    0xC367, 0xC647, 0xC667, 0xC747, 0xC767,
    0xCB47, 0xCB67, 0xC348, 0xC368, 0xE4,
    0xF4,   0xC449, 0xC469, 0xC549, 0xC569,
    0x00,   0x00,   0xCE49, 0xCE69, 0xC749,
    0xF5,   0xE6,   0xF6,   0xC34A, 0xC36A,
    0xCB4B, 0xCB6B, 0xF0,   0xC24C, 0xC26C,
    0xCB4C, 0xCB6C, 0xCF4C, 0xCF6C, 0xE7,
    0xF7,   0xE8,   0xF8,   0xC24E, 0xC26E,
    0xCB4E, 0xCB6E, 0xCF4E, 0xCF6E, 0xEF,
    0xEE,   0xFE,   0xC54F, 0xC56F, 0x00,
    0x00,   0xCD4F, 0xCD6F, 0xEA,   0xFA,
    0xC252, 0xC272, 0xCB52, 0xCB72, 0xCF52,
    0xCF72, 0xC253, 0xC273, 0xC353, 0xC373,
    0xCB53, 0xCB73, 0xCF53, 0xCF73, 0xCB54,
    0xCB74, 0xCF54, 0xCF74, 0xED,   0xFD,
    0xC455, 0xC475, 0xC555, 0xC575, 0xC655,
    0xC675, 0xCA55, 0xCA75, 0xCD55, 0xCD75,
    0xCE55, 0xCE75, 0xC357, 0xC377, 0xC359,
    0xC379, 0xC859, 0xC25A, 0xC27A, 0xC75A,
    0xC77A, 0xCF5A, 0xCF7A,
];

/// Extended non-contiguous ISO-6937-2 mappings (sorted by Unicode codepoint).
const ISO6937_EXTENDED_CODEPOINTS: [(u32, u16); 22] = [
    (0x02C7, 0xCF20),
    (0x02D8, 0xC620),
    (0x02D9, 0xC720),
    (0x02DA, 0xCA20),
    (0x02DB, 0xCE20),
    (0x02DD, 0xCD20),
    (0x2014, 0xD0),
    (0x2018, 0xA9),
    (0x2019, 0xB9),
    (0x201C, 0xAA),
    (0x201D, 0xBA),
    (0x2022, 0xD4),
    (0x20AC, 0xA4), // ETSI EN 300 468 extension: euro sign at A4
    (0x2126, 0xE0),
    (0x215B, 0xDC),
    (0x215C, 0xDD),
    (0x215D, 0xDE),
    (0x2190, 0xAC),
    (0x2191, 0xAD),
    (0x2192, 0xAE),
    (0x2193, 0xAF),
    (0x266A, 0xD5),
];

fn lookup_iso6937(cp: u32) -> u16 {
    if (cp as usize) < ISO6937_CODEPOINTS.len() {
        return ISO6937_CODEPOINTS[cp as usize];
    }
    if let Ok(idx) = ISO6937_EXTENDED_CODEPOINTS.binary_search_by_key(&cp, |&(k, _)| k) {
        return ISO6937_EXTENDED_CODEPOINTS[idx].1;
    }
    0
}

static ISO6937_REVERSE: Lazy<HashMap<u16, char>> = Lazy::new(|| {
    let mut map = HashMap::with_capacity(ISO6937_CODEPOINTS.len() + ISO6937_EXTENDED_CODEPOINTS.len());
    for (cp, &val) in ISO6937_CODEPOINTS.iter().enumerate() {
        if val != 0 || cp == 0 {
            if let Some(ch) = char::from_u32(cp as u32) {
                map.insert(val, ch);
            }
        }
    }
    for &(cp, val) in &ISO6937_EXTENDED_CODEPOINTS {
        if let Some(ch) = char::from_u32(cp) {
            map.insert(val, ch);
        }
    }
    map
});

/// Encode a UTF-8 string into ISO-6937-2 bytes.
///
/// If `subst` is `true`, unmappable characters are replaced with `'?'`;
/// if `false`, an [`Error::Encoding`] is returned.
pub fn iso6937_encode(input: &str, subst: bool) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(input.len());
    for ch in input.chars() {
        let cp = ch as u32;
        let val = lookup_iso6937(cp);
        if val == 0 && cp != 0 {
            if subst {
                out.push(b'?');
            } else {
                return Err(Error::Encoding(format!(
                    "character U+{:04X} cannot be encoded in ISO-6937-2",
                    cp
                )));
            }
        } else if val <= 0xFF {
            out.push(val as u8);
        } else {
            out.push((val >> 8) as u8);
            out.push((val & 0xFF) as u8);
        }
    }
    Ok(out)
}

/// Decode ISO-6937-2 bytes into a UTF-8 `String`.
pub fn iso6937_decode(bytes: &[u8]) -> Result<String> {
    let mut out = String::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        // Diacritic lead bytes in ISO-6937-2 are 0xC1..=0xCF
        if (0xC1..=0xCF).contains(&b) && i + 1 < bytes.len() {
            let key = ((b as u16) << 8) | (bytes[i + 1] as u16);
            if let Some(&ch) = ISO6937_REVERSE.get(&key) {
                out.push(ch);
                i += 2;
                continue;
            }
        }
        if let Some(&ch) = ISO6937_REVERSE.get(&(b as u16)) {
            out.push(ch);
        } else {
            out.push(char::REPLACEMENT_CHARACTER);
        }
        i += 1;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detect_boms_and_binary() {
        assert_eq!(
            detect_encoding(&[0xEF, 0xBB, 0xBF, b'a']),
            ("utf-8".into(), DetectReason::Signature)
        );
        assert_eq!(
            detect_encoding(&[0xFF, 0xFE, 0x00, 0x00, b'a', 0, 0, 0]),
            ("utf-32le".into(), DetectReason::Signature)
        );
        assert_eq!(
            detect_encoding(&[0x00, 0x00, 0xFE, 0xFF, 0, 0, 0, b'a']),
            ("utf-32be".into(), DetectReason::Signature)
        );
        assert_eq!(
            detect_encoding(&[0xFE, 0xFF, 0x00, b'a']),
            ("utf-16be".into(), DetectReason::Signature)
        );
        assert_eq!(
            detect_encoding(&[0xFF, 0xFE, b'a', 0x00]),
            ("utf-16le".into(), DetectReason::Signature)
        );
        assert_eq!(
            detect_encoding(&[0x1A, 0x45, 0xDF, 0xA3, 0x01]),
            ("binary".into(), DetectReason::Signature)
        );
        // Binary control-byte heuristic (> 1/8 control bytes)
        let mut bin = vec![b'a'; 100];
        for slot in bin.iter_mut().take(20) {
            *slot = 0x01;
        }
        assert_eq!(
            detect_encoding(&bin),
            ("binary".into(), DetectReason::BinaryHeuristic)
        );
        // Valid UTF-8
        assert_eq!(
            detect_encoding("こんにちは世界".as_bytes()),
            ("utf-8".into(), DetectReason::ValidUtf8)
        );
    }

    #[test]
    fn iso6937_roundtrip() {
        let sample = "Hello café naïve € — ♪ ←↑→↓ Žščř";
        let enc = iso6937_encode(sample, false).unwrap();
        let dec = iso6937_decode(&enc).unwrap();
        assert_eq!(dec, sample);

        // Euro sign at 0xA4 (ETSI EN 300 468)
        assert_eq!(iso6937_encode("€", false).unwrap(), vec![0xA4]);
        // Unmappable CJK char fails without subst, becomes '?' with subst
        assert!(iso6937_encode("漢", false).is_err());
        assert_eq!(iso6937_encode("漢", true).unwrap(), b"?");
    }

    #[test]
    fn encode_decode_utf32_and_shift_jis() {
        let s = "テスト123";
        let sjis = encode_string(s, "shift_jis").unwrap();
        assert_eq!(decode_bytes(&sjis, "shift_jis").unwrap(), s);

        let u32be = encode_string(s, "utf-32be").unwrap();
        assert_eq!(decode_bytes(&u32be, "utf-32be").unwrap(), s);
    }
}
