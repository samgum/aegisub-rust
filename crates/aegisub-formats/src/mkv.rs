//! Pure-Rust Matroska / EBML subtitle track lister and extractor (`.mkv`, `.mka`, `.mks`).
//!
//! Supports `S_TEXT/ASS`, `S_TEXT/SSA`, and `S_TEXT/UTF8` (SRT) subtitle tracks,
//! zlib (`ContentCompAlgo == 0`) and header-stripping (`ContentCompAlgo == 3`) compression,
//! `ReadOrder` sorting, and upstream safety caps (`16 MiB` per frame, `64 MiB` total).
//!
//! Faithful pure-Rust port of `src/mkv_wrap.cpp` and `src/subtitle_format_mkv.h`.

use std::fs;
use std::io::{BufReader, Cursor, Read, Seek, SeekFrom};
use std::path::Path;

use aegisub_ass::{AssFile, AssParser};
use aegisub_core::time::Time;
use aegisub_core::vfr::Framerate;
use flate2::read::ZlibDecoder;
use serde::{Deserialize, Serialize};

use crate::common::SubtitleFormat;
use crate::srt::SrtTagParser;
use crate::{Error, Result};

/// Maximum allowed decompressed byte length of a single subtitle frame (16 MiB).
pub const MAX_DECOMPRESSED_SUBTITLE_FRAME_BYTES: usize = 16 * 1024 * 1024;

/// Maximum allowed total subtitle payload bytes across an entire track (64 MiB).
pub const MAX_TOTAL_SUBTITLE_BYTES: usize = 64 * 1024 * 1024;

// EBML / Matroska Element IDs
const ID_EBML: u32 = 0x1A45_DFA3;
const ID_SEGMENT: u32 = 0x1853_8067;
const ID_INFO: u32 = 0x1549_A966;
const ID_TIMECODE_SCALE: u32 = 0x2AD7_B1;
const ID_TRACKS: u32 = 0x1654_AE6B;
const ID_TRACK_ENTRY: u32 = 0xAE;
const ID_TRACK_NUMBER: u32 = 0xD7;
const ID_TRACK_TYPE: u32 = 0x83;
const ID_DEFAULT_DURATION: u32 = 0x23E3_83;
const ID_TRACK_TIMECODE_SCALE: u32 = 0x2331_4F;
const ID_NAME: u32 = 0x536E;
const ID_LANGUAGE: u32 = 0x22B5_9C;
const ID_LANGUAGE_IETF: u32 = 0x22B5_9D;
const ID_CODEC_ID: u32 = 0x86;
const ID_CODEC_PRIVATE: u32 = 0x63A2;
const ID_CONTENT_ENCODINGS: u32 = 0x6D80;
const ID_CONTENT_ENCODING: u32 = 0x6240;
const ID_CONTENT_ENCODING_ORDER: u32 = 0x5031;
const ID_CONTENT_ENCODING_TYPE: u32 = 0x5033;
const ID_CONTENT_COMPRESSION: u32 = 0x5034;
const ID_CONTENT_COMP_ALGO: u32 = 0x4254;
const ID_CONTENT_COMP_SETTINGS: u32 = 0x4255;
const ID_CLUSTER: u32 = 0x1F43_B675;
const ID_CLUSTER_TIMECODE: u32 = 0xE7;
const ID_SIMPLE_BLOCK: u32 = 0xA3;
const ID_BLOCK_GROUP: u32 = 0xA0;
const ID_BLOCK: u32 = 0xA1;
const ID_BLOCK_DURATION: u32 = 0x9B;

const TRACK_TYPE_SUBTITLE: u64 = 0x11;

/// Metadata describing a recognized text subtitle track in a Matroska container.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MkvSubtitleTrack {
    pub track_number: u64,
    pub codec_id: String,
    pub language: String,
    pub name: String,
}

impl MkvSubtitleTrack {
    /// Human-readable track label matching upstream `MatroskaSubtitleTrack::DisplayName()`:
    /// `"<track_number> (<codec>[, <lang>])[: <name>]"`.
    pub fn display_name(&self) -> String {
        let codec = match self.codec_id.as_str() {
            "S_TEXT/ASS" => "ASS",
            "S_TEXT/SSA" => "SSA",
            "S_TEXT/UTF8" => "SRT",
            other => other,
        };
        let mut label = format!("{} ({}", self.track_number, codec);
        if !self.language.is_empty() {
            label.push_str(", ");
            label.push_str(&self.language);
        }
        label.push(')');
        if !self.name.is_empty() {
            label.push_str(": ");
            label.push_str(&self.name);
        }
        label
    }
}

