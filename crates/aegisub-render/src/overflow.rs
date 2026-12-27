//! Subtitle overflow detection (Mode 0: Rendered Width fast + exact paths; Mode 1: Character Limit).
//!
//! Faithful port of upstream `src/subtitle_overflow.h` and `src/subtitle_overflow.cpp`.

use std::fmt::Write as _;
use std::num::NonZeroUsize;

use aegisub_ass::{AssDialogue, AssFile, AssStyle};
use lru::LruCache;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

use crate::provider::{PureRustSubtitlesProvider, RenderedBounds, SubtitlesProvider};

/// Maximum entries in each per-line overflow result LRU cache.
pub const MAX_RESULT_CACHE_ENTRIES: usize = 512;
/// Maximum distinct font configurations cached in the glyph-width cache.
pub const MAX_FONT_CACHE_ENTRIES: usize = 128;
/// Maximum distinct character widths cached per font configuration.
pub const MAX_CHARS_PER_FONT: usize = 1024;

/// Overflow checking mode.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum OverflowMode {
    /// Mode 0: Check rendered video width & auto-wrap bounds.
    #[default]
    RenderedWidth = 0,
    /// Mode 1: Check UTF-8 character count per visual line.
    CharacterLimit = 1,
}

/// A UTF-8 byte range within dialogue text that overflows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct OverflowRange {
    /// Start UTF-8 byte offset in the dialogue text.
    pub start: usize,
    /// Length in UTF-8 bytes.
    pub length: usize,
}

/// Result of checking a dialogue line for subtitle overflow.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OverflowResult {
    /// `true` if the line overflows in the active mode.
    pub overflows: bool,
    /// Merged UTF-8 byte ranges to highlight in the editor.
    pub ranges: Vec<OverflowRange>,
    /// `true` if rendered pixels touch or extend past the video frame edges.
    pub outside_video: bool,
    /// `true` if the line auto-wraps across margins / extra vertical bands.
    pub auto_wrapped: bool,
}

/// Configuration for [`SubtitleOverflowChecker`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct OverflowConfig {
    pub enabled: bool,
    pub mode: OverflowMode,
    pub character_limit: usize,
}

impl Default for OverflowConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            mode: OverflowMode::RenderedWidth,
            character_limit: 42,
        }
    }
}

#[derive(Debug, Clone)]
struct CachedOverflowEntry {
    text: String,
    signature: String,
    result: OverflowResult,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct FontCacheKey {
    font: String,
    pixel_size: u64,
    bold: bool,
    italic: bool,
}

/// Stateful subtitle overflow detector with separated 512-entry fast/exact LRU caches
/// and a 128x1024 per-font character width cache.
pub struct SubtitleOverflowChecker {
    config: OverflowConfig,
    cache_generation: u64,
    fast_cache: Mutex<LruCache<i32, CachedOverflowEntry>>,
    exact_cache: Mutex<LruCache<i32, CachedOverflowEntry>>,
    char_width_cache: Mutex<LruCache<FontCacheKey, LruCache<String, f64>>>,
}

impl Default for SubtitleOverflowChecker {
    fn default() -> Self {
        Self::new(OverflowConfig::default())
    }
}

impl SubtitleOverflowChecker {
    /// Create a new overflow checker with the given configuration.
    pub fn new(config: OverflowConfig) -> Self {
        Self {
            config,
            cache_generation: 0,
            fast_cache: Mutex::new(LruCache::new(
                NonZeroUsize::new(MAX_RESULT_CACHE_ENTRIES).expect("non-zero cache capacity"),
            )),
            exact_cache: Mutex::new(LruCache::new(
                NonZeroUsize::new(MAX_RESULT_CACHE_ENTRIES).expect("non-zero cache capacity"),
            )),
            char_width_cache: Mutex::new(LruCache::new(
                NonZeroUsize::new(MAX_FONT_CACHE_ENTRIES).expect("non-zero font cache capacity"),
            )),
        }
    }

    /// Return the current configuration.
    #[inline]
    pub fn config(&self) -> OverflowConfig {
        self.config
    }

    /// Update configuration; clears cached results when settings change.
    pub fn set_config(&mut self, config: OverflowConfig) {
        if self.config != config {
            self.config = config;
            self.invalidate_all();
        }
    }

    /// Evict a single line from both the fast and exact caches.
    pub fn invalidate_line(&self, line_id: i32) {
        self.fast_cache.lock().pop(&line_id);
        self.exact_cache.lock().pop(&line_id);
    }

    /// Evict a single line from the exact cache only.
    pub fn invalidate_exact_line(&self, line_id: i32) {
        self.exact_cache.lock().pop(&line_id);
    }

    /// Increment the global cache generation and clear all fast, exact, and char-width caches.
    pub fn invalidate_all(&mut self) {
        self.cache_generation = self.cache_generation.wrapping_add(1);
        self.fast_cache.lock().clear();
        self.exact_cache.lock().clear();
        self.char_width_cache.lock().clear();
    }

    /// Number of entries currently stored in the fast LRU cache.
    pub fn fast_cache_len(&self) -> usize {
        self.fast_cache.lock().len()
    }

    /// Number of entries currently stored in the exact LRU cache.
    pub fn exact_cache_len(&self) -> usize {
        self.exact_cache.lock().len()
    }

