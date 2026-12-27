//! Preview-grade 16-bit BT.2100 HDR10 (PQ) / HLG to SDR CPU tonemapper.
//!
//! Exact 100% mathematical port of upstream `src/hdr_tonemap.h` and HDR/Dolby Vision
//! policy helpers from `src/video_provider_ffmpegsource.cpp`.

use aegisub_core::YCbCrMatrix;

use crate::frame::{ColorSpaceInfo, VideoFrame};
use crate::{Result, VideoError};

/// SMPTE ST 2084 (Perceptual Quantizer / HDR10) H.273 transfer characteristic ID.
pub const TRANSFER_PQ: i32 = 16;

/// ARIB STD-B67 (Hybrid Log-Gamma) H.273 transfer characteristic ID.
pub const TRANSFER_HLG: i32 = 18;

/// ITU-R BT.2020 color primaries ID.
pub const PRIMARIES_BT2020: i32 = 9;

/// Number of entries in the 16-bit EOTF and sRGB code lookup tables.
pub const LUT_SIZE: usize = 65536;

/// Number of entries in the HLG 1000-nit OOTF scaling lookup table.
pub const HLG_LUT_SIZE: usize = 4097;

/// Maximum preview width for 4K+ HDR downscaling cap.
pub const HDR_PREVIEW_MAX_WIDTH: u32 = 1920;

const BAYER_8X8: [[u8; 8]; 8] = [
    [0, 48, 12, 60, 3, 51, 15, 63],
    [32, 16, 44, 28, 35, 19, 47, 31],
    [8, 56, 4, 52, 11, 59, 7, 55],
    [40, 24, 36, 20, 43, 27, 39, 23],
    [2, 50, 14, 62, 1, 49, 13, 61],
    [34, 18, 46, 30, 33, 17, 45, 29],
    [10, 58, 6, 54, 9, 57, 5, 53],
    [42, 26, 38, 22, 41, 25, 37, 21],
];

/// Returns `true` when the H.273 transfer characteristic indicates an HDR10 (PQ) or HLG source.
#[inline]
pub const fn is_hdr_source(transfer: i32, _primaries: i32) -> bool {
    transfer == TRANSFER_PQ || transfer == TRANSFER_HLG
}

/// Returns `true` if the H.273 color space matrix ID can be safely decoded by standard
/// matrix conversion (excludes ICtCp / IPT_C2 / unknown nonlinear matrices).
#[inline]
pub const fn is_supported_input_matrix(matrix_id: i32) -> bool {
    matches!(matrix_id, 0 | 1 | 4 | 5 | 6 | 7 | 9 | 10)
}

/// Compute preview dimensions applying the 4K HDR downscale cap.
///
/// If `is_hdr && width > 1920`, scales down to `1920 x max(2, even_h)` so preview
/// tonemapping and upload remain responsive.
pub fn hdr_preview_dimensions(width: u32, height: u32, is_hdr: bool) -> (u32, u32) {
    if is_hdr && width > HDR_PREVIEW_MAX_WIDTH {
        let scale = HDR_PREVIEW_MAX_WIDTH as f64 / width as f64;
        let scaled_h = (height as f64 * scale) as u32;
        let even_h = (scaled_h & !1).max(2);
        (HDR_PREVIEW_MAX_WIDTH, even_h)
    } else {
        (width, height)
    }
}

/// Policy decision for handling Dolby Vision metadata during preview playback.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DolbyVisionAction {
    /// Not a Dolby Vision stream (normal SDR or standard HDR10/HLG handling).
    None,
    /// Dolby Vision Profile 7/8 with a standard PQ/HLG base layer: apply CPU tonemapping
    /// to the base layer and emit an informational warning that RPU reshaping is not applied.
    BaseLayerTonemap,
    /// Dolby Vision Profile 5 (IPT/ICtCp) or DV without a usable PQ/HLG base layer:
    /// disable CPU tonemapping and warn that preview colors are unreliable.
    UnsupportedIptWarning,
}

