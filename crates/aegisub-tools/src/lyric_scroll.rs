//! Music Lyrics Scroll Generator.
//!
//! Faithful port of `DialogLyricScroll` / `apply_lyric_scroll` in upstream `src/command/tool.cpp`.
//! Builds cubic-out `\move`-animated scrolling lyric scenes supporting single-language and
//! bilingual fuzzy time matching, active/inactive primary/secondary styles, resolution presets,
//! visible surrounding lines count, clearing previous `{sgmy-lyric-scroll}` / `MusicScroll Generated`
//! lines, and live preview snapshot generation.

use std::collections::{BTreeMap, BTreeSet};

use aegisub_ass::{AssDialogue, AssFile, AssStyle};
use aegisub_core::{Color, Time};
use serde::{Deserialize, Serialize};

/// Upstream `Effect` marker applied to generated lyric scroll dialogue lines.
pub const LYRIC_SCROLL_GENERATED: &str = "MusicScroll Generated";
/// Upstream `Effect` marker applied to comment-hidden source lines.
pub const LYRIC_SCROLL_SOURCE: &str = "MusicScroll Source";
/// Comment tag embedded in generated lines so clearing recognizes both markers.
pub const LYRIC_SCROLL_MARKER: &str = "{sgmy-lyric-scroll}";

pub const DEFAULT_ACTIVE_PRIMARY_FONT: &str = "思源黑体 CN Heavy";
pub const DEFAULT_ACTIVE_SECONDARY_FONT: &str = "思源黑体 CN Medium";
pub const DEFAULT_INACTIVE_PRIMARY_FONT: &str = "思源黑体 CN Medium";
pub const DEFAULT_INACTIVE_SECONDARY_FONT: &str = "思源黑体 CN Medium";

/// Which lines are collected as source lyrics.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum LyricScrollScope {
    /// Only selected lines.
    Selected = 0,
    /// All non-comment dialogue lines (plus previously marked `MusicScroll Source` comments).
    #[default]
    All = 1,
}

/// What happens to the source lyric lines after generation.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum LyricScrollSourceAction {
    /// Leave source lines untouched (re-enabling `MusicScroll Source` comments if any).
    Keep = 0,
    /// Convert source lines to comments with `Effect = "MusicScroll Source"` (recommended).
    #[default]
    CommentHide = 1,
    /// Delete source lines from the script.
    Delete = 2,
}

/// Single-language vs bilingual pairing mode.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum LyricScrollLanguageMode {
    Single = 0,
    #[default]
    Bilingual = 1,
}

/// Output resolution presets matching upstream `DialogLyricScroll`.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum LyricScrollResolutionPreset {
    #[default]
    ScriptPlayRes = 0,
    Uhd4K = 1,
    Fhd1080p = 2,
    Hd720p = 3,
    Vertical1080x1920 = 4,
    Vertical720x1280 = 5,
    Custom = 6,
}

/// Horizontal text alignment (`Left` -> `\an4`, `Center` -> `\an5`, `Right` -> `\an6`).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum LyricScrollAlignment {
    Left = 0,
    #[default]
    Center = 1,
    Right = 2,
}

/// Complete configuration for [`generate_lyric_scroll`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LyricScrollConfig {
    pub scope: LyricScrollScope,
    pub source_action: LyricScrollSourceAction,
    pub language_mode: LyricScrollLanguageMode,
    pub clear_previous: bool,
    pub strip_tags: bool,
    pub preserve_line_breaks: bool,
    pub animate: bool,
    pub resolution_preset: LyricScrollResolutionPreset,
    pub target_width: i32,
    pub target_height: i32,
    pub horizontal_alignment: LyricScrollAlignment,
    pub center_x: i32,
    pub center_y: i32,
    pub line_gap: i32,
    pub active_size: i32,
    pub inactive_size: i32,
    pub visible_lines: i32,
    pub transition_ms: i32,
    pub margin_lr: i32,
    pub active_alpha: i32,
    pub inactive_alpha: i32,
    pub layer: i32,
    pub wrap_after: i32,
    pub outline_size: i32,
    pub shadow_size: i32,
    pub active_color: String,
    pub inactive_color: String,
    pub outline_color: String,
    pub single_style: String,
    pub primary_style: String,
    pub secondary_style: String,
    pub active_primary_font: String,
    pub active_secondary_font: String,
    pub inactive_primary_font: String,
    pub inactive_secondary_font: String,
}

impl Default for LyricScrollConfig {
    fn default() -> Self {
        Self {
            scope: LyricScrollScope::All,
            source_action: LyricScrollSourceAction::CommentHide,
            language_mode: LyricScrollLanguageMode::Bilingual,
            clear_previous: true,
            strip_tags: true,
            preserve_line_breaks: true,
            animate: true,
            resolution_preset: LyricScrollResolutionPreset::ScriptPlayRes,
            target_width: 3840,
            target_height: 2160,
            horizontal_alignment: LyricScrollAlignment::Center,
            center_x: 0,
            center_y: 0,
            line_gap: 0,
            active_size: 0,
            inactive_size: 0,
            visible_lines: 3,
            transition_ms: 700,
            margin_lr: 0,
            active_alpha: 0,
            inactive_alpha: 88,
            layer: 4,
            wrap_after: 0,
            outline_size: 0,
            shadow_size: 0,
            active_color: "&HFFFFFF&".to_string(),
            inactive_color: "&HD8D8D8&".to_string(),
            outline_color: "&H000000&".to_string(),
            single_style: String::new(),
            primary_style: String::new(),
            secondary_style: String::new(),
            active_primary_font: DEFAULT_ACTIVE_PRIMARY_FONT.to_string(),
            active_secondary_font: DEFAULT_ACTIVE_SECONDARY_FONT.to_string(),
            inactive_primary_font: DEFAULT_INACTIVE_PRIMARY_FONT.to_string(),
            inactive_secondary_font: DEFAULT_INACTIVE_SECONDARY_FONT.to_string(),
        }
    }
}

