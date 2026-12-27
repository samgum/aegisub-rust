//! Pure-Rust GNU gettext `.po` file parser.
//!
//! Supports `msgctxt`, `msgid`, `msgid_plural`, `msgstr`, `msgstr[N]`,
//! multi-line concatenated string literals, C escape sequences (including octal
//! and hexadecimal escapes), fuzzy flag detection, obsolete `#~` entry
//! skipping, and PO header parsing (`Plural-Forms`, `Language`, `Content-Type`).

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Errors produced while parsing a GNU gettext `.po` file.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum PoError {
    /// Unexpected token or malformed PO syntax on a specific 1-based line.
    #[error("PO syntax error at line {line}: {message}")]
    Syntax { line: usize, message: String },

    /// Invalid C escape sequence inside a quoted string literal.
    #[error("invalid escape sequence at line {line}: {message}")]
    InvalidEscape { line: usize, message: String },

    /// Non-numeric or malformed plural index in `msgstr[N]`.
    #[error("invalid plural index '{raw}' at line {line}")]
    InvalidPluralIndex { line: usize, raw: String },
}

/// Options controlling `.po` parsing behavior.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ParseOptions {
    /// When `false` (the default), entries tagged with `#, fuzzy` are skipped,
    /// matching `msgfmt` runtime catalog behavior. The PO header (`msgid ""`)
    /// is always parsed regardless of this flag.
    pub include_fuzzy: bool,
}

/// Parsed metadata from the PO header entry (`msgid ""`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct PoHeaders {
    /// Value of the `Language` header (e.g. `"zh_CN"`, `"ru"`, `"ar"`).
    pub language: Option<String>,
    /// Value of the `Content-Type` header (e.g. `"text/plain; charset=UTF-8"`).
    pub content_type: Option<String>,
    /// Extracted charset from `Content-Type` (e.g. `"UTF-8"`).
    pub charset: Option<String>,
    /// Raw value of the `Plural-Forms` header.
    pub plural_forms: Option<String>,
    /// Parsed `nplurals` count from `Plural-Forms`.
    pub nplurals: Option<usize>,
    /// Parsed `plural` C expression from `Plural-Forms`.
    pub plural_expr: Option<String>,
    /// All header fields as key -> value pairs.
    pub raw: HashMap<String, String>,
}

impl PoHeaders {
    /// Parse key-value header lines from the PO header `msgstr`.
    pub fn parse(header_text: &str) -> Self {
        let mut headers = Self::default();

        for line in header_text.lines() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            let Some((raw_key, raw_val)) = line.split_once(':') else {
                continue;
            };
            let key = raw_key.trim();
            let val = raw_val.trim();
            if key.is_empty() {
                continue;
            }

            headers.raw.insert(key.to_string(), val.to_string());

            if key.eq_ignore_ascii_case("language") {
                if !val.is_empty() {
                    headers.language = Some(val.to_string());
                }
            } else if key.eq_ignore_ascii_case("content-type") {
                if !val.is_empty() {
                    headers.content_type = Some(val.to_string());
                    headers.charset = extract_charset(val);
                }
            } else if key.eq_ignore_ascii_case("plural-forms") {
                if !val.is_empty() {
                    headers.plural_forms = Some(val.to_string());
                    let (nplurals, plural_expr) = parse_plural_forms_header(val);
                    headers.nplurals = nplurals;
                    headers.plural_expr = plural_expr;
                }
            }
        }

        headers
    }

    /// Look up a raw header field case-insensitively.
    pub fn get(&self, key: &str) -> Option<&str> {
        if let Some(v) = self.raw.get(key) {
            return Some(v.as_str());
        }
        self.raw
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(key))
            .map(|(_, v)| v.as_str())
    }
}

/// A single parsed translation entry from a `.po` file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PoEntry {
    /// Optional message context (`msgctxt`).
    pub msgctxt: Option<String>,
    /// Source message identifier (`msgid`).
    pub msgid: String,
    /// Optional plural source message identifier (`msgid_plural`).
    pub msgid_plural: Option<String>,
    /// Translated string(s): 1 element for singular (`msgstr`), or N elements
    /// indexed by plural form (`msgstr[0]`, `msgstr[1]`, ...).
    pub msgstr: Vec<String>,
    /// Whether the entry was marked `#, fuzzy`.
    pub fuzzy: bool,
    /// All flags parsed from `#, ...` comment lines for this entry.
    pub flags: Vec<String>,
}

