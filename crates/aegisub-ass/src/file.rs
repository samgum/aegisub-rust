//! `AssFile` document container, `AssExtradataEntry`, `CommitType`, sorting, and karaoke parsing.
//!
//! Faithful port of `src/ass_file.h`, `src/ass_file.cpp`, and `src/ass_karaoke.cpp`.

use std::cmp::Ordering;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;

use aegisub_core::karaoke::{Karaoke, KaraokeSyllable};
use aegisub_core::string_codec::inline_string_encode;
use aegisub_core::uuencode::uu_encode;
use aegisub_core::ycbcr::HeaderColorspace;
use bitflags::bitflags;
use serde::{Deserialize, Serialize};

use crate::attachment::{AssAttachment, AssEntryGroup};
use crate::dialogue::AssDialogue;
use crate::info::{AssInfo, ProjectProperties};
use crate::override_tag::AssDialogueBlock;
use crate::style::AssStyle;
use crate::Result;

/// A single entry in the `[Aegisub Extradata]` section.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssExtradataEntry {
    pub id: u32,
    pub key: String,
    pub value: String,
}

bitflags! {
    /// Bitflags describing what changed in an [`AssFile`] commit.
    ///
    /// Exact numeric values match upstream `AssFile::CommitType`.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub struct CommitType: u32 {
        /// Potentially the entire file has changed (cannot be combined with other bits).
        const NEW         = 0;
        /// The order of dialogue lines has changed.
        const ORDER       = 0x01;
        /// `[Script Info]` has changed.
        const SCRIPTINFO  = 0x02;
        /// `[V4+ Styles]` has changed.
        const STYLES      = 0x04;
        /// `[Fonts]` / `[Graphics]` attachments have changed.
        const ATTACHMENT  = 0x08;
        /// Dialogue lines were added or removed.
        const DIAG_ADDREM = 0x10;
        /// Metadata fields of existing dialogue lines changed.
        const DIAG_META   = 0x20;
        /// Start/end times of existing dialogue lines changed.
        const DIAG_TIME   = 0x40;
        /// Text of existing dialogue lines changed.
        const DIAG_TEXT   = 0x80;
        /// Combined dialogue metadata + time + text (`0xE0`).
        const DIAG_FULL   = Self::DIAG_META.bits() | Self::DIAG_TIME.bits() | Self::DIAG_TEXT.bits();
        /// `[Aegisub Extradata]` entries changed.
        const EXTRADATA   = 0x100;
    }
}

/// Complete in-memory representation of an ASS/SSA subtitle script.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct AssFile {
    pub info: Vec<AssInfo>,
    pub styles: Vec<AssStyle>,
    pub events: Vec<AssDialogue>,
    pub attachments: Vec<AssAttachment>,
    pub extradata: Vec<AssExtradataEntry>,
    pub properties: ProjectProperties,
    pub next_extradata_id: u32,
}

impl AssFile {
    /// Create an empty `AssFile`.
    pub fn new() -> Self {
        Self::default()
    }

    /// Populate this file with default Aegisub `[Script Info]`, default style,
    /// and optionally one blank dialogue line.
    pub fn load_default(&mut self, include_dialogue_line: bool) {
        self.load_default_with_resolution(include_dialogue_line, None);
    }

    /// Populate with default headers, optional explicit `PlayResX/PlayResY`, default style,
    /// and optional blank dialogue line.
    pub fn load_default_with_resolution(
        &mut self,
        include_dialogue_line: bool,
        default_res: Option<(i32, i32)>,
    ) {
        self.info.clear();
        self.styles.clear();
        self.events.clear();
        self.attachments.clear();
        self.extradata.clear();
        self.properties = ProjectProperties::default();
        self.next_extradata_id = 0;

        self.info.push(AssInfo::new("Title", "Default Aegisub file"));
        self.info.push(AssInfo::new("ScriptType", "v4.00+"));
        self.info.push(AssInfo::new("WrapStyle", "0"));
        self.info.push(AssInfo::new("ScaledBorderAndShadow", "yes"));
        if let Some((w, h)) = default_res {
            self.info.push(AssInfo::new("PlayResX", w.to_string()));
            self.info.push(AssInfo::new("PlayResY", h.to_string()));
        }

        self.styles.push(AssStyle::default());

        if include_dialogue_line {
            let mut diag = AssDialogue::new();
            diag.row = 0;
            self.events.push(diag);
        }
    }