fn is_supported_subtitle_codec(codec_id: &str) -> bool {
    matches!(codec_id, "S_TEXT/ASS" | "S_TEXT/SSA" | "S_TEXT/UTF8")
}

#[derive(Debug, Clone)]
struct ContentCompression {
    order: u64,
    algo: u64,
    settings: Vec<u8>,
}

#[derive(Debug, Clone)]
struct ParsedTrack {
    info: MkvSubtitleTrack,
    track_type: u64,
    codec_private: Vec<u8>,
    default_duration: Option<u64>,
    timecode_scale: f64,
    compressions: Vec<ContentCompression>,
}

impl Default for ParsedTrack {
    fn default() -> Self {
        Self {
            info: MkvSubtitleTrack {
                track_number: 0,
                codec_id: String::new(),
                language: String::new(),
                name: String::new(),
            },
            track_type: 0,
            codec_private: Vec::new(),
            default_duration: None,
            timecode_scale: 1.0,
            compressions: Vec::new(),
        }
    }
}

// ============================================================================
// EBML Low-Level Reader Primitives
// ============================================================================

fn read_element_id(data: &[u8], pos: &mut usize) -> Result<u32> {
    if *pos >= data.len() {
        return Err(Error::Matroska("Unexpected EOF reading EBML element ID".into()));
    }
    let first = data[*pos];
    if first == 0 {
        return Err(Error::Matroska("Invalid EBML element ID (leading zero byte)".into()));
    }
    let len = (first.leading_zeros() as usize) + 1;
    if len > 4 || *pos + len > data.len() {
        return Err(Error::Matroska("Invalid or truncated EBML element ID".into()));
    }
    let mut id = 0u32;
    for i in 0..len {
        id = (id << 8) | (data[*pos + i] as u32);
    }
    *pos += len;
    Ok(id)
}

/// Read an EBML VINT data size. Returns `Ok(None)` for unknown/indefinite size (all value bits 1).
fn read_vint_size(data: &[u8], pos: &mut usize) -> Result<Option<u64>> {
    if *pos >= data.len() {
        return Err(Error::Matroska("Unexpected EOF reading EBML VINT size".into()));
    }
    let first = data[*pos];
    if first == 0 {
        return Err(Error::Matroska("Invalid EBML VINT size (leading zero byte)".into()));
    }
    let len = (first.leading_zeros() as usize) + 1;
    if len > 8 || *pos + len > data.len() {
        return Err(Error::Matroska("Invalid or truncated EBML VINT size".into()));
    }
    let mut val = if len == 8 {
        0u64
    } else {
        (first & ((1u8 << (8 - len)) - 1)) as u64
    };
    for i in 1..len {
        val = (val << 8) | (data[*pos + i] as u64);
    }
    *pos += len;

    let all_ones = (1u64 << (7 * len)) - 1;
    if val == all_ones {
        Ok(None)
    } else {
        Ok(Some(val))
    }
}

/// Read an unsigned EBML VINT (e.g. TrackNumber or EBML lacing initial size).
fn read_vint_uint(data: &[u8], pos: &mut usize) -> Result<(u64, usize)> {
    if *pos >= data.len() {
        return Err(Error::Matroska("Unexpected EOF reading EBML VINT".into()));
    }
    let first = data[*pos];
    if first == 0 {
        return Err(Error::Matroska("Invalid EBML VINT".into()));
    }
    let len = (first.leading_zeros() as usize) + 1;
    if len > 8 || *pos + len > data.len() {
        return Err(Error::Matroska("Truncated EBML VINT".into()));
    }
    let mut val = if len == 8 {
        0u64
    } else {
        (first & ((1u8 << (8 - len)) - 1)) as u64
    };
    for i in 1..len {
        val = (val << 8) | (data[*pos + i] as u64);
    }
    *pos += len;
    Ok((val, len))
}

fn read_element_header(data: &[u8], pos: &mut usize, parent_end: usize) -> Result<(u32, usize, usize)> {
    let id = read_element_id(data, pos)?;
    let size_opt = read_vint_size(data, pos)?;
    let start = *pos;
    let end = match size_opt {
        Some(sz) => {
            let sz_usize = usize::try_from(sz)
                .map_err(|_| Error::Matroska("EBML element size overflows usize".into()))?;
            start
                .checked_add(sz_usize)
                .ok_or_else(|| Error::Matroska("EBML element end overflows".into()))?
                .min(parent_end)
        }
        None => parent_end,
    };
    Ok((id, start, end))
}

