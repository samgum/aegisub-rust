//! EBU Tech 3264 (1991) STL binary subtitle writer (`.stl`).
//!
//! Produces exact 1024-byte `BlockGSI` header followed by 128-byte `BlockTTI` blocks,
//! supporting all 6 TV standards, 3 display standards, 6 character encodings
//! (ISO-6937-2, ISO-8859-5/6/7/8, non-standard UTF-8 `CCT="U8"`), line wrapping modes,
//! and extension blocks (`ebn 0..N, 255`).
//!
//! Faithful port of `src/subtitle_format_ebu3264.cpp` and `src/dialog_export_ebu3264.h`.

use std::fs;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use aegisub_ass::{AssDialogue, AssDialogueBlock, AssDialogueBlockOverride, AssFile, AssStyle};
use aegisub_core::charset::{encode_string, iso6937_encode};
use aegisub_core::line_wrap::{wrap_lines, WrapMode};
use aegisub_core::vfr::{Framerate, TimeMode};
use serde::{Deserialize, Serialize};

use crate::common::{
    merge_identical, recombine_overlaps, strip_comments, SubtitleFormat,
};
use crate::{Error, Result};

/// Packed 4-byte EBU SMPTE timecode `(h, m, s, f)`.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct EbuTimecode {
    pub h: u8,
    pub m: u8,
    pub s: u8,
    pub f: u8,
}

/// TV standard (framerate + disk format code).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum EbuTvStandard {
    /// 23.976 fps non-dropframe (marked as `STL24.01`).
    Stl23 = 0,
    /// 24 fps film (`STL24.01`).
    Stl24 = 1,
    /// 25 fps PAL (`STL25.01`).
    Stl25 = 2,
    /// 29.97 fps non-dropframe (`STL30.01`).
    Stl29 = 3,
    /// 29.97 fps SMPTE dropframe (`STL30.01`).
    Stl29Drop = 4,
    /// 30 fps NTSC monochrome (`STL30.01`).
    Stl30 = 5,
}

/// Subtitle text character encoding table (`CCT`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum EbuTextEncoding {
    /// ISO 6937-2 (Latin/Western Europe, `CCT="00"`).
    Iso6937_2 = 0,
    /// ISO 8859-5 (Cyrillic, `CCT="01"`).
    Iso8859_5 = 1,
    /// ISO 8859-6 (Arabic, `CCT="02"`).
    Iso8859_6 = 2,
    /// ISO 8859-7 (Greek, `CCT="03"`).
    Iso8859_7 = 3,
    /// ISO 8859-8 (Hebrew, `CCT="04"`).
    Iso8859_8 = 4,
    /// Non-standard UTF-8 (`CCT="U8"`).
    Utf8 = 5,
}

/// Line-wrapping policy when a row exceeds `max_line_length`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum EbuLineWrappingMode {
    /// Wrap overly-long lines using the script's ASS `WrapStyle`.
    AutoWrap = 0,
    /// Wrap overly-long lines with balanced line widths.
    AutoWrapBalance = 1,
    /// Fail export if any line exceeds `max_line_length`.
    AbortOverLength = 2,
    /// Skip lines that exceed `max_line_length`.
    IgnoreOverLength = 3,
}

/// EBU Display Standard Code (`DSC`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum EbuDisplayStandard {
    /// Open subtitles (`DSC='0'`).
    Open = 0,
    /// Level-1 teletext closed captions (`DSC='1'`).
    Level1 = 1,
    /// Level-2 teletext closed captions (`DSC='2'`).
    Level2 = 2,
}

/// Configuration for EBU Tech 3264-1991 STL export.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct EbuExportSettings {
    pub tv_standard: EbuTvStandard,
    pub text_encoding: EbuTextEncoding,
    pub max_line_length: usize,
    pub line_wrapping_mode: EbuLineWrappingMode,
    pub translate_alignments: bool,
    pub timecode_offset: EbuTimecode,
    pub inclusive_end_times: bool,
    pub display_standard: EbuDisplayStandard,
}

