//! H.273 YCbCr color matrix/range definitions, ASS header resolution, and RGB<->YCbCr conversion.
//!
//! Faithful port of `libaegisub/common/ycbcr.cpp` and `libaegisub/common/ycbcr_conv.cpp`.

use serde::{Deserialize, Serialize};

use crate::color::Color;
use crate::{Error, Result};

/// H.273 / FFmpeg `AVColorSpace` color matrix identifiers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum YCbCrMatrix {
    Rgb = 0,
    Bt709 = 1,
    Unspecified = 2,
    Fcc = 4,
    Bt470Bg = 5,
    Smpte170M = 6,
    Smpte240M = 7,
    YCoCg = 8,
    Bt2020Ncl = 9,
    Bt2020Cl = 10,
    Smpte2085 = 11,
    ChromaticityDerivedNcl = 12,
    ChromaticityDerivedCl = 13,
    ICtCp = 14,
}

impl YCbCrMatrix {
    /// Human-readable matrix name matching upstream `matrix_to_string`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Rgb => "RGB",
            Self::Bt709 => "BT.709",
            Self::Unspecified => "Unspecified",
            Self::Fcc => "FCC",
            Self::Bt470Bg => "BT.470-BG",
            Self::Smpte170M => "SMPTE ST 170M",
            Self::Smpte240M => "SMPTE ST 240M",
            Self::YCoCg => "YCoCg",
            Self::Bt2020Ncl => "BT.2020 NCL",
            Self::Bt2020Cl => "BT.2020 CL",
            Self::Smpte2085 => "SMPTE 2085",
            Self::ChromaticityDerivedNcl => "Chromaticity-derived NCL",
            Self::ChromaticityDerivedCl => "Chromaticity-derived CL",
            Self::ICtCp => "ICtCp",
        }
    }
}

/// H.273 / FFmpeg `AVColorRange` color range identifiers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum YCbCrRange {
    Unspecified = 0,
    /// TV / Limited range (16..235 luma, 16..240 chroma).
    Mpeg = 1,
    /// PC / Full range (0..255).
    Jpeg = 2,
}

impl YCbCrRange {
    /// Human-readable range name matching upstream `range_to_string`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Unspecified => "Unspecified",
            Self::Mpeg => "Limited",
            Self::Jpeg => "Full",
        }
    }
}

/// All valid ASS `YCbCr Matrix` header string values.
pub const VALID_HEADER_STRINGS: &[&str] = &[
    "None", "TV.601", "PC.601", "TV.709", "PC.709", "TV.FCC", "PC.FCC", "TV.240M", "PC.240M",
];

/// Parsed value of a subtitle file's `YCbCr Matrix` header.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum HeaderColorspace {
    /// Missing / empty header.
    Missing,
    /// Unrecognized / invalid header string.
    Invalid,
    /// Explicitly `"None"`.
    None,
    /// Explicit matrix + range pair (note `Bt470Bg` is normalized to `Smpte170M`).
    Colorspace {
        matrix: YCbCrMatrix,
        range: YCbCrRange,
    },
}

impl HeaderColorspace {
    /// Construct a `Colorspace` variant, unifying `Bt470Bg` with `Smpte170M` like upstream.
    pub const fn new(matrix: YCbCrMatrix, range: YCbCrRange) -> Self {
        let normalized = match matrix {
            YCbCrMatrix::Bt470Bg => YCbCrMatrix::Smpte170M,
            other => other,
        };
        Self::Colorspace {
            matrix: normalized,
            range,
        }
    }

    /// Parse an ASS `YCbCr Matrix` header string.
    pub fn parse(header: &str) -> Self {
        let lower = header.trim().to_ascii_lowercase();
        if lower.is_empty() {
            return Self::Missing;
        }
        if lower == "none" {
            return Self::None;
        }

        let parts: Vec<&str> = lower.split('.').collect();
        if parts.len() != 2 {
            return Self::Invalid;
        }

        let range = match parts[0] {
            "tv" => YCbCrRange::Mpeg,
            "pc" => YCbCrRange::Jpeg,
            _ => return Self::Invalid,
        };
        let matrix = match parts[1] {
            "709" => YCbCrMatrix::Bt709,
            "601" => YCbCrMatrix::Smpte170M,
            "fcc" => YCbCrMatrix::Fcc,
            "240m" => YCbCrMatrix::Smpte240M,
            _ => return Self::Invalid,
        };

        Self::Colorspace { matrix, range }
    }