/// Live preview snapshot for active and inactive lyric styles.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LyricScrollPreviewSnapshot {
    pub active_style: AssStyle,
    pub inactive_style: AssStyle,
    pub active_text: String,
    pub inactive_text: String,
    pub target_width: i32,
    pub target_height: i32,
}

/// Summary report returned by [`generate_lyric_scroll`].
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LyricScrollReport {
    pub source_lines: usize,
    pub lyric_rows: usize,
    pub credit_rows: usize,
    pub generated_lines: usize,
    pub removed_previous: usize,
    pub primary_style: String,
    pub secondary_style: String,
}

#[derive(Debug, Clone, Copy)]
struct ScrollResolution {
    script_width: i32,
    script_height: i32,
    target_width: i32,
    target_height: i32,
}

fn resolve_scroll_resolution(file: &AssFile, cfg: &LyricScrollConfig) -> ScrollResolution {
    let (mut sw, mut sh) = file.get_resolution();
    if sw <= 0 {
        sw = 3840;
    }
    if sh <= 0 {
        sh = 2160;
    }
    let (tw, th) = match cfg.resolution_preset {
        LyricScrollResolutionPreset::ScriptPlayRes => (sw, sh),
        LyricScrollResolutionPreset::Uhd4K => (3840, 2160),
        LyricScrollResolutionPreset::Fhd1080p => (1920, 1080),
        LyricScrollResolutionPreset::Hd720p => (1280, 720),
        LyricScrollResolutionPreset::Vertical1080x1920 => (1080, 1920),
        LyricScrollResolutionPreset::Vertical720x1280 => (720, 1280),
        LyricScrollResolutionPreset::Custom => (cfg.target_width.max(1), cfg.target_height.max(1)),
    };
    ScrollResolution {
        script_width: sw,
        script_height: sh,
        target_width: tw,
        target_height: th,
    }
}

fn lyric_ass_alignment(cfg: &LyricScrollConfig) -> i32 {
    match cfg.horizontal_alignment {
        LyricScrollAlignment::Left => 4,
        LyricScrollAlignment::Center => 5,
        LyricScrollAlignment::Right => 6,
    }
}

fn font_or_default<'a>(font: &'a str, fallback: &'a str) -> &'a str {
    let trimmed = font.trim();
    if trimmed.is_empty() {
        fallback
    } else {
        trimmed
    }
}

fn clean_ass_tag_value(value: &str) -> String {
    value
        .chars()
        .filter(|&c| !matches!(c, '{' | '}' | '\\' | '\r' | '\n'))
        .collect()
}

/// Normalize `#RRGGBB`, `BBGGRR`, or `&HBBGGRR&` into ASS override color `&HBBGGRR&`.
pub fn normalize_ass_color(value: &str, fallback: &str) -> String {
    let v = value.trim();
    if v.len() == 7 && v.starts_with('#') && v[1..].bytes().all(|b| b.is_ascii_hexdigit()) {
        return format!("&H{}{}{}&", &v[5..7], &v[3..5], &v[1..3]);
    }
    if v.len() == 6 && v.bytes().all(|b| b.is_ascii_hexdigit()) {
        return format!("&H{v}&");
    }
    if v.len() >= 4 && (v.starts_with("&H") || v.starts_with("&h")) {
        return if v.ends_with('&') {
            v.to_string()
        } else {
            format!("{v}&")
        };
    }
    fallback.to_string()
}

fn resolve_layout_settings(mut cfg: LyricScrollConfig, res: ScrollResolution) -> LyricScrollConfig {
    let portrait = res.target_height > res.target_width;
    if cfg.margin_lr <= 0 {
        let m = if portrait {
            res.target_width as f64 * 0.08
        } else {
            res.target_width as f64 * 555.0 / 3840.0
        };
        cfg.margin_lr = (m.round() as i32).max(20);
    }
    if cfg.center_x <= 0 {
        let safe_margin = cfg.margin_lr.clamp(0, res.target_width);
        cfg.center_x = match cfg.horizontal_alignment {
            LyricScrollAlignment::Left => safe_margin,
            LyricScrollAlignment::Right => res.target_width - safe_margin,
            LyricScrollAlignment::Center => {
                if portrait {
                    res.target_width / 2
                } else {
                    (res.target_width as f64 * 2600.0 / 3840.0).round() as i32
                }
            }
        };
    }
    if cfg.center_y <= 0 {
        cfg.center_y = if portrait {
            (res.target_height as f64 * 0.55).round() as i32
        } else {
            res.target_height / 2
        };
    }
    if cfg.line_gap <= 0 {
        let g = if portrait {
            res.target_height as f64 * 0.088
        } else {
            res.target_height as f64 * 250.0 / 2160.0
        };
        cfg.line_gap = (g.round() as i32).max(24);
    }
    if cfg.active_size <= 0 {
        let s = if portrait {
            res.target_width as f64 * 0.072
        } else {
            res.target_height as f64 * 165.0 / 2160.0
        };
        cfg.active_size = (s.round() as i32).max(24);
    }
    if cfg.inactive_size <= 0 {
        let s = if portrait {
            res.target_width as f64 * 0.054
        } else {
            res.target_height as f64 * 125.0 / 2160.0
        };
        cfg.inactive_size = (s.round() as i32).max(18);
    }
    cfg.active_color = normalize_ass_color(&cfg.active_color, "&HFFFFFF&");
    cfg.inactive_color = normalize_ass_color(&cfg.inactive_color, "&HD8D8D8&");
    cfg.outline_color = normalize_ass_color(&cfg.outline_color, "&H000000&");
    cfg
}

