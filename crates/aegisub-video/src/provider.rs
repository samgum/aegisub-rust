//! Video providers: `VideoProvider` trait, Dummy, YUV4MPEG2, FFmpeg subprocess (HDR10/HLG/SDR),
//! external decoder hook (Android MediaCodec / custom), and byte-budget LRU `VideoProviderCache`.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::Arc;

use aegisub_core::{
    hsl_to_rgb, rgb_to_hsl, Color, Framerate, HeaderColorspace, YCbCrConverter, YCbCrMatrix,
    YCbCrRange,
};
use lru::LruCache;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
#[cfg(not(target_os = "android"))]
use tracing::warn;

use crate::frame::{ColorSpaceInfo, VideoFrame};
use crate::hdr_tonemap::{
    dolby_vision_action, hdr_preview_dimensions, is_hdr_source, is_supported_input_matrix,
    DolbyVisionAction, PRIMARIES_BT2020, TRANSFER_HLG, TRANSFER_PQ,
};
#[cfg(not(target_os = "android"))]
use crate::hdr_tonemap::HdrTonemap;
use crate::{Result, VideoError};

/// Maximum frame buffer size (256 MiB) allowed by Dummy and YUV4MPEG providers.
pub const MAX_FRAME_BYTES: usize = 256 * 1024 * 1024;

/// Maximum header length in bytes for YUV4MPEG2 stream/frame headers.
pub const YUV4MPEG_HEADER_MAXLEN: usize = 128;

/// Unified cross-platform video provider interface.
pub trait VideoProvider: Send + Sync {
    /// Decode and return frame `n` (clamped to `[0, frame_count - 1]`).
    fn get_frame(&self, n: i32) -> Result<VideoFrame>;

    /// Override the YCbCr color matrix/range used for conversion (providers may ignore if inapplicable).
    fn set_color_space(&self, cs: HeaderColorspace) -> Result<()>;

    /// Total number of frames in the video.
    fn frame_count(&self) -> i32;

    /// Decoded video width in pixels.
    fn width(&self) -> u32;

    /// Decoded video height in pixels.
    fn height(&self) -> u32;

    /// Display aspect ratio (`0.0` indicates square pixels / unspecified DAR).
    fn dar(&self) -> f64;

    /// Constant or variable framerate mapping.
    fn fps(&self) -> Framerate;

    /// Sorted list of keyframe indices.
    fn keyframes(&self) -> Vec<i32>;

    /// Color space currently used for decoding.
    fn color_space(&self) -> HeaderColorspace;

    /// Native color space reported by the container/bitstream.
    fn real_color_space(&self) -> HeaderColorspace {
        self.color_space()
    }

    /// Returns `true` if the source file contains an audio stream.
    fn has_audio(&self) -> bool {
        false
    }

    /// Human-readable decoder identifier (e.g. `"Dummy Video"`, `"YUV4MPEG"`, `"FFmpeg"`).
    fn decoder_name(&self) -> &str;

    /// Whether opening this video should update script video properties.
    fn should_set_video_properties(&self) -> bool {
        true
    }

    /// Returns `true` if the source is HDR10 / HLG / WCG / Dolby Vision.
    fn is_hdr(&self) -> bool {
        false
    }

    /// Whether wrapping this provider in [`VideoProviderCache`] is recommended.
    fn wants_caching(&self) -> bool {
        false
    }

    /// Non-fatal warnings generated while opening or decoding the video.
    fn warnings(&self) -> Vec<String> {
        Vec::new()
    }

    /// Detailed HDR/color metadata when available.
    fn color_space_info(&self) -> ColorSpaceInfo {
        ColorSpaceInfo::default()
    }
}

// ============================================================================
// DummyVideoProvider
// ============================================================================

/// Constant-frame synthetic video provider supporting solid colors and 8x8 checkerboards.
///
/// Exact port of upstream `src/video_provider_dummy.cpp`.
#[derive(Debug, Clone)]
pub struct DummyVideoProvider {
    frame_count: i32,
    fps: Framerate,
    width: u32,
    height: u32,
    data: Vec<u8>,
}

impl DummyVideoProvider {
    /// Construct a new dummy video provider with explicit parameters.
    pub fn new(
        fps: Framerate,
        frames: i32,
        width: u32,
        height: u32,
        color: Color,
        pattern: bool,
    ) -> Result<Self> {
        if frames <= 0 {
            return Err(VideoError::OpenError(
                "Dummy video frame count must be positive".into(),
            ));
        }
        let byte_size = checked_bgra_frame_size(width, height, "Dummy video")?;
        let mut data = vec![0u8; byte_size];

        let primary = [color.b, color.g, color.r, 255u8];
        let secondary = if pattern {
            let (h, s, mut l) = rgb_to_hsl(color.r, color.g, color.b);
            l = l.wrapping_add(24);
            if l < 24 {
                l = l.wrapping_sub(48);
            }
            let (r2, g2, b2) = hsl_to_rgb(h as i32, s as i32, l as i32);
            [b2, g2, r2, 255u8]
        } else {
            primary
        };

        let w = width as usize;
        let h = height as usize;
        if pattern {
            for y in 0..h {
                let row_parity = (y / 8) & 1;
                let row_offset = y * w * 4;
                for x in 0..w {
                    let col_parity = (x / 8) & 1;
                    let px = if row_parity != col_parity {
                        secondary
                    } else {
                        primary
                    };
                    let idx = row_offset + x * 4;
                    data[idx..idx + 4].copy_from_slice(&px);
                }
            }
        } else {
            for chunk in data.chunks_exact_mut(4) {
                chunk.copy_from_slice(&primary);
            }
        }

        Ok(Self {
            frame_count: frames,
            fps,
            width,
            height,
            data,
        })
    }

    /// Try parsing an FPS string as either a floating-point number or `num/den` rational.
    pub fn try_parse_framerate(fps_str: &str) -> Option<Framerate> {
        let s = fps_str.trim();
        if let Ok(fps_f) = s.parse::<f64>() {
            if fps_f > 0.0 {
                return Framerate::from_fps(fps_f).ok();
            }
            return None;
        }
        let mut parts = s.split('/');
        let num_s = parts.next()?;
        let den_s = parts.next()?;
        if parts.next().is_some() {
            return None;
        }
        let num: i64 = num_s.trim().parse().ok()?;
        let den: i64 = den_s.trim().parse().ok()?;
        Framerate::from_rational(num, den, false).ok()
    }

    /// Build a canonical Aegisub dummy video URI:
    /// `?dummy:<fps>:<frames>:<width>:<height>:<r>:<g>:<b>:<"c"|"">`.
    pub fn make_filename(
        fps: &str,
        frames: i32,
        width: u32,
        height: u32,
        color: Color,
        pattern: bool,
    ) -> String {
        format!(
            "?dummy:{}:{}:{}:{}:{}:{}:{}:{}",
            fps,
            frames,
            width,
            height,
            color.r,
            color.g,
            color.b,
            if pattern { "c" } else { "" }
        )
    }

    /// Parse a `?dummy:...` URI and construct a [`DummyVideoProvider`].
    pub fn from_uri(uri: &str) -> Result<Self> {
        let fields = uri.strip_prefix("?dummy:").ok_or_else(|| {
            VideoError::NotSupported(format!("URI does not start with '?dummy:': {uri}"))
        })?;
        let toks: Vec<&str> = fields.split(':').collect();
        if toks.len() != 8 {
            return Err(VideoError::OpenError(
                "Invalid number of fields in dummy video parameter list".into(),
            ));
        }

        let fps = Self::try_parse_framerate(toks[0]).ok_or_else(|| {
            VideoError::OpenError("Unable to parse fps field in dummy video parameter list".into())
        })?;
        let frames: i32 = toks[1].parse().map_err(|_| {
            VideoError::OpenError(
                "Unable to parse framecount field in dummy video parameter list".into(),
            )
        })?;
        let width: i32 = toks[2].parse().map_err(|_| {
            VideoError::OpenError(
                "Unable to parse width field in dummy video parameter list".into(),
            )
        })?;
        let height: i32 = toks[3].parse().map_err(|_| {
            VideoError::OpenError(
                "Unable to parse height field in dummy video parameter list".into(),
            )
        })?;
        let red: i32 = toks[4].parse().map_err(|_| {
            VideoError::OpenError(
                "Unable to parse red colour field in dummy video parameter list".into(),
            )
        })?;
        let green: i32 = toks[5].parse().map_err(|_| {
            VideoError::OpenError(
                "Unable to parse green colour field in dummy video parameter list".into(),
            )
        })?;
        let blue: i32 = toks[6].parse().map_err(|_| {
            VideoError::OpenError(
                "Unable to parse blue colour field in dummy video parameter list".into(),
            )
        })?;
        if width <= 0 || height <= 0 {
            return Err(VideoError::OpenError(
                "Dummy video resolution must be positive".into(),
            ));
        }
        let color = Color::rgb(
            red.clamp(0, 255) as u8,
            green.clamp(0, 255) as u8,
            blue.clamp(0, 255) as u8,
        );
        let pattern = toks[7] == "c";

        Self::new(fps, frames, width as u32, height as u32, color, pattern)
    }
}