    /// Convert to canonical ASS header string, or `None` if unrepresentable / invalid.
    pub fn to_header_string(self) -> Option<&'static str> {
        match self {
            Self::Missing => Some(""),
            Self::None => Some("None"),
            Self::Invalid => None,
            Self::Colorspace { matrix, range } => match (range, matrix) {
                (YCbCrRange::Mpeg, YCbCrMatrix::Bt709) => Some("TV.709"),
                (YCbCrRange::Jpeg, YCbCrMatrix::Bt709) => Some("PC.709"),
                (YCbCrRange::Mpeg, YCbCrMatrix::Fcc) => Some("TV.FCC"),
                (YCbCrRange::Jpeg, YCbCrMatrix::Fcc) => Some("PC.FCC"),
                (YCbCrRange::Mpeg, YCbCrMatrix::Bt470Bg | YCbCrMatrix::Smpte170M) => Some("TV.601"),
                (YCbCrRange::Jpeg, YCbCrMatrix::Bt470Bg | YCbCrMatrix::Smpte170M) => Some("PC.601"),
                (YCbCrRange::Mpeg, YCbCrMatrix::Smpte240M) => Some("TV.240M"),
                (YCbCrRange::Jpeg, YCbCrMatrix::Smpte240M) => Some("PC.240M"),
                _ => None,
            },
        }
    }

    /// Returns true if this value can be encoded as a valid ASS `YCbCr Matrix` header.
    pub fn is_valid(self) -> bool {
        self.to_header_string().is_some()
    }

    /// Returns the effective colorspace renderers interpret this header as.
    ///
    /// Invalid or missing headers default to `TV.601` (`Smpte170M`, `Mpeg`).
    pub fn to_effective(self) -> Self {
        if self.is_valid() && !matches!(self, Self::Missing) {
            self
        } else {
            Self::new(YCbCrMatrix::Smpte170M, YCbCrRange::Mpeg)
        }
    }

    /// Returns a valid header best matching this value (including `TV.FCC`, `PC.240M`).
    pub fn to_existing(self) -> Self {
        if self.is_valid() {
            return self;
        }
        if matches!(self, Self::Colorspace { .. }) {
            Self::None
        } else {
            Self::Missing
        }
    }

    /// Returns a libass best-practice header: `601`/`709` with specified range, `Missing` for
    /// `Missing`/`Invalid`, and `None` for all others.
    pub fn to_best_practice(self) -> Self {
        match self {
            Self::Colorspace { matrix, range }
                if matches!(
                    matrix,
                    YCbCrMatrix::Bt709 | YCbCrMatrix::Smpte170M | YCbCrMatrix::Bt470Bg
                ) && range != YCbCrRange::Unspecified =>
            {
                Self::new(matrix, range)
            }
            Self::Missing | Self::Invalid => Self::Missing,
            _ => Self::None,
        }
    }

    /// Resolve effective `(matrix, range)` for color mangling given video metadata and resolution.
    pub fn override_colorspace(
        self,
        mut matrix: YCbCrMatrix,
        mut range: YCbCrRange,
        width: i32,
        height: i32,
    ) -> (YCbCrMatrix, YCbCrRange) {
        guess_colorspace(&mut matrix, &mut range, width, height);
        if let Self::Colorspace {
            matrix: eff_m,
            range: eff_r,
        } = self.to_effective()
        {
            matrix = eff_m;
            range = eff_r;
        }
        (matrix, range)
    }
}

/// Guess unspecified matrix/range from video resolution (HD > 1024w or >= 600h -> BT.709, else SMPTE170M; MPEG range).
pub fn guess_colorspace(
    matrix: &mut YCbCrMatrix,
    range: &mut YCbCrRange,
    width: i32,
    height: i32,
) {
    if *matrix == YCbCrMatrix::Unspecified {
        *matrix = if width > 1024 || height >= 600 {
            YCbCrMatrix::Bt709
        } else {
            YCbCrMatrix::Smpte170M
        };
    }
    if *range == YCbCrRange::Unspecified {
        *range = YCbCrRange::Mpeg;
    }
}

fn matrix_coefficients(mat: YCbCrMatrix) -> Result<[f64; 3]> {
    match mat {
        YCbCrMatrix::Bt709 => Ok([0.2126, 0.7152, 0.0722]),
        YCbCrMatrix::Fcc => Ok([0.3, 0.59, 0.11]),
        YCbCrMatrix::Bt470Bg | YCbCrMatrix::Smpte170M => Ok([0.299, 0.587, 0.114]),
        YCbCrMatrix::Smpte240M => Ok([0.212, 0.701, 0.087]),
        _ => Err(Error::InvalidColorspace(format!(
            "Unsupported colorspace conversion for {}",
            mat.as_str()
        ))),
    }
}

