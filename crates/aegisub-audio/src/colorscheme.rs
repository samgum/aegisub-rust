//! Audio display rendering styles, priority-ordered range merger, and HSL color schemes.
//!
//! Faithful port of `src/audio_rendering_style.h`, `AudioStyleRangeMerger`, `src/audio_colorscheme.cpp`,
//! and the built-in `Green` and `Icy Blue` presets from `src/libresrc/default_config.json`.

use std::collections::BTreeMap;

use aegisub_core::{hsl_to_rgb, Color};
use serde::{Deserialize, Serialize};

/// Rendering priority styles for audio regions (`Normal < Inactive < Selected < Primary`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[repr(usize)]
pub enum AudioRenderingStyle {
    /// Regular audio with no special properties.
    Normal = 0,
    /// Audio belonging to non-selected dialogue lines.
    Inactive = 1,
    /// Audio belonging to selected lines (non-primary).
    Selected = 2,
    /// Primary active line / karaoke syllable playback range.
    Primary = 3,
}

/// Number of [`AudioRenderingStyle`] variants.
pub const AUDIO_STYLE_COUNT: usize = 4;

impl AudioRenderingStyle {
    /// All four styles in priority order.
    pub const ALL: [Self; AUDIO_STYLE_COUNT] = [
        Self::Normal,
        Self::Inactive,
        Self::Selected,
        Self::Primary,
    ];

    /// Index in `0..4`.
    #[inline]
    pub const fn as_index(self) -> usize {
        self as usize
    }
}

/// Merges overlapping time ranges according to [`AudioRenderingStyle`] priority
/// (`Primary > Selected > Inactive > Normal`).
///
/// Exact port of `AudioStyleRangeMerger` in `src/audio_display.cpp`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioStyleRangeMerger {
    points: BTreeMap<i32, AudioRenderingStyle>,
}

impl Default for AudioStyleRangeMerger {
    fn default() -> Self {
        Self::new()
    }
}

impl AudioStyleRangeMerger {
    /// Create a new merger covering `[0, +inf)` with [`AudioRenderingStyle::Normal`].
    pub fn new() -> Self {
        let mut points = BTreeMap::new();
        points.insert(0, AudioRenderingStyle::Normal);
        Self { points }
    }

    fn split(&mut self, point: i32) {
        if !self.points.contains_key(&point) {
            let prev = self
                .points
                .range(..point)
                .next_back()
                .map(|(_, &s)| s)
                .unwrap_or(AudioRenderingStyle::Normal);
            self.points.insert(point, prev);
        }
    }

    fn restyle(&mut self, start: i32, end: i32, style: AudioRenderingStyle) {
        for (_, existing) in self.points.range_mut(start..end) {
            if style > *existing {
                *existing = style;
            }
        }
    }

    /// Add a styled half-open millisecond range `[start, end)`.
    pub fn add_range(&mut self, mut start: i32, end: i32, style: AudioRenderingStyle) {
        if start < 0 {
            start = 0;
        }
        if end < start {
            return;
        }
        self.split(start);
        self.split(end);
        self.restyle(start, end, style);
    }

    /// Return the style active at `ms` milliseconds.
    pub fn style_at(&self, ms: i32) -> AudioRenderingStyle {
        let key = ms.max(0);
        self.points
            .range(..=key)
            .next_back()
            .map(|(_, &s)| s)
            .unwrap_or(AudioRenderingStyle::Normal)
    }

    /// Iterate over `(start_ms, style)` transition points in ascending order.
    pub fn iter(&self) -> impl Iterator<Item = (i32, AudioRenderingStyle)> + '_ {
        self.points.iter().map(|(&k, &v)| (k, v))
    }

    /// Collect transition points as a `Vec<(i32, AudioRenderingStyle)>`.
    pub fn to_vec(&self) -> Vec<(i32, AudioRenderingStyle)> {
        self.iter().collect()
    }
}

/// HSL gradient ramp parameters (0..255 Aegisub HSL scale).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct HslPaletteParams {
    pub hue_offset: f64,
    pub hue_scale: f64,
    pub saturation_offset: f64,
    pub saturation_scale: f64,
    pub lightness_offset: f64,
    pub lightness_scale: f64,
}

