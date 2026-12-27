//! LRC and Enhanced LRC (A2 syllable-level) lyrics reader & writer (`.lrc`).
//!
//! Faithful port of SGMY Fork `src/subtitle_format_lrc.cpp`.

use aegisub_ass::{AssDialogue, AssFile};
use aegisub_core::time::Time;
use aegisub_core::vfr::Framerate;

use crate::common::SubtitleFormat;
use crate::{Error, Result};

#[derive(Debug, Clone)]
struct LrcLine {
    start_ms: i64,
    end_marker_ms: i64,
    text: String,
    syllables: Vec<(i64, String)>,
    has_syllables: bool,
}

fn parse_ascii_int(s: &str) -> Option<i64> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse::<i64>().ok()
}

/// Parse `"mm:ss"`, `"mm:ss.x"`, `"mm:ss.xx"`, `"mm:ss.xxx"`, or colon-centisecond
/// `"mm:ss:xx"` into milliseconds. Returns `None` if not a valid LRC timestamp.
pub fn parse_lrc_timestamp(body: &str) -> Option<i64> {
    let colon = body.find(':')?;
    let minutes = parse_ascii_int(&body[..colon])?;

    let dot = body[colon..]
        .find('.')
        .map(|off| colon + off)
        .or_else(|| body[colon + 1..].find(':').map(|off| colon + 1 + off));

    let sec_end = dot.unwrap_or(body.len());
    let seconds = parse_ascii_int(&body[colon + 1..sec_end])?;
    if seconds >= 60 {
        return None;
    }

    let mut frac_ms: i64 = 0;
    if let Some(dot_idx) = dot {
        let frac_str = &body[dot_idx + 1..];
        if frac_str.is_empty() || frac_str.len() > 3 {
            return None;
        }
        let frac = parse_ascii_int(frac_str)?;
        frac_ms = match frac_str.len() {
            1 => frac * 100,
            2 => frac * 10,
            _ => frac,
        };
    }

    if minutes > (i32::MAX as i64 - seconds * 1000 - frac_ms) / 60_000 {
        return None;
    }

    Some((minutes * 60 + seconds) * 1000 + frac_ms)
}

/// Format milliseconds as `MM:SS.cc` (centisecond rounded half-up).
pub fn format_lrc_timestamp(ms: i64) -> String {
    let ms = ms.max(0);
    let total_cs = (ms + 5) / 10;
    let cs = total_cs % 100;
    let total_sec = total_cs / 100;
    let sec = total_sec % 60;
    let min = total_sec / 60;
    format!("{min:02}:{sec:02}.{cs:02}")
}

fn has_karaoke_tag(raw_text: &str) -> bool {
    raw_text.contains("\\k") || raw_text.contains("\\K")
}

/// LRC / Enhanced LRC (`.lrc`) subtitle format handler.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct LrcSubtitleFormat;