impl VideoProvider for DummyVideoProvider {
    fn get_frame(&self, _n: i32) -> Result<VideoFrame> {
        Ok(VideoFrame {
            data: self.data.clone(),
            width: self.width,
            height: self.height,
            pitch: self.width as usize * 4,
            flipped: false,
        })
    }

    fn set_color_space(&self, _cs: HeaderColorspace) -> Result<()> {
        Ok(())
    }

    fn frame_count(&self) -> i32 {
        self.frame_count
    }

    fn width(&self) -> u32 {
        self.width
    }

    fn height(&self) -> u32 {
        self.height
    }

    fn dar(&self) -> f64 {
        0.0
    }

    fn fps(&self) -> Framerate {
        self.fps.clone()
    }

    fn keyframes(&self) -> Vec<i32> {
        Vec::new()
    }

    fn color_space(&self) -> HeaderColorspace {
        HeaderColorspace::None
    }

    fn decoder_name(&self) -> &str {
        "Dummy Video"
    }

    fn should_set_video_properties(&self) -> bool {
        false
    }
}

fn checked_bgra_frame_size(width: u32, height: u32, label: &str) -> Result<usize> {
    if width == 0 || height == 0 {
        return Err(VideoError::OpenError(format!(
            "{label} resolution must be positive"
        )));
    }
    if width > (i32::MAX as u32) / 4 {
        return Err(VideoError::OpenError(format!("{label} width is too large")));
    }
    let w = width as usize;
    let h = height as usize;
    if h > MAX_FRAME_BYTES / 4 / w {
        return Err(VideoError::OpenError(format!(
            "{label} frame is too large (exceeds 256 MiB cap)"
        )));
    }
    Ok(w * h * 4)
}

