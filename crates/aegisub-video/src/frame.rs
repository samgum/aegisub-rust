//! Video frame container (BGRA8) and color space / HDR metadata types.
//!
//! Cross-platform across Windows, macOS, Linux, and Android.

use std::fs::File;
use std::io::BufWriter;
use std::path::Path;

use aegisub_core::{HeaderColorspace, YCbCrMatrix, YCbCrRange};
use serde::{Deserialize, Serialize};

use crate::{Result, VideoError};

/// A decoded video frame stored in BGRA8 pixel order (`[B, G, R, A]` per pixel).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct VideoFrame {
    /// Raw BGRA8 pixel buffer.
    pub data: Vec<u8>,
    /// Frame width in pixels.
    pub width: u32,
    /// Frame height in pixels.
    pub height: u32,
    /// Row stride in bytes (at least `width * 4`).
    pub pitch: usize,
    /// `true` if row 0 in `data` corresponds to the bottom of the image.
    pub flipped: bool,
}

impl VideoFrame {
    /// Allocate a zero-initialized BGRA8 frame with tight stride (`width * 4`).
    pub fn new(width: u32, height: u32) -> Self {
        let pitch = (width as usize).saturating_mul(4);
        let size = pitch.saturating_mul(height as usize);
        Self {
            data: vec![0; size],
            width,
            height,
            pitch,
            flipped: false,
        }
    }

    /// Create a solid-color BGRA8 frame from RGBA channel values.
    pub fn new_solid(width: u32, height: u32, r: u8, g: u8, b: u8, a: u8) -> Self {
        let pitch = (width as usize).saturating_mul(4);
        let pixel_count = (width as usize).saturating_mul(height as usize);
        let mut data = Vec::with_capacity(pixel_count * 4);
        for _ in 0..pixel_count {
            data.push(b);
            data.push(g);
            data.push(r);
            data.push(a);
        }
        Self {
            data,
            width,
            height,
            pitch,
            flipped: false,
        }
    }

    /// Create a blank frame filled with either `255` (white) or `0` (black).
    pub fn new_blank(width: u32, height: u32, white: bool) -> Self {
        let pitch = (width as usize).saturating_mul(4);
        let size = pitch.saturating_mul(height as usize);
        Self {
            data: vec![if white { 255 } else { 0 }; size],
            width,
            height,
            pitch,
            flipped: false,
        }
    }

    /// Returns the total byte size of the backing pixel buffer.
    #[inline]
    pub fn byte_len(&self) -> usize {
        self.data.len()
    }