/// Complete parsed representation of a `.po` file.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct PoFile {
    /// Parsed header metadata from the `msgid ""` entry.
    pub headers: PoHeaders,
    /// Non-header translation entries.
    pub entries: Vec<PoEntry>,
}

/// Parse a `.po` file using default options (skipping `fuzzy` entries).
pub fn parse_po(input: &str) -> Result<PoFile, PoError> {
    parse_po_with_options(input, ParseOptions::default())
}

/// Parse a `.po` file with custom [`ParseOptions`].
pub fn parse_po_with_options(input: &str, options: ParseOptions) -> Result<PoFile, PoError> {
    // Strip optional UTF-8 BOM.
    let input = input.strip_prefix('\u{FEFF}').unwrap_or(input);

    let mut po_file = PoFile::default();
    let mut builder = EntryBuilder::default();
    let mut active_field = ActiveField::None;

    for (idx, raw_line) in input.lines().enumerate() {
        let line_num = idx + 1;
        let line = raw_line.trim();

        // Blank line terminates any pending entry and clears stray flags.
        if line.is_empty() {
            builder.flush(&mut po_file, options);
            active_field = ActiveField::None;
            continue;
        }

        // Comment lines (`# `, `#.`, `#:`, `#,`, `#|`, `#~`).
        if let Some(rest) = line.strip_prefix('#') {
            if builder.has_msgstr {
                builder.flush(&mut po_file, options);
                active_field = ActiveField::None;
            }
            if let Some(flags_str) = rest.strip_prefix(',') {
                for flag in flags_str.split(',') {
                    let flag = flag.trim();
                    if !flag.is_empty() {
                        if flag == "fuzzy" {
                            builder.fuzzy = true;
                        }
                        builder.flags.push(flag.to_string());
                    }
                }
            } else if rest.starts_with('~') && !builder.has_content() {
                // Obsolete `#~` entries may be preceded by `#, fuzzy`; clear
                // flags so they cannot leak onto a subsequent real entry.
                builder.fuzzy = false;
                builder.flags.clear();
            }
            continue;
        }

        // Continuation string literal (`"..."`).
        if line.starts_with('"') {
            let chunk = parse_quoted_string(line, line_num)?;
            match active_field {
                ActiveField::MsgCtxt => {
                    builder
                        .msgctxt
                        .get_or_insert_with(String::new)
                        .push_str(&chunk);
                }
                ActiveField::MsgId => {
                    builder
                        .msgid
                        .get_or_insert_with(String::new)
                        .push_str(&chunk);
                }
                ActiveField::MsgIdPlural => {
                    builder
                        .msgid_plural
                        .get_or_insert_with(String::new)
                        .push_str(&chunk);
                }
                ActiveField::MsgStr => {
                    if builder.msgstr.is_empty() {
                        builder.msgstr.push(chunk);
                    } else {
                        builder.msgstr[0].push_str(&chunk);
                    }
                }
                ActiveField::MsgStrPlural(n) => {
                    if builder.msgstr.len() <= n {
                        builder.msgstr.resize_with(n + 1, String::new);
                    }
                    builder.msgstr[n].push_str(&chunk);
                }
                ActiveField::None => {
                    return Err(PoError::Syntax {
                        line: line_num,
                        message: "unexpected string literal without preceding keyword".to_string(),
                    });
                }
            }
            continue;
        }

        // Keyword directives.
        if let Some(rest) = strip_keyword(line, "msgctxt") {
            if builder.has_content() {
                builder.flush(&mut po_file, options);
            }
            let val = parse_optional_quoted_string(rest, line_num)?;
            builder.msgctxt = Some(val);
            active_field = ActiveField::MsgCtxt;
            continue;
        }

        if let Some(rest) = strip_keyword(line, "msgid_plural") {
            let val = parse_optional_quoted_string(rest, line_num)?;
            builder.msgid_plural = Some(val);
            active_field = ActiveField::MsgIdPlural;
            continue;
        }

        if let Some(rest) = strip_keyword(line, "msgid") {
            if builder.msgid.is_some() {
                builder.flush(&mut po_file, options);
            }
            let val = parse_optional_quoted_string(rest, line_num)?;
            builder.msgid = Some(val);
            active_field = ActiveField::MsgId;
            continue;
        }

        if let Some(rest) = line.strip_prefix("msgstr[") {
            let Some((idx_str, after_bracket)) = rest.split_once(']') else {
                return Err(PoError::Syntax {
                    line: line_num,
                    message: "missing closing ']' in msgstr[N]".to_string(),
                });
            };
            let plural_idx: usize =
                idx_str
                    .trim()
                    .parse()
                    .map_err(|_| PoError::InvalidPluralIndex {
                        line: line_num,
                        raw: idx_str.to_string(),
                    })?;
            let val = parse_optional_quoted_string(after_bracket, line_num)?;
            if builder.msgstr.len() <= plural_idx {
                builder.msgstr.resize_with(plural_idx + 1, String::new);
            }
            builder.msgstr[plural_idx] = val;
            builder.has_msgstr = true;
            active_field = ActiveField::MsgStrPlural(plural_idx);
            continue;
        }

        if let Some(rest) = strip_keyword(line, "msgstr") {
            let val = parse_optional_quoted_string(rest, line_num)?;
            if builder.msgstr.is_empty() {
                builder.msgstr.push(val);
            } else {
                builder.msgstr[0] = val;
            }
            builder.has_msgstr = true;
            active_field = ActiveField::MsgStr;
            continue;
        }

        return Err(PoError::Syntax {
            line: line_num,
            message: format!("unrecognized directive: '{line}'"),
        });
    }

    // Flush trailing entry at EOF.
    builder.flush(&mut po_file, options);

    Ok(po_file)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ActiveField {
    None,
    MsgCtxt,
    MsgId,
    MsgIdPlural,
    MsgStr,
    MsgStrPlural(usize),
}

#[derive(Default)]
struct EntryBuilder {
    msgctxt: Option<String>,
    msgid: Option<String>,
    msgid_plural: Option<String>,
    msgstr: Vec<String>,
    has_msgstr: bool,
    fuzzy: bool,
    flags: Vec<String>,
}

impl EntryBuilder {
    fn has_content(&self) -> bool {
        self.msgid.is_some() || self.msgctxt.is_some() || self.has_msgstr
    }

    fn flush(&mut self, out: &mut PoFile, options: ParseOptions) {
        let msgctxt = self.msgctxt.take();
        let msgid = self.msgid.take();
        let msgid_plural = self.msgid_plural.take();
        let msgstr = std::mem::take(&mut self.msgstr);
        let fuzzy = self.fuzzy;
        let flags = std::mem::take(&mut self.flags);
        self.has_msgstr = false;
        self.fuzzy = false;

        let Some(msgid) = msgid else {
            return;
        };

        // Header entry: `msgid ""` with no `msgctxt`. Always parsed even if fuzzy.
        if msgid.is_empty() && msgctxt.is_none() {
            if let Some(header_str) = msgstr.first() {
                out.headers = PoHeaders::parse(header_str);
            }
            return;
        }

        if fuzzy && !options.include_fuzzy {
            return;
        }

        out.entries.push(PoEntry {
            msgctxt,
            msgid,
            msgid_plural,
            msgstr,
            fuzzy,
            flags,
        });
    }
}

/// Match a PO keyword followed by end-of-line, whitespace, or a quote character.
fn strip_keyword<'a>(line: &'a str, kw: &str) -> Option<&'a str> {
    let rest = line.strip_prefix(kw)?;
    match rest.chars().next() {
        None => Some(rest),
        Some(c) if c.is_whitespace() || c == '"' => Some(rest),
        _ => None,
    }
}