    /// Mode 1 (Character Limit): counts UTF-8 codepoints per `\N`/`\n` visual line ignoring `{...}`.
    /// `\h` counts as 1 character with byte length 2.
    pub fn check_character_limit(&self, line: &AssDialogue, text: &str) -> OverflowResult {
        let mut result = OverflowResult::default();
        if !self.config.enabled || line.comment || self.config.character_limit == 0 {
            return result;
        }

        let limit = self.config.character_limit;
        let bytes = text.as_bytes();
        let mut count = 0usize;
        let mut in_override = false;
        let mut pos = 0usize;

        while pos < bytes.len() {
            if bytes[pos] == b'{' {
                in_override = true;
                pos += 1;
                continue;
            }
            if in_override {
                if bytes[pos] == b'}' {
                    in_override = false;
                }
                pos += 1;
                continue;
            }

            if bytes[pos] == b'\\' && pos + 1 < bytes.len() {
                let cmd = bytes[pos + 1];
                if cmd == b'N' || cmd == b'n' {
                    count = 0;
                    pos += 2;
                    continue;
                }
                if cmd == b'h' {
                    count += 1;
                    if count > limit {
                        result.overflows = true;
                        add_range(&mut result, pos, 2);
                    }
                    pos += 2;
                    continue;
                }
            }

            let ch = text[pos..].chars().next().unwrap();
            let ch_len = ch.len_utf8();
            count += 1;
            if count > limit {
                result.overflows = true;
                add_range(&mut result, pos, ch_len);
            }
            pos += ch_len;
        }

        if result.overflows && result.ranges.is_empty() && !text.is_empty() {
            result.ranges.push(OverflowRange {
                start: 0,
                length: text.len(),
            });
        }

        result
    }

    /// Fast keystroke-time check (Mode 1 character limit, or Mode 0 single-pass width measurement).
    ///
    /// Uses the 512-entry `fast_cache` and 128x1024 `char_width_cache`.
    pub fn check_text(
        &self,
        file: &AssFile,
        line: &AssDialogue,
        text: &str,
        video_width: u32,
        video_height: u32,
        provider: &dyn SubtitlesProvider,
    ) -> OverflowResult {
        if !self.config.enabled || line.comment {
            return OverflowResult::default();
        }
        if self.config.mode == OverflowMode::CharacterLimit {
            return self.check_character_limit(line, text);
        }
        if video_width == 0 || video_height == 0 {
            return OverflowResult::default();
        }

        let signature = self.cache_signature(file, line, video_width, video_height);
        if let Some(cached) = cache_hit(&self.fast_cache, line.id, text, &signature) {
            return cached;
        }

        let result = self.measure_fast(file, line, text, video_width, video_height, provider, true);
        cache_store(&self.fast_cache, line.id, text, &signature, &result);
        result
    }

    /// Incrementally refine visible lines without replacing the video provider's script.
    /// Pass a shared per-frame budget of zero while playing or editing. Cached exact
    /// results are still returned immediately and never consume the budget.
    pub fn check_visible_line(
        &self,
        file: &AssFile,
        line: &AssDialogue,
        resolution: (u32, u32),
        provider: &PureRustSubtitlesProvider,
        budget: &mut usize,
    ) -> OverflowResult {
        let (w, h) = resolution;
        if !self.config.enabled || line.comment || line.text.is_empty() {
            return OverflowResult::default();
        }
        if self.config.mode == OverflowMode::CharacterLimit {
            return self.check_character_limit(line, &line.text);
        }
        if w == 0 || h == 0 {
            return OverflowResult::default();
        }

        let signature = self.cache_signature(file, line, w, h);
        if let Some(cached) = cache_hit(&self.exact_cache, line.id, &line.text, &signature) {
            return cached;
        }
        let fast = self.check_text(file, line, &line.text, w, h, provider);
        if *budget == 0 {
            return fast;
        }
        *budget -= 1;
        let exact = Self::probe_bounds(line, &line.text, w, h, |time_ms, nowrap| {
            provider.isolated_bounds(line, time_ms, resolution, nowrap)
        });
        self.store_exact(line.id, &line.text, &signature, fast, exact)
    }

    /// Authoritative rendered-bounds check (Mode 1 character limit, or Mode 0 exact rendered bounds
    /// with `WrapStyle=2` comparison and auto-wrap detection).
    ///
    /// Preserves character-level highlight `ranges` from the fast pass while letting the rendered
    /// bounds make the authoritative overflow decision. Cached in the 512-entry `exact_cache`.
    pub fn check_line_exact(
        &self,
        file: &AssFile,
        line: &AssDialogue,
        text: &str,
        video_width: u32,
        video_height: u32,
        provider: &mut dyn SubtitlesProvider,
    ) -> OverflowResult {
        if !self.config.enabled || line.comment {
            return OverflowResult::default();
        }
        if self.config.mode == OverflowMode::CharacterLimit {
            return self.check_character_limit(line, text);
        }
        if video_width == 0 || video_height == 0 {
            return OverflowResult::default();
        }

        let signature = self.cache_signature(file, line, video_width, video_height);
        if let Some(cached) = cache_hit(&self.exact_cache, line.id, text, &signature) {
            return cached;
        }

        // Reuse or compute provisional character-level ranges from fast pass.
        let result = match cache_hit(&self.fast_cache, line.id, text, &signature) {
            Some(fast) => fast,
            None => self.measure_fast(file, line, text, video_width, video_height, &*provider, true),
        };

        let normal = make_single_line_file(file, line, text, false);
        let mut nowrap = None;
        let exact = Self::probe_bounds(line, text, video_width, video_height, |time_ms, disable_wrap| {
            let script = if disable_wrap {
                &*nowrap.get_or_insert_with(|| make_single_line_file(file, line, text, true))
            } else {
                &normal
            };
            provider.load_subtitles(script, Some(time_ms));
            provider.get_rendered_bounds(time_ms as f64 / 1000.0, video_width, video_height)
        });
        self.store_exact(line.id, text, &signature, result, exact)
    }

    fn store_exact(
        &self,
        id: i32,
        text: &str,
        signature: &str,
        mut result: OverflowResult,
        exact: OverflowResult,
    ) -> OverflowResult {
        result.overflows = exact.overflows;
        result.outside_video = exact.outside_video;
        result.auto_wrapped = exact.auto_wrapped;

        if !result.overflows {
            result.ranges.clear();
        } else if result.ranges.is_empty() && !text.is_empty() {
            result.ranges.push(OverflowRange {
                start: 0,
                length: text.len(),
            });
        }

        cache_store(&self.exact_cache, id, text, signature, &result);
        result
    }