fn remove_parenthesized_tag(mut text: String, tag: &str) -> String {
    let mut pos = 0usize;
    while let Some(rel) = text[pos..].find(tag) {
        let start = pos + rel;
        let open = start + tag.len();
        if text.as_bytes().get(open) != Some(&b'(') {
            pos = open;
            continue;
        }
        let mut depth = 0i32;
        let mut end = open;
        for (off, ch) in text[open..].char_indices() {
            if ch == '(' {
                depth += 1;
            } else if ch == ')' {
                depth -= 1;
                if depth == 0 {
                    end = open + off + 1;
                    break;
                }
            }
        }
        if end == open {
            end = text.len();
        }
        text.replace_range(start..end, "");
        pos = start;
    }
    text
}

fn clean_motion_conflicts(text: &str) -> String {
    let mut s = text.to_string();
    for tag in ["\\fad", "\\fade", "\\move", "\\pos", "\\org"] {
        s = remove_parenthesized_tag(s, tag);
    }
    s
}

fn normalize_line_breaks(text: &str) -> String {
    text.replace("\r\n", "\\N")
        .replace('\r', "\\N")
        .replace('\n', "\\N")
        .replace("\\n", "\\N")
}

fn collapse_spaces(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut had_space = false;
    for ch in text.chars() {
        if ch.is_ascii_whitespace() {
            if !had_space && !out.is_empty() {
                out.push(' ');
            }
            had_space = true;
        } else {
            out.push(ch);
            had_space = false;
        }
    }
    out.trim().to_string()
}

fn collapse_spaces_preserving_line_breaks(text: &str) -> String {
    let mut out = String::new();
    for seg in text.split("\\N") {
        let collapsed = collapse_spaces(seg);
        if !collapsed.is_empty() {
            if !out.is_empty() {
                out.push_str("\\N");
            }
            out.push_str(&collapsed);
        }
    }
    out
}

fn wrap_text_chars(mut text: String, wrap_after: i32) -> String {
    if wrap_after <= 0 {
        return text;
    }
    let mut line_start = 0usize;
    let mut last_space: Option<usize> = None;
    let mut chars = 0i32;
    let mut pos = 0usize;

    while pos < text.len() {
        if text[pos..].starts_with("\\N") {
            pos += 2;
            line_start = pos;
            last_space = None;
            chars = 0;
            continue;
        }
        if text.as_bytes()[pos] == b'\n' {
            pos += 1;
            line_start = pos;
            last_space = None;
            chars = 0;
            continue;
        }
        let ch = text[pos..].chars().next().unwrap();
        let ch_len = ch.len_utf8();
        if ch.is_ascii_whitespace() {
            last_space = Some(pos);
        }
        chars += 1;
        if chars >= wrap_after && pos + ch_len < text.len() {
            let break_pos = match last_space {
                Some(sp) if sp > line_start => sp,
                _ => pos + ch_len,
            };
            let replace_len = if last_space == Some(break_pos) { 1 } else { 0 };
            text.replace_range(break_pos..break_pos + replace_len, "\\N");
            pos = break_pos + 2;
            line_start = pos;
            last_space = None;
            chars = 0;
            continue;
        }
        pos += ch_len;
    }
    text
}

fn plain_lyric_text(line: &AssDialogue, cfg: &LyricScrollConfig) -> String {
    let raw = if cfg.strip_tags {
        line.get_stripped_text()
    } else {
        clean_motion_conflicts(&line.text)
    };
    if cfg.preserve_line_breaks {
        wrap_text_chars(
            collapse_spaces_preserving_line_breaks(&normalize_line_breaks(&raw)),
            cfg.wrap_after,
        )
    } else {
        let flat = raw
            .replace("\r\n", " ")
            .replace('\r', " ")
            .replace('\n', " ")
            .replace("\\N", " ")
            .replace("\\n", " ");
        wrap_text_chars(collapse_spaces(&flat), cfg.wrap_after)
    }
}

fn escape_ass_text(text: &str) -> String {
    let filtered: String = text.chars().filter(|&c| c != '{' && c != '}').collect();
    filtered.replace("\r\n", "\\N").replace('\n', "\\N")
}

fn is_generated_line(line: &AssDialogue) -> bool {
    line.effect == LYRIC_SCROLL_GENERATED || line.text.contains(LYRIC_SCROLL_MARKER)
}

#[derive(Debug, Clone)]
struct LyricSourceLine {
    start: i32,
    end: i32,
    style: String,
    text: String,
    template: AssDialogue,
}

#[derive(Debug, Clone)]
struct LyricRow {
    start: i32,
    end: i32,
    primary: String,
    secondary: String,
    template: AssDialogue,
}

#[derive(Debug, Clone)]
struct CreditRow {
    start: i32,
    end: i32,
    text: String,
    template: AssDialogue,
}

fn most_common_style_except(counts: &BTreeMap<String, usize>, excluded: &str) -> String {
    counts
        .iter()
        .filter(|(k, _)| k.as_str() != excluded)
        .max_by(|(ka, va), (kb, vb)| va.cmp(vb).then_with(|| kb.cmp(ka)))
        .map(|(k, _)| k.clone())
        .unwrap_or_default()
}

fn choose_style(
    styles_seen: &BTreeSet<String>,
    counts: &BTreeMap<String, usize>,
    configured: &str,
    preferred: &[&str],
    excluded: &str,
) -> String {
    if !configured.is_empty() && configured != excluded && styles_seen.contains(configured) {
        return configured.to_string();
    }
    for &p in preferred {
        if p != excluded && styles_seen.contains(p) {
            return p.to_string();
        }
    }
    most_common_style_except(counts, excluded)
}

