//! TTML / DFXP (`.ttml`, `.dfxp`, `.xml`) reader & writer including Apple Music
//! `iTunesMetadata` (`ttm:agent`, `itunes:songPart`, translations, transliterations,
//! `ttm:role="x-bg"` background vocals, and word-level `\kf` karaoke).
//!
//! Faithful port of SGMY Fork `src/subtitle_format_ttml.cpp`.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::Read;
use std::path::Path;

use aegisub_ass::{AssDialogue, AssFile};
use aegisub_core::time::Time;
use aegisub_core::vfr::Framerate;
use quick_xml::events::Event;
use quick_xml::Reader;

use crate::common::{has_extension, SubtitleFormat};
use crate::{Error, Result};

fn parse_double_strict(s: &str) -> Option<f64> {
    if s.is_empty() || s.len() >= 64 {
        return None;
    }
    if s.bytes().any(|b| b.is_ascii_whitespace()) {
        return None;
    }
    let val = s.parse::<f64>().ok()?;
    if !val.is_finite() || val < 0.0 {
        return None;
    }
    Some(val)
}

fn to_milliseconds(amount: f64, scale: f64) -> Option<i64> {
    let ms = amount * scale;
    if !ms.is_finite() || ms < 0.0 || ms > i32::MAX as f64 {
        return None;
    }
    Some(ms.round() as i64)
}

/// Parse a TTML clock-time or offset-time value into milliseconds.
/// Supports `"HH:MM:SS.mmm"`, `"MM:SS.mmm"`, `"SS.mmm"`, `"123ms"`, `"4.5s"`, `"2m"`, `"1h"`.
pub fn parse_ttml_time(value: &str) -> Option<i64> {
    let value = value.trim();
    if value.is_empty() {
        return None;
    }

    let last_byte = *value.as_bytes().last()?;
    if !last_byte.is_ascii_digit() {
        let (num, suffix) = if let Some(prefix) = value.strip_suffix("ms") {
            (prefix, "ms")
        } else {
            let split = value.len() - 1;
            if !value.is_char_boundary(split) {
                return None;
            }
            (&value[..split], &value[split..])
        };
        let amount = parse_double_strict(num)?;
        return match suffix {
            "ms" => to_milliseconds(amount, 1.0),
            "s" => to_milliseconds(amount, 1000.0),
            "m" => to_milliseconds(amount, 60_000.0),
            "h" => to_milliseconds(amount, 3_600_000.0),
            _ => None,
        };
    }

    let Some(first_colon) = value.find(':') else {
        let seconds = parse_double_strict(value)?;
        return to_milliseconds(seconds, 1000.0);
    };

    let last_colon = value.rfind(':')?;
    let seconds_part = value[last_colon + 1..].replace(',', ".");
    let seconds = parse_double_strict(&seconds_part)?;
    if seconds >= 60.0 {
        return None;
    }

    let parse_int = |part: &str| -> Option<i64> {
        if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        part.parse::<i64>().ok()
    };

    let (hours, minutes) = if first_colon == last_colon {
        (0i64, parse_int(&value[..first_colon])?)
    } else {
        let h = parse_int(&value[..first_colon])?;
        let m = parse_int(&value[first_colon + 1..last_colon])?;
        if m >= 60 {
            return None;
        }
        (h, m)
    };

    to_milliseconds((hours as f64) * 3600.0 + (minutes as f64) * 60.0 + seconds, 1000.0)
}

/// Sniff a prefix buffer (up to 4096 bytes) to determine whether an `.xml` file has a
/// `<tt>` (or `<prefix:tt>`) root element, skipping BOM, XML declarations, comments, and DOCTYPE.
pub fn looks_like_ttml(prefix: &[u8]) -> bool {
    if prefix.starts_with(&[0xff, 0xfe]) || prefix.starts_with(&[0xfe, 0xff])
        || prefix.starts_with(&[0, 0, 0xfe, 0xff])
    {
        let (encoding, _) = aegisub_core::charset::detect_encoding(prefix);
        return aegisub_core::charset::decode_bytes(prefix, &encoding)
            .is_ok_and(|xml| looks_like_ttml_utf8(xml.as_bytes()));
    }
    looks_like_ttml_utf8(prefix)
}