impl Default for EbuExportSettings {
    fn default() -> Self {
        Self {
            tv_standard: EbuTvStandard::Stl25,
            text_encoding: EbuTextEncoding::Iso6937_2,
            max_line_length: 42,
            line_wrapping_mode: EbuLineWrappingMode::AutoWrap,
            translate_alignments: true,
            timecode_offset: EbuTimecode::default(),
            inclusive_end_times: true,
            display_standard: EbuDisplayStandard::Open,
        }
    }
}

impl EbuExportSettings {
    /// Return the [`Framerate`] corresponding to `self.tv_standard`.
    pub fn framerate(&self) -> Framerate {
        match self.tv_standard {
            EbuTvStandard::Stl23 => Framerate::from_rational(24_000, 1001, false).unwrap(),
            EbuTvStandard::Stl24 => Framerate::from_rational(24, 1, false).unwrap(),
            EbuTvStandard::Stl25 => Framerate::from_rational(25, 1, false).unwrap(),
            EbuTvStandard::Stl29 => Framerate::from_rational(30_000, 1001, false).unwrap(),
            EbuTvStandard::Stl29Drop => Framerate::from_rational(30_000, 1001, true).unwrap(),
            EbuTvStandard::Stl30 => Framerate::from_rational(30, 1, false).unwrap(),
        }
    }

    /// Encode UTF-8 text into the configured EBU STL character set.
    pub fn encode_text(&self, text: &str) -> Result<Vec<u8>> {
        match self.text_encoding {
            EbuTextEncoding::Iso6937_2 => Ok(iso6937_encode(text, true)?),
            EbuTextEncoding::Iso8859_5 => Ok(encode_string(text, "iso-8859-5")?),
            EbuTextEncoding::Iso8859_6 => Ok(encode_string(text, "iso-8859-6")?),
            EbuTextEncoding::Iso8859_7 => Ok(encode_string(text, "iso-8859-7")?),
            EbuTextEncoding::Iso8859_8 => Ok(encode_string(text, "iso-8859-8")?),
            EbuTextEncoding::Utf8 => Ok(text.as_bytes().to_vec()),
        }
    }
}

/// Exact size of an EBU STL GSI header block in bytes.
pub const EBU_GSI_SIZE: usize = 1024;
/// Exact size of an EBU STL TTI block in bytes.
pub const EBU_TTI_SIZE: usize = 128;
/// Size of the `TF` text field inside each `BlockTTI`.
pub const EBU_TTI_TF_SIZE: usize = 112;

const EBU_FORMAT_ITALIC_OFF: u8 = 0x81;
const EBU_FORMAT_ITALIC_ON: u8 = 0x80;
const EBU_FORMAT_UNDERLINE_OFF: u8 = 0x83;
const EBU_FORMAT_UNDERLINE_ON: u8 = 0x82;
const EBU_FORMAT_LINEBREAK: u8 = 0x8A;
const EBU_FORMAT_UNUSED_SPACE: u8 = 0x8F;

#[derive(Debug, Clone)]
struct EbuFormattedText {
    text: String,
    underline: bool,
    italic: bool,
    word_start: bool,
}