fn timing_match_score(primary: &LyricSourceLine, secondary: &LyricSourceLine) -> i32 {
    let overlap = primary.end.min(secondary.end) - primary.start.max(secondary.start);
    let start_delta = (primary.start - secondary.start).abs();
    let end_delta = (primary.end - secondary.end).abs();
    if overlap > 0 {
        1_000_000 + overlap - start_delta / 4 - end_delta / 8
    } else if start_delta <= 750 {
        100_000 - start_delta - end_delta / 4
    } else {
        -1
    }
}

fn best_secondary_match<'a>(
    primary: &LyricSourceLine,
    lines: &'a [LyricSourceLine],
    secondary_style: &str,
) -> Option<&'a LyricSourceLine> {
    let mut best: Option<&LyricSourceLine> = None;
    let mut best_score = -1;
    for line in lines {
        if line.style != secondary_style {
            continue;
        }
        let score = timing_match_score(primary, line);
        if score > best_score {
            best = Some(line);
            best_score = score;
        }
    }
    best
}

fn normalize_row_end_times(rows: &mut [LyricRow], default_duration_ms: i32) {
    let len = rows.len();
    for i in 0..len {
        let next_start = if i + 1 < len {
            rows[i + 1].start
        } else {
            rows[i].start + default_duration_ms
        };
        if rows[i].end <= rows[i].start {
            rows[i].end = next_start;
        }
        rows[i].end = rows[i].end.max(rows[i].start + 250).min(next_start);
    }
}

fn lerp(left: f64, right: f64, progress: f64) -> f64 {
    left + (right - left) * progress
}

/// Cubic-out easing function: `1 - (1 - t)^3`.
pub fn ease_out_cubic(value: f64) -> f64 {
    let v = value.clamp(0.0, 1.0);
    1.0 - (1.0 - v).powi(3)
}

fn interpolate_points(points: &[(f64, f64)], value: f64) -> f64 {
    let v = value.abs();
    if v <= points[0].0 {
        return points[0].1;
    }
    for w in points.windows(2) {
        let (x0, y0) = w[0];
        let (x1, y1) = w[1];
        if v <= x1 {
            return lerp(y0, y1, (v - x0) / (x1 - x0));
        }
    }
    points.last().unwrap().1
}

fn alpha_for_offset(offset: f64, cfg: &LyricScrollConfig) -> i32 {
    let pts = [
        (0.0, cfg.active_alpha as f64),
        (1.0, cfg.inactive_alpha as f64),
        (2.0, 0x92 as f64),
        (3.0, 0xC0 as f64),
        (4.0, 0xE0 as f64),
    ];
    interpolate_points(&pts, offset).round() as i32
}

fn scale_for_offset(offset: f64) -> f64 {
    let pts = [(0.0, 100.0), (1.0, 78.0), (2.0, 64.0), (3.0, 54.0), (4.0, 50.0)];
    interpolate_points(&pts, offset)
}

fn color_for_offset(offset: f64) -> String {
    let pts = [(0.0, 255.0), (1.0, 216.0), (4.0, 190.0)];
    let gray = (interpolate_points(&pts, offset).round() as i32).clamp(0, 255);
    format!("&H{gray:02X}{gray:02X}{gray:02X}&")
}

fn split_transition(start: i32, end: i32, motion_steps: i32) -> Vec<(i32, i32, f64, f64)> {
    let duration = end - start;
    if duration <= 0 {
        return Vec::new();
    }
    let steps = motion_steps.min((duration / 15).max(1)).max(1);
    let mut spans = Vec::with_capacity(steps as usize);
    let mut previous = start;
    for i in 0..steps {
        let current = start + ((duration as f64) * (i as f64 + 1.0) / steps as f64).round() as i32;
        if current <= previous {
            continue;
        }
        let sp = ease_out_cubic(i as f64 / steps as f64);
        let ep = ease_out_cubic((i as f64 + 1.0) / steps as f64);
        spans.push((previous, current, sp, ep));
        previous = current;
    }
    spans
}

fn lyric_wrap_unit(ch: char) -> f64 {
    if ch.is_ascii_whitespace() {
        0.35
    } else if ch.is_ascii_punctuation() {
        0.45
    } else if (ch as u32) < 0x80 {
        0.58
    } else {
        1.0
    }
}

fn wrap_by_units(mut text: String, max_units: i32) -> String {
    if max_units <= 0 {
        return text;
    }
    let mut line_start = 0usize;
    let mut last_space: Option<usize> = None;
    let mut units = 0.0;
    let mut pos = 0usize;
    while pos < text.len() {
        if text[pos..].starts_with("\\N") {
            pos += 2;
            line_start = pos;
            last_space = None;
            units = 0.0;
            continue;
        }
        if text.as_bytes()[pos] == b'\n' {
            pos += 1;
            line_start = pos;
            last_space = None;
            units = 0.0;
            continue;
        }
        let ch = text[pos..].chars().next().unwrap();
        let ch_len = ch.len_utf8();
        if ch.is_ascii_whitespace() {
            last_space = Some(pos);
        }
        let next_units = units + lyric_wrap_unit(ch);
        if next_units > max_units as f64 && pos > line_start {
            let break_pos = match last_space {
                Some(sp) if sp > line_start => sp,
                _ => pos,
            };
            let replace_len = if last_space == Some(break_pos) { 1 } else { 0 };
            text.replace_range(break_pos..break_pos + replace_len, "\\N");
            pos = break_pos + 2;
            line_start = pos;
            last_space = None;
            units = 0.0;
            continue;
        }
        units = next_units;
        pos += ch_len;
    }
    text
}

fn count_ass_lines(text: &str) -> i32 {
    if text.is_empty() {
        0
    } else {
        text.matches("\\N").count() as i32 + 1
    }
}

struct LyricRenderLayout {
    primary_wrap_units: i32,
    secondary_wrap_units: i32,
    padding: f64,
}