fn row_mult(arr: &mut [f64; 9], values: [f64; 3]) {
    for (row, &v) in values.iter().enumerate() {
        arr[row * 3] *= v;
        arr[row * 3 + 1] *= v;
        arr[row * 3 + 2] *= v;
    }
}

fn col_mult(m: &mut [f64; 9], v: [f64; 3]) {
    *m = [
        m[0] * v[0], m[1] * v[1], m[2] * v[2],
        m[3] * v[0], m[4] * v[1], m[5] * v[2],
        m[6] * v[0], m[7] * v[1], m[8] * v[2],
    ];
}

fn mat_vec_prod(m: &[f64; 9], v: [f64; 3]) -> [f64; 3] {
    [
        m[0] * v[0] + m[1] * v[1] + m[2] * v[2],
        m[3] * v[0] + m[4] * v[1] + m[5] * v[2],
        m[6] * v[0] + m[7] * v[1] + m[8] * v[2],
    ]
}

fn vec_add(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

#[inline]
fn clamp_u8(v: f64) -> u8 {
    let i = v as i32;
    i.clamp(0, 255) as u8
}

#[inline]
fn to_u8_triple(v: [f64; 3]) -> [u8; 3] {
    [
        clamp_u8(v[0] + 0.5),
        clamp_u8(v[1] + 0.5),
        clamp_u8(v[2] + 0.5),
    ]
}

/// Converter between YCbCr colorspaces and RGB (and RGB-to-RGB color mangling).
#[derive(Debug, Clone, Copy)]
pub struct YCbCrConverter {
    from_ycbcr: [f64; 9],
    to_ycbcr: [f64; 9],
    shift_from: [f64; 3],
    shift_to: [f64; 3],
}

impl YCbCrConverter {
    /// Construct a converter with identical source and destination matrix/range.
    pub fn new(matrix: YCbCrMatrix, range: YCbCrRange) -> Result<Self> {
        Self::between((matrix, range), (matrix, range))
    }

    /// Construct a converter encoding with `src` and decoding with `dst`.
    pub fn between(
        src: (YCbCrMatrix, YCbCrRange),
        dst: (YCbCrMatrix, YCbCrRange),
    ) -> Result<Self> {
        let [s_kr, s_kg, s_kb] = matrix_coefficients(src.0)?;
        let mut to_ycbcr = [
            s_kr,
            s_kg,
            s_kb,
            -s_kr / (1.0 - s_kb),
            -s_kg / (1.0 - s_kb),
            1.0,
            1.0,
            -s_kg / (1.0 - s_kr),
            -s_kb / (1.0 - s_kr),
        ];
        let shift_to = if src.1 == YCbCrRange::Jpeg {
            row_mult(&mut to_ycbcr, [1.0, 0.5, 0.5]);
            [0.0, 128.0, 128.0]
        } else {
            row_mult(&mut to_ycbcr, [219.0 / 255.0, 112.0 / 255.0, 112.0 / 255.0]);
            [16.0, 128.0, 128.0]
        };

        let [d_kr, d_kg, d_kb] = matrix_coefficients(dst.0)?;
        let mut from_ycbcr = [
            1.0,
            0.0,
            1.0 - d_kr,
            1.0,
            -(1.0 - d_kb) * d_kb / d_kg,
            -(1.0 - d_kr) * d_kr / d_kg,
            1.0,
            1.0 - d_kb,
            0.0,
        ];
        let shift_from = if dst.1 == YCbCrRange::Jpeg {
            col_mult(&mut from_ycbcr, [1.0, 2.0, 2.0]);
            [0.0, -128.0, -128.0]
        } else {
            col_mult(&mut from_ycbcr, [255.0 / 219.0, 255.0 / 112.0, 255.0 / 112.0]);
            [-16.0, -128.0, -128.0]
        };

        Ok(Self {
            from_ycbcr,
            to_ycbcr,
            shift_from,
            shift_to,
        })
    }

    /// Convert RGB `[r, g, b]` to YCbCr `[y, cb, cr]` using `src`.
    pub fn rgb_to_ycbcr(&self, input: [u8; 3]) -> [u8; 3] {
        let v = [input[0] as f64, input[1] as f64, input[2] as f64];
        to_u8_triple(vec_add(mat_vec_prod(&self.to_ycbcr, v), self.shift_to))
    }

    /// Convert YCbCr `[y, cb, cr]` to RGB `[r, g, b]` using `dst`.
    pub fn ycbcr_to_rgb(&self, input: [u8; 3]) -> [u8; 3] {
        let v = [input[0] as f64, input[1] as f64, input[2] as f64];
        to_u8_triple(mat_vec_prod(&self.from_ycbcr, vec_add(v, self.shift_from)))
    }

    /// Convert RGB to YCbCr using `src` and back to RGB using `dst`.
    pub fn rgb_to_rgb(&self, input: [u8; 3]) -> [u8; 3] {
        let v = [input[0] as f64, input[1] as f64, input[2] as f64];
        let ycbcr = vec_add(mat_vec_prod(&self.to_ycbcr, v), self.shift_to);
        to_u8_triple(mat_vec_prod(
            &self.from_ycbcr,
            vec_add(ycbcr, self.shift_from),
        ))
    }

    /// Convert a [`Color`] preserving alpha.
    pub fn color_rgb_to_rgb(&self, c: Color) -> Color {
        let [r, g, b] = self.rgb_to_rgb([c.r, c.g, c.b]);
        Color::new(r, g, b, c.a)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_parsing_and_policies() {
        assert_eq!(HeaderColorspace::parse(""), HeaderColorspace::Missing);
        assert_eq!(HeaderColorspace::parse("  None "), HeaderColorspace::None);
        assert_eq!(
            HeaderColorspace::parse("TV.709"),
            HeaderColorspace::new(YCbCrMatrix::Bt709, YCbCrRange::Mpeg)
        );
        assert_eq!(
            HeaderColorspace::parse("pc.240m"),
            HeaderColorspace::new(YCbCrMatrix::Smpte240M, YCbCrRange::Jpeg)
        );
        assert_eq!(HeaderColorspace::parse("bogus"), HeaderColorspace::Invalid);

        assert_eq!(
            HeaderColorspace::Missing.to_effective(),
            HeaderColorspace::new(YCbCrMatrix::Smpte170M, YCbCrRange::Mpeg)
        );
        assert_eq!(
            HeaderColorspace::new(YCbCrMatrix::Fcc, YCbCrRange::Mpeg).to_existing(),
            HeaderColorspace::new(YCbCrMatrix::Fcc, YCbCrRange::Mpeg)
        );
        assert_eq!(
            HeaderColorspace::new(YCbCrMatrix::Fcc, YCbCrRange::Mpeg).to_best_practice(),
            HeaderColorspace::None
        );
        assert_eq!(
            HeaderColorspace::new(YCbCrMatrix::Bt709, YCbCrRange::Mpeg).to_best_practice(),
            HeaderColorspace::new(YCbCrMatrix::Bt709, YCbCrRange::Mpeg)
        );
    }

    #[test]
    fn guess_colorspace_resolution() {
        let mut m = YCbCrMatrix::Unspecified;
        let mut r = YCbCrRange::Unspecified;
        guess_colorspace(&mut m, &mut r, 1280, 720);
        assert_eq!(m, YCbCrMatrix::Bt709);
        assert_eq!(r, YCbCrRange::Mpeg);

        let mut m2 = YCbCrMatrix::Unspecified;
        let mut r2 = YCbCrRange::Unspecified;
        guess_colorspace(&mut m2, &mut r2, 640, 480);
        assert_eq!(m2, YCbCrMatrix::Smpte170M);
        assert_eq!(r2, YCbCrRange::Mpeg);
    }

    #[test]
    fn ycbcr_converter_identity_and_bt601_to_bt709() {
        let id = YCbCrConverter::new(YCbCrMatrix::Bt709, YCbCrRange::Mpeg).unwrap();
        assert_eq!(id.rgb_to_rgb([255, 255, 255]), [255, 255, 255]);
        assert_eq!(id.rgb_to_rgb([0, 0, 0]), [0, 0, 0]);
        assert_eq!(id.rgb_to_ycbcr([0, 0, 0]), [16, 128, 128]);
        assert_eq!(id.rgb_to_ycbcr([255, 255, 255]), [235, 128, 128]);
        assert_eq!(id.ycbcr_to_rgb([16, 128, 128]), [0, 0, 0]);
        assert_eq!(id.ycbcr_to_rgb([235, 128, 128]), [255, 255, 255]);

        let conv = YCbCrConverter::between(
            (YCbCrMatrix::Smpte170M, YCbCrRange::Mpeg),
            (YCbCrMatrix::Bt709, YCbCrRange::Mpeg),
        )
        .unwrap();
        // Pure green shifts noticeably between 601 and 709
        let shifted = conv.rgb_to_rgb([0, 255, 0]);
        assert_ne!(shifted, [0, 255, 0]);
    }
}
