//! Inline string encoding/decoding for SSA/ASS field storage.
//!
//! Faithful port of `libaegisub/ass/string_codec.cpp`.

/// Encode a string so it can be safely stored inside an SSA/ASS inline field.
///
/// Escapes control characters (`<= 0x1F`) as well as `#` (0x23), `,` (0x2C),
/// `:` (0x3A), and `|` (0x7C) using `#XX` uppercase hex sequences.
/// Multi-byte UTF-8 sequences are preserved untouched.
pub fn inline_string_encode(input: &str) -> String {
    let mut output = Vec::with_capacity(input.len());
    for &b in input.as_bytes() {
        if b <= 0x1F || b == b'#' || b == b',' || b == b':' || b == b'|' {
            output.push(b'#');
            output.push(hex_upper_byte(b >> 4));
            output.push(hex_upper_byte(b & 0x0F));
        } else {
            output.push(b);
        }
    }
    // SAFETY: input is valid UTF-8 and we only replace ASCII bytes (<= 0x7F) with ASCII `#XX`.
    String::from_utf8(output).expect("valid UTF-8 preserved")
}

/// Decode an inline-encoded SSA/ASS field string.
///
/// Decodes `#XX` hex sequences into raw bytes. Matches upstream `strtol(buff, nullptr, 16)`
/// semantics on malformed hex digits (partial or 0), and converts the resulting bytes to
/// UTF-8 lossily only if non-UTF-8 bytes were encoded.
pub fn inline_string_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut output = Vec::with_capacity(bytes.len());
    let mut i = 0usize;

    while i < bytes.len() {
        if bytes[i] != b'#' || i + 2 >= bytes.len() {
            output.push(bytes[i]);
            i += 1;
        } else {
            let val = parse_strtol_hex2(bytes[i + 1], bytes[i + 2]);
            output.push(val);
            i += 3;
        }
    }

    match String::from_utf8(output) {
        Ok(s) => s,
        Err(e) => String::from_utf8_lossy(e.as_bytes()).into_owned(),
    }
}

#[inline]
fn hex_upper_byte(nibble: u8) -> u8 {
    match nibble {
        0..=9 => b'0' + nibble,
        10..=15 => b'A' + (nibble - 10),
        _ => unreachable!(),
    }
}

#[inline]
fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Mimic C `strtol` base-16 on a 2-char NUL-terminated buffer.
fn parse_strtol_hex2(c1: u8, c2: u8) -> u8 {
    match (hex_val(c1), hex_val(c2)) {
        (Some(hi), Some(lo)) => (hi << 4) | lo,
        (Some(d), None) => d,
        (None, _) => {
            // If c1 is ASCII whitespace, strtol skips leading whitespace
            if c1.is_ascii_whitespace() {
                hex_val(c2).unwrap_or(0)
            } else {
                0
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encode_decode_special_chars() {
        let orig = "a#b,c:d|e\nf\rg\th\x01\x1F";
        let enc = inline_string_encode(orig);
        assert_eq!(enc, "a#23b#2Cc#3Ad#7Ce#0Af#0Dg#09h#01#1F");
        assert_eq!(inline_string_decode(&enc), orig);
    }

    #[test]
    fn encode_decode_utf8() {
        let orig = "日本語:テスト,字幕|Aegisub#1";
        let enc = inline_string_encode(orig);
        assert_eq!(enc, "日本語#3Aテスト#2C字幕#7CAegisub#231");
        assert_eq!(inline_string_decode(&enc), orig);
    }

    #[test]
    fn decode_trailing_hash() {
        assert_eq!(inline_string_decode("abc#"), "abc#");
        assert_eq!(inline_string_decode("abc#2"), "abc#2");
        assert_eq!(inline_string_decode("abc#20"), "abc ");
        assert_eq!(inline_string_decode("abc#2f"), "abc/");
    }
}