// ============================================================================
// Yuv4MpegVideoProvider
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Y4mPixelFormat {
    None,
    Y420Jpeg,
    Y420Mpeg2,
    Y420PalDv,
    Y411,
    Y422,
    Y444,
    Y444Alpha,
    Mono,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Y4mInterlace {
    NotSet,
    Progressive,
    Tff,
    Bff,
    Mixed,
    Unknown,
}

enum Y4mSource {
    File { file: Mutex<File>, len: u64 },
    Memory(Vec<u8>),
}

impl Y4mSource {
    fn len(&self) -> u64 {
        match self {
            Self::File { len, .. } => *len,
            Self::Memory(buf) => buf.len() as u64,
        }
    }

    fn read_at(&self, offset: u64, len: usize) -> Result<Vec<u8>> {
        match self {
            Self::File { file, len: total } => {
                if offset > *total || (len as u64) > (*total - offset) {
                    return Err(VideoError::DecodeError(
                        "Unexpected EOF while reading YUV4MPEG data".into(),
                    ));
                }
                let mut f = file.lock();
                f.seek(SeekFrom::Start(offset))?;
                let mut buf = vec![0u8; len];
                f.read_exact(&mut buf)?;
                Ok(buf)
            }
            Self::Memory(data) => {
                let start = offset as usize;
                let end = start.checked_add(len).ok_or_else(|| {
                    VideoError::DecodeError("YUV4MPEG read offset overflow".into())
                })?;
                if end > data.len() {
                    return Err(VideoError::DecodeError(
                        "Unexpected EOF while reading YUV4MPEG data".into(),
                    ));
                }
                Ok(data[start..end].to_vec())
            }
        }
    }
}

/// Uncompressed YUV4MPEG2 (`.y4m`) 4:2:0 video provider with indexed random-access seeking.
///
/// Exact port of upstream `src/video_provider_yuv4mpeg.cpp`.
pub struct Yuv4MpegVideoProvider {
    source: Y4mSource,
    width: u32,
    height: u32,
    luma_sz: usize,
    chroma_sz: usize,
    frame_sz: usize,
    decoded_frame_sz: usize,
    fps: Framerate,
    conv: YCbCrConverter,
    seek_table: Vec<u64>,
}

struct Y4mHeaderState {
    inited: bool,
    w: i32,
    h: i32,
    fps_num: i32,
    fps_den: i32,
    pixfmt: Y4mPixelFormat,
    imode: Y4mInterlace,
}

impl Y4mHeaderState {
    fn new() -> Self {
        Self {
            inited: false,
            w: 0,
            h: 0,
            fps_num: -1,
            fps_den: 1,
            pixfmt: Y4mPixelFormat::None,
            imode: Y4mInterlace::NotSet,
        }
    }

    fn parse_file_header(&mut self, tags: &[String]) -> Result<()> {
        if tags.len() <= 1 {
            return Err(VideoError::OpenError(
                "ParseFileHeader: contentless header".into(),
            ));
        }
        if tags[0] != "YUV4MPEG2" {
            return Err(VideoError::OpenError(
                "ParseFileHeader: malformed header (bad magic)".into(),
            ));
        }

        let mut t_w: i32 = -1;
        let mut t_h: i32 = -1;
        let mut t_fps_num: i32 = -1;
        let mut t_fps_den: i32 = -1;
        let mut t_pixfmt = Y4mPixelFormat::None;
        let mut t_imode = Y4mInterlace::NotSet;

        for tag_str in &tags[1..] {
            let mut chars = tag_str.chars();
            let Some(kind) = chars.next() else {
                continue;
            };
            let rest = chars.as_str();
            match kind {
                'W' => {
                    t_w = rest
                        .parse::<i32>()
                        .map_err(|_| VideoError::OpenError("invalid width".into()))?;
                }
                'H' => {
                    t_h = rest
                        .parse::<i32>()
                        .map_err(|_| VideoError::OpenError("invalid height".into()))?;
                }
                'F' => {
                    let (n_s, d_s) = rest
                        .split_once(':')
                        .ok_or_else(|| VideoError::OpenError("invalid framerate".into()))?;
                    t_fps_num = n_s
                        .parse::<i32>()
                        .map_err(|_| VideoError::OpenError("invalid framerate".into()))?;
                    t_fps_den = d_s
                        .parse::<i32>()
                        .map_err(|_| VideoError::OpenError("invalid framerate".into()))?;
                }
                'C' => {
                    t_pixfmt = match rest.to_ascii_lowercase().as_str() {
                        "420" | "420jpeg" => Y4mPixelFormat::Y420Jpeg,
                        "420mpeg2" => Y4mPixelFormat::Y420Mpeg2,
                        "420paldv" => Y4mPixelFormat::Y420PalDv,
                        "411" => Y4mPixelFormat::Y411,
                        "422" => Y4mPixelFormat::Y422,
                        "444" => Y4mPixelFormat::Y444,
                        "444alpha" => Y4mPixelFormat::Y444Alpha,
                        "mono" => Y4mPixelFormat::Mono,
                        _ => {
                            return Err(VideoError::OpenError(
                                "invalid or unknown colorspace".into(),
                            ))
                        }
                    };
                }
                'I' => {
                    t_imode = match rest.to_ascii_lowercase().as_str() {
                        "p" => Y4mInterlace::Progressive,
                        "t" => Y4mInterlace::Tff,
                        "b" => Y4mInterlace::Bff,
                        "m" => Y4mInterlace::Mixed,
                        "?" => Y4mInterlace::Unknown,
                        _ => {
                            return Err(VideoError::OpenError(
                                "invalid or unknown interlacing mode".into(),
                            ))
                        }
                    };
                }
                _ => {}
            }
        }

        if self.inited {
            if t_w > 0 && t_w != self.w {
                return Err(VideoError::OpenError("illegal width change".into()));
            }
            if t_h > 0 && t_h != self.h {
                return Err(VideoError::OpenError("illegal height change".into()));
            }
            if t_fps_num > 0
                && t_fps_den > 0
                && (t_fps_num != self.fps_num || t_fps_den != self.fps_den)
            {
                return Err(VideoError::OpenError("illegal framerate change".into()));
            }
            if t_pixfmt != Y4mPixelFormat::None && t_pixfmt != self.pixfmt {
                return Err(VideoError::OpenError("illegal colorspace change".into()));
            }
            if t_imode != Y4mInterlace::NotSet && t_imode != self.imode {
                return Err(VideoError::OpenError(
                    "illegal interlacing mode change".into(),
                ));
            }
        } else {
            self.w = t_w;
            self.h = t_h;
            self.fps_num = t_fps_num;
            self.fps_den = t_fps_den;
            self.pixfmt = if t_pixfmt != Y4mPixelFormat::None {
                t_pixfmt
            } else {
                Y4mPixelFormat::Y420Jpeg
            };
            self.imode = if t_imode != Y4mInterlace::NotSet {
                t_imode
            } else {
                Y4mInterlace::Unknown
            };
            self.inited = true;
        }
        Ok(())
    }
}

impl Yuv4MpegVideoProvider {
    /// Open a `.y4m` file from disk.
    pub fn open<P: AsRef<Path>>(path: P) -> Result<Self> {
        let file = File::open(path)?;
        let len = file.metadata()?.len();
        Self::from_source(Y4mSource::File {
            file: Mutex::new(file),
            len,
        })
    }

    /// Parse a YUV4MPEG2 stream directly from an in-memory byte buffer.
    pub fn from_bytes(bytes: Vec<u8>) -> Result<Self> {
        Self::from_source(Y4mSource::Memory(bytes))
    }

    fn read_header(source: &Y4mSource, pos: &mut u64) -> Result<Vec<String>> {
        let total = source.len();
        if *pos >= total {
            return Ok(Vec::new());
        }
        let avail = ((total - *pos) as usize).min(YUV4MPEG_HEADER_MAXLEN);
        let buf = source.read_at(*pos, avail)?;

        let mut tags = Vec::new();
        let mut cur_start = 0usize;
        let mut found_nl = false;

        for (i, &b) in buf.iter().enumerate() {
            if b == 0 {
                return Err(VideoError::OpenError(
                    "ReadHeader: Malformed header (unexpected NUL)".into(),
                ));
            }
            if b == b'\n' {
                if cur_start < i {
                    tags.push(String::from_utf8_lossy(&buf[cur_start..i]).into_owned());
                }
                *pos += (i + 1) as u64;
                found_nl = true;
                break;
            }
            if b == b' ' {
                if cur_start < i {
                    tags.push(String::from_utf8_lossy(&buf[cur_start..i]).into_owned());
                }
                cur_start = i + 1;
            }
        }

        if !found_nl {
            return Err(VideoError::OpenError(
                "ReadHeader: Malformed header (no terminating newline found)".into(),
            ));
        }

        Ok(tags)
    }

    fn from_source(source: Y4mSource) -> Result<Self> {
        if source.len() < 10 {
            return Err(VideoError::NotSupported(
                "File is not a YUV4MPEG file (too small)".into(),
            ));
        }
        let magic = source.read_at(0, 10)?;
        if magic.as_slice() != b"YUV4MPEG2 " {
            return Err(VideoError::NotSupported(
                "File is not a YUV4MPEG file (bad magic)".into(),
            ));
        }

        let mut pos: u64 = 0;
        let mut state = Y4mHeaderState::new();
        let first_tags = Self::read_header(&source, &mut pos)?;
        state.parse_file_header(&first_tags)?;

        if state.w <= 0 || state.h <= 0 {
            return Err(VideoError::OpenError("Invalid resolution".into()));
        }
        if (state.w & 1) != 0 || (state.h & 1) != 0 {
            return Err(VideoError::OpenError(
                "YUV4MPEG 4:2:0 resolution must be even".into(),
            ));
        }
        let width = state.w as u32;
        let height = state.h as u32;
        let decoded_frame_sz = checked_bgra_frame_size(width, height, "YUV4MPEG")?;

        if state.fps_num <= 0 || state.fps_den <= 0 {
            state.fps_num = 25;
            state.fps_den = 1;
        }
        let fps = Framerate::from_fps(state.fps_num as f64 / state.fps_den as f64)?;

        let luma_sz = (width as usize) * (height as usize);
        let chroma_sz = match state.pixfmt {
            Y4mPixelFormat::Y420Jpeg | Y4mPixelFormat::Y420Mpeg2 | Y4mPixelFormat::Y420PalDv => {
                luma_sz / 4
            }
            _ => {
                return Err(VideoError::OpenError("Unsupported pixel format".into()));
            }
        };
        let frame_sz = luma_sz + chroma_sz * 2;

        let mut seek_table = Vec::new();
        let total_len = source.len();
        loop {
            let tags = Self::read_header(&source, &mut pos)?;
            if tags.is_empty() {
                break;
            }
            match tags[0].as_str() {
                "YUV4MPEG2" => {
                    state.parse_file_header(&tags)?;
                }
                "FRAME" => {
                    if pos > total_len || (frame_sz as u64) > (total_len - pos) {
                        return Err(VideoError::OpenError(
                            "IndexFile: truncated frame data".into(),
                        ));
                    }
                    if seek_table.len() >= i32::MAX as usize {
                        return Err(VideoError::OpenError("IndexFile: too many frames".into()));
                    }
                    seek_table.push(pos);
                    pos += frame_sz as u64;
                }
                _ => {
                    return Err(VideoError::OpenError(
                        "IndexFile: malformed frame header".into(),
                    ));
                }
            }
        }

        if seek_table.is_empty() {
            return Err(VideoError::OpenError(
                "Unable to determine file length (0 frames)".into(),
            ));
        }

        let conv = YCbCrConverter::new(YCbCrMatrix::Smpte170M, YCbCrRange::Mpeg)?;

        Ok(Self {
            source,
            width,
            height,
            luma_sz,
            chroma_sz,
            frame_sz,
            decoded_frame_sz,
            fps,
            conv,
            seek_table,
        })
    }
}

impl VideoProvider for Yuv4MpegVideoProvider {
    fn get_frame(&self, n: i32) -> Result<VideoFrame> {
        let idx = n.clamp(0, (self.seek_table.len() - 1) as i32) as usize;
        let raw = self.source.read_at(self.seek_table[idx], self.frame_sz)?;

        let src_y = &raw[0..self.luma_sz];
        let src_u = &raw[self.luma_sz..self.luma_sz + self.chroma_sz];
        let src_v = &raw[self.luma_sz + self.chroma_sz..self.frame_sz];

        let w = self.width as usize;
        let h = self.height as usize;
        let uv_w = w / 2;

        let mut data = vec![0u8; self.decoded_frame_sz];
        let mut y_idx = 0usize;
        let mut dst_idx = 0usize;

        for py in 0..h {
            let uv_row = (py / 2) * uv_w;
            for px in 0..uv_w {
                let u = src_u[uv_row + px];
                let v = src_v[uv_row + px];
                for _ in 0..2 {
                    let y = src_y[y_idx];
                    y_idx += 1;
                    let rgb = self.conv.ycbcr_to_rgb([y, u, v]);
                    data[dst_idx] = rgb[2];
                    data[dst_idx + 1] = rgb[1];
                    data[dst_idx + 2] = rgb[0];
                    data[dst_idx + 3] = 255;
                    dst_idx += 4;
                }
            }
        }

        Ok(VideoFrame {
            data,
            width: self.width,
            height: self.height,
            pitch: w * 4,
            flipped: false,
        })
    }

    fn set_color_space(&self, _cs: HeaderColorspace) -> Result<()> {
        Ok(())
    }

    fn frame_count(&self) -> i32 {
        self.seek_table.len() as i32
    }

    fn width(&self) -> u32 {
        self.width
    }

    fn height(&self) -> u32 {
        self.height
    }

    fn dar(&self) -> f64 {
        0.0
    }

    fn fps(&self) -> Framerate {
        self.fps.clone()
    }

    fn keyframes(&self) -> Vec<i32> {
        Vec::new()
    }

    fn color_space(&self) -> HeaderColorspace {
        HeaderColorspace::new(YCbCrMatrix::Smpte170M, YCbCrRange::Mpeg)
    }

    fn decoder_name(&self) -> &str {
        "YUV4MPEG"
    }

    fn wants_caching(&self) -> bool {
        true
    }
}

// ============================================================================
// FFprobe metadata & FfmpegVideoProvider
// ============================================================================

/// Metadata for an embedded subtitle track discovered in a container (e.g. MKV/MP4).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmbeddedSubtitleTrack {
    /// Zero-based container stream index.
    pub stream_index: usize,
    /// FFmpeg codec name (e.g. `"ass"`, `"subrip"`, `"hdmv_pgs_subtitle"`).
    pub codec_name: String,
    /// Optional ISO-639 language tag.
    pub language: Option<String>,
    /// Optional human-readable track title.
    pub title: Option<String>,
}

