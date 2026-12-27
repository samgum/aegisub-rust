//! Audio waveform and frequency-power spectrum renderers plus horizontal zoom curve.
//!
//! Faithful port of `AudioDisplay::GetZoomLevelFactor`, `src/audio_renderer_waveform.cpp`,
//! and `src/audio_renderer_spectrum.cpp`.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::colorscheme::{
    AudioColorScheme, AudioColorSchemePreset, AudioRenderingStyle, AUDIO_STYLE_COUNT,
};
use crate::fft::FftProcessor;
use crate::provider::{get_audio_i16, AudioProvider, MonoDownmixAudioProvider};

/// Base horizontal resolution at zoom level `0` (50 px/sec = 20 ms/px).
pub const BASE_PIXELS_PER_SECOND: i32 = 50;

/// Base milliseconds per pixel at zoom level `0` (`20.0`).
pub const BASE_MS_PER_PIXEL: f64 = 1000.0 / (BASE_PIXELS_PER_SECOND as f64);

/// Minimum horizontal zoom slider level (`-50`).
pub const MIN_ZOOM_LEVEL: i32 = -50;

/// Maximum horizontal zoom slider level (`+30`).
pub const MAX_ZOOM_LEVEL: i32 = 30;

/// Six spectrum quality tiers: binary log of FFT half-window size (`2^derivation_size` bins).
pub const SPECTRUM_DERIVATION_SIZE: [usize; 6] = [8, 9, 9, 9, 10, 11];

/// Six spectrum quality tiers: binary log of hop distance (`2^derivation_dist` samples).
pub const SPECTRUM_DERIVATION_DIST: [usize; 6] = [8, 8, 7, 6, 6, 5];

/// Five spectrum frequency curve reference positions (`1 kHz` relative vertical height).
pub const SPECTRUM_FREF_POS: [f32; 5] = [0.001, 0.125, 0.333, 0.425, 0.999];

/// Sampling-rate threshold (Hz) above which spectrum FFT window/hop scale by powers of 2.
pub const SPECTRUM_HIGH_SR_THRESHOLD: f32 = 50_000.0;

/// Piecewise horizontal zoom factor (in percent) for `level` in `[-50, 30]`.
///
/// Exact port of `AudioDisplay::GetZoomLevelFactor`:
/// - `level > 0`: `100 + 25 * level` (`+30` => `850%`)
/// - `-5 <= level <= 0`: `100 + 10 * level` (`0` => `100%`, `-5` => `50%`)
/// - `-11 <= level < -5`: `50 + (level + 5) * 5` (`-11` => `20%`)
/// - `level < -11`: `max(1, 20 + level + 11)` (`-30..-50` => `1%`)
#[inline]
pub fn zoom_level_to_factor(level: i32) -> i32 {
    let mut factor = 100;
    if level > 0 {
        factor += 25 * level;
    } else if level < 0 {
        if level >= -5 {
            factor += 10 * level;
        } else if level >= -11 {
            factor = 50 + (level + 5) * 5;
        } else {
            factor = 20 + level + 11;
        }
        if factor <= 0 {
            factor = 1;
        }
    }
    factor
}

/// Milliseconds per horizontal pixel for zoom `level` (`100.0 * 20.0 / zoom_level_to_factor(level)`).
#[inline]
pub fn ms_per_pixel(level: i32) -> f64 {
    100.0 * BASE_MS_PER_PIXEL / (zoom_level_to_factor(level) as f64)
}

/// Off-screen RGB24 pixel buffer (`width * height * 3` bytes, row-major top-to-bottom).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rgb24Tile {
    pub width: usize,
    pub height: usize,
    pub data: Vec<u8>,
}

impl Rgb24Tile {
    /// Allocate a zeroed RGB24 tile of dimensions `width x height`.
    pub fn new(width: usize, height: usize) -> Self {
        Self {
            width,
            height,
            data: vec![0u8; width.saturating_mul(height).saturating_mul(3)],
        }
    }

    /// Fill the entire tile with a single RGB color.
    pub fn fill(&mut self, rgb: [u8; 3]) {
        for px in self.data.chunks_exact_mut(3) {
            px[0] = rgb[0];
            px[1] = rgb[1];
            px[2] = rgb[2];
        }
    }

    /// Write pixel `(x, y)` if in bounds.
    #[inline]
    pub fn set_pixel(&mut self, x: usize, y: usize, rgb: [u8; 3]) {
        if x < self.width && y < self.height {
            let off = (y * self.width + x) * 3;
            self.data[off] = rgb[0];
            self.data[off + 1] = rgb[1];
            self.data[off + 2] = rgb[2];
        }
    }