fn make_render_layout(cfg: &LyricScrollConfig, width: i32, height: i32) -> LyricRenderLayout {
    let portrait = height > width;
    let center_distance = (cfg.center_x as f64 - width as f64 / 2.0).abs();
    let region_width = if portrait {
        width as f64 * 0.84
    } else if center_distance > width as f64 * 0.12 {
        width as f64 * 0.46
    } else {
        width as f64 * 0.72
    };
    let primary_wrap_units = ((region_width / (cfg.active_size as f64 * 0.45).max(1.0)).floor() as i32).max(8);
    let secondary_size = ((cfg.active_size as f64 * 72.0 / 165.0).round() as i32).max(6);
    let secondary_wrap_units = ((region_width / (secondary_size as f64 * 0.44).max(1.0)).floor() as i32).max(10);
    let padding = (cfg.line_gap as f64 * 0.18).max(12.0);
    LyricRenderLayout {
        primary_wrap_units,
        secondary_wrap_units,
        padding,
    }
}

fn row_visual_height(
    row: &LyricRow,
    current: bool,
    cfg: &LyricScrollConfig,
    layout: &LyricRenderLayout,
) -> f64 {
    let primary_size = if current { cfg.active_size } else { cfg.inactive_size };
    let secondary_size = if current {
        ((cfg.active_size as f64 * 72.0 / 165.0).round() as i32).max(6)
    } else {
        ((cfg.inactive_size as f64 * 58.0 / 128.0).round() as i32).max(6)
    };
    let p_lines = count_ass_lines(&wrap_by_units(row.primary.clone(), layout.primary_wrap_units)).max(1);
    let s_lines = if row.secondary.is_empty() {
        0
    } else {
        count_ass_lines(&wrap_by_units(row.secondary.clone(), layout.secondary_wrap_units)).max(1)
    };
    let mut h = p_lines as f64 * primary_size as f64 * 1.08;
    if s_lines > 0 {
        h += primary_size as f64 * 0.18 + s_lines as f64 * secondary_size as f64 * 1.05;
    }
    h + cfg.outline_size as f64 * 2.0
}

fn center_distance_between(
    first_h: f64,
    second_h: f64,
    cfg: &LyricScrollConfig,
    layout: &LyricRenderLayout,
) -> f64 {
    (cfg.line_gap as f64).max(first_h / 2.0 + second_h / 2.0 + layout.padding)
}

fn row_center_y(
    rows: &[LyricRow],
    active_index: usize,
    row_index: usize,
    center: i32,
    cfg: &LyricScrollConfig,
    layout: &LyricRenderLayout,
) -> f64 {
    if row_index == active_index {
        return center as f64;
    }
    let mut y = center as f64;
    let mut prev_h = row_visual_height(&rows[active_index], true, cfg, layout);
    if row_index > active_index {
        for r in &rows[active_index + 1..=row_index] {
            let h = row_visual_height(r, false, cfg, layout);
            y += center_distance_between(prev_h, h, cfg, layout);
            prev_h = h;
        }
    } else {
        for r in rows[row_index..active_index].iter().rev() {
            let h = row_visual_height(r, false, cfg, layout);
            y -= center_distance_between(prev_h, h, cfg, layout);
            prev_h = h;
        }
    }
    y
}

fn build_body(
    row: &LyricRow,
    current: bool,
    cfg: &LyricScrollConfig,
    layout: &LyricRenderLayout,
) -> String {
    let format_row = |t: String| -> String {
        if cfg.strip_tags {
            escape_ass_text(&t)
        } else {
            normalize_line_breaks(&t)
        }
    };
    let primary = format_row(wrap_by_units(row.primary.clone(), layout.primary_wrap_units));
    let secondary = format_row(wrap_by_units(
        row.secondary.clone(),
        layout.secondary_wrap_units,
    ));
    let align = lyric_ass_alignment(cfg);
    let primary_font = clean_ass_tag_value(if current {
        font_or_default(&cfg.active_primary_font, DEFAULT_ACTIVE_PRIMARY_FONT)
    } else {
        font_or_default(&cfg.inactive_primary_font, DEFAULT_INACTIVE_PRIMARY_FONT)
    });
    let secondary_font = clean_ass_tag_value(if current {
        font_or_default(&cfg.active_secondary_font, DEFAULT_ACTIVE_SECONDARY_FONT)
    } else {
        font_or_default(
            &cfg.inactive_secondary_font,
            DEFAULT_INACTIVE_SECONDARY_FONT,
        )
    });

    if current {
        let mut body = format!("{{\\an{align}\\blur0.5\\fsp0\\fn{primary_font}}}{primary}");
        if !secondary.is_empty() {
            let sec_sz = ((cfg.active_size as f64 * 72.0 / 165.0).round() as i32).max(6);
            body.push_str(&format!(
                "\\N{{\\fn{secondary_font}\\fs{sec_sz}\\alpha&H42&}}{secondary}"
            ));
        }
        body
    } else {
        let mut body = format!("{{\\an{align}\\blur1\\fsp0\\fn{primary_font}}}{primary}");
        if !secondary.is_empty() {
            let sec_sz = ((cfg.inactive_size as f64 * 58.0 / 128.0).round() as i32).max(6);
            body.push_str(&format!(
                "\\N{{\\fn{secondary_font}\\fs{sec_sz}\\alpha&H78&}}{secondary}"
            ));
        }
        body
    }
}