/// Parsed FFprobe metadata for a video container.
#[derive(Debug, Clone)]
pub struct FfmpegProbeInfo {
    pub width: u32,
    pub height: u32,
    pub preview_width: u32,
    pub preview_height: u32,
    pub rotation: i32,
    pub dar: f64,
    pub fps: Framerate,
    pub frame_count: i32,
    pub color_info: ColorSpaceInfo,
    pub resolved_matrix_id: i32,
    pub use_cpu_tonemap: bool,
    pub use_yuv_decode_path: bool,
    pub dolby_vision_action: DolbyVisionAction,
    pub has_audio: bool,
    pub video_stream_index: usize,
    pub subtitle_tracks: Vec<EmbeddedSubtitleTrack>,
    pub warnings: Vec<String>,
}

fn parse_ffprobe_color_space(s: Option<&str>) -> (YCbCrMatrix, i32) {
    match s.unwrap_or("").to_ascii_lowercase().as_str() {
        "rgb" | "gbr" => (YCbCrMatrix::Rgb, 0),
        "bt709" => (YCbCrMatrix::Bt709, 1),
        "fcc" => (YCbCrMatrix::Fcc, 4),
        "bt470bg" => (YCbCrMatrix::Bt470Bg, 5),
        "smpte170m" => (YCbCrMatrix::Smpte170M, 6),
        "smpte240m" => (YCbCrMatrix::Smpte240M, 7),
        "ycgco" | "ycocg" => (YCbCrMatrix::YCoCg, 8),
        "bt2020nc" | "bt2020ncl" => (YCbCrMatrix::Bt2020Ncl, 9),
        "bt2020c" | "bt2020cl" => (YCbCrMatrix::Bt2020Cl, 10),
        "smpte2085" => (YCbCrMatrix::Smpte2085, 11),
        "chroma-derived-nc" => (YCbCrMatrix::ChromaticityDerivedNcl, 12),
        "chroma-derived-c" => (YCbCrMatrix::ChromaticityDerivedCl, 13),
        "ictcp" => (YCbCrMatrix::ICtCp, 14),
        "ipt-c2" => (YCbCrMatrix::ICtCp, 15),
        _ => (YCbCrMatrix::Unspecified, 2),
    }
}

fn parse_ffprobe_color_range(s: Option<&str>) -> YCbCrRange {
    match s.unwrap_or("").to_ascii_lowercase().as_str() {
        "tv" | "mpeg" | "limited" => YCbCrRange::Mpeg,
        "pc" | "jpeg" | "full" => YCbCrRange::Jpeg,
        _ => YCbCrRange::Unspecified,
    }
}

fn parse_ffprobe_transfer(s: Option<&str>) -> i32 {
    match s.unwrap_or("").to_ascii_lowercase().as_str() {
        "bt709" => 1,
        "gamma22" => 4,
        "gamma28" => 5,
        "smpte170m" => 6,
        "smpte240m" => 7,
        "linear" => 8,
        "iec61966-2-1" | "srgb" => 13,
        "bt2020-10" => 14,
        "bt2020-12" => 15,
        "smpte2084" | "pq" => TRANSFER_PQ,
        "arib-std-b67" | "hlg" => TRANSFER_HLG,
        _ => 2,
    }
}

fn parse_ffprobe_primaries(s: Option<&str>) -> i32 {
    match s.unwrap_or("").to_ascii_lowercase().as_str() {
        "bt709" => 1,
        "bt470m" => 4,
        "bt470bg" => 5,
        "smpte170m" => 6,
        "smpte240m" => 7,
        "film" => 8,
        "bt2020" => PRIMARIES_BT2020,
        "smpte431" => 11,
        "smpte432" => 12,
        _ => 2,
    }
}

fn parse_ratio_f64(s: Option<&str>) -> Option<f64> {
    let raw = s?.trim();
    let sep = if raw.contains(':') {
        ':'
    } else if raw.contains('/') {
        '/'
    } else {
        return raw.parse::<f64>().ok().filter(|v| v.is_finite() && *v > 0.0);
    };
    let (n, d) = raw.split_once(sep)?;
    let num: f64 = n.trim().parse().ok()?;
    let den: f64 = d.trim().parse().ok()?;
    if num > 0.0 && den > 0.0 {
        Some(num / den)
    } else {
        None
    }
}

fn parse_ffprobe_fps(s: Option<&str>) -> Option<Framerate> {
    let raw = s?.trim();
    if let Some((n, d)) = raw.split_once('/') {
        let num: i64 = n.trim().parse().ok()?;
        let den: i64 = d.trim().parse().ok()?;
        if num > 0 && den > 0 {
            return Framerate::from_rational(num, den, false).ok();
        }
    }
    let f: f64 = raw.parse().ok()?;
    if f > 0.0 {
        Framerate::from_fps(f).ok()
    } else {
        None
    }
}

fn normalize_rotation(rot: i32) -> i32 {
    let r = rot % 360;
    if r < 0 {
        r + 360
    } else {
        r
    }
}