    /// Read pixel `(x, y)` (returns `[0, 0, 0]` if out of bounds).
    #[inline]
    pub fn pixel(&self, x: usize, y: usize) -> [u8; 3] {
        if x < self.width && y < self.height {
            let off = (y * self.width + x) * 3;
            [self.data[off], self.data[off + 1], self.data[off + 2]]
        } else {
            [0, 0, 0]
        }
    }

    /// Draw a vertical line at column `x` spanning inclusive rows `[y0, y1]`.
    pub fn draw_vline(&mut self, x: usize, y0: i32, y1: i32, rgb: [u8; 3]) {
        if x >= self.width || self.height == 0 {
            return;
        }
        let lo = y0.min(y1).clamp(0, (self.height - 1) as i32) as usize;
        let hi = y0.max(y1).clamp(0, (self.height - 1) as i32) as usize;
        for y in lo..=hi {
            self.set_pixel(x, y, rgb);
        }
    }

    /// Draw a horizontal line at row `y` spanning `0..width`.
    pub fn draw_hline(&mut self, y: i32, rgb: [u8; 3]) {
        if y < 0 || (y as usize) >= self.height {
            return;
        }
        let row = y as usize;
        for x in 0..self.width {
            self.set_pixel(x, row, rgb);
        }
    }
}

// ============================================================================
// AudioWaveformRenderer
// ============================================================================

/// Waveform rendering mode matching `Audio/Display/Waveform Style`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum WaveformStyle {
    /// Peaks only (`Waveform_MaxOnly`).
    Normal = 0,
    /// Peaks + positive/negative average envelope (`Waveform_MaxAvg`).
    MaxAvg = 1,
}

/// Renders PCM waveforms to RGB24 tiles using 65-entry (`prec = 6`) HSL color palettes.
///
/// Exact port of `AudioWaveformRenderer` in `src/audio_renderer_waveform.cpp`.
pub struct AudioWaveformRenderer {
    colors: [AudioColorScheme; AUDIO_STYLE_COUNT],
    waveform_style: WaveformStyle,
    pixel_ms: f64,
    amplitude_scale: f32,
    provider: Option<Arc<dyn AudioProvider>>,
}

impl AudioWaveformRenderer {
    /// Construct a waveform renderer using a named built-in color scheme (e.g. `"Green"`).
    pub fn new(color_scheme_name: &str, waveform_style: WaveformStyle) -> Self {
        let preset = AudioColorSchemePreset::by_name(color_scheme_name)
            .unwrap_or_else(AudioColorSchemePreset::green);
        Self::from_preset(&preset, waveform_style)
    }

    /// Construct a waveform renderer from a custom [`AudioColorSchemePreset`].
    pub fn from_preset(preset: &AudioColorSchemePreset, waveform_style: WaveformStyle) -> Self {
        let colors = [
            AudioColorScheme::from_preset(6, preset, AudioRenderingStyle::Normal),
            AudioColorScheme::from_preset(6, preset, AudioRenderingStyle::Inactive),
            AudioColorScheme::from_preset(6, preset, AudioRenderingStyle::Selected),
            AudioColorScheme::from_preset(6, preset, AudioRenderingStyle::Primary),
        ];
        Self {
            colors,
            waveform_style,
            pixel_ms: BASE_MS_PER_PIXEL,
            amplitude_scale: 1.0,
            provider: None,
        }
    }

    /// Set the source audio provider (automatically downmixed to mono if multi-channel).
    pub fn set_provider(&mut self, provider: Option<Arc<dyn AudioProvider>>) {
        self.provider = provider.map(|p| {
            if p.channels() > 1 {
                Arc::new(MonoDownmixAudioProvider::new(p)) as Arc<dyn AudioProvider>
            } else {
                p
            }
        });
    }

    /// Set horizontal zoom in milliseconds per pixel.
    pub fn set_ms_per_pixel(&mut self, pixel_ms: f64) {
        self.pixel_ms = pixel_ms.max(0.01);
    }

    /// Set vertical amplitude scaling factor (`> 0.0`).
    pub fn set_amplitude_scale(&mut self, scale: f32) {
        self.amplitude_scale = scale.max(0.0001);
    }

    /// Set waveform rendering style (`Normal` vs `MaxAvg`).
    pub fn set_waveform_style(&mut self, style: WaveformStyle) {
        self.waveform_style = style;
    }

