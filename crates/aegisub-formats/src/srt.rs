//! SubRip (`.srt`) reader, writer, and HTML-to-ASS tag converter (`SrtTagParser`).
//!
//! Faithful port of `src/subtitle_format_srt.h` and `src/subtitle_format_srt.cpp`.

use aegisub_ass::{AssDialogue, AssDialogueBlock, AssFile};
use aegisub_core::color::Color;
use aegisub_core::time::Time;
use aegisub_core::vfr::Framerate;
use once_cell::sync::Lazy;
use regex::Regex;

use crate::common::{
    convert_newlines, merge_identical, recombine_overlaps, strip_comments, SubtitleFormat,
};
use crate::{Error, Result};

static SRT_TAG_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?i)<(/?b|/?i|/?u|/?s|/?font)([^>]*)>").expect("valid srt tag re"));

static SRT_ATTR_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r#"(?i)^[[:space:]]+(face|size|color)=('[^']*'|"[^"]*"|[^[:space:]]+)"#)
        .expect("valid srt attr re")
});

static SRT_TIMESTAMP_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r"^([0-9]{1,2}:[0-9]{1,2}:[0-9]{1,2}[,.][0-9]+)\s*-->\s*([0-9]{1,2}:[0-9]{1,2}:[0-9]{1,2}[,.][0-9]+)",
    )
    .expect("valid srt timestamp re")
});

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TagType {
    Unknown,
    BoldOpen,
    BoldClose,
    ItalicsOpen,
    ItalicsClose,
    UnderlineOpen,
    UnderlineClose,
    StrikeoutOpen,
    StrikeoutClose,
    FontOpen,
    FontClose,
}

fn type_from_name(tag: &str) -> TagType {
    match tag {
        "b" => TagType::BoldOpen,
        "/b" => TagType::BoldClose,
        "i" => TagType::ItalicsOpen,
        "/i" => TagType::ItalicsClose,
        "u" => TagType::UnderlineOpen,
        "/u" => TagType::UnderlineClose,
        "s" => TagType::StrikeoutOpen,
        "/s" => TagType::StrikeoutClose,
        "font" => TagType::FontOpen,
        "/font" => TagType::FontClose,
        _ => TagType::Unknown,
    }
}

struct ToggleTag {
    tag: char,
    level: i32,
}

impl ToggleTag {
    fn new(tag: char) -> Self {
        Self { tag, level: 0 }
    }

    fn open(&mut self, out: &mut String) {
        if self.level == 0 {
            out.push_str("{\\");
            out.push(self.tag);
            out.push_str("1}");
        }
        self.level += 1;
    }