type EbuTextRow = Vec<EbuFormattedText>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
enum JustificationCode {
    Left = 1,
    Centre = 2,
    Right = 3,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VerticalPosition {
    Bottom = 0,
    Middle = 1,
    Top = 2,
}

#[derive(Debug, Clone)]
struct EbuSubtitle {
    group_number: u8,
    cumulative_status: u8,
    time_in: i32,
    time_out: i32,
    comment_flag: u8,
    justification_code: JustificationCode,
    vertical_position: VerticalPosition,
    text_rows: Vec<EbuTextRow>,
}

impl Default for EbuSubtitle {
    fn default() -> Self {
        Self {
            group_number: 0,
            cumulative_status: 0,
            time_in: 0,
            time_out: 0,
            comment_flag: 0,
            justification_code: JustificationCode::Centre,
            vertical_position: VerticalPosition::Bottom,
            text_rows: Vec::new(),
        }
    }
}

impl EbuSubtitle {
    fn process_overrides(
        ob: &AssDialogueBlockOverride,
        underline: &mut bool,
        italic: &mut bool,
        align: &mut i32,
        style_underline: bool,
        style_italic: bool,
    ) {
        for tag in &ob.tags {
            match tag.name.as_str() {
                "\\u" => {
                    *underline = tag
                        .params
                        .first()
                        .map(|p| p.get_bool(style_underline))
                        .unwrap_or(style_underline);
                }
                "\\i" => {
                    *italic = tag
                        .params
                        .first()
                        .map(|p| p.get_bool(style_italic))
                        .unwrap_or(style_italic);
                }
                "\\an" => {
                    *align = tag
                        .params
                        .first()
                        .map(|p| p.get_int(*align))
                        .unwrap_or(*align);
                }
                "\\a" => {
                    if let Some(p) = tag.params.first() {
                        if !p.omitted {
                            *align = AssStyle::ssa_to_ass_alignment(p.get_int(2));
                        }
                    }
                }
                _ => {}
            }
        }
    }

    fn set_alignment(&mut self, mut ass_alignment: i32) {
        if !(1..=9).contains(&ass_alignment) {
            ass_alignment = 2;
        }
        self.vertical_position = match (ass_alignment - 1) / 3 {
            0 => VerticalPosition::Bottom,
            1 => VerticalPosition::Middle,
            _ => VerticalPosition::Top,
        };
        self.justification_code = match (ass_alignment - 1) % 3 + 1 {
            1 => JustificationCode::Left,
            3 => JustificationCode::Right,
            _ => JustificationCode::Centre,
        };
    }

    fn set_text_from_ass(
        &mut self,
        line: &AssDialogue,
        style_underline: bool,
        style_italic: bool,
        mut align: i32,
        wrap_mode: i32,
    ) {
        self.text_rows.clear();
        self.text_rows.push(vec![EbuFormattedText {
            text: String::new(),
            underline: style_underline,
            italic: style_italic,
            word_start: true,
        }]);

        let mut underline = style_underline;
        let mut italic = style_italic;

        for block in line.parse_tags() {
            match block {
                AssDialogueBlock::Plain(plain_raw) => {
                    let text = plain_raw.replace("\\t", " ");
                    let bytes = text.as_bytes();
                    let mut start = 0usize;
                    let mut i = 0usize;
                    while i < bytes.len() {
                        let is_space = bytes[i] == b' ';
                        let is_break = i + 1 < bytes.len()
                            && bytes[i] == b'\\'
                            && (bytes[i + 1] == b'N' || bytes[i + 1] == b'n');
                        if !is_space && !is_break {
                            i += 1;
                            continue;
                        }

                        let cur_row = self.text_rows.last_mut().unwrap();
                        cur_row.last_mut().unwrap().text.push_str(&text[start..i]);

                        if is_break && (bytes[i + 1] == b'N' || wrap_mode == 1) {
                            self.text_rows.push(vec![EbuFormattedText {
                                text: String::new(),
                                underline,
                                italic,
                                word_start: true,
                            }]);
                            start = i + 2;
                            i += 2;
                        } else {
                            let cur_row = self.text_rows.last_mut().unwrap();
                            cur_row.last_mut().unwrap().text.push(' ');
                            cur_row.push(EbuFormattedText {
                                text: String::new(),
                                underline,
                                italic,
                                word_start: true,
                            });
                            let step = if is_break { 2 } else { 1 };
                            start = i + step;
                            i += step;
                        }
                    }

                    let cur_row = self.text_rows.last_mut().unwrap();
                    cur_row.last_mut().unwrap().text.push_str(&text[start..]);
                }
                AssDialogueBlock::Override(ovr) => {
                    Self::process_overrides(
                        &ovr,
                        &mut underline,
                        &mut italic,
                        &mut align,
                        style_underline,
                        style_italic,
                    );
                    let cur_row = self.text_rows.last_mut().unwrap();
                    let last = cur_row.last_mut().unwrap();
                    if underline != last.underline || italic != last.italic {
                        if last.text.is_empty() {
                            last.underline = underline;
                            last.italic = italic;
                        } else {
                            cur_row.push(EbuFormattedText {
                                text: String::new(),
                                underline,
                                italic,
                                word_start: false,
                            });
                        }
                    }
                }
                AssDialogueBlock::Comment(_) | AssDialogueBlock::Drawing { .. } => {}
            }
        }

        for row in &mut self.text_rows {
            for part in row.iter_mut() {
                if part.text.contains("\\h") {
                    part.text = part.text.replace("\\h", " ");
                }
            }
        }

        self.set_alignment(align);
    }