    /// Inspect the color palette for a given [`AudioRenderingStyle`].
    pub fn palette(&self, style: AudioRenderingStyle) -> &AudioColorScheme {
        &self.colors[style.as_index()]
    }

    /// Render blank/unloaded waveform area into an RGB24 tile.
    pub fn render_blank(
        &self,
        width: usize,
        height: usize,
        style: AudioRenderingStyle,
    ) -> Rgb24Tile {
        let mut tile = Rgb24Tile::new(width, height);
        let pal = &self.colors[style.as_index()];
        tile.fill(pal.map(0.0));
        tile.draw_hline((height / 2) as i32, pal.map(1.0));
        tile
    }

    /// Render `width x height` pixels starting at horizontal pixel column `start_px`.
    pub fn render(
        &self,
        width: usize,
        height: usize,
        start_px: i32,
        style: AudioRenderingStyle,
    ) -> Rgb24Tile {
        let Some(ref provider) = self.provider else {
            return self.render_blank(width, height, style);
        };
        if width == 0 || height == 0 {
            return Rgb24Tile::new(width, height);
        }

        let mut tile = Rgb24Tile::new(width, height);
        let pal = &self.colors[style.as_index()];
        tile.fill(pal.map(0.0));

        let midpoint = (height / 2) as i32;
        let sr = provider.sample_rate().max(1) as f64;
        let pixel_samples = (self.pixel_ms * sr / 1000.0).max(1.0);
        let sample_count = (pixel_samples as usize).max(1);
        let mut sample_buf = vec![0i16; sample_count];

        let color_peaks = pal.map(0.4);
        let color_avgs = pal.map(0.7);
        let render_averages = self.waveform_style == WaveformStyle::MaxAvg;
        let amp = self.amplitude_scale as f64;

        let mut cur_sample = (start_px as f64) * pixel_samples;

        for x in 0..width {
            get_audio_i16(
                provider.as_ref(),
                &mut sample_buf,
                cur_sample as i64,
                sample_count as i64,
            );
            cur_sample += pixel_samples;

            let mut peak_min: i32 = 0;
            let mut peak_max: i32 = 0;
            let mut avg_min_accum: i64 = 0;
            let mut avg_max_accum: i64 = 0;

            for &s in &sample_buf {
                let v = s as i32;
                if v > 0 {
                    peak_max = peak_max.max(v);
                    avg_max_accum += v as i64;
                } else {
                    peak_min = peak_min.min(v);
                    avg_min_accum += v as i64;
                }
            }

            let p_min = (((peak_min as f64) * amp * (midpoint as f64)) as i32 / 0x8000)
                .max(-midpoint);
            let p_max = (((peak_max as f64) * amp * (midpoint as f64)) as i32 / 0x8000)
                .min(midpoint);

            tile.draw_vline(x, midpoint - p_max, midpoint - p_min, color_peaks);

            if render_averages {
                let a_min = (((avg_min_accum as f64) * amp * (midpoint as f64) / pixel_samples)
                    as i32
                    / 0x8000)
                    .max(-midpoint);
                let a_max = (((avg_max_accum as f64) * amp * (midpoint as f64) / pixel_samples)
                    as i32
                    / 0x8000)
                    .min(midpoint);
                tile.draw_vline(x, midpoint - a_max, midpoint - a_min, color_avgs);
            }
        }

        // Horizontal zero-point line
        let zero_color = if render_averages {
            pal.map(1.0)
        } else {
            color_peaks
        };
        tile.draw_hline(midpoint, zero_color);

        tile
    }
}

// ============================================================================
// AudioSpectrumRenderer
// ============================================================================

/// Frequency-axis vertical mapping curve (`Audio/Renderer/Spectrum/FreqCurve`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[repr(usize)]
pub enum FreqCurve {
    /// Linear frequency scale (`pos_fref = 0.001`).
    Linear = 0,
    /// Mildly logarithmic (`pos_fref = 0.125`).
    MildLog = 1,
    /// Medium logarithmic (`pos_fref = 0.333`).
    MediumLog = 2,
    /// Strongly logarithmic (`pos_fref = 0.425`).
    StrongLog = 3,
    /// Purely logarithmic (`pos_fref = 0.999`).
    Logarithmic = 4,
}

