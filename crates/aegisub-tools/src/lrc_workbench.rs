//! LRC / TTML Lyrics Workbench utilities.
//!
//! Faithful port of all 8 utilities in upstream `src/dialog_lrc_ttml_editor.cpp`:
//! 1. [`scan_lrc_timing_issues`] — detects unclosed brackets, invalid timestamps, duplicates,
//!    line regressions, and inline `<mm:ss.xx>` word-timestamp regressions
//! 2. [`repair_lrc_syntax`] — normalizes comma decimals / colon centiseconds into canonical LRC
//! 3. [`apply_untimed_translation`] — aligns untimed translations onto existing timestamps with
//!    `smart_align` (Genius section tag skip) and `preserve_credits`
//! 4. [`linear_time_transform`] — applies `new_t = round(multiplier * t) + offset_ms` above threshold
//! 5. [`split_bilingual_lrc`] — splits delimited bilingual lines into dual lines / left / right
//! 6. [`word_to_line_lrc`] — strips `<mm:ss.xx>` word karaoke tags leaving standard line LRC
//! 7. [`clean_genius_section_tags`] — removes `[Chorus]`, `[Verse 1]`, `【副歌】`, etc.
//! 8. [`remove_blank_lines`] & [`timestamp_safe_case_convert`] — Sentence / Title / lowercase
//!    protecting `[...]`, `<...>`, `{...}` tags and metadata lines.

use serde::{Deserialize, Serialize};

/// Category of an LRC timing anomaly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum LrcTimingIssueKind {
    UnclosedBracket,
    InvalidTimestamp,
    DuplicateTimestamp,
    TimestampRegression,
    WordTimestampRegression,
}

/// A single timing diagnostic reported by [`scan_lrc_timing_issues`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LrcTimingIssue {
    /// 1-based line number in the LRC buffer.
    pub line_num: usize,
    pub kind: LrcTimingIssueKind,
    pub description: String,
}

/// Output mode for [`apply_untimed_translation`].
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TranslationApplyMode {
    /// Replace lyric text while preserving exact timestamps.
    Replace = 0,
    /// Merge using an inline bilingual template (`%orig` and `%trans`).
    InlineBilingual = 1,
    /// Emit original line followed by a second line with the exact same timestamp prefix.
    #[default]
    DualTrack = 2,
}

/// Output mode for [`split_bilingual_lrc`].
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum BilingualSplitMode {
    /// Emit two timestamped lines (left, then right).
    #[default]
    DualLines = 0,
    /// Keep only the original (left) half.
    KeepOriginal = 1,
    /// Keep only the translation (right) half.
    KeepTranslation = 2,
}

/// Letter-casing mode for [`timestamp_safe_case_convert`].
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CaseMode {
    #[default]
    Sentence = 0,
    Title = 1,
    Lower = 2,
}

/// Parse an LRC timestamp body (`mm:ss`, `mm:ss.xx`, `mm:ss.xxx`, `mm:ss:xx`) into milliseconds.
pub fn parse_lrc_ts_ms(body: &str) -> Option<i64> {
    let colon = body.find(':')?;
    if colon == 0 {
        return None;
    }
    let min_str = &body[..colon];
    if !min_str.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let mins: i64 = min_str.parse().ok()?;

    let rest = &body[colon + 1..];
    let sep = rest.find(['.', ':']);
    let sec_str = match sep {
        Some(idx) => &rest[..idx],
        None => rest,
    };
    if sec_str.is_empty() || !sec_str.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let secs: i64 = sec_str.parse().ok()?;
    if secs >= 60 {
        return None;
    }

    let frac_ms = if let Some(idx) = sep {
        let frac = &rest[idx + 1..];
        if frac.is_empty() || frac.len() > 3 || !frac.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let fv: i64 = frac.parse().ok()?;
        match frac.len() {
            1 => fv * 100,
            2 => fv * 10,
            _ => fv,
        }
    } else {
        0
    };

    mins.checked_mul(60)?
        .checked_add(secs)?
        .checked_mul(1000)?
        .checked_add(frac_ms)
}