/// Decide how to handle Dolby Vision metadata given [`ColorSpaceInfo`].
pub fn dolby_vision_action(info: &ColorSpaceInfo) -> DolbyVisionAction {
    let matrix_id = info.matrix as u8 as i32;
    let is_ipt = info.is_dv_ipt || matches!(info.matrix, YCbCrMatrix::ICtCp);
    if is_ipt {
        return DolbyVisionAction::UnsupportedIptWarning;
    }
    if !info.has_dolby_vision {
        return DolbyVisionAction::None;
    }

    let resolved_matrix = if info.matrix == YCbCrMatrix::Unspecified {
        YCbCrMatrix::Bt709 as u8 as i32
    } else {
        matrix_id
    };

    if is_hdr_source(info.transfer, info.primaries) && is_supported_input_matrix(resolved_matrix) {
        DolbyVisionAction::BaseLayerTonemap
    } else {
        DolbyVisionAction::UnsupportedIptWarning
    }
}

/// 16-bit CPU HDR10 (PQ) / HLG to SDR BGRA8 tonemapper with precomputed lookup tables.
#[derive(Debug, Clone)]
pub struct HdrTonemap {
    transfer: i32,
    convert_bt2020: bool,
    bt2020_matrix: bool,
    limited_range: bool,
    source_peak_nits: f32,
    eotf: Box<[f32; LUT_SIZE]>,
    srgb_codes: Box<[f32; LUT_SIZE]>,
    hlg_scale: Box<[f32; HLG_LUT_SIZE]>,
}

impl Default for HdrTonemap {
    fn default() -> Self {
        Self::new(TRANSFER_PQ, true, 0, true, true)
    }
}

impl HdrTonemap {
    /// Construct a tonemapper matching upstream `HDRTonemap::ToneMapper`.
    ///
    /// - `transfer`: [`TRANSFER_PQ`] (16) or [`TRANSFER_HLG`] (18).
    /// - `convert_bt2020`: apply linear-domain BT.2020 -> BT.709 primaries conversion.
    /// - `max_cll`: content light level in nits (used for PQ when in `[203, 10000]`, else `1000`).
    /// - `bt2020_matrix`: `true` for BT.2020 NCL YCbCr weights, `false` for BT.709 weights.
    /// - `limited_range`: `true` for video/MPEG limited range, `false` for full range.
    pub fn new(
        transfer: i32,
        convert_bt2020: bool,
        max_cll: i32,
        bt2020_matrix: bool,
        limited_range: bool,
    ) -> Self {
        // Content-light metadata is frequently absent or malformed. PQ is absolute-light
        // content so a trustworthy MaxCLL in [203, 10000] defines the highlight shoulder;
        // HLG always uses the nominal BT.2100 1000-nit OOTF.
        let source_peak_nits = if transfer == TRANSFER_PQ && (203..=10000).contains(&max_cll) {
            max_cll as f32
        } else {
            1000.0
        };

        let mut eotf = vec![0.0_f32; LUT_SIZE].into_boxed_slice();
        let mut srgb_codes = vec![0.0_f32; LUT_SIZE].into_boxed_slice();
        for i in 0..LUT_SIZE {
            let code = i as f32 / (LUT_SIZE - 1) as f32;
            eotf[i] = if transfer == TRANSFER_HLG {
                Self::hlg_inverse_oetf(code)
            } else {
                Self::pq_eotf(code)
            };
            srgb_codes[i] = 255.0 * Self::srgb_oetf(code);
        }

        let mut hlg_scale = vec![0.0_f32; HLG_LUT_SIZE].into_boxed_slice();
        for (i, slot) in hlg_scale.iter_mut().enumerate() {
            let luma = i as f32 / (HLG_LUT_SIZE - 1) as f32;
            // BT.2100 HLG system gamma for a nominal 1000-nit display is 1.2 (gamma - 1 = 0.2).
            *slot = 1000.0 * luma.powf(0.2);
        }

        let eotf: Box<[f32; LUT_SIZE]> = eotf.try_into().expect("LUT_SIZE matches");
        let srgb_codes: Box<[f32; LUT_SIZE]> = srgb_codes.try_into().expect("LUT_SIZE matches");
        let hlg_scale: Box<[f32; HLG_LUT_SIZE]> =
            hlg_scale.try_into().expect("HLG_LUT_SIZE matches");

        Self {
            transfer,
            convert_bt2020,
            bt2020_matrix,
            limited_range,
            source_peak_nits,
            eotf,
            srgb_codes,
            hlg_scale,
        }
    }