/// Parse an optional quoted string on a keyword line; if the remainder of the
/// line is blank, the string literal begins on the following continuation line
/// (as allowed by GNU gettext, e.g. `msgstr \n"..."`).
fn parse_optional_quoted_string(input: &str, line_num: usize) -> Result<String, PoError> {
    if input.trim().is_empty() {
        Ok(String::new())
    } else {
        parse_quoted_string(input, line_num)
    }
}

/// Parse and unescape a single C-style double-quoted string literal.
fn parse_quoted_string(input: &str, line_num: usize) -> Result<String, PoError> {
    let trimmed = input.trim();
    let Some(after_open) = trimmed.strip_prefix('"') else {
        return Err(PoError::Syntax {
            line: line_num,
            message: format!("expected quoted string literal, found '{trimmed}'"),
        });
    };

    let mut bytes = Vec::with_capacity(after_open.len());
    let mut chars = after_open.chars().peekable();
    let mut closed = false;
    let mut utf8_buf = [0u8; 4];

    while let Some(c) = chars.next() {
        match c {
            '"' => {
                closed = true;
                break;
            }
            '\\' => match chars.next() {
                Some('n') => bytes.push(b'\n'),
                Some('r') => bytes.push(b'\r'),
                Some('t') => bytes.push(b'\t'),
                Some('"') => bytes.push(b'"'),
                Some('\\') => bytes.push(b'\\'),
                Some('\'') => bytes.push(b'\''),
                Some('a') => bytes.push(0x07),
                Some('b') => bytes.push(0x08),
                Some('f') => bytes.push(0x0C),
                Some('v') => bytes.push(0x0B),
                Some('?') => bytes.push(b'?'),
                Some('x') | Some('X') => {
                    let mut val: u8 = 0;
                    let mut digits = 0;
                    while digits < 2 {
                        match chars.peek().and_then(|ch| ch.to_digit(16)) {
                            Some(d) => {
                                chars.next();
                                val = val * 16 + (d as u8);
                                digits += 1;
                            }
                            None => break,
                        }
                    }
                    if digits == 0 {
                        return Err(PoError::InvalidEscape {
                            line: line_num,
                            message: "expected hexadecimal digit after '\\x'".to_string(),
                        });
                    }
                    bytes.push(val);
                }
                Some(d @ '0'..='7') => {
                    let mut val: u32 = (d as u32) - ('0' as u32);
                    for _ in 0..2 {
                        if let Some(&next_ch @ '0'..='7') = chars.peek() {
                            let next_val = val * 8 + ((next_ch as u32) - ('0' as u32));
                            if next_val <= 255 {
                                chars.next();
                                val = next_val;
                            } else {
                                break;
                            }
                        } else {
                            break;
                        }
                    }
                    bytes.push(val as u8);
                }
                Some(other) => {
                    return Err(PoError::InvalidEscape {
                        line: line_num,
                        message: format!("unknown escape sequence '\\{other}'"),
                    });
                }
                None => {
                    return Err(PoError::InvalidEscape {
                        line: line_num,
                        message: "trailing backslash before end of line".to_string(),
                    });
                }
            },
            other => {
                bytes.extend_from_slice(other.encode_utf8(&mut utf8_buf).as_bytes());
            }
        }
    }

    if !closed {
        return Err(PoError::Syntax {
            line: line_num,
            message: "unterminated quoted string literal".to_string(),
        });
    }

    // Ensure no trailing non-whitespace tokens follow the closing quote.
    for trailing in chars {
        if !trailing.is_whitespace() {
            return Err(PoError::Syntax {
                line: line_num,
                message: format!("unexpected trailing character '{trailing}' after string literal"),
            });
        }
    }

    Ok(String::from_utf8(bytes)
        .unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned()))
}

