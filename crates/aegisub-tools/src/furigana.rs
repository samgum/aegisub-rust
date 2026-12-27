//! Japanese Furigana Annotation tool.
//!
//! Faithful port of `DialogFuriganaAnnotator` in upstream `src/dialog_timing_tools.cpp`.
//! Supports:
//! - `{sgmy-furigana}` ruby line generation above or below kanji
//! - `\alpha&HFF&` ideographic space (`\u{3000}`) alignment and sanitized override state
//! - Width-aware multi-line auto-wrapping that keeps CJK runs unbroken
//! - Global (`term=reading`) and per-occurrence (`@row#occ#term`) reading JSON persistence
//! - Hiragana <-> Katakana conversion
//! - Optional desktop SudachiPy auto-fill invoking Python when available

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs;
use std::path::Path;

use aegisub_ass::{
    AssDialogue, AssDialogueBlock, AssDialogueBlockOverride, AssFile, AssOverrideTag, AssStyle,
};
use serde::{Deserialize, Serialize};

use crate::{Result, ToolError};

/// Marker prepended to every generated furigana ruby visual line.
pub const FURIGANA_MARKER: &str = "{sgmy-furigana}";

/// Vertical placement of generated furigana relative to the base kanji line.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum FuriganaPosition {
    #[default]
    Above,
    Below,
}

/// Target kana script for normalized furigana readings.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum KanaMode {
    #[default]
    Hiragana,
    Katakana,
}

/// Configuration for [`apply_furigana_annotations`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FuriganaConfig {
    pub position: FuriganaPosition,
    pub kana_mode: KanaMode,
    pub selection_only: bool,
    pub style_filter: Option<String>,
    pub overwrite_auto_readings: bool,
    pub remove_empty_annotations: bool,
    /// Ruby font size as a percentage of the base style font size (`10..=100`, default `35`).
    pub size_percent: i32,
    /// Ruby outline width as a percentage of the base style outline (`0..=100`, default `50`).
    pub outline_percent: i32,
    /// Ruby shadow width as a percentage of the base style shadow (`0..=100`, default `50`).
    pub shadow_percent: i32,
}

impl Default for FuriganaConfig {
    fn default() -> Self {
        Self {
            position: FuriganaPosition::Above,
            kana_mode: KanaMode::Hiragana,
            selection_only: false,
            style_filter: None,
            overwrite_auto_readings: false,
            remove_empty_annotations: false,
            size_percent: 35,
            outline_percent: 50,
            shadow_percent: 50,
        }
    }
}

/// Summary report returned by [`apply_furigana_annotations`].
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FuriganaReport {
    pub checked_lines: usize,
    pub changed_lines: usize,
    pub annotated_lines: usize,
    pub removed_lines: usize,
    pub skipped_style_lines: usize,
    pub reading_entries: usize,
}

/// Persistent dictionary storing both global (`term -> reading`) and per-occurrence
/// (`@row#occ#term -> reading`) furigana readings.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FuriganaReadingsStore {
    pub entries: BTreeMap<String, String>,
}