    fn close(&mut self, out: &mut String) {
        if self.level == 1 {
            out.push_str("{\\");
            out.push(self.tag);
            out.push('}');
        }
        if self.level > 0 {
            self.level -= 1;
        }
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct FontAttribs {
    face: String,
    size: String,
    color: String,
}

/// Converter for SubRip HTML-style inline formatting tags (`<b>`, `<i>`, `<u>`, `<s>`, `<font>`)
/// into ASS override tags with full nesting-stack tracking.
#[derive(Debug, Default, Clone, Copy)]
pub struct SrtTagParser;

impl SrtTagParser {
    /// Create a new `SrtTagParser`.
    pub fn new() -> Self {
        Self
    }

    /// Convert an SRT text payload containing HTML tags into ASS override-tagged text.
    pub fn to_ass(&self, srt: &str) -> String {
        let mut bold = ToggleTag::new('b');
        let mut italic = ToggleTag::new('i');
        let mut underline = ToggleTag::new('u');
        let mut strikeout = ToggleTag::new('s');
        let mut font_stack: Vec<FontAttribs> = Vec::new();

        let mut ass = String::with_capacity(srt.len());
        let mut cursor = 0usize;

        while cursor < srt.len() {
            let Some(caps) = SRT_TAG_RE.captures(&srt[cursor..]) else {
                ass.push_str(&srt[cursor..]);
                break;
            };

            let full = caps.get(0).unwrap();
            ass.push_str(&srt[cursor..cursor + full.start()]);
            cursor += full.end();

            let tag_name = caps[1].to_ascii_lowercase();
            let tag_attrs = &caps[2];

            match type_from_name(&tag_name) {
                TagType::BoldOpen => bold.open(&mut ass),
                TagType::BoldClose => bold.close(&mut ass),
                TagType::ItalicsOpen => italic.open(&mut ass),
                TagType::ItalicsClose => italic.close(&mut ass),
                TagType::UnderlineOpen => underline.open(&mut ass),
                TagType::UnderlineClose => underline.close(&mut ass),
                TagType::StrikeoutOpen => strikeout.open(&mut ass),
                TagType::StrikeoutClose => strikeout.close(&mut ass),
                TagType::FontOpen => {
                    let old_attribs = font_stack.last().cloned().unwrap_or_default();
                    let mut new_attribs = old_attribs.clone();

                    let mut attr_cursor = 0usize;
                    while let Some(acaps) = SRT_ATTR_RE.captures(&tag_attrs[attr_cursor..]) {
                        let attr_name = acaps[1].to_ascii_lowercase();
                        let mut attr_value = acaps[2].to_string();

                        if attr_value.len() >= 2 {
                            let bytes = attr_value.as_bytes();
                            if (bytes[0] == b'\'' || bytes[0] == b'"')
                                && bytes[bytes.len() - 1] == bytes[0]
                            {
                                attr_value = attr_value[1..attr_value.len() - 1].to_string();
                            }
                        }

                        match attr_name.as_str() {
                            "face" => new_attribs.face = format!("{{\\fn{attr_value}}}"),
                            "size" => new_attribs.size = format!("{{\\fs{attr_value}}}"),
                            "color" => {
                                let col = Color::parse(&attr_value).unwrap_or_default();
                                new_attribs.color =
                                    format!("{{\\c{}}}", col.ass_override_formatted());
                            }
                            _ => {}
                        }

                        attr_cursor += acaps.get(0).unwrap().end();
                    }

                    if new_attribs.face != old_attribs.face {
                        ass.push_str(&new_attribs.face);
                    }
                    if new_attribs.size != old_attribs.size {
                        ass.push_str(&new_attribs.size);
                    }
                    if new_attribs.color != old_attribs.color {
                        ass.push_str(&new_attribs.color);
                    }

                    font_stack.push(new_attribs);
                }
                TagType::FontClose => {
                    let Some(cur_attribs) = font_stack.pop() else {
                        continue;
                    };
                    let old_attribs = font_stack.last().cloned().unwrap_or_default();

                    if cur_attribs.face != old_attribs.face {
                        if old_attribs.face.is_empty() {
                            ass.push_str("{\\fn}");
                        } else {
                            ass.push_str(&old_attribs.face);
                        }
                    }
                    if cur_attribs.size != old_attribs.size {
                        if old_attribs.size.is_empty() {
                            ass.push_str("{\\fs}");
                        } else {
                            ass.push_str(&old_attribs.size);
                        }
                    }
                    if cur_attribs.color != old_attribs.color {
                        if old_attribs.color.is_empty() {
                            ass.push_str("{\\c}");
                        } else {
                            ass.push_str(&old_attribs.color);
                        }
                    }
                }
                TagType::Unknown => {
                    ass.push('<');
                    ass.push_str(&tag_name);
                    ass.push_str(tag_attrs);
                    ass.push('>');
                }
            }
        }

        ass.replace("}{", "")
    }
}

/// Convert ASS `\b`, `\i`, `\s`, `\u` override tags back into SRT HTML tags,
/// automatically closing any unclosed tags at the end of the line.
pub fn convert_ass_tags_to_srt(diag: &AssDialogue) -> String {
    let mut tag_states: [(char, bool); 4] = [
        ('b', false),
        ('i', false),
        ('s', false),
        ('u', false),
    ];

    let mut final_str = String::new();
    for block in diag.parse_tags() {
        match block {
            AssDialogueBlock::Override(ovr) => {
                for tag in &ovr.tags {
                    if !tag.is_valid() || tag.name.len() != 2 {
                        continue;
                    }
                    let tag_ch = tag.name.as_bytes()[1] as char;
                    for (state_ch, state_val) in &mut tag_states {
                        if *state_ch != tag_ch {
                            continue;
                        }
                        let temp = tag
                            .params
                            .first()
                            .map(|p| p.get_bool(false))
                            .unwrap_or(false);
                        if temp && !*state_val {
                            final_str.push('<');
                            final_str.push(*state_ch);
                            final_str.push('>');
                        } else if !temp && *state_val {
                            final_str.push_str("</");
                            final_str.push(*state_ch);
                            final_str.push('>');
                        }
                        *state_val = temp;
                    }
                }
            }
            AssDialogueBlock::Plain(text) => final_str.push_str(&text),
            AssDialogueBlock::Drawing { .. } | AssDialogueBlock::Comment(_) => {}
        }
    }

    for (state_ch, state_val) in tag_states {
        if state_val {
            final_str.push_str("</");
            final_str.push(state_ch);
            final_str.push('>');
        }
    }

    final_str
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ParseState {
    Initial,
    Timestamp,
    FirstLineOfBody,
    RestOfBody,
    LastWasBlank,
}

/// SubRip (`.srt`) subtitle format handler.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct SrtSubtitleFormat;

impl SubtitleFormat for SrtSubtitleFormat {
    fn name(&self) -> &'static str {
        "SubRip"
    }

    fn read_wildcards(&self) -> &'static [&'static str] {
        &["srt"]
    }

    fn write_wildcards(&self) -> &'static [&'static str] {
        &["srt"]
    }