    /// Convenience wrapper checking `line.text` using [`Self::check_line_exact`].
    pub fn check_line(
        &self,
        file: &AssFile,
        line: &AssDialogue,
        video_width: u32,
        video_height: u32,
        provider: &mut dyn SubtitlesProvider,
    ) -> OverflowResult {
        self.check_line_exact(file, line, &line.text, video_width, video_height, provider)
    }

    fn cache_signature(
        &self,
        file: &AssFile,
        line: &AssDialogue,
        video_width: u32,
        video_height: u32,
    ) -> String {
        let (script_w, script_h) = file.get_resolution();
        let default_style = AssStyle::default();
        let style = file.get_style(&line.style).unwrap_or(&default_style);
        let wrap_style = file.get_script_info_as_int("WrapStyle");

        let mut sig = String::with_capacity(192);
        let _ = write!(
            sig,
            "{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},X:{}",
            self.cache_generation,
            script_w,
            script_h,
            video_width,
            video_height,
            wrap_style,
            line.start.ms(),
            line.end.ms(),
            line.layer,
            line.style,
            line.actor,
            line.effect,
            line.margin[0],
            line.margin[1],
            line.margin[2],
            style.font,
            style.fontsize,
            style.scalex,
            style.scaley,
            style.spacing,
            style.outline_w,
            style.shadow_w,
            style.bold as u8,
            style.italic as u8,
            style.underline as u8,
            style.strikeout as u8,
            style.angle,
            style.borderstyle,
            style.alignment,
            style.encoding,
            style.primary.a,
            style.secondary.a,
            style.outline.a,
            style.shadow.a,
            style.margin[0],
            style.margin[1],
            line.extradata_ids.len()
        );
        let _ = write!(sig, ",M2:{}", style.margin[2]);
        for &id in &line.extradata_ids {
            let _ = write!(sig, ",{id}");
        }
        sig
    }

    fn get_cached_raw_char_width(
        &self,
        state: &TextState,
        raw: &str,
        provider: &dyn SubtitlesProvider,
    ) -> f64 {
        let pixel_size = state.fontsize.max(1.0);
        let key = FontCacheKey {
            font: state.font.clone(),
            pixel_size: pixel_size.to_bits(),
            bold: state.bold,
            italic: state.italic,
        };

        {
            let mut cache = self.char_width_cache.lock();
            if let Some(inner) = cache.get_mut(&key) {
                if let Some(&w) = inner.get(raw) {
                    return w;
                }
            }
        }

        let probe_style = make_probe_style(state, pixel_size);
        let (w, _, _, _) = provider.measure_text_extents(&probe_style, raw);

        let mut cache = self.char_width_cache.lock();
        if let Some(inner) = cache.get_mut(&key) {
            inner.put(raw.to_string(), w);
        } else {
            let mut inner = LruCache::new(
                NonZeroUsize::new(MAX_CHARS_PER_FONT).expect("non-zero inner char cache"),
            );
            inner.put(raw.to_string(), w);
            cache.put(key, inner);
        }
        w
    }

    fn measure_char(
        &self,
        state: &TextState,
        raw: &str,
        provider: &dyn SubtitlesProvider,
    ) -> f64 {
        self.get_cached_raw_char_width(state, raw, provider) * state.script_to_video_x * state.scalex / 100.0
    }

    fn measure_run_text(
        &self,
        state: &TextState,
        raw: &str,
        provider: &dyn SubtitlesProvider,
    ) -> f64 {
        if raw.is_empty() {
            return 0.0;
        }
        let probe_style = make_probe_style(state, state.fontsize);
        let (w, _, _, _) = provider.measure_text_extents(&probe_style, raw);
        w * state.script_to_video_x * state.scalex / 100.0
    }