    /// Look up a `[Script Info]` value by key (case-insensitive). Returns `""` if absent.
    pub fn get_script_info(&self, key: &str) -> &str {
        self.info
            .iter()
            .find(|info| info.key.eq_ignore_ascii_case(key))
            .map(|info| info.value.as_str())
            .unwrap_or("")
    }

    /// Look up a `[Script Info]` value as an integer, or `0` if absent/unparseable.
    pub fn get_script_info_as_int(&self, key: &str) -> i32 {
        let s = self.get_script_info(key).trim();
        // Match C `atoi`: parse leading signed integer prefix
        let bytes = s.as_bytes();
        let mut i = 0;
        let neg = if bytes.first() == Some(&b'-') {
            i = 1;
            true
        } else if bytes.first() == Some(&b'+') {
            i = 1;
            false
        } else {
            false
        };
        let mut acc: i64 = 0;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            acc = acc.saturating_mul(10).saturating_add((bytes[i] - b'0') as i64);
            i += 1;
        }
        let val = if neg { -acc } else { acc };
        val.clamp(i32::MIN as i64, i32::MAX as i64) as i32
    }

    /// Set a `[Script Info]` key (case-insensitive).
    ///
    /// If `value` is empty, removes the existing entry (if any). Otherwise updates it in
    /// place or appends a new entry if absent.
    pub fn set_script_info(&mut self, key: &str, value: &str) {
        if let Some(pos) = self
            .info
            .iter()
            .position(|info| info.key.eq_ignore_ascii_case(key))
        {
            if value.is_empty() {
                self.info.remove(pos);
            } else {
                self.info[pos].set_value(value);
            }
            return;
        }

        if !value.is_empty() {
            self.info.push(AssInfo::new(key, value));
        }
    }

    /// Return the parsed `YCbCr Matrix` header value.
    pub fn get_ycbcr_matrix(&self) -> HeaderColorspace {
        HeaderColorspace::parse(self.get_script_info("YCbCr Matrix"))
    }

    /// Return the script resolution `(PlayResX, PlayResY)` using the upstream Gabest fallback:
    /// - `(0, 0)` -> `(384, 288)`
    /// - `(0, 1024)` -> `(1280, 1024)`
    /// - `(0, h)` -> `(h * 4 / 3, h)`
    /// - `(1280, 0)` -> `(1280, 1024)`
    /// - `(w, 0)` -> `(w, w * 3 / 4)`
    pub fn get_resolution(&self) -> (i32, i32) {
        let mut sw = self.get_script_info_as_int("PlayResX");
        let mut sh = self.get_script_info_as_int("PlayResY");

        if sw == 0 && sh == 0 {
            sw = 384;
            sh = 288;
        } else if sw == 0 {
            sw = if sh == 1024 { 1280 } else { sh * 4 / 3 };
        } else if sh == 0 {
            sh = if sw == 1280 { 1024 } else { sw * 3 / 4 };
        }

        (sw, sh)
    }

    /// Return the explicit `(LayoutResX, LayoutResY)` values, or `(0, 0)` if absent.
    pub fn get_layout_resolution(&self) -> (i32, i32) {
        (
            self.get_script_info_as_int("LayoutResX"),
            self.get_script_info_as_int("LayoutResY"),
        )
    }

    /// Return the effective layout resolution: explicit `LayoutResX/Y` if both nonzero,
    /// otherwise `video_res` if provided (with both dimensions nonzero), otherwise
    /// [`Self::get_resolution`].
    pub fn get_effective_layout_resolution(&self, video_res: Option<(i32, i32)>) -> (i32, i32) {
        let (lw, lh) = self.get_layout_resolution();
        if lw != 0 && lh != 0 {
            return (lw, lh);
        }
        if let Some((vw, vh)) = video_res {
            if vw != 0 && vh != 0 {
                return (vw, vh);
            }
        }
        self.get_resolution()
    }

    /// Return all defined style names in order.
    pub fn get_styles(&self) -> Vec<String> {
        self.styles.iter().map(|s| s.name.clone()).collect()
    }

    /// Find a style by name (case-insensitive).
    pub fn get_style(&self, name: &str) -> Option<&AssStyle> {
        self.styles
            .iter()
            .find(|s| s.name.eq_ignore_ascii_case(name))
    }

    /// Mutable lookup of a style by name (case-insensitive).
    pub fn get_style_mut(&mut self, name: &str) -> Option<&mut AssStyle> {
        self.styles
            .iter_mut()
            .find(|s| s.name.eq_ignore_ascii_case(name))
    }

    /// Return unique style names currently referenced by dialogue events (preserving first-seen order).
    pub fn get_used_styles(&self) -> Vec<String> {
        let mut seen = HashSet::new();
        let mut used = Vec::new();
        for ev in &self.events {
            if seen.insert(ev.style.to_ascii_lowercase()) {
                used.push(ev.style.clone());
            }
        }
        used
    }

    /// Reassign `row = 0..events.len()` on all dialogue lines.
    pub fn reindex_rows(&mut self) {
        for (i, ev) in self.events.iter_mut().enumerate() {
            ev.row = i as i32;
        }
    }

    /// Compare two dialogue lines by start time.
    pub fn comp_start(a: &AssDialogue, b: &AssDialogue) -> Ordering {
        a.start.cmp(&b.start)
    }

    /// Compare two dialogue lines by end time.
    pub fn comp_end(a: &AssDialogue, b: &AssDialogue) -> Ordering {
        a.end.cmp(&b.end)
    }

    /// Compare two dialogue lines by style name.
    pub fn comp_style(a: &AssDialogue, b: &AssDialogue) -> Ordering {
        a.style.cmp(&b.style)
    }

    /// Compare two dialogue lines by actor name.
    pub fn comp_actor(a: &AssDialogue, b: &AssDialogue) -> Ordering {
        a.actor.cmp(&b.actor)
    }

    /// Compare two dialogue lines by effect name.
    pub fn comp_effect(a: &AssDialogue, b: &AssDialogue) -> Ordering {
        a.effect.cmp(&b.effect)
    }

    /// Compare two dialogue lines by layer number.
    pub fn comp_layer(a: &AssDialogue, b: &AssDialogue) -> Ordering {
        a.layer.cmp(&b.layer)
    }

    /// Sort dialogue lines using `comp`.
    ///
    /// If `selected_indices` is `None` or empty, sorts all lines stably.
    /// Otherwise, sorts each maximal contiguous run of selected indices independently,
    /// leaving unselected lines in place (matching upstream `AssFile::Sort`).
    pub fn sort_lines<F>(&mut self, comp: F, selected_indices: Option<&BTreeSet<usize>>)
    where
        F: Fn(&AssDialogue, &AssDialogue) -> Ordering,
    {
        match selected_indices {
            None => {
                self.events.sort_by(&comp);
            }
            Some(sel) if sel.is_empty() => {
                self.events.sort_by(&comp);
            }
            Some(sel) => {
                let len = self.events.len();
                let mut i = 0usize;
                while i < len {
                    if !sel.contains(&i) {
                        i += 1;
                        continue;
                    }
                    let start = i;
                    while i < len && sel.contains(&i) {
                        i += 1;
                    }
                    self.events[start..i].sort_by(&comp);
                }
            }
        }
        self.reindex_rows();
    }

    /// Add an extradata entry, deduplicating identical `(key, value)` pairs.
    ///
    /// Returns the existing or newly allocated extradata ID.
    pub fn add_extradata(&mut self, key: &str, value: &str) -> u32 {
        for entry in &self.extradata {
            if entry.key == key && entry.value == value {
                return entry.id;
            }
        }
        let id = self.next_extradata_id;
        self.next_extradata_id = self.next_extradata_id.saturating_add(1);
        self.extradata.push(AssExtradataEntry {
            id,
            key: key.to_string(),
            value: value.to_string(),
        });
        id
    }

    /// Fetch all extradata entries matching `id_list`.
    pub fn get_extradata(&self, id_list: &[u32]) -> Vec<AssExtradataEntry> {
        let mut by_id: HashMap<u32, usize> = HashMap::with_capacity(self.extradata.len());
        for (idx, e) in self.extradata.iter().enumerate() {
            by_id.insert(e.id, idx);
        }
        let mut result = Vec::new();
        for &id in id_list {
            if let Some(&idx) = by_id.get(&id) {
                result.push(self.extradata[idx].clone());
            }
        }
        result
    }

    /// Remove unreferenced extradata entries and deduplicate duplicate keys per dialogue line
    /// (keeping the latest referenced ID for each key, matching upstream `AssFile::CleanExtradata`).
    pub fn clean_extradata(&mut self) {
        if self.extradata.is_empty() {
            return;
        }

        let mut by_id: HashMap<u32, usize> = HashMap::with_capacity(self.extradata.len());
        for (idx, e) in self.extradata.iter().enumerate() {
            by_id.insert(e.id, idx);
        }

        let mut ids_used: HashSet<u32> = HashSet::new();

        for line in &mut self.events {
            if line.extradata_ids.is_empty() {
                continue;
            }

            let mut keys_used: HashMap<&str, u32> = HashMap::new();
            for &id in &line.extradata_ids {
                if let Some(&idx) = by_id.get(&id) {
                    let e = &self.extradata[idx];
                    keys_used.insert(e.key.as_str(), e.id);
                }
            }

            for &id in keys_used.values() {
                ids_used.insert(id);
            }

            if keys_used.len() != line.extradata_ids.len() {
                let mut new_ids: Vec<u32> = keys_used.values().copied().collect();
                new_ids.sort_unstable();
                line.extradata_ids = new_ids;
            }
        }

        if ids_used.len() != self.extradata.len() {
            self.extradata.retain(|e| ids_used.contains(&e.id));
        }
    }

    /// Attach a file from disk to `[Fonts]` (TrueType, OpenType, collections, Type 1) or `[Graphics]`.
    pub fn add_attachment(&mut self, path: &Path) -> Result<()> {
        let group = attachment_group_for_path(path);
        let att = AssAttachment::from_file(path, group)?;
        self.attachments.push(att);
        Ok(())
    }

    /// Attach raw bytes with a filename to `[Fonts]` or `[Graphics]`.
    pub fn add_attachment_bytes(&mut self, filename: &str, bytes: &[u8]) {
        let group = attachment_group_for_path(Path::new(filename));
        self.attachments
            .push(AssAttachment::from_bytes(filename, bytes, group));
    }

    /// Parse karaoke syllables (`\k`, `\kf`, `\ko`, `\K`) from a dialogue line.
    ///
    /// Faithful port of `ParseKaraokeSyllables` in `src/ass_karaoke.cpp`.
    pub fn parse_karaoke_syllables(line: &AssDialogue) -> Vec<KaraokeSyllable> {
        let mut syls = Vec::new();
        let mut syl = KaraokeSyllable {
            start_time: line.start.ms(),
            duration: 0,
            text: String::new(),
            tag_type: "\\k".to_string(),
            ovr_tags: std::collections::BTreeMap::new(),
        };

        for block in line.parse_tags() {
            match block {
                AssDialogueBlock::Plain(text) => {
                    syl.text.push_str(&text);
                }
                AssDialogueBlock::Comment(text) | AssDialogueBlock::Drawing { text, .. } => {
                    syl.ovr_tags
                        .entry(syl.text.len())
                        .or_default()
                        .push_str(&text);
                }
                AssDialogueBlock::Override(ovr) => {
                    let mut in_tag = false;
                    for mut tag in ovr.tags {
                        if tag.is_valid()
                            && tag.name.as_bytes().len() >= 2
                            && tag.name.as_bytes()[..2].eq_ignore_ascii_case(b"\\k")
                        {
                            if in_tag {
                                syl.ovr_tags
                                    .entry(syl.text.len())
                                    .or_default()
                                    .push('}');
                                in_tag = false;
                            }

                            if tag.name == "\\K" {
                                tag.name = "\\kf".to_string();
                            }

                            if syl.duration > 0 || !syl.text.is_empty() {
                                syls.push(syl.clone());
                                syl.text.clear();
                                syl.ovr_tags.clear();
                            }

                            syl.tag_type = tag.name;
                            syl.start_time += syl.duration;
                            syl.duration = tag
                                .params
                                .first()
                                .map(|p| p.get_int(0))
                                .unwrap_or(0)
                                * 10;
                        } else {
                            let otext = syl.ovr_tags.entry(syl.text.len()).or_default();
                            if !in_tag {
                                otext.push('{');
                            }
                            in_tag = true;
                            otext.push_str(&tag.to_ass_string());
                        }
                    }

                    if in_tag {
                        syl.ovr_tags
                            .entry(syl.text.len())
                            .or_default()
                            .push('}');
                    }
                }
            }
        }

        syls.push(syl);
        syls
    }

    /// Populate a [`Karaoke`] editor from an [`AssDialogue`] line.
    pub fn set_karaoke_line(
        karaoke: &mut Karaoke,
        line: &AssDialogue,
        auto_split: bool,
        normalize: bool,
    ) {
        let syls = Self::parse_karaoke_syllables(line);
        let end_time = if normalize {
            Some(line.end.ms())
        } else {
            None
        };
        karaoke.set_line(syls, auto_split, end_time);
    }

    /// Serialize this `AssFile` to canonical ASS v4+ text.
    ///
    /// When `include_project_garbage` is `true`, writes `[Aegisub Project Garbage]`
    /// and `[Aegisub Extradata]` (matching normal `.ass` Save); when `false`, omits them
    /// (matching Export).
    pub fn to_ass_string(&self, include_project_garbage: bool) -> String {
        let mut out = String::new();
        out.push_str("[Script Info]\n");
        out.push_str("; Script generated by Aegisub 3.5.1\n");
        out.push_str("; https://sgmy.org/\n");

        for info in &self.info {
            out.push_str(&info.get_entry_data());
            out.push('\n');
        }

        if include_project_garbage {
            out.push_str("\n[Aegisub Project Garbage]\n");
            let write_str = |out: &mut String, key: &str, val: &str| {
                if !val.is_empty() {
                    out.push_str(key);
                    out.push_str(val);
                    out.push('\n');
                }
            };
            write_str(&mut out, "Automation Scripts: ", &self.properties.automation_scripts);
            write_str(&mut out, "Export Filters: ", &self.properties.export_filters);
            write_str(&mut out, "Export Encoding: ", &self.properties.export_encoding);
            write_str(&mut out, "Last Style Storage: ", &self.properties.style_storage);
            write_str(&mut out, "Audio File: ", &self.properties.audio_file);
            write_str(&mut out, "Video File: ", &self.properties.video_file);
            write_str(&mut out, "Timecodes File: ", &self.properties.timecodes_file);
            write_str(&mut out, "Keyframes File: ", &self.properties.keyframes_file);
            if self.properties.ar_mode != 0 {
                out.push_str(&format!("Video AR Mode: {}\n", self.properties.ar_mode));
            }
            if self.properties.ar_value != 0.0 {
                out.push_str(&format!("Video AR Value: {}\n", self.properties.ar_value));
            }
            if self.properties.video_zoom != 0.0 {
                out.push_str(&format!(
                    "Video Zoom Percent: {}\n",
                    self.properties.video_zoom
                ));
            }
            if self.properties.scroll_position != 0 {
                out.push_str(&format!(
                    "Scroll Position: {}\n",
                    self.properties.scroll_position
                ));
            }
            if self.properties.active_row != 0 {
                out.push_str(&format!("Active Line: {}\n", self.properties.active_row));
            }
            if self.properties.video_position != 0 {
                out.push_str(&format!(
                    "Video Position: {}\n",
                    self.properties.video_position
                ));
            }
            for (k, v) in &self.properties.automation_settings {
                out.push_str(&format!("Automation Settings {k}: {v}\n"));
            }
        }

        if !self.styles.is_empty() {
            out.push_str("\n[V4+ Styles]\n");
            out.push_str("Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding\n");
            for style in &self.styles {
                out.push_str(style.get_entry_data());
                out.push('\n');
            }
        }

        let mut last_att_group: Option<AssEntryGroup> = None;
        for att in &self.attachments {
            if last_att_group != Some(att.group) {
                out.push('\n');
                out.push_str(att.group.header());
                out.push('\n');
                last_att_group = Some(att.group);
            }
            out.push_str(att.get_entry_data());
            if !att.get_entry_data().ends_with('\n') {
                out.push('\n');
            }
        }

        if !self.events.is_empty() {
            out.push_str("\n[Events]\n");
            out.push_str("Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n");
            for ev in &self.events {
                out.push_str(&ev.get_entry_data());
                out.push('\n');
            }
        }

        if include_project_garbage && !self.extradata.is_empty() {
            out.push_str("\n[Aegisub Extradata]\n");
            for edi in &self.extradata {
                let key_enc = inline_string_encode(&edi.key);
                let val_enc = inline_string_encode(&edi.value);
                if 4 * edi.value.len() < 3 * val_enc.len() {
                    let uu = uu_encode(edi.value.as_bytes(), false);
                    out.push_str(&format!("Data: {},{},u{}\n", edi.id, key_enc, uu));
                } else {
                    out.push_str(&format!("Data: {},{},e{}\n", edi.id, key_enc, val_enc));
                }
            }
        }

        out
    }
}

