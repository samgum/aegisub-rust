//! Unicode case-folding search (`ifind`), ASS tagless search mapping (`TaglessFindHelper`),
//! and Unicode whitespace detection.
//!
//! Faithful port of `libaegisub/common/util.cpp` (`ifind`, `tagless_find_helper`) and
//! `libaegisub/common/unicode.cpp` (`is_whitespace`).

/// Returns `true` if every character in `s` is Unicode whitespace (including empty string,
/// matching upstream `agi::unicode::is_whitespace`).
#[inline]
pub fn is_unicode_whitespace(s: &str) -> bool {
    s.chars().all(char::is_whitespace)
}

/// Full Unicode case folding of a single scalar value.
fn fold_char(c: char, out: &mut String) {
    match c {
        '\u{00DF}' | '\u{1E9E}' => out.push_str("ss"),     // ß, ẞ
        '\u{0130}' => out.push_str("i\u{0307}"),           // İ
        '\u{03C2}' => out.push('\u{03C3}'),                // ς -> σ
        '\u{00B5}' => out.push('\u{03BC}'),                // µ -> μ
        '\u{017F}' => out.push('s'),                       // ſ -> s
        '\u{FB00}' => out.push_str("ff"),
        '\u{FB01}' => out.push_str("fi"),
        '\u{FB02}' => out.push_str("fl"),
        '\u{FB03}' => out.push_str("ffi"),
        '\u{FB04}' => out.push_str("ffl"),
        '\u{FB05}' | '\u{FB06}' => out.push_str("st"),
        other => {
            for lc in other.to_lowercase() {
                out.push(lc);
            }
        }
    }
}

/// Fold `s` using Unicode case folding, returning `(folded, boundaries)` where each entry
/// `(folded_offset, src_offset)` marks an exact character boundary in `s`.
fn fold_case_with_boundaries(s: &str) -> (String, Vec<(usize, usize)>) {
    let mut folded = String::with_capacity(s.len());
    let mut boundaries = Vec::with_capacity(s.len() + 1);
    for (src_idx, ch) in s.char_indices() {
        boundaries.push((folded.len(), src_idx));
        fold_char(ch, &mut folded);
    }
    boundaries.push((folded.len(), s.len()));
    (folded, boundaries)
}

/// Fold a string using full Unicode case folding.
pub fn fold_case(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        fold_char(ch, &mut out);
    }
    out
}

/// Case-insensitive substring search using full Unicode case folding with exact source-boundary
/// verification.
///
/// Returns `Some((start_byte, end_byte))` in `haystack` (which may differ in byte length from
/// `needle`, e.g. matching `"ss"` against `"ß"`), or `None` if no boundary-aligned match exists.
pub fn ifind(haystack: &str, needle: &str) -> Option<(usize, usize)> {
    let (folded_hs, boundaries) = fold_case_with_boundaries(haystack);
    let folded_n = fold_case(needle);

    let mut pos = 0usize;
    while pos <= folded_hs.len() {
        let rel = folded_hs[pos..].find(&folded_n)?;
        let match_start = pos + rel;
        let match_end = match_start + folded_n.len();

        let src_start = boundaries
            .binary_search_by_key(&match_start, |&(f, _)| f)
            .ok()
            .map(|i| boundaries[i].1);
        let src_end = boundaries
            .binary_search_by_key(&match_end, |&(f, _)| f)
            .ok()
            .map(|i| boundaries[i].1);

        if let (Some(s), Some(e)) = (src_start, src_end) {
            return Some((s, e));
        }

        // Advance past match_start to the next UTF-8 character boundary in folded_hs
        if match_start >= folded_hs.len() {
            break;
        }
        let next_char_len = folded_hs[match_start..]
            .chars()
            .next()
            .map(char::len_utf8)
            .unwrap_or(1);
        pos = match_start + next_char_len;
    }

    None
}

