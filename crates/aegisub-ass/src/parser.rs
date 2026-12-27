//! ASS/SSA line-by-line state-machine parser.
//!
//! Faithful port of `src/ass_parser.h` and `src/ass_parser.cpp`.

use aegisub_core::string_codec::inline_string_decode;
use aegisub_core::uuencode::uu_decode_str;
use once_cell::sync::Lazy;
use regex::Regex;

use crate::attachment::{AssAttachment, AssEntryGroup};
use crate::dialogue::AssDialogue;
use crate::file::{AssExtradataEntry, AssFile};
use crate::info::{AssInfo, ProjectProperties};
use crate::style::AssStyle;
use crate::{Error, Result};

static EXTRADATA_LINE_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"^Data:[ \t]*(\d+),([^,]+),(.)(.*)$").expect("valid extradata regex"));

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ParserState {
    ScriptInfo,
    Style,
    Event,
    Font,
    Graphic,
    Metadata,
    Extradata,
    Unknown,
}

#[derive(Debug, Clone)]
struct PendingAttachment {
    group: AssEntryGroup,
    data: String,
}

/// State-machine parser for ASS v4+ and SSA v4 subtitle files.
#[derive(Debug, Clone)]
pub struct AssParser {
    /// Format version (`0` = SSA v4, `1` = ASS v4+).
    version: i32,
    state: ParserState,
    curr_attachment: Option<PendingAttachment>,
}

impl AssParser {
    /// Create a new `AssParser`. Pass `version = 1` for `.ass` and `version = 0` for `.ssa`.
    pub fn new(version: i32) -> Self {
        Self {
            version,
            state: ParserState::ScriptInfo,
            curr_attachment: None,
        }
    }

    /// Parse a full ASS/SSA string into an [`AssFile`].
    pub fn parse_str(content: &str, is_ssa: bool) -> Result<AssFile> {
        let mut file = AssFile::new();
        let mut parser = Self::new(if is_ssa { 0 } else { 1 });

        let content = content.strip_prefix('\u{FEFF}').unwrap_or(content);
        for line in content.lines() {
            let clean = line.trim_end_matches('\r');
            parser.add_line(&mut file, clean)?;
        }
        parser.finish(&mut file);
        file.reindex_rows();
        Ok(file)
    }

    /// Flush any in-progress attachment at EOF.
    pub fn finish(&mut self, target: &mut AssFile) {
        if let Some(att) = self.curr_attachment.take() {
            target
                .attachments
                .push(AssAttachment::from_raw_data(att.data, att.group));
        }
    }

    /// Feed a single line (without trailing `\r`/`\n`) into the parser state machine.
    pub fn add_line(&mut self, target: &mut AssFile, data: &str) -> Result<()> {
        // Special-case for attachments: attachment data takes precedence over section headers
        if self.curr_attachment.is_some() {
            return self.parse_attachment_line(target, data);
        }

        if data.is_empty() {
            return Ok(());
        }

        // Section header
        if data.starts_with('[') && data.ends_with(']') {
            let low = data.to_ascii_lowercase();
            match low.as_str() {
                "[v4 styles]" => {
                    self.version = 0;
                    self.state = ParserState::Style;
                }
                "[v4+ styles]" => {
                    self.version = 1;
                    self.state = ParserState::Style;
                }
                "[events]" => self.state = ParserState::Event,
                "[script info]" => self.state = ParserState::ScriptInfo,
                "[aegisub project garbage]" => self.state = ParserState::Metadata,
                "[aegisub extradata]" => self.state = ParserState::Extradata,
                "[graphics]" => self.state = ParserState::Graphic,
                "[fonts]" => self.state = ParserState::Font,
                _ => self.state = ParserState::Unknown,
            }
            return Ok(());
        }

        match self.state {
            ParserState::ScriptInfo => self.parse_script_info_line(target, data),
            ParserState::Style => self.parse_style_line(target, data),
            ParserState::Event => self.parse_event_line(target, data),
            ParserState::Font => {
                self.parse_font_line(data);
                Ok(())
            }
            ParserState::Graphic => {
                self.parse_graphics_line(data);
                Ok(())
            }
            ParserState::Metadata => {
                self.parse_metadata_line(target, data);
                Ok(())
            }
            ParserState::Extradata => {
                self.parse_extradata_line(target, data);
                Ok(())
            }
            ParserState::Unknown => Ok(()),
        }
    }

    fn parse_attachment_line(&mut self, target: &mut AssFile, data: &str) -> Result<()> {
        let is_filename = data.starts_with("fontname: ") || data.starts_with("filename: ");
        let valid_data = !data.is_empty()
            && data.len() <= 80
            && data.bytes().all(|b| (33..=96).contains(&b));

        if !valid_data || is_filename {
            self.finish(target);
            return self.add_line(target, data);
        }

        if let Some(ref mut att) = self.curr_attachment {
            att.data.push_str(data);
            att.data.push('\n');
        }

        if data.len() < 80 {
            self.finish(target);
        }

        Ok(())
    }