    #[allow(clippy::too_many_arguments)]
    fn measure_fast(
        &self,
        file: &AssFile,
        line: &AssDialogue,
        text: &str,
        video_width: u32,
        video_height: u32,
        provider: &dyn SubtitlesProvider,
        detect_wrap_overflow: bool,
    ) -> OverflowResult {
        let mut result = OverflowResult::default();
        let (script_w, script_h) = file.get_resolution();
        if script_w <= 0 || script_h <= 0 || video_width == 0 || video_height == 0 {
            return result;
        }

        let default_style = AssStyle::default();
        let style = file.get_style(&line.style).unwrap_or(&default_style);
        let scale_x = video_width as f64 / script_w as f64;
        let video_w = video_width as f64;

        let mut base = TextState::from_style(style);
        base.script_to_video_x = scale_x;
        let mut state = base.clone();
        let mut layout = LayoutState {
            alignment: style.alignment,
            positioned: false,
            x: 0.0,
            x2: 0.0,
            has_secondary_x: false,
        };

        let mut segment = MeasuredSegment::default();
        let mut first_char = true;

        let finish_segment = |segment: &mut MeasuredSegment,
                              first_char: &mut bool,
                              layout: &LayoutState,
                              result: &mut OverflowResult| {
            if segment.chars.is_empty() {
                *segment = MeasuredSegment::default();
                *first_char = true;
                return;
            }

            let mut highlight = vec![false; segment.chars.len()];
            let mut check_anchor = |anchor_x: f64| {
                let left = segment_left(anchor_x, layout.alignment, segment.width);
                let wrap_left = line_wrap_left(layout, line, style, scale_x);
                let wrap_right = line_wrap_right(layout, line, style, script_w, scale_x, video_w);
                let wrap_width = (wrap_right - wrap_left).max(0.0);

                let mut bound_left = left;
                let mut bound_right = left + segment.width;
                for ch in &segment.chars {
                    bound_left = bound_left.min(left + ch.left - ch.pad_left);
                    bound_right = bound_right.max(left + ch.right + ch.pad_right);
                }

                let video_overflow = bound_left < 0.0 || bound_right > video_w;
                let wrap_overflow = detect_wrap_overflow
                    && !layout.positioned
                    && wrap_width > 0.0
                    && segment.width > wrap_width * 1.02;

                if !video_overflow && !wrap_overflow {
                    return;
                }

                result.overflows = true;
                if video_overflow {
                    result.outside_video = true;
                }
                if wrap_overflow {
                    result.auto_wrapped = true;
                }

                for (i, ch) in segment.chars.iter().enumerate() {
                    let ch_left = left + ch.left - ch.pad_left;
                    let ch_right = left + ch.right + ch.pad_right;
                    if ch_left < 0.0
                        || ch_right > video_w
                        || (wrap_overflow && (ch_left < wrap_left || ch_right > wrap_right))
                    {
                        highlight[i] = true;
                    }
                }
            };

            check_anchor(line_anchor_x(layout, line, style, script_w, scale_x, false));
            if layout.has_secondary_x && (layout.x2 - layout.x).abs() > f64::EPSILON {
                check_anchor(line_anchor_x(layout, line, style, script_w, scale_x, true));
            }

            for (i, &hl) in highlight.iter().enumerate() {
                if hl {
                    add_range(result, segment.chars[i].start, segment.chars[i].length);
                }
            }

            *segment = MeasuredSegment::default();
            *first_char = true;
        };

        let bytes = text.as_bytes();
        let mut pos = 0usize;
        while pos < bytes.len() {
            if bytes[pos] == b'{' {
                if let Some(rel_end) = text[pos + 1..].find('}') {
                    let end = pos + 1 + rel_end;
                    apply_override_block(&text[pos + 1..end], &mut state, &base, &mut layout, file);
                    pos = end + 1;
                    continue;
                } else {
                    break;
                }
            }

            if bytes[pos] == b'\\' && pos + 1 < bytes.len() {
                let cmd = bytes[pos + 1];
                if cmd == b'N' || cmd == b'n' {
                    finish_segment(&mut segment, &mut first_char, &layout, &mut result);
                    pos += 2;
                    continue;
                }
                if cmd == b'h' {
                    let start = pos;
                    pos += 2;
                    if state.drawing > 0 {
                        continue;
                    }
                    let leading_sp = if first_char {
                        0.0
                    } else {
                        state.spacing * state.script_to_video_x * state.scalex / 100.0
                    };
                    let char_width = self.measure_char(&state, " ", provider);
                    let char_left = segment.width + leading_sp;
                    let char_right = char_left + char_width;
                    let outline = state.outline_w * state.script_to_video_x;
                    let shadow = state.shadow_w * state.script_to_video_x;
                    segment.chars.push(MeasuredChar {
                        start,
                        length: 2,
                        left: char_left,
                        right: char_right,
                        pad_left: outline + (-shadow).max(0.0),
                        pad_right: outline + shadow.max(0.0),
                    });
                    segment.width = char_right;
                    first_char = false;
                    continue;
                }
            }

            let start = pos;
            while pos < bytes.len() {
                if bytes[pos] == b'{' {
                    break;
                }
                if bytes[pos] == b'\\'
                    && pos + 1 < bytes.len()
                    && matches!(bytes[pos + 1], b'N' | b'n' | b'h')
                {
                    break;
                }
                let ch = text[pos..].chars().next().unwrap();
                pos += ch.len_utf8();
            }

            if start < pos && state.drawing == 0 {
                let run_slice = &text[start..pos];
                let mut run_chars: Vec<(usize, usize, f64)> = Vec::new();
                let mut summed_width = 0.0_f64;

                let mut rpos = start;
                while rpos < pos {
                    let ch = text[rpos..].chars().next().unwrap();
                    let next = rpos + ch.len_utf8();
                    let cw = self.measure_char(&state, &text[rpos..next], provider);
                    run_chars.push((rpos, next, cw));
                    summed_width += cw;
                    rpos = next;
                }

                if !run_chars.is_empty() {
                    let text_width = self.measure_run_text(&state, run_slice, provider);
                    let scale = if summed_width > 0.0 {
                        text_width / summed_width
                    } else {
                        1.0
                    };
                    let spacing = state.spacing * state.script_to_video_x * state.scalex / 100.0;
                    let leading_sp = if first_char { 0.0 } else { spacing };
                    let mut cursor = segment.width + leading_sp;
                    let outline = state.outline_w * state.script_to_video_x;
                    let shadow = state.shadow_w * state.script_to_video_x;

                    for (i, &(cs, ce, raw_cw)) in run_chars.iter().enumerate() {
                        if i > 0 {
                            cursor += spacing;
                        }
                        let cw = raw_cw * scale;
                        let char_left = cursor;
                        let char_right = char_left + cw;
                        segment.chars.push(MeasuredChar {
                            start: cs,
                            length: ce - cs,
                            left: char_left,
                            right: char_right,
                            pad_left: outline + (-shadow).max(0.0),
                            pad_right: outline + shadow.max(0.0),
                        });
                        cursor = char_right;
                    }

                    segment.width = cursor;
                    first_char = false;
                }
            }
        }

        finish_segment(&mut segment, &mut first_char, &layout, &mut result);
        result
    }

