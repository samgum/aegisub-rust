//! ASS dialogue body lexer, drawing marker, word splitter, and syntax highlighter.
//!
//! Faithful port of `libaegisub/ass/dialogue_parser.cpp` and the 5-state lexer in
//! `libaegisub/common/parser.cpp`.

use serde::{Deserialize, Serialize};
use unicode_segmentation::UnicodeSegmentation;

/// Token types produced by the ASS dialogue lexer and post-processors.
///
/// Numeric discriminants match upstream `agi::ass::DialogueTokenType`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u32)]
pub enum DialogueTokenType {
    Text = 1000,
    Word = 1001,
    LineBreak = 1002,
    OvrBegin = 1003,
    OvrEnd = 1004,
    TagStart = 1005,
    TagName = 1006,
    OpenParen = 1007,
    CloseParen = 1008,
    ArgSep = 1009,
    Arg = 1010,
    Error = 1011,
    Comment = 1012,
    Whitespace = 1013,
    DrawingFull = 1014,
    DrawingCmd = 1015,
    DrawingX = 1016,
    DrawingY = 1017,
    DrawingEndpointX = 1018,
    DrawingEndpointY = 1019,
    KaraokeTemplate = 1020,
    KaraokeVariable = 1021,
}

/// Syntax highlighting styles produced by [`syntax_highlight`].
///
/// Numeric discriminants match upstream `agi::ass::SyntaxStyle`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u32)]
pub enum SyntaxStyle {
    Normal = 0,
    Comment = 1,
    DrawingCmd = 2,
    DrawingX = 3,
    DrawingY = 4,
    DrawingEndpointX = 5,
    DrawingEndpointY = 6,
    Override = 7,
    Punctuation = 8,
    Tag = 9,
    Error = 10,
    Parameter = 11,
    LineBreak = 12,
    KaraokeTemplate = 13,
    KaraokeVariable = 14,
    Spelling = 32,
}

/// A typed span (byte length) in a dialogue body.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DialogueToken {
    pub token_type: DialogueTokenType,
    pub length: usize,
}

/// A syntax-highlighted span (byte length) in a dialogue body.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyntaxToken {
    pub style: SyntaxStyle,
    pub length: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LexState {
    Initial,
    Ovr,
    Arg,
    TagStart,
    TagName,
}

#[inline]
fn is_lex_ws(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\r' | 0x0B | 0x0C)
}

/// Match `![^!]*!` starting at `bytes[pos]`. Returns total matched length or 0.
fn match_karaoke_template(bytes: &[u8], pos: usize) -> usize {
    if bytes.get(pos) != Some(&b'!') {
        return 0;
    }
    let mut i = pos + 1;
    while i < bytes.len() {
        if bytes[i] == b'!' {
            return i - pos + 1;
        }
        i += 1;
    }
    0
}

/// Match `\$[A-Za-z_]+` starting at `bytes[pos]`. Returns total matched length or 0.
fn match_karaoke_variable(bytes: &[u8], pos: usize) -> usize {
    if bytes.get(pos) != Some(&b'$') {
        return 0;
    }
    let mut i = pos + 1;
    while i < bytes.len() && (bytes[i].is_ascii_alphabetic() || bytes[i] == b'_') {
        i += 1;
    }
    if i > pos + 1 {
        i - pos
    } else {
        0
    }
}

/// Match `\s+` starting at `bytes[pos]`.
fn match_whitespace(bytes: &[u8], pos: usize) -> usize {
    let mut i = pos;
    while i < bytes.len() && is_lex_ws(bytes[i]) {
        i += 1;
    }
    i - pos
}

/// Length in bytes of the UTF-8 character starting at `bytes[pos]`.
#[inline]
fn utf8_char_len(bytes: &[u8], pos: usize) -> usize {
    let b = bytes[pos];
    if b < 0x80 {
        1
    } else if b & 0xE0 == 0xC0 {
        2.min(bytes.len() - pos)
    } else if b & 0xF0 == 0xE0 {
        3.min(bytes.len() - pos)
    } else if b & 0xF8 == 0xF0 {
        4.min(bytes.len() - pos)
    } else {
        1
    }
}