/// UI chrome colors (timeline/scrollbar) associated with an audio color scheme.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioSchemeUiColors {
    pub light: Color,
    pub dark: Color,
    pub selection: Color,
}

/// Complete audio color scheme definition (all 4 rendering styles + UI colors).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AudioColorSchemePreset {
    pub name: String,
    pub normal: HslPaletteParams,
    pub inactive: HslPaletteParams,
    pub selection: HslPaletteParams,
    pub primary: HslPaletteParams,
    pub ui: AudioSchemeUiColors,
    pub ui_focused: AudioSchemeUiColors,
}

impl AudioColorSchemePreset {
    /// Built-in `"Green"` preset matching `default_config.json` (default for Waveform).
    pub fn green() -> Self {
        Self {
            name: "Green".to_string(),
            normal: HslPaletteParams {
                hue_offset: 85.0,
                hue_scale: 0.0,
                saturation_offset: 255.0,
                saturation_scale: 0.0,
                lightness_offset: 0.0,
                lightness_scale: 200.0,
            },
            inactive: HslPaletteParams {
                hue_offset: 85.0,
                hue_scale: 0.0,
                saturation_offset: 255.0,
                saturation_scale: 0.0,
                lightness_offset: 0.0,
                lightness_scale: 100.0,
            },
            selection: HslPaletteParams {
                hue_offset: 80.0,
                hue_scale: 0.0,
                saturation_offset: 255.0,
                saturation_scale: 0.0,
                lightness_offset: 10.0,
                lightness_scale: 175.0,
            },
            primary: HslPaletteParams {
                hue_offset: 85.0,
                hue_scale: 0.0,
                saturation_offset: 128.0,
                saturation_scale: 0.0,
                lightness_offset: 25.0,
                lightness_scale: 300.0,
            },
            ui: AudioSchemeUiColors {
                light: Color::rgb(0, 200, 0),
                dark: Color::rgb(0, 10, 0),
                selection: Color::rgb(0, 80, 0),
            },
            ui_focused: AudioSchemeUiColors {
                light: Color::rgb(50, 255, 50),
                dark: Color::rgb(0, 10, 0),
                selection: Color::rgb(0, 80, 0),
            },
        }
    }

    /// Built-in `"Icy Blue"` preset matching `default_config.json` (default for Spectrum).
    pub fn icy_blue() -> Self {
        Self {
            name: "Icy Blue".to_string(),
            normal: HslPaletteParams {
                hue_offset: 191.0,
                hue_scale: -128.0,
                saturation_offset: 127.0,
                saturation_scale: 128.0,
                lightness_offset: 0.0,
                lightness_scale: 255.0,
            },
            inactive: HslPaletteParams {
                hue_offset: 191.0,
                hue_scale: -128.0,
                saturation_offset: 63.0,
                saturation_scale: 192.0,
                lightness_offset: 32.0,
                lightness_scale: 192.0,
            },
            selection: HslPaletteParams {
                hue_offset: 191.0,
                hue_scale: -128.0,
                saturation_offset: 127.0,
                saturation_scale: 128.0,
                lightness_offset: 32.0,
                lightness_scale: 192.0,
            },
            primary: HslPaletteParams {
                hue_offset: 191.0,
                hue_scale: -128.0,
                saturation_offset: 127.0,
                saturation_scale: 128.0,
                lightness_offset: 64.0,
                lightness_scale: 192.0,
            },
            ui: AudioSchemeUiColors {
                light: Color::rgb(89, 145, 220),
                dark: Color::rgb(8, 4, 13),
                selection: Color::rgb(65, 34, 103),
            },
            ui_focused: AudioSchemeUiColors {
                light: Color::rgb(205, 240, 226),
                dark: Color::rgb(8, 4, 13),
                selection: Color::rgb(82, 107, 213),
            },
        }
    }

    /// Look up a built-in scheme by name (`"Green"` or `"Icy Blue"`).
    pub fn by_name(name: &str) -> Option<Self> {
        if name.eq_ignore_ascii_case("green") {
            Some(Self::green())
        } else if name.eq_ignore_ascii_case("icy blue") {
            Some(Self::icy_blue())
        } else {
            None
        }
    }