impl FuriganaReadingsStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// Format the internal per-occurrence key `"@{row}#{occurrence}#{term}"`.
    pub fn make_occurrence_key(row: usize, occurrence: usize, term: &str) -> String {
        format!("@{row}#{occurrence}#{term}")
    }

    /// Format the human-editable label `"{row}#{occurrence} {term}"`.
    pub fn make_occurrence_label(row: usize, occurrence: usize, term: &str) -> String {
        format!("{row}#{occurrence} {term}")
    }

    /// Parse a human-editable occurrence label `"{row}#{occurrence} {term}"`.
    pub fn parse_occurrence_label(label: &str) -> Option<(usize, usize, String)> {
        let hash = label.find('#')?;
        let space = label.find(' ')?;
        if hash > space {
            return None;
        }
        let row: usize = label[..hash].parse().ok()?;
        let occurrence: usize = label[hash + 1..space].parse().ok()?;
        let term = &label[space + 1..];
        if row > 0 && occurrence > 0 && !term.is_empty() {
            Some((row, occurrence, term.to_string()))
        } else {
            None
        }
    }

    /// Insert or update a global reading `term -> reading`.
    pub fn set_global(&mut self, term: impl Into<String>, reading: impl Into<String>) {
        self.entries.insert(term.into(), reading.into());
    }

    /// Insert or update a per-occurrence reading `@row#occ#term -> reading`.
    pub fn set_occurrence(
        &mut self,
        row: usize,
        occurrence: usize,
        term: &str,
        reading: impl Into<String>,
    ) {
        self.entries
            .insert(Self::make_occurrence_key(row, occurrence, term), reading.into());
    }

    /// Look up reading for `(row, occurrence, term)`, falling back to global `term`.
    pub fn lookup(&self, row: usize, occurrence: usize, term: &str) -> Option<&str> {
        let key = Self::make_occurrence_key(row, occurrence, term);
        if let Some(val) = self.entries.get(&key) {
            if !val.is_empty() {
                return Some(val.as_str());
            }
        }
        if let Some(val) = self.entries.get(term) {
            if !val.is_empty() {
                return Some(val.as_str());
            }
        }
        None
    }

    /// Count non-empty reading entries.
    pub fn nonempty_count(&self) -> usize {
        self.entries.values().filter(|v| !v.is_empty()).count()
    }

    /// Normalize all readings in place to the requested [`KanaMode`].
    pub fn normalize(&mut self, mode: KanaMode) {
        for reading in self.entries.values_mut() {
            *reading = convert_kana(reading, mode);
        }
    }

    /// Parse multi-line editor text (`row#occ kanji=reading` or `kanji=reading`).
    pub fn parse_text(text: &str) -> Self {
        let mut store = Self::new();
        for line in text.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let Some((left, right)) = trimmed.split_once('=') else {
                continue;
            };
            let key = left.trim();
            let val = right.trim();
            if key.is_empty() {
                continue;
            }
            if let Some((row, occ, term)) = Self::parse_occurrence_label(key) {
                store.set_occurrence(row, occ, &term, val);
            } else {
                store.set_global(key, val);
            }
        }
        store
    }

    /// Load readings from a JSON object file (`furigana_readings.json`).
    pub fn load_json(path: &Path) -> Result<Self> {
        match fs::read_to_string(path) {
            Ok(content) => {
                let entries: BTreeMap<String, String> = serde_json::from_str(&content)?;
                Ok(Self { entries })
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::new()),
            Err(e) => Err(e.into()),
        }
    }

    /// Save non-empty readings to a JSON object file (`furigana_readings.json`).
    pub fn save_json(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        let filtered: BTreeMap<&String, &String> = self
            .entries
            .iter()
            .filter(|(_, v)| !v.is_empty())
            .collect();
        let json = serde_json::to_string_pretty(&filtered)?;
        fs::write(path, json)?;
        Ok(())
    }
}

/// Convert Hiragana characters (`U+3041..=U+3096`) to Katakana (`+0x60`).
pub fn hiragana_to_katakana(text: &str) -> String {
    text.chars()
        .map(|ch| {
            let cp = ch as u32;
            if (0x3041..=0x3096).contains(&cp) {
                char::from_u32(cp + 0x60).unwrap_or(ch)
            } else {
                ch
            }
        })
        .collect()
}

/// Convert Katakana characters (`U+30A1..=U+30F6`) to Hiragana (`-0x60`).
pub fn katakana_to_hiragana(text: &str) -> String {
    text.chars()
        .map(|ch| {
            let cp = ch as u32;
            if (0x30A1..=0x30F6).contains(&cp) {
                char::from_u32(cp - 0x60).unwrap_or(ch)
            } else {
                ch
            }
        })
        .collect()
}

/// Convert kana in `text` to the requested [`KanaMode`].
pub fn convert_kana(text: &str, mode: KanaMode) -> String {
    match mode {
        KanaMode::Hiragana => katakana_to_hiragana(text),
        KanaMode::Katakana => hiragana_to_katakana(text),
    }
}

/// Returns `true` if `ch` is a CJK Unified Ideograph (exact upstream Unicode ranges).
pub fn is_cjk_ideograph(ch: char) -> bool {
    let cp = ch as u32;
    (0x3400..=0x4DBF).contains(&cp)
        || (0x4E00..=0x9FFF).contains(&cp)
        || (0xF900..=0xFAFF).contains(&cp)
        || (0x20000..=0x2A6DF).contains(&cp)
        || (0x2A700..=0x2B73F).contains(&cp)
        || (0x2B740..=0x2B81F).contains(&cp)
        || (0x2B820..=0x2CEAF).contains(&cp)
}

/// Split an ASS dialogue string on explicit `\N` and `\n` breaks.
pub fn split_ass_visual_lines(text: &str) -> Vec<String> {
    let bytes = text.as_bytes();
    let mut lines = Vec::new();
    let mut start = 0usize;
    let mut pos = 0usize;
    while pos < bytes.len() {
        if bytes[pos] == b'\\' && pos + 1 < bytes.len() && matches!(bytes[pos + 1], b'N' | b'n') {
            lines.push(text[start..pos].to_string());
            pos += 2;
            start = pos;
        } else {
            pos += 1;
        }
    }
    lines.push(text[start..].to_string());
    lines
}

/// Strip any existing `{sgmy-furigana}` visual lines from `text`.
///
/// Returns `(base_text, had_furigana)`.
pub fn strip_existing_furigana(text: &str) -> (String, bool) {
    let lines = split_ass_visual_lines(text);
    let mut base_lines = Vec::with_capacity(lines.len());
    let mut had_furigana = false;
    for line in lines {
        if line.starts_with(FURIGANA_MARKER) {
            had_furigana = true;
        } else {
            base_lines.push(line);
        }
    }
    if had_furigana {
        (base_lines.join("\\N"), true)
    } else {
        (text.to_string(), false)
    }
}