impl FreqCurve {
    /// Construct from integer option value `0..=4` (clamped).
    #[inline]
    pub fn from_index(index: usize) -> Self {
        match index {
            0 => Self::Linear,
            1 => Self::MildLog,
            2 => Self::MediumLog,
            3 => Self::StrongLog,
            _ => Self::Logarithmic,
        }
    }

    /// Reference vertical position for `1 kHz` in `(0.0, 1.0)`.
    #[inline]
    pub const fn ref_freq_position(self) -> f32 {
        SPECTRUM_FREF_POS[self as usize]
    }
}

/// Renders frequency-power spectrograms to RGB24 tiles using 4097-entry (`prec = 12`)
/// HSL color palettes, 6 quality tiers, high-sample-rate scaling, and 5 frequency curves.
///
/// Exact port of `AudioSpectrumRenderer` in `src/audio_renderer_spectrum.cpp`.
pub struct AudioSpectrumRenderer {
    colors: [AudioColorScheme; AUDIO_STYLE_COUNT],
    provider: Option<Arc<dyn AudioProvider>>,
    pixel_ms: f64,
    amplitude_scale: f32,
    derivation_size_user: usize,
    derivation_dist_user: usize,
    derivation_size: usize,
    derivation_dist: usize,
    max_freq: f32,
    freq_ref: f32,
    pos_fref: f32,
    fft: FftProcessor,
    cache: HashMap<usize, Vec<f32>>,
    cache_order: VecDeque<usize>,
    max_cache_bytes: usize,
}

impl AudioSpectrumRenderer {
    /// Construct a spectrum renderer using a named built-in color scheme (e.g. `"Icy Blue"`).
    pub fn new(color_scheme_name: &str) -> Self {
        let preset = AudioColorSchemePreset::by_name(color_scheme_name)
            .unwrap_or_else(AudioColorSchemePreset::icy_blue);
        Self::from_preset(&preset)
    }

    /// Construct a spectrum renderer from a custom [`AudioColorSchemePreset`].
    pub fn from_preset(preset: &AudioColorSchemePreset) -> Self {
        let colors = [
            AudioColorScheme::from_preset(12, preset, AudioRenderingStyle::Normal),
            AudioColorScheme::from_preset(12, preset, AudioRenderingStyle::Inactive),
            AudioColorScheme::from_preset(12, preset, AudioRenderingStyle::Selected),
            AudioColorScheme::from_preset(12, preset, AudioRenderingStyle::Primary),
        ];
        let mut renderer = Self {
            colors,
            provider: None,
            pixel_ms: BASE_MS_PER_PIXEL,
            amplitude_scale: 1.0,
            derivation_size_user: SPECTRUM_DERIVATION_SIZE[1],
            derivation_dist_user: SPECTRUM_DERIVATION_DIST[1],
            derivation_size: SPECTRUM_DERIVATION_SIZE[1],
            derivation_dist: SPECTRUM_DERIVATION_DIST[1],
            max_freq: 20_000.0,
            freq_ref: 1_000.0,
            pos_fref: 1.0 / 3.0,
            fft: FftProcessor::new(),
            cache: HashMap::new(),
            cache_order: VecDeque::new(),
            max_cache_bytes: 64 * 1024 * 1024,
        };
        renderer.update_derivation_values();
        renderer
    }

    /// Set the source audio provider (automatically downmixed to mono if multi-channel).
    pub fn set_provider(&mut self, provider: Option<Arc<dyn AudioProvider>>) {
        self.provider = provider.map(|p| {
            if p.channels() > 1 {
                Arc::new(MonoDownmixAudioProvider::new(p)) as Arc<dyn AudioProvider>
            } else {
                p
            }
        });
        self.clear_cache();
        self.update_derivation_values();
    }

    /// Set horizontal zoom in milliseconds per pixel.
    pub fn set_ms_per_pixel(&mut self, pixel_ms: f64) {
        self.pixel_ms = pixel_ms.max(0.01);
    }

    /// Set vertical amplitude scaling factor (`> 0.0`).
    pub fn set_amplitude_scale(&mut self, scale: f32) {
        self.amplitude_scale = scale.max(0.0001);
    }

    /// Configure quality tier `0..=5` using upstream `SPECTRUM_DERIVATION_SIZE`/`DIST` tables.
    pub fn set_quality(&mut self, quality: usize) {
        let q = quality.min(5);
        self.set_resolution(SPECTRUM_DERIVATION_SIZE[q], SPECTRUM_DERIVATION_DIST[q]);
    }