/// Tokenize the body of an ASS dialogue line using the 5-state Aegisub lexer.
///
/// Consecutive tokens of the same type are automatically merged.
pub fn tokenize_dialogue_body(text: &str, karaoke_templater: bool) -> Vec<DialogueToken> {
    let bytes = text.as_bytes();
    let mut tokens: Vec<DialogueToken> = Vec::new();
    let mut state = LexState::Initial;
    let mut paren_depth: i32 = 0;
    let mut pos = 0usize;

    let push_tok = |tokens: &mut Vec<DialogueToken>, token_type: DialogueTokenType, length: usize| {
        if length == 0 {
            return;
        }
        if let Some(last) = tokens.last_mut() {
            if last.token_type == token_type {
                last.length += length;
                return;
            }
        }
        tokens.push(DialogueToken { token_type, length });
    };

    while pos < bytes.len() {
        let b = bytes[pos];
        match state {
            LexState::Initial => {
                if b == b'\\' && pos + 1 < bytes.len() && matches!(bytes[pos + 1], b'n' | b'N' | b'h') {
                    push_tok(&mut tokens, DialogueTokenType::LineBreak, 2);
                    pos += 2;
                } else if b == b'{' {
                    push_tok(&mut tokens, DialogueTokenType::OvrBegin, 1);
                    paren_depth = 0;
                    state = LexState::Ovr;
                    pos += 1;
                } else if karaoke_templater {
                    let kt = match_karaoke_template(bytes, pos);
                    if kt > 0 {
                        push_tok(&mut tokens, DialogueTokenType::KaraokeTemplate, kt);
                        pos += kt;
                        continue;
                    }
                    let kv = match_karaoke_variable(bytes, pos);
                    if kv > 0 {
                        push_tok(&mut tokens, DialogueTokenType::KaraokeVariable, kv);
                        pos += kv;
                        continue;
                    }
                    let len = utf8_char_len(bytes, pos);
                    push_tok(&mut tokens, DialogueTokenType::Text, len);
                    pos += len;
                } else {
                    let len = utf8_char_len(bytes, pos);
                    push_tok(&mut tokens, DialogueTokenType::Text, len);
                    pos += len;
                }
            }
            LexState::Ovr => {
                if b == b'{' {
                    push_tok(&mut tokens, DialogueTokenType::Error, 1);
                    pos += 1;
                } else if b == b'}' {
                    push_tok(&mut tokens, DialogueTokenType::OvrEnd, 1);
                    state = LexState::Initial;
                    pos += 1;
                } else if b == b'\\' {
                    push_tok(&mut tokens, DialogueTokenType::TagStart, 1);
                    state = LexState::TagStart;
                    pos += 1;
                } else if is_lex_ws(b) {
                    let len = match_whitespace(bytes, pos);
                    push_tok(&mut tokens, DialogueTokenType::Whitespace, len);
                    pos += len;
                } else if karaoke_templater {
                    let kt = match_karaoke_template(bytes, pos);
                    if kt > 0 {
                        push_tok(&mut tokens, DialogueTokenType::KaraokeTemplate, kt);
                        pos += kt;
                        continue;
                    }
                    let kv = match_karaoke_variable(bytes, pos);
                    if kv > 0 {
                        push_tok(&mut tokens, DialogueTokenType::KaraokeVariable, kv);
                        pos += kv;
                        continue;
                    }
                    let len = utf8_char_len(bytes, pos);
                    push_tok(&mut tokens, DialogueTokenType::Comment, len);
                    pos += len;
                } else {
                    let len = utf8_char_len(bytes, pos);
                    push_tok(&mut tokens, DialogueTokenType::Comment, len);
                    pos += len;
                }
            }
            LexState::Arg => {
                if b == b'{' {
                    push_tok(&mut tokens, DialogueTokenType::Error, 1);
                    pos += 1;
                } else if b == b'}' {
                    push_tok(&mut tokens, DialogueTokenType::OvrEnd, 1);
                    state = LexState::Initial;
                    pos += 1;
                } else if b == b'(' {
                    push_tok(&mut tokens, DialogueTokenType::OpenParen, 1);
                    paren_depth += 1;
                    pos += 1;
                } else if b == b')' {
                    push_tok(&mut tokens, DialogueTokenType::CloseParen, 1);
                    paren_depth -= 1;
                    if paren_depth == 0 {
                        state = LexState::Ovr;
                    }
                    pos += 1;
                } else if b == b'\\' {
                    push_tok(&mut tokens, DialogueTokenType::TagStart, 1);
                    state = LexState::TagStart;
                    pos += 1;
                } else if b == b',' {
                    push_tok(&mut tokens, DialogueTokenType::ArgSep, 1);
                    pos += 1;
                } else if is_lex_ws(b) {
                    let len = match_whitespace(bytes, pos);
                    push_tok(&mut tokens, DialogueTokenType::Whitespace, len);
                    pos += len;
                } else if karaoke_templater {
                    let kt = match_karaoke_template(bytes, pos);
                    if kt > 0 {
                        push_tok(&mut tokens, DialogueTokenType::KaraokeTemplate, kt);
                        pos += kt;
                        continue;
                    }
                    let kv = match_karaoke_variable(bytes, pos);
                    if kv > 0 {
                        push_tok(&mut tokens, DialogueTokenType::KaraokeVariable, kv);
                        pos += kv;
                        continue;
                    }
                    let len = utf8_char_len(bytes, pos);
                    push_tok(&mut tokens, DialogueTokenType::Arg, len);
                    pos += len;
                } else {
                    let len = utf8_char_len(bytes, pos);
                    push_tok(&mut tokens, DialogueTokenType::Arg, len);
                    pos += len;
                }
            }
            LexState::TagStart => {
                if is_lex_ws(b) {
                    let len = match_whitespace(bytes, pos);
                    push_tok(&mut tokens, DialogueTokenType::Whitespace, len);
                    pos += len;
                } else if b == b'f' && bytes.get(pos + 1) == Some(&b'n') {
                    push_tok(&mut tokens, DialogueTokenType::TagName, 2);
                    state = LexState::Arg;
                    pos += 2;
                } else if b == b'r' {
                    push_tok(&mut tokens, DialogueTokenType::TagName, 1);
                    state = LexState::Arg;
                    pos += 1;
                } else if b == b'\\' {
                    push_tok(&mut tokens, DialogueTokenType::TagStart, 1);
                    pos += 1;
                } else if b == b'}' {
                    push_tok(&mut tokens, DialogueTokenType::OvrEnd, 1);
                    state = LexState::Initial;
                    pos += 1;
                } else if b.is_ascii_lowercase() || b.is_ascii_digit() {
                    push_tok(&mut tokens, DialogueTokenType::TagName, 1);
                    state = LexState::TagName;
                    pos += 1;
                } else if karaoke_templater {
                    let kt = match_karaoke_template(bytes, pos);
                    if kt > 0 {
                        push_tok(&mut tokens, DialogueTokenType::KaraokeTemplate, kt);
                        pos += kt;
                        continue;
                    }
                    let kv = match_karaoke_variable(bytes, pos);
                    if kv > 0 {
                        push_tok(&mut tokens, DialogueTokenType::KaraokeVariable, kv);
                        pos += kv;
                        continue;
                    }
                    let len = utf8_char_len(bytes, pos);
                    push_tok(&mut tokens, DialogueTokenType::Comment, len);
                    state = LexState::Ovr;
                    pos += len;
                } else {
                    let len = utf8_char_len(bytes, pos);
                    push_tok(&mut tokens, DialogueTokenType::Comment, len);
                    state = LexState::Ovr;
                    pos += len;
                }
            }
            LexState::TagName => {
                if b.is_ascii_lowercase() {
                    let mut end = pos + 1;
                    while end < bytes.len() && bytes[end].is_ascii_lowercase() {
                        end += 1;
                    }
                    push_tok(&mut tokens, DialogueTokenType::TagName, end - pos);
                    state = LexState::Arg;
                    pos = end;
                } else if b == b'(' {
                    push_tok(&mut tokens, DialogueTokenType::OpenParen, 1);
                    paren_depth += 1;
                    state = LexState::Arg;
                    pos += 1;
                } else if b == b')' {
                    push_tok(&mut tokens, DialogueTokenType::CloseParen, 1);
                    paren_depth -= 1;
                    if paren_depth == 0 {
                        state = LexState::Ovr;
                    }
                    pos += 1;
                } else if b == b'}' {
                    push_tok(&mut tokens, DialogueTokenType::OvrEnd, 1);
                    state = LexState::Initial;
                    pos += 1;
                } else if b == b'\\' {
                    push_tok(&mut tokens, DialogueTokenType::TagStart, 1);
                    state = LexState::TagStart;
                    pos += 1;
                } else if karaoke_templater {
                    let kt = match_karaoke_template(bytes, pos);
                    if kt > 0 {
                        push_tok(&mut tokens, DialogueTokenType::KaraokeTemplate, kt);
                        pos += kt;
                        continue;
                    }
                    let kv = match_karaoke_variable(bytes, pos);
                    if kv > 0 {
                        push_tok(&mut tokens, DialogueTokenType::KaraokeVariable, kv);
                        pos += kv;
                        continue;
                    }
                    let len = utf8_char_len(bytes, pos);
                    push_tok(&mut tokens, DialogueTokenType::Arg, len);
                    state = LexState::Arg;
                    pos += len;
                } else {
                    let len = utf8_char_len(bytes, pos);
                    push_tok(&mut tokens, DialogueTokenType::Arg, len);
                    state = LexState::Arg;
                    pos += len;
                }
            }
        }
    }

    tokens
}

