//! AI Auto-Timing, Line Forced Alignment, Word-Level Karaoke (`\kf`) alignment,
//! Enhanced LRC parser, and proportional chunk line partitioning.

use std::fmt::Write as _;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::client::{
    strip_markdown_fences, strip_think_blocks, AiClient, AiError, LocalAlignerRequest,
    MultimodalAudioRequest, TimedWord, WhisperTranscriptionRequest,
};
use crate::presets::{sanitize_model_id, AudioEngineKind};

/// Language hint options for AI audio timing / transcription (`(iso_code, label)`).
pub const TIMING_LANGUAGES: &[(&str, &str)] = &[
    ("", "Auto-detect"),
    ("zh", "Chinese"),
    ("en", "English"),
    ("ja", "Japanese"),
    ("ko", "Korean"),
    ("fr", "French"),
    ("de", "German"),
    ("es", "Spanish"),
    ("ru", "Russian"),
];

/// Task mode for AI audio timing & forced alignment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TimingTaskMode {
    SpeechToSubtitles = 0,
    LineForcedAlignment = 1,
    WordKaraoke = 2,
}

/// Time range selection mode for audio segmentation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TimingRangeMode {
    FullTrack = 0,
    SelectedLines = 1,
    CustomRange = 2,
}

/// How aligned subtitle lines should be applied to the project.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TimingOutputMode {
    ReplaceAll = 0,
    ReplaceInRange = 1,
    Append = 2,
    UpdateInPlace = 3,
}

/// Word-level ASR timestamp used as input to `align_script_to_whisper_words`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WhisperWord {
    pub start_ms: i64,
    pub end_ms: i64,
    pub text: String,
}

impl From<TimedWord> for WhisperWord {
    fn from(w: TimedWord) -> Self {
        Self {
            start_ms: w.start_ms,
            end_ms: w.end_ms,
            text: w.text,
        }
    }
}

impl From<WhisperWord> for TimedWord {
    fn from(w: WhisperWord) -> Self {
        Self {
            start_ms: w.start_ms,
            end_ms: w.end_ms,
            text: w.text,
        }
    }
}

/// A timed/aligned subtitle line produced by Whisper, multimodal audio, or local forced alignment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AlignedLine {
    /// Existing dialogue line ID (`> 0` when tied to an existing ASS line, `0` otherwise).
    pub source_line_id: i64,
    pub start_ms: i64,
    pub end_ms: i64,
    /// Plain text or `{\kf...}` karaoke-tagged text.
    pub text: String,
}

/// Start/end time span (ms) of an extracted audio chunk.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChunkSpan {
    pub start_ms: i64,
    pub end_ms: i64,
}

/// Configuration for `TimingService::align_chunks`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TimingConfig {
    pub task_mode: TimingTaskMode,
    pub engine: AudioEngineKind,
    pub base_url: String,
    pub api_key: Option<String>,
    pub model: String,
    /// ISO-639-1 language code (`"zh"`, `"en"`, `"ja"`, ...) or `None` for auto-detect.
    pub language: Option<String>,
    pub timeout_seconds: u64,
}

impl Default for TimingConfig {
    fn default() -> Self {
        Self {
            task_mode: TimingTaskMode::SpeechToSubtitles,
            engine: AudioEngineKind::Whisper,
            base_url: "https://api.openai.com/v1".to_string(),
            api_key: None,
            model: "gpt-transcribe".to_string(),
            language: None,
            timeout_seconds: 300,
        }
    }
}