    fn parse_script_info_line(&mut self, target: &mut AssFile, data: &str) -> Result<()> {
        if data.starts_with(';') {
            return Ok(());
        }

        if let Some(rest) = data.strip_prefix("ScriptType:") {
            let version_str = rest.trim().to_ascii_lowercase();
            match version_str.as_str() {
                "v4.00" => self.version = 0,
                "v4.00+" => self.version = 1,
                _ => {
                    return Err(Error::Parse(format!(
                        "Unknown SSA file format version: {version_str}"
                    )));
                }
            }
        }

        // Collisions is unsupported and crashes VSFilter on malformed values
        if data.starts_with("Collisions:") {
            return Ok(());
        }

        let Some(pos) = data.find(':') else {
            return Ok(());
        };
        let key = &data[..pos];
        let value = data[pos + 1..].trim_start();

        if !process_property(&mut target.properties, key, value) {
            target.info.push(AssInfo::new(key, value));
        }
        Ok(())
    }

    fn parse_metadata_line(&self, target: &mut AssFile, rawdata: &str) {
        let data = sanitize_line(rawdata);
        let Some(pos) = data.find(':') else {
            return;
        };
        let key = &data[..pos];
        let value = data[pos + 1..].trim_start();
        process_property(&mut target.properties, key, value);
    }

    fn parse_style_line(&self, target: &mut AssFile, data: &str) -> Result<()> {
        if data.starts_with("Style:") {
            target.styles.push(AssStyle::parse(data, self.version)?);
        }
        Ok(())
    }

    fn parse_event_line(&self, target: &mut AssFile, data: &str) -> Result<()> {
        if data.starts_with("Dialogue:") || data.starts_with("Comment:") {
            target.events.push(AssDialogue::parse(data)?);
        }
        Ok(())
    }

    fn parse_font_line(&mut self, data: &str) {
        if data.starts_with("fontname: ") {
            self.curr_attachment = Some(PendingAttachment {
                group: AssEntryGroup::Font,
                data: format!("{data}\n"),
            });
        }
    }

    fn parse_graphics_line(&mut self, data: &str) {
        if data.starts_with("filename: ") {
            self.curr_attachment = Some(PendingAttachment {
                group: AssEntryGroup::Graphic,
                data: format!("{data}\n"),
            });
        }
    }

    fn parse_extradata_line(&self, target: &mut AssFile, rawdata: &str) {
        let data = sanitize_line(rawdata);
        let Some(caps) = EXTRADATA_LINE_RE.captures(&data) else {
            return;
        };

        let Ok(id) = caps[1].parse::<u32>() else {
            return;
        };
        let key = inline_string_decode(&caps[2]);
        let value_type = &caps[3];
        let raw_val = &caps[4];

        let value = match value_type {
            "e" => inline_string_decode(raw_val),
            "u" => {
                let bytes = uu_decode_str(raw_val);
                String::from_utf8_lossy(&bytes).into_owned()
            }
            _ => String::new(),
        };

        target.next_extradata_id = target.next_extradata_id.max(id.saturating_add(1));
        target.extradata.push(AssExtradataEntry { id, key, value });
    }
}

/// Replace embedded NUL characters (`'\0'`) with the Unicode replacement character `U+FFFD`.
pub fn sanitize_line(data: &str) -> String {
    if data.contains('\0') {
        data.replace('\0', "\u{FFFD}")
    } else {
        data.to_string()
    }
}