    /// Returns the configured transfer characteristic (`16` PQ or `18` HLG).
    #[inline]
    pub const fn transfer(&self) -> i32 {
        self.transfer
    }

    /// Returns the resolved source peak luminance in nits used for Reinhard highlight mapping.
    #[inline]
    pub const fn source_peak_nits(&self) -> f32 {
        self.source_peak_nits
    }

    /// SMPTE ST 2084 (PQ) electro-optical transfer function: normalized code `[0, 1]` -> nits `[0, 10000]`.
    pub fn pq_eotf(code: f32) -> f32 {
        const M1: f32 = 2610.0 / 16384.0;
        const M2: f32 = 2523.0 / 32.0;
        const C1: f32 = 3424.0 / 4096.0;
        const C2: f32 = 2413.0 / 128.0;
        const C3: f32 = 2392.0 / 128.0;

        let code = code.clamp(0.0, 1.0);
        let p = code.powf(1.0 / M2);
        let numerator = (p - C1).max(0.0);
        10000.0 * (numerator / (C2 - C3 * p)).powf(1.0 / M1)
    }

    /// ARIB STD-B67 (HLG) inverse opto-electronic transfer function: normalized code `[0, 1]` -> scene linear `[0, 1]`.
    pub fn hlg_inverse_oetf(code: f32) -> f32 {
        const A: f32 = 0.17883277;
        const B: f32 = 0.28466892;
        const C: f32 = 0.55991073;

        let code = code.clamp(0.0, 1.0);
        if code <= 0.5 {
            code * code / 3.0
        } else {
            (((code - C) / A).exp() + B) / 12.0
        }
    }

    /// Standard sRGB opto-electronic transfer function: linear `[0, 1]` -> sRGB `[0, 1]`.
    #[inline]
    pub fn srgb_oetf(linear: f32) -> f32 {
        let linear = linear.clamp(0.0, 1.0);
        if linear <= 0.0031308 {
            12.92 * linear
        } else {
            1.055 * linear.powf(1.0 / 2.4) - 0.055
        }
    }

    #[inline]
    fn hlg_scale_for_luma(&self, scene_luma: f32) -> f32 {
        let scene_luma = scene_luma.clamp(0.0, 1.0);
        let pos = scene_luma * (HLG_LUT_SIZE - 1) as f32;
        let lo = pos as usize;
        let hi = (lo + 1).min(HLG_LUT_SIZE - 1);
        let fraction = pos - lo as f32;
        self.hlg_scale[lo] + (self.hlg_scale[hi] - self.hlg_scale[lo]) * fraction
    }

    #[inline]
    fn compress_gamut(luma: f32, r: &mut f32, g: &mut f32, b: &mut f32) {
        let luma = luma.clamp(0.0, 1.0);
        let mut amount = 1.0_f32;
        for channel in [*r, *g, *b] {
            if channel < 0.0 && channel < luma {
                amount = amount.min(luma / (luma - channel));
            } else if channel > 1.0 && channel > luma {
                amount = amount.min((1.0 - luma) / (channel - luma));
            }
        }
        *r = luma + amount * (*r - luma);
        *g = luma + amount * (*g - luma);
        *b = luma + amount * (*b - luma);
    }

    /// Linear-domain BT.2020 -> BT.709 3x3 primaries conversion matrix.
    #[inline]
    fn apply_gamut(r: &mut f32, g: &mut f32, b: &mut f32) {
        let nr = 1.660491 * *r - 0.587641 * *g - 0.072850 * *b;
        let ng = -0.124550 * *r + 1.132900 * *g - 0.008349 * *b;
        let nb = -0.018151 * *r - 0.100579 * *g + 1.118730 * *b;
        *r = nr;
        *g = ng;
        *b = nb;
    }

    #[inline]
    fn tone_map_luma(&self, nits: f32) -> f32 {
        if nits <= 0.0 {
            return 0.0;
        }
        const REFERENCE_WHITE: f32 = 203.0;
        let x = nits / REFERENCE_WHITE;
        let white = self.source_peak_nits / REFERENCE_WHITE;
        x * (1.0 + x / (white * white)) / (1.0 + x)
    }

    #[inline]
    fn expand_luma(&self, v: u16) -> f32 {
        if self.limited_range {
            ((v as f32 - 4096.0) * (1.0 / 56064.0)).clamp(0.0, 1.0)
        } else {
            v as f32 * (1.0 / 65535.0)
        }
    }