/// Format milliseconds as `MM:SS` or `HH:MM:SS`.
pub fn format_hms(ms: i64) -> String {
    let clamped = ms.max(0);
    let total_sec = clamped / 1000;
    let h = total_sec / 3600;
    let m = (total_sec % 3600) / 60;
    let s = total_sec % 60;
    if h > 0 {
        format!("{h:02}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

/// Parse a timestamp string (`ss.xxx`, `mm:ss.xxx`, or `hh:mm:ss.xxx`) into milliseconds.
pub fn parse_time_input_ms(input: &str) -> Option<i64> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return None;
    }
    let parts: Vec<&str> = trimmed.split(':').collect();
    let ms_f64 = match parts.as_slice() {
        [sec_s] => {
            let sec: f64 = sec_s.trim().parse().ok()?;
            if !sec.is_finite() || sec < 0.0 {
                return None;
            }
            sec * 1000.0
        }
        [min_s, sec_s] => {
            let m: i64 = min_s.trim().parse().ok()?;
            let sec: f64 = sec_s.trim().parse().ok()?;
            if m < 0 || !sec.is_finite() || sec < 0.0 {
                return None;
            }
            (m as f64 * 60.0 + sec) * 1000.0
        }
        [hr_s, min_s, sec_s] => {
            let h: i64 = hr_s.trim().parse().ok()?;
            let m: i64 = min_s.trim().parse().ok()?;
            let sec: f64 = sec_s.trim().parse().ok()?;
            if h < 0 || m < 0 || !sec.is_finite() || sec < 0.0 {
                return None;
            }
            (h as f64 * 3600.0 + m as f64 * 60.0 + sec) * 1000.0
        }
        _ => return None,
    };
    let ms = (ms_f64 + 0.5).floor() as i64;
    if ms >= 0 {
        Some(ms)
    } else {
        None
    }
}

/// Parse a bracketed timestamp (`[mm:ss.xx]`, `[mm:ss.xxx]`, `[hh:mm:ss.xxx]`, or `<...>`)
/// starting at byte index `pos` in `s`. Returns `Some((ms, byte_index_after_close))`.
pub fn parse_bracket_ts(
    s: &str,
    pos: usize,
    open_ch: char,
    close_ch: char,
) -> Option<(i64, usize)> {
    let slice = s.get(pos..)?;
    if !slice.starts_with(open_ch) {
        return None;
    }
    let open_len = open_ch.len_utf8();
    let rel_close = slice[open_len..].find(close_ch)?;
    let close = pos + open_len + rel_close;
    if close <= pos + 3 {
        return None;
    }
    let inner = s[pos + open_len..close].replace(',', ".");
    let ms = parse_time_input_ms(&inner)?;
    Some((ms, close + close_ch.len_utf8()))
}

/// Parse LRC or Enhanced LRC (`<mm:ss.xxx>word<mm:ss.xxx>`) output from multimodal or local aligners
/// into monotonically clamped `AlignedLine`s offset by `chunk_offset_ms`.
pub fn parse_lrc_to_lines(
    raw: &str,
    chunk_offset_ms: i64,
    chunk_end_ms: i64,
    word_karaoke: bool,
) -> Vec<AlignedLine> {
    let cleaned = strip_markdown_fences(&strip_think_blocks(raw));
    let eff_end = chunk_end_ms.max(chunk_offset_ms);

    struct RawEntry {
        start_ms: i64,
        end_ms: i64,
        text: String,
    }

    let mut entries: Vec<RawEntry> = Vec::new();
    for raw_line in cleaned.lines() {
        let line = raw_line.trim_end_matches('\r').trim();
        if line.is_empty() {
            continue;
        }
        let Some((ts, after)) = parse_bracket_ts(line, 0, '[', ']') else {
            continue;
        };
        let rest = line[after..].trim();
        if rest.is_empty() {
            continue;
        }

        let mut entry = RawEntry {
            start_ms: chunk_offset_ms + ts,
            end_ms: -1,
            text: String::new(),
        };

        if word_karaoke && rest.contains('<') {
            struct WordSpan<'a> {
                t_ms: i64,
                word: &'a str,
            }
            let mut spans: Vec<WordSpan<'_>> = Vec::new();
            let mut closing_ms: i64 = -1;
            let mut p = 0usize;

            while p < rest.len() {
                if let Some((wt, w_after)) = parse_bracket_ts(rest, p, '<', '>') {
                    let next_lt = rest[w_after..].find('<').map(|rel| w_after + rel);
                    let seg = match next_lt {
                        None => &rest[w_after..],
                        Some(nl) => &rest[w_after..nl],
                    };
                    if seg.is_empty() && next_lt.is_none() {
                        closing_ms = chunk_offset_ms + wt;
                    } else if !seg.is_empty() {
                        spans.push(WordSpan {
                            t_ms: chunk_offset_ms + wt,
                            word: seg,
                        });
                    }
                    p = next_lt.unwrap_or(rest.len());
                } else {
                    let after_first = p + rest[p..].chars().next().map_or(1, char::len_utf8);
                    let next_lt = rest[after_first..].find('<').map(|rel| after_first + rel);
                    let seg = match next_lt {
                        None => &rest[p..],
                        Some(nl) => &rest[p..nl],
                    };
                    if !seg.is_empty() {
                        spans.push(WordSpan {
                            t_ms: entry.start_ms,
                            word: seg,
                        });
                    }
                    p = next_lt.unwrap_or(rest.len());
                }
            }

            if !spans.is_empty() {
                entry.start_ms = spans[0].t_ms;
                let mut kf = String::new();
                for i in 0..spans.len() {
                    let t0 = spans[i].t_ms;
                    let t1 = if i + 1 < spans.len() {
                        (t0 + 20).max(spans[i + 1].t_ms)
                    } else if closing_ms > t0 {
                        closing_ms
                    } else {
                        t0 + 350
                    };
                    let cs = ((t1 - t0 + 5) / 10).max(1);
                    let _ = write!(kf, "{{\\kf{cs}}}{}", spans[i].word);
                }
                entry.text = kf;
                entry.end_ms = if closing_ms > entry.start_ms {
                    closing_ms
                } else {
                    spans[spans.len() - 1].t_ms + 350
                };
            } else {
                entry.text = rest.to_string();
            }
        } else {
            entry.text = rest.to_string();
        }

        entries.push(entry);
    }

    let mut out: Vec<AlignedLine> = Vec::with_capacity(entries.len());
    for i in 0..entries.len() {
        let mut s = entries[i].start_ms.clamp(chunk_offset_ms, eff_end);
        let mut e = entries[i].end_ms;
        if e <= s {
            if i + 1 < entries.len() {
                e = (s + 200).max(entries[i + 1].start_ms.min(s + 8000));
            } else {
                e = eff_end.min(s + 4000);
            }
        }
        let min_e = s + 100;
        let max_e = min_e.max(eff_end);
        e = e.clamp(min_e, max_e);

        if let Some(prev) = out.last() {
            if s < prev.start_ms {
                s = prev.start_ms + 20;
            }
        }
        if e <= s {
            e = s + 200;
        }
        out.push(AlignedLine {
            source_line_id: 0,
            start_ms: s,
            end_ms: e,
            text: entries[i].text.clone(),
        });
    }
    out
}