/// Format milliseconds into canonical LRC timestamp body `MM:SS.cc` or `MM:SS.mmm`.
pub fn format_lrc_ms(ms: i64, three_digits: bool) -> String {
    let clamped = ms.max(0);
    if three_digits {
        let frac = clamped % 1000;
        let sec_tot = clamped / 1000;
        format!("{:02}:{:02}.{:03}", sec_tot / 60, sec_tot % 60, frac)
    } else {
        let cs_tot = (clamped + 5) / 10;
        let sec_tot = cs_tot / 100;
        format!("{:02}:{:02}.{:02}", sec_tot / 60, sec_tot % 60, cs_tot % 100)
    }
}

fn is_lrc_timestamp_body(s: &str) -> bool {
    parse_lrc_ts_ms(s).is_some()
}

/// Returns `true` if `trimmed` is a standard LRC metadata line like `[ti:Song]` or `[offset:+500]`.
pub fn is_lrc_metadata_tag_line(trimmed: &str) -> bool {
    if trimmed.len() < 4 || !trimmed.starts_with('[') || !trimmed.ends_with(']') {
        return false;
    }
    let inner = trimmed[1..trimmed.len() - 1].trim();
    let Some((key, _)) = inner.split_once(':') else {
        return false;
    };
    let k = key.trim().to_ascii_lowercase();
    matches!(
        k.as_str(),
        "ti" | "title"
            | "ar"
            | "artist"
            | "al"
            | "album"
            | "au"
            | "author"
            | "by"
            | "offset"
            | "length"
            | "re"
            | "ve"
            | "tool"
            | "encoding"
            | "language"
            | "la"
            | "tr"
            | "translation"
            | "translator"
            | "romanization"
            | "romaji"
    )
}

/// Returns `true` if `raw` looks like a song credit line (`作词: ...`, `Lyrics by: ...`, etc.).
pub fn is_credit_line_text(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 96 {
        return false;
    }
    let colon = trimmed.find(':').or_else(|| trimmed.find('：'));
    let Some(c) = colon else {
        return false;
    };
    if c == 0 {
        return false;
    }
    let role = trimmed[..c].trim().to_ascii_lowercase();
    matches!(
        role.as_str(),
        "作词"
            | "作詞"
            | "填词"
            | "填詞"
            | "词"
            | "詞"
            | "作曲"
            | "谱曲"
            | "曲"
            | "编曲"
            | "編曲"
            | "制作人"
            | "製作人"
            | "制作"
            | "监制"
            | "監製"
            | "出品"
            | "演唱"
            | "歌手"
            | "原唱"
            | "翻唱"
            | "和声"
            | "和聲"
            | "和音"
            | "混音"
            | "缩混"
            | "母带"
            | "母帶"
            | "录音"
            | "錄音"
            | "吉他"
            | "贝斯"
            | "鼓"
            | "钢琴"
            | "弦乐"
            | "统筹"
            | "企划"
            | "发行"
            | "op"
            | "sp"
            | "词/曲"
            | "作词/作曲"
            | "lyric"
            | "lyrics"
            | "lyrics by"
            | "lyricist"
            | "composed"
            | "composed by"
            | "composer"
            | "arranged"
            | "arranged by"
            | "arranger"
            | "produced"
            | "produced by"
            | "producer"
            | "written"
            | "written by"
            | "vocal"
            | "vocals"
            | "vocals by"
            | "mixed"
            | "mixed by"
            | "mastered"
            | "mastered by"
    )
}