    fn split_lines(&mut self, max_width: usize, split_type: i32) {
        let mode = match split_type {
            0 => WrapMode::BalancedFirstLonger,
            1 => WrapMode::Greedy,
            2 => return,
            3 => WrapMode::BalancedLastLonger,
            4 => WrapMode::Balanced,
            _ => return,
        };

        let mut new_text: Vec<EbuTextRow> = Vec::with_capacity(self.text_rows.len());
        for row in &self.text_rows {
            let mut word_lengths: Vec<i64> = Vec::new();
            for cur_block in row {
                if cur_block.word_start || word_lengths.is_empty() {
                    word_lengths.push(0);
                }
                *word_lengths.last_mut().unwrap() += cur_block.text.chars().count() as i64;
            }

            let split_points = wrap_lines(&word_lengths, max_width as i64, mode);
            if split_points.is_empty() {
                new_text.push(row.clone());
                continue;
            }

            new_text.push(Vec::new());
            let mut cur_word = 0usize;
            let mut split_idx = 0usize;
            for cur_block in row {
                if cur_block.word_start && split_idx < split_points.len() {
                    if split_points[split_idx] == cur_word {
                        new_text.push(Vec::new());
                        split_idx += 1;
                    }
                    cur_word += 1;
                }
                new_text.last_mut().unwrap().push(cur_block.clone());
            }
        }

        self.text_rows = new_text;
    }