fn looks_like_ttml_utf8(mut prefix: &[u8]) -> bool {
    if prefix.starts_with(&[0xEF, 0xBB, 0xBF]) {
        prefix = &prefix[3..];
    }

    let mut pos = 0usize;
    while pos < prefix.len() {
        while pos < prefix.len() && prefix[pos].is_ascii_whitespace() {
            pos += 1;
        }
        if pos >= prefix.len() || prefix[pos] != b'<' {
            return false;
        }

        let rest = &prefix[pos..];
        if rest.starts_with(b"<?") {
            let Some(rel) = find_bytes(&rest[2..], b"?>") else {
                return false;
            };
            pos += 2 + rel + 2;
            continue;
        }
        if rest.starts_with(b"<!--") {
            let Some(rel) = find_bytes(&rest[4..], b"-->") else {
                return false;
            };
            pos += 4 + rel + 3;
            continue;
        }
        if rest.starts_with(b"<!") {
            let Some(rel) = rest[2..].iter().position(|&b| b == b'>') else {
                return false;
            };
            pos += 2 + rel + 1;
            continue;
        }

        let name_start = pos + 1;
        let mut name_end = name_start;
        while name_end < prefix.len()
            && !prefix[name_end].is_ascii_whitespace()
            && prefix[name_end] != b'>'
            && prefix[name_end] != b'/'
        {
            name_end += 1;
        }
        let tag = &prefix[name_start..name_end];
        let local = match tag.iter().position(|&b| b == b':') {
            Some(c) => &tag[c + 1..],
            None => tag,
        };
        return local == b"tt";
    }
    false
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

#[derive(Debug, Clone)]
enum XmlNode {
    Element(XmlElement),
    Text(String),
    CData(String),
}

#[derive(Debug, Clone)]
struct XmlElement {
    name: String,
    attrs: Vec<(String, String)>,
    children: Vec<XmlNode>,
}

impl XmlElement {
    fn local_name(&self) -> &str {
        match self.name.find(':') {
            Some(pos) => &self.name[pos + 1..],
            None => &self.name,
        }
    }

    fn is_element(&self, local: &str) -> bool {
        self.local_name() == local
    }

    fn get_local_attr(&self, local_name: &str) -> Option<&str> {
        for (k, v) in &self.attrs {
            let local = match k.find(':') {
                Some(pos) => &k[pos + 1..],
                None => k.as_str(),
            };
            if local == local_name {
                return Some(v.as_str());
            }
        }
        None
    }
}

fn parse_xml_dom(xml: &str) -> Result<Vec<XmlElement>> {
    let xml = xml.strip_prefix('\u{FEFF}').unwrap_or(xml);
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(false);

    let mut stack: Vec<XmlElement> = Vec::new();
    let mut roots: Vec<XmlElement> = Vec::new();

    loop {
        match reader.read_event()? {
            Event::Start(e) => {
                let elem = build_xml_element(&e)?;
                stack.push(elem);
            }
            Event::Empty(e) => {
                let elem = build_xml_element(&e)?;
                if let Some(parent) = stack.last_mut() {
                    parent.children.push(XmlNode::Element(elem));
                } else {
                    roots.push(elem);
                }
            }
            Event::End(_) => {
                let Some(elem) = stack.pop() else {
                    return Err(Error::Parse("Malformed TTML XML: unexpected closing tag".into()));
                };
                if let Some(parent) = stack.last_mut() {
                    parent.children.push(XmlNode::Element(elem));
                } else {
                    roots.push(elem);
                }
            }
            Event::Text(e) => {
                if let Some(parent) = stack.last_mut() {
                    let raw = String::from_utf8_lossy(e.as_ref());
                    let text = quick_xml::escape::unescape(&raw)
                        .map(|c| c.into_owned())
                        .unwrap_or_else(|_| raw.into_owned());
                    parent.children.push(XmlNode::Text(text));
                }
            }
            Event::CData(e) => {
                if let Some(parent) = stack.last_mut() {
                    let text = String::from_utf8_lossy(e.as_ref()).into_owned();
                    parent.children.push(XmlNode::CData(text));
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }

    if !stack.is_empty() {
        return Err(Error::Parse("Malformed TTML XML: unclosed element".into()));
    }

    Ok(roots)
}

fn build_xml_element(e: &quick_xml::events::BytesStart<'_>) -> Result<XmlElement> {
    let name = String::from_utf8_lossy(e.name().as_ref()).into_owned();
    let mut attrs = Vec::new();
    for attr_res in e.attributes() {
        let attr = attr_res.map_err(|err| Error::Parse(format!("Invalid XML attribute: {err}")))?;
        let key = String::from_utf8_lossy(attr.key.as_ref()).into_owned();
        let raw_val = String::from_utf8_lossy(&attr.value);
        let val = quick_xml::escape::unescape(&raw_val)
            .map(|c| c.into_owned())
            .unwrap_or_else(|_| raw_val.into_owned());
        attrs.push((key, val));
    }
    Ok(XmlElement {
        name,
        attrs,
        children: Vec::new(),
    })
}

fn format_ttml_time(ms: i64) -> String {
    let ms = ms.max(0);
    let frac = ms % 1000;
    let total_sec = ms / 1000;
    let sec = total_sec % 60;
    let total_min = total_sec / 60;
    let min = total_min % 60;
    let hrs = total_min / 60;
    format!("{hrs:02}:{min:02}:{sec:02}.{frac:03}")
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

fn sanitize_xml_id(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() + 2);
    for b in raw.bytes() {
        if b.is_ascii_alphanumeric() || b == b'_' || b == b'-' || b == b'.' {
            out.push(b as char);
        } else {
            out.push('_');
        }
    }
    if out.is_empty()
        || (!out.as_bytes()[0].is_ascii_alphabetic() && out.as_bytes()[0] != b'_')
    {
        out.insert(0, 'v');
    }
    out
}

fn has_ttml_karaoke_tag(raw_text: &str) -> bool {
    raw_text.contains("\\k") || raw_text.contains("\\K")
}

fn escape_and_break_xml(text: &str) -> String {
    let normalized = text.replace("\\h", " ").replace("\\n", "\\N");
    let mut out = String::new();
    let mut first = true;
    for part in normalized.split("\\N") {
        if !first {
            out.push_str("<br/>");
        }
        first = false;
        out.push_str(&xml_escape(part));
    }
    out
}

fn build_effect_label(song_part: &str, role_tag: &str) -> String {
    let mut out = String::new();
    if !song_part.is_empty() {
        out.push_str("songPart:");
        out.push_str(song_part);
    }
    if !role_tag.is_empty() {
        if !out.is_empty() {
            out.push(';');
        }
        out.push_str(role_tag);
    }
    out
}

/// TTML1 §§6.2 & 10.3.1. The media time base may express both paragraph
/// and word times in frames or ticks, including fractional frame rates.
#[derive(Clone, Copy)]
struct MediaClock {
    nominal: u32,
    fps: f64,
    subframes: u32,
    tick_rate: f64,
}

impl Default for MediaClock {
    fn default() -> Self {
        Self { nominal: 30, fps: 30.0, subframes: 1, tick_rate: 1.0 }
    }
}

impl MediaClock {
    fn from_root(root: &XmlElement) -> Result<Self> {
        fn positive(s: &str) -> Result<u32> {
            s.trim().parse::<u32>().ok().filter(|n| *n != 0)
                .ok_or_else(|| Error::Parse(format!("Bad TTML timing parameter: {s}")))
        }
        let mut clock = Self::default();
        if let Some(raw) = root.get_local_attr("subFrameRate") {
            clock.subframes = positive(raw)?;
        }
        if let Some(raw) = root.get_local_attr("frameRate") {
            clock.nominal = positive(raw)?;
            clock.fps = f64::from(clock.nominal);
            if let Some(multiplier) = root.get_local_attr("frameRateMultiplier") {
                let parts = multiplier.split_whitespace().collect::<Vec<_>>();
                let [num, den] = parts.as_slice() else {
                    return Err(Error::Parse("Invalid TTML frame rate multiplier".into()));
                };
                clock.fps *= f64::from(positive(num)?) / f64::from(positive(den)?);
            }
            clock.tick_rate = clock.fps * f64::from(clock.subframes);
        }
        if let Some(raw) = root.get_local_attr("tickRate") {
            clock.tick_rate = f64::from(positive(raw)?);
        }
        Ok(clock)
    }

    fn parse(self, value: &str) -> Option<i64> {
        let value = value.trim();
        for (metric, rate) in [('t', self.tick_rate), ('f', self.fps)] {
            if let Some(amount) = value.strip_suffix(metric) {
                return to_milliseconds(parse_double_strict(amount)?, 1000.0 / rate);
            }
        }
        if value.matches(':').count() != 3 {
            return parse_ttml_time(value);
        }
        let (whole, frames) = value.rsplit_once(':')?;
        let (frames, sub) = frames.split_once('.').unwrap_or((frames, "0"));
        let frames = frames.parse::<u32>().ok()?;
        let sub = sub.parse::<u32>().ok()?;
        if frames >= self.nominal || sub >= self.subframes {
            return None;
        }
        let fraction = f64::from(frames) + f64::from(sub) / f64::from(self.subframes);
        let ms = parse_ttml_time(whole)? + to_milliseconds(fraction, 1000.0 / self.fps)?;
        (ms <= i64::from(i32::MAX)).then_some(ms)
    }
}

fn parse_paragraph_times(p: &XmlElement, clock: MediaClock) -> Option<(i64, i64)> {
    let begin_ms = clock.parse(p.get_local_attr("begin")?)?;
    let end_ms = if let Some(end) = p.get_local_attr("end").filter(|t| !t.is_empty()) {
        clock.parse(end)?
    } else if let Some(dur) = p.get_local_attr("dur").filter(|t| !t.is_empty()) {
        let end = begin_ms + clock.parse(dur)?;
        if end > i64::from(i32::MAX) {
            return None;
        }
        end
    } else {
        begin_ms
    };
    Some((begin_ms, end_ms.max(begin_ms)))
}

fn is_br_node(node: Option<&XmlNode>) -> bool {
    matches!(node, Some(XmlNode::Element(el)) if el.is_element("br"))
}

fn normalize_xml_text(raw: &str, prev: Option<&XmlNode>, next: Option<&XmlNode>) -> String {
    let mut has_newline = false;
    let mut all_ws = true;
    for b in raw.bytes() {
        if b == b'\r' || b == b'\n' {
            has_newline = true;
        }
        if !matches!(b, b' ' | b'\t' | b'\r' | b'\n') {
            all_ws = false;
        }
    }
    if !has_newline {
        return raw.to_string();
    }
    if all_ws {
        if prev.is_none() || next.is_none() || is_br_node(prev) || is_br_node(next) {
            return String::new();
        }
        return " ".to_string();
    }

    let mut out = String::with_capacity(raw.len());
    let mut in_ws = false;
    for ch in raw.chars() {
        if matches!(ch, ' ' | '\t' | '\r' | '\n') {
            if !in_ws {
                out.push(' ');
                in_ws = true;
            }
        } else {
            out.push(ch);
            in_ws = false;
        }
    }
    out
}

fn has_timed_child_span(elem: &XmlElement, clock: MediaClock) -> bool {
    for child in &elem.children {
        if let XmlNode::Element(el) = child {
            if el.is_element("span") {
                if let Some(begin) = el.get_local_attr("begin") {
                    if clock.parse(begin).is_some() {
                        return true;
                    }
                }
            }
            if has_timed_child_span(el, clock) {
                return true;
            }
        }
    }
    false
}

fn collect_visible_text(elem: &XmlElement) -> String {
    let mut out = String::new();
    let len = elem.children.len();
    for i in 0..len {
        let prev = if i > 0 { Some(&elem.children[i - 1]) } else { None };
        let next = if i + 1 < len {
            Some(&elem.children[i + 1])
        } else {
            None
        };
        match &elem.children[i] {
            XmlNode::Text(t) | XmlNode::CData(t) => {
                out.push_str(&normalize_xml_text(t, prev, next));
            }
            XmlNode::Element(el) => {
                if el.is_element("br") {
                    out.push_str("\\N");
                } else {
                    out.push_str(&collect_visible_text(el));
                }
            }
        }
    }
    out
}

#[derive(Debug, Clone)]
struct TtmlSegment {
    begin_ms: i64,
    end_ms: i64, // -1 when the span carries no end/dur attribute
    text: String,
    bg: bool,
}

#[derive(Debug, Clone)]
struct TtmlParagraph {
    begin_ms: i64,
    end_ms: i64,
    karaoke_text: String,
    has_karaoke: bool,
    segments: Vec<TtmlSegment>,
    actor: String,
    effect: String,
    song_part: String,
    itunes_key: String,
}

#[derive(Debug, Clone)]
struct TtmlAuxLine {
    lang: String,
    text: String,
    is_transliteration: bool,
}

#[derive(Default)]
struct ParagraphBuilder {
    clock: MediaClock,
    pending_bg_prefix: String,
    pending_lead_prefix: String,
}

impl ParagraphBuilder {
    fn build(
        &mut self,
        elem: &XmlElement,
        plain: &mut String,
        has_karaoke: &mut bool,
        segments: &mut Vec<TtmlSegment>,
        bg_voice: bool,
    ) {
        let len = elem.children.len();
        for i in 0..len {
            let prev = if i > 0 { Some(&elem.children[i - 1]) } else { None };
            let next = if i + 1 < len {
                Some(&elem.children[i + 1])
            } else {
                None
            };
            match &elem.children[i] {
                XmlNode::Text(t) | XmlNode::CData(t) => {
                    let normalized = normalize_xml_text(t, prev, next);
                    self.append_text(&normalized, bg_voice, plain, *has_karaoke, segments);
                }
                XmlNode::Element(el) => {
                    if el.is_element("br") {
                        self.append_text("\\N", bg_voice, plain, *has_karaoke, segments);
                    } else if el.is_element("span") {
                        let begin_attr = el.get_local_attr("begin").unwrap_or("");
                        let end_attr = el.get_local_attr("end").unwrap_or("");
                        let dur_attr = el.get_local_attr("dur").unwrap_or("");
                        let role_bg = el
                            .get_local_attr("role")
                            .is_some_and(|r| r.starts_with("x-bg"));
                        let voice_bg = bg_voice || role_bg;

                        let mut span_text = collect_visible_text(el);
                        let span_begin = self.clock.parse(begin_attr);
                        let mut span_end = if end_attr.is_empty() {
                            -1
                        } else {
                            self.clock.parse(end_attr).unwrap_or(-1)
                        };
                        if span_end < 0 && !dur_attr.is_empty() {
                            if let (Some(sb), Some(dur)) = (span_begin, self.clock.parse(dur_attr)) {
                                if dur <= i32::MAX as i64 - sb {
                                    span_end = sb + dur;
                                }
                            }
                        }

                        if let Some(sb) = span_begin {
                            if !span_text.is_empty() && !has_timed_child_span(el, self.clock) {
                                *has_karaoke = true;
                                let prefix = if voice_bg {
                                    &mut self.pending_bg_prefix
                                } else {
                                    &mut self.pending_lead_prefix
                                };
                                if !prefix.is_empty() {
                                    span_text = format!("{prefix}{span_text}");
                                    prefix.clear();
                                }
                                segments.push(TtmlSegment {
                                    begin_ms: sb,
                                    end_ms: span_end,
                                    text: span_text,
                                    bg: voice_bg,
                                });
                                continue;
                            }
                        }

                        if !span_text.is_empty() {
                            self.build(el, plain, has_karaoke, segments, voice_bg);
                        }
                    } else {
                        self.build(el, plain, has_karaoke, segments, bg_voice);
                    }
                }
            }
        }
    }

    fn append_text(
        &mut self,
        text: &str,
        is_bg: bool,
        plain: &mut String,
        has_karaoke: bool,
        segments: &mut [TtmlSegment],
    ) {
        if text.is_empty() {
            return;
        }
        if has_karaoke {
            if let Some(last) = segments.last_mut() {
                if last.bg == is_bg {
                    last.text.push_str(text);
                    return;
                }
            }
        }
        if is_bg {
            self.pending_bg_prefix.push_str(text);
        } else if !has_karaoke {
            plain.push_str(text);
        } else {
            self.pending_lead_prefix.push_str(text);
        }
    }

    fn flush_trailing(&mut self, plain: &mut String, segments: &mut [TtmlSegment]) {
        for (pending, is_bg) in [
            (&mut self.pending_bg_prefix, true),
            (&mut self.pending_lead_prefix, false),
        ] {
            if pending.is_empty() {
                continue;
            }
            if let Some(seg) = segments.iter_mut().rev().find(|s| s.bg == is_bg) {
                seg.text.push_str(pending);
            } else if !is_bg {
                plain.push_str(pending);
            } else {
                // An untimed backing voice still belongs on its own line.
                continue;
            }
            pending.clear();
        }
    }
}

fn build_karaoke_chain(segs: &[TtmlSegment], line_begin: i64, line_end: i64) -> String {
    let karaoke_cs = |ms: i64| (ms + 5) / 10;
    let mut out = String::new();
    let mut elapsed_cs: i64 = 0;
    for s in 0..segs.len() {
        let seg_begin = segs[s].begin_ms.clamp(line_begin, line_end);
        let begin_cs = karaoke_cs(seg_begin - line_begin);
        if begin_cs > elapsed_cs {
            out.push_str(&format!("{{\\k{}}}", begin_cs - elapsed_cs));
            elapsed_cs = begin_cs;
        }
        let mut seg_end = if segs[s].end_ms > segs[s].begin_ms {
            segs[s].end_ms
        } else {
            line_end
        };
        if s + 1 < segs.len() {
            seg_end = seg_end.min(segs[s + 1].begin_ms);
        }
        let end_cs = karaoke_cs(seg_end.clamp(seg_begin, line_end) - line_begin);
        let dur_cs = (end_cs - elapsed_cs).max(0);
        out.push_str(&format!("{{\\kf{dur_cs}}}{}", segs[s].text));
        elapsed_cs += dur_cs;
    }
    out
}

fn song_part(event: &AssDialogue) -> &str {
    event.effect.split(';').find_map(|part| part.strip_prefix("songPart:")).unwrap_or("")
}

fn has_role(event: &AssDialogue, role: &str) -> bool {
    event.effect.split(';').any(|part| part == role)
}

fn auxiliary_role(event: &AssDialogue) -> Option<(&str, &str)> {
    let (role, language) = event.actor.split_once(':').unwrap_or((&event.actor, ""));
    if matches!(role, "translation" | "transliteration") && has_role(event, role) {
        Some((role, language))
    } else {
        None
    }
}

/// TTML / DFXP (`.ttml`, `.dfxp`, `.xml`) subtitle format handler.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct TtmlSubtitleFormat;

impl SubtitleFormat for TtmlSubtitleFormat {
    fn name(&self) -> &'static str {
        "TTML Timed Text"
    }

    fn read_wildcards(&self) -> &'static [&'static str] {
        &["ttml", "dfxp", "xml"]
    }

    fn write_wildcards(&self) -> &'static [&'static str] {
        &["ttml", "dfxp"]
    }

    fn can_read_file(&self, path: &Path, _encoding: Option<&str>) -> bool {
        if has_extension(path, "ttml") || has_extension(path, "dfxp") {
            return true;
        }
        if !has_extension(path, "xml") {
            return false;
        }
        let Ok(mut file) = File::open(path) else {
            return false;
        };
        let mut buf = [0u8; 4096];
        let Ok(n) = file.read(&mut buf) else {
            return false;
        };
        looks_like_ttml(&buf[..n])
    }

    fn read_str(&self, target: &mut AssFile, content: &str, _fps: &Framerate) -> Result<()> {
        target.load_default(false);

        let roots = parse_xml_dom(content)?;
        let Some(root) = roots.first() else {
            return Err(Error::Parse("Failed loading TTML XML file.".into()));
        };
        if !root.is_element("tt") {
            return Err(Error::Parse(
                "Invalid TTML file: root element is not <tt>.".into(),
            ));
        }

        let clock = MediaClock::from_root(root)?;

        // Extract <head>/<metadata>: speaker agents (ttm:agent) and Apple Music
        // <iTunesMetadata> translations/transliterations keyed by itunes:key.
        let mut agent_names: BTreeMap<String, String> = BTreeMap::new();
        let mut aux_by_key: BTreeMap<String, Vec<TtmlAuxLine>> = BTreeMap::new();
        {
            let mut meta_stack: Vec<&XmlElement> = vec![root];
            while let Some(cur) = meta_stack.pop() {
                if cur.is_element("title") {
                    let title = collect_visible_text(cur);
                    if !title.trim().is_empty() {
                        target.set_script_info("Title", title.trim());
                    }
                    continue;
                }
                if cur.is_element("agent") {
                    if let Some(id) = cur.get_local_attr("id") {
                        if !id.is_empty() {
                            let mut display = id.to_string();
                            for ch in &cur.children {
                                if let XmlNode::Element(el) = ch {
                                    if el.is_element("name") {
                                        let nm = collect_visible_text(el);
                                        let nm = nm.trim();
                                        if !nm.is_empty() {
                                            display = nm.to_string();
                                            break;
                                        }
                                    }
                                }
                            }
                            agent_names.insert(id.to_string(), display);
                        }
                    }
                    continue;
                }

                if cur.is_element("translation") || cur.is_element("transliteration") {
                    let is_translit = cur.is_element("transliteration");
                    let lang = cur.get_local_attr("lang").unwrap_or("").to_string();
                    for ch in &cur.children {
                        if let XmlNode::Element(el) = ch {
                            if !el.is_element("text") {
                                continue;
                            }
                            let key = el.get_local_attr("for").unwrap_or("");
                            let txt = collect_visible_text(el);
                            let txt = txt.trim();
                            if !key.is_empty() && !txt.is_empty() {
                                aux_by_key
                                    .entry(key.to_string())
                                    .or_default()
                                    .push(TtmlAuxLine {
                                        lang: lang.clone(),
                                        text: txt.to_string(),
                                        is_transliteration: is_translit,
                                    });
                            }
                        }
                    }
                    continue;
                }

                if cur.is_element("body") {
                    continue;
                }

                let child_elems: Vec<&XmlElement> = cur
                    .children
                    .iter()
                    .filter_map(|c| match c {
                        XmlNode::Element(el) => Some(el),
                        _ => None,
                    })
                    .collect();
                for el in child_elems.into_iter().rev() {
                    meta_stack.push(el);
                }
            }
        }

        let mut paragraphs: Vec<TtmlParagraph> = Vec::new();

        for top in &roots {
            let mut stack: Vec<(&XmlElement, String)> = vec![(top, String::new())];
            while let Some((cur, song_part)) = stack.pop() {
                if cur.is_element("head") || cur.is_element("metadata") {
                    continue;
                }

                let mut cur_part = song_part;
                if cur.is_element("div") {
                    if let Some(sp) = cur.get_local_attr("songPart") {
                        if !sp.is_empty() {
                            cur_part = sp.to_string();
                        }
                    }
                }

                if cur.is_element("p") {
                    let itunes_key = cur.get_local_attr("key").unwrap_or("").to_string();
                    let actor = match cur.get_local_attr("agent") {
                        Some(agent_id) if !agent_id.is_empty() => agent_names
                            .get(agent_id)
                            .cloned()
                            .unwrap_or_else(|| agent_id.to_string()),
                        _ => String::new(),
                    };
                    let effect = build_effect_label(&cur_part, "");

                    let (paragraph_timed, mut begin_ms, mut end_ms) =
                        match parse_paragraph_times(cur, clock) {
                            Some((b, e)) => (true, b, e),
                            None => {
                                let has_begin = cur
                                    .attrs
                                    .iter()
                                    .any(|(k, _)| k == "begin" || k.ends_with(":begin"));
                                if has_begin {
                                    continue;
                                }
                                (false, 0, 0)
                            }
                        };

                    let mut plain = String::new();
                    let mut has_karaoke = false;
                    let mut segments: Vec<TtmlSegment> = Vec::new();
                    let mut builder = ParagraphBuilder { clock, ..Default::default() };
                    let bg = cur.get_local_attr("role").is_some_and(|role| role.starts_with("x-bg"));
                    builder.build(cur, &mut plain, &mut has_karaoke, &mut segments, bg);
                    builder.flush_trailing(&mut plain, &mut segments);

                    let append_aux_rows = |base: &TtmlParagraph, out: &mut Vec<TtmlParagraph>| {
                        if base.itunes_key.is_empty() {
                            return;
                        }
                        if let Some(aux_list) = aux_by_key.get(&base.itunes_key) {
                            for aux in aux_list {
                                let role = if aux.is_transliteration {
                                    "transliteration"
                                } else {
                                    "translation"
                                };
                                let aux_actor = if aux.lang.is_empty() {
                                    role.to_string()
                                } else {
                                    format!("{role}:{}", aux.lang)
                                };
                                out.push(TtmlParagraph {
                                    begin_ms: base.begin_ms,
                                    end_ms: base.end_ms,
                                    karaoke_text: aux.text.clone(),
                                    has_karaoke: false,
                                    segments: Vec::new(),
                                    actor: aux_actor,
                                    effect: build_effect_label(&base.song_part, role),
                                    song_part: base.song_part.clone(),
                                    itunes_key: String::new(),
                                });
                            }
                        }
                    };

                    let plain_trimmed_left = plain.trim_start();
                    let mut para = TtmlParagraph {
                        begin_ms,
                        end_ms,
                        karaoke_text: String::new(),
                        has_karaoke,
                        segments,
                        actor,
                        effect,
                        song_part: cur_part,
                        itunes_key,
                    };

                    if para.has_karaoke {
                        para.segments.sort_by_key(|s| s.begin_ms);
                        if para.end_ms <= para.begin_ms {
                            if !paragraph_timed {
                                begin_ms = para.segments[0].begin_ms;
                                para.begin_ms = begin_ms;
                            }
                            end_ms = 0;
                            for seg in &para.segments {
                                let candidate = if seg.end_ms > seg.begin_ms {
                                    seg.end_ms
                                } else {
                                    (seg.begin_ms + 500).min(i32::MAX as i64)
                                };
                                end_ms = end_ms.max(candidate);
                            }
                            para.end_ms = end_ms.max(para.begin_ms);
                        }

                        let (bg_segs, lead_segs): (Vec<TtmlSegment>, Vec<TtmlSegment>) =
                            para.segments.iter().cloned().partition(|s| s.bg);

                        if !bg_segs.is_empty()
                            && (!lead_segs.is_empty() || !plain_trimmed_left.trim().is_empty())
                        {
                            let h_begin = para.begin_ms.max(bg_segs[0].begin_ms);
                            let bg_all_have_end = bg_segs.iter().all(|s| s.end_ms > s.begin_ms);
                            let bg_max_end =
                                bg_segs.iter().map(|s| s.end_ms).max().unwrap_or(0);
                            let h_end = if bg_all_have_end {
                                bg_max_end.max(h_begin)
                            } else {
                                para.end_ms.max(h_begin)
                            };
                            let h_text = build_karaoke_chain(&bg_segs, h_begin, h_end)
                                .trim()
                                .to_string();
                            let l_text = format!(
                                "{}{}",
                                plain_trimmed_left,
                                build_karaoke_chain(&lead_segs, para.begin_ms, para.end_ms)
                            )
                            .trim()
                            .to_string();

                            if !h_text.is_empty() && !l_text.is_empty() {
                                let harmony = TtmlParagraph {
                                    begin_ms: h_begin,
                                    end_ms: h_end,
                                    karaoke_text: h_text,
                                    has_karaoke: true,
                                    segments: Vec::new(),
                                    actor: para.actor.clone(),
                                    effect: build_effect_label(&para.song_part, "x-bg"),
                                    song_part: para.song_part.clone(),
                                    itunes_key: String::new(),
                                };
                                para.karaoke_text = l_text;
                                let lead_copy = para.clone();
                                paragraphs.push(para);
                                append_aux_rows(&lead_copy, &mut paragraphs);
                                paragraphs.push(harmony);
                                continue;
                            }
                        }

                        if !bg_segs.is_empty() && lead_segs.is_empty() {
                            para.effect = build_effect_label(&para.song_part, "x-bg");
                        }
                        para.karaoke_text = format!(
                            "{}{}",
                            plain_trimmed_left,
                            build_karaoke_chain(&para.segments, para.begin_ms, para.end_ms)
                        );
                    } else {
                        para.karaoke_text = plain_trimmed_left.to_string();
                    }
                    let harmony = builder.pending_bg_prefix.trim();
                    let mut untimed_harmony = None;
                    if !harmony.is_empty() {
                        if para.karaoke_text.trim().is_empty() {
                            para.effect = build_effect_label(&para.song_part, "x-bg");
                            para.karaoke_text = harmony.to_owned();
                        } else {
                            untimed_harmony = Some(TtmlParagraph {
                                begin_ms: para.begin_ms,
                                end_ms: para.end_ms,
                                karaoke_text: harmony.to_owned(),
                                has_karaoke: false,
                                segments: Vec::new(),
                                actor: para.actor.clone(),
                                effect: build_effect_label(&para.song_part, "x-bg"),
                                song_part: para.song_part.clone(),
                                itunes_key: String::new(),
                            });
                        }
                    }
                    para.karaoke_text = para.karaoke_text.trim().to_string();
                    if para.karaoke_text.is_empty() {
                        continue;
                    }
                    let lead_copy = para.clone();
                    paragraphs.push(para);
                    append_aux_rows(&lead_copy, &mut paragraphs);
                    paragraphs.extend(untimed_harmony);
                    continue;
                }

                let child_elems: Vec<&XmlElement> = cur
                    .children
                    .iter()
                    .filter_map(|c| match c {
                        XmlNode::Element(el) => Some(el),
                        _ => None,
                    })
                    .collect();
                for el in child_elems.into_iter().rev() {
                    stack.push((el, cur_part.clone()));
                }
            }
        }

        if paragraphs.is_empty() {
            return Err(Error::Parse("No <p> paragraphs found in TTML file.".into()));
        }

        paragraphs.sort_by_key(|p| p.begin_ms);

        for para in paragraphs {
            let mut diag = AssDialogue::new();
            diag.start = Time::new(para.begin_ms.clamp(0, i32::MAX as i64) as i32);
            diag.end = Time::new(para.end_ms.max(para.begin_ms).clamp(0, i32::MAX as i64) as i32);
            diag.text = para.karaoke_text;
            if !para.actor.is_empty() {
                diag.actor = para.actor;
            }
            if !para.effect.is_empty() {
                diag.effect = para.effect;
            }
            target.events.push(diag);
        }

        target.reindex_rows();
        Ok(())
    }

    fn write_string(&self, src: &AssFile, _fps: &Framerate) -> Result<String> {
        let mut rows: Vec<&AssDialogue> = Vec::new();
        let mut any_karaoke = false;
        let mut actor_to_id: BTreeMap<String, String> = BTreeMap::new();
        let mut agents: Vec<(String, String)> = Vec::new();

        // The importer places translated rows immediately after their lead.
        // Group only explicitly tagged rows on the same interval and in the same
        // section. Unmatched rows remain visible regular paragraphs.
        let mut ordered: Vec<_> = src.events.iter()
            .filter(|line| !line.comment && !line.get_stripped_text().trim().is_empty())
            .collect();
        ordered.sort_by_key(|line| line.start.raw_ms());
        let mut leads = BTreeMap::new();
        let mut auxiliary: BTreeMap<(&str, &str), Vec<(usize, String)>> = BTreeMap::new();
        for line in ordered {
            let key = (line.start.raw_ms(), line.end.raw_ms(), song_part(line));
            if let Some(kind) = auxiliary_role(line) {
                if let Some(&idx) = leads.get(&key) {
                    auxiliary.entry(kind).or_default().push((idx, line.get_stripped_text()));
                    continue;
                }
            } else if !has_role(line, "x-bg") {
                leads.insert(key, rows.len() + 1);
            }
            rows.push(line);
            if !any_karaoke && has_ttml_karaoke_tag(&line.text) {
                let syls = AssFile::parse_karaoke_syllables(line);
                if syls.len() > 1 || (!syls.is_empty() && syls[0].duration > 0) {
                    any_karaoke = true;
                }
            }
            let actor = line.actor.trim().to_string();
            if !actor.is_empty() && !actor_to_id.contains_key(&actor) {
                let id = sanitize_xml_id(&actor);
                let mut unique_id = id.clone();
                let mut suffix = 2usize;
                while agents.iter().any(|(existing, _)| existing == &unique_id) {
                    unique_id = format!("{id}_{suffix}");
                    suffix += 1;
                }
                actor_to_id.insert(actor.clone(), unique_id.clone());
                agents.push((unique_id, actor));
            }
        }


        let mut out = String::new();
        out.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
        out.push_str(&format!(
            "<tt xmlns=\"http://www.w3.org/ns/ttml\" xmlns:ttm=\"http://www.w3.org/ns/ttml#metadata\" xmlns:itunes=\"http://music.apple.com/lyric-ttml-internal\" itunes:timing=\"{}\">\n",
            if any_karaoke { "Word" } else { "Line" }
        ));

        let title = src.get_script_info("Title");
        let has_custom_title = !title.is_empty() && title != "Default Aegisub file";
        if !agents.is_empty() || has_custom_title || !auxiliary.is_empty() {
            out.push_str("  <head>\n");
            out.push_str("    <metadata>\n");
            if has_custom_title {
                out.push_str(&format!(
                    "      <ttm:title>{}</ttm:title>\n",
                    xml_escape(title)
                ));
            }
            for (id, name) in &agents {
                out.push_str(&format!(
                    "      <ttm:agent type=\"person\" xml:id=\"{}\"><ttm:name type=\"full\">{}</ttm:name></ttm:agent>\n",
                    xml_escape(id),
                    xml_escape(name)
                ));
            }
            if !auxiliary.is_empty() {
                out.push_str("      <iTunesMetadata>\n");
                for role in ["translation", "transliteration"] {
                    let mut opened = false;
                    for (&(kind, lang), texts) in &auxiliary {
                        if kind != role {
                            continue;
                        }
                        if !opened {
                            out.push_str(&format!("        <{role}s>\n"));
                            opened = true;
                        }
                        let language = if lang.is_empty() {
                            String::new()
                        } else {
                            format!(" xml:lang=\"{}\"", xml_escape(lang))
                        };
                        out.push_str(&format!("          <{role}{language}>\n"));
                        for (idx, text) in texts {
                            out.push_str(&format!(
                                "            <text for=\"L{idx}\">{}</text>\n",
                                escape_and_break_xml(text)
                            ));
                        }
                        out.push_str(&format!("          </{role}>\n"));
                    }
                    if opened {
                        out.push_str(&format!("        </{role}s>\n"));
                    }
                }
                out.push_str("      </iTunesMetadata>\n");
            }
            out.push_str("    </metadata>\n");
            out.push_str("  </head>\n");
        }

        out.push_str("  <body>\n");
        let mut current_part = None;
        let mut line_idx = 0usize;
        for line in rows {
            line_idx += 1;
            let start_ms = line.start.raw_ms() as i64;
            let end_ms = (line.end.raw_ms() as i64).max(start_ms);
            let actor = line.actor.trim();
            let is_bg = has_role(line, "x-bg");
            let part = song_part(line);
            if current_part != Some(part) {
                if current_part.is_some() {
                    out.push_str("    </div>\n");
                }
                if part.is_empty() {
                    out.push_str("    <div>\n");
                } else {
                    out.push_str(&format!("    <div itunes:songPart=\"{}\">\n", xml_escape(part)));
                }
                current_part = Some(part);
            }

            let mut attrs = format!(
                "begin=\"{}\" end=\"{}\" itunes:key=\"L{}\"",
                format_ttml_time(start_ms),
                format_ttml_time(end_ms),
                line_idx
            );
            if !actor.is_empty() {
                if let Some(id) = actor_to_id.get(actor) {
                    attrs.push_str(&format!(" ttm:agent=\"{}\"", xml_escape(id)));
                }
            }

            let mut inner = String::new();
            let mut wrote_karaoke = false;
            if has_ttml_karaoke_tag(&line.text) {
                let syls = AssFile::parse_karaoke_syllables(line);
                let mut spans = String::new();
                let mut any_text = false;
                for syl in &syls {
                    if syl.text.is_empty() {
                        continue;
                    }
                    any_text = true;
                    // ASS syllable offsets use a centisecond-rounded line origin.
                    // Restore the exact media origin before emitting TTML.
                    let offset = i64::from(syl.start_time) - i64::from(line.start.ms());
                    let s_begin = (start_ms + offset).max(start_ms);
                    let mut s_end = (s_begin + i64::from(syl.duration)).max(s_begin);
                    if end_ms > start_ms && s_end > end_ms {
                        s_end = end_ms;
                    }
                    spans.push_str(&format!(
                        "<span begin=\"{}\" end=\"{}\">{}</span>",
                        format_ttml_time(s_begin),
                        format_ttml_time(s_end),
                        escape_and_break_xml(&syl.text)
                    ));
                }
                if any_text {
                    inner = spans;
                    wrote_karaoke = true;
                }
            }

            if !wrote_karaoke {
                let stripped = line.get_stripped_text();
                let stripped = stripped.trim();
                if stripped.is_empty() {
                    continue;
                }
                inner = escape_and_break_xml(stripped);
            }

            if is_bg {
                inner = format!("<span ttm:role=\"x-bg\">{inner}</span>");
            }

            out.push_str(&format!("      <p {attrs}>{inner}</p>\n"));
        }

        if current_part.is_some() {
            out.push_str("    </div>\n");
        }
        out.push_str("  </body>\n");
        out.push_str("</tt>\n");
        Ok(out)
    }
}