/// Partition `total_lines` proportionally across `chunks` by cumulative chunk end time
/// relative to `[range_start_ms, range_end_ms]`.
pub fn partition_lines_across_chunks(
    total_lines: usize,
    chunks: &[ChunkSpan],
    range_start_ms: i64,
    range_end_ms: i64,
) -> Vec<(usize, usize)> {
    if chunks.is_empty() {
        return Vec::new();
    }
    let total_ms = (range_end_ms - range_start_ms).max(1) as f64;
    let mut slices = Vec::with_capacity(chunks.len());
    let mut line_cursor = 0usize;

    for (ci, chunk) in chunks.iter().enumerate() {
        let mut slice_end = if ci + 1 == chunks.len() {
            total_lines
        } else {
            let frac = (chunk.end_ms - range_start_ms) as f64 / total_ms;
            let rounded = (frac * total_lines as f64).round().max(0.0) as usize;
            rounded.min(total_lines)
        };
        if slice_end < line_cursor {
            slice_end = line_cursor;
        }
        slices.push((line_cursor, slice_end));
        line_cursor = slice_end;
    }
    slices
}

/// Tokenize a UTF-8 string into comparable normalized tokens:
/// - Single non-ASCII (e.g. CJK / kana / hangul) characters, skipping common CJK punctuation
/// - Lowercase ASCII alphanumeric words
pub fn tokenize_for_alignment(text: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut cur_ascii = String::new();

    for ch in text.chars() {
        if ch.is_ascii() {
            if ch.is_ascii_alphanumeric() {
                cur_ascii.push(ch.to_ascii_lowercase());
            } else if !cur_ascii.is_empty() {
                tokens.push(std::mem::take(&mut cur_ascii));
            }
        } else {
            if !cur_ascii.is_empty() {
                tokens.push(std::mem::take(&mut cur_ascii));
            }
            // Skip common CJK punctuation: 。 ， 、 ！ ？ ： 　
            if !matches!(
                ch,
                '\u{3002}'
                    | '\u{FF0C}'
                    | '\u{3001}'
                    | '\u{FF01}'
                    | '\u{FF1F}'
                    | '\u{FF1A}'
                    | '\u{3000}'
            ) {
                tokens.push(ch.to_string());
            }
        }
    }
    if !cur_ascii.is_empty() {
        tokens.push(cur_ascii);
    }
    tokens
}