fn read_uint_payload(bytes: &[u8]) -> Result<u64> {
    if bytes.len() > 8 {
        return Err(Error::Matroska("EBML uint element exceeds 8 bytes".into()));
    }
    let mut val = 0u64;
    for &b in bytes {
        val = (val << 8) | (b as u64);
    }
    Ok(val)
}

fn read_float_payload(bytes: &[u8]) -> Result<f64> {
    match bytes.len() {
        0 => Ok(0.0),
        4 => Ok(f32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as f64),
        8 => Ok(f64::from_be_bytes([
            bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
        ])),
        _ => Err(Error::Matroska(format!(
            "Invalid EBML float size: {}",
            bytes.len()
        ))),
    }
}

fn read_str_payload(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).into_owned()
}

// ============================================================================
// Track & Segment Parsing
// ============================================================================

fn parse_content_compression(data: &[u8], start: usize, end: usize) -> Result<(u64, Vec<u8>)> {
    let mut pos = start;
    let mut algo: u64 = 0; // Matroska default: 0 = zlib
    let mut settings = Vec::new();
    while pos < end {
        let (id, s, e) = read_element_header(data, &mut pos, end)?;
        match id {
            ID_CONTENT_COMP_ALGO => algo = read_uint_payload(&data[s..e])?,
            ID_CONTENT_COMP_SETTINGS => settings = data[s..e].to_vec(),
            _ => {}
        }
        pos = e;
    }
    Ok((algo, settings))
}

fn parse_content_encoding(data: &[u8], start: usize, end: usize) -> Result<Option<ContentCompression>> {
    let mut pos = start;
    let mut order: u64 = 0;
    let mut enc_type: u64 = 0; // 0 = compression, 1 = encryption
    let mut comp: Option<(u64, Vec<u8>)> = None;

    while pos < end {
        let (id, s, e) = read_element_header(data, &mut pos, end)?;
        match id {
            ID_CONTENT_ENCODING_ORDER => order = read_uint_payload(&data[s..e])?,
            ID_CONTENT_ENCODING_TYPE => enc_type = read_uint_payload(&data[s..e])?,
            ID_CONTENT_COMPRESSION => comp = Some(parse_content_compression(data, s, e)?),
            _ => {}
        }
        pos = e;
    }

    if enc_type != 0 {
        return Err(Error::Matroska(
            "Encrypted Matroska subtitle tracks are not supported".into(),
        ));
    }

    Ok(comp.map(|(algo, settings)| ContentCompression {
        order,
        algo,
        settings,
    }))
}

fn parse_content_encodings(data: &[u8], start: usize, end: usize) -> Result<Vec<ContentCompression>> {
    let mut pos = start;
    let mut comps = Vec::new();
    while pos < end {
        let (id, s, e) = read_element_header(data, &mut pos, end)?;
        if id == ID_CONTENT_ENCODING {
            if let Some(c) = parse_content_encoding(data, s, e)? {
                comps.push(c);
            }
        }
        pos = e;
    }
    comps.sort_by_key(|c| c.order);
    Ok(comps)
}

fn parse_track_entry(data: &[u8], start: usize, end: usize) -> Result<ParsedTrack> {
    let mut track = ParsedTrack::default();
    let mut lang_ietf = String::new();
    let mut pos = start;

    while pos < end {
        let (id, s, e) = read_element_header(data, &mut pos, end)?;
        match id {
            ID_TRACK_NUMBER => track.info.track_number = read_uint_payload(&data[s..e])?,
            ID_TRACK_TYPE => track.track_type = read_uint_payload(&data[s..e])?,
            ID_CODEC_ID => track.info.codec_id = read_str_payload(&data[s..e]),
            ID_CODEC_PRIVATE => track.codec_private = data[s..e].to_vec(),
            ID_LANGUAGE => track.info.language = read_str_payload(&data[s..e]),
            ID_LANGUAGE_IETF => lang_ietf = read_str_payload(&data[s..e]),
            ID_NAME => track.info.name = read_str_payload(&data[s..e]),
            ID_DEFAULT_DURATION => track.default_duration = Some(read_uint_payload(&data[s..e])?),
            ID_TRACK_TIMECODE_SCALE => {
                let sc = read_float_payload(&data[s..e])?;
                if sc > 0.0 && sc.is_finite() {
                    track.timecode_scale = sc;
                }
            }
            ID_CONTENT_ENCODINGS => {
                track.compressions = parse_content_encodings(data, s, e)?;
            }
            _ => {}
        }
        pos = e;
    }

    if !lang_ietf.is_empty() {
        track.info.language = lang_ietf;
    }

    Ok(track)
}