/// Convert the body of `\p` drawings and `\clip`/`\iclip` vector clips into `DrawingFull` tokens,
/// and merge trailing unclosed override tokens into `Text`/`DrawingFull` (matching VSFilter).
pub fn mark_drawings(text: &str, tokens: &mut Vec<DialogueToken>) {
    if tokens.is_empty() {
        return;
    }

    let mut last_ovr_end = 0usize;
    for i in (1..=tokens.len()).rev() {
        if tokens[i - 1].token_type == DialogueTokenType::OvrEnd {
            last_ovr_end = i;
            break;
        }
    }

    let bytes = text.as_bytes();
    let mut pos = 0usize;
    let mut in_drawing = false;
    let mut i = 0usize;

    while i < last_ovr_end {
        let len = tokens[i].length;
        match tokens[i].token_type {
            DialogueTokenType::Text => {
                if in_drawing {
                    tokens[i].token_type = DialogueTokenType::DrawingFull;
                }
            }
            DialogueTokenType::TagName => {
                // Check for vector \clip / \iclip
                if i + 3 < tokens.len()
                    && (len == 4 || len == 5)
                    && text[pos..pos + len].ends_with("clip")
                    && tokens[i + 1].token_type == DialogueTokenType::OpenParen
                {
                    let mut drawing_start = 0usize;
                    let mut drawing_end = 0usize;

                    for j in (i + 2)..tokens.len() {
                        match tokens[j].token_type {
                            DialogueTokenType::ArgSep => {
                                if drawing_start != 0 {
                                    // More than two arguments -> rectangular clip
                                    break;
                                }
                                drawing_start = j + 1;
                            }
                            DialogueTokenType::CloseParen => {
                                drawing_end = j;
                                break;
                            }
                            DialogueTokenType::Whitespace | DialogueTokenType::Arg => {}
                            _ => break,
                        }
                    }

                    if drawing_end != 0 {
                        if drawing_start == 0 {
                            drawing_start = i + 2;
                        }
                        if drawing_end > drawing_start {
                            let tokenlen: usize = tokens[drawing_start..drawing_end]
                                .iter()
                                .map(|t| t.length)
                                .sum();
                            tokens[drawing_start].length = tokenlen;
                            tokens[drawing_start].token_type = DialogueTokenType::DrawingFull;
                            tokens.drain((drawing_start + 1)..drawing_end);
                            last_ovr_end -= drawing_end - drawing_start - 1;
                        }
                    }
                }

                // Check for \p drawing mode toggle
                if len == 1 && i + 1 < tokens.len() && bytes[pos] == b'p' {
                    in_drawing = false;
                    if i + 1 < last_ovr_end && tokens[i + 1].token_type == DialogueTokenType::Arg {
                        let arg_start = pos + len;
                        let arg_end = arg_start + tokens[i + 1].length;
                        for &c in &bytes[arg_start..arg_end] {
                            if (b'1'..=b'9').contains(&c) {
                                in_drawing = true;
                            } else if c != b'0' {
                                break;
                            }
                        }
                    }
                }
            }
            _ => {}
        }

        pos += len;
        i += 1;
    }

    // Merge unclosed override block tokens after last_ovr_end into Text / DrawingFull
    let mut k = last_ovr_end;
    while k < tokens.len() {
        match tokens[k].token_type {
            DialogueTokenType::KaraokeTemplate
            | DialogueTokenType::KaraokeVariable
            | DialogueTokenType::LineBreak => {
                k += 1;
            }
            _ => {
                tokens[k].token_type = if in_drawing {
                    DialogueTokenType::DrawingFull
                } else {
                    DialogueTokenType::Text
                };
                if k > 0 && tokens[k - 1].token_type == tokens[k].token_type {
                    tokens[k - 1].length += tokens[k].length;
                    tokens.remove(k);
                } else {
                    k += 1;
                }
            }
        }
    }
}

