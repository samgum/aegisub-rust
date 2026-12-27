//! Grapheme-cluster-aware character counting and line length calculation.
//!
//! Faithful port of `libaegisub/common/character_count.cpp`.

use bitflags::bitflags;
use unicode_segmentation::UnicodeSegmentation;

use crate::dialogue_parser::{mark_drawings, tokenize_dialogue_body, DialogueTokenType};

bitflags! {
    /// Flags controlling which characters or ASS blocks are ignored when counting characters.
    #[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash)]
    pub struct IgnoreFlags: u32 {
        const NONE        = 0;
        const BLOCKS      = 1 << 0;
        const WHITESPACE  = 1 << 1;
        const PUNCTUATION = 1 << 2;
    }
}

/// Returns true if `c` belongs to Unicode General Category `Z` (`Zs`, `Zl`, `Zp`).
///
/// Matches ICU `U_GC_Z_MASK`.
#[inline]
pub fn is_unicode_separator(c: char) -> bool {
    matches!(
        c,
        '\u{0020}'
            | '\u{00A0}'
            | '\u{1680}'
            | '\u{2000}'..='\u{200A}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{202F}'
            | '\u{205F}'
            | '\u{3000}'
    )
}

/// Returns true if `c` belongs to Unicode General Category `P` (`Pc`, `Pd`, `Ps`, `Pe`, `Pi`, `Pf`, `Po`).
///
/// Covers ASCII punctuation (strictly Unicode `P`, excluding math/currency/modifier symbols)
/// as well as Latin-1, General Punctuation, CJK punctuation, and Fullwidth punctuation.
#[inline]
pub fn is_unicode_punctuation(c: char) -> bool {
    let cp = c as u32;
    if cp < 0x80 {
        return matches!(
            c,
            '!' | '"'
                | '#'
                | '%'
                | '&'
                | '\''
                | '('
                | ')'
                | '*'
                | ','
                | '-'
                | '.'
                | '/'
                | ':'
                | ';'
                | '?'
                | '@'
                | '['
                | '\\'
                | ']'
                | '_'
                | '{'
                | '}'
        );
    }
    matches!(
        cp,
        0x00A1
            | 0x00A7
            | 0x00AB
            | 0x00B6..=0x00B7
            | 0x00BB
            | 0x00BF
            | 0x037E
            | 0x0387
            | 0x055A..=0x055F
            | 0x0589..=0x058A
            | 0x05BE
            | 0x05C0
            | 0x05C3
            | 0x05C6
            | 0x05F3..=0x05F4
            | 0x0609..=0x060A
            | 0x060C..=0x060D
            | 0x061B
            | 0x061D..=0x061F
            | 0x066A..=0x066D
            | 0x06D4
            | 0x0964..=0x0965
            | 0x2010..=0x2027
            | 0x2030..=0x2043
            | 0x2045..=0x2051
            | 0x2053..=0x205E
            | 0x2E00..=0x2E5D
            | 0x3001..=0x3003
            | 0x3008..=0x3011
            | 0x3014..=0x301F
            | 0x3030
            | 0x303D
            | 0x30A0
            | 0x30FB
            | 0xFE10..=0xFE19
            | 0xFE30..=0xFE52
            | 0xFE54..=0xFE61
            | 0xFE63
            | 0xFE68
            | 0xFE6A..=0xFE6B
            | 0xFF01..=0xFF03
            | 0xFF05..=0xFF0A
            | 0xFF0C..=0xFF0F
            | 0xFF1A..=0xFF1B
            | 0xFF1F..=0xFF20
            | 0xFF3B..=0xFF3D
            | 0xFF3F
            | 0xFF5B
            | 0xFF5D
            | 0xFF5F..=0xFF65
    )
}

fn count_in_range(s: &str, ignore: IgnoreFlags) -> usize {
    if s.is_empty() {
        return 0;
    }

    let ignore_ws = ignore.contains(IgnoreFlags::WHITESPACE);
    let ignore_punct = ignore.contains(IgnoreFlags::PUNCTUATION);

    if !ignore_ws && !ignore_punct {
        return s.graphemes(true).count();
    }

    let mut count = 0usize;
    let mut prev: Option<char> = None;

    for g in s.graphemes(true) {
        let Some(c) = g.chars().next() else {
            continue;
        };
        let p = prev;
        prev = Some(c);

        if (ignore_ws && is_unicode_separator(c)) || (ignore_punct && is_unicode_punctuation(c)) {
            continue;
        }

        // If previous character was '\' and we're ignoring whitespace, check ASS \n, \N, \h
        if ignore_ws && p == Some('\\') && matches!(c, 'n' | 'N' | 'h') {
            if !ignore_punct {
                count = count.saturating_sub(1);
            }
            continue;
        }

        count += 1;
    }

    count
}