fn parse_tracks(data: &[u8], start: usize, end: usize) -> Result<Vec<ParsedTrack>> {
    let mut tracks = Vec::new();
    let mut pos = start;
    while pos < end {
        let (id, s, e) = read_element_header(data, &mut pos, end)?;
        if id == ID_TRACK_ENTRY {
            tracks.push(parse_track_entry(data, s, e)?);
        }
        pos = e;
    }
    Ok(tracks)
}

fn parse_info_timecode_scale(data: &[u8], start: usize, end: usize) -> Result<u64> {
    let mut pos = start;
    let mut scale: u64 = 1_000_000;
    while pos < end {
        let (id, s, e) = read_element_header(data, &mut pos, end)?;
        if id == ID_TIMECODE_SCALE {
            let v = read_uint_payload(&data[s..e])?;
            if v > 0 {
                scale = v;
            }
        }
        pos = e;
    }
    Ok(scale)
}

fn find_segment_bounds(data: &[u8]) -> Result<(usize, usize)> {
    let mut pos = 0usize;
    let mut saw_ebml = false;
    while pos < data.len() {
        let (id, s, e) = read_element_header(data, &mut pos, data.len())?;
        if id == ID_EBML {
            saw_ebml = true;
        } else if id == ID_SEGMENT {
            if !saw_ebml {
                return Err(Error::Matroska("Missing EBML header before Segment".into()));
            }
            return Ok((s, e));
        }
        pos = e;
    }
    Err(Error::Matroska("Not a valid Matroska file (missing Segment)".into()))
}

// ============================================================================
// Block Parsing & Decompression
// ============================================================================

struct DecodedBlock<'a> {
    track_number: u64,
    rel_timecode: i16,
    frames: Vec<&'a [u8]>,
}

fn parse_block(block: &[u8]) -> Result<DecodedBlock<'_>> {
    let mut pos = 0usize;
    let (track_number, _) = read_vint_uint(block, &mut pos)?;
    if pos + 3 > block.len() {
        return Err(Error::Matroska("Truncated Matroska Block header".into()));
    }
    let rel_timecode = i16::from_be_bytes([block[pos], block[pos + 1]]);
    let flags = block[pos + 2];
    pos += 3;

    let lacing = (flags >> 1) & 0x03;
    let mut frames = Vec::new();

    match lacing {
        0 => {
            // No lacing
            frames.push(&block[pos..]);
        }
        1 => {
            // Xiph lacing
            if pos >= block.len() {
                return Err(Error::Matroska("Truncated Xiph lace count".into()));
            }
            let num_frames = (block[pos] as usize) + 1;
            pos += 1;
            let mut sizes = Vec::with_capacity(num_frames);
            for _ in 0..num_frames - 1 {
                let mut sz = 0usize;
                loop {
                    if pos >= block.len() {
                        return Err(Error::Matroska("Truncated Xiph lace size".into()));
                    }
                    let b = block[pos] as usize;
                    pos += 1;
                    sz = sz
                        .checked_add(b)
                        .ok_or_else(|| Error::Matroska("Xiph lace size overflow".into()))?;
                    if b < 255 {
                        break;
                    }
                }
                sizes.push(sz);
            }
            for sz in sizes {
                if pos + sz > block.len() {
                    return Err(Error::Matroska("Truncated Xiph laced frame".into()));
                }
                frames.push(&block[pos..pos + sz]);
                pos += sz;
            }
            frames.push(&block[pos..]);
        }
        2 => {
            // Fixed-size lacing
            if pos >= block.len() {
                return Err(Error::Matroska("Truncated fixed lace count".into()));
            }
            let num_frames = (block[pos] as usize) + 1;
            pos += 1;
            let remaining = block.len() - pos;
            if remaining % num_frames != 0 {
                return Err(Error::Matroska("Invalid fixed-size lacing length".into()));
            }
            let frame_sz = remaining / num_frames;
            for _ in 0..num_frames {
                frames.push(&block[pos..pos + frame_sz]);
                pos += frame_sz;
            }
        }
        3 => {
            // EBML lacing
            if pos >= block.len() {
                return Err(Error::Matroska("Truncated EBML lace count".into()));
            }
            let num_frames = (block[pos] as usize) + 1;
            pos += 1;
            let mut sizes = Vec::with_capacity(num_frames);
            let (first_sz, _) = read_vint_uint(block, &mut pos)?;
            let mut prev_sz = first_sz as i64;
            sizes.push(first_sz as usize);
            for _ in 1..num_frames - 1 {
                let (raw, len) = read_vint_uint(block, &mut pos)?;
                let bias = (1i64 << (7 * len - 1)) - 1;
                let delta = (raw as i64) - bias;
                prev_sz += delta;
                if prev_sz < 0 {
                    return Err(Error::Matroska("Negative EBML lace frame size".into()));
                }
                sizes.push(prev_sz as usize);
            }
            for sz in sizes {
                if pos + sz > block.len() {
                    return Err(Error::Matroska("Truncated EBML laced frame".into()));
                }
                frames.push(&block[pos..pos + sz]);
                pos += sz;
            }
            frames.push(&block[pos..]);
        }
        _ => unreachable!(),
    }

    Ok(DecodedBlock {
        track_number,
        rel_timecode,
        frames,
    })
}