fn switch_to(
    tokens: &mut Vec<DialogueToken>,
    i: &mut usize,
    token_type: DialogueTokenType,
    len: usize,
) {
    let old = tokens[*i];
    tokens[*i].token_type = token_type;
    tokens[*i].length = len;
    if old.length != len {
        tokens.insert(
            *i + 1,
            DialogueToken {
                token_type: old.token_type,
                length: old.length - len,
            },
        );
        *i += 1;
    }
}

fn split_text_token(text: &str, tokens: &mut Vec<DialogueToken>, i: &mut usize, pos: usize) {
    let slice = &text[pos..pos + tokens[*i].length];
    let mut segments: Vec<(DialogueTokenType, usize)> = Vec::new();
    for seg in slice.split_word_bounds() {
        let is_word = seg.chars().any(|c| c.is_alphabetic());
        let ty = if is_word {
            DialogueTokenType::Word
        } else {
            DialogueTokenType::Text
        };
        segments.push((ty, seg.len()));
    }
    for (ty, len) in segments {
        switch_to(tokens, i, ty, len);
    }
}

fn split_drawing_token(text: &str, tokens: &mut Vec<DialogueToken>, i: &mut usize, pos: usize) {
    let bytes = text.as_bytes();
    let start_i = *i;

    // First, split into whitespace vs non-whitespace chunks
    let mut dpos = pos;
    let mut tlen = 0usize;
    let mut is_ws = bytes[pos] == b' ' || bytes[pos] == b'\t';
    while tlen < tokens[*i].length {
        let new_ws = bytes[dpos] == b' ' || bytes[dpos] == b'\t';
        if new_ws != is_ws {
            is_ws = new_ws;
            switch_to(
                tokens,
                i,
                if is_ws {
                    DialogueTokenType::DrawingFull
                } else {
                    DialogueTokenType::Whitespace
                },
                tlen,
            );
            tokens[*i].token_type = if is_ws {
                DialogueTokenType::Whitespace
            } else {
                DialogueTokenType::DrawingFull
            };
            tlen = 0;
        }
        tlen += 1;
        dpos += 1;
    }
    if is_ws && *i == start_i {
        tokens[*i].token_type = DialogueTokenType::Whitespace;
    }

    // Label each token in the drawing
    dpos = pos;
    let mut num_coord: i32 = 0;
    let mut last_cmd: u8 = b' ';

    for tok in &mut tokens[start_i..=*i] {
        let c = bytes[dpos];
        if tok.token_type == DialogueTokenType::Whitespace {
            // keep whitespace
        } else if last_cmd == b' ' && c != b'm' {
            tok.token_type = DialogueTokenType::Error;
        } else if matches!(c, b'm' | b'n' | b'l' | b's' | b'b' | b'p' | b'c') {
            if tok.length != 1 || num_coord % 2 != 0 {
                tok.token_type = DialogueTokenType::Error;
            } else {
                tok.token_type = DialogueTokenType::DrawingCmd;
            }
            last_cmd = c;
            num_coord = 0;
        } else {
            let valid = bytes[dpos..dpos + tok.length].iter().all(|&ch| {
                ch.is_ascii_digit() || matches!(ch, b'.' | b'+' | b'-' | b'e' | b'E')
            });
            if !valid {
                tok.token_type = DialogueTokenType::Error;
            } else if last_cmd == b'b' && num_coord % 6 >= 4 {
                tok.token_type = if num_coord % 2 == 0 {
                    DialogueTokenType::DrawingEndpointX
                } else {
                    DialogueTokenType::DrawingEndpointY
                };
            } else {
                tok.token_type = if num_coord % 2 == 0 {
                    DialogueTokenType::DrawingX
                } else {
                    DialogueTokenType::DrawingY
                };
            }
            num_coord += 1;
        }
        dpos += tok.length;
    }
}