/// Extract all kanji compound runs in order (preserving duplicates / occurrences).
pub fn extract_kanji_occurrences(raw_text: &str) -> Vec<String> {
    let (base, _) = strip_existing_furigana(raw_text);
    let mut diag = AssDialogue::new();
    diag.text = base;

    let mut runs = Vec::new();
    for block in diag.parse_tags() {
        let AssDialogueBlock::Plain(text) = block else {
            continue;
        };
        let mut iter = text.char_indices().peekable();
        while let Some((start, ch)) = iter.next() {
            if !is_cjk_ideograph(ch) {
                continue;
            }
            let mut end = start + ch.len_utf8();
            while let Some(&(next_idx, next_ch)) = iter.peek() {
                if !is_cjk_ideograph(next_ch) {
                    break;
                }
                end = next_idx + next_ch.len_utf8();
                iter.next();
            }
            runs.push(text[start..end].to_string());
        }
    }
    runs
}

/// Extract unique kanji compound runs from `raw_text` in first-seen order.
pub fn extract_kanji_terms(raw_text: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut terms = Vec::new();
    for run in extract_kanji_occurrences(raw_text) {
        if seen.insert(run.clone()) {
            terms.push(run);
        }
    }
    terms
}

#[derive(Debug, Clone)]
struct FuriganaFormat {
    tags: String,
    base_size: f64,
    ruby_size: f64,
}

#[derive(Debug, Clone, Copy)]
struct FuriganaWrapState {
    fontsize: f64,
    scalex: f64,
    spacing: f64,
    drawing: i32,
    wrap_style: i32,
}

#[derive(Debug, Clone)]
struct FuriganaWrapToken {
    raw: String,
    width: f64,
    spacing: f64,
    visible: bool,
    allow_wrap: bool,
}

fn format_ass_number(value: f64) -> String {
    let mut s = format!("{value:.2}");
    while s.len() > 1 && s.ends_with('0') {
        s.pop();
    }
    if s.ends_with('.') {
        s.pop();
    }
    if s == "-0" {
        "0".to_string()
    } else {
        s
    }
}

fn make_furigana_format(
    style: Option<&AssStyle>,
    size_percent: i32,
    outline_percent: i32,
    shadow_percent: i32,
) -> FuriganaFormat {
    let base_size = style.map(|s| s.fontsize).unwrap_or(48.0);
    let base_outline = style.map(|s| s.outline_w).unwrap_or(2.0);
    let base_shadow = style.map(|s| s.shadow_w).unwrap_or(2.0);

    let size_pct = size_percent.clamp(10, 100) as f64;
    let outline_pct = outline_percent.clamp(0, 100) as f64;
    let shadow_pct = shadow_percent.clamp(0, 100) as f64;

    let ruby_size = (base_size * size_pct / 100.0).max(1.0);
    let ruby_outline = (base_outline * outline_pct / 100.0).max(0.0);
    let ruby_shadow = (base_shadow * shadow_pct / 100.0).max(0.0);

    let tags = format!(
        "\\fs{}\\bord{}\\shad{}\\fscx100\\fscy100\\fsp0\\p0",
        format_ass_number(ruby_size),
        format_ass_number(ruby_outline),
        format_ass_number(ruby_shadow)
    );

    FuriganaFormat {
        tags,
        base_size,
        ruby_size,
    }
}

fn char_display_units(ch: char) -> f64 {
    let cp = ch as u32;
    if ch == ' ' || ch == '\t' {
        0.5
    } else if cp < 0x80 {
        0.55
    } else if (0x3040..=0x30FF).contains(&cp)
        || is_cjk_ideograph(ch)
        || (0xFF01..=0xFF60).contains(&cp)
    {
        1.0
    } else {
        0.8
    }
}

fn str_display_units(text: &str) -> f64 {
    text.chars().map(char_display_units).sum()
}

fn parse_override_number(s: &str, fallback: f64) -> (f64, usize) {
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() && matches!(bytes[i], b' ' | b'\t') {
        i += 1;
    }
    let start = i;
    if i < bytes.len() && matches!(bytes[i], b'+' | b'-') {
        i += 1;
    }
    let mut digits = false;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        digits = true;
        i += 1;
    }
    if i < bytes.len() && bytes[i] == b'.' {
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            digits = true;
            i += 1;
        }
    }
    if !digits {
        return (fallback, 0);
    }
    let val = s[start..i].parse::<f64>().unwrap_or(fallback);
    (val, i)
}