fn decompress_frame(raw: &[u8], compressions: &[ContentCompression]) -> Result<Vec<u8>> {
    if compressions.is_empty() {
        if raw.len() > MAX_DECOMPRESSED_SUBTITLE_FRAME_BYTES {
            return Err(Error::Matroska(format!(
                "Decompressed subtitle frame exceeds the {} MiB limit",
                MAX_DECOMPRESSED_SUBTITLE_FRAME_BYTES / 1024 / 1024
            )));
        }
        return Ok(raw.to_vec());
    }

    let mut current = raw.to_vec();
    for comp in compressions.iter().rev() {
        match comp.algo {
            0 => {
                // zlib decompression with strict bounded read to prevent zip-bombs
                let decoder = ZlibDecoder::new(current.as_slice());
                let mut limited =
                    decoder.take((MAX_DECOMPRESSED_SUBTITLE_FRAME_BYTES + 1) as u64);
                let mut out = Vec::new();
                limited
                    .read_to_end(&mut out)
                    .map_err(|e| Error::Matroska(format!("Failed to decompress subtitles: {e}")))?;
                if out.len() > MAX_DECOMPRESSED_SUBTITLE_FRAME_BYTES {
                    return Err(Error::Matroska(format!(
                        "Decompressed subtitle frame exceeds the {} MiB limit",
                        MAX_DECOMPRESSED_SUBTITLE_FRAME_BYTES / 1024 / 1024
                    )));
                }
                current = out;
            }
            3 => {
                // Header stripping
                let total_len = comp.settings.len().saturating_add(current.len());
                if total_len > MAX_DECOMPRESSED_SUBTITLE_FRAME_BYTES {
                    return Err(Error::Matroska(format!(
                        "Decompressed subtitle frame exceeds the {} MiB limit",
                        MAX_DECOMPRESSED_SUBTITLE_FRAME_BYTES / 1024 / 1024
                    )));
                }
                let mut out = Vec::with_capacity(total_len);
                out.extend_from_slice(&comp.settings);
                out.extend_from_slice(&current);
                current = out;
            }
            other => {
                return Err(Error::Matroska(format!(
                    "Unsupported Matroska ContentCompAlgo: {other}"
                )));
            }
        }
    }

    Ok(current)
}

// ============================================================================
// Public Matroska API
// ============================================================================

/// List all recognized text subtitle tracks (`S_TEXT/ASS`, `S_TEXT/SSA`, `S_TEXT/UTF8`)
/// from an in-memory Matroska byte slice.
pub fn list_mkv_subtitle_tracks_from_bytes(data: &[u8]) -> Result<Vec<MkvSubtitleTrack>> {
    let (seg_start, seg_end) = find_segment_bounds(data)?;
    let mut pos = seg_start;
    let mut result = Vec::new();

    while pos < seg_end {
        let (id, s, e) = read_element_header(data, &mut pos, seg_end)?;
        if id == ID_TRACKS {
            for track in parse_tracks(data, s, e)? {
                if track.track_type == TRACK_TYPE_SUBTITLE
                    && is_supported_subtitle_codec(&track.info.codec_id)
                {
                    result.push(track.info);
                }
            }
            break;
        }
        pos = e;
    }

    Ok(result)
}

/// List all recognized text subtitle tracks from a Matroska file on disk.
pub fn list_mkv_subtitle_tracks(path: &Path) -> Result<Vec<MkvSubtitleTrack>> {
    let mut file = MkvReader::new(fs::File::open(path)?)?;
    Ok(file.scan_track_headers(true)?.tracks.into_iter()
        .filter(|track| track.track_type == TRACK_TYPE_SUBTITLE && is_supported_subtitle_codec(&track.info.codec_id))
        .map(|track| track.info)
        .collect())
}