    #[inline]
    fn expand_chroma(&self, v: u16) -> f32 {
        let range = if self.limited_range {
            57344.0
        } else {
            65535.0
        };
        ((v as f32 - 32768.0) / range).clamp(-0.5, 0.5)
    }

    #[inline]
    fn transfer_code(value: f32) -> u16 {
        (value.clamp(0.0, 1.0) * (LUT_SIZE - 1) as f32 + 0.5) as u16
    }

    #[inline]
    fn read_le16(bytes: &[u8]) -> u16 {
        u16::from_le_bytes([bytes[0], bytes[1]])
    }

    /// Encode a linear `[0, 1]` SDR channel value to 8-bit sRGB using exact 8x8 Bayer ordered dithering.
    #[inline]
    pub fn encode_linear(&self, linear: f32, x: usize, y: usize) -> u8 {
        let linear = linear.clamp(0.0, 1.0);
        let index = (linear * (LUT_SIZE - 1) as f32 + 0.5) as usize;
        let dither = (BAYER_8X8[y & 7][x & 7] as f32 + 0.5) / 64.0 - 0.5;
        (self.srgb_codes[index] + dither + 0.5)
            .floor()
            .clamp(0.0, 255.0) as u8
    }

    /// Tonemap a single 16-bit transfer-encoded RGB pixel to `(b8, g8, r8)`.
    #[inline]
    pub fn tone_map_pixel(&self, r16: u16, g16: u16, b16: u16, x: usize, y: usize) -> (u8, u8, u8) {
        let mut r = self.eotf[r16 as usize];
        let mut g = self.eotf[g16 as usize];
        let mut b = self.eotf[b16 as usize];

        if self.transfer == TRANSFER_HLG {
            let scene_luma = 0.2627 * r + 0.6780 * g + 0.0593 * b;
            let scale = self.hlg_scale_for_luma(scene_luma);
            r *= scale;
            g *= scale;
            b *= scale;
        }

        if self.convert_bt2020 {
            Self::apply_gamut(&mut r, &mut g, &mut b);
        }

        let luma_nits = (0.2126 * r + 0.7152 * g + 0.0722 * b).max(0.0);
        let mapped_luma = self.tone_map_luma(luma_nits);
        if luma_nits > 1e-8 {
            let scale = mapped_luma / luma_nits;
            r *= scale;
            g *= scale;
            b *= scale;
        } else {
            r = 0.0;
            g = 0.0;
            b = 0.0;
        }

        Self::compress_gamut(mapped_luma, &mut r, &mut g, &mut b);
        let r8 = self.encode_linear(r, x, y);
        let g8 = self.encode_linear(g, x, y);
        let b8 = self.encode_linear(b, x, y);
        (b8, g8, r8)
    }

    /// Tonemap a single 16-bit transfer-encoded YCbCr pixel (BT.2020 NCL or BT.709) to `(b8, g8, r8)`.
    #[inline]
    pub fn tone_map_yuv_pixel(
        &self,
        y16: u16,
        cb16: u16,
        cr16: u16,
        x: usize,
        y: usize,
    ) -> (u8, u8, u8) {
        let luma = self.expand_luma(y16);
        let u = self.expand_chroma(cb16);
        let v = self.expand_chroma(cr16);

        let (r, g, b) = if self.bt2020_matrix {
            (
                luma + 1.474600 * v,
                luma - 0.164553 * u - 0.571353 * v,
                luma + 1.881400 * u,
            )
        } else {
            (
                luma + 1.574800 * v,
                luma - 0.187324 * u - 0.468124 * v,
                luma + 1.855600 * u,
            )
        };

        self.tone_map_pixel(
            Self::transfer_code(r),
            Self::transfer_code(g),
            Self::transfer_code(b),
            x,
            y,
        )
    }