/// Parse `ffprobe -print_format json -show_format -show_streams` output into [`FfmpegProbeInfo`].
///
/// Available on all platforms (including Android and headless CI tests).
pub fn parse_ffprobe_json(
    json_str: &str,
    preferred_video_track: Option<usize>,
) -> Result<FfmpegProbeInfo> {
    let root: serde_json::Value = serde_json::from_str(json_str)
        .map_err(|e| VideoError::OpenError(format!("Failed to parse ffprobe JSON: {e}")))?;

    let streams = root
        .get("streams")
        .and_then(|v| v.as_array())
        .ok_or_else(|| VideoError::NotSupported("ffprobe JSON missing streams array".into()))?;

    let mut video_streams: Vec<(usize, &serde_json::Value)> = Vec::new();
    let mut has_audio = false;
    let mut subtitle_tracks = Vec::new();

    for (idx, stream) in streams.iter().enumerate() {
        let codec_type = stream
            .get("codec_type")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let stream_index = stream
            .get("index")
            .and_then(|v| v.as_u64())
            .map(|v| v as usize)
            .unwrap_or(idx);

        match codec_type {
            "video" => video_streams.push((stream_index, stream)),
            "audio" => has_audio = true,
            "subtitle" => {
                let codec_name = stream
                    .get("codec_name")
                    .and_then(|v| v.as_str())
                    .unwrap_or("unknown")
                    .to_string();
                let tags = stream.get("tags");
                let language = tags
                    .and_then(|t| t.get("language"))
                    .and_then(|v| v.as_str())
                    .map(String::from);
                let title = tags
                    .and_then(|t| t.get("title"))
                    .and_then(|v| v.as_str())
                    .map(String::from);
                subtitle_tracks.push(EmbeddedSubtitleTrack {
                    stream_index,
                    codec_name,
                    language,
                    title,
                });
            }
            _ => {}
        }
    }

    if video_streams.is_empty() {
        return Err(VideoError::NotSupported("No video tracks found".into()));
    }

    let (video_stream_index, vstream) = if let Some(pref) = preferred_video_track {
        video_streams
            .iter()
            .copied()
            .find(|(idx, _)| *idx == pref)
            .or_else(|| video_streams.get(pref).copied())
            .unwrap_or(video_streams[0])
    } else {
        video_streams[0]
    };

    let width = vstream
        .get("width")
        .and_then(|v| v.as_u64())
        .unwrap_or(0) as u32;
    let height = vstream
        .get("height")
        .and_then(|v| v.as_u64())
        .unwrap_or(0) as u32;
    if width == 0 || height == 0 {
        return Err(VideoError::OpenError("Video stream has zero dimensions".into()));
    }

    let sar = parse_ratio_f64(vstream.get("sample_aspect_ratio").and_then(|v| v.as_str()))
        .unwrap_or(1.0);
    let dar = (width as f64 * sar) / (height as f64);

    let fps = parse_ffprobe_fps(vstream.get("avg_frame_rate").and_then(|v| v.as_str()))
        .or_else(|| parse_ffprobe_fps(vstream.get("r_frame_rate").and_then(|v| v.as_str())))
        .unwrap_or_else(|| Framerate::from_fps(25.0).expect("25 fps valid"));

    let duration_sec = vstream
        .get("duration")
        .and_then(|v| v.as_str())
        .and_then(|s| s.parse::<f64>().ok())
        .or_else(|| {
            root.get("format")
                .and_then(|f| f.get("duration"))
                .and_then(|v| v.as_str())
                .and_then(|s| s.parse::<f64>().ok())
        })
        .unwrap_or(0.0);

    let nb_frames = vstream
        .get("nb_frames")
        .and_then(|v| v.as_str())
        .and_then(|s| s.parse::<i32>().ok())
        .or_else(|| {
            vstream
                .get("nb_frames")
                .and_then(|v| v.as_i64())
                .map(|n| n as i32)
        })
        .unwrap_or_else(|| ((duration_sec * fps.fps()).round() as i32).max(1));
    let frame_count = nb_frames.max(1);

    let (matrix, raw_matrix_id) =
        parse_ffprobe_color_space(vstream.get("color_space").and_then(|v| v.as_str()));
    let range = parse_ffprobe_color_range(vstream.get("color_range").and_then(|v| v.as_str()));
    let transfer = parse_ffprobe_transfer(vstream.get("color_transfer").and_then(|v| v.as_str()));
    let primaries =
        parse_ffprobe_primaries(vstream.get("color_primaries").and_then(|v| v.as_str()));

    let mut max_cll: i32 = 0;
    let mut has_dolby_vision = false;
    let mut dv_profile: Option<i32> = None;
    let mut rotation: i32 = vstream
        .get("tags")
        .and_then(|t| t.get("rotate"))
        .and_then(|v| v.as_str())
        .and_then(|s| s.parse::<i32>().ok())
        .unwrap_or(0);

    if let Some(side_data) = vstream.get("side_data_list").and_then(|v| v.as_array()) {
        for item in side_data {
            let sd_type = item
                .get("side_data_type")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            if sd_type.contains("content light level") {
                if let Some(mc) = item.get("max_content").and_then(|v| v.as_i64()) {
                    max_cll = mc as i32;
                }
            }
            if sd_type.contains("dovi") || sd_type.contains("dolby vision") {
                has_dolby_vision = true;
                if let Some(prof) = item.get("dv_profile").and_then(|v| v.as_i64()) {
                    dv_profile = Some(prof as i32);
                }
            }
            if sd_type.contains("displaymatrix") {
                if let Some(rot) = item.get("rotation").and_then(|v| v.as_f64()) {
                    rotation = rot.round() as i32;
                }
            }
        }
    }

    let is_dv_ipt = raw_matrix_id == 14 || raw_matrix_id == 15 || dv_profile == Some(5);

    let color_info = ColorSpaceInfo {
        matrix,
        range,
        transfer,
        primaries,
        max_cll,
        has_dolby_vision,
        is_dv_ipt,
    };

    let resolved_matrix_id = if raw_matrix_id == 2 {
        if width > 1024 || height >= 600 {
            1 // BT.709
        } else {
            5 // BT.470BG
        }
    } else {
        raw_matrix_id
    };

    let has_supported_matrix = is_supported_input_matrix(resolved_matrix_id);
    let dv_action = dolby_vision_action(&color_info);
    let use_cpu_tonemap =
        is_hdr_source(transfer, primaries) && has_supported_matrix && !is_dv_ipt;
    let use_yuv_decode_path =
        use_cpu_tonemap && (resolved_matrix_id == 9 || resolved_matrix_id == 1);

    let mut warnings = Vec::new();
    match dv_action {
        DolbyVisionAction::BaseLayerTonemap => {
            warnings.push(
                "Dolby Vision RPU metadata detected. Preview tone mapping uses only the standard PQ/HLG base layer; RPU reshaping is not applied.".into(),
            );
        }
        DolbyVisionAction::UnsupportedIptWarning => {
            if is_dv_ipt {
                warnings.push(
                    "Dolby Vision IPT/ICtCp (Profile 5) video is unsupported by the CPU tone mapper. RPU reshaping is not applied and preview colours are unreliable.".into(),
                );
            } else {
                warnings.push(
                    "Dolby Vision metadata has no usable standard PQ/HLG base layer. RPU reshaping is not applied and preview colours are unreliable.".into(),
                );
            }
        }
        DolbyVisionAction::None => {
            if is_hdr_source(transfer, primaries) && !has_supported_matrix {
                warnings.push(format!(
                    "HDR source reports unsupported colour-space id {resolved_matrix_id}; disabling CPU tone mapping."
                ));
            }
        }
    }

    let is_hdr = is_hdr_source(transfer, primaries) || has_dolby_vision || is_dv_ipt;
    let (preview_width, preview_height) = hdr_preview_dimensions(width, height, is_hdr);

    Ok(FfmpegProbeInfo {
        width,
        height,
        preview_width,
        preview_height,
        rotation: normalize_rotation(rotation),
        dar,
        fps,
        frame_count,
        color_info,
        resolved_matrix_id,
        use_cpu_tonemap,
        use_yuv_decode_path,
        dolby_vision_action: dv_action,
        has_audio,
        video_stream_index,
        subtitle_tracks,
        warnings,
    })
}

#[cfg(not(target_os = "android"))]
struct DecodePipe {
    child: std::process::Child,
    next: i32,
}

#[cfg(not(target_os = "android"))]
impl Drop for DecodePipe {
    fn drop(&mut self) {
        // Paused streams normally block on a full stdout pipe. Do not wait for EOF.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(not(target_os = "android"))]
fn decoder_command(binary: &str) -> std::process::Command {
    #[allow(unused_mut)]
    let mut cmd = std::process::Command::new(binary);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
    }
    cmd
}

/// Subprocess-based FFmpeg/FFprobe video provider for desktop platforms (Windows, macOS, Linux).
///
/// Decodes any codec supported by FFmpeg (HEVC 10-bit, AV1, H.264, VP9, ProRes, MKV, MP4)
/// without C FFI linkage issues. HDR10/HLG streams are piped as `yuv444p16le` directly into
/// [`HdrTonemap`] with the 1920px 4K HDR preview downscale cap.
#[cfg(not(target_os = "android"))]
pub struct FfmpegVideoProvider {
    path: std::path::PathBuf,
    ffmpeg_bin: String,
    decoder: Mutex<Option<DecodePipe>>,
    probe: FfmpegProbeInfo,
    keyframes: Vec<i32>,
    tonemapper: Option<HdrTonemap>,
    active_colorspace: Mutex<HeaderColorspace>,
    real_colorspace: HeaderColorspace,
}

#[cfg(not(target_os = "android"))]
impl FfmpegVideoProvider {
    /// Open a video file using `ffprobe` and `ffmpeg` on `PATH`.
    pub fn open<P: AsRef<Path>>(path: P, color_matrix: HeaderColorspace) -> Result<Self> {
        Self::open_with_options(path, color_matrix, "ffmpeg", "ffprobe", None, false)
    }