#[allow(clippy::too_many_arguments)]
fn upsert_scroll_style(
    file: &mut AssFile,
    name: &str,
    font: &str,
    size: i32,
    primary: &str,
    margin: i32,
    outline: i32,
    shadow: i32,
    outline_color: &str,
    alignment: i32,
) {
    let style = if let Some(existing) = file.get_style_mut(name) {
        existing
    } else {
        let mut s = AssStyle::default();
        s.name = name.to_string();
        file.styles.push(s);
        file.styles.last_mut().unwrap()
    };

    style.font = if font.is_empty() {
        "Arial".to_string()
    } else {
        font.to_string()
    };
    style.fontsize = size as f64;
    style.primary = Color::parse(primary).unwrap_or_else(|_| Color::rgb(255, 255, 255));
    style.secondary = Color::parse("&H000000FF").unwrap_or_else(|_| Color::rgb(255, 0, 0));
    style.outline = Color::parse(outline_color).unwrap_or_else(|_| Color::rgb(0, 0, 0));
    style.shadow = Color::rgb(0, 0, 0);
    style.bold = false;
    style.italic = false;
    style.underline = false;
    style.strikeout = false;
    style.scalex = 100.0;
    style.scaley = 100.0;
    style.spacing = 0.0;
    style.angle = 0.0;
    style.borderstyle = 1;
    style.outline_w = outline as f64;
    style.shadow_w = shadow as f64;
    style.alignment = alignment;
    style.margin = [margin, margin, 0];
    style.encoding = 1;
    style.update_data();
}

/// Build a live style & sample text preview snapshot without mutating `file`.
pub fn build_lyric_scroll_preview(
    file: &AssFile,
    selection: Option<&BTreeSet<usize>>,
    config: &LyricScrollConfig,
) -> LyricScrollPreviewSnapshot {
    let res = resolve_scroll_resolution(file, config);
    let layout = resolve_layout_settings(config.clone(), res);
    let preview_scale = 560.0 / res.target_width.max(1) as f64;

    let make_style = |current: bool| -> AssStyle {
        let src_sz = if current {
            layout.active_size
        } else {
            layout.inactive_size
        };
        let mut s = AssStyle::default();
        s.font = if current {
            font_or_default(&layout.active_primary_font, DEFAULT_ACTIVE_PRIMARY_FONT).to_string()
        } else {
            font_or_default(&layout.inactive_primary_font, DEFAULT_INACTIVE_PRIMARY_FONT)
                .to_string()
        };
        s.fontsize = ((src_sz as f64 * preview_scale * 1.2).round() as i32).clamp(10, 44) as f64;
        s.primary = Color::parse(if current {
            &layout.active_color
        } else {
            &layout.inactive_color
        })
        .unwrap_or_else(|_| Color::rgb(255, 255, 255));
        s.outline = Color::parse(&layout.outline_color).unwrap_or_else(|_| Color::rgb(0, 0, 0));
        s.bold = current;
        s.outline_w =
            ((layout.outline_size as f64 * preview_scale * 1.2).round() as i32).clamp(0, 6) as f64;
        s.shadow_w =
            ((layout.shadow_size as f64 * preview_scale * 1.2).round() as i32).clamp(0, 6) as f64;
        s.alignment = lyric_ass_alignment(&layout);
        s.update_data();
        s
    };

    let mut samples = Vec::new();
    let push_sample = |samples: &mut Vec<String>, line: &AssDialogue| {
        let t = plain_lyric_text(line, &layout);
        let formatted = if layout.strip_tags {
            escape_ass_text(&t)
        } else {
            normalize_line_breaks(&t)
        };
        if !formatted.is_empty() {
            samples.push(formatted);
        }
    };
    if let Some(sel) = selection {
        for &idx in sel {
            if let Some(line) = file.events.get(idx) {
                push_sample(&mut samples, line);
                if samples.len() >= 2 {
                    break;
                }
            }
        }
    }
    for line in &file.events {
        if samples.len() >= 2 {
            break;
        }
        if !line.comment && !is_generated_line(line) {
            push_sample(&mut samples, line);
        }
    }

    let active_text = samples
        .first()
        .cloned()
        .unwrap_or_else(|| "Current lyric line\\NTranslated line".to_string());
    let inactive_text = samples
        .get(1)
        .or_else(|| samples.first())
        .cloned()
        .unwrap_or_else(|| "Nearby lyric line\\NTranslated line".to_string());

    LyricScrollPreviewSnapshot {
        active_style: make_style(true),
        inactive_style: make_style(false),
        active_text,
        inactive_text,
        target_width: res.target_width,
        target_height: res.target_height,
    }
}