/// Split visible text into display units (ASCII words with trailing ASCII whitespace,
/// or single non-ASCII UTF-8 characters) for `\kf` centisecond distribution.
pub fn split_display_units(text: &str) -> Vec<String> {
    let mut units = Vec::new();
    let bytes = text.as_bytes();
    let mut i = 0usize;

    while i < bytes.len() {
        if bytes[i] < 0x80 {
            let start = i;
            while i < bytes.len() && bytes[i] < 0x80 && !bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            while i < bytes.len() && bytes[i] < 0x80 && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i == start {
                i += 1;
            }
            units.push(text[start..i].to_string());
        } else if let Some(ch) = text[i..].chars().next() {
            let len = ch.len_utf8();
            units.push(text[i..i + len].to_string());
            i += len;
        } else {
            break;
        }
    }
    units
}

/// Align user script/lyric lines onto Whisper word/segment timestamps via monotonic token matching,
/// linear interpolation over unmatched gaps, and optional `\kf` centisecond karaoke generation.
pub fn align_script_to_whisper_words(
    target_lines: &[(i64, String)],
    asr_words: &[WhisperWord],
    range_start_ms: i64,
    range_end_ms: i64,
    word_karaoke: bool,
) -> Vec<AlignedLine> {
    if target_lines.is_empty() {
        return Vec::new();
    }

    struct AsrTok {
        norm: String,
        start_ms: i64,
        end_ms: i64,
    }

    let mut asr_toks: Vec<AsrTok> = Vec::new();
    for w in asr_words {
        let toks = tokenize_for_alignment(&w.text);
        if toks.is_empty() {
            continue;
        }
        let dur = (w.end_ms - w.start_ms).max(20);
        let tok_count = toks.len() as i64;
        for (k, tok) in toks.into_iter().enumerate() {
            let k_i = k as i64;
            let t0 = w.start_ms + (dur * k_i) / tok_count;
            let t1 = w.start_ms + (dur * (k_i + 1)) / tok_count;
            asr_toks.push(AsrTok {
                norm: tok,
                start_ms: t0,
                end_ms: t1.max(t0 + 10),
            });
        }
    }

    let n_lines = target_lines.len();
    let mut matched = vec![false; n_lines];
    let mut starts = vec![-1i64; n_lines];
    let mut ends = vec![-1i64; n_lines];

    if !asr_toks.is_empty() {
        let mut cursor = 0usize;
        for li in 0..n_lines {
            let line_toks = tokenize_for_alignment(&target_lines[li].1);
            if line_toks.is_empty() {
                continue;
            }

            let expected_center = (li * asr_toks.len()) / n_lines.max(1);
            let search_lo = cursor;
            let search_hi = asr_toks
                .len()
                .min((cursor + line_toks.len() * 6 + 60).max(expected_center + 80));

            let mut best_hits = 0usize;
            let mut best_start = cursor;
            let mut best_end = cursor;

            for pos in search_lo..search_hi {
                let mut seed = asr_toks[pos].norm == line_toks[0];
                if !seed
                    && line_toks.len() > 1
                    && pos + 1 < search_hi
                    && asr_toks[pos].norm == line_toks[1]
                {
                    seed = true;
                }
                if !seed {
                    continue;
                }

                let mut p = pos;
                let mut hits = 0usize;
                let mut last_hit = pos;
                for tok in &line_toks {
                    if p >= search_hi {
                        break;
                    }
                    let look_limit = search_hi.min(p + 5);
                    for (k, cand) in asr_toks.iter().enumerate().take(look_limit).skip(p) {
                        if cand.norm == *tok {
                            hits += 1;
                            last_hit = k;
                            p = k + 1;
                            break;
                        }
                    }
                }

                if hits > best_hits {
                    best_hits = hits;
                    best_start = pos;
                    best_end = last_hit;
                    if hits == line_toks.len() {
                        break;
                    }
                }
            }

            let ratio = best_hits as f64 / line_toks.len() as f64;
            if best_hits >= 2 || (line_toks.len() <= 2 && best_hits >= 1) || ratio >= 0.35 {
                matched[li] = true;
                starts[li] = asr_toks[best_start].start_ms;
                ends[li] = asr_toks[best_end].end_ms.max(starts[li] + 150);
                cursor = asr_toks.len().min(best_end + 1);
            }
        }
    }

    // Interpolate any unmatched gaps linearly between surrounding matched anchors.
    let mut i = 0usize;
    while i < n_lines {
        if matched[i] {
            i += 1;
            continue;
        }
        let mut j = i;
        while j < n_lines && !matched[j] {
            j += 1;
        }
        let t_lo = if i > 0 { ends[i - 1] } else { range_start_ms };
        let mut t_hi = if j < n_lines { starts[j] } else { range_end_ms };
        let span = (j - i) as i64;
        if t_hi <= t_lo {
            t_hi = t_lo + span * 2000;
        }
        for k in 0..(j - i) {
            let k_i = k as i64;
            let s = t_lo + ((t_hi - t_lo) * k_i) / span;
            let mut e = t_lo + ((t_hi - t_lo) * (k_i + 1)) / span;
            if e <= s {
                e = s + 200;
            }
            starts[i + k] = s;
            ends[i + k] = e;
        }
        i = j;
    }

    let eff_range_end = range_end_ms.max(range_start_ms);
    let max_s = range_start_ms.max(eff_range_end - 100);

    let mut out: Vec<AlignedLine> = Vec::with_capacity(n_lines);
    for li in 0..n_lines {
        let mut s = starts[li].clamp(range_start_ms, max_s);
        let min_e = s + 100;
        let max_e = min_e.max(eff_range_end);
        let mut e = ends[li].clamp(min_e, max_e);

        if let Some(prev) = out.last() {
            if s < prev.start_ms {
                s = prev.start_ms + 20;
            }
        }
        if e <= s {
            e = s + 200;
        }

        let mut txt = target_lines[li].1.clone();
        if word_karaoke {
            let units = split_display_units(&txt);
            if !units.is_empty() {
                let mut kf = String::new();
                let total_cs = (units.len() as i64).max((e - s + 5) / 10);
                let mut weights: Vec<i64> = Vec::with_capacity(units.len());
                let mut weight_sum: i64 = 0;
                for unit in &units {
                    let w = (tokenize_for_alignment(unit).len() as i64).max(1);
                    weights.push(w);
                    weight_sum += w;
                }
                let denom = weight_sum.max(1);
                let mut rem_cs = total_cs;
                for (u, unit) in units.iter().enumerate() {
                    let cs = if u + 1 == units.len() {
                        rem_cs.max(1)
                    } else {
                        ((total_cs * weights[u]) / denom).max(1)
                    };
                    rem_cs -= cs;
                    let _ = write!(kf, "{{\\kf{cs}}}{unit}");
                }
                txt = kf;
            }
        }

        out.push(AlignedLine {
            source_line_id: target_lines[li].0,
            start_ms: s,
            end_ms: e,
            text: txt,
        });
    }

    out
}