    /// Open a video file with explicit binary paths, optional preferred video track, and optional keyframe scan.
    pub fn open_with_options<P: AsRef<Path>>(
        path: P,
        color_matrix: HeaderColorspace,
        ffmpeg_bin: &str,
        ffprobe_bin: &str,
        preferred_video_track: Option<usize>,
        scan_keyframes: bool,
    ) -> Result<Self> {

        let path_buf = path.as_ref().to_path_buf();
        if !path_buf.exists() {
            return Err(VideoError::OpenError(format!(
                "Video file does not exist: {}",
                path_buf.display()
            )));
        }

        let probe_output = decoder_command(ffprobe_bin)
            .args([
                "-v",
                "error",
                "-print_format",
                "json",
                "-show_format",
                "-show_streams",
            ])
            .arg(&path_buf)
            .output()
            .map_err(|e| VideoError::OpenError(format!("Failed to execute {ffprobe_bin}: {e}")))?;

        if !probe_output.status.success() {
            let stderr = String::from_utf8_lossy(&probe_output.stderr);
            return Err(VideoError::NotSupported(format!(
                "ffprobe failed for {}: {}",
                path_buf.display(),
                stderr.trim()
            )));
        }

        let json_str = String::from_utf8_lossy(&probe_output.stdout);
        let probe = parse_ffprobe_json(&json_str, preferred_video_track)?;

        let keyframes = if scan_keyframes {
            Self::probe_keyframes(ffprobe_bin, &path_buf, &probe.video_stream_index.to_string(),
                &std::sync::atomic::AtomicBool::new(false))
                .unwrap_or_default()
        } else {
            Vec::new()
        };

        let tonemapper = if probe.use_cpu_tonemap {
            let convert_bt2020 = probe.color_info.primaries == PRIMARIES_BT2020
                || probe.resolved_matrix_id == 9
                || probe.resolved_matrix_id == 10;
            let bt2020_matrix = probe.resolved_matrix_id == 9;
            let limited_range = probe.color_info.range != YCbCrRange::Jpeg;
            Some(HdrTonemap::new(
                probe.color_info.transfer,
                convert_bt2020,
                probe.color_info.max_cll,
                bt2020_matrix,
                limited_range,
            ))
        } else {
            None
        };

        let real_colorspace = probe.color_info.to_header_colorspace();
        let active = if probe.use_cpu_tonemap {
            real_colorspace
        } else {
            let (m, r) = color_matrix.override_colorspace(
                probe.color_info.matrix,
                probe.color_info.range,
                probe.width as i32,
                probe.height as i32,
            );
            HeaderColorspace::new(m, r)
        };

        Ok(Self {
            path: path_buf,
            ffmpeg_bin: ffmpeg_bin.to_string(),
            decoder: Mutex::new(None),
            probe,
            keyframes,
            tonemapper,
            active_colorspace: Mutex::new(active),
            real_colorspace,
        })
    }

    /// Scan the first video stream, as selected by the default desktop opener.
    pub fn scan_default_keyframes(
        path: &Path,
        cancel: &std::sync::atomic::AtomicBool,
    ) -> Result<Vec<i32>> {
        Self::probe_keyframes("ffprobe", path, "v:0", cancel)
    }

    fn probe_keyframes(
        ffprobe_bin: &str,
        path: &Path,
        stream: &str,
        cancel: &std::sync::atomic::AtomicBool,
    ) -> Result<Vec<i32>> {
        use std::io::{BufRead, BufReader};
        use std::process::Stdio;
        use std::sync::atomic::Ordering;
        let mut child = decoder_command(ffprobe_bin)
            .args(["-v", "error", "-select_streams", stream, "-show_entries",
                   "packet=pts,flags", "-of", "csv=p=0"])
            .arg(path)
            .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?;
        let mut packets = Vec::new();
        let mut complete_pts = true;
        let pipe = child.stdout.take().expect("piped ffprobe output");
        for line in BufReader::new(pipe).lines() {
            if cancel.load(Ordering::Acquire) || line.is_err() {
                let _ = child.kill();
                let _ = child.wait();
                return Ok(Vec::new());
            }
            let line = line?;
            let Some((time, flags)) = line.split_once(',') else { continue };
            let pts = time.parse::<i64>().ok();
            complete_pts &= pts.is_some();
            packets.push((pts.unwrap_or_default(), flags.starts_with('K')));
        }
        if !child.wait()?.success() || cancel.load(Ordering::Acquire) {
            return Ok(Vec::new());
        }
        // B-frames arrive in decode order; subtitle markers use presentation order.
        if complete_pts {
            packets.sort_by_key(|p| p.0);
        }
        Ok(packets.into_iter().enumerate()
            .filter_map(|(n, (_, key))| key.then_some(n as i32))
            .collect())
    }

    fn start_decoder(&self, start: i32, format: &str) -> Result<DecodePipe> {
        use std::process::Stdio;
        // Avoid rounding fractional frame timestamps up to the next frame.
        let seconds = (f64::from(start) / self.probe.fps.fps() - 0.000_001).max(0.0);
        let mut cmd = decoder_command(&self.ffmpeg_bin);
        // Seeking to the presentation time of a leading B-frame can jump to the
        // next open GOP. Seek the demuxer earlier, then discard the short decoded
        // prefix by *presentation* timestamp. Keep that prefix inside FFmpeg.
        let coarse = (seconds - 1.0).max(0.0);
        cmd.args(["-nostdin", "-v", "error"]);
        if coarse > 0.0 {
            cmd.args(["-ss", &format!("{coarse:.9}")]);
        }
        cmd.arg("-i").arg(&self.path);
        if start > 0 {
            cmd.args(["-ss", &format!("{:.9}", seconds - coarse)]);
        }
        cmd.args(["-map", &format!("0:{}", self.probe.video_stream_index),
            "-an", "-sn", "-dn", "-fps_mode", "passthrough"]);
        if self.probe.preview_width != self.probe.width || self.probe.preview_height != self.probe.height {
            cmd.args(["-vf", &format!("scale={}:{}:flags=bilinear", self.width(), self.height())]);
        }
        let child = cmd.args(["-pix_fmt", format, "-f", "rawvideo", "pipe:1"])
            .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null())
            .spawn().map_err(|e| VideoError::DecodeError(format!("Cannot start FFmpeg: {e}")))?;
        Ok(DecodePipe { child, next: start })
    }

    fn read_pixels(&self, target: i32, format: &str, bytes_per_pixel: usize) -> Result<Vec<u8>> {
        let bytes = (self.width() as usize).checked_mul(self.height() as usize)
            .and_then(|n| n.checked_mul(bytes_per_pixel)).filter(|&n| n <= MAX_FRAME_BYTES)
            .ok_or_else(|| VideoError::DecodeError("Frame exceeds decoder buffer limit".into()))?;
        let mut decoder = self.decoder.lock();
        // Preserve codec state across normal playback, frame stepping and small forward skips.
        // The OS pipe supplies bounded backpressure during pause. Large seeks restart at target.
        if !decoder.as_ref().is_some_and(|p| (0..=8).contains(&(target - p.next))) {
            *decoder = None;
            *decoder = Some(self.start_decoder(target, format)?);
        }
        let pipe = decoder.as_mut().expect("decoder installed");
        let mut data = vec![0; bytes];
        while pipe.next <= target {
            let stdout = pipe.child.stdout.as_mut().expect("piped stdout");
            if let Err(e) = stdout.read_exact(&mut data) {
                let frame = pipe.next;
                *decoder = None;
                return Err(VideoError::DecodeError(format!("FFmpeg {format} frame {frame}: {e}")));
            }
            pipe.next += 1;
        }
        Ok(data)
    }

    /// Returns the embedded subtitle tracks discovered in the container.
    pub fn embedded_subtitle_tracks(&self) -> &[EmbeddedSubtitleTrack] {
        &self.probe.subtitle_tracks
    }

    /// Returns the parsed FFprobe metadata.
    pub fn probe_info(&self) -> &FfmpegProbeInfo {
        &self.probe
    }
}