struct MkvIndex {
    tracks: Vec<ParsedTrack>,
    timecode_scale: u64,
    clusters: Vec<(u64, u64)>,
}

/// Seek to EBML elements without loading video, audio or attachments into memory.
/// Nearby reads use the same small buffer, including the lookahead for block IDs.
struct MkvReader<R: Read + Seek> {
    file: BufReader<R>,
    pos: u64,
    end: u64,
}

impl<R: Read + Seek> MkvReader<R> {
    fn new(mut source: R) -> Result<Self> {
        let end = source.seek(SeekFrom::End(0))?;
        source.seek(SeekFrom::Start(0))?;
        Ok(Self { file: BufReader::new(source), pos: 0, end })
    }

    fn read_at(&mut self, pos: u64, dst: &mut [u8]) -> Result<()> {
        let delta = i64::try_from(pos as i128 - self.pos as i128)
            .map_err(|_| Error::Matroska("EBML seek offset out of range".into()))?;
        self.file.seek_relative(delta)?;
        self.file.read_exact(dst)?;
        self.pos = pos + dst.len() as u64;
        Ok(())
    }

    fn header(&mut self, pos: u64, end: u64) -> Result<(u32, u64, u64)> {
        // Four identifier bytes plus at most eight bytes for the length.
        let mut bytes = [0; 12];
        let len = (end - pos).min(12) as usize;
        self.read_at(pos, &mut bytes[..len])?;
        let mut offset = 0;
        let id = read_element_id(&bytes[..len], &mut offset)?;
        let size = read_vint_size(&bytes[..len], &mut offset)?;
        let start = pos + offset as u64;
        let next = start.checked_add(size.unwrap_or(end - start)).filter(|&v| v <= end)
            .ok_or_else(|| Error::Matroska("Truncated EBML element".into()))?;
        Ok((id, start, next))
    }

    fn payload(&mut self, start: u64, end: u64) -> Result<Vec<u8>> {
        if end - start > MAX_TOTAL_SUBTITLE_BYTES as u64 {
            return Err(Error::Matroska("EBML metadata or subtitle block exceeds 64 MiB".into()));
        }
        let mut bytes = vec![0; (end - start) as usize];
        self.read_at(start, &mut bytes)?;
        Ok(bytes)
    }

    fn uint(&mut self, start: u64, end: u64) -> Result<u64> {
        if end - start > 8 {
            return Err(Error::Matroska("Invalid EBML integer size".into()));
        }
        let mut buf = [0; 8];
        let bytes = &mut buf[..(end - start) as usize];
        self.read_at(start, bytes)?;
        read_uint_payload(bytes)
    }

    fn scan_track_headers(&mut self, list_only: bool) -> Result<MkvIndex> {
        let mut index = MkvIndex {
            tracks: Vec::new(),
            timecode_scale: 1_000_000,
            clusters: Vec::new(),
        };
        let mut end = self.end;
        let mut pos = 0;
        let mut ebml = false;
        let mut segment = false;
        while pos < end {
            let (id, start, next) = self.header(pos, end)?;
            match id {
                ID_EBML if !segment => ebml = true,
                ID_SEGMENT if ebml && !segment => {
                    segment = true;
                    end = next;
                    pos = start;
                    continue;
                }
                ID_TRACKS if segment => {
                    let data = self.payload(start, next)?;
                    index.tracks = parse_tracks(&data, 0, data.len())?;
                    if list_only {
                        return Ok(index);
                    }
                }
                ID_INFO if segment && !list_only => {
                    let data = self.payload(start, next)?;
                    index.timecode_scale = parse_info_timecode_scale(&data, 0, data.len())?;
                }
                ID_CLUSTER if segment && !list_only => index.clusters.push((start, next)),
                _ => {}
            }
            pos = next;
        }
        if segment { Ok(index) } else { Err(Error::Matroska("Missing EBML or Segment header".into())) }
    }