fn attachment_group_for_path(path: &Path) -> AssEntryGroup {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("ttf" | "ttc" | "otf" | "otc" | "pfb") => AssEntryGroup::Font,
        _ => AssEntryGroup::Graphic,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aegisub_core::time::Time;

    #[test]
    fn resolution_gabest_fallbacks_and_layout() {
        let mut f = AssFile::new();
        assert_eq!(f.get_resolution(), (384, 288));

        f.set_script_info("PlayResY", "1024");
        assert_eq!(f.get_resolution(), (1280, 1024));

        f.set_script_info("PlayResY", "720");
        assert_eq!(f.get_resolution(), (960, 720));

        f.set_script_info("PlayResY", "");
        f.set_script_info("PlayResX", "1280");
        assert_eq!(f.get_resolution(), (1280, 1024));

        f.set_script_info("PlayResX", "800");
        assert_eq!(f.get_resolution(), (800, 600));

        // Effective layout resolution
        assert_eq!(f.get_effective_layout_resolution(Some((1920, 1080))), (1920, 1080));
        assert_eq!(f.get_effective_layout_resolution(None), (800, 600));
        f.set_script_info("LayoutResX", "1280");
        f.set_script_info("LayoutResY", "720");
        assert_eq!(f.get_effective_layout_resolution(Some((1920, 1080))), (1280, 720));
    }

    #[test]
    fn script_info_case_insensitive_and_delete() {
        let mut f = AssFile::new();
        f.load_default(true);
        assert_eq!(f.get_script_info("scripttype"), "v4.00+");
        f.set_script_info("TITLE", "Custom");
        assert_eq!(f.get_script_info("Title"), "Custom");
        f.set_script_info("title", "");
        assert_eq!(f.get_script_info("Title"), "");
    }

    #[test]
    fn opentype_attachments_keep_font_group_and_filename_across_ass_roundtrip() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("CJK-Regular.OTF");
        let payload = b"OTTO\x00\x01\x02\x03";
        std::fs::write(&path, payload).unwrap();

        let mut file = AssFile::new();
        file.load_default(false);
        file.add_attachment(&path).unwrap();
        file.add_attachment_bytes("日本語.oTc", b"ttcf\x00\x02");
        file.add_attachment_bytes("cover.png", b"png");
        let raw = file.to_ass_string(false);
        assert!(raw.contains("[Fonts]\nfontname: CJK-Regular.OTF\n"));
        assert!(raw.contains("\nfontname: 日本語.oTc\n"));
        assert!(raw.contains("[Graphics]\nfilename: cover.png\n"));

        let read = crate::parser::AssParser::parse_str(&raw, false).unwrap();
        assert_eq!(read.attachments.len(), 3);
        for (original, parsed) in file.attachments.iter().zip(&read.attachments) {
            assert_eq!(original.group(), parsed.group());
            assert_eq!(original.get_filename(false), parsed.get_filename(false));
            assert_eq!(original.decode_bytes(), parsed.decode_bytes());
        }
    }

    #[test]
    fn contiguous_run_selection_sort() {
        let mut f = AssFile::new();
        for &ms in &[5000, 3000, 1000, 9000, 4000, 2000] {
            let mut d = AssDialogue::new();
            d.start = Time::new(ms);
            f.events.push(d);
        }
        // Select indices {1, 2} and {4, 5}, leaving 0 and 3 untouched
        let sel: BTreeSet<usize> = [1, 2, 4, 5].into_iter().collect();
        f.sort_lines(AssFile::comp_start, Some(&sel));
        let times: Vec<i32> = f.events.iter().map(|e| e.start.ms()).collect();
        assert_eq!(times, vec![5000, 1000, 3000, 9000, 2000, 4000]);
        assert_eq!(f.events[5].row, 5);
    }

    #[test]
    fn extradata_dedup_and_clean() {
        let mut f = AssFile::new();
        let id0 = f.add_extradata("keyA", "val1");
        let id0_dup = f.add_extradata("keyA", "val1");
        let id1 = f.add_extradata("keyA", "val2");
        let id2 = f.add_extradata("keyB", "unused");
        assert_eq!(id0, 0);
        assert_eq!(id0_dup, 0);
        assert_eq!(id1, 1);
        assert_eq!(id2, 2);

        let mut d = AssDialogue::new();
        // References two entries with the same keyA; clean_extradata keeps the later one (id1)
        d.extradata_ids = vec![id0, id1];
        f.events.push(d);

        f.clean_extradata();
        assert_eq!(f.events[0].extradata_ids, vec![id1]);
        assert_eq!(f.extradata.len(), 1);
        assert_eq!(f.extradata[0].id, id1);
    }

    #[test]
    fn parse_karaoke_syllables_and_k_normalization() {
        let mut d = AssDialogue::new();
        d.start = Time::new(1000);
        d.end = Time::new(3000);
        d.text = r"{\K50}He{\i1}{\kf100}llo {\ko50}world".to_string();

        let syls = AssFile::parse_karaoke_syllables(&d);
        assert_eq!(syls.len(), 3);
        assert_eq!(syls[0].tag_type, "\\kf"); // \K normalized to \kf
        assert_eq!(syls[0].start_time, 1000);
        assert_eq!(syls[0].duration, 500);
        assert_eq!(syls[0].text, "He");
        assert_eq!(syls[0].ovr_tags.get(&2).map(String::as_str), Some("{\\i1}"));

        assert_eq!(syls[1].tag_type, "\\kf");
        assert_eq!(syls[1].start_time, 1500);
        assert_eq!(syls[1].duration, 1000);
        assert_eq!(syls[1].text, "llo ");

        assert_eq!(syls[2].tag_type, "\\ko");
        assert_eq!(syls[2].start_time, 2500);
        assert_eq!(syls[2].duration, 500);
        assert_eq!(syls[2].text, "world");
    }
}