    /// Return the HSL palette parameters for a specific [`AudioRenderingStyle`].
    #[inline]
    pub const fn params_for(&self, style: AudioRenderingStyle) -> &HslPaletteParams {
        match style {
            AudioRenderingStyle::Normal => &self.normal,
            AudioRenderingStyle::Inactive => &self.inactive,
            AudioRenderingStyle::Selected => &self.selection,
            AudioRenderingStyle::Primary => &self.primary,
        }
    }
}

/// Precomputed RGB24 lookup table mapping normalized intensities `[0.0, 1.0]` to RGB colors.
///
/// Exact port of `AudioColorScheme` in `src/audio_colorscheme.h` / `.cpp`:
/// allocates `(1 << prec) + 1` RGB entries (`65` for waveform `prec=6`, `4097` for spectrum `prec=12`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioColorScheme {
    palette: Vec<u8>,
    factor: usize,
}

impl AudioColorScheme {
    /// Build a `(1 << prec) + 1`-entry RGB24 LUT from explicit HSL ramp parameters.
    pub fn from_params(prec: u32, params: &HslPaletteParams) -> Self {
        let factor = 1usize << prec;
        let mut palette = vec![0u8; (factor + 1) * 3];

        for i in 0..=factor {
            let t = (i as f64) / (factor as f64);
            let h = (params.hue_offset + t * params.hue_scale).clamp(0.0, 255.0) as i32;
            let s = (params.saturation_offset + t * params.saturation_scale).clamp(0.0, 255.0) as i32;
            let l = (params.lightness_offset + t * params.lightness_scale).clamp(0.0, 255.0) as i32;
            let (r, g, b) = hsl_to_rgb(h, s, l);
            palette[i * 3] = r;
            palette[i * 3 + 1] = g;
            palette[i * 3 + 2] = b;
        }

        Self { palette, factor }
    }

    /// Build a palette from a preset and rendering style.
    pub fn from_preset(
        prec: u32,
        preset: &AudioColorSchemePreset,
        style: AudioRenderingStyle,
    ) -> Self {
        Self::from_params(prec, preset.params_for(style))
    }

    /// Build a palette by built-in scheme name (`"Green"` or `"Icy Blue"`), falling back to `"Green"`.
    pub fn from_name(prec: u32, scheme_name: &str, style: AudioRenderingStyle) -> Self {
        let preset = AudioColorSchemePreset::by_name(scheme_name)
            .unwrap_or_else(AudioColorSchemePreset::green);
        Self::from_preset(prec, &preset, style)
    }

    /// Number of entries in the palette LUT (`(1 << prec) + 1`).
    #[inline]
    pub fn len(&self) -> usize {
        self.factor + 1
    }

    /// Whether the palette is empty (always `false`).
    #[inline]
    pub fn is_empty(&self) -> bool {
        false
    }

    /// Map a normalized intensity in `[0.0, 1.0]` to an `[R, G, B]` triple.
    #[inline]
    pub fn map(&self, val: f32) -> [u8; 3] {
        let idx = if val.is_nan() || val <= 0.0 {
            0
        } else {
            let scaled = val * (self.factor as f32);
            if scaled >= self.factor as f32 {
                self.factor
            } else {
                scaled as usize
            }
        };
        let off = idx * 3;
        [self.palette[off], self.palette[off + 1], self.palette[off + 2]]
    }

    /// Write the mapped RGB24 pixel for `val` into the first 3 bytes of `pixel`.
    #[inline]
    pub fn map_into(&self, val: f32, pixel: &mut [u8]) {
        let rgb = self.map(val);
        pixel[0] = rgb[0];
        pixel[1] = rgb[1];
        pixel[2] = rgb[2];
    }

    /// Map a normalized intensity in `[0.0, 1.0]` to an opaque [`Color`].
    #[inline]
    pub fn get(&self, val: f32) -> Color {
        let [r, g, b] = self.map(val);
        Color::rgb(r, g, b)
    }
}