/// Mark drawings and split `Text` tokens into `Word` / `Text` and `DrawingFull` into
/// individual drawing commands and coordinates.
pub fn split_words(text: &str, tokens: &mut Vec<DialogueToken>) {
    mark_drawings(text, tokens);
    if tokens.is_empty() {
        return;
    }
    let mut pos = 0usize;
    let mut i = 0usize;
    while i < tokens.len() {
        let len = tokens[i].length;
        match tokens[i].token_type {
            DialogueTokenType::Text => split_text_token(text, tokens, &mut i, pos),
            DialogueTokenType::DrawingFull => split_drawing_token(text, tokens, &mut i, pos),
            _ => {}
        }
        pos += len;
        i += 1;
    }
}

/// Produce merged syntax-highlighting spans for a tokenized dialogue line.
///
/// An optional spell-check predicate `check_word` may be supplied; returning `false`
/// marks a `Word` token with [`SyntaxStyle::Spelling`].
pub fn syntax_highlight(
    text: &str,
    tokens: &[DialogueToken],
    check_word: Option<&dyn Fn(&str) -> bool>,
) -> Vec<SyntaxToken> {
    let mut ranges: Vec<SyntaxToken> = Vec::new();
    if tokens.is_empty() {
        return ranges;
    }

    let push_style = |ranges: &mut Vec<SyntaxToken>, len: usize, style: SyntaxStyle| {
        if let Some(last) = ranges.last_mut() {
            if last.style == style {
                last.length += len;
                return;
            }
        }
        ranges.push(SyntaxToken { style, length: len });
    };

    let mut pos = 0usize;
    for &tok in tokens {
        match tok.token_type {
            DialogueTokenType::KaraokeTemplate => {
                push_style(&mut ranges, tok.length, SyntaxStyle::KaraokeTemplate);
            }
            DialogueTokenType::KaraokeVariable => {
                push_style(&mut ranges, tok.length, SyntaxStyle::KaraokeVariable);
            }
            DialogueTokenType::LineBreak => {
                push_style(&mut ranges, tok.length, SyntaxStyle::LineBreak);
            }
            DialogueTokenType::Error => {
                push_style(&mut ranges, tok.length, SyntaxStyle::Error);
            }
            DialogueTokenType::Arg => {
                push_style(&mut ranges, tok.length, SyntaxStyle::Parameter);
            }
            DialogueTokenType::Comment => {
                push_style(&mut ranges, tok.length, SyntaxStyle::Comment);
            }
            DialogueTokenType::DrawingCmd => {
                push_style(&mut ranges, tok.length, SyntaxStyle::DrawingCmd);
            }
            DialogueTokenType::DrawingX => {
                push_style(&mut ranges, tok.length, SyntaxStyle::DrawingX);
            }
            DialogueTokenType::DrawingY => {
                push_style(&mut ranges, tok.length, SyntaxStyle::DrawingY);
            }
            DialogueTokenType::DrawingEndpointX => {
                push_style(&mut ranges, tok.length, SyntaxStyle::DrawingEndpointX);
            }
            DialogueTokenType::DrawingEndpointY => {
                push_style(&mut ranges, tok.length, SyntaxStyle::DrawingEndpointY);
            }
            DialogueTokenType::Text | DialogueTokenType::DrawingFull => {
                push_style(&mut ranges, tok.length, SyntaxStyle::Normal);
            }
            DialogueTokenType::TagName => {
                push_style(&mut ranges, tok.length, SyntaxStyle::Tag);
            }
            DialogueTokenType::OpenParen
            | DialogueTokenType::CloseParen
            | DialogueTokenType::ArgSep
            | DialogueTokenType::TagStart => {
                push_style(&mut ranges, tok.length, SyntaxStyle::Punctuation);
            }
            DialogueTokenType::OvrBegin | DialogueTokenType::OvrEnd => {
                push_style(&mut ranges, tok.length, SyntaxStyle::Override);
            }
            DialogueTokenType::Whitespace => {
                let style = match ranges.last().map(|r| r.style) {
                    Some(SyntaxStyle::Parameter) => SyntaxStyle::Parameter,
                    Some(SyntaxStyle::DrawingEndpointX) => SyntaxStyle::DrawingEndpointX,
                    _ => SyntaxStyle::Normal,
                };
                push_style(&mut ranges, tok.length, style);
            }
            DialogueTokenType::Word => {
                let misspelled = check_word
                    .map(|f| !f(&text[pos..pos + tok.length]))
                    .unwrap_or(false);
                push_style(
                    &mut ranges,
                    tok.length,
                    if misspelled {
                        SyntaxStyle::Spelling
                    } else {
                        SyntaxStyle::Normal
                    },
                );
            }
        }
        pos += tok.length;
    }

    ranges
}