fn apply_furigana_wrap_override(
    block: &str,
    state: &mut FuriganaWrapState,
    base: FuriganaWrapState,
) {
    let bytes = block.as_bytes();
    let mut pos = 0usize;
    while pos < bytes.len() {
        if bytes[pos] != b'\\' {
            pos += 1;
            continue;
        }
        pos += 1;
        let rest = &block[pos..];
        if let Some(after) = rest.strip_prefix("fscx") {
            let (v, consumed) = parse_override_number(after, state.scalex);
            state.scalex = v;
            pos += 4 + consumed;
        } else if let Some(after) = rest.strip_prefix("fsp") {
            let (v, consumed) = parse_override_number(after, state.spacing);
            state.spacing = v;
            pos += 3 + consumed;
        } else if let Some(after) = rest.strip_prefix("fs") {
            let (v, consumed) = parse_override_number(after, state.fontsize);
            state.fontsize = v;
            pos += 2 + consumed;
        } else if let Some(after) = rest.strip_prefix('p') {
            let (v, consumed) = parse_override_number(after, state.drawing as f64);
            state.drawing = v as i32;
            pos += 1 + consumed;
        } else if let Some(after) = rest.strip_prefix('q') {
            let (v, consumed) = parse_override_number(after, state.wrap_style as f64);
            state.wrap_style = v as i32;
            pos += 1 + consumed;
        } else if rest.starts_with('r') {
            *state = base;
            pos += 1;
        }
    }
}

fn wrap_token_units(ch: char, state: &FuriganaWrapState, format: &FuriganaFormat) -> f64 {
    if state.drawing > 0 {
        return 0.0;
    }
    let size_scale = state.fontsize / format.base_size.max(1.0);
    let scale_x = state.scalex / 100.0;
    char_display_units(ch) * size_scale * scale_x
}

fn tokenize_for_furigana_wrap(
    text: &str,
    format: &FuriganaFormat,
    wrap_style: i32,
) -> Vec<FuriganaWrapToken> {
    let base = FuriganaWrapState {
        fontsize: format.base_size,
        scalex: 100.0,
        spacing: 0.0,
        drawing: 0,
        wrap_style,
    };
    let mut state = base;
    let mut tokens: Vec<FuriganaWrapToken> = Vec::new();
    let mut pending = String::new();

    let mut pos = 0usize;
    while pos < text.len() {
        let rest = &text[pos..];
        if rest.starts_with('{') {
            if let Some(rel_end) = rest[1..].find('}') {
                let end = pos + 1 + rel_end;
                let inner = &text[pos + 1..end];
                pending.push_str(&text[pos..=end]);
                apply_furigana_wrap_override(inner, &mut state, base);
                pos = end + 1;
                continue;
            } else {
                pending.push_str(rest);
                break;
            }
        }

        if rest.starts_with("\\h") {
            let raw = format!("{pending}\\h");
            pending.clear();
            tokens.push(FuriganaWrapToken {
                raw,
                width: wrap_token_units(' ', &state, format),
                spacing: state.spacing / format.base_size.max(1.0),
                visible: state.drawing == 0,
                allow_wrap: state.wrap_style != 2,
            });
            pos += 2;
            continue;
        }

        let ch = rest.chars().next().unwrap();
        let ch_len = ch.len_utf8();

        // Keep consecutive CJK ideographs grouped so auto-wrap never splits a compound run.
        if is_cjk_ideograph(ch) {
            let mut group = std::mem::take(&mut pending);
            group.push(ch);
            let mut width = wrap_token_units(ch, &state, format);
            let mut char_count = 1usize;
            pos += ch_len;
            while pos < text.len() {
                let next_ch = text[pos..].chars().next().unwrap();
                if !is_cjk_ideograph(next_ch) {
                    break;
                }
                group.push(next_ch);
                width += wrap_token_units(next_ch, &state, format);
                char_count += 1;
                pos += next_ch.len_utf8();
            }
            let per_char_spacing = state.spacing / format.base_size.max(1.0);
            tokens.push(FuriganaWrapToken {
                raw: group,
                width: width + (char_count - 1) as f64 * per_char_spacing,
                spacing: per_char_spacing,
                visible: state.drawing == 0,
                allow_wrap: state.wrap_style != 2,
            });
            continue;
        }

        let mut raw = std::mem::take(&mut pending);
        raw.push(ch);
        tokens.push(FuriganaWrapToken {
            raw,
            width: wrap_token_units(ch, &state, format),
            spacing: state.spacing / format.base_size.max(1.0),
            visible: state.drawing == 0,
            allow_wrap: state.wrap_style != 2,
        });
        pos += ch_len;
    }

    if !pending.is_empty() {
        if let Some(last) = tokens.last_mut() {
            last.raw.push_str(&pending);
        } else {
            tokens.push(FuriganaWrapToken {
                raw: pending,
                width: 0.0,
                spacing: 0.0,
                visible: false,
                allow_wrap: false,
            });
        }
    }

    tokens
}

