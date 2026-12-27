//! `aegisub-ass`: Complete ASS/SSA subtitle document model, parser, override tag engine,
//! export filter pipeline, resolution resampler, and editing controllers for `aegisub-rust`
//! (SGMY Fork v3.5.1).

pub mod attachment;
pub mod controllers;
pub mod dialogue;
pub mod exporter;
pub mod file;
pub mod info;
pub mod override_tag;
pub mod parser;
pub mod resampler;
pub mod style;

use thiserror::Error;

/// Unified error type for `aegisub-ass`.
#[derive(Debug, Error)]
pub enum Error {
    #[error("Core error: {0}")]
    Core(#[from] aegisub_core::Error),

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("ASS parse error: {0}")]
    Parse(String),

    #[error("Style parse error: {0}")]
    StyleParse(String),

    #[error("Dialogue parse error: {0}")]
    DialogueParse(String),

    #[error("Export filter error: {0}")]
    ExportFilter(String),

    #[error("Invalid regex: {0}")]
    Regex(#[from] regex::Error),

    #[error("Internal error: {0}")]
    Internal(String),
}

/// Convenience `Result` alias using [`Error`].
pub type Result<T> = std::result::Result<T, Error>;

/// Format a floating-point number with up to `precision` decimal places, stripping trailing
/// zeros and any trailing decimal point (matching upstream `float_to_string`).
pub fn float_to_string(val: f64, precision: usize) -> String {
    let v = if val == 0.0 || !val.is_finite() {
        0.0
    } else {
        val
    };
    let mut s = format!("{:.prec$}", v, prec = precision);
    if s.contains('.') {
        while s.ends_with('0') {
            s.pop();
        }
        if s.ends_with('.') {
            s.pop();
        }
    }
    if s == "-0" {
        return "0".to_string();
    }
    s
}

// Top-level re-exports
pub use attachment::{mangle_ttf_filename, unmangle_ttf_filename, AssAttachment, AssEntryGroup};
pub use controllers::{
    SearchField, SearchMatch, SearchReplaceEngine, SearchSettings, SelectionController,
    SubsController,
};
pub use dialogue::AssDialogue;
pub use exporter::{
    AssExportFilter, AssExportFilterRegistry, AssExporter, AssFixStylesFilter,
    AssTransformFramerateFilter,
};
pub use file::{AssExtradataEntry, AssFile, CommitType};
pub use info::{AssInfo, ProjectProperties};
pub use override_tag::{
    format_alpha_hex, parse_alpha_hex, parse_tags, prototype_count, strip_tags, update_text,
    AssDialogueBlock, AssDialogueBlockOverride, AssOverrideParameter, AssOverrideTag,
    AssParameterClass, VariableDataType,
};
pub use parser::{sanitize_line, AssParser};
pub use resampler::{resample_resolution, transform_drawing, ResampleARMode, ResampleSettings};
pub use style::{AssStyle, AssStyleStorage};

#[cfg(test)]
mod integration_tests {
    use super::*;
    use aegisub_core::time::Time;
    use aegisub_core::vfr::Framerate;
    use aegisub_core::ycbcr::{YCbCrMatrix, YCbCrRange};

    #[test]
    fn full_ass_roundtrip_serialize_and_reparse() {
        let mut file = AssFile::new();
        file.load_default_with_resolution(false, Some((1280, 720)));
        file.properties.video_file = "ep01.mkv".into();
        file.properties.active_row = 0;
        file.properties
            .automation_settings
            .insert("karaoke_templater".into(), "enabled=1".into());

        let extra_id = file.add_extradata("sgmy:meta", "foo,bar:baz");
        file.add_attachment_bytes("MyFont.ttf", b"TTF_FAKE_BINARY_DATA_1234567890");

        let mut d = AssDialogue::new();
        d.start = Time::new(1500);
        d.end = Time::new(4500);
        d.actor = "Narrator".into();
        d.extradata_ids = vec![extra_id];
        d.text = r"{\pos(640,360)\fad(200,200)}Hello {\i1}Aegisub{\i0}!".into();
        file.events.push(d);

        let serialized = file.to_ass_string(true);
        let reparsed = AssParser::parse_str(&serialized, false).unwrap();

        assert_eq!(reparsed.get_resolution(), (1280, 720));
        assert_eq!(reparsed.properties.video_file, "ep01.mkv");
        assert_eq!(
            reparsed
                .properties
                .automation_settings
                .get("karaoke_templater")
                .map(String::as_str),
            Some("enabled=1")
        );
        assert_eq!(reparsed.styles.len(), 1);
        assert_eq!(reparsed.attachments.len(), 1);
        assert_eq!(reparsed.attachments[0].get_filename(false), "MyFont.ttf");
        assert_eq!(
            reparsed.attachments[0].decode_bytes(),
            b"TTF_FAKE_BINARY_DATA_1234567890"
        );
        assert_eq!(reparsed.events.len(), 1);
        assert_eq!(reparsed.events[0].extradata_ids, vec![extra_id]);
        assert_eq!(reparsed.events[0].get_stripped_text(), "Hello Aegisub!");
        assert_eq!(reparsed.extradata.len(), 1);
        assert_eq!(reparsed.extradata[0].key, "sgmy:meta");
        assert_eq!(reparsed.extradata[0].value, "foo,bar:baz");
    }

    #[test]
    fn combined_resampler_exporter_and_controller_workflow() {
        let mut ctrl = SubsController::default();
        ctrl.file_mut().set_script_info("PlayResX", "640");
        ctrl.file_mut().set_script_info("PlayResY", "480");
        ctrl.file_mut().events[0].style = "UnknownStyle".into();
        ctrl.file_mut().events[0].start = Time::new(1000);
        ctrl.file_mut().events[0].end = Time::new(3000);
        ctrl.file_mut().events[0].text = r"{\pos(320,240)\c&H00FF00&}Test".into();
        ctrl.commit("setup", CommitType::DIAG_FULL | CommitType::SCRIPTINFO, None);

        resample_resolution(
            ctrl.file_mut(),
            ResampleSettings {
                margin: [0; 4],
                source_x: 640,
                source_y: 480,
                dest_x: 1920,
                dest_y: 1080,
                ar_mode: ResampleARMode::AddBorder,
                matrix_conversion: Some((
                    (YCbCrMatrix::Smpte170M, YCbCrRange::Mpeg),
                    (YCbCrMatrix::Bt709, YCbCrRange::Mpeg),
                )),
            },
        )
        .unwrap();
        ctrl.commit("resample", CommitType::SCRIPTINFO | CommitType::DIAG_FULL, None);

        let mut reg = AssExportFilterRegistry::new();
        reg.register(Box::new(AssFixStylesFilter::new()));
        reg.register(Box::new(AssTransformFramerateFilter::new(
            Framerate::from_fps(24.0).unwrap(),
            Framerate::from_fps(24.0).unwrap(),
        )));
        let mut exporter = AssExporter::new(reg);
        exporter.add_filter("Transform Framerate").unwrap();
        exporter.add_filter("Fix Styles").unwrap();

        let exported = exporter.export(ctrl.file()).unwrap();
        assert_eq!(exported.events[0].style, "Default");
        assert_eq!(exported.get_resolution(), (1920, 1080));

        // Undo brings resolution back to 640x480
        assert!(ctrl.undo());
        assert_eq!(ctrl.file().get_resolution(), (640, 480));
    }
}