#[cfg(test)]
mod tests {
    use super::*;
    use DialogueTokenType as DT;

    #[test]
    fn lexer_plain_and_linebreaks() {
        assert!(tokenize_dialogue_body("", false).is_empty());
        assert_eq!(
            tokenize_dialogue_body("hello\\Nthere", false),
            vec![
                DialogueToken { token_type: DT::Text, length: 5 },
                DialogueToken { token_type: DT::LineBreak, length: 2 },
                DialogueToken { token_type: DT::Text, length: 5 },
            ]
        );
        assert_eq!(
            tokenize_dialogue_body("hello\\n\\h\\kthere", false),
            vec![
                DialogueToken { token_type: DT::Text, length: 5 },
                DialogueToken { token_type: DT::LineBreak, length: 4 },
                DialogueToken { token_type: DT::Text, length: 7 },
            ]
        );
    }

    #[test]
    fn lexer_overrides_and_nested_parens() {
        let s = r"{\t(0,100,\clip(1, m 0 0 l 10 10 10 20))}a";
        let toks = tokenize_dialogue_body(s, false);
        assert_eq!(toks[0], DialogueToken { token_type: DT::OvrBegin, length: 1 });
        assert_eq!(toks[2], DialogueToken { token_type: DT::TagName, length: 1 });
        assert_eq!(toks[9], DialogueToken { token_type: DT::TagName, length: 4 });
        assert_eq!(toks[toks.len() - 3], DialogueToken { token_type: DT::CloseParen, length: 2 });
        assert_eq!(toks[toks.len() - 2], DialogueToken { token_type: DT::OvrEnd, length: 1 });
        assert_eq!(toks[toks.len() - 1], DialogueToken { token_type: DT::Text, length: 1 });
    }