    fn probe_bounds(
        line: &AssDialogue,
        text: &str,
        video_width: u32,
        video_height: u32,
        mut render: impl FnMut(i32, bool) -> RenderedBounds,
    ) -> OverflowResult {
        let mut result = OverflowResult::default();
        let stripped = aegisub_ass::strip_tags(text);

        for time_ms in sample_times(line, text) {
            let normal = render(time_ms, false);

            if is_outside_video(&normal, video_width, video_height) {
                result.overflows = true;
                result.outside_video = true;
                return result;
            }

            if !normal.has_pixels
                && (text.contains("\\pos") || text.contains("\\move"))
                && !text.contains("\\clip")
                && !text.contains("\\iclip")
                && !text.contains("\\fad")
                && !text.contains("\\alpha&HFF")
                && !text.contains("\\1a&HFF")
                && !stripped.is_empty()
            {
                result.overflows = true;
                result.outside_video = true;
                return result;
            }

            let nowrap = render(time_ms, true);

            if appears_auto_wrapped(&normal, &nowrap, video_width, video_height) {
                result.overflows = true;
                result.auto_wrapped = true;
                return result;
            }
        }

        result
    }
}

// ============================================================================
// Helper structures & functions
// ============================================================================

#[derive(Debug, Clone)]
struct TextState {
    font: String,
    fontsize: f64,
    scalex: f64,
    spacing: f64,
    outline_w: f64,
    shadow_w: f64,
    script_to_video_x: f64,
    bold: bool,
    italic: bool,
    drawing: i32,
}

impl TextState {
    fn from_style(style: &AssStyle) -> Self {
        Self {
            font: style.font.clone(),
            fontsize: style.fontsize,
            scalex: style.scalex,
            spacing: style.spacing,
            outline_w: style.outline_w,
            shadow_w: style.shadow_w,
            script_to_video_x: 1.0,
            bold: style.bold,
            italic: style.italic,
            drawing: 0,
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct LayoutState {
    alignment: i32,
    positioned: bool,
    x: f64,
    x2: f64,
    has_secondary_x: bool,
}

#[derive(Debug, Clone, Copy)]
struct MeasuredChar {
    start: usize,
    length: usize,
    left: f64,
    right: f64,
    pad_left: f64,
    pad_right: f64,
}

#[derive(Debug, Default)]
struct MeasuredSegment {
    chars: Vec<MeasuredChar>,
    width: f64,
}

fn make_probe_style(state: &TextState, pixel_size: f64) -> AssStyle {
    let mut s = AssStyle::default();
    s.font = state.font.clone();
    s.fontsize = pixel_size.max(1.0);
    s.scalex = 100.0;
    s.scaley = 100.0;
    s.spacing = 0.0;
    s.bold = state.bold;
    s.italic = state.italic;
    s
}

fn cache_hit(
    cache: &Mutex<LruCache<i32, CachedOverflowEntry>>,
    id: i32,
    text: &str,
    signature: &str,
) -> Option<OverflowResult> {
    let mut guard = cache.lock();
    if let Some(entry) = guard.get(&id) {
        if entry.text == text && entry.signature == signature {
            return Some(entry.result.clone());
        }
    }
    None
}

fn cache_store(
    cache: &Mutex<LruCache<i32, CachedOverflowEntry>>,
    id: i32,
    text: &str,
    signature: &str,
    result: &OverflowResult,
) {
    cache.lock().put(
        id,
        CachedOverflowEntry {
            text: text.to_string(),
            signature: signature.to_string(),
            result: result.clone(),
        },
    );
}

fn add_range(result: &mut OverflowResult, start: usize, length: usize) {
    if length == 0 {
        return;
    }
    if let Some(prev) = result.ranges.last_mut() {
        let prev_end = prev.start + prev.length;
        if start <= prev_end {
            prev.length = prev_end.max(start + length) - prev.start;
            return;
        }
    }
    result.ranges.push(OverflowRange { start, length });
}

fn make_single_line_file(
    source: &AssFile,
    line: &AssDialogue,
    text: &str,
    disable_wrap: bool,
) -> AssFile {
    let mut file = AssFile::new();
    file.info = source.info.clone();
    if disable_wrap {
        file.set_script_info("WrapStyle", "2");
    }
    file.styles = source.styles.clone();
    file.attachments = source.attachments.clone();
    file.extradata = source.extradata.clone();
    file.next_extradata_id = source.next_extradata_id;

    let mut line_copy = line.clone();
    line_copy.text = text.to_string();
    line_copy.comment = false;
    file.events.push(line_copy);
    file
}

/// Sample timestamps (in ms) for exact rendered bounds checking:
/// `{mid}` for static lines, `{start, mid, max(start, end - 1)}` for animated `\t` / `\move` lines.
pub fn sample_times(line: &AssDialogue, text: &str) -> Vec<i32> {
    let start = line.start.ms();
    let end = line.end.ms().max(start + 1);
    let mid = start + (end - start) / 2;

    if !text.contains("\\t") && !text.contains("\\move") {
        return vec![mid];
    }
    vec![start, mid, start.max(end - 1)]
}

/// Returns `true` if `bounds` has pixels touching or extending past `[0, width) x [0, height)`.
pub fn is_outside_video(bounds: &RenderedBounds, video_w: u32, video_h: u32) -> bool {
    bounds.has_pixels
        && (bounds.left <= 0
            || bounds.top <= 0
            || bounds.right >= video_w as i32
            || bounds.bottom >= video_h as i32)
}

/// Returns `true` if comparing normal vs `WrapStyle=2` bounds indicates automatic line wrapping.
pub fn appears_auto_wrapped(
    normal: &RenderedBounds,
    nowrap: &RenderedBounds,
    video_w: u32,
    video_h: u32,
) -> bool {
    if !normal.has_pixels || !nowrap.has_pixels {
        return false;
    }

    let normal_w = normal.width();
    let normal_h = normal.height();
    let nowrap_w = nowrap.width();
    let nowrap_h = nowrap.height();

    if normal.band_count() > nowrap.band_count() {
        return true;
    }
    if nowrap_h > 0
        && nowrap_w > 0
        && (normal_h as f64) > (nowrap_h as f64) * 1.35
        && (normal_w as f64) < (nowrap_w as f64) * 0.92
    {
        return true;
    }
    if is_outside_video(nowrap, video_w, video_h)
        && !is_outside_video(normal, video_w, video_h)
        && (normal_w as f64) < (nowrap_w as f64) * 0.92
    {
        return true;
    }

    false
}

fn line_margin(line: &AssDialogue, style: &AssStyle, index: usize) -> i32 {
    if line.margin[index] != 0 {
        line.margin[index]
    } else {
        style.margin[index]
    }
}

fn line_anchor_x(
    layout: &LayoutState,
    line: &AssDialogue,
    style: &AssStyle,
    script_w: i32,
    scale_x: f64,
    secondary: bool,
) -> f64 {
    if layout.positioned {
        let x = if secondary && layout.has_secondary_x {
            layout.x2
        } else {
            layout.x
        };
        return x * scale_x;
    }

    let margin_l = line_margin(line, style, 0) as f64;
    let margin_r = line_margin(line, style, 1) as f64;
    let hor = (layout.alignment - 1).rem_euclid(3);
    if hor == 0 {
        margin_l * scale_x
    } else if hor == 1 {
        (script_w as f64 + margin_l - margin_r) * scale_x * 0.5
    } else {
        (script_w as f64 - margin_r) * scale_x
    }
}

fn line_wrap_left(layout: &LayoutState, line: &AssDialogue, style: &AssStyle, scale_x: f64) -> f64 {
    if layout.positioned {
        0.0
    } else {
        line_margin(line, style, 0) as f64 * scale_x
    }
}

fn line_wrap_right(
    layout: &LayoutState,
    line: &AssDialogue,
    style: &AssStyle,
    script_w: i32,
    scale_x: f64,
    video_w: f64,
) -> f64 {
    if layout.positioned {
        video_w
    } else {
        (script_w - line_margin(line, style, 1)) as f64 * scale_x
    }
}

fn segment_left(anchor_x: f64, alignment: i32, width: f64) -> f64 {
    let hor = (alignment - 1).rem_euclid(3);
    if hor == 0 {
        anchor_x
    } else if hor == 1 {
        anchor_x - width * 0.5
    } else {
        anchor_x - width
    }
}

// ============================================================================
// Single-pass fast override parser (mirrors upstream apply_override_block)
// ============================================================================

fn skip_spaces(text: &str, pos: &mut usize) {
    let bytes = text.as_bytes();
    while *pos < bytes.len() && bytes[*pos].is_ascii_whitespace() {
        *pos += 1;
    }
}

fn parse_number(text: &str, pos: &mut usize, fallback: f64) -> f64 {
    skip_spaces(text, pos);
    let bytes = text.as_bytes();
    let start = *pos;
    let mut i = start;
    if i < bytes.len() && (bytes[i] == b'+' || bytes[i] == b'-') {
        i += 1;
    }
    let mut has_digits = false;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        has_digits = true;
        i += 1;
    }
    if i < bytes.len() && bytes[i] == b'.' {
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            has_digits = true;
            i += 1;
        }
    }
    if !has_digits {
        return fallback;
    }
    if i < bytes.len() && (bytes[i] == b'e' || bytes[i] == b'E') {
        let exp_mark = i;
        i += 1;
        if i < bytes.len() && (bytes[i] == b'+' || bytes[i] == b'-') {
            i += 1;
        }
        let digit_start = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        if i == digit_start {
            i = exp_mark;
        }
    }
    match text[start..i].parse::<f64>() {
        Ok(v) if v.is_finite() => {
            *pos = i;
            v
        }
        _ => fallback,
    }
}

fn skip_arg_separator(text: &str, pos: &mut usize) {
    skip_spaces(text, pos);
    let bytes = text.as_bytes();
    if *pos < bytes.len() && bytes[*pos] == b',' {
        *pos += 1;
    }
    skip_spaces(text, pos);
}

fn parse_boolish(text: &str, pos: &mut usize, fallback: bool) -> bool {
    skip_spaces(text, pos);
    let bytes = text.as_bytes();
    if *pos >= bytes.len() || bytes[*pos] == b'\\' {
        return fallback;
    }
    if bytes[*pos] == b'0' || bytes[*pos] == b'1' {
        let val = bytes[*pos] == b'1';
        *pos += 1;
        return val;
    }
    parse_number(text, pos, if fallback { 1.0 } else { 0.0 }) != 0.0
}

fn parse_tag_numbers(text: &str, pos: &mut usize, values: &mut [f64]) -> bool {
    skip_spaces(text, pos);
    let bytes = text.as_bytes();
    if *pos >= bytes.len() || bytes[*pos] != b'(' {
        return false;
    }
    *pos += 1;

    for v in values.iter_mut() {
        skip_arg_separator(text, pos);
        if *pos >= bytes.len() || bytes[*pos] == b')' || bytes[*pos] == b'\\' {
            return false;
        }
        let before = *pos;
        *v = parse_number(text, pos, *v);
        if *pos == before {
            return false;
        }
    }
    true
}

fn apply_override_block(
    text: &str,
    state: &mut TextState,
    base: &TextState,
    layout: &mut LayoutState,
    ass: &AssFile,
) {
    let bytes = text.as_bytes();
    let is_single_letter_tag = |tag_pos: usize| {
        tag_pos + 1 >= bytes.len() || !bytes[tag_pos + 1].is_ascii_alphabetic()
    };

    let mut pos = 0usize;
    while pos < bytes.len() {
        if bytes[pos] != b'\\' {
            pos += 1;
            continue;
        }
        pos += 1;
        if pos >= bytes.len() {
            break;
        }

        let rest = &text[pos..];

        // Skip \t(...) transforms cleanly with balanced parenthesis depth
        if bytes[pos] == b't' {
            let mut p = pos + 1;
            skip_spaces(text, &mut p);
            if p < bytes.len() && bytes[p] == b'(' {
                let mut depth = 1usize;
                p += 1;
                while p < bytes.len() && depth > 0 {
                    if bytes[p] == b'(' {
                        depth += 1;
                    } else if bytes[p] == b')' {
                        depth -= 1;
                    }
                    p += 1;
                }
                pos = p;
                continue;
            }
        }

        if rest.starts_with("pos") {
            pos += 3;
            let mut values = [layout.x, 0.0];
            if parse_tag_numbers(text, &mut pos, &mut values) && !layout.positioned {
                layout.positioned = true;
                layout.x = values[0];
                layout.x2 = values[0];
                layout.has_secondary_x = false;
            }
        } else if rest.starts_with("move") {
            pos += 4;
            let mut values = [layout.x, 0.0, layout.x, 0.0];
            if parse_tag_numbers(text, &mut pos, &mut values) && !layout.positioned {
                layout.positioned = true;
                layout.x = values[0];
                layout.x2 = values[2];
                layout.has_secondary_x = true;
            }
        } else if rest.starts_with("an") {
            pos += 2;
            let align = parse_number(text, &mut pos, layout.alignment as f64) as i32;
            if (1..=9).contains(&align) {
                layout.alignment = align;
            }
        } else if rest.starts_with("fn") {
            pos += 2;
            let start = pos;
            while pos < bytes.len() && bytes[pos] != b'\\' {
                pos += 1;
            }
            let font_name = text[start..pos].trim();
            state.font = if font_name.is_empty() || font_name == "0" {
                base.font.clone()
            } else {
                font_name.to_string()
            };
        } else if rest.starts_with("fscx") {
            pos += 4;
            state.scalex = parse_number(text, &mut pos, base.scalex);
        } else if rest.starts_with("fscy") {
            pos += 4;
            // Vertical scaling affects height only, never the horizontal advance.
            parse_number(text, &mut pos, 100.0);
        } else if rest.starts_with("fsp") {
            pos += 3;
            state.spacing = parse_number(text, &mut pos, base.spacing);
        } else if rest.starts_with("fs") {
            pos += 2;
            if pos < bytes.len() && (bytes[pos] == b'+' || bytes[pos] == b'-') {
                let sign = bytes[pos];
                pos += 1;
                let value = parse_number(text, &mut pos, 0.0);
                let delta = if sign == b'-' { -value } else { value };
                state.fontsize = (state.fontsize + delta).max(1.0);
            } else {
                state.fontsize = parse_number(text, &mut pos, base.fontsize).max(1.0);
            }
        } else if rest.starts_with("xbord") {
            pos += 5;
            state.outline_w = parse_number(text, &mut pos, base.outline_w).max(0.0);
        } else if rest.starts_with("bord") {
            pos += 4;
            state.outline_w = parse_number(text, &mut pos, base.outline_w).max(0.0);
        } else if rest.starts_with("xshad") {
            pos += 5;
            state.shadow_w = parse_number(text, &mut pos, base.shadow_w);
        } else if rest.starts_with("shad") {
            pos += 4;
            state.shadow_w = parse_number(text, &mut pos, base.shadow_w);
        } else if bytes[pos] == b'b' && is_single_letter_tag(pos) {
            pos += 1;
            let before = pos;
            let val = parse_number(text, &mut pos, -1.0);
            if pos == before {
                state.bold = base.bold;
            } else {
                state.bold = val == 1.0 || val >= 600.0;
            }
        } else if bytes[pos] == b'i' && is_single_letter_tag(pos) {
            pos += 1;
            state.italic = parse_boolish(text, &mut pos, base.italic);
        } else if bytes[pos] == b'p' && is_single_letter_tag(pos) {
            pos += 1;
            state.drawing = (parse_number(text, &mut pos, 0.0) as i32).max(0);
        } else if bytes[pos] == b'r' {
            pos += 1;
            let start = pos;
            while pos < bytes.len() && bytes[pos] != b'\\' {
                pos += 1;
            }
            let style_name = text[start..pos].trim();
            if style_name.is_empty() {
                *state = base.clone();
            } else if let Some(s) = ass.get_style(style_name) {
                let mut reset = TextState::from_style(s);
                reset.script_to_video_x = base.script_to_video_x;
                *state = reset;
            } else {
                *state = base.clone();
            }
        } else if bytes[pos] == b'a' && is_single_letter_tag(pos) {
            pos += 1;
            let ssa = parse_number(
                text,
                &mut pos,
                AssStyle::ass_to_ssa_alignment(layout.alignment) as f64,
            ) as i32;
            let align = AssStyle::ssa_to_ass_alignment(ssa);
            if (1..=9).contains(&align) {
                layout.alignment = align;
            }
        } else {
            pos += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aegisub_core::Time;

    fn make_file_and_line(text: &str) -> (AssFile, AssDialogue) {
        let mut file = AssFile::new();
        file.load_default_with_resolution(false, Some((640, 360)));
        let mut line = AssDialogue::new();
        line.start = Time::new(0);
        line.end = Time::new(4000);
        line.text = text.to_string();
        file.events.push(line.clone());
        (file, line)
    }

    #[test]
    fn mode1_character_limit_handles_tags_breaks_hard_space_and_cjk() {
        let checker = SubtitleOverflowChecker::new(OverflowConfig {
            enabled: true,
            mode: OverflowMode::CharacterLimit,
            character_limit: 4,
        });

        let (_, line) = make_file_and_line("");
        // Tags ignored; \h counts as 1 char (byte len 2); \N resets counter; CJK 3-byte UTF-8 chars
        let text = r"{\i1}AB\hCD\N日本語テスト";
        let res = checker.check_character_limit(&line, text);
        assert!(res.overflows);
        // Line 1: A(1), B(2), \h(3), C(4), D(5 -> overflow at byte offset 10, len 1)
        // Line 2: 日(1), 本(2), 語(3), テ(4), ス(5), ト(6) -> "スト" = 6 bytes
        assert_eq!(res.ranges.len(), 2);
        assert_eq!(
            &text[res.ranges[0].start..res.ranges[0].start + res.ranges[0].length],
            "D"
        );
        assert_eq!(
            &text[res.ranges[1].start..res.ranges[1].start + res.ranges[1].length],
            "スト"
        );

        // Hard space \h overflowing has byte length 2
        let h_text = r"ABCD\h";
        let h_res = checker.check_character_limit(&line, h_text);
        assert!(h_res.overflows);
        assert_eq!(h_res.ranges, vec![OverflowRange { start: 4, length: 2 }]);

        // Comment lines never overflow
        let mut comment = line.clone();
        comment.comment = true;
        assert!(!checker.check_character_limit(&comment, "ABCDEFGHIJK").overflows);
    }

    #[test]
    fn mode0_fast_and_exact_overflow_and_lru_cache_invalidation() {
        let mut checker = SubtitleOverflowChecker::new(OverflowConfig {
            enabled: true,
            mode: OverflowMode::RenderedWidth,
            character_limit: 42,
        });
        let mut provider = PureRustSubtitlesProvider::without_system_fonts();

        // Short line fits comfortably inside 640x360
        let (file_ok, line_ok) = make_file_and_line("Hello");
        let fast_ok = checker.check_text(&file_ok, &line_ok, &line_ok.text, 640, 360, &provider);
        assert!(!fast_ok.overflows);
        let exact_ok =
            checker.check_line_exact(&file_ok, &line_ok, &line_ok.text, 640, 360, &mut provider);
        assert!(!exact_ok.overflows);
        assert_eq!(checker.fast_cache_len(), 1);
        assert_eq!(checker.exact_cache_len(), 1);

        // Long unwrapped line overflows & triggers auto-wrap
        let long_text = "This is a very long subtitle line that definitely exceeds six hundred forty pixels wide";
        let (file_long, line_long) = make_file_and_line(long_text);
        let fast_long =
            checker.check_text(&file_long, &line_long, long_text, 640, 360, &provider);
        assert!(fast_long.overflows);
        assert!(fast_long.auto_wrapped || fast_long.outside_video);
        assert!(!fast_long.ranges.is_empty());

        let exact_long =
            checker.check_line_exact(&file_long, &line_long, long_text, 640, 360, &mut provider);
        assert!(exact_long.overflows);
        assert!(exact_long.auto_wrapped || exact_long.outside_video);

        // Off-screen positioned line (\pos(-500, 100)) has no pixels -> outside_video overflow
        let (file_off, line_off) = make_file_and_line(r"{\pos(-500,100)}Offscreen");
        let exact_off = checker.check_line_exact(
            &file_off,
            &line_off,
            &line_off.text,
            640,
            360,
            &mut provider,
        );
        assert!(exact_off.overflows);
        assert!(exact_off.outside_video);

        // Line-level & global cache invalidation
        checker.invalidate_exact_line(line_ok.id);
        assert_eq!(checker.exact_cache_len(), 2);
        checker.invalidate_line(line_ok.id);
        assert_eq!(checker.fast_cache_len(), 1);
        checker.invalidate_all();
        assert_eq!(checker.fast_cache_len(), 0);
        assert_eq!(checker.exact_cache_len(), 0);
    }

    #[test]
    fn visible_probe_respects_frame_budget_and_preserves_video_script() {
        let checker = SubtitleOverflowChecker::new(OverflowConfig {
            enabled: true,
            mode: OverflowMode::RenderedWidth,
            character_limit: 1,
        });
        let (mut file, _) = make_file_and_line("影片字幕");
        let (_, offscreen) = make_file_and_line(r"{\an7\pos(80,600)}越界");
        file.events.push(offscreen.clone());
        let mut provider = PureRustSubtitlesProvider::without_system_fonts();
        provider.load_subtitles(&file, None);
        let before = provider.get_rendered_bounds(1.0, 640, 360);
        assert!(before.has_pixels);
        let probe = |budget: &mut usize| {
            checker.check_visible_line(&file, &offscreen, (640, 360), &provider, budget)
        };
        let mut budget = 0;
        assert!(!probe(&mut budget).overflows); // width-only estimate
        budget = 1;
        assert!(probe(&mut budget).outside_video);
        assert_eq!(budget, 0);
        budget = 1;
        assert!(probe(&mut budget).outside_video);
        assert_eq!(budget, 1); // exact cache hit
        assert_eq!(before, provider.get_rendered_bounds(1.0, 640, 360));

        let (_, tall) = make_file_and_line(r"{\fscy500}短句测试");
        assert!(!checker.check_text(&file, &tall, &tall.text, 640, 360, &provider).overflows);
    }

    #[test]
    fn mode0_fast_checks_move_secondary_x_and_skips_t_blocks() {
        let checker = SubtitleOverflowChecker::new(OverflowConfig {
            enabled: true,
            mode: OverflowMode::RenderedWidth,
            character_limit: 42,
        });
        let provider = PureRustSubtitlesProvider::without_system_fonts();

        // Starts safely at x=320, moves to x2=635 (overflows right edge of 640)
        let (file, line) =
            make_file_and_line(r"{\move(320,180,635,180)\t(0,1000,\fscx300)}Moving Text");
        let res = checker.check_text(&file, &line, &line.text, 640, 360, &provider);
        assert!(res.overflows);
        assert!(res.outside_video);

        // sample_times returns 3 samples for \move / \t and 1 sample for static lines
        assert_eq!(sample_times(&line, &line.text).len(), 3);
        assert_eq!(sample_times(&line, "Static").len(), 1);
    }
}