fn process_property(props: &mut ProjectProperties, key: &str, value: &str) -> bool {
    match key {
        "Automation Scripts" => props.automation_scripts = value.to_string(),
        "Export Filters" => props.export_filters = value.to_string(),
        "Export Encoding" => props.export_encoding = value.to_string(),
        "Last Style Storage" => props.style_storage = value.to_string(),
        "Audio URI" | "Audio File" => props.audio_file = value.to_string(),
        "Video File" => props.video_file = value.to_string(),
        "Timecodes File" => props.timecodes_file = value.to_string(),
        "Keyframes File" => props.keyframes_file = value.to_string(),
        "Video Zoom Percent" | "Aegisub Video Zoom Percent" => {
            if let Ok(v) = value.trim().parse::<f64>() {
                props.video_zoom = v;
            }
        }
        "Scroll Position" | "Aegisub Scroll Position" => {
            if let Ok(v) = value.trim().parse::<i32>() {
                props.scroll_position = v;
            }
        }
        "Active Line" | "Aegisub Active Line" => {
            if let Ok(v) = value.trim().parse::<i32>() {
                props.active_row = v;
            }
        }
        "Video Position" | "Aegisub Video Position" => {
            if let Ok(v) = value.trim().parse::<i32>() {
                props.video_position = v;
            }
        }
        "Video AR Mode" => {
            if let Ok(v) = value.trim().parse::<i32>() {
                props.ar_mode = v;
            }
        }
        "Video AR Value" => {
            if let Ok(v) = value.trim().parse::<f64>() {
                props.ar_value = v;
            }
        }
        _ => {
            if let Some(setting_key) = key.strip_prefix("Automation Settings ") {
                props
                    .automation_settings
                    .insert(setting_key.to_string(), value.to_string());
                return true;
            }
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use aegisub_core::uuencode::uu_encode;

    #[test]
    fn parse_complete_ass_with_garbage_attachments_and_extradata() {
        let font_bytes = vec![0x42u8; 70]; // > 60 bytes -> 80-char line + short line
        let font_uu = uu_encode(&font_bytes, true);
        let extra_uu = uu_encode(b"binary\x01payload", false);

        let script = format!(
            "\u{FEFF}[Script Info]\r\n\
; comment ignored\r\n\
Title: Test Script\r\n\
ScriptType: v4.00+\r\n\
Collisions: Normal\r\n\
PlayResX: 1920\r\n\
PlayResY: 1080\r\n\
\r\n\
[Aegisub Project Garbage]\r\n\
Video File: movie.mkv\r\n\
Audio URI: audio.flac\r\n\
Video Zoom Percent: 1.5\r\n\
Active Line: 1\r\n\
Automation Settings my_script: key=val\0end\r\n\
\r\n\
[V4+ Styles]\r\n\
Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding\r\n\
Style: Default,Arial,48,&H00FFFFFF,&H000000FF,&H00000000,&H00000000,0,0,0,0,100,100,0,0,1,2,2,2,10,10,10,1\r\n\
\r\n\
[Fonts]\r\n\
fontname: TestFont_0.ttf\r\n\
{font_uu}\r\n\
\r\n\
[Events]\r\n\
Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\r\n\
Dialogue: 0,0:00:01.00,0:00:03.00,Default,Bob,0,0,0,,{{=0=1}}Hello!\r\n\
\r\n\
[Aegisub Extradata]\r\n\
Data: 0,my#3Akey,ehello#2Cworld\r\n\
Data: 1,bin_key,u{extra_uu}\r\n"
        );

        let file = AssParser::parse_str(&script, false).unwrap();
        assert_eq!(file.get_script_info("Title"), "Test Script");
        // Collisions must be stripped
        assert_eq!(file.get_script_info("Collisions"), "");
        assert_eq!(file.get_resolution(), (1920, 1080));

        assert_eq!(file.properties.video_file, "movie.mkv");
        assert_eq!(file.properties.audio_file, "audio.flac");
        assert_eq!(file.properties.video_zoom, 1.5);
        assert_eq!(file.properties.active_row, 1);
        assert_eq!(
            file.properties.automation_settings.get("my_script").map(String::as_str),
            Some("key=val\u{FFFD}end")
        );

        assert_eq!(file.styles.len(), 1);
        assert_eq!(file.attachments.len(), 1);
        assert_eq!(file.attachments[0].get_filename(false), "TestFont.ttf");
        assert_eq!(file.attachments[0].decode_bytes(), font_bytes);

        assert_eq!(file.events.len(), 1);
        assert_eq!(file.events[0].extradata_ids, vec![0, 1]);
        assert_eq!(file.events[0].text, "Hello!");

        assert_eq!(file.extradata.len(), 2);
        assert_eq!(file.extradata[0].key, "my:key");
        assert_eq!(file.extradata[0].value, "hello,world");
        assert_eq!(file.extradata[1].key, "bin_key");
        assert_eq!(file.extradata[1].value, "binary\x01payload");
        assert_eq!(file.next_extradata_id, 2);
    }

    #[test]
    fn attachment_precedence_and_exact_80_char_termination() {
        // 60 bytes -> exactly 80 chars, followed immediately by [Events]
        let payload = vec![0x55u8; 60];
        let uu = uu_encode(&payload, true);
        assert_eq!(uu.len(), 80);

        let script = format!(
            "[Fonts]\nfontname: Exact80_0.ttf\n{uu}\n[Events]\nDialogue: 0,0:00:00.00,0:00:01.00,Default,,0,0,0,,After\n"
        );
        let file = AssParser::parse_str(&script, false).unwrap();
        assert_eq!(file.attachments.len(), 1);
        assert_eq!(file.attachments[0].decode_bytes(), payload);
        // Wait: '[Events]' has '[' (91) and ']' (93) and 'E','v','e','n','t','s' (all in 33..=96?!).
        // Let's check: 'v' is 118 (> 96), so '[Events]' has invalid UU chars -> terminates attachment & parses section!
        assert_eq!(file.events.len(), 1);
        assert_eq!(file.events[0].text, "After");
    }

    #[test]
    fn unknown_script_type_fails() {
        let bad = "[Script Info]\nScriptType: v9.99\n";
        assert!(AssParser::parse_str(bad, false).is_err());
    }
}