impl SubtitleFormat for LrcSubtitleFormat {
    fn name(&self) -> &'static str {
        "LRC Lyrics"
    }

    fn read_wildcards(&self) -> &'static [&'static str] {
        &["lrc"]
    }

    fn write_wildcards(&self) -> &'static [&'static str] {
        &["lrc"]
    }

    fn read_str(&self, target: &mut AssFile, content: &str, _fps: &Framerate) -> Result<()> {
        target.load_default(false);

        let mut offset_ms: i64 = 0;
        let mut meta_ti = String::new();
        let mut meta_ar = String::new();
        let mut meta_al = String::new();
        let mut meta_by = String::new();
        let mut lines: Vec<LrcLine> = Vec::new();
        let mut clear_markers: Vec<i64> = Vec::new();
        let mut untimed_lines: Vec<String> = Vec::new();

        let content = content.strip_prefix('\u{FEFF}').unwrap_or(content);

        for raw_line in content.lines() {
            let line = raw_line.trim();
            if line.is_empty() {
                continue;
            }
            if !line.starts_with('[') {
                untimed_lines.push(line.to_string());
                continue;
            }

            let mut timestamps: Vec<i64> = Vec::new();
            let mut syllables: Vec<(i64, String)> = Vec::new();
            let mut has_syllables = false;
            let mut end_marker_ms: i64 = -1;

            let mut pos = 0usize;
            while pos < line.len() && line.as_bytes()[pos] == b'[' {
                let Some(rel_close) = line[pos..].find(']') else {
                    break;
                };
                let close = pos + rel_close;
                let body = line[pos + 1..close].trim();

                if let Some(ms) = parse_lrc_timestamp(body) {
                    timestamps.push(ms);
                } else if body.get(..7).is_some_and(|key| key.eq_ignore_ascii_case("offset:")) {
                    let mut val = body[7..].trim();
                    if let Some(stripped) = val.strip_prefix('+') {
                        val = stripped;
                    }
                    if let Ok(off) = val.parse::<i64>() {
                        if off >= -(i32::MAX as i64) && off <= i32::MAX as i64 {
                            offset_ms = off;
                        }
                    }
                } else if let Some(colon_pos) = body.find(':') {
                    let key = body[..colon_pos].to_ascii_lowercase();
                    let val = body[colon_pos + 1..].trim();
                    if !val.is_empty() {
                        match key.as_str() {
                            "ti" => meta_ti = val.to_string(),
                            "ar" => meta_ar = val.to_string(),
                            "al" => meta_al = val.to_string(),
                            "by" => meta_by = val.to_string(),
                            _ => {}
                        }
                    }
                }

                pos = close + 1;
            }

            if timestamps.is_empty() {
                continue;
            }
            let text = line[pos..].trim();

            // Enhanced LRC: scan <mm:ss.xx> syllable markers
            let mut scan = 0usize;
            let mut last_syllable_ms = timestamps[0];
            let mut pending_text = String::new();
            loop {
                let Some(rel_lt) = text[scan..].find('<') else {
                    pending_text.push_str(&text[scan..]);
                    break;
                };
                let lt = scan + rel_lt;
                let Some(rel_gt) = text[lt + 1..].find('>') else {
                    pending_text.push_str(&text[scan..]);
                    break;
                };
                let gt = lt + 1 + rel_gt;
                let tag_body = &text[lt + 1..gt];

                let Some(ms) = parse_lrc_timestamp(tag_body) else {
                    pending_text.push_str(&text[scan..=lt]);
                    scan = lt + 1;
                    continue;
                };

                pending_text.push_str(&text[scan..lt]);
                // Consecutive markers delimit a pause after the preceding word.
                if !pending_text.is_empty()
                    || (!syllables.is_empty() && last_syllable_ms < ms)
                {
                    syllables.push((last_syllable_ms, std::mem::take(&mut pending_text)));
                }
                last_syllable_ms = ms;
                has_syllables = true;
                scan = gt + 1;
            }

            let pending_trimmed = pending_text.trim_end();
            if has_syllables && !pending_trimmed.is_empty() {
                syllables.push((last_syllable_ms, pending_trimmed.to_string()));
            } else if has_syllables {
                end_marker_ms = last_syllable_ms;
            }

            let first_ts = timestamps[0];
            for ts in timestamps {
                let mut out = LrcLine {
                    start_ms: ts,
                    end_marker_ms: if end_marker_ms < 0 {
                        -1
                    } else {
                        end_marker_ms + ts - first_ts
                    },
                    text: String::new(),
                    syllables: Vec::new(),
                    has_syllables,
                };
                if has_syllables {
                    out.syllables = syllables
                        .iter()
                        .map(|(st, s)| (*st + ts - first_ts, s.clone()))
                        .collect();
                } else {
                    out.text = text.replace('\r', "");
                }

                let empty_line = (!out.has_syllables || out.syllables.is_empty())
                    && out.text.trim().is_empty();
                if !empty_line {
                    lines.push(out);
                } else {
                    clear_markers.push(ts);
                }
            }
        }

        if !meta_ti.is_empty() && !meta_ar.is_empty() {
            target.set_script_info("Title", &format!("{meta_ar} - {meta_ti}"));
        } else if !meta_ti.is_empty() {
            target.set_script_info("Title", &meta_ti);
        }
        if !meta_ti.is_empty() {
            target.set_script_info("LRC Title", &meta_ti);
        }
        if !meta_ar.is_empty() {
            target.set_script_info("LRC Artist", &meta_ar);
        }
        if !meta_al.is_empty() {
            target.set_script_info("LRC Album", &meta_al);
        }
        if !meta_by.is_empty() {
            target.set_script_info("LRC By", &meta_by);
        }

        if lines.is_empty() && !untimed_lines.is_empty() {
            for text in untimed_lines {
                let mut diag = AssDialogue::new();
                diag.text = text;
                target.events.push(diag);
            }
            target.reindex_rows();
            return Ok(());
        }

        if lines.is_empty() {
            return Err(Error::Parse(
                "No timed lyrics lines found in LRC file.".into(),
            ));
        }

        let max_clamped = i32::MAX as i64 - 5000;
        let adjusted_time = |t: i64| (t - offset_ms).clamp(0, max_clamped);
        for line in &mut lines {
            line.start_ms = adjusted_time(line.start_ms);
            if line.end_marker_ms >= 0 {
                line.end_marker_ms = adjusted_time(line.end_marker_ms);
            }
            for syl in &mut line.syllables {
                syl.0 = adjusted_time(syl.0);
            }
        }
        for marker in &mut clear_markers {
            *marker = adjusted_time(*marker);
        }
        clear_markers.sort_unstable();

        lines.sort_by_key(|l| l.start_ms);

        let karaoke_cs = |ms: i64| (ms + 5) / 10;

        for i in 0..lines.len() {
            let cur = &lines[i];
            let mut next_distinct = i + 1;
            while next_distinct < lines.len() && lines[next_distinct].start_ms == cur.start_ms {
                next_distinct += 1;
            }
            let is_bilingual_sibling = i > 0 && lines[i - 1].start_ms == cur.start_ms;

            let mut end_ms = if next_distinct < lines.len() {
                lines[next_distinct].start_ms
            } else {
                cur.start_ms + 5000
            };

            let clear_pos = clear_markers.partition_point(|&m| m <= cur.start_ms);
            if clear_pos < clear_markers.len() && clear_markers[clear_pos] < end_ms {
                end_ms = clear_markers[clear_pos];
            }
            if cur.end_marker_ms >= 0 {
                end_ms = cur.end_marker_ms;
            }
            if i + 1 < lines.len()
                && lines[i + 1].start_ms > cur.start_ms
                && end_ms > lines[i + 1].start_ms
            {
                end_ms = lines[i + 1].start_ms;
            } else if next_distinct < lines.len() && end_ms > lines[next_distinct].start_ms {
                end_ms = lines[next_distinct].start_ms;
            }
            if end_ms <= cur.start_ms {
                end_ms = cur.start_ms + 500;
            }

            let mut diag = AssDialogue::new();
            diag.start = Time::new(cur.start_ms.clamp(0, i32::MAX as i64) as i32);
            diag.end = Time::new(end_ms.clamp(0, i32::MAX as i64) as i32);
            if is_bilingual_sibling {
                diag.actor = "translation".to_string();
            }

            if cur.has_syllables && !cur.syllables.is_empty() {
                let mut out_text = String::new();
                let mut elapsed_cs: i64 = 0;
                for s in 0..cur.syllables.len() {
                    let (syl_ms, ref syl_text) = cur.syllables[s];
                    let seg_begin = syl_ms.clamp(cur.start_ms, end_ms);
                    let begin_cs = karaoke_cs(seg_begin - cur.start_ms);
                    if begin_cs > elapsed_cs {
                        out_text.push_str(&format!("{{\\k{}}}", begin_cs - elapsed_cs));
                        elapsed_cs = begin_cs;
                    }
                    let seg_end = if s + 1 < cur.syllables.len() {
                        cur.syllables[s + 1].0
                    } else {
                        end_ms
                    };
                    let end_cs = karaoke_cs(seg_end.clamp(seg_begin, end_ms) - cur.start_ms);
                    let dur_cs = (end_cs - elapsed_cs).max(0);
                    if syl_text.is_empty() {
                        if dur_cs > 0 {
                            out_text.push_str(&format!("{{\\k{dur_cs}}}"));
                        }
                    } else {
                        out_text.push_str(&format!("{{\\kf{dur_cs}}}{syl_text}"));
                    }
                    elapsed_cs += dur_cs;
                }
                diag.text = out_text;
            } else {
                diag.text = cur.text.clone();
            }

            target.events.push(diag);
        }

        target.reindex_rows();
        Ok(())
    }

    fn write_string(&self, src: &AssFile, _fps: &Framerate) -> Result<String> {
        let mut out = String::new();

        let mut write_meta = |tag: &str, value: &str| {
            if value.is_empty() {
                return;
            }
            let clean = value.replace('\r', "").replace('\n', " ");
            let clean = clean.trim();
            if !clean.is_empty() {
                out.push_str(&format!("[{tag}:{clean}]\n"));
            }
        };

        let lrc_ti = src.get_script_info("LRC Title");
        let title = src.get_script_info("Title");
        if !lrc_ti.is_empty() {
            write_meta("ti", lrc_ti);
        } else if !title.is_empty() && title != "Default Aegisub file" {
            write_meta("ti", title);
        }
        write_meta("ar", src.get_script_info("LRC Artist"));
        write_meta("al", src.get_script_info("LRC Album"));
        write_meta("by", src.get_script_info("LRC By"));

        let mut rows: Vec<&AssDialogue> = src.events.iter().filter(|l| !l.comment).collect();
        rows.sort_by_key(|a| a.start);

        for i in 0..rows.len() {
            let line = rows[i];
            let start_ms = line.start.ms() as i64;
            let end_ms = line.end.ms() as i64;
            let line_ts = format!("[{}]", format_lrc_timestamp(start_ms));

            let mut wrote_karaoke = false;
            if has_karaoke_tag(&line.text) {
                let syls = AssFile::parse_karaoke_syllables(line);
                let mut enhanced = String::new();
                let mut last_end_ms = start_ms;
                let mut any_text = false;

                for syl in &syls {
                    let seg = syl
                        .text
                        .replace("\\N", " ")
                        .replace("\\n", " ")
                        .replace("\\h", " ");
                    let syl_end = syl.start_time as i64 + syl.duration as i64;
                    if seg.is_empty() {
                        if any_text && syl.duration > 0 {
                            enhanced.push_str(&format!("<{}>", format_lrc_timestamp(syl.start_time as i64)));
                        }
                        last_end_ms = last_end_ms.max(syl_end);
                        continue;
                    }
                    any_text = true;
                    enhanced.push_str(&format!(
                        "<{}>{}",
                        format_lrc_timestamp(syl.start_time as i64),
                        seg
                    ));
                    last_end_ms = last_end_ms.max(syl_end);
                }

                if any_text {
                    let marker_end = if end_ms > start_ms {
                        end_ms
                    } else {
                        last_end_ms
                    };
                    enhanced.push_str(&format!("<{}>", format_lrc_timestamp(marker_end)));
                    out.push_str(&line_ts);
                    out.push_str(&enhanced);
                    out.push('\n');
                    wrote_karaoke = true;
                }
            }

            if !wrote_karaoke {
                let text = line
                    .get_stripped_text()
                    .replace("\\h", " ")
                    .replace("\\n", "\\N");
                let mut wrote_any = false;
                for part in text.split("\\N") {
                    let part = part.trim();
                    if !part.is_empty() {
                        out.push_str(&line_ts);
                        out.push_str(part);
                        out.push('\n');
                        wrote_any = true;
                    }
                }
                if !wrote_any {
                    continue;
                }
            }

            let mut next_distinct = i + 1;
            while next_distinct < rows.len() && rows[next_distinct].start == line.start {
                next_distinct += 1;
            }
            if next_distinct == i + 1 && !wrote_karaoke && end_ms > start_ms {
                // Explicitly end even a short gap. Otherwise the next timestamp
                // becomes the imported end and silently extends the previous cue.
                let need_clear = next_distinct == rows.len()
                    || i64::from(rows[next_distinct].start.ms()) > end_ms;
                if need_clear {
                    out.push_str(&format!("[{}]\n", format_lrc_timestamp(end_ms)));
                }
            }
        }

        Ok(out)
    }
}
