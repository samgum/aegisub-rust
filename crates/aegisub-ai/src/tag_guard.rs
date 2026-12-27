//! Placeholder guard that protects ASS override blocks `{...}` and line breaks
//! (`\N`, `\n`, `\h`) across LLM translation and proofreading calls using `⟦0⟧`, `⟦1⟧`, ...

use serde::{Deserialize, Serialize};

/// Opening placeholder delimiter (`⟦`, U+27E6).
pub const PLACEHOLDER_OPEN: char = '\u{27E6}';
/// Closing placeholder delimiter (`⟧`, U+27E7).
pub const PLACEHOLDER_CLOSE: char = '\u{27E7}';

/// Protected representation of an ASS dialogue line with reversible tag placeholders.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TagPlaceholderGuard {
    /// Text sent to the LLM with `{...}` and `\N`/`\n`/`\h` replaced by `⟦0⟧`, `⟦1⟧`, ...
    pub masked: String,
    /// Original tokens captured in placeholder index order.
    pub tokens: Vec<String>,
    /// Consecutive leading `{...}` override/comment blocks prior to the first plain text.
    pub leading_tags: String,
    /// Plain text with all `{...}` blocks stripped and outer whitespace trimmed.
    pub stripped_plain: String,
}

/// Strip all `{...}` ASS override/comment blocks from `raw` and trim whitespace.
pub fn strip_ass_tags(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let bytes = raw.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'{' {
            if let Some(rel_close) = raw[i + 1..].find('}') {
                i = i + 1 + rel_close + 1;
                continue;
            }
        }
        if let Some(ch) = raw[i..].chars().next() {
            out.push(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
    }
    out.trim().to_string()
}

impl TagPlaceholderGuard {
    /// Format placeholder token `⟦idx⟧`.
    pub fn placeholder(idx: usize) -> String {
        format!("{PLACEHOLDER_OPEN}{idx}{PLACEHOLDER_CLOSE}")
    }

    /// Protect an ASS dialogue line.
    ///
    /// When `preserve_tags` is `true`, every `{...}` override/comment block and every
    /// `\N`, `\n`, `\h` escape is replaced with `⟦0⟧`, `⟦1⟧`, ... and any consecutive
    /// leading `{...}` blocks are also saved in `leading_tags` for fallback recovery.
    /// When `preserve_tags` is `false`, `masked` contains the stripped plain text.
    pub fn protect(raw: &str, preserve_tags: bool) -> Self {
        let mut leading_tags = String::new();
        let mut stripped_plain = String::with_capacity(raw.len());
        let bytes = raw.as_bytes();

        // First pass: extract leading_tags (before first plain segment) and stripped_plain.
        {
            let mut i = 0usize;
            let mut seen_plain = false;
            while i < bytes.len() {
                if bytes[i] == b'{' {
                    if let Some(rel_close) = raw[i + 1..].find('}') {
                        let close = i + 1 + rel_close;
                        if !seen_plain && preserve_tags {
                            leading_tags.push_str(&raw[i..=close]);
                        }
                        i = close + 1;
                        continue;
                    }
                }
                seen_plain = true;
                if let Some(ch) = raw[i..].chars().next() {
                    stripped_plain.push(ch);
                    i += ch.len_utf8();
                } else {
                    break;
                }
            }
        }
        let stripped_plain = stripped_plain.trim().to_string();

        if !preserve_tags {
            return Self {
                masked: stripped_plain.clone(),
                tokens: Vec::new(),
                leading_tags: String::new(),
                stripped_plain,
            };
        }

        // Second pass: replace `{...}` and `\N`/`\n`/`\h` with `⟦0⟧`, `⟦1⟧`, ...
        let mut masked = String::with_capacity(raw.len() + 16);
        let mut tokens = Vec::new();
        let mut i = 0usize;
        while i < bytes.len() {
            if bytes[i] == b'{' {
                if let Some(rel_close) = raw[i + 1..].find('}') {
                    let close = i + 1 + rel_close;
                    let idx = tokens.len();
                    tokens.push(raw[i..=close].to_string());
                    masked.push_str(&Self::placeholder(idx));
                    i = close + 1;
                    continue;
                }
            }
            if bytes[i] == b'\\'
                && i + 1 < bytes.len()
                && matches!(bytes[i + 1], b'N' | b'n' | b'h')
            {
                let idx = tokens.len();
                tokens.push(raw[i..i + 2].to_string());
                masked.push_str(&Self::placeholder(idx));
                i += 2;
                continue;
            }
            if let Some(ch) = raw[i..].chars().next() {
                masked.push(ch);
                i += ch.len_utf8();
            } else {
                break;
            }
        }

        Self {
            masked: masked.trim().to_string(),
            tokens,
            leading_tags,
            stripped_plain,
        }
    }

    /// Restore protected placeholders in an LLM response, normalize raw newlines to `\N`,
    /// trim outer whitespace, and re-attach dropped `leading_tags` if the model stripped them.
    pub fn restore(&self, text: &str, preserve_tags: bool) -> String {
        let mut out = text.to_string();
        if preserve_tags {
            for (idx, tok) in self.tokens.iter().enumerate() {
                let ph = Self::placeholder(idx);
                out = out.replace(&ph, tok);
            }
        }
        out = out
            .replace("\r\n", "\\N")
            .replace('\r', "\\N")
            .replace('\n', "\\N");
        let mut out = out.trim().to_string();

        // If leading tags were dropped by a weak model, re-attach them safely at the start.
        if preserve_tags
            && !self.leading_tags.is_empty()
            && !out.starts_with(&self.leading_tags)
            && !out.contains('{')
        {
            out = format!("{}{}", self.leading_tags, out);
        }
        out
    }
}