fn auto_wrap_ass_visual_line_for_furigana(
    text: &str,
    format: &FuriganaFormat,
    max_units: f64,
    wrap_style: i32,
) -> Vec<String> {
    if max_units <= 0.0 || wrap_style == 2 {
        return vec![text.to_string()];
    }

    let tokens = tokenize_for_furigana_wrap(text, format, wrap_style);
    let mut lines = Vec::new();
    let mut current = String::new();
    let mut current_width = 0.0;
    let mut current_has_visible = false;

    for token in tokens {
        let mut added_width =
            token.width + if current_has_visible && token.visible { token.spacing } else { 0.0 };
        if token.visible
            && token.allow_wrap
            && current_has_visible
            && current_width + added_width > max_units
        {
            lines.push(current);
            current = String::new();
            current_width = 0.0;
            current_has_visible = false;
            added_width = token.width;
        }
        current.push_str(&token.raw);
        current_width += added_width;
        if token.visible {
            current_has_visible = true;
        }
    }

    lines.push(current);
    lines
}

fn split_and_auto_wrap_for_furigana(
    text: &str,
    format: &FuriganaFormat,
    max_units: f64,
    wrap_style: i32,
) -> Vec<String> {
    let mut wrapped = Vec::new();
    for explicit_line in split_ass_visual_lines(text) {
        wrapped.extend(auto_wrap_ass_visual_line_for_furigana(
            &explicit_line,
            format,
            max_units,
            wrap_style,
        ));
    }
    wrapped
}

fn furigana_auto_wrap_units(
    line: &AssDialogue,
    style: Option<&AssStyle>,
    file: &AssFile,
    format: &FuriganaFormat,
) -> f64 {
    let (script_w, _) = file.get_resolution();
    if script_w <= 0 {
        return 0.0;
    }
    let default_style = AssStyle::default();
    let st = style.unwrap_or(&default_style);
    let margin_l = if line.margin[0] != 0 {
        line.margin[0]
    } else {
        st.margin[0]
    };
    let margin_r = if line.margin[1] != 0 {
        line.margin[1]
    } else {
        st.margin[1]
    };
    let available = (script_w - margin_l - margin_r).max(1) as f64;
    let scale_x = st.scalex.max(1.0) / 100.0;
    available / (format.base_size * scale_x).max(1.0)
}

fn is_karaoke_tag(tag: &AssOverrideTag) -> bool {
    matches!(tag.name.as_str(), "\\k" | "\\K" | "\\kf" | "\\ko")
}

fn append_sanitized_override_state(block: &AssDialogueBlockOverride, active_tags: &mut String) {
    for tag in &block.tags {
        if is_karaoke_tag(tag) {
            continue;
        }
        let text = tag.to_ass_string();
        if tag.name == "\\r" {
            *active_tags = text;
        } else {
            active_tags.push_str(&text);
        }
    }
}

fn hidden_state_tags(active_tags: &str, format: &FuriganaFormat) -> String {
    if active_tags.starts_with("\\r") {
        format!("{{{active_tags}{}\\alpha&HFF&}}", format.tags)
    } else {
        format!("{{\\r{active_tags}{}\\alpha&HFF&}}", format.tags)
    }
}

fn append_hidden_space(out: &mut String, width: f64, format: &FuriganaFormat) {
    let count = (width / format.ruby_size.max(1.0)).round().max(0.0) as usize;
    for _ in 0..count {
        out.push('\u{3000}');
    }
}

fn make_visible_furigana_segment(
    target: &str,
    reading: &str,
    format: &FuriganaFormat,
    active_tags: &str,
) -> String {
    let target_width = str_display_units(target).max(0.1) * format.base_size;
    let reading_width = str_display_units(reading).max(0.1) * format.ruby_size;
    let pad = ((target_width - reading_width) / 2.0).max(0.0);

    let mut result = String::new();
    append_hidden_space(&mut result, pad, format);
    result.push_str(&format!("{{\\alpha&H00&{}}}{}", format.tags, reading));
    result.push_str(&hidden_state_tags(active_tags, format));
    append_hidden_space(&mut result, pad, format);
    result
}

fn make_aligned_reading_for_cjk_run(
    run: &str,
    readings: &FuriganaReadingsStore,
    format: &FuriganaFormat,
    active_tags: &str,
    any_reading: &mut bool,
    row: usize,
    occurrence: usize,
) -> String {
    if let Some(run_reading) = readings.lookup(row, occurrence, run) {
        *any_reading = true;
        return make_visible_furigana_segment(run, run_reading, format, active_tags);
    }

    let mut boundaries: Vec<usize> = run.char_indices().map(|(i, _)| i).collect();
    let count = boundaries.len();
    boundaries.push(run.len());

    let mut result = String::new();
    let mut i = 0usize;
    while i < count {
        let mut matched = false;
        for end in (i + 1..=count).rev() {
            let term = &run[boundaries[i]..boundaries[end]];
            if let Some(reading) = readings.lookup(row, occurrence, term) {
                result.push_str(&make_visible_furigana_segment(
                    term,
                    reading,
                    format,
                    active_tags,
                ));
                i = end;
                matched = true;
                *any_reading = true;
                break;
            }
        }
        if !matched {
            let ch_slice = &run[boundaries[i]..boundaries[i + 1]];
            append_hidden_space(
                &mut result,
                str_display_units(ch_slice) * format.base_size,
                format,
            );
            i += 1;
        }
    }
    result
}

