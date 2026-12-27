//! TranStation (`.transtation.txt`) SMPTE subtitle writer.
//!
//! Faithful port of `src/subtitle_format_transtation.h` and `src/subtitle_format_transtation.cpp`.

use aegisub_ass::{AssDialogue, AssFile};
use aegisub_core::time::{SmpteFormatter, Time};
use aegisub_core::vfr::{Framerate, TimeMode};

use crate::common::{
    convert_newlines, merge_identical, recombine_overlaps, strip_comments, strip_tags,
    SubtitleFormat,
};
use crate::Result;

/// TranStation (`.transtation.txt`) subtitle format writer.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct TranStationSubtitleFormat;

impl TranStationSubtitleFormat {
    fn convert_line(
        file: &AssFile,
        current: &AssDialogue,
        fps: &Framerate,
        ft: &SmpteFormatter,
        next_start: i32,
    ) -> String {
        let mut valign = 0;
        let mut halign = " ";
        let mut line_type = "N";

        if let Some(style) = file.get_style(&current.style) {
            if style.alignment >= 4 {
                valign = 4;
            }
            if style.alignment >= 7 {
                valign = 9;
            }
            if matches!(style.alignment, 1 | 4 | 7) {
                halign = "L";
            }
            if matches!(style.alignment, 3 | 6 | 9) {
                halign = "R";
            }
            if style.italic {
                line_type = "I";
            }
        }

        if current.text.contains("\\i1") {
            line_type = "I";
        }

        let mut end = current.end;
        // End timestamp in TranStation is inclusive; subtract 1 frame when touching next start.
        if next_start > 0 && end.ms() == next_start {
            let prev_frame = fps.frame_at_time(end.ms(), TimeMode::End) - 1;
            end = Time::new(fps.time_at_frame(prev_frame, TimeMode::End));
        }

        format!(
            "SUB[{valign}{halign}{line_type} {}>{}]\n{}",
            ft.to_smpte(current.start),
            ft.to_smpte(end),
            current.text
        )
    }
}

impl SubtitleFormat for TranStationSubtitleFormat {
    fn name(&self) -> &'static str {
        "TranStation"
    }

    fn write_wildcards(&self) -> &'static [&'static str] {
        &["transtation.txt"]
    }

    fn write_string(&self, src: &AssFile, vfps: &Framerate) -> Result<String> {
        let fps = if vfps.is_loaded() {
            vfps.clone()
        } else {
            Framerate::from_rational(25, 1, false)?
        };

        let mut copy = src.clone();
        copy.sort_lines(AssFile::comp_start, None);
        strip_comments(&mut copy);
        recombine_overlaps(&mut copy);
        merge_identical(&mut copy);
        strip_tags(&mut copy);
        convert_newlines(&mut copy, "\n", true);

        let ft = SmpteFormatter::new(fps.clone(), ':');
        let mut out = String::new();

        for i in 0..copy.events.len() {
            let next_start = if i + 1 < copy.events.len() {
                copy.events[i + 1].start.ms()
            } else {
                -1
            };
            out.push_str(&Self::convert_line(&copy, &copy.events[i], &fps, &ft, next_start));
            out.push('\n');
            if i + 1 < copy.events.len() {
                out.push('\n');
            }
        }

        // Every TranStation file must end with this line
        out.push_str("SUB[\n");
        Ok(out)
    }
}