/// Returns `true` if `line` is a Genius or Chinese section header like `[Chorus]`, `[Verse 1]`, or `【副歌】`.
pub fn is_genius_section_marker_line(line: &str, is_first_content: bool) -> bool {
    let trimmed = line.trim();
    if trimmed.len() < 3 {
        return false;
    }
    let inner = if trimmed.starts_with('[') && trimmed.ends_with(']') {
        &trimmed[1..trimmed.len() - 1]
    } else if let Some(rest) = trimmed.strip_prefix('【').and_then(|s| s.strip_suffix('】')) {
        rest
    } else {
        return false;
    };

    let inner = inner.trim();
    if inner.is_empty() || is_lrc_timestamp_body(inner) {
        return false;
    }
    if is_lrc_metadata_tag_line(&format!("[{inner}]")) {
        return false;
    }

    let lower = inner.to_ascii_lowercase();
    if is_first_content
        && (lower.contains("lyrics") || inner.contains("歌詞") || inner.contains("歌词"))
    {
        return true;
    }

    const ALIASES: &[&str] = &[
        "instrumental introduction",
        "instrumental interlude",
        "instrumental outro",
        "instrumental intro",
        "instrumental break",
        "background vocals",
        "non-lyrical vocals",
        "spoken word",
        "post-chorus",
        "post chorus",
        "pre-chorus",
        "pre chorus",
        "post-hook",
        "pre-hook",
        "dance break",
        "guitar solo",
        "piano solo",
        "drum solo",
        "vocal break",
        "introduction",
        "instrumental",
        "interlude",
        "breakdown",
        "transition",
        "refrain",
        "chorus",
        "bridge",
        "verse",
        "intro",
        "outro",
        "hook",
        "break",
        "drop",
        "solo",
        "spoken",
        "skit",
        "part",
        "sample",
        "vocals",
        "vocal",
        "choir",
        "orchestra",
        "reprise",
        "buildup",
        "build-up",
        "opening",
        "ending",
        "rap",
        "前副歌",
        "预副歌",
        "后副歌",
        "器乐间奏",
        "器乐前奏",
        "器乐尾奏",
        "前奏",
        "主歌",
        "副歌",
        "桥段",
        "间奏",
        "尾奏",
        "收尾",
        "独奏",
        "说唱",
        "合唱",
        "器乐",
        "念白",
        "过渡",
    ];

    for &alias in ALIASES {
        if lower == alias {
            return true;
        }
        if let Some(rest) = lower.strip_prefix(alias) {
            if let Some(next) = rest.chars().next() {
                if matches!(next, ' ' | ':' | '-' | '(') {
                    return true;
                }
            }
        }
    }

    false
}

fn leading_lrc_prefix_end(line: &str) -> usize {
    let mut pos = 0usize;
    while pos < line.len() && line.as_bytes()[pos] == b'[' {
        let Some(rel_cl) = line[pos..].find(']') else {
            break;
        };
        let cl = pos + rel_cl;
        let body = line[pos + 1..cl].trim();
        if !is_lrc_timestamp_body(body) {
            break;
        }
        pos = cl + 1;
    }
    pos
}