/// Build the instruction prompt for multimodal audio transcription or forced alignment.
pub fn build_multimodal_prompt(
    task_mode: TimingTaskMode,
    lang_hint: Option<&str>,
    transcript_chunk: &str,
) -> String {
    match task_mode {
        TimingTaskMode::SpeechToSubtitles => {
            let mut p = String::from(
                "Listen carefully to the audio clip and transcribe every spoken/sung line with accurate start timestamps in standard LRC format.\n\
                Rules:\n\
                1. Output one line per utterance: [mm:ss.xxx]text (timestamps are relative to the start of THIS audio clip 00:00.000, using '.' for milliseconds).\n\
                2. Timestamps MUST be strictly increasing. Do NOT repeat timestamps or go backwards.\n\
                3. Output pure LRC lines ONLY. No markdown code fences, no explanations, no numbering.\n",
            );
            if let Some(lang) = lang_hint {
                if !lang.trim().is_empty() {
                    let _ = writeln!(p, "4. Primary spoken/sung language hint: {}.", lang.trim());
                }
            }
            p
        }
        TimingTaskMode::WordKaraoke => format!(
            "Listen carefully to the audio clip and align EVERY word/character of the provided text to exact timestamps using Enhanced LRC format.\n\
            Format per line: [mm:ss.xxx]<mm:ss.xxx>word1 <mm:ss.xxx>word2<mm:ss.xxx>\n\
            Rules:\n\
            1. Timestamps are relative to the start of THIS audio clip (00:00.000), using '.' for milliseconds.\n\
            2. Preserve original text, order, and exact line count without rewriting or translating.\n\
            3. Timestamps must be strictly monotonic.\n\
            4. Output Enhanced LRC lines ONLY, no markdown fences or commentary.\n\n\
            Text to align:\n{transcript_chunk}"
        ),
        TimingTaskMode::LineForcedAlignment => format!(
            "Listen carefully to the audio clip and align each line of the provided text to its exact vocal/speech onset timestamp in standard LRC format.\n\
            Rules:\n\
            1. Format per line: [mm:ss.xxx]exact original line (timestamps relative to 00:00.000 of THIS clip, using '.' for milliseconds).\n\
            2. Keep original wording, punctuation, order, and line count 100% unchanged.\n\
            3. Timestamps MUST be strictly increasing.\n\
            4. Output pure LRC lines ONLY, no markdown fences or commentary.\n\n\
            Text to align:\n{transcript_chunk}"
        ),
    }
}