    fn can_save(&self, file: &AssFile) -> bool {
        if !file.attachments.is_empty() {
            return false;
        }
        for line in &file.events {
            if line.style != "Default" {
                return false;
            }
            for block in line.parse_tags() {
                if let AssDialogueBlock::Override(ovr) = block {
                    for tag in &ovr.tags {
                        if tag.name.len() != 2 {
                            return false;
                        }
                        let ch = tag.name.as_bytes()[1];
                        if !matches!(ch, b'b' | b'i' | b's' | b'u') {
                            return false;
                        }
                    }
                }
            }
        }
        true
    }

    fn read_str(&self, target: &mut AssFile, content: &str, _fps: &Framerate) -> Result<()> {
        target.load_default(false);

        let tag_parser = SrtTagParser::new();
        let content = content.strip_prefix('\u{FEFF}').unwrap_or(content);

        let mut state = ParseState::Initial;
        let mut line_num: usize = 0;
        let mut linebreak_debt: usize = 0;
        let mut active_idx: Option<usize> = None;
        let mut text = String::new();

        for raw_line in content.lines() {
            line_num += 1;
            let text_line = raw_line.trim();
            let mut ts_pair: Option<(Time, Time)> = None;

            match state {
                ParseState::Initial => {
                    if text_line.is_empty() {
                        continue;
                    }
                    if text_line.bytes().all(|b| b.is_ascii_digit()) {
                        state = ParseState::Timestamp;
                    } else if let Some(caps) = SRT_TIMESTAMP_RE.captures(text_line) {
                        ts_pair = Some((
                            Time::from_ass_str(&caps[1]),
                            Time::from_ass_str(&caps[2]),
                        ));
                    } else {
                        return Err(Error::Parse(format!(
                            "Parsing SRT: Expected subtitle index at line {line_num}"
                        )));
                    }
                }
                ParseState::Timestamp => {
                    if let Some(caps) = SRT_TIMESTAMP_RE.captures(text_line) {
                        ts_pair = Some((
                            Time::from_ass_str(&caps[1]),
                            Time::from_ass_str(&caps[2]),
                        ));
                    } else {
                        return Err(Error::Parse(format!(
                            "Parsing SRT: Expected timestamp pair at line {line_num}"
                        )));
                    }
                }
                ParseState::FirstLineOfBody => {
                    if text_line.is_empty() {
                        state = ParseState::LastWasBlank;
                        linebreak_debt = 0;
                    } else {
                        text.push_str(text_line);
                        state = ParseState::RestOfBody;
                    }
                }
                ParseState::RestOfBody => {
                    if text_line.is_empty() {
                        state = ParseState::LastWasBlank;
                        linebreak_debt = 1;
                    } else {
                        text.push_str("\\N");
                        text.push_str(text_line);
                    }
                }
                ParseState::LastWasBlank => {
                    linebreak_debt += 1;
                    if text_line.is_empty() {
                        continue;
                    }
                    if text_line.bytes().all(|b| b.is_ascii_digit()) {
                        state = ParseState::Timestamp;
                    } else if let Some(caps) = SRT_TIMESTAMP_RE.captures(text_line) {
                        ts_pair = Some((
                            Time::from_ass_str(&caps[1]),
                            Time::from_ass_str(&caps[2]),
                        ));
                    } else {
                        for _ in 0..linebreak_debt {
                            text.push_str("\\N");
                        }
                        linebreak_debt = 0;
                        text.push_str(text_line);
                        state = ParseState::RestOfBody;
                    }
                }
            }

            if let Some((start, end)) = ts_pair {
                if let Some(idx) = active_idx {
                    target.events[idx].text = tag_parser.to_ass(&text);
                    text.clear();
                }

                let mut line = AssDialogue::new();
                line.start = start;
                line.end = end;
                target.events.push(line);
                active_idx = Some(target.events.len() - 1);
                state = ParseState::FirstLineOfBody;
            }
        }

        if state == ParseState::Timestamp || state == ParseState::FirstLineOfBody {
            return Err(Error::Parse("Parsing SRT: Incomplete file".into()));
        }

        if let Some(idx) = active_idx {
            target.events[idx].text = tag_parser.to_ass(&text);
        }

        target.reindex_rows();
        Ok(())
    }

    fn write_string(&self, src: &AssFile, _fps: &Framerate) -> Result<String> {
        let mut copy = src.clone();
        copy.sort_lines(AssFile::comp_start, None);
        strip_comments(&mut copy);
        recombine_overlaps(&mut copy);
        merge_identical(&mut copy);
        convert_newlines(&mut copy, "\n", false);

        let mut out = String::new();
        for (idx, current) in copy.events.iter().enumerate() {
            out.push_str(&(idx + 1).to_string());
            out.push('\n');
            out.push_str(&current.start.srt_formatted());
            out.push_str(" --> ");
            out.push_str(&current.end.srt_formatted());
            out.push('\n');
            out.push_str(&convert_ass_tags_to_srt(current));
            out.push_str("\n\n");
        }
        Ok(out)
    }
}