/// Strip leading `[mm:ss.xx]` timestamps and inline `<mm:ss.xx>` word timestamps from a line.
pub fn strip_lrc_and_word_tags(line: &str) -> String {
    let pos = leading_lrc_prefix_end(line);
    let rest = &line[pos..];
    let mut out = String::with_capacity(rest.len());
    let mut i = 0usize;
    while i < rest.len() {
        if rest.as_bytes()[i] == b'<' {
            if let Some(rel_gt) = rest[i + 1..].find('>') {
                let gt = i + 1 + rel_gt;
                if is_lrc_timestamp_body(&rest[i + 1..gt]) {
                    i = gt + 1;
                    continue;
                }
            }
        }
        let ch = rest[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// 1. Scan an LRC document for timestamp syntax, duplicate, and regression anomalies.
pub fn scan_lrc_timing_issues(src: &str) -> Vec<LrcTimingIssue> {
    let mut issues = Vec::new();
    let mut prev_ms: Option<i64> = None;
    let mut prev_line: usize = 0;

    for (idx, raw_line) in src.split('\n').enumerate() {
        let line_no = idx + 1;
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        let trimmed = line.trim();
        if trimmed.is_empty() || is_lrc_metadata_tag_line(trimmed) || !trimmed.starts_with('[') {
            continue;
        }

        let Some(cl) = trimmed.find(']') else {
            issues.push(LrcTimingIssue {
                line_num: line_no,
                kind: LrcTimingIssueKind::UnclosedBracket,
                description: format!("Line {line_no}: unclosed '[' bracket"),
            });
            continue;
        };

        let body = trimmed[1..cl].trim();
        let Some(ts_ms) = parse_lrc_ts_ms(body) else {
            if body.contains(':') && body.as_bytes().first().is_some_and(u8::is_ascii_digit) {
                issues.push(LrcTimingIssue {
                    line_num: line_no,
                    kind: LrcTimingIssueKind::InvalidTimestamp,
                    description: format!("Line {line_no}: invalid timestamp [{body}]"),
                });
            }
            continue;
        };

        if let Some(prev) = prev_ms {
            if ts_ms == prev {
                issues.push(LrcTimingIssue {
                    line_num: line_no,
                    kind: LrcTimingIssueKind::DuplicateTimestamp,
                    description: format!(
                        "Line {line_no}: duplicate timestamp [{body}] (same as line {prev_line})"
                    ),
                });
            } else if ts_ms < prev {
                issues.push(LrcTimingIssue {
                    line_num: line_no,
                    kind: LrcTimingIssueKind::TimestampRegression,
                    description: format!(
                        "Line {line_no}: timestamp regression [{body}] < line {prev_line}"
                    ),
                });
            }
        }
        prev_ms = Some(ts_ms);
        prev_line = line_no;

        // Check inline <mm:ss.xx> word timestamp order
        let mut word_prev = ts_ms;
        let mut scan = cl + 1;
        while scan < trimmed.len() {
            let Some(rel_lt) = trimmed[scan..].find('<') else {
                break;
            };
            let lt = scan + rel_lt;
            let Some(rel_gt) = trimmed[lt + 1..].find('>') else {
                break;
            };
            let gt = lt + 1 + rel_gt;
            let wb = &trimmed[lt + 1..gt];
            if let Some(wms) = parse_lrc_ts_ms(wb) {
                if wms < word_prev {
                    issues.push(LrcTimingIssue {
                        line_num: line_no,
                        kind: LrcTimingIssueKind::WordTimestampRegression,
                        description: format!("Line {line_no}: word timestamp <{wb}> regresses"),
                    });
                }
                word_prev = wms;
            }
            scan = gt + 1;
        }
    }

    issues
}

/// 2. Repair non-standard leading LRC timestamps (e.g. `[0:5,25]`, `[00:05:50]`) into canonical form.
///
/// Returns `(repaired_lrc, fixed_count)`.
pub fn repair_lrc_syntax(src: &str) -> (String, usize) {
    let mut fixed_count = 0usize;
    let mut out_lines = Vec::new();

    for raw_line in src.split('\n') {
        let mut out = raw_line.strip_suffix('\r').unwrap_or(raw_line).to_string();
        let mut pos = 0usize;
        while pos < out.len() && out.as_bytes()[pos] == b'[' {
            let Some(rel_cl) = out[pos..].find(']') else {
                break;
            };
            let mut cl = pos + rel_cl;
            let body = out[pos + 1..cl].trim().to_string();
            let norm = body.replace(',', ".");
            if let Some(ms) = parse_lrc_ts_ms(&norm) {
                let three = norm
                    .find('.')
                    .is_some_and(|dot| norm.len() - dot - 1 == 3);
                let canon = format_lrc_ms(ms, three);
                if canon != body {
                    out.replace_range(pos + 1..cl, &canon);
                    cl = pos + 1 + canon.len();
                    fixed_count += 1;
                }
            }
            pos = cl + 1;
        }
        out_lines.push(out);
    }

    (out_lines.join("\n"), fixed_count)
}

/// 3. Apply untimed translation lines onto an existing timestamped LRC document.
///
/// Returns `(output_lrc, matched_count)`.
pub fn apply_untimed_translation(
    base_lrc: &str,
    trans_text: &str,
    mode: TranslationApplyMode,
    inline_template: &str,
    smart_align: bool,
    preserve_credits: bool,
) -> (String, usize) {
    let mut repl = Vec::new();
    let mut seen_tr = false;
    for raw_ln in trans_text.split('\n') {
        let ln = raw_ln.strip_suffix('\r').unwrap_or(raw_ln);
        let trimmed = ln.trim();
        if is_lrc_metadata_tag_line(trimmed) {
            continue;
        }
        let stripped = strip_lrc_and_word_tags(ln).trim().to_string();
        if smart_align {
            let first_c = !seen_tr && !stripped.is_empty();
            if !stripped.is_empty() {
                seen_tr = true;
            }
            if is_genius_section_marker_line(&stripped, first_c) || stripped.is_empty() {
                continue;
            }
        }
        repl.push(stripped);
    }

    let tpl = if inline_template.is_empty() {
        "%orig / %trans"
    } else {
        inline_template
    };

    let mut out_lines = Vec::new();
    let mut ridx = 0usize;
    let mut matched = 0usize;
    let mut seen_src = false;

    for raw_line in base_lrc.split('\n') {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        let trimmed = line.trim();
        if trimmed.is_empty() || is_lrc_metadata_tag_line(trimmed) {
            out_lines.push(line.to_string());
            continue;
        }

        let pos = leading_lrc_prefix_end(line);
        let ts_prefix = &line[..pos];
        let body = strip_lrc_and_word_tags(line).trim().to_string();

        if body.is_empty() {
            out_lines.push(line.to_string());
            continue;
        }

        let first_c = !seen_src;
        seen_src = true;
        if smart_align
            && ((preserve_credits && is_credit_line_text(&body))
                || is_genius_section_marker_line(&body, first_c))
        {
            out_lines.push(line.to_string());
            continue;
        }

        if ridx < repl.len() && !repl[ridx].is_empty() {
            let tr = &repl[ridx];
            ridx += 1;
            matched += 1;
            match mode {
                TranslationApplyMode::Replace => {
                    out_lines.push(format!("{ts_prefix}{tr}"));
                }
                TranslationApplyMode::InlineBilingual => {
                    let merged = tpl.replace("%orig", &body).replace("%trans", tr);
                    out_lines.push(format!("{ts_prefix}{merged}"));
                }
                TranslationApplyMode::DualTrack => {
                    out_lines.push(line.to_string());
                    out_lines.push(format!("{ts_prefix}{tr}"));
                }
            }
        } else {
            if ridx < repl.len() {
                ridx += 1;
            }
            out_lines.push(line.to_string());
        }
    }

    (out_lines.join("\n"), matched)
}

/// 4. Apply a linear time transformation (`new_t = round(multiplier * t) + offset_ms`) to all
///    `[mm:ss.xx]` and `<mm:ss.xx>` timestamps at or after `threshold_ms`.
///
/// Returns `(transformed_lrc, changed_timestamp_count)`.
pub fn linear_time_transform(
    src: &str,
    multiplier: f64,
    offset_ms: i64,
    threshold_ms: i64,
    three_digits: bool,
) -> (String, usize) {
    let mult = if multiplier.is_finite() && multiplier > 0.0 {
        multiplier
    } else {
        1.0
    };
    let mut changed = 0usize;
    let mut out_lines = Vec::new();

    for raw_line in src.split('\n') {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        let mut out = String::with_capacity(line.len() + 8);
        let mut i = 0usize;
        while i < line.len() {
            let b = line.as_bytes()[i];
            if b == b'[' || b == b'<' {
                let close = if b == b'[' { ']' } else { '>' };
                if let Some(rel_cl) = line[i + 1..].find(close) {
                    let cl = i + 1 + rel_cl;
                    let body = &line[i + 1..cl];
                    if let Some(ms) = parse_lrc_ts_ms(body) {
                        let nms = if threshold_ms > 0 && ms < threshold_ms {
                            ms
                        } else {
                            (((ms as f64) * mult).round() as i64 + offset_ms).max(0)
                        };
                        if nms != ms {
                            changed += 1;
                        }
                        out.push(b as char);
                        out.push_str(&format_lrc_ms(nms, three_digits));
                        out.push(close);
                        i = cl + 1;
                        continue;
                    }
                }
            }
            let ch = line[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
        }
        out_lines.push(out);
    }

    (out_lines.join("\n"), changed)
}

/// 5. Split delimited bilingual LRC lines into dual lines, left-only, or right-only.
///
/// Returns `(result_lrc, split_count)`.
pub fn split_bilingual_lrc(
    src: &str,
    delimiter: &str,
    mode: BilingualSplitMode,
) -> (String, usize) {
    let sep = if delimiter.is_empty() {
        " / "
    } else {
        delimiter
    };
    let mut split_count = 0usize;
    let mut out_lines = Vec::new();

    for raw_line in src.split('\n') {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        let pos = leading_lrc_prefix_end(line);
        let ts = &line[..pos];
        let text = &line[pos..];
        let Some(d) = text.find(sep) else {
            out_lines.push(line.to_string());
            continue;
        };
        let left = text[..d].trim();
        let right = text[d + sep.len()..].trim();
        split_count += 1;
        match mode {
            BilingualSplitMode::DualLines => {
                out_lines.push(format!("{ts}{left}"));
                out_lines.push(format!("{ts}{right}"));
            }
            BilingualSplitMode::KeepOriginal => {
                out_lines.push(format!("{ts}{left}"));
            }
            BilingualSplitMode::KeepTranslation => {
                out_lines.push(format!("{ts}{right}"));
            }
        }
    }

    (out_lines.join("\n"), split_count)
}

/// 6. Convert Enhanced word-level LRC (`<mm:ss.xx>`) to standard line-level LRC.
pub fn word_to_line_lrc(src: &str) -> String {
    let mut out_lines = Vec::new();
    for raw_line in src.split('\n') {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        let pos = leading_lrc_prefix_end(line);
        out_lines.push(format!("{}{}", &line[..pos], strip_lrc_and_word_tags(line)));
    }
    out_lines.join("\n")
}

/// 7. Remove Genius/section marker lines (`[Chorus]`, `[Verse 1]`, `【副歌】`, etc.).
///
/// Returns `(cleaned_text, removed_count)`.
pub fn clean_genius_section_tags(src: &str) -> (String, usize) {
    let mut removed = 0usize;
    let mut out_lines = Vec::new();
    let mut seen_content = false;

    for raw_line in src.split('\n') {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        let trimmed = line.trim();
        let first_c = !seen_content && !trimmed.is_empty() && !is_lrc_metadata_tag_line(trimmed);
        if !trimmed.is_empty() && !is_lrc_metadata_tag_line(trimmed) {
            seen_content = true;
        }
        if is_genius_section_marker_line(line, first_c) {
            removed += 1;
            continue;
        }
        out_lines.push(line.to_string());
    }

    (out_lines.join("\n"), removed)
}

/// 8a. Remove blank/whitespace-only lines from `src`.
///
/// Returns `(cleaned_text, removed_count)`.
pub fn remove_blank_lines(src: &str) -> (String, usize) {
    let mut removed = 0usize;
    let mut out_lines = Vec::new();
    for raw_line in src.split('\n') {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        if line.trim().is_empty() {
            removed += 1;
            continue;
        }
        out_lines.push(line.to_string());
    }
    (out_lines.join("\n"), removed)
}

/// 8b. Convert ASCII letter casing while protecting `[...]`, `<...>`, `{...}` tags and metadata lines.
pub fn timestamp_safe_case_convert(src: &str, mode: CaseMode) -> String {
    let mut out_lines = Vec::new();

    for raw_line in src.split('\n') {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        if is_lrc_metadata_tag_line(line.trim()) {
            out_lines.push(line.to_string());
            continue;
        }
        let mut out = String::with_capacity(line.len());
        let mut in_tag = false;
        let mut need_cap = true;

        for ch in line.chars() {
            if matches!(ch, '[' | '<' | '{') {
                in_tag = true;
                out.push(ch);
                continue;
            }
            if matches!(ch, ']' | '>' | '}') {
                in_tag = false;
                out.push(ch);
                continue;
            }
            if in_tag {
                out.push(ch);
                continue;
            }
            if ch.is_ascii_alphabetic() {
                match mode {
                    CaseMode::Lower => out.push(ch.to_ascii_lowercase()),
                    CaseMode::Sentence | CaseMode::Title => {
                        if need_cap {
                            out.push(ch.to_ascii_uppercase());
                        } else {
                            out.push(ch.to_ascii_lowercase());
                        }
                        need_cap = false;
                    }
                }
            } else {
                if mode == CaseMode::Title
                    && (ch.is_ascii_whitespace() || matches!(ch, '-' | '/' | '('))
                {
                    need_cap = true;
                } else if mode == CaseMode::Sentence && matches!(ch, '.' | '!' | '?') {
                    need_cap = true;
                }
                out.push(ch);
            }
        }
        out_lines.push(out);
    }

    out_lines.join("\n")
}