    /// Configure explicit `derivation_size` and `derivation_dist` (binary logarithms).
    pub fn set_resolution(&mut self, derivation_size: usize, derivation_dist: usize) {
        let clamped_dist = derivation_dist.min(derivation_size);
        let changed = self.derivation_size_user != derivation_size
            || self.derivation_dist_user != clamped_dist;
        self.derivation_size_user = derivation_size;
        self.derivation_dist_user = clamped_dist;
        if changed {
            self.clear_cache();
            self.update_derivation_values();
        }
    }

    /// Set one of the 5 standard frequency curve presets.
    pub fn set_freq_curve(&mut self, curve: FreqCurve) {
        self.set_reference_frequency_position(curve.ref_freq_position());
    }

    /// Set the relative vertical position of `1 kHz` directly in `(0.0, 1.0)`.
    pub fn set_reference_frequency_position(&mut self, pos_fref: f32) {
        self.pos_fref = pos_fref.clamp(0.0001, 0.9999);
    }

    /// Set the maximum cache memory budget in bytes.
    pub fn set_max_cache_bytes(&mut self, max_bytes: usize) {
        self.max_cache_bytes = max_bytes;
        self.age_cache(max_bytes);
    }

    /// Effective FFT size log2 (after high sample-rate scaling `> 50 kHz`).
    pub fn derivation_size(&self) -> usize {
        self.derivation_size
    }

    /// Effective hop distance log2 (after high sample-rate scaling `> 50 kHz`).
    pub fn derivation_dist(&self) -> usize {
        self.derivation_dist
    }

    /// Inspect the 4097-entry color palette for a given [`AudioRenderingStyle`].
    pub fn palette(&self, style: AudioRenderingStyle) -> &AudioColorScheme {
        &self.colors[style.as_index()]
    }

    /// Clear all cached FFT power blocks.
    pub fn clear_cache(&mut self) {
        self.cache.clear();
        self.cache_order.clear();
    }

    /// Evict oldest cached blocks until total cache size is `<= max_bytes`.
    pub fn age_cache(&mut self, max_bytes: usize) {
        let block_bytes = (1usize << self.derivation_size) * std::mem::size_of::<f32>();
        if block_bytes == 0 || max_bytes == 0 {
            self.clear_cache();
            return;
        }
        let max_blocks = max_bytes / block_bytes;
        while self.cache.len() > max_blocks {
            if let Some(old_idx) = self.cache_order.pop_front() {
                self.cache.remove(&old_idx);
            } else {
                break;
            }
        }
    }

    fn update_derivation_values(&mut self) {
        self.derivation_dist = self.derivation_dist_user;
        self.derivation_size = self.derivation_size_user;

        if let Some(ref provider) = self.provider {
            let sr = provider.sample_rate().max(1) as f32;
            let mut mult = sr / SPECTRUM_HIGH_SR_THRESHOLD;
            while mult > 1.0 {
                self.derivation_dist += 1;
                self.derivation_size += 1;
                mult *= 0.5;
            }
        }
    }

    fn compute_block(&mut self, block_index: usize) -> Vec<f32> {
        let n_bins = 1usize << self.derivation_size;
        let fft_len = 2usize << self.derivation_size;
        let mut power = vec![0.0_f32; n_bins];

        let Some(ref provider) = self.provider else {
            return power;
        };

        let first_sample =
            ((block_index as i64) << self.derivation_dist) - (1_i64 << self.derivation_size);
        let mut raw_i16 = vec![0i16; fft_len];
        get_audio_i16(provider.as_ref(), &mut raw_i16, first_sample, fft_len as i64);

        let float_in: Vec<f32> = raw_i16.iter().map(|&s| (s as f32) / 32768.0_f32).collect();
        let mut mag = vec![0.0_f32; n_bins];
        if self.fft.power_spectrum(&float_in, &mut mag).is_err() {
            return power;
        }

        let scale_fix = 1.0_f32
            / ((1usize << (self.derivation_size.saturating_sub(self.derivation_size_user))) as f32)
                .sqrt();
        let scale_factor = scale_fix * 9.0_f32 / (2.0_f32 * (fft_len as f32)).sqrt();

        for i in 0..n_bins {
            power[i] = (mag[i] * scale_factor + 1.0_f32).log10();
        }
        power
    }