fn make_aligned_reading_line(
    raw_text: &str,
    readings: &FuriganaReadingsStore,
    format: &FuriganaFormat,
    any_reading: &mut bool,
    row: usize,
    occurrence: &mut usize,
) -> String {
    let (base, _) = strip_existing_furigana(raw_text);
    let mut diag = AssDialogue::new();
    diag.text = base;

    let mut result = hidden_state_tags("", format);
    let mut active_tags = String::new();

    for block in diag.parse_tags() {
        match block {
            AssDialogueBlock::Override(ovr) => {
                append_sanitized_override_state(&ovr, &mut active_tags);
                result.push_str(&hidden_state_tags(&active_tags, format));
            }
            AssDialogueBlock::Plain(text) => {
                let mut non_cjk_units = 0.0;
                let mut pos = 0usize;
                while pos < text.len() {
                    let rest = &text[pos..];
                    if rest.starts_with("\\h") {
                        non_cjk_units += char_display_units(' ');
                        pos += 2;
                        continue;
                    }
                    let ch = rest.chars().next().unwrap();
                    if !is_cjk_ideograph(ch) {
                        non_cjk_units += char_display_units(ch);
                        pos += ch.len_utf8();
                        continue;
                    }
                    if non_cjk_units > 0.0 {
                        append_hidden_space(&mut result, non_cjk_units * format.base_size, format);
                        non_cjk_units = 0.0;
                    }
                    let start = pos;
                    pos += ch.len_utf8();
                    while pos < text.len() {
                        let next_ch = text[pos..].chars().next().unwrap();
                        if !is_cjk_ideograph(next_ch) {
                            break;
                        }
                        pos += next_ch.len_utf8();
                    }
                    *occurrence += 1;
                    result.push_str(&make_aligned_reading_for_cjk_run(
                        &text[start..pos],
                        readings,
                        format,
                        &active_tags,
                        any_reading,
                        row,
                        *occurrence,
                    ));
                }
                if non_cjk_units > 0.0 {
                    append_hidden_space(&mut result, non_cjk_units * format.base_size, format);
                }
            }
            AssDialogueBlock::Comment(_) | AssDialogueBlock::Drawing { .. } => {}
        }
    }

    result.push_str("{\\r}");
    result
}

fn compose_furigana_text(
    base: &str,
    readings: &FuriganaReadingsStore,
    format: &FuriganaFormat,
    above: bool,
    wrap_units: f64,
    wrap_style: i32,
    row: usize,
) -> (String, bool) {
    let mut output_lines = Vec::new();
    let mut any_reading = false;
    let mut occurrence = 0usize;

    for base_line in split_and_auto_wrap_for_furigana(base, format, wrap_units, wrap_style) {
        let mut line_has_reading = false;
        let reading_line = make_aligned_reading_line(
            &base_line,
            readings,
            format,
            &mut line_has_reading,
            row,
            &mut occurrence,
        );
        if line_has_reading {
            let ruby = format!("{FURIGANA_MARKER}{reading_line}");
            if above {
                output_lines.push(ruby);
                output_lines.push(base_line);
            } else {
                output_lines.push(base_line);
                output_lines.push(ruby);
            }
            any_reading = true;
        } else {
            output_lines.push(base_line);
        }
    }

    (output_lines.join("\\N"), any_reading)
}

/// Apply `{sgmy-furigana}` ruby annotations across dialogue lines in `file`.
pub fn apply_furigana_annotations(
    file: &mut AssFile,
    selection: Option<&BTreeSet<usize>>,
    readings: &FuriganaReadingsStore,
    config: &FuriganaConfig,
) -> FuriganaReport {
    let mut normalized = readings.clone();
    normalized.normalize(config.kana_mode);

    let nonempty = normalized.nonempty_count();
    let mut report = FuriganaReport {
        reading_entries: nonempty,
        ..Default::default()
    };

    if nonempty == 0 && !config.remove_empty_annotations {
        return report;
    }

    let wrap_style = file.get_script_info_as_int("WrapStyle");
    let above = config.position == FuriganaPosition::Above;
    let style_snapshot = file.styles.clone();
    let file_res_snapshot = file.clone();

    for (idx, line) in file.events.iter_mut().enumerate() {
        if line.comment {
            continue;
        }
        if config.selection_only && !selection.is_some_and(|sel| sel.contains(&idx)) {
            continue;
        }
        if let Some(ref style_filter) = config.style_filter {
            if !style_filter.is_empty() && line.style != *style_filter {
                report.skipped_style_lines += 1;
                continue;
            }
        }

        report.checked_lines += 1;
        let (base_text, had_furigana) = strip_existing_furigana(&line.text);

        let style = style_snapshot
            .iter()
            .find(|s| s.name.eq_ignore_ascii_case(&line.style));
        let format = make_furigana_format(
            style,
            config.size_percent,
            config.outline_percent,
            config.shadow_percent,
        );
        let wrap_units = furigana_auto_wrap_units(line, style, &file_res_snapshot, &format);
        let (annotated_text, has_reading) = compose_furigana_text(
            &base_text,
            &normalized,
            &format,
            above,
            wrap_units,
            wrap_style,
            idx + 1,
        );

        let new_text = if has_reading {
            report.annotated_lines += 1;
            annotated_text
        } else if had_furigana && config.remove_empty_annotations {
            report.removed_lines += 1;
            base_text
        } else {
            continue;
        };

        if line.text != new_text {
            line.text = new_text;
            report.changed_lines += 1;
        }
    }

    report
}