/// High-level orchestrator for multi-chunk AI auto-timing and forced alignment.
#[derive(Debug, Clone)]
pub struct TimingService {
    client: AiClient,
}

impl TimingService {
    pub fn new(client: AiClient) -> Self {
        Self { client }
    }

    /// Run AI timing or forced alignment over pre-extracted 16 kHz mono WAV audio chunks.
    pub async fn align_chunks(
        &self,
        cfg: &TimingConfig,
        chunks: &[(ChunkSpan, Vec<u8>)],
        target_lines: &[(i64, String)],
        range_start_ms: i64,
        range_end_ms: i64,
        cancel_flag: Option<Arc<AtomicBool>>,
    ) -> Result<Vec<AlignedLine>, AiError> {
        if chunks.is_empty() {
            return Ok(Vec::new());
        }
        if cfg.task_mode != TimingTaskMode::SpeechToSubtitles && target_lines.is_empty() {
            return Err(AiError::InvalidConfig(
                "Forced alignment requires non-empty target lines.".to_string(),
            ));
        }

        let model = sanitize_model_id(&cfg.model);
        let timeout_seconds = if cfg.timeout_seconds > 0 {
            cfg.timeout_seconds
        } else {
            300
        };
        let word_karaoke = cfg.task_mode == TimingTaskMode::WordKaraoke;

        let spans: Vec<ChunkSpan> = chunks.iter().map(|(s, _)| *s).collect();
        let line_slices = if !target_lines.is_empty() && cfg.engine != AudioEngineKind::Whisper {
            partition_lines_across_chunks(target_lines.len(), &spans, range_start_ms, range_end_ms)
        } else {
            vec![(0, 0); chunks.len()]
        };

        let mut all_lines: Vec<AlignedLine> = Vec::new();
        let mut global_whisper_words: Vec<WhisperWord> = Vec::new();

        for (ci, (plan, wav_bytes)) in chunks.iter().enumerate() {
            if cancel_flag
                .as_ref()
                .map_or(false, |f| f.load(Ordering::Relaxed))
            {
                return Err(AiError::Cancelled);
            }

            match cfg.engine {
                AudioEngineKind::Whisper => {
                    let req = WhisperTranscriptionRequest {
                        base_url: cfg.base_url.clone(),
                        api_key: cfg.api_key.clone(),
                        model: model.clone(),
                        wav_bytes: wav_bytes.clone(),
                        filename: format!("chunk_{}.wav", ci + 1),
                        language: cfg.language.clone(),
                        prompt: None,
                        word_timestamps: cfg.task_mode != TimingTaskMode::SpeechToSubtitles,
                        timeout_seconds,
                        cancel_flag: cancel_flag.clone(),
                    };
                    let resp = self.client.transcribe_audio_whisper(&req).await?;

                    if cfg.task_mode == TimingTaskMode::SpeechToSubtitles {
                        let before = all_lines.len();
                        for seg in &resp.segments {
                            all_lines.push(AlignedLine {
                                source_line_id: 0,
                                start_ms: plan.start_ms + seg.start_ms,
                                end_ms: plan.start_ms + seg.end_ms,
                                text: seg.text.clone(),
                            });
                        }
                        if all_lines.len() == before && !resp.full_text.is_empty() {
                            all_lines.push(AlignedLine {
                                source_line_id: 0,
                                start_ms: plan.start_ms,
                                end_ms: plan.end_ms,
                                text: resp.full_text,
                            });
                        }
                    } else if !resp.words.is_empty() {
                        for w in resp.words {
                            global_whisper_words.push(WhisperWord {
                                start_ms: plan.start_ms + w.start_ms,
                                end_ms: plan.start_ms + w.end_ms,
                                text: w.text,
                            });
                        }
                    } else {
                        for seg in resp.segments {
                            global_whisper_words.push(WhisperWord {
                                start_ms: plan.start_ms + seg.start_ms,
                                end_ms: plan.start_ms + seg.end_ms,
                                text: seg.text,
                            });
                        }
                    }
                }
                AudioEngineKind::Multimodal => {
                    let mut slice_txt = String::new();
                    let (lo, hi) = line_slices[ci];
                    if cfg.task_mode != TimingTaskMode::SpeechToSubtitles {
                        if lo == hi {
                            continue;
                        }
                        for (k, (_, text)) in target_lines[lo..hi].iter().enumerate() {
                            if k > 0 {
                                slice_txt.push('\n');
                            }
                            slice_txt.push_str(text);
                        }
                    }

                    let req = MultimodalAudioRequest {
                        base_url: cfg.base_url.clone(),
                        api_key: cfg.api_key.clone(),
                        model: model.clone(),
                        prompt: build_multimodal_prompt(
                            cfg.task_mode,
                            cfg.language.as_deref(),
                            &slice_txt,
                        ),
                        wav_bytes: wav_bytes.clone(),
                        temperature: 0.15,
                        max_tokens: 8192,
                        timeout_seconds,
                        cancel_flag: cancel_flag.clone(),
                    };
                    let resp = self.client.chat_completion_with_audio(&req).await?;
                    let mut chunk_lines =
                        parse_lrc_to_lines(&resp.content, plan.start_ms, plan.end_ms, word_karaoke);
                    if cfg.task_mode != TimingTaskMode::SpeechToSubtitles {
                        for (k, line) in chunk_lines.iter_mut().enumerate() {
                            if lo + k < hi {
                                line.source_line_id = target_lines[lo + k].0;
                            }
                        }
                    }
                    all_lines.extend(chunk_lines);
                }
                AudioEngineKind::LocalAligner => {
                    let mut slice_txt = String::new();
                    let (lo, hi) = line_slices[ci];
                    if cfg.task_mode != TimingTaskMode::SpeechToSubtitles {
                        if lo == hi {
                            continue;
                        }
                        for (k, (_, text)) in target_lines[lo..hi].iter().enumerate() {
                            if k > 0 {
                                slice_txt.push('\n');
                            }
                            slice_txt.push_str(text);
                        }
                    }

                    let req = LocalAlignerRequest {
                        base_url: cfg.base_url.clone(),
                        transcript: slice_txt,
                        wav_bytes: wav_bytes.clone(),
                        language: cfg.language.clone(),
                        word_timing: word_karaoke,
                        timeout_seconds,
                        cancel_flag: cancel_flag.clone(),
                    };
                    let lrc_out = self.client.run_local_forced_aligner(&req).await?;
                    let mut chunk_lines =
                        parse_lrc_to_lines(&lrc_out, plan.start_ms, plan.end_ms, word_karaoke);
                    if cfg.task_mode != TimingTaskMode::SpeechToSubtitles {
                        for (k, line) in chunk_lines.iter_mut().enumerate() {
                            if lo + k < hi {
                                line.source_line_id = target_lines[lo + k].0;
                            }
                        }
                    }
                    all_lines.extend(chunk_lines);
                }
            }
        }

        if cfg.engine == AudioEngineKind::Whisper
            && cfg.task_mode != TimingTaskMode::SpeechToSubtitles
        {
            all_lines = align_script_to_whisper_words(
                target_lines,
                &global_whisper_words,
                range_start_ms,
                range_end_ms,
                word_karaoke,
            );
        }

        Ok(all_lines)
    }
}