#[cfg(not(target_os = "android"))]
impl VideoProvider for FfmpegVideoProvider {
    fn get_frame(&self, n: i32) -> Result<VideoFrame> {
        let n = n.clamp(0, self.probe.frame_count - 1);
        let (width, height) = (self.width(), self.height());
        if let Some(tonemapper) = &self.tonemapper {
            if self.probe.use_yuv_decode_path {
                let data = self.read_pixels(n, "yuv444p16le", 6)?;
                return tonemapper.tone_map_yuv444p16_contiguous(&data, width, height);
            }
            let data = self.read_pixels(n, "rgb48le", 6)?;
            let mut frame = VideoFrame::new(width, height);
            tonemapper.tone_map_rgb48_to_bgra8(
                &data, 0, (width as usize * 6) as isize, &mut frame.data,
                frame.pitch, width as usize, height as usize,
            );
            return Ok(frame);
        }

        Ok(VideoFrame {
            data: self.read_pixels(n, "bgra", 4)?,
            width, height,
            pitch: width as usize * 4,
            flipped: false,
        })
    }

    fn set_color_space(&self, cs: HeaderColorspace) -> Result<()> {
        if self.probe.use_cpu_tonemap {
            warn!("Ignoring manual colour-matrix override while HDR CPU tone mapping is active");
            return Ok(());
        }
        let (m, r) = cs.override_colorspace(
            self.probe.color_info.matrix,
            self.probe.color_info.range,
            self.probe.width as i32,
            self.probe.height as i32,
        );
        *self.active_colorspace.lock() = HeaderColorspace::new(m, r);
        Ok(())
    }

    fn frame_count(&self) -> i32 {
        self.probe.frame_count
    }

    fn width(&self) -> u32 {
        if self.probe.rotation.rem_euclid(180) == 90 {
            self.probe.preview_height
        } else {
            self.probe.preview_width
        }
    }

    fn height(&self) -> u32 {
        if self.probe.rotation.rem_euclid(180) == 90 {
            self.probe.preview_width
        } else {
            self.probe.preview_height
        }
    }

    fn dar(&self) -> f64 {
        if self.probe.rotation.rem_euclid(180) == 90 {
            if self.probe.dar > 0.0 {
                1.0 / self.probe.dar
            } else {
                0.0
            }
        } else {
            self.probe.dar
        }
    }

    fn fps(&self) -> Framerate {
        self.probe.fps.clone()
    }

    fn keyframes(&self) -> Vec<i32> {
        self.keyframes.clone()
    }

    fn color_space(&self) -> HeaderColorspace {
        *self.active_colorspace.lock()
    }

    fn real_color_space(&self) -> HeaderColorspace {
        self.real_colorspace
    }

    fn has_audio(&self) -> bool {
        self.probe.has_audio
    }

    fn decoder_name(&self) -> &str {
        "FFmpeg"
    }

    fn is_hdr(&self) -> bool {
        self.probe.color_info.is_hdr_or_wcg()
    }

    fn wants_caching(&self) -> bool {
        true
    }

    fn warnings(&self) -> Vec<String> {
        self.probe.warnings.clone()
    }

    fn color_space_info(&self) -> ColorSpaceInfo {
        self.probe.color_info
    }
}

// ============================================================================
// ExternalFrameVideoProvider (Android MediaCodec / JNI / custom decoder hook)
// ============================================================================

/// Trait implemented by platform-native or custom frame decoders (such as Android `MediaCodec`
/// over JNI, AVFoundation, or test harnesses).
pub trait ExternalFrameDecoder: Send + Sync {
    /// Decode frame `frame_index` into a BGRA8 [`VideoFrame`].
    fn decode_frame(&self, frame_index: i32) -> Result<VideoFrame>;

    /// Optional hook notified when the script's YCbCr color space changes.
    fn set_color_space(&self, _cs: HeaderColorspace) -> Result<()> {
        Ok(())
    }
}

/// Static stream metadata supplied to [`ExternalFrameVideoProvider`].
#[derive(Debug, Clone)]
pub struct ExternalVideoMetadata {
    pub frame_count: i32,
    pub width: u32,
    pub height: u32,
    pub dar: f64,
    pub fps: Framerate,
    pub keyframes: Vec<i32>,
    pub color_space: HeaderColorspace,
    pub color_space_info: ColorSpaceInfo,
    pub has_audio: bool,
    pub decoder_name: String,
    pub wants_caching: bool,
    pub warnings: Vec<String>,
}

struct ClosureExternalDecoder<F> {
    func: F,
}

impl<F> ExternalFrameDecoder for ClosureExternalDecoder<F>
where
    F: Fn(i32) -> Result<VideoFrame> + Send + Sync,
{
    fn decode_frame(&self, frame_index: i32) -> Result<VideoFrame> {
        (self.func)(frame_index)
    }
}

/// Video provider delegating frame decoding to an external backend (e.g. Android MediaCodec / JNI).
pub struct ExternalFrameVideoProvider {
    meta: ExternalVideoMetadata,
    decoder: Arc<dyn ExternalFrameDecoder>,
    current_cs: Mutex<HeaderColorspace>,
}

impl ExternalFrameVideoProvider {
    /// Create a new external video provider backed by an [`ExternalFrameDecoder`].
    pub fn new(meta: ExternalVideoMetadata, decoder: Arc<dyn ExternalFrameDecoder>) -> Result<Self> {
        if meta.frame_count <= 0 {
            return Err(VideoError::OpenError(
                "External video frame_count must be positive".into(),
            ));
        }
        if meta.width == 0 || meta.height == 0 {
            return Err(VideoError::OpenError(
                "External video dimensions must be positive".into(),
            ));
        }
        let initial_cs = meta.color_space;
        Ok(Self {
            meta,
            decoder,
            current_cs: Mutex::new(initial_cs),
        })
    }

    /// Convenience constructor wrapping a thread-safe closure as the external decoder.
    pub fn from_closure<F>(meta: ExternalVideoMetadata, func: F) -> Result<Self>
    where
        F: Fn(i32) -> Result<VideoFrame> + Send + Sync + 'static,
    {
        Self::new(meta, Arc::new(ClosureExternalDecoder { func }))
    }
}

impl VideoProvider for ExternalFrameVideoProvider {
    fn get_frame(&self, n: i32) -> Result<VideoFrame> {
        let clamped = n.clamp(0, self.meta.frame_count - 1);
        self.decoder.decode_frame(clamped)
    }

    fn set_color_space(&self, cs: HeaderColorspace) -> Result<()> {
        self.decoder.set_color_space(cs)?;
        *self.current_cs.lock() = cs;
        Ok(())
    }

    fn frame_count(&self) -> i32 {
        self.meta.frame_count
    }

    fn width(&self) -> u32 {
        self.meta.width
    }

    fn height(&self) -> u32 {
        self.meta.height
    }

    fn dar(&self) -> f64 {
        self.meta.dar
    }

    fn fps(&self) -> Framerate {
        self.meta.fps.clone()
    }

    fn keyframes(&self) -> Vec<i32> {
        self.meta.keyframes.clone()
    }

    fn color_space(&self) -> HeaderColorspace {
        *self.current_cs.lock()
    }

    fn real_color_space(&self) -> HeaderColorspace {
        self.meta.color_space
    }

    fn has_audio(&self) -> bool {
        self.meta.has_audio
    }

    fn decoder_name(&self) -> &str {
        &self.meta.decoder_name
    }

    fn is_hdr(&self) -> bool {
        self.meta.color_space_info.is_hdr_or_wcg()
    }

    fn wants_caching(&self) -> bool {
        self.meta.wants_caching
    }

    fn warnings(&self) -> Vec<String> {
        self.meta.warnings.clone()
    }

    fn color_space_info(&self) -> ColorSpaceInfo {
        self.meta.color_space_info
    }
}

// ============================================================================
// VideoProviderCache
// ============================================================================

struct CacheInner {
    lru: LruCache<i32, VideoFrame>,
    total_bytes: usize,
}

