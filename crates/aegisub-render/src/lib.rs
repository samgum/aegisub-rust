//! `aegisub-render`: Pure-Rust ASS subtitle renderer, subtitle overflow checker,
//! and cross-platform fonts lister / collector for `aegisub-rust` (SGMY Fork v3.5.1).
//!
//! Cross-platform across Windows, macOS, Linux, and Android (`aarch64-linux-android`).

pub mod fonts;
pub mod overflow;
pub mod provider;

use thiserror::Error;

/// The same OFL-licensed typeface is available to egui and ASS without a filesystem.
pub const BUNDLED_CJK_FONT: &[u8] = include_bytes!("../../../assets/fonts/NotoSansCJKsc-Regular.otf");

/// Unified error type for `aegisub-render`.
#[derive(Debug, Error)]
pub enum RenderError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("Zip archive error: {0}")]
    Zip(#[from] zip::result::ZipError),

    #[error("ASS error: {0}")]
    Ass(#[from] aegisub_ass::Error),

    #[error("Video error: {0}")]
    Video(#[from] aegisub_video::VideoError),

    #[error("Invalid destination: {0}")]
    InvalidDestination(String),

    #[error("Render error: {0}")]
    Render(String),
}

/// Convenience `Result` alias using [`RenderError`].
pub type Result<T> = std::result::Result<T, RenderError>;

// Top-level re-exports
pub use fonts::{
    collect_fonts, FontFileLister, FontInfo, FontMatchResult, FontsCollectorAction,
    FontsCollectorReport,
};
pub use overflow::{
    appears_auto_wrapped, is_outside_video, sample_times, OverflowConfig, OverflowMode,
    OverflowRange, OverflowResult, SubtitleOverflowChecker, MAX_CHARS_PER_FONT,
    MAX_FONT_CACHE_ENTRIES, MAX_RESULT_CACHE_ENTRIES,
};
pub use provider::{
    parse_ass_drawing, PureRustSubtitlesProvider, RenderedBounds, SubtitlesProvider,
};

#[cfg(test)]
mod integration_tests {
    use super::*;
    use aegisub_ass::{AssDialogue, AssFile};
    use aegisub_core::Time;
    use aegisub_video::VideoFrame;

    #[test]
    fn end_to_end_render_transform_karaoke_and_overflow_check() {
        let mut file = AssFile::new();
        file.load_default_with_resolution(false, Some((640, 360)));

        let mut d1 = AssDialogue::new();
        d1.start = Time::new(0);
        d1.end = Time::new(4000);
        d1.text = r"{\an5\pos(320,180)\t(0,2000,\frz45\fscx150)\kf100}Ka{\kf100}ra".to_string();
        file.events.push(d1.clone());

        let mut provider = PureRustSubtitlesProvider::without_system_fonts();
        provider.load_subtitles(&file, None);

        // Render onto both normal and vertically-flipped BGRA8 VideoFrames
        let mut frame = VideoFrame::new_blank(640, 360, false);
        provider.render(&mut frame, 1.0);
        assert!(frame.data.iter().any(|&v| v > 0));

        let mut flipped = VideoFrame::new_blank(640, 360, false);
        flipped.flipped = true;
        provider.render(&mut flipped, 1.0);
        assert!(flipped.data.iter().any(|&v| v > 0));

        // Exact overflow check on the animated centered line
        let checker = SubtitleOverflowChecker::new(OverflowConfig {
            enabled: true,
            mode: OverflowMode::RenderedWidth,
            character_limit: 42,
        });
        let res = checker.check_line(&file, &d1, 640, 360, &mut provider);
        assert!(!res.overflows);
    }

    #[test]
    fn vector_iclip_and_border_style_opaque_box_render_cleanly() {
        let mut file = AssFile::new();
        file.load_default_with_resolution(false, Some((320, 240)));
        file.styles[0].borderstyle = 3;
        file.styles[0].outline_w = 6.0;
        file.styles[0].shadow_w = 4.0;
        file.styles[0].update_data();

        let mut d = AssDialogue::new();
        d.start = Time::new(0);
        d.end = Time::new(2000);
        d.text = r"{\an7\pos(20,20)\iclip(1,m 0 0 l 10 0 10 10 0 10)}Boxed".to_string();
        file.events.push(d);

        let mut provider = PureRustSubtitlesProvider::without_system_fonts();
        provider.load_subtitles(&file, None);

        let bounds = provider.get_rendered_bounds(0.5, 320, 240);
        assert!(bounds.has_pixels);
        assert!(bounds.width() > 0 && bounds.height() > 0);
    }
}