/// Optional desktop helper invoking Python `SudachiPy` to auto-fill furigana readings.
///
/// Returns `(filled_count, preserved_count)` on success. On Android or when Python/SudachiPy
/// is unavailable, returns a descriptive [`ToolError`].
#[cfg(not(target_os = "android"))]
pub fn autofill_readings_sudachipy(
    file: &AssFile,
    selection: Option<&BTreeSet<usize>>,
    store: &mut FuriganaReadingsStore,
    config: &FuriganaConfig,
) -> Result<(usize, usize)> {
    use std::process::Command;

    let mut terms = Vec::new();
    let mut seen = HashSet::new();
    let mut texts: Vec<serde_json::Value> = Vec::new();
    let mut target_indices = Vec::new();

    for (idx, line) in file.events.iter().enumerate() {
        if line.comment {
            continue;
        }
        if config.selection_only && !selection.is_some_and(|sel| sel.contains(&idx)) {
            continue;
        }
        if let Some(ref style_filter) = config.style_filter {
            if !style_filter.is_empty() && line.style != *style_filter {
                continue;
            }
        }
        target_indices.push(idx);
        for term in extract_kanji_terms(&line.text) {
            if seen.insert(term.clone()) {
                terms.push(term);
            }
        }
        let (base, _) = strip_existing_furigana(&line.text);
        let mut tmp_diag = AssDialogue::new();
        tmp_diag.text = base;
        let plain: String = tmp_diag
            .parse_tags()
            .into_iter()
            .filter_map(|b| match b {
                AssDialogueBlock::Plain(s) => Some(s),
                _ => None,
            })
            .collect();
        if !plain.is_empty() {
            texts.push(serde_json::json!({ "row": idx + 1, "text": plain }));
        }
    }

    if terms.is_empty() {
        return Ok((0, 0));
    }

    let tmp_dir = std::env::temp_dir();
    let nonce: u64 = rand::random();
    let script_path = tmp_dir.join(format!("aegisub_furigana_{nonce}.py"));
    let input_path = tmp_dir.join(format!("aegisub_furigana_in_{nonce}.json"));
    let output_path = tmp_dir.join(format!("aegisub_furigana_out_{nonce}.json"));

    let cleanup = || {
        let _ = fs::remove_file(&script_path);
        let _ = fs::remove_file(&input_path);
        let _ = fs::remove_file(&output_path);
    };

    const SUDACHI_PY: &str = r#"import json, sys
try:
    from sudachipy import dictionary, tokenizer
except Exception as exc:
    print("IMPORT_ERROR: " + str(exc), file=sys.stderr)
    sys.exit(10)
def kata_to_hira(text):
    return "".join(chr(ord(c) - 0x60) if 0x30A1 <= ord(c) <= 0x30F6 else c for c in text)
def is_kanji(ch):
    cp = ord(ch)
    return (0x3400 <= cp <= 0x4DBF or 0x4E00 <= cp <= 0x9FFF or 0xF900 <= cp <= 0xFAFF or 0x20000 <= cp <= 0x2CEAF)
def add_surface_readings(surface, reading, readings):
    if not surface or not reading or not any(is_kanji(c) for c in surface):
        return
    hira_surface = kata_to_hira(surface)
    hira_reading = kata_to_hira(reading)
    pos = 0
    while pos < len(surface):
        if not is_kanji(surface[pos]):
            pos += 1
            continue
        start = pos
        while pos < len(surface) and is_kanji(surface[pos]):
            pos += 1
        kanji = surface[start:pos]
        prefix, suffix = hira_surface[:start], hira_surface[pos:]
        ruby = hira_reading
        if prefix and ruby.startswith(prefix):
            ruby = ruby[len(prefix):]
        if suffix and ruby.endswith(suffix):
            ruby = ruby[:-len(suffix)]
        if ruby and ruby != kanji:
            readings.setdefault(kanji, ruby)
def cjk_runs(text):
    runs, pos = [], 0
    while pos < len(text):
        if not is_kanji(text[pos]):
            pos += 1
            continue
        start = pos
        while pos < len(text) and is_kanji(text[pos]):
            pos += 1
        runs.append(text[start:pos])
    return runs
def reading_for_term(term, tok, mode):
    reading = "".join(m.reading_form() for m in tok.tokenize(term, mode))
    return kata_to_hira(reading) if reading and reading != "*" and reading != term else ""
data = json.load(open(sys.argv[1], "r", encoding="utf-8-sig"))
terms, texts = data.get("terms", []), data.get("texts", [])
tok = dictionary.Dictionary().create()
mode = tokenizer.Tokenizer.SplitMode.A
readings = {}
for item in texts:
    row, text = item.get("row", 0), item.get("text", "")
    local_readings = {}
    for m in tok.tokenize(text, mode):
        add_surface_readings(m.surface(), m.reading_form(), local_readings)
        add_surface_readings(m.surface(), m.reading_form(), readings)
    occ = 0
    for term in cjk_runs(text):
        occ += 1
        r = local_readings.get(term) or reading_for_term(term, tok, mode)
        if row and r:
            readings[f"@{row}#{occ}#{term}"] = r
for term in terms:
    if term not in readings:
        r = reading_for_term(term, tok, mode)
        if r:
            readings[term] = r
json.dump(readings, open(sys.argv[2], "w", encoding="utf-8"), ensure_ascii=False)
"#;

    if let Err(e) = fs::write(&script_path, SUDACHI_PY) {
        cleanup();
        return Err(e.into());
    }
    let payload = serde_json::json!({ "terms": terms, "texts": texts });
    if let Err(e) = fs::write(&input_path, serde_json::to_string(&payload)?) {
        cleanup();
        return Err(e.into());
    }

    #[allow(unused_mut)]
    let mut interpreters: Vec<(&str, Vec<&str>)> = vec![("python", vec![]), ("python3", vec![])];
    #[cfg(target_os = "windows")]
    interpreters.push(("py", vec!["-3"]));
    #[cfg(target_os = "macos")]
    {
        interpreters.push(("/opt/homebrew/bin/python3", vec![]));
        interpreters.push(("/usr/local/bin/python3", vec![]));
    }

    let mut succeeded = false;
    let mut last_err = String::new();
    for (bin, prefix_args) in interpreters {
        let mut cmd = Command::new(bin);
        for arg in prefix_args {
            cmd.arg(arg);
        }
        cmd.arg(&script_path).arg(&input_path).arg(&output_path);
        match cmd.output() {
            Ok(out) if out.status.success() => {
                succeeded = true;
                break;
            }
            Ok(out) => {
                let stderr = String::from_utf8_lossy(&out.stderr);
                if !stderr.trim().is_empty() {
                    last_err = stderr.trim().to_string();
                }
            }
            Err(e) => {
                last_err = e.to_string();
            }
        }
    }

    if !succeeded {
        cleanup();
        return Err(ToolError::ExternalTool(format!(
            "SudachiPy is not available or failed to generate readings: {last_err}"
        )));
    }

    let raw_out = fs::read_to_string(&output_path);
    cleanup();
    let raw_out = raw_out?;
    let auto_map: BTreeMap<String, String> = serde_json::from_str(&raw_out)?;

    let mut filled = 0usize;
    let mut preserved = 0usize;
    for idx in target_indices {
        let line = &file.events[idx];
        let mut occ = 0usize;
        for term in extract_kanji_occurrences(&line.text) {
            occ += 1;
            let key = FuriganaReadingsStore::make_occurrence_key(idx + 1, occ, &term);
            let auto_reading = auto_map
                .get(&key)
                .or_else(|| auto_map.get(&term))
                .map(|r| convert_kana(r, config.kana_mode))
                .unwrap_or_default();
            if auto_reading.is_empty() {
                continue;
            }
            let existing = store.entries.get(&key).map(String::as_str).unwrap_or("");
            if !config.overwrite_auto_readings && !existing.is_empty() {
                preserved += 1;
                continue;
            }
            if existing != auto_reading {
                store.entries.insert(key, auto_reading);
                filled += 1;
            }
        }
    }

    Ok((filled, preserved))
}

/// Android fallback: SudachiPy external Python process is unsupported on Android.
#[cfg(target_os = "android")]
pub fn autofill_readings_sudachipy(
    _file: &AssFile,
    _selection: Option<&BTreeSet<usize>>,
    _store: &mut FuriganaReadingsStore,
    _config: &FuriganaConfig,
) -> Result<(usize, usize)> {
    Err(ToolError::Unsupported(
        "SudachiPy auto-fill requires desktop Python and is not available on Android".to_string(),
    ))
}