    fn visit_cluster(
        &mut self,
        mut pos: u64,
        end: u64,
        selected: u64,
        process: &mut impl FnMut(&[u8], u64, Option<u64>) -> Result<()>,
    ) -> Result<()> {
        let mut timestamp = 0;
        while pos < end {
            let (id, start, next) = self.header(pos, end)?;
            let mut block = None;
            let mut duration = None;
            match id {
                ID_CLUSTER_TIMECODE => timestamp = self.uint(start, next)?,
                ID_SIMPLE_BLOCK => block = Some((start, next)),
                ID_BLOCK_GROUP => {
                    let mut child = start;
                    while child < next {
                        let (kind, begin, stop) = self.header(child, next)?;
                        match kind {
                            ID_BLOCK => block = Some((begin, stop)),
                            ID_BLOCK_DURATION => duration = Some(self.uint(begin, stop)?),
                            _ => {}
                        }
                        child = stop;
                    }
                }
                // Unknown-sized clusters may terminate at another cluster header.
                ID_CLUSTER => {
                    timestamp = 0;
                    pos = start;
                    continue;
                }
                _ => {}
            }
            if let Some((begin, stop)) = block {
                let mut buf = [0; 8];
                let prefix = &mut buf[..(stop - begin).min(8) as usize];
                self.read_at(begin, prefix)?;
                if read_vint_uint(prefix, &mut 0)?.0 == selected {
                    let bytes = self.payload(begin, stop)?;
                    process(&bytes, timestamp, duration)?;
                }
            }
            pos = next;
        }
        Ok(())
    }
}

/// Extract an exact TrackNumber, or the first recognized subtitle track if none was requested.
pub fn read_mkv_subtitles_from_bytes(
    data: &[u8],
    preferred_track: Option<u64>,
) -> Result<AssFile> {
    extract_track(Cursor::new(data), preferred_track)
}

fn extract_track(source: impl Read + Seek, preferred_track: Option<u64>) -> Result<AssFile> {
    let mut reader = MkvReader::new(source)?;
    let MkvIndex { tracks: all_tracks, timecode_scale, clusters } = reader.scan_track_headers(false)?;

    let sub_tracks: Vec<ParsedTrack> = all_tracks
        .into_iter()
        .filter(|t| {
            t.track_type == TRACK_TYPE_SUBTITLE && is_supported_subtitle_codec(&t.info.codec_id)
        })
        .collect();

    if sub_tracks.is_empty() {
        return Err(Error::Matroska(
            "File has no recognised subtitle tracks.".into(),
        ));
    }

    let selected = if let Some(pref) = preferred_track {
        sub_tracks
            .iter()
            .find(|t| t.info.track_number == pref)
            .ok_or_else(|| Error::Matroska(format!("Subtitle track {pref} is unavailable")))?
    } else {
        &sub_tracks[0]
    };

    let is_srt = selected.info.codec_id == "S_TEXT/UTF8";
    let is_ssa = selected.info.codec_id == "S_TEXT/SSA";

    let mut target = AssFile::new();
    let mut parser = AssParser::new(if is_ssa { 0 } else { 1 });

    if !is_srt {
        let priv_str = String::from_utf8_lossy(&selected.codec_private);
        let priv_str = priv_str.strip_prefix('\u{FEFF}').unwrap_or(&priv_str);
        for line in priv_str.lines() {
            let clean = line.trim_end_matches('\r');
            if !clean.is_empty() {
                parser.add_line(&mut target, clean)?;
            }
        }
    } else {
        target.load_default(false);
    }

    parser.add_line(&mut target, "[Events]")?;

    let srt_parser = SrtTagParser::new();
    let mut sub_list: Vec<(i32, String)> = Vec::new();
    let mut total_subtitle_bytes: usize = 0;

    let mut process_block =
        |block_bytes: &[u8], cluster_tc: u64, block_duration: Option<u64>| -> Result<()> {
            let decoded = parse_block(block_bytes)?;
            if decoded.track_number != selected.info.track_number {
                return Ok(());
            }

            let raw_start_ns = (cluster_tc as i128 + decoded.rel_timecode as i128)
                .saturating_mul(timecode_scale as i128);
            let start_ns = if (selected.timecode_scale - 1.0).abs() > f64::EPSILON {
                (raw_start_ns as f64 * selected.timecode_scale).round() as i128
            } else {
                raw_start_ns
            };

            let end_ns = if let Some(dur) = block_duration {
                let dur_ns = (dur as i128).saturating_mul(timecode_scale as i128);
                let scaled_dur = if (selected.timecode_scale - 1.0).abs() > f64::EPSILON {
                    (dur_ns as f64 * selected.timecode_scale).round() as i128
                } else {
                    dur_ns
                };
                start_ns.saturating_add(scaled_dur)
            } else if let Some(def_dur) = selected.default_duration {
                start_ns.saturating_add(def_dur as i128)
            } else {
                start_ns
            };

            let sub_start = Time::new((start_ns / 1_000_000).clamp(0, i32::MAX as i128) as i32);
            let sub_end = Time::new((end_ns / 1_000_000).clamp(0, i32::MAX as i128) as i32);

            for frame in decoded.frames {
                if frame.is_empty() {
                    continue;
                }
                let payload = decompress_frame(frame, &selected.compressions)?;

                if payload.len() > MAX_TOTAL_SUBTITLE_BYTES - total_subtitle_bytes {
                    return Err(Error::Matroska(format!(
                        "Matroska subtitle data exceeds the {} MiB limit",
                        MAX_TOTAL_SUBTITLE_BYTES / 1024 / 1024
                    )));
                }
                total_subtitle_bytes += payload.len();

                let text = String::from_utf8_lossy(&payload);
                if !is_srt {
                    let Some(first) = text.find(',') else {
                        continue;
                    };
                    let Some(rel_second) = text[first + 1..].find(',') else {
                        continue;
                    };
                    let second = first + 1 + rel_second;

                    let read_order: i32 = text[..first].trim().parse().unwrap_or(0);
                    let layer_str = text[first + 1..second].trim();
                    let layer: i32 = if layer_str.len() >= 7
                        && layer_str.as_bytes()[..7].eq_ignore_ascii_case(b"marked=")
                    {
                        0
                    } else {
                        layer_str.parse().unwrap_or(0)
                    };

                    let line = format!(
                        "Dialogue: {},{},{},{}",
                        layer,
                        sub_start.ass_formatted(false),
                        sub_end.ass_formatted(false),
                        &text[second + 1..]
                    );
                    sub_list.push((read_order, line));
                } else {
                    let converted = srt_parser
                        .to_ass(&text)
                        .replace("\r\n", "\\N")
                        .replace('\r', "\\N")
                        .replace('\n', "\\N");
                    let line = format!(
                        "Dialogue: 0,{},{},Default,,0,0,0,,{}",
                        sub_start.ass_formatted(false),
                        sub_end.ass_formatted(false),
                        converted
                    );
                    let order = sub_list.len() as i32;
                    sub_list.push((order, line));
                }
            }

            Ok(())
        };

    for (start, end) in clusters {
        reader.visit_cluster(start, end, selected.info.track_number, &mut process_block)?;
    }

    sub_list.sort_by_key(|(order, _)| *order);
    for (_, line) in sub_list {
        parser.add_line(&mut target, &line)?;
    }
    parser.finish(&mut target);
    target.reindex_rows();

    Ok(target)
}

