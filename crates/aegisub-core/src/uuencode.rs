//! Nonstandard ASS UU-encoding and UU-decoding for `[Fonts]` and `[Graphics]` attachments.
//!
//! Faithful port of `libaegisub/ass/uuencode.cpp`.
//!
//! Each 3-byte chunk is split into four 6-bit pieces, then `33` is added to each piece.
//! Lines are wrapped after 80 characters when `insert_linebreaks` is true, and trailing
//! partial groups are zero-padded on the right.

/// Encode binary data using the ASS attachment UU-encoding scheme.
pub fn uu_encode(data: &[u8], insert_linebreaks: bool) -> String {
    let mut ret = String::with_capacity((data.len() * 4 + 2) / 3 + data.len() / 80 * 2);
    let mut written = 0usize;

    let mut pos = 0usize;
    while pos < data.len() {
        let mut src = [0u8; 3];
        let chunk_len = (data.len() - pos).min(3);
        src[..chunk_len].copy_from_slice(&data[pos..pos + chunk_len]);

        let dst = [
            src[0] >> 2,
            ((src[0] & 0x03) << 4) | ((src[1] & 0xF0) >> 4),
            ((src[1] & 0x0F) << 2) | ((src[2] & 0xC0) >> 6),
            src[2] & 0x3F,
        ];

        let out_count = (data.len() - pos + 1).min(4);
        for &val in &dst[..out_count] {
            ret.push((val + 33) as char);
            written += 1;
            if insert_linebreaks && written == 80 && pos + 3 < data.len() {
                written = 0;
                ret.push('\n');
            }
        }

        pos += 3;
    }

    ret
}

/// Decode ASS attachment UU-encoded bytes/string back into binary data.
pub fn uu_decode(input: &[u8]) -> Vec<u8> {
    let mut ret = Vec::with_capacity(input.len() * 3 / 4);
    let mut pos = 0usize;

    while pos + 1 < input.len() {
        let mut bytes = 0usize;
        let mut src = [0u8; 4];

        while bytes < 4 && pos < input.len() {
            let c = input[pos];
            pos += 1;
            if c != 0 && c != b'\n' && c != b'\r' {
                src[bytes] = c.wrapping_sub(33);
                bytes += 1;
            }
        }

        if bytes > 1 {
            ret.push((src[0] << 2) | (src[1] >> 4));
        }
        if bytes > 2 {
            ret.push(((src[1] & 0x0F) << 4) | (src[2] >> 2));
        }
        if bytes > 3 {
            ret.push(((src[2] & 0x03) << 6) | src[3]);
        }
    }

    ret
}

/// Convenience helper to decode a UTF-8/ASCII `&str`.
#[inline]
pub fn uu_decode_str(input: &str) -> Vec<u8> {
    uu_decode(input.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uu_roundtrip_various_lengths() {
        for len in 0..=200 {
            let data: Vec<u8> = (0..len).map(|i| ((i * 37 + 13) & 0xFF) as u8).collect();
            let enc = uu_encode(&data, true);
            let dec = uu_decode_str(&enc);
            assert_eq!(dec, data, "failed roundtrip with linebreaks for len={len}");

            let enc_nowrap = uu_encode(&data, false);
            assert!(!enc_nowrap.contains('\n'));
            assert_eq!(uu_decode_str(&enc_nowrap), data);
        }
    }

    #[test]
    fn uu_line_wrapping_at_80_cols() {
        // 60 bytes -> 80 chars, no trailing newline
        let data60 = vec![0xABu8; 60];
        let enc60 = uu_encode(&data60, true);
        assert_eq!(enc60.len(), 80);
        assert!(!enc60.contains('\n'));

        // 61 bytes -> 80 chars + '\n' + 2 chars
        let data61 = vec![0xABu8; 61];
        let enc61 = uu_encode(&data61, true);
        let lines: Vec<&str> = enc61.split('\n').collect();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].len(), 80);
        assert_eq!(uu_decode_str(&enc61), data61);
    }

    #[test]
    fn uu_decode_ignores_crlf() {
        let data = b"Hello, Aegisub attachment world!";
        let enc = uu_encode(data, false);
        let with_crlf = format!("{}\r\n{}", &enc[..8], &enc[8..]);
        assert_eq!(uu_decode_str(&with_crlf), data);
    }
}