/// Count grapheme clusters in `s` respecting `ignore` flags.
pub fn character_count(mut s: &str, ignore: IgnoreFlags) -> usize {
    if !ignore.contains(IgnoreFlags::BLOCKS) {
        return count_in_range(s, ignore);
    }

    let mut characters = 0usize;
    while !s.is_empty() {
        let Some(pos) = s.find('{') else {
            break;
        };
        // If there is no trailing '}' after '{', the rest of the string counts as characters.
        let Some(rel_end) = s[pos..].find('}') else {
            break;
        };
        let end = pos + rel_end;
        if pos > 0 {
            characters += count_in_range(&s[..pos], ignore);
        }
        s = &s[end + 1..];
    }

    if !s.is_empty() {
        characters += count_in_range(s, ignore);
    }

    characters
}

/// Return the maximum line length (in grapheme clusters) across all `\N`/`\n`-separated lines
/// in an ASS dialogue body, ignoring override blocks and drawings.
pub fn max_line_length(text: &str, ignore: IgnoreFlags) -> usize {
    let mut tokens = tokenize_dialogue_body(text, false);
    mark_drawings(text, &mut tokens);

    let ignore_ws = ignore.contains(IgnoreFlags::WHITESPACE);
    let mut pos = 0usize;
    let mut max_len = 0usize;
    let mut cur_len = 0usize;

    for tok in tokens {
        match tok.token_type {
            DialogueTokenType::LineBreak => {
                if text.as_bytes().get(pos + 1) == Some(&b'h') {
                    if !ignore_ws {
                        cur_len += 1;
                    }
                } else {
                    max_len = max_len.max(cur_len);
                    cur_len = 0;
                }
            }
            DialogueTokenType::Text => {
                cur_len += count_in_range(&text[pos..pos + tok.length], ignore);
            }
            _ => {}
        }
        pos += tok.length;
    }

    max_len.max(cur_len)
}

/// Return the byte index of the `n`-th grapheme cluster in `s` (or `s.len()` if `n` >= count).
pub fn index_of_character(s: &str, n: usize) -> usize {
    if s.is_empty() || n == 0 {
        return 0;
    }
    s.grapheme_indices(true)
        .nth(n)
        .map(|(idx, _)| idx)
        .unwrap_or(s.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn basic_and_grapheme_counting() {
        assert_eq!(character_count("", IgnoreFlags::NONE), 0);
        assert_eq!(character_count("hello", IgnoreFlags::NONE), 5);
        // Combining acute accent e + \u{0301} is 1 grapheme cluster
        assert_eq!(character_count("e\u{0301}x", IgnoreFlags::NONE), 2);
        // Blocks ignored
        assert_eq!(
            character_count(r"{\i1}hello{\i0}", IgnoreFlags::BLOCKS),
            5
        );
        // Unclosed block counts as text
        assert_eq!(
            character_count(r"{\i1hello", IgnoreFlags::BLOCKS),
            9
        );
    }

    #[test]
    fn whitespace_and_punctuation_flags() {
        assert_eq!(
            character_count("a, b! \\N c", IgnoreFlags::WHITESPACE),
            5 // 'a', ',', 'b', '!', 'c' (note \N uncounted!)
        );
        assert_eq!(
            character_count("a, b! \\N c", IgnoreFlags::WHITESPACE | IgnoreFlags::PUNCTUATION),
            3 // 'a', 'b', 'c'
        );
    }

    #[test]
    fn max_line_length_and_index() {
        assert_eq!(
            max_line_length(r"{\b1}short\Nlonger line\Nend", IgnoreFlags::NONE),
            11
        );
        assert_eq!(
            max_line_length(r"a\hb", IgnoreFlags::NONE),
            3
        );
        assert_eq!(
            max_line_length(r"a\hb", IgnoreFlags::WHITESPACE),
            2
        );
        let s = "a\u{0301}bc";
        assert_eq!(index_of_character(s, 0), 0);
        assert_eq!(index_of_character(s, 1), 3); // 'a' (1) + U+0301 (2)
        assert_eq!(index_of_character(s, 2), 4);
        assert_eq!(index_of_character(s, 10), s.len());
    }
}
