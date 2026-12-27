//! Adobe Encore (`.encore.txt`) SMPTE subtitle writer.
//!
//! Faithful port of `src/subtitle_format_encore.h` and `src/subtitle_format_encore.cpp`.

use aegisub_ass::AssFile;
use aegisub_core::time::SmpteFormatter;
use aegisub_core::vfr::Framerate;

use crate::common::{
    convert_newlines, merge_identical, recombine_overlaps, strip_comments, strip_tags,
    SubtitleFormat,
};
use crate::Result;

/// Adobe Encore (`.encore.txt`) subtitle format writer.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct EncoreSubtitleFormat;

impl SubtitleFormat for EncoreSubtitleFormat {
    fn name(&self) -> &'static str {
        "Adobe Encore"
    }

    fn write_wildcards(&self) -> &'static [&'static str] {
        &["encore.txt"]
    }

    fn write_string(&self, src: &AssFile, video_fps: &Framerate) -> Result<String> {
        let fps = if video_fps.is_loaded() {
            video_fps.clone()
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

        // Encore uses ';' for NTSC drop-frame and ':' for PAL/non-drop
        let sep = if fps.is_drop_frame() { ';' } else { ':' };
        let ft = SmpteFormatter::new(fps, sep);

        let mut out = String::new();
        for (idx, current) in copy.events.iter().enumerate() {
            out.push_str(&format!(
                "{} {} {} {}\n",
                idx + 1,
                ft.to_smpte(current.start),
                ft.to_smpte(current.end),
                current.text
            ));
        }

        Ok(out)
    }
}