    /// Returns `true` if the frame has zero width or zero height.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.width == 0 || self.height == 0 || self.data.is_empty()
    }

    /// Read the row slice for logical top-down row `y`.
    #[inline]
    fn row_slice(&self, y: usize) -> Option<&[u8]> {
        let h = self.height as usize;
        if y >= h {
            return None;
        }
        let src_y = if self.flipped { h - 1 - y } else { y };
        let start = src_y.checked_mul(self.pitch)?;
        let row_bytes = (self.width as usize).checked_mul(4)?;
        let end = start.checked_add(row_bytes)?;
        self.data.get(start..end)
    }

    /// Convert this BGRA8 frame into a tightly packed top-down RGBA8 byte vector.
    ///
    /// Honors both `self.pitch` and `self.flipped`.
    pub fn to_rgba(&self) -> Vec<u8> {
        let w = self.width as usize;
        let h = self.height as usize;
        let mut out = vec![0u8; w.saturating_mul(h).saturating_mul(4)];
        if w == 0 || h == 0 {
            return out;
        }

        let row_bytes = w * 4;
        for y in 0..h {
            if let Some(src_row) = self.row_slice(y) {
                let dst_row = &mut out[y * row_bytes..(y + 1) * row_bytes];
                for x in 0..w {
                    let i = x * 4;
                    dst_row[i] = src_row[i + 2]; // R
                    dst_row[i + 1] = src_row[i + 1]; // G
                    dst_row[i + 2] = src_row[i]; // B
                    dst_row[i + 3] = src_row[i + 3]; // A
                }
            }
        }
        out
    }

    /// Encode this frame as an 8-bit RGBA PNG into an in-memory buffer.
    pub fn encode_png(&self) -> Result<Vec<u8>> {
        if self.width == 0 || self.height == 0 {
            return Err(VideoError::InvalidParameter(
                "Cannot encode empty video frame as PNG".into(),
            ));
        }
        let rgba = self.to_rgba();
        let mut buf = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut buf, self.width, self.height);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder.write_header()?;
            writer.write_image_data(&rgba)?;
        }
        Ok(buf)
    }

    /// Save this frame to disk as an 8-bit RGBA PNG file.
    pub fn save_png<P: AsRef<Path>>(&self, path: P) -> Result<()> {
        if self.width == 0 || self.height == 0 {
            return Err(VideoError::InvalidParameter(
                "Cannot save empty video frame as PNG".into(),
            ));
        }
        let rgba = self.to_rgba();
        let file = File::create(path)?;
        let bw = BufWriter::new(file);
        let mut encoder = png::Encoder::new(bw, self.width, self.height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header()?;
        writer.write_image_data(&rgba)?;
        Ok(())
    }

    /// Extract unpremultiplied subtitle BGRA8 color and alpha from a pair of frames
    /// where subtitles were composited over a black background (`black`) and a white
    /// background (`white`).
    ///
    /// Faithful port of `AsyncVideoProvider::GetSubtitles` in upstream Aegisub.
    pub fn extract_alpha_from_bw(black: &VideoFrame, white: &VideoFrame) -> Result<VideoFrame> {
        if black.width != white.width || black.height != white.height {
            return Err(VideoError::InvalidParameter(format!(
                "Black ({}x{}) and white ({}x{}) frames have mismatched dimensions",
                black.width, black.height, white.width, white.height
            )));
        }

        let w = black.width as usize;
        let h = black.height as usize;
        let mut result = VideoFrame::new(black.width, black.height);
        if w == 0 || h == 0 {
            return Ok(result);
        }

        let row_bytes = w * 4;
        for y in 0..h {
            let b_row = black.row_slice(y).ok_or_else(|| {
                VideoError::InvalidParameter("Black frame buffer is smaller than dimensions".into())
            })?;
            let w_row = white.row_slice(y).ok_or_else(|| {
                VideoError::InvalidParameter("White frame buffer is smaller than dimensions".into())
            })?;
            let dst_row = &mut result.data[y * row_bytes..(y + 1) * row_bytes];

            for x in 0..w {
                let i = x * 4;
                let alpha = (255_i32 - (w_row[i] as i32 - b_row[i] as i32)).clamp(0, 255);
                if alpha == 0 {
                    dst_row[i] = 0;
                    dst_row[i + 1] = 0;
                    dst_row[i + 2] = 0;
                    dst_row[i + 3] = 0;
                } else {
                    let af = alpha as f64 / 255.0;
                    dst_row[i] = (b_row[i] as f64 / af).clamp(0.0, 255.0) as u8;
                    dst_row[i + 1] = (b_row[i + 1] as f64 / af).clamp(0.0, 255.0) as u8;
                    dst_row[i + 2] = (b_row[i + 2] as f64 / af).clamp(0.0, 255.0) as u8;
                    dst_row[i + 3] = alpha as u8;
                }
            }
        }

        Ok(result)
    }
}

/// Complete H.273 / HDR / Dolby Vision color metadata for a video stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ColorSpaceInfo {
    /// YCbCr matrix coefficients (H.273 `AVColorSpace`).
    pub matrix: YCbCrMatrix,
    /// Sample range (limited MPEG vs full JPEG).
    pub range: YCbCrRange,
    /// H.273 / `AVColorTransferCharacteristic` (1 = BT.709, 16 = PQ ST 2084, 18 = HLG).
    pub transfer: i32,
    /// H.273 / `AVColorPrimaries` (1 = BT.709, 9 = BT.2020, 11 = DCI-P3, 12 = Display-P3).
    pub primaries: i32,
    /// Max Content Light Level in nits (`0` when unavailable).
    pub max_cll: i32,
    /// `true` when Dolby Vision RPU metadata is present in the stream.
    pub has_dolby_vision: bool,
    /// `true` when the stream uses Dolby Vision Profile 5 IPT/ICtCp encoding.
    pub is_dv_ipt: bool,
}

impl Default for ColorSpaceInfo {
    fn default() -> Self {
        Self {
            matrix: YCbCrMatrix::Unspecified,
            range: YCbCrRange::Unspecified,
            transfer: 2,  // Unspecified
            primaries: 2, // Unspecified
            max_cll: 0,
            has_dolby_vision: false,
            is_dv_ipt: false,
        }
    }
}

impl ColorSpaceInfo {
    /// Returns `true` if the stream uses HDR transfer (PQ/HLG), WCG primaries
    /// (BT.2020 / DCI-P3 / Display-P3), or Dolby Vision RPU metadata.
    ///
    /// Matches upstream `IsHDRFrame` in `video_provider_ffmpegsource.cpp`.
    pub const fn is_hdr_or_wcg(&self) -> bool {
        matches!(self.transfer, 16 | 18)
            || matches!(self.primaries, 9 | 11 | 12)
            || self.has_dolby_vision
            || self.is_dv_ipt
    }

    /// Convert the matrix and range fields to an ASS `HeaderColorspace`.
    pub const fn to_header_colorspace(&self) -> HeaderColorspace {
        HeaderColorspace::new(self.matrix, self.range)
    }
}
