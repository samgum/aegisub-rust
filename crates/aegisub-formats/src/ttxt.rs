//! MPEG-4 Streaming Text TTXT XML (`.ttxt`) reader (v1.0 & v1.1) and v1.1 writer.
//!
//! Faithful port of `src/subtitle_format_ttxt.h` and `src/subtitle_format_ttxt.cpp`.

use aegisub_ass::{AssDialogue, AssFile};
use aegisub_core::time::Time;
use aegisub_core::vfr::Framerate;
use quick_xml::events::Event;
use quick_xml::Reader;

use crate::common::{
    convert_newlines, merge_identical, recombine_overlaps, strip_comments, strip_tags,
    SubtitleFormat,
};
use crate::{Error, Result};

/// MPEG-4 Streaming Text (`.ttxt`) format handler.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TtxtSubtitleFormat {
    /// Default duration (in milliseconds) for the trailing blank terminator sample.
    /// Matches upstream `Timing/Default Duration` (default: 5000 ms).
    pub default_duration_ms: i32,
}

impl Default for TtxtSubtitleFormat {
    fn default() -> Self {
        Self {
            default_duration_ms: 5000,
        }
    }
}

fn xml_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 16);
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

fn extract_attr(e: &quick_xml::events::BytesStart<'_>, target: &str) -> Option<String> {
    for attr_res in e.attributes() {
        let Ok(attr) = attr_res else { continue };
        let key = String::from_utf8_lossy(attr.key.as_ref());
        if key == target {
            let raw = String::from_utf8_lossy(&attr.value);
            return Some(
                quick_xml::escape::unescape(&raw)
                    .map(|c| c.into_owned())
                    .unwrap_or_else(|_| raw.into_owned()),
            );
        }
    }
    None
}

fn process_sample_v10_text(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut in_quote = false;
    let mut first = true;
    for ch in raw.chars() {
        if ch == '\'' {
            if !in_quote && !first {
                out.push_str("\\N");
            }
            first = false;
            in_quote = !in_quote;
        } else if in_quote {
            out.push(ch);
        }
    }
    out
}

fn finalize_sample(
    target: &mut AssFile,
    prev_idx: &mut Option<usize>,
    sample_time: &str,
    text: &str,
    version: i32,
) {
    let time = Time::from_ass_str(sample_time);
    if let Some(idx) = *prev_idx {
        target.events[idx].end = time;
    }

    if text.is_empty() {
        *prev_idx = None;
        return;
    }

    let mut diag = AssDialogue::new();
    diag.start = time;
    diag.end = Time::new(36_000_000 - 10);
    diag.text = if version == 0 {
        process_sample_v10_text(text)
    } else {
        text.replace('\r', "").replace('\n', "\\N")
    };
    target.events.push(diag);
    *prev_idx = Some(target.events.len() - 1);
}