/// Generate scrolling lyric lines in `file` according to `config`.
pub fn generate_lyric_scroll(
    file: &mut AssFile,
    selection: Option<&BTreeSet<usize>>,
    config: &LyricScrollConfig,
) -> LyricScrollReport {
    let mut report = LyricScrollReport::default();

    // Collect source line indices before clearing previous generated lines
    let mut source_ids: BTreeSet<i32> = BTreeSet::new();
    let mut sources: Vec<AssDialogue> = Vec::new();
    match config.scope {
        LyricScrollScope::Selected => {
            if let Some(sel) = selection {
                for &idx in sel {
                    if let Some(line) = file.events.get(idx) {
                        if !is_generated_line(line) && !line.get_stripped_text().trim().is_empty() {
                            source_ids.insert(line.id);
                            sources.push(line.clone());
                        }
                    }
                }
            }
        }
        LyricScrollScope::All => {
            for line in &file.events {
                if (!line.comment || line.effect == LYRIC_SCROLL_SOURCE)
                    && !is_generated_line(line)
                    && !line.get_stripped_text().trim().is_empty()
                {
                    source_ids.insert(line.id);
                    sources.push(line.clone());
                }
            }
        }
    }

    if config.clear_previous {
        let before = file.events.len();
        file.events.retain(|line| !is_generated_line(line));
        report.removed_previous = before - file.events.len();
    }

    report.source_lines = sources.len();
    if sources.is_empty() {
        file.reindex_rows();
        return report;
    }

    // Group into primary/secondary lyric rows and credit rows
    let mut styles_seen = BTreeSet::new();
    let mut style_counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut lyric_lines = Vec::new();
    let mut credits = Vec::new();
    const CREDIT_STYLE: &str = "制作人员";

    for line in &sources {
        let text = plain_lyric_text(line, config);
        if text.is_empty() {
            continue;
        }
        styles_seen.insert(line.style.clone());
        if line.style == CREDIT_STYLE {
            credits.push(CreditRow {
                start: line.start.ms(),
                end: line.end.ms(),
                text,
                template: line.clone(),
            });
            continue;
        }
        *style_counts.entry(line.style.clone()).or_insert(0) += 1;
        lyric_lines.push(LyricSourceLine {
            start: line.start.ms(),
            end: line.end.ms(),
            style: line.style.clone(),
            text,
            template: line.clone(),
        });
    }

    lyric_lines.sort_by(|a, b| (a.start, a.end, &a.style).cmp(&(b.start, b.end, &b.style)));

    let (primary_style, secondary_style) = match config.language_mode {
        LyricScrollLanguageMode::Single => (
            choose_style(
                &styles_seen,
                &style_counts,
                &config.single_style,
                &["中", "中文", "Chinese", "CHS", "zh"],
                "",
            ),
            String::new(),
        ),
        LyricScrollLanguageMode::Bilingual => {
            let p = choose_style(
                &styles_seen,
                &style_counts,
                &config.primary_style,
                &["中", "中文", "Chinese", "CHS", "zh"],
                "",
            );
            let s = choose_style(
                &styles_seen,
                &style_counts,
                &config.secondary_style,
                &[
                    "英", "英文", "English", "ENG", "EN", "日", "日文", "日语", "Japanese", "JP",
                    "罗马音", "Romaji", "原文", "Original",
                ],
                &p,
            );
            (p, s)
        }
    };

    report.primary_style = primary_style.clone();
    report.secondary_style = secondary_style.clone();

    let mut rows = Vec::new();
    if !primary_style.is_empty() {
        for primary in &lyric_lines {
            if primary.style != primary_style {
                continue;
            }
            let secondary = if config.language_mode == LyricScrollLanguageMode::Bilingual
                && !secondary_style.is_empty()
            {
                best_secondary_match(primary, &lyric_lines, &secondary_style)
                    .map(|m| m.text.clone())
                    .unwrap_or_default()
            } else {
                String::new()
            };
            rows.push(LyricRow {
                start: primary.start,
                end: primary.end,
                primary: primary.text.clone(),
                secondary,
                template: primary.template.clone(),
            });
        }
    }
    normalize_row_end_times(&mut rows, 3500);

    report.lyric_rows = rows.len();
    report.credit_rows = credits.len();
    if rows.is_empty() && credits.is_empty() {
        file.reindex_rows();
        return report;
    }

    let res = resolve_scroll_resolution(file, config);
    if res.target_width != res.script_width || res.target_height != res.script_height {
        file.set_script_info("PlayResX", &res.target_width.to_string());
        file.set_script_info("PlayResY", &res.target_height.to_string());
    }
    let layout_cfg = resolve_layout_settings(config.clone(), res);
    let align = lyric_ass_alignment(&layout_cfg);

    let active_font = font_or_default(&layout_cfg.active_primary_font, DEFAULT_ACTIVE_PRIMARY_FONT);
    let inactive_font = font_or_default(
        &layout_cfg.inactive_primary_font,
        DEFAULT_INACTIVE_PRIMARY_FONT,
    );
    upsert_scroll_style(
        file,
        "ScrollCurrent",
        active_font,
        layout_cfg.active_size,
        &layout_cfg.active_color,
        layout_cfg.margin_lr,
        layout_cfg.outline_size,
        layout_cfg.shadow_size,
        &layout_cfg.outline_color,
        align,
    );
    upsert_scroll_style(
        file,
        "ScrollDim",
        inactive_font,
        layout_cfg.inactive_size,
        &layout_cfg.inactive_color,
        layout_cfg.margin_lr,
        layout_cfg.outline_size,
        layout_cfg.shadow_size,
        &layout_cfg.outline_color,
        align,
    );
    let credit_size = ((layout_cfg.active_size as f64 * 120.0 / 165.0).round() as i32).max(18);
    upsert_scroll_style(
        file,
        "ScrollCredit",
        active_font,
        credit_size,
        &layout_cfg.active_color,
        layout_cfg.margin_lr,
        layout_cfg.outline_size,
        layout_cfg.shadow_size,
        &layout_cfg.outline_color,
        align,
    );

    let width = res.target_width;
    let height = res.target_height;
    let x = if layout_cfg.center_x > 0 {
        layout_cfg.center_x
    } else {
        width / 2
    };
    let center = if layout_cfg.center_y > 0 {
        layout_cfg.center_y
    } else {
        height / 2
    };
    let window = layout_cfg.visible_lines.clamp(0, 8);
    let motion_steps = 28;
    let render_layout = make_render_layout(&layout_cfg, width, height);

    let mut generated_events: Vec<AssDialogue> = Vec::new();
    let mut push_generated = |base: &AssDialogue,
                              layer: i32,
                              start: i32,
                              end: i32,
                              style: &str,
                              text: String| {
        if end <= start {
            return;
        }
        let mut d = base.duplicate();
        d.comment = false;
        d.layer = layer;
        d.start = Time::new(start);
        d.end = Time::new(end);
        d.style = style.to_string();
        d.effect = LYRIC_SCROLL_GENERATED.to_string();
        d.margin = [0, 0, 0];
        d.text = format!("{LYRIC_SCROLL_MARKER}{text}");
        generated_events.push(d);
    };

    for credit in &credits {
        let text = escape_ass_text(&credit.text.replace("\\N", " / "));
        let y = (height as f64 * 0.176).round() as i32;
        push_generated(
            &credit.template,
            layout_cfg.layer + 2,
            credit.start,
            credit.end,
            "ScrollCredit",
            format!("{{\\an{align}\\pos({x},{y})\\alpha&H20&}}{text}"),
        );
    }

    for active_index in 0..rows.len() {
        let row = &rows[active_index];
        let start = row.start;
        let end = if active_index + 1 < rows.len() {
            rows[active_index + 1].start
        } else {
            row.end
        }
        .max(start + 250);
        let transition_end = if layout_cfg.animate && active_index > 0 {
            end.min(start + layout_cfg.transition_ms.max(0))
        } else {
            start
        };

        let t_start_row = (active_index as i32 - window - 1).max(0) as usize;
        let t_end_row = (active_index as i32 + window + 1).min(rows.len() as i32) as usize;
        for (span_start, span_end, start_prog, end_prog) in
            split_transition(start, transition_end, motion_steps)
        {
            for row_index in t_start_row..t_end_row {
                let target_offset = row_index as i32 - active_index as i32;
                let prev_active = active_index as i32 - 1;
                let prev_offset = row_index as i32 - prev_active;
                let was_visible = prev_active >= 0 && prev_offset.abs() <= window;
                let is_visible = target_offset.abs() <= window;
                if !was_visible && !is_visible {
                    continue;
                }

                let visible_target_y =
                    row_center_y(&rows, active_index, row_index, center, &layout_cfg, &render_layout);
                let start_y = if was_visible {
                    row_center_y(
                        &rows,
                        prev_active as usize,
                        row_index,
                        center,
                        &layout_cfg,
                        &render_layout,
                    )
                } else {
                    visible_target_y
                        + if target_offset >= 0 {
                            layout_cfg.line_gap as f64
                        } else {
                            -(layout_cfg.line_gap as f64)
                        }
                };
                let target_y = if is_visible {
                    visible_target_y
                } else {
                    start_y
                        + if target_offset < prev_offset {
                            -(layout_cfg.line_gap as f64)
                        } else {
                            layout_cfg.line_gap as f64
                        }
                };

                let start_off = if was_visible {
                    prev_offset
                } else {
                    target_offset + if target_offset >= 0 { 1 } else { -1 }
                };
                let end_off = if is_visible {
                    target_offset
                } else {
                    prev_offset + if target_offset < prev_offset { -1 } else { 1 }
                };

                let s_off = lerp(start_off as f64, target_offset as f64, start_prog);
                let e_off = lerp(start_off as f64, end_off as f64, end_prog);
                let current = is_visible && target_offset == 0;
                let y0 = lerp(start_y, target_y, start_prog).round() as i32;
                let y1 = lerp(start_y, target_y, end_prog).round() as i32;
                let sc0 = scale_for_offset(s_off);
                let sc1 = scale_for_offset(e_off);
                let a0 = alpha_for_offset(s_off, &layout_cfg).clamp(0, 255);
                let a1 = alpha_for_offset(e_off, &layout_cfg).clamp(0, 255);
                let c0 = color_for_offset(s_off);
                let c1 = color_for_offset(e_off);
                let dur = (span_end - span_start).max(1);
                let tags = format!(
                    "{{\\an{align}\\q2\\move({x},{y0},{x},{y1})\\alpha&H{a0:02X}&\\1c{c0}\\fscx{sc0:.1}\\fscy{sc0:.1}\\t(0,{dur},1.0,\\alpha&H{a1:02X}&\\1c{c1}\\fscx{sc1:.1}\\fscy{sc1:.1})}}"
                );
                let body = build_body(&rows[row_index], current, &layout_cfg, &render_layout);
                push_generated(
                    &rows[row_index].template,
                    if current {
                        layout_cfg.layer
                    } else {
                        (layout_cfg.layer - 1).max(0)
                    },
                    span_start,
                    span_end,
                    if current { "ScrollCurrent" } else { "ScrollDim" },
                    format!("{tags}{body}"),
                );
            }
        }

        let hold_start = if transition_end > start {
            transition_end
        } else {
            start
        };
        if hold_start >= end {
            continue;
        }
        let vis_start = (active_index as i32 - window).max(0) as usize;
        let vis_end = (active_index as i32 + window + 1).min(rows.len() as i32) as usize;
        for row_index in vis_start..vis_end {
            let offset = row_index as i32 - active_index as i32;
            let current = offset == 0;
            let y = row_center_y(
                &rows,
                active_index,
                row_index,
                center,
                &layout_cfg,
                &render_layout,
            )
            .round() as i32;
            let sc = scale_for_offset(offset as f64);
            let alpha = alpha_for_offset(offset as f64, &layout_cfg).clamp(0, 255);
            let col = color_for_offset(offset as f64);
            let tags = format!(
                "{{\\an{align}\\q2\\pos({x},{y})\\alpha&H{alpha:02X}&\\1c{col}\\fscx{sc:.1}\\fscy{sc:.1}}}"
            );
            let body = build_body(&rows[row_index], current, &layout_cfg, &render_layout);
            push_generated(
                &rows[row_index].template,
                if current {
                    layout_cfg.layer
                } else {
                    (layout_cfg.layer - 1).max(0)
                },
                hold_start,
                end,
                if current { "ScrollCurrent" } else { "ScrollDim" },
                format!("{tags}{body}"),
            );
        }
    }

    report.generated_lines = generated_events.len();
    file.events.extend(generated_events);

    match config.source_action {
        LyricScrollSourceAction::CommentHide => {
            for line in &mut file.events {
                if source_ids.contains(&line.id) {
                    line.comment = true;
                    line.effect = LYRIC_SCROLL_SOURCE.to_string();
                }
            }
        }
        LyricScrollSourceAction::Delete => {
            file.events.retain(|line| !source_ids.contains(&line.id));
        }
        LyricScrollSourceAction::Keep => {
            for line in &mut file.events {
                if source_ids.contains(&line.id) && line.effect == LYRIC_SCROLL_SOURCE {
                    line.comment = false;
                }
            }
        }
    }

    file.reindex_rows();
    report
}