    fn check_line_lengths(&self, max_width: usize) -> bool {
        for row in &self.text_rows {
            let line_len: usize = row.iter().map(|b| b.text.chars().count()).sum();
            if line_len > max_width {
                return false;
            }
        }
        true
    }
}

fn convert_subtitles(
    copy: &mut AssFile,
    settings: &EbuExportSettings,
) -> Result<Vec<EbuSubtitle>> {
    strip_comments(copy);
    copy.sort_lines(AssFile::comp_start, None);
    recombine_overlaps(copy);
    merge_identical(copy);

    let line_wrap_type = copy.get_script_info_as_int("WrapStyle");
    let fps = settings.framerate();
    let tcofs = settings.timecode_offset;
    let timecode_bias =
        fps.frame_at_smpte(tcofs.h as i32, tcofs.m as i32, tcofs.s as i32, tcofs.f as i32);

    let default_style = AssStyle::default();
    let mut subs_list = Vec::with_capacity(copy.events.len());

    for line in &copy.events {
        let mut imline = EbuSubtitle {
            group_number: 0,
            comment_flag: 0,
            cumulative_status: 0,
            time_in: fps.frame_at_time(line.start.ms(), TimeMode::Exact) + timecode_bias,
            time_out: fps.frame_at_time(line.end.ms(), TimeMode::Exact) + timecode_bias
                - i32::from(settings.inclusive_end_times),
            ..EbuSubtitle::default()
        };

        let style = copy.get_style(&line.style).unwrap_or(&default_style);
        imline.set_text_from_ass(
            line,
            style.underline,
            style.italic,
            style.alignment,
            line_wrap_type,
        );

        match settings.line_wrapping_mode {
            EbuLineWrappingMode::AutoWrap => {
                imline.split_lines(settings.max_line_length, line_wrap_type);
                subs_list.push(imline);
            }
            EbuLineWrappingMode::AutoWrapBalance => {
                imline.split_lines(settings.max_line_length, WrapMode::Balanced as i32);
                subs_list.push(imline);
            }
            EbuLineWrappingMode::AbortOverLength => {
                if !imline.check_line_lengths(settings.max_line_length) {
                    return Err(Error::EbuConversionFailed(format!(
                        "Line over maximum length: {}",
                        line.text
                    )));
                }
                subs_list.push(imline);
            }
            EbuLineWrappingMode::IgnoreOverLength => {
                if imline.check_line_lengths(settings.max_line_length) {
                    subs_list.push(imline);
                }
            }
        }
    }

    if subs_list.is_empty() {
        let mut blank = EbuSubtitle::default();
        blank.text_rows.push(vec![EbuFormattedText {
            text: " ".to_string(),
            underline: false,
            italic: false,
            word_start: true,
        }]);
        subs_list.push(blank);
    }

    Ok(subs_list)
}

fn encode_subtitle_line(
    sub: &EbuSubtitle,
    settings: &EbuExportSettings,
    enable_formatting: bool,
) -> Result<Vec<u8>> {
    let mut full = Vec::new();
    for row in &sub.text_rows {
        if !full.is_empty() {
            full.push(EBU_FORMAT_LINEBREAK);
        }
        let mut underline = false;
        let mut italic = false;
        for block in row {
            if enable_formatting {
                if underline != block.underline {
                    full.push(if block.underline {
                        EBU_FORMAT_UNDERLINE_ON
                    } else {
                        EBU_FORMAT_UNDERLINE_OFF
                    });
                }
                if italic != block.italic {
                    full.push(if block.italic {
                        EBU_FORMAT_ITALIC_ON
                    } else {
                        EBU_FORMAT_ITALIC_OFF
                    });
                }
                underline = block.underline;
                italic = block.italic;
            }
            full.extend_from_slice(&settings.encode_text(&block.text)?);
        }
    }
    Ok(full)
}

fn smpte_at_frame(fps: &Framerate, frame: i32) -> EbuTimecode {
    let (h, m, s, f) = fps.smpte_at_frame(frame);
    EbuTimecode {
        h: h.clamp(0, 99) as u8,
        m: m.clamp(0, 59) as u8,
        s: s.clamp(0, 59) as u8,
        f: f.clamp(0, 99) as u8,
    }
}

#[derive(Debug, Clone)]
struct BlockTti {
    sgn: u8,
    sn: u16,
    ebn: u8,
    cs: u8,
    tci: EbuTimecode,
    tco: EbuTimecode,
    vp: u8,
    jc: u8,
    cf: u8,
    tf: [u8; EBU_TTI_TF_SIZE],
}

impl BlockTti {
    fn to_bytes(&self) -> [u8; EBU_TTI_SIZE] {
        let mut buf = [0u8; EBU_TTI_SIZE];
        buf[0] = self.sgn;
        let sn_bytes = self.sn.to_le_bytes();
        buf[1] = sn_bytes[0];
        buf[2] = sn_bytes[1];
        buf[3] = self.ebn;
        buf[4] = self.cs;
        buf[5] = self.tci.h;
        buf[6] = self.tci.m;
        buf[7] = self.tci.s;
        buf[8] = self.tci.f;
        buf[9] = self.tco.h;
        buf[10] = self.tco.m;
        buf[11] = self.tco.s;
        buf[12] = self.tco.f;
        buf[13] = self.vp;
        buf[14] = self.jc;
        buf[15] = self.cf;
        buf[16..EBU_TTI_SIZE].copy_from_slice(&self.tf);
        buf
    }
}

fn create_tti_blocks(
    subs_list: &[EbuSubtitle],
    settings: &EbuExportSettings,
) -> Result<Vec<BlockTti>> {
    let fps = settings.framerate();
    let (min_row, max_row): (u8, u8) = if settings.display_standard == EbuDisplayStandard::Open {
        (0, 100)
    } else {
        (1, 24)
    };

    let enable_formatting = settings.display_standard == EbuDisplayStandard::Open;
    let mut tti = Vec::with_capacity(subs_list.len());

    for (idx, sub) in subs_list.iter().enumerate() {
        let fullbytes = encode_subtitle_line(sub, settings, enable_formatting)?;
        // SN is 16-bit, EBN 0xf0..0xfe are reserved, TNB has five ASCII digits.
        let continuation_blocks = fullbytes.len() / EBU_TTI_TF_SIZE;
        if idx > u16::MAX as usize || continuation_blocks > 0xf0
            || tti.len() + continuation_blocks + 1 > 99_999
        {
            return Err(Error::EbuConversionFailed(
                "Subtitle exceeds STL block numbering limits".into(),
            ));
        }

        let vp = if settings.translate_alignments {
            match sub.vertical_position {
                VerticalPosition::Top => min_row,
                VerticalPosition::Middle => {
                    let mid = (max_row as isize / 2)
                        - ((max_row as isize / 5) * sub.text_rows.len() as isize);
                    mid.clamp(min_row as isize, (max_row - 1) as isize) as u8
                }
                VerticalPosition::Bottom => max_row - 1,
            }
        } else {
            max_row - 1
        };
        let jc = if settings.translate_alignments {
            sub.justification_code as u8
        } else {
            JustificationCode::Centre as u8
        };

        let base = BlockTti {
            sgn: sub.group_number,
            sn: (idx as u16),
            ebn: 255,
            cs: sub.cumulative_status,
            tci: smpte_at_frame(&fps, sub.time_in),
            tco: smpte_at_frame(&fps, sub.time_out),
            vp,
            jc,
            cf: sub.comment_flag,
            tf: [EBU_FORMAT_UNUSED_SPACE; EBU_TTI_TF_SIZE],
        };

        if fullbytes.is_empty() {
            tti.push(base);
            continue;
        }

        let mut num_blocks: u8 = 0;
        let mut pos = 0usize;
        while pos < fullbytes.len() {
            let bytes_remaining = fullbytes.len() - pos;
            let mut blk = base.clone();
            blk.ebn = if bytes_remaining >= EBU_TTI_TF_SIZE {
                let cur = num_blocks;
                num_blocks = num_blocks.saturating_add(1);
                cur
            } else {
                255
            };
            let chunk_len = bytes_remaining.min(EBU_TTI_TF_SIZE);
            blk.tf[..chunk_len].copy_from_slice(&fullbytes[pos..pos + chunk_len]);
            tti.push(blk);

            // If we exactly filled the final block, append a terminator block (ebn = 255)
            if bytes_remaining == EBU_TTI_TF_SIZE {
                tti.push(base.clone());
            }
            pos += EBU_TTI_TF_SIZE;
        }
    }

    Ok(tti)
}

fn current_utc_ymdhms() -> (u32, u32, u32, u32, u32, u32) {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let days = (secs / 86_400) as i64;
    let rem = (secs % 86_400) as u32;
    let hour = rem / 3600;
    let min = (rem % 3600) / 60;
    let sec = rem % 60;

    // Howard Hinnant's civil_from_days algorithm (UTC)
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = (y + i64::from(m <= 2)) as u32;
    (year, m as u32, d as u32, hour, min, sec)
}

fn write_cp850_field(dst: &mut [u8], text: &str) {
    // Space-padded CP850/ASCII header field (matching upstream GSI CP850 conversion)
    // GSI explicitly advertises CP850, independent of the TTI encoding.
    const HIGH: &str = "ÇüéâäàåçêëèïîìÄÅÉæÆôöòûùÿÖÜø£Ø×ƒáíóúñÑªº¿®¬½¼¡«»░▒▓│┤ÁÂÀ©╣║╗╝¢¥┐└┴┬├─┼ãÃ╚╔╩╦╠═╬¤ðÐÊËÈıÍÎÏ┘┌█▄¦Ì▀ÓßÔÒõÕµþÞÚÛÙýÝ¯´\u{ad}±‗¾¶§÷¸°¨·¹³²■\u{a0}";
    for (slot, ch) in dst.iter_mut().zip(text.chars()) {
        *slot = if ch.is_ascii_graphic() || ch == ' ' {
            ch as u8
        } else {
            HIGH.chars().position(|c| c == ch).map_or(b'?', |i| i as u8 + 128)
        };
    }
}

fn create_gsi_header(
    copy: &AssFile,
    settings: &EbuExportSettings,
    first_tci: EbuTimecode,
    total_blocks: usize,
    total_subtitles: usize,
) -> [u8; EBU_GSI_SIZE] {
    let mut gsi = [b' '; EBU_GSI_SIZE];

    // 0..3: CPN ("850")
    gsi[0..3].copy_from_slice(b"850");

    // 3..11: DFC (8 bytes)
    let dfc = match settings.tv_standard {
        EbuTvStandard::Stl23 | EbuTvStandard::Stl24 => b"STL24.01",
        EbuTvStandard::Stl29 | EbuTvStandard::Stl29Drop | EbuTvStandard::Stl30 => b"STL30.01",
        EbuTvStandard::Stl25 => b"STL25.01",
    };
    gsi[3..11].copy_from_slice(dfc);

    // 11..12: DSC (1 byte)
    gsi[11] = b'0' + (settings.display_standard as u8);

    // 12..14: CCT (2 bytes)
    if settings.text_encoding == EbuTextEncoding::Utf8 {
        gsi[12..14].copy_from_slice(b"U8");
    } else {
        gsi[12] = b'0';
        gsi[13] = b'0' + (settings.text_encoding as u8);
    }

    // 14..16: LC (2 bytes)
    gsi[14..16].copy_from_slice(b"00");

    // 16..48: OPT (Original Programme Title, 32 bytes)
    write_cp850_field(&mut gsi[16..48], copy.get_script_info("Title"));
    // 48..144: OET, TPT, TET (3 * 32 bytes, spaces)
    // 144..176: TN (Translator Name, 32 bytes)
    write_cp850_field(
        &mut gsi[144..176],
        copy.get_script_info("Original Translation"),
    );
    // 176..208: TCD (32 bytes, spaces)

    let (year, month, day, hour, min, sec) = current_utc_ymdhms();
    let yy = year % 100;

    // 208..224: SLR (16 bytes: "AGI-YYMMDDHHMMSS")
    let slr = format!("AGI-{yy:02}{month:02}{day:02}{hour:02}{min:02}{sec:02}");
    gsi[208..224].copy_from_slice(&slr.as_bytes()[..16]);

    // 224..230: CD (6 bytes: "YYMMDD")
    let ymd = format!("{yy:02}{month:02}{day:02}");
    gsi[224..230].copy_from_slice(&ymd.as_bytes()[..6]);
    // 230..236: RD (6 bytes: "YYMMDD")
    gsi[230..236].copy_from_slice(&ymd.as_bytes()[..6]);
    // 236..238: RN (2 bytes: "00")
    gsi[236..238].copy_from_slice(b"00");

    // 238..243: TNB (5 bytes: "%5u")
    let tnb = format!("{:5}", total_blocks.min(99_999));
    gsi[238..243].copy_from_slice(&tnb.as_bytes()[..5]);

    // 243..248: TNS (5 bytes: "%5u")
    let tns = format!("{:5}", total_subtitles.min(99_999));
    gsi[243..248].copy_from_slice(&tns.as_bytes()[..5]);

    // 248..251: TNG (3 bytes: "001")
    gsi[248..251].copy_from_slice(b"001");

    // 251..253: MNC (2 bytes: "%02u")
    let mnc = format!("{:02}", settings.max_line_length.min(99));
    gsi[251..253].copy_from_slice(&mnc.as_bytes()[..2]);

    // 253..255: MNR (2 bytes: "99")
    gsi[253..255].copy_from_slice(b"99");

    // 255..256: TCS (1 byte: '1')
    gsi[255] = b'1';

    // 256..264: TCP (8 bytes: timecode offset)
    let tcofs = settings.timecode_offset;
    let tcp = format!(
        "{:02}{:02}{:02}{:02}",
        tcofs.h, tcofs.m, tcofs.s, tcofs.f
    );
    gsi[256..264].copy_from_slice(&tcp.as_bytes()[..8]);

    // 264..272: TCF (8 bytes: first in-cue)
    let tcf = format!(
        "{:02}{:02}{:02}{:02}",
        first_tci.h, first_tci.m, first_tci.s, first_tci.f
    );
    gsi[264..272].copy_from_slice(&tcf.as_bytes()[..8]);

    // 272..273: TND ('1'), 273..274: DSN ('1')
    gsi[272] = b'1';
    gsi[273] = b'1';

    // 274..277: CO ("XXX")
    gsi[274..277].copy_from_slice(b"XXX");

    // 277..309: PUB (32 bytes, spaces)
    // 309..341: EN (Editor's Name, 32 bytes)
    write_cp850_field(&mut gsi[309..341], copy.get_script_info("Original Editing"));
    // 341..373: ECD (32 bytes, spaces)
    // 373..448: unused (75 bytes, spaces)

    // 448..1024: UDA (576 bytes)
    if settings.text_encoding == EbuTextEncoding::Utf8 {
        let note = b"This file was exported by Aegisub using non-standard UTF-8 encoding for the subtitle blocks. The TTI.TF field contains UTF-8-encoded text interspersed with the standard formatting codes, which are not encoded. GSI.CCT is set to 'U8' to signify this.";
        let len = note.len().min(576);
        gsi[448..448 + len].copy_from_slice(&note[..len]);
        // Match upstream strncpy NUL padding for the remainder of UDA?
        // Upstream `strncpy` zeroes trailing bytes; leaving spaces or NULs is fine;
        // let's zero-pad after `note` like `strncpy` for exact upstream byte parity.
        for b in &mut gsi[448 + len..EBU_GSI_SIZE] {
            *b = 0;
        }
    }

    gsi
}

/// Serialize an [`AssFile`] to raw EBU Tech 3264 STL binary bytes (`1024 + 128 * N` bytes).
pub fn write_ebu3264_bytes(src: &AssFile, settings: &EbuExportSettings) -> Result<Vec<u8>> {
    let mut copy = src.clone();
    let subs_list = convert_subtitles(&mut copy, settings)?;
    let tti_blocks = create_tti_blocks(&subs_list, settings)?;
    let first_tci = tti_blocks.first().map(|b| b.tci).unwrap_or_default();
    let gsi = create_gsi_header(&copy, settings, first_tci, tti_blocks.len(), subs_list.len());

    let mut out = Vec::with_capacity(EBU_GSI_SIZE + tti_blocks.len() * EBU_TTI_SIZE);
    out.extend_from_slice(&gsi);
    for blk in &tti_blocks {
        out.extend_from_slice(&blk.to_bytes());
    }
    Ok(out)
}

/// EBU Tech 3264 (1991) `.stl` binary subtitle format writer.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Ebu3264SubtitleFormat {
    pub settings: EbuExportSettings,
}

impl SubtitleFormat for Ebu3264SubtitleFormat {
    fn name(&self) -> &'static str {
        "EBU subtitling data exchange format (EBU tech 3264, 1991)"
    }

    fn write_wildcards(&self) -> &'static [&'static str] {
        &["stl"]
    }

    fn write_file(
        &self,
        src: &AssFile,
        path: &Path,
        _fps: &Framerate,
        _encoding: Option<&str>,
    ) -> Result<()> {
        let bytes = write_ebu3264_bytes(src, &self.settings)?;
        fs::write(path, bytes)?;
        Ok(())
    }
}