impl SubtitleFormat for TtxtSubtitleFormat {
    fn name(&self) -> &'static str {
        "MPEG-4 Streaming Text"
    }

    fn read_wildcards(&self) -> &'static [&'static str] {
        &["ttxt"]
    }

    fn write_wildcards(&self) -> &'static [&'static str] {
        &["ttxt"]
    }

    fn read_str(&self, target: &mut AssFile, content: &str, _fps: &Framerate) -> Result<()> {
        target.load_default(false);

        let xml = content.strip_prefix('\u{FEFF}').unwrap_or(content);
        let mut reader = Reader::from_str(xml);
        reader.config_mut().trim_text(false);

        let mut saw_root = false;
        let mut version: i32 = -1;
        let mut depth: usize = 0;
        let mut in_sample = false;
        let mut cur_sample_time = String::new();
        let mut cur_sample_text = String::new();
        let mut prev_idx: Option<usize> = None;

        loop {
            match reader.read_event()? {
                Event::Start(e) => {
                    let name = String::from_utf8_lossy(e.name().as_ref()).into_owned();
                    if depth == 0 {
                        saw_root = true;
                        if name != "TextStream" {
                            return Err(Error::Parse("Invalid TTXT file.".into()));
                        }
                        let ver = extract_attr(&e, "version").unwrap_or_default();
                        version = match ver.as_str() {
                            "1.0" => 0,
                            "1.1" => 1,
                            other => {
                                return Err(Error::Parse(format!("Unknown TTXT version: {other}")));
                            }
                        };
                    } else if depth == 1 && name == "TextSample" {
                        in_sample = true;
                        cur_sample_time = extract_attr(&e, "sampleTime")
                            .unwrap_or_else(|| "00:00:00.000".to_string());
                        cur_sample_text = if version == 0 {
                            extract_attr(&e, "text").unwrap_or_default()
                        } else {
                            String::new()
                        };
                    }
                    depth += 1;
                }
                Event::Empty(e) => {
                    let name = String::from_utf8_lossy(e.name().as_ref()).into_owned();
                    if depth == 0 {
                        saw_root = true;
                        if name != "TextStream" {
                            return Err(Error::Parse("Invalid TTXT file.".into()));
                        }
                        let ver = extract_attr(&e, "version").unwrap_or_default();
                        version = match ver.as_str() {
                            "1.0" => 0,
                            "1.1" => 1,
                            other => {
                                return Err(Error::Parse(format!("Unknown TTXT version: {other}")));
                            }
                        };
                    } else if depth == 1 && name == "TextSample" {
                        let sample_time = extract_attr(&e, "sampleTime")
                            .unwrap_or_else(|| "00:00:00.000".to_string());
                        let sample_text = if version == 0 {
                            extract_attr(&e, "text").unwrap_or_default()
                        } else {
                            String::new()
                        };
                        finalize_sample(target, &mut prev_idx, &sample_time, &sample_text, version);
                    }
                }
                Event::Text(e) => {
                    if in_sample && version == 1 {
                        let raw = String::from_utf8_lossy(e.as_ref());
                        let unescaped = quick_xml::escape::unescape(&raw)
                            .map(|c| c.into_owned())
                            .unwrap_or_else(|_| raw.into_owned());
                        cur_sample_text.push_str(&unescaped);
                    }
                }
                Event::CData(e) => {
                    if in_sample && version == 1 {
                        cur_sample_text.push_str(&String::from_utf8_lossy(e.as_ref()));
                    }
                }
                Event::End(_) => {
                    depth = depth.saturating_sub(1);
                    if in_sample && depth == 1 {
                        finalize_sample(
                            target,
                            &mut prev_idx,
                            &cur_sample_time,
                            &cur_sample_text,
                            version,
                        );
                        in_sample = false;
                        cur_sample_time.clear();
                        cur_sample_text.clear();
                    }
                }
                Event::Eof => break,
                _ => {}
            }
        }

        if !saw_root {
            return Err(Error::Parse("Failed loading TTXT XML file.".into()));
        }

        if target.events.is_empty() {
            target.events.push(AssDialogue::new());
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
        strip_tags(&mut copy);
        convert_newlines(&mut copy, "\n", true);

        let last_time = copy.events.last().map(|e| e.end).unwrap_or_default();
        let mut terminator = AssDialogue::new();
        terminator.start = last_time;
        terminator.end = Time::new(last_time.ms().saturating_add(self.default_duration_ms));
        copy.events.push(terminator);

        let mut out = String::new();
        out.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
        out.push_str("<TextStream version=\"1.1\">\n");
        out.push_str("  <TextStreamHeader width=\"400\" height=\"60\" layer=\"0\" translation_x=\"0\" translation_y=\"0\">\n");
        out.push_str("    <TextSampleDescription horizontalJustification=\"center\" verticalJustification=\"bottom\" backColor=\"0 0 0 0\" verticalText=\"no\" fillTextRegion=\"no\" continuousKaraoke=\"no\" scroll=\"None\">\n");
        out.push_str("      <FontTable>\n");
        out.push_str("        <FontTableEntry fontName=\"Sans\" fontID=\"1\"/>\n");
        out.push_str("      </FontTable>\n");
        out.push_str("      <TextBox top=\"0\" left=\"0\" bottom=\"60\" right=\"400\"/>\n");
        out.push_str("      <Style styles=\"Normal\" fontID=\"1\" fontSize=\"18\" color=\"ff ff ff ff\"/>\n");
        out.push_str("    </TextSampleDescription>\n");
        out.push_str("  </TextStreamHeader>\n");

        let mut prev: Option<&AssDialogue> = None;
        for current in &copy.events {
            if let Some(p) = prev {
                if p.end != current.start {
                    out.push_str(&format!(
                        "  <TextSample sampleTime=\"0{}\" xml:space=\"preserve\"></TextSample>\n",
                        p.end.ass_formatted(true)
                    ));
                }
            }
            out.push_str(&format!(
                "  <TextSample sampleTime=\"0{}\" xml:space=\"preserve\">{}</TextSample>\n",
                current.start.ass_formatted(true),
                xml_escape(&current.text)
            ));
            prev = Some(current);
        }

        out.push_str("</TextStream>\n");
        Ok(out)
    }
}
