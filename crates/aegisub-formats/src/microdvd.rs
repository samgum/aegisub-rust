//! MicroDVD (`.sub`) subtitle reader & writer.
//!
//! Faithful port of `src/subtitle_format_microdvd.h` and `src/subtitle_format_microdvd.cpp`.

use std::path::Path;

use aegisub_ass::{AssDialogue, AssFile};
use aegisub_core::time::Time;
use aegisub_core::vfr::{Framerate, TimeMode};
use once_cell::sync::Lazy;
use regex::Regex;

use crate::common::{
    convert_newlines, has_extension, merge_identical, read_text_file, recombine_overlaps,
    strip_comments, strip_tags, SubtitleFormat,
};
use crate::Result;

static MICRODVD_LINE_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"^[\{\[]([0-9]+)[\}\]][\{\[]([0-9]+)[\}\]](.*)$").expect("valid microdvd re"));

/// MicroDVD (`.sub`) subtitle format handler.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct MicroDvdSubtitleFormat;

impl SubtitleFormat for MicroDvdSubtitleFormat {
    fn name(&self) -> &'static str {
        "MicroDVD"
    }

    fn read_wildcards(&self) -> &'static [&'static str] {
        &["sub"]
    }

    fn write_wildcards(&self) -> &'static [&'static str] {
        &["sub"]
    }

    fn can_read_file(&self, path: &Path, encoding: Option<&str>) -> bool {
        if !has_extension(path, "sub") {
            return false;
        }
        let Ok(content) = read_text_file(path, encoding) else {
            return false;
        };
        let Some(first_line) = content.lines().next() else {
            return false;
        };
        MICRODVD_LINE_RE.is_match(first_line.trim_end_matches('\r'))
    }

    fn read_str(&self, target: &mut AssFile, content: &str, vfps: &Framerate) -> Result<()> {
        target.load_default(false);

        let content = content.strip_prefix('\u{FEFF}').unwrap_or(content);
        let mut fps = Framerate::default();
        let mut is_first = true;

        for raw_line in content.lines() {
            let line = raw_line.trim_end_matches('\r');
            let Some(caps) = MICRODVD_LINE_RE.captures(line) else {
                continue;
            };

            let text = &caps[3];
            if is_first {
                is_first = false;
                if let Ok(cfr) = text.trim().parse::<f64>() {
                    if cfr.is_finite() && cfr > 0.0 && cfr <= 1000.0 {
                        if let Ok(parsed_fps) = Framerate::from_fps(cfr) {
                            fps = parsed_fps;
                            continue;
                        }
                    }
                }
                fps = if vfps.is_loaded() {
                    vfps.clone()
                } else {
                    Framerate::from_fps(25.0)?
                };
            }

            let Ok(f1) = caps[1].parse::<i32>() else {
                continue;
            };
            let Ok(f2) = caps[2].parse::<i32>() else {
                continue;
            };

            let mut diag = AssDialogue::new();
            diag.start = Time::new(fps.time_at_frame(f1, TimeMode::Start));
            diag.end = Time::new(fps.time_at_frame(f2, TimeMode::End));
            diag.text = text.replace('|', "\\N");
            target.events.push(diag);
        }

        target.reindex_rows();
        Ok(())
    }

    fn write_string(&self, src: &AssFile, vfps: &Framerate) -> Result<String> {
        let fps = if vfps.is_loaded() {
            vfps.clone()
        } else {
            Framerate::from_fps(25.0)?
        };

        let mut copy = src.clone();
        copy.sort_lines(AssFile::comp_start, None);
        strip_comments(&mut copy);
        recombine_overlaps(&mut copy);
        merge_identical(&mut copy);
        strip_tags(&mut copy);
        convert_newlines(&mut copy, "|", true);

        let mut out = String::new();
        if !fps.is_vfr() {
            out.push_str(&format!("{{1}}{{1}}{:.6}\n", fps.fps()));
        }

        for ev in &copy.events {
            let start = fps.frame_at_time(ev.start.ms(), TimeMode::Start);
            let end = fps.frame_at_time(ev.end.ms(), TimeMode::End);
            let text = ev.text.replace("\\N", "|");
            out.push_str(&format!("{{{start}}}{{{end}}}{text}\n"));
        }

        Ok(out)
    }
}