fn extract_charset(content_type: &str) -> Option<String> {
    for part in content_type.split(';') {
        let part = part.trim();
        if let Some((k, v)) = part.split_once('=') {
            if k.trim().eq_ignore_ascii_case("charset") {
                let cs = v.trim();
                if !cs.is_empty() {
                    return Some(cs.to_string());
                }
            }
        }
    }
    None
}

fn parse_plural_forms_header(value: &str) -> (Option<usize>, Option<String>) {
    let mut nplurals = None;
    let mut plural_expr = None;

    for part in value.split(';') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        if let Some((k, v)) = part.split_once('=') {
            let k = k.trim();
            let v = v.trim();
            if k.eq_ignore_ascii_case("nplurals") {
                if let Ok(n) = v.parse::<usize>() {
                    nplurals = Some(n);
                }
            } else if k.eq_ignore_ascii_case("plural") && !v.is_empty() {
                plural_expr = Some(v.to_string());
            }
        }
    }

    (nplurals, plural_expr)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_header_and_basic_entries() {
        let po = r#"
# Translator comment
msgid ""
msgstr ""
"Language: zh_CN\n"
"Content-Type: text/plain; charset=UTF-8\n"
"Plural-Forms: nplurals=1; plural=0;\n"

#: src/aegisublocale.cpp:113
msgid "Language"
msgstr "语言"

msgctxt "dialog title"
msgid "Open Audio File"
msgstr "打开音频文件"
"#;
        let parsed = parse_po(po).expect("valid PO");
        assert_eq!(parsed.headers.language.as_deref(), Some("zh_CN"));
        assert_eq!(
            parsed.headers.content_type.as_deref(),
            Some("text/plain; charset=UTF-8")
        );
        assert_eq!(parsed.headers.charset.as_deref(), Some("UTF-8"));
        assert_eq!(parsed.headers.nplurals, Some(1));
        assert_eq!(parsed.headers.plural_expr.as_deref(), Some("0"));
        assert_eq!(parsed.entries.len(), 2);

        assert_eq!(parsed.entries[0].msgctxt, None);
        assert_eq!(parsed.entries[0].msgid, "Language");
        assert_eq!(parsed.entries[0].msgstr, vec!["语言"]);

        assert_eq!(parsed.entries[1].msgctxt.as_deref(), Some("dialog title"));
        assert_eq!(parsed.entries[1].msgid, "Open Audio File");
        assert_eq!(parsed.entries[1].msgstr, vec!["打开音频文件"]);
    }

    #[test]
    fn parses_multiline_and_plural_entries() {
        let po = r#"
msgid ""
msgstr ""
"Plural-Forms: nplurals=3; plural=(n%10==1 && n%100!=11 ? 0 : "
"n%10>=2 && n%10<=4 && (n%100<12 || n%100>14) ? 1 : 2);\n"

msgid ""
"Line one\n"
"Line two"
msgid_plural ""
"%u lines one\n"
"%u lines two"
msgstr[0] "Строка 1"
msgstr[1] "Строки 2"
msgstr[2] "Строк 5"
"#;
        let parsed = parse_po(po).expect("valid multiline plural PO");
        assert_eq!(parsed.headers.nplurals, Some(3));
        assert!(parsed
            .headers
            .plural_expr
            .as_deref()
            .unwrap()
            .contains("n%100>14"));
        assert_eq!(parsed.entries.len(), 1);
        let e = &parsed.entries[0];
        assert_eq!(e.msgid, "Line one\nLine two");
        assert_eq!(
            e.msgid_plural.as_deref(),
            Some("%u lines one\n%u lines two")
        );
        assert_eq!(e.msgstr, vec!["Строка 1", "Строки 2", "Строк 5"]);
    }

    #[test]
    fn handles_c_escapes_octal_and_hex() {
        let po = r#"
msgid "tab\tnewline\ncr\rquote\"backslash\\"
msgstr "oct:\101\303\251 hex:\x42\xc3\xa9"
"#;
        let parsed = parse_po(po).expect("valid escapes");
        assert_eq!(parsed.entries.len(), 1);
        assert_eq!(
            parsed.entries[0].msgid,
            "tab\tnewline\ncr\rquote\"backslash\\"
        );
        assert_eq!(parsed.entries[0].msgstr[0], "oct:Aé hex:Bé");
    }

    #[test]
    fn skips_fuzzy_entries_by_default_and_includes_when_requested() {
        let po = r#"
#, fuzzy
msgid ""
msgstr ""
"Language: ja\n"

#, fuzzy, c-format
msgid "Please choose a language:"
msgstr "フォルダを選択してください :"

msgid "Audio Volume"
msgstr "音量"

#~ msgid "Obsolete"
#~ msgstr "Old"
"#;
        let default_parsed = parse_po(po).expect("parse default");
        // Header is always parsed even if marked fuzzy.
        assert_eq!(default_parsed.headers.language.as_deref(), Some("ja"));
        // Fuzzy entry skipped, obsolete skipped.
        assert_eq!(default_parsed.entries.len(), 1);
        assert_eq!(default_parsed.entries[0].msgid, "Audio Volume");

        let with_fuzzy =
            parse_po_with_options(po, ParseOptions { include_fuzzy: true }).expect("parse fuzzy");
        assert_eq!(with_fuzzy.entries.len(), 2);
        assert!(with_fuzzy.entries[0].fuzzy);
        assert_eq!(with_fuzzy.entries[0].flags, vec!["fuzzy", "c-format"]);
        assert!(!with_fuzzy.entries[1].fuzzy);
    }

    #[test]
    fn handles_keyword_followed_by_next_line_string() {
        // Real pattern observed in upstream `it.po`: `msgstr` alone on a line
        // followed by the quoted string on the next line.
        let po = "msgid \"Close Keyframes\"\nmsgstr \n\"Chiudi Keyframe\"\n";
        let parsed = parse_po(po).expect("valid next-line msgstr");
        assert_eq!(parsed.entries.len(), 1);
        assert_eq!(parsed.entries[0].msgid, "Close Keyframes");
        assert_eq!(parsed.entries[0].msgstr, vec!["Chiudi Keyframe"]);
    }

    #[test]
    fn rejects_invalid_syntax_and_escapes() {
        assert!(parse_po("msgid \"unterminated").is_err());
        assert!(parse_po("msgid \"bad \\z escape\"").is_err());
        assert!(parse_po("msgstr[abc] \"bad index\"").is_err());
        assert!(parse_po("\"orphan string\"").is_err());
    }
}