    fn get_block(&mut self, block_index: usize) -> &[f32] {
        if !self.cache.contains_key(&block_index) {
            let block = self.compute_block(block_index);
            self.cache.insert(block_index, block);
            self.cache_order.push_back(block_index);
            let max_b = self.max_cache_bytes;
            if max_b > 0 {
                let block_bytes = (1usize << self.derivation_size) * std::mem::size_of::<f32>();
                let max_blocks = (max_b / block_bytes.max(1)).max(16);
                while self.cache.len() > max_blocks {
                    if let Some(old_idx) = self.cache_order.pop_front() {
                        if old_idx != block_index {
                            self.cache.remove(&old_idx);
                        }
                    } else {
                        break;
                    }
                }
            }
        }
        &self.cache[&block_index]
    }

    /// Render blank/unloaded spectrum area into an RGB24 tile.
    pub fn render_blank(
        &self,
        width: usize,
        height: usize,
        style: AudioRenderingStyle,
    ) -> Rgb24Tile {
        let mut tile = Rgb24Tile::new(width, height);
        tile.fill(self.colors[style.as_index()].map(0.0));
        tile
    }

    /// Render `width x height` pixels starting at horizontal pixel column `start_px`.
    pub fn render(
        &mut self,
        width: usize,
        height: usize,
        start_px: i32,
        style: AudioRenderingStyle,
    ) -> Rgb24Tile {
        let Some(sr_i32) = self.provider.as_ref().map(|p| p.sample_rate()) else {
            return self.render_blank(width, height, style);
        };
        if width == 0 || height == 0 || sr_i32 <= 0 {
            return Rgb24Tile::new(width, height);
        }

        let mut tile = Rgb24Tile::new(width, height);
        let sample_rate = sr_i32 as f32;
        let nbr_bins = 1usize << self.derivation_size;
        let minband: usize = 1;
        let maxband: usize = ((nbr_bins as f32 * self.max_freq / (sample_rate * 0.5) + 0.5)
            .floor() as usize)
            .clamp(minband + 1, nbr_bins);

        let scale_log = (maxband as f32 / minband as f32).ln();
        let b_fref = (nbr_bins as f32 * self.freq_ref / (sample_rate * 0.5))
            .clamp(1.0, (maxband - 1) as f32);
        let clin = (minband as f32) + ((maxband - minband) as f32) * self.pos_fref;
        let clog = (minband as f32) * (self.pos_fref * scale_log).exp();
        let log_ratio_calc = if (clog - clin).abs() < 1e-9 {
            0.0
        } else {
            ((b_fref - clin) / (clog - clin)).clamp(0.0, 1.0)
        };

        let pixel_ms = self.pixel_ms;
        let derivation_dist = self.derivation_dist;
        let amplitude_scale = self.amplitude_scale;
        let style_idx = style.as_index();

        for x in 0..width {
            let ax = (start_px + x as i32).max(0) as f64;
            let block_index = ((ax * pixel_ms * (sr_i32 as f64) / 1000.0) as usize) >> derivation_dist;

            // Populate cache and borrow slice
            let _ = self.get_block(block_index);
            let power = &self.cache[&block_index];
            let pal = &self.colors[style_idx];

            let mut bin_prv = minband as f32;
            let mut bin_cur = minband as f32;

            for y in 0..height {
                let bin_nxt = if y + 1 < height {
                    let pos_rel = ((y + 1) as f32) / (height as f32);
                    let b_lin = (minband as f32) + pos_rel * ((maxband - minband) as f32);
                    let b_log = (minband as f32) * (pos_rel * scale_log).exp();
                    b_lin + log_ratio_calc * (b_log - b_lin)
                } else {
                    maxband as f32
                };

                let val = if bin_nxt - bin_prv < 2.0 {
                    let bin_0 = (bin_cur.floor() as usize).min(nbr_bins - 1);
                    let bin_1 = (bin_0 + 1).min(nbr_bins - 1);
                    let frac = bin_cur - (bin_0 as f32);
                    let v0 = power[bin_0];
                    let v1 = power[bin_1];
                    v0 + frac * (v1 - v0)
                } else {
                    let bin_inf =
                        (((bin_prv + bin_cur) * 0.5).floor() as usize).min(nbr_bins.saturating_sub(2));
                    let bin_sup = (((bin_cur + bin_nxt) * 0.5).floor() as usize)
                        .clamp(bin_inf + 1, nbr_bins);
                    power[bin_inf..bin_sup]
                        .iter()
                        .copied()
                        .fold(0.0_f32, f32::max)
                };

                let row = height - 1 - y;
                tile.set_pixel(x, row, pal.map(val * amplitude_scale));

                bin_prv = bin_cur;
                bin_cur = bin_nxt;
            }
        }

        tile
    }
}