/// Extract subtitles from a Matroska file on disk into an [`AssFile`].
pub fn read_mkv_subtitles(path: &Path, preferred_track: Option<u64>) -> Result<AssFile> {
    extract_track(fs::File::open(path)?, preferred_track)
}

/// Matroska (`.mkv`, `.mka`, `.mks`) read-only subtitle format handler.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct MkvSubtitleFormat;

impl SubtitleFormat for MkvSubtitleFormat {
    fn name(&self) -> &'static str {
        "Matroska"
    }

    fn read_wildcards(&self) -> &'static [&'static str] {
        &["mkv", "mka", "mks"]
    }

    fn read_file(
        &self,
        target: &mut AssFile,
        path: &Path,
        _fps: &Framerate,
        _encoding: Option<&str>,
    ) -> Result<()> {
        *target = read_mkv_subtitles(path, None)?;
        Ok(())
    }
}

#[cfg(test)]
mod stream_tests {
    use super::*;

    /// A SimpleBlock containing unrelated video followed by one UTF-8 block.
    /// The medium refuses a sequential read through the video payload.
    struct SelectiveSource(Cursor<Vec<u8>>);

    impl Read for SelectiveSource {
        fn read(&mut self, dst: &mut [u8]) -> std::io::Result<usize> {
            assert!(self.0.position() < 8192 || self.0.position() >= 1_048_580);
            self.0.read(dst)
        }
    }

    impl Seek for SelectiveSource {
        fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
            self.0.seek(pos)
        }
    }

    #[test]
    fn extraction_seeks_past_unselected_video_packets() {
        let mut bytes = vec![0xa3, 0x30, 0, 0, 0x81, 0, 0, 0];
        bytes.resize(1_048_580, 0);
        bytes.extend_from_slice(&[0xa3, 0x86, 0x82, 0, 0, 0, b'o', b'k']);
        let end = bytes.len() as u64;
        let mut reader = MkvReader::new(SelectiveSource(Cursor::new(bytes))).unwrap();
        let mut calls = 0;
        reader.visit_cluster(0, end, 2, &mut |packet, _, _| {
            calls += 1;
            assert_eq!(&packet[4..], b"ok");
            Ok(())
        }).unwrap();
        assert_eq!(calls, 1);
    }
}