/// Strips `{...}` ASS override blocks from a dialogue line for search, then maps match ranges
/// in the stripped string back to byte ranges in the original string.
///
/// Faithful port of `agi::util::tagless_find_helper`.
#[derive(Debug, Default, Clone)]
pub struct TaglessFindHelper {
    blocks: Vec<(usize, usize)>,
    start: usize,
}

impl TaglessFindHelper {
    /// Create a new `TaglessFindHelper`.
    pub fn new() -> Self {
        Self::default()
    }

    /// Strip ASS `{...}` override blocks starting at or after byte index `start` in `text`,
    /// returning the stripped suffix and recording block positions for [`Self::map_range`].
    pub fn strip_tags(&mut self, text: &str, start: usize) -> String {
        self.blocks.clear();
        let mut ovr_start: Option<usize> = None;
        for (i, b) in text.bytes().enumerate() {
            if b == b'{' && ovr_start.is_none() {
                ovr_start = Some(i);
            } else if b == b'}' {
                if let Some(s) = ovr_start.take() {
                    self.blocks.push((s, i + 1));
                }
            }
        }

        let start = start.min(text.len());
        let mut out = String::new();
        let mut last = start;
        for &(b_start, b_end) in &self.blocks {
            if b_end <= start {
                continue;
            }
            if b_start > last {
                out.push_str(&text[last..b_start]);
            }
            last = b_end;
        }
        if last < text.len() {
            out.push_str(&text[last..]);
        }

        self.start = start;
        out
    }

    /// Map a `(start, end)` byte range in the stripped string returned by [`Self::strip_tags`]
    /// back into byte offsets in the original unstripped string.
    pub fn map_range(&self, start: usize, end: usize) -> (usize, usize) {
        let mut s = start + self.start;
        let mut e = end + self.start;

        for &(b_start, b_end) in &self.blocks {
            if b_end <= self.start {
                continue;
            }
            if b_start <= s {
                let len = b_end - b_start.max(self.start);
                s += len;
                e += len;
                continue;
            }
            if b_start >= e {
                break;
            }
            e += b_end - b_start;
        }

        (s, e)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ifind_ascii_and_unicode_folding() {
        assert_eq!(ifind("Hello World", "world"), Some((6, 11)));
        assert_eq!(ifind("Hello World", "xyz"), None);
        // German sharp s <-> ss
        assert_eq!(ifind("Straße", "strasse"), Some((0, 7)));
        assert_eq!(ifind("STRASSE", "ß"), Some((4, 6)));
        // Partial match of single 's' inside 'ß' must NOT match 'ß'!
        assert_eq!(ifind("aßb", "s"), None);
        assert_eq!(ifind("aßs", "s"), Some((3, 4)));
        // Greek final sigma
        assert_eq!(ifind("ΟΔΥΣΣΕΥΣ", "οδυσσευς"), Some((0, "ΟΔΥΣΣΕΥΣ".len())));
    }

    #[test]
    fn tagless_find_helper_mapping() {
        let line = r"{\i1}hel{\b1}lo{\r} world";
        let mut helper = TaglessFindHelper::new();
        let stripped = helper.strip_tags(line, 0);
        assert_eq!(stripped, "hello world");

        let (m_start, m_end) = ifind(&stripped, "hello").unwrap();
        let (orig_s, orig_e) = helper.map_range(m_start, m_end);
        assert_eq!(&line[orig_s..orig_e], r"hel{\b1}lo");

        let (w_start, w_end) = ifind(&stripped, "world").unwrap();
        let (orig_ws, orig_we) = helper.map_range(w_start, w_end);
        assert_eq!(&line[orig_ws..orig_we], "world");
    }

    #[test]
    fn unicode_whitespace() {
        assert!(is_unicode_whitespace(""));
        assert!(is_unicode_whitespace(" \t\r\n\u{3000}\u{00A0}"));
        assert!(!is_unicode_whitespace(" a "));
    }
}