    /// Tonemap a strided 16-bit planar `YUV444P16LE` image into a strided BGRA8 buffer.
    ///
    /// Supports independent plane strides, including negative strides (pass `*_offset` pointing
    /// to row 0, e.g. the last row when `*_stride < 0`).
    #[allow(clippy::too_many_arguments)]
    pub fn tone_map_yuv444p16_to_bgra8(
        &self,
        y_plane: &[u8],
        y_offset: usize,
        y_stride: isize,
        u_plane: &[u8],
        u_offset: usize,
        u_stride: isize,
        v_plane: &[u8],
        v_offset: usize,
        v_stride: isize,
        destination: &mut [u8],
        destination_stride: usize,
        width: usize,
        height: usize,
    ) {
        for y in 0..height {
            let y_row_start = (y_offset as isize + y as isize * y_stride) as usize;
            let u_row_start = (u_offset as isize + y as isize * u_stride) as usize;
            let v_row_start = (v_offset as isize + y as isize * v_stride) as usize;
            let dst_row_start = y * destination_stride;

            let src_y = &y_plane[y_row_start..y_row_start + width * 2];
            let src_u = &u_plane[u_row_start..u_row_start + width * 2];
            let src_v = &v_plane[v_row_start..v_row_start + width * 2];
            let dst = &mut destination[dst_row_start..dst_row_start + width * 4];

            for x in 0..width {
                let (b, g, r) = self.tone_map_yuv_pixel(
                    Self::read_le16(&src_y[2 * x..2 * x + 2]),
                    Self::read_le16(&src_u[2 * x..2 * x + 2]),
                    Self::read_le16(&src_v[2 * x..2 * x + 2]),
                    x,
                    y,
                );
                let out = 4 * x;
                dst[out] = b;
                dst[out + 1] = g;
                dst[out + 2] = r;
                dst[out + 3] = 255;
            }
        }
    }

    /// Convenience helper for tightly packed contiguous `yuv444p16le` frames (e.g., from FFmpeg pipe).
    pub fn tone_map_yuv444p16_contiguous(
        &self,
        yuv_bytes: &[u8],
        width: u32,
        height: u32,
    ) -> Result<VideoFrame> {
        let w = width as usize;
        let h = height as usize;
        let plane_bytes = w
            .checked_mul(h)
            .and_then(|px| px.checked_mul(2))
            .ok_or_else(|| VideoError::DecodeError("YUV444P16 plane size overflow".into()))?;
        let total = plane_bytes
            .checked_mul(3)
            .ok_or_else(|| VideoError::DecodeError("YUV444P16 frame size overflow".into()))?;
        if yuv_bytes.len() < total {
            return Err(VideoError::DecodeError(format!(
                "Truncated YUV444P16 frame: expected {} bytes, got {}",
                total,
                yuv_bytes.len()
            )));
        }

        let mut frame = VideoFrame::new(width, height);
        let stride = (w * 2) as isize;
        let y_plane = &yuv_bytes[0..plane_bytes];
        let u_plane = &yuv_bytes[plane_bytes..plane_bytes * 2];
        let v_plane = &yuv_bytes[plane_bytes * 2..plane_bytes * 3];

        self.tone_map_yuv444p16_to_bgra8(
            y_plane,
            0,
            stride,
            u_plane,
            0,
            stride,
            v_plane,
            0,
            stride,
            &mut frame.data,
            frame.pitch,
            w,
            h,
        );
        Ok(frame)
    }

    /// Tonemap a strided packed 16-bit `RGB48LE` fallback image into a strided BGRA8 buffer.
    ///
    /// Supports both positive and negative `source_stride` (pass `source_offset` pointing to row 0).
    #[allow(clippy::too_many_arguments)]
    pub fn tone_map_rgb48_to_bgra8(
        &self,
        source: &[u8],
        source_offset: usize,
        source_stride: isize,
        destination: &mut [u8],
        destination_stride: usize,
        width: usize,
        height: usize,
    ) {
        for y in 0..height {
            let src_row_start = (source_offset as isize + y as isize * source_stride) as usize;
            let dst_row_start = y * destination_stride;
            let src = &source[src_row_start..src_row_start + width * 6];
            let dst = &mut destination[dst_row_start..dst_row_start + width * 4];

            for x in 0..width {
                let s = 6 * x;
                let (b, g, r) = self.tone_map_pixel(
                    Self::read_le16(&src[s..s + 2]),
                    Self::read_le16(&src[s + 2..s + 4]),
                    Self::read_le16(&src[s + 4..s + 6]),
                    x,
                    y,
                );
                let d = 4 * x;
                dst[d] = b;
                dst[d + 1] = g;
                dst[d + 2] = r;
                dst[d + 3] = 255;
            }
        }
    }
}