    #[test]
    fn lexer_karaoke_templater() {
        let toks = tokenize_dialogue_body(r"{\b1!'}'!a", true);
        assert_eq!(
            toks,
            vec![
                DialogueToken { token_type: DT::OvrBegin, length: 1 },
                DialogueToken { token_type: DT::TagStart, length: 1 },
                DialogueToken { token_type: DT::TagName, length: 1 },
                DialogueToken { token_type: DT::Arg, length: 1 },
                DialogueToken { token_type: DT::KaraokeTemplate, length: 5 },
                DialogueToken { token_type: DT::Arg, length: 1 },
            ]
        );
    }

    #[test]
    fn mark_drawings_and_split_words() {
        let s = r"{\p1}m 0 0 b 1 2 3 4 5 6{\p0}hello world";
        let mut toks = tokenize_dialogue_body(s, false);
        split_words(s, &mut toks);
        assert!(toks.iter().any(|t| t.token_type == DT::DrawingCmd));
        assert!(toks.iter().any(|t| t.token_type == DT::DrawingEndpointX));
        assert!(toks.iter().any(|t| t.token_type == DT::DrawingEndpointY));
        assert!(toks.iter().filter(|t| t.token_type == DT::Word).count() == 2);

        let highlighted = syntax_highlight(s, &toks, Some(&|w: &str| w != "world"));
        assert!(highlighted.iter().any(|h| h.style == SyntaxStyle::Spelling));
        assert!(highlighted.iter().any(|h| h.style == SyntaxStyle::DrawingCmd));
        let highlighted_no_spell = syntax_highlight(s, &toks, None);
        assert!(!highlighted_no_spell.iter().any(|h| h.style == SyntaxStyle::Spelling));
    }

    #[test]
    fn mark_drawings_vector_clip() {
        let s = r"{\clip(m 0 0 l 10 10)}text";
        let mut toks = tokenize_dialogue_body(s, false);
        mark_drawings(s, &mut toks);
        assert!(toks.iter().any(|t| t.token_type == DT::DrawingFull));
    }
}