/// Byte-budget LRU cache wrapping any [`VideoProvider`].
///
/// Exact port of upstream `src/video_provider_cache.cpp`:
/// - `max_cache_bytes == 0` disables caching completely.
/// - When `max_cache_bytes > 0`, a single frame larger than the budget is still cached
///   alone so repeated reads of the current frame hit cache.
/// - `set_color_space` clears all cached frames before delegating to the master provider.
pub struct VideoProviderCache {
    master: Arc<dyn VideoProvider>,
    max_cache_bytes: usize,
    state: Mutex<CacheInner>,
}

impl VideoProviderCache {
    /// Wrap `master` with an LRU cache capped at `max_cache_mb` MiB (`0` disables caching).
    pub fn new(master: Arc<dyn VideoProvider>, max_cache_mb: usize) -> Self {
        const BYTES_PER_MIB: usize = 1 << 20;
        let budget = max_cache_mb.saturating_mul(BYTES_PER_MIB);
        Self::with_byte_budget(master, budget)
    }

    /// Wrap `master` with an explicit byte budget (`0` disables caching).
    pub fn with_byte_budget(master: Arc<dyn VideoProvider>, max_cache_bytes: usize) -> Self {
        Self {
            master,
            max_cache_bytes,
            state: Mutex::new(CacheInner {
                lru: LruCache::unbounded(),
                total_bytes: 0,
            }),
        }
    }

    /// Returns the number of frames currently stored in the cache.
    pub fn cached_frame_count(&self) -> usize {
        self.state.lock().lru.len()
    }

    /// Returns the total pixel-buffer bytes currently stored in the cache.
    pub fn cached_bytes(&self) -> usize {
        self.state.lock().total_bytes
    }

    /// Explicitly clear all cached frames.
    pub fn clear(&self) {
        let mut guard = self.state.lock();
        guard.lru.clear();
        guard.total_bytes = 0;
    }
}

impl VideoProvider for VideoProviderCache {
    fn get_frame(&self, n: i32) -> Result<VideoFrame> {
        if self.max_cache_bytes == 0 {
            return self.master.get_frame(n);
        }
        // The async preview worker and an explicit snapshot can request the
        // same frame concurrently. Coalesce the miss before moving the pipe.
        let mut guard = self.state.lock();
        if let Some(hit) = guard.lru.get(&n) {
            return Ok(hit.clone());
        }
        let frame = self.master.get_frame(n)?;
        let frame_size = frame.data.len();

        // Evict LRU entries until adding `frame_size` fits within `max_cache_bytes`
        // or the cache becomes empty (allowing a single oversized frame to be cached alone).
        while !guard.lru.is_empty()
            && guard.total_bytes.saturating_add(frame_size) > self.max_cache_bytes
        {
            if let Some((_, evicted)) = guard.lru.pop_lru() {
                guard.total_bytes = guard.total_bytes.saturating_sub(evicted.data.len());
            } else {
                break;
            }
        }

        if let Some(prev) = guard.lru.put(n, frame.clone()) {
            guard.total_bytes = guard.total_bytes.saturating_sub(prev.data.len());
        }
        guard.total_bytes = guard.total_bytes.saturating_add(frame_size);

        Ok(frame)
    }

    fn set_color_space(&self, cs: HeaderColorspace) -> Result<()> {
        self.clear();
        self.master.set_color_space(cs)
    }

    fn frame_count(&self) -> i32 {
        self.master.frame_count()
    }

    fn width(&self) -> u32 {
        self.master.width()
    }

    fn height(&self) -> u32 {
        self.master.height()
    }

    fn dar(&self) -> f64 {
        self.master.dar()
    }

    fn fps(&self) -> Framerate {
        self.master.fps()
    }

    fn keyframes(&self) -> Vec<i32> {
        self.master.keyframes()
    }

    fn color_space(&self) -> HeaderColorspace {
        self.master.color_space()
    }

    fn real_color_space(&self) -> HeaderColorspace {
        self.master.real_color_space()
    }

    fn has_audio(&self) -> bool {
        self.master.has_audio()
    }

    fn decoder_name(&self) -> &str {
        self.master.decoder_name()
    }

    fn should_set_video_properties(&self) -> bool {
        self.master.should_set_video_properties()
    }

    fn is_hdr(&self) -> bool {
        self.master.is_hdr()
    }

    fn wants_caching(&self) -> bool {
        false
    }

    fn warnings(&self) -> Vec<String> {
        self.master.warnings()
    }

    fn color_space_info(&self) -> ColorSpaceInfo {
        self.master.color_space_info()
    }
}

#[cfg(all(test, target_os = "linux"))]
mod ffmpeg_playback {
    use super::*;
    use std::time::Instant;

    #[test]
    fn open_gop_hevc_seeks_preserve_presentation_order() {
        if std::env::var_os("GITHUB_ACTIONS").is_none()
            && decoder_command("ffmpeg").arg("-version").output().is_err() {
            return;
        }
        let dir=tempfile::tempdir().unwrap();
        let clip=dir.path().join("open-gop.mp4");
        assert!(decoder_command("ffmpeg").args(["-nostdin","-v","error","-f","lavfi","-i",
            "testsrc2=size=256x144:rate=24","-frames:v","64","-codec:v","libx265","-preset","ultrafast",
            "-pix_fmt","yuv420p10le","-x265-params","pools=2:frame-threads=1:keyint=4:open-gop=1:log-level=error",
            "-bsf:v","hevc_metadata=colour_primaries=1:transfer_characteristics=1:matrix_coefficients=1",
            "-tag:v","hvc1"]).arg(&clip).status().unwrap().success());
        let reference=decoder_command("ffmpeg").args(["-v","error","-i"]).arg(&clip)
            .args(["-fps_mode","passthrough","-pix_fmt","bgra","-f","rawvideo","pipe:1"]).output().unwrap();
        let bytes=256*144*4;
        assert!(reference.status.success());
        assert_eq!(reference.stdout.len(),64*bytes);
        let decoder=FfmpegVideoProvider::open(clip,HeaderColorspace::None).unwrap();
        // Exercise cold seeks without an LRU hiding off-by-one errors.
        for n in [1,6,1,25,46,30,2,63] {
            let actual=decoder.get_frame(n).unwrap();
            let offset=n as usize*bytes;
            assert!(actual.data==reference.stdout[offset..offset+bytes],"HEVC mismatch at frame {n}");
        }
    }

    #[test]
    fn continuous_decoder_matches_reference_across_steps_skips_and_backward_seek() {
        if std::env::var_os("GITHUB_ACTIONS").is_none()
            && decoder_command("ffmpeg").arg("-version").output().is_err() {
            eprintln!("No local FFmpeg, exercised on the Linux CI runner");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("字幕 playback.mp4");
        let make = decoder_command("ffmpeg").args(["-v","error","-f","lavfi","-i",
            "testsrc2=size=320x180:rate=24000/1001","-frames:v","48","-c:v","libx264","-g","24"])
            .arg(&path).status().unwrap();
        assert!(make.success());
        let reference = decoder_command("ffmpeg").args(["-v","error","-i"]).arg(&path)
            .args(["-pix_fmt","bgra","-f","rawvideo","pipe:1"]).output().unwrap();
        assert!(reference.status.success());
        let p = Arc::new(FfmpegVideoProvider::open(&path, HeaderColorspace::None).unwrap());
        let cached = VideoProviderCache::new(p.clone(), 4);
        let check = |n: i32| {
            let frame = cached.get_frame(n).unwrap();
            let bytes = 320*180*4;
            let start = n as usize * bytes;
            assert!(frame.data == reference.stdout[start..start+bytes], "wrong pixels at frame {n}");
            p.decoder.lock().as_ref().unwrap().child.id()
        };
        let pid = check(0);
        let start = Instant::now();
        for n in 1..=25 { assert_eq!(check(n),pid); }
        let elapsed = start.elapsed();
        assert_eq!(check(27),pid);
        assert_eq!(check(24),pid); // LRU hit
        assert_eq!(check(28),pid);
        let after_seek = check(4); // no longer cached
        assert_eq!(check(5),after_seek);
        check(47);
        println!("FFmpeg 320x180, 25 frames in {elapsed:?}, one decoder, pixel matches through frame 47");
    }
}
