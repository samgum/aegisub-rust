//! Audio playback trait and backends:
//! - [`PullAudioPlayer`] (all platforms including Android Oboe/AudioTrack callbacks & headless tests)
//! - [`CpalAudioPlayer`] (native WASAPI/CoreAudio/ALSA/Pulse via `cpal` on desktop targets)

use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::Arc;

use parking_lot::Mutex;

use crate::error::Result;
use crate::provider::AudioProvider;
use crate::safety::{clamp_playback_speed, clean_volume};
use crate::tempo::TempoProcessor;

/// Common audio player interface matching upstream `AudioPlayer`.
pub trait AudioPlayer {
    /// Obtain a shared pull handle when this backend needs the host to deliver its PCM.
    /// Hardware-backed players already have an output callback.
    fn pull_handle(&self) -> Option<PullAudioPlayer> {
        None
    }

    /// Open/initialize the audio output device (no-op if already open).
    fn open(&mut self) -> Result<()> {
        Ok(())
    }

    /// Start playing `count` sample frames beginning at frame `start`.
    fn play(&mut self, start: i64, count: i64);

    /// Stop playback immediately.
    fn stop(&mut self);

    /// Whether playback is currently active.
    fn is_playing(&self) -> bool;

    /// End frame position of the current playback range.
    fn get_end_position(&self) -> i64;

    /// Current playback frame position in source sample frames.
    fn get_current_position(&self) -> i64;

    /// Dynamically adjust the end frame position while playing.
    fn set_end_position(&mut self, pos: i64);

    /// Set playback volume multiplier (`[0.0, 8.0]`).
    fn set_volume(&mut self, volume: f64);

    /// Set pitch-preserving playback speed multiplier (`[0.25, 4.0]`).
    fn set_playback_speed(&mut self, speed: f64);
}

struct PullPlayerState {
    processor: Mutex<TempoProcessor>,
    volume_handle: Arc<AtomicU64>,
    playing: AtomicBool,
    current_pos: AtomicI64,
    end_pos: AtomicI64,
    speed_bits: AtomicU64,
    channels: usize,
    sample_rate: u32,
}

impl PullPlayerState {
    fn new(provider: Arc<dyn AudioProvider>) -> Self {
        let channels = provider.channels().max(1) as usize;
        let sample_rate = provider.sample_rate().max(8000) as u32;
        let processor = TempoProcessor::new(provider);
        let volume_handle = processor.volume_handle();

        Self {
            processor: Mutex::new(processor),
            volume_handle,
            playing: AtomicBool::new(false),
            current_pos: AtomicI64::new(0),
            end_pos: AtomicI64::new(0),
            speed_bits: AtomicU64::new(1.0_f64.to_bits()),
            channels,
            sample_rate,
        }
    }

    fn play(&self, start: i64, count: i64) {
        let end = start.saturating_add(count.max(0));
        let speed = f64::from_bits(self.speed_bits.load(Ordering::Acquire));
        let vol = f64::from_bits(self.volume_handle.load(Ordering::Acquire));
        {
            let mut proc = self.processor.lock();
            proc.reset(start, end, speed, vol);
        }
        self.current_pos.store(start, Ordering::Release);
        self.end_pos.store(end, Ordering::Release);
        self.playing.store(count > 0, Ordering::Release);
    }

    fn stop(&self) {
        self.playing.store(false, Ordering::Release);
    }

    fn is_playing(&self) -> bool {
        self.playing.load(Ordering::Acquire)
    }

    fn get_end_position(&self) -> i64 {
        self.end_pos.load(Ordering::Acquire)
    }

    fn get_current_position(&self) -> i64 {
        self.current_pos.load(Ordering::Acquire)
    }

    fn set_end_position(&self, pos: i64) {
        self.end_pos.store(pos, Ordering::Release);
        let mut proc = self.processor.lock();
        proc.set_end_frame(pos);
        if proc.is_finished() {
            self.playing.store(false, Ordering::Release);
        }
    }

    fn set_volume(&self, volume: f64) {
        let clean = clean_volume(volume);
        self.volume_handle
            .store(clean.to_bits(), Ordering::Release);
    }

    fn set_playback_speed(&self, speed: f64) {
        let clamped = clamp_playback_speed(speed);
        self.speed_bits
            .store(clamped.to_bits(), Ordering::Release);
        let mut proc = self.processor.lock();
        proc.set_playback_speed(clamped);
    }

    fn render_frames(&self, dst: &mut [i16]) -> usize {
        if !self.playing.load(Ordering::Acquire) {
            dst.fill(0);
            return 0;
        }
        let frames_requested = dst.len() / self.channels;
        if frames_requested == 0 {
            return 0;
        }
        let mut proc = self.processor.lock();
        let filled = proc.fill(dst, frames_requested);
        self.current_pos
            .store(proc.output_frame(), Ordering::Release);
        if proc.is_finished() {
            self.playing.store(false, Ordering::Release);
        }
        filled
    }
}

/// Callback-driven audio player working on ALL platforms (Windows, macOS, Linux, Android,
/// and headless unit tests).
///
/// Android hosts drive this directly from an Oboe/AAudio/AudioTrack callback via
/// [`PullAudioPlayer::render_frames`] or [`PullAudioPlayer::render_frames_f32`].
#[derive(Clone)]
pub struct PullAudioPlayer {
    provider: Arc<dyn AudioProvider>,
    state: Arc<PullPlayerState>,
}

/// Alias for Android JNI / Oboe audio playback integration.
pub type AndroidAudioPlayer = PullAudioPlayer;

impl PullAudioPlayer {
    /// Create a new pull-based audio player attached to `provider`.
    pub fn new(provider: Arc<dyn AudioProvider>) -> Self {
        let state = Arc::new(PullPlayerState::new(Arc::clone(&provider)));
        Self { provider, state }
    }

    /// Access the underlying audio provider.
    pub fn provider(&self) -> &Arc<dyn AudioProvider> {
        &self.provider
    }

    /// Output channel count.
    pub fn channels(&self) -> i32 {
        self.state.channels as i32
    }

    /// Output sample rate in Hz.
    pub fn sample_rate(&self) -> i32 {
        self.state.sample_rate as i32
    }

    /// Pull mixed, speed-adjusted, peak-limited 16-bit PCM frames into `dst`.
    /// Returns the number of audio frames rendered before any silence padding.
    pub fn render_frames(&self, dst: &mut [i16]) -> usize {
        self.state.render_frames(dst)
    }

    /// Pull mixed, speed-adjusted, peak-limited normalized `f32` frames (`[-1.0, 1.0]`) into `dst`.
    /// Convenient for float-native audio callbacks (e.g. Android AAudio/Oboe float streams).
    pub fn render_frames_f32(&self, dst: &mut [f32]) -> usize {
        let mut tmp = vec![0i16; dst.len()];
        let frames = self.state.render_frames(&mut tmp);
        for (out, &s) in dst.iter_mut().zip(tmp.iter()) {
            *out = (s as f32) / 32768.0_f32;
        }
        frames
    }
}

impl AudioPlayer for PullAudioPlayer {
    fn pull_handle(&self) -> Option<PullAudioPlayer> {
        Some(self.clone())
    }

    fn play(&mut self, start: i64, count: i64) {
        self.state.play(start, count);
    }

    fn stop(&mut self) {
        self.state.stop();
    }

    fn is_playing(&self) -> bool {
        self.state.is_playing()
    }

    fn get_end_position(&self) -> i64 {
        self.state.get_end_position()
    }

    fn get_current_position(&self) -> i64 {
        self.state.get_current_position()
    }

    fn set_end_position(&mut self, pos: i64) {
        self.state.set_end_position(pos);
    }

    fn set_volume(&mut self, volume: f64) {
        self.state.set_volume(volume);
    }

    fn set_playback_speed(&mut self, speed: f64) {
        self.state.set_playback_speed(speed);
    }
}

// ============================================================================
// Desktop native audio output via cpal (WASAPI / CoreAudio / ALSA / Pulse)
// ============================================================================

#[cfg(not(target_os = "android"))]
mod desktop_cpal {
    use super::*;
    use crate::error::AudioError;
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    use cpal::{SampleFormat, SampleRate, Stream, StreamConfig};

    /// Render from `state` (at `state.sample_rate` / `state.channels`) into an interleaved `i16`
    /// output slice at `(dev_rate, dev_channels)` with linear resampling & channel remapping when needed.
    fn fill_device_i16(
        state: &PullPlayerState,
        out_i16: &mut [i16],
        dev_rate: u32,
        dev_channels: usize,
        scratch: &mut Vec<i16>,
    ) {
        let dev_frames = out_i16.len() / dev_channels.max(1);
        if dev_frames == 0 {
            return;
        }

        if dev_rate == state.sample_rate && dev_channels == state.channels {
            state.render_frames(out_i16);
            return;
        }

        let ratio = (state.sample_rate as f64) / (dev_rate.max(1) as f64);
        let src_frames = ((dev_frames as f64) * ratio).ceil().max(1.0) as usize;
        let src_samples = src_frames * state.channels;
        if scratch.len() < src_samples {
            scratch.resize(src_samples, 0);
        }
        state.render_frames(&mut scratch[..src_samples]);

        let src_ch = state.channels;
        for f in 0..dev_frames {
            let pos = (f as f64) * ratio;
            let i0 = (pos as usize).min(src_frames - 1);
            let i1 = (i0 + 1).min(src_frames - 1);
            let frac = (pos - (i0 as f64)) as f32;
            for c in 0..dev_channels {
                let sc = if src_ch == 1 { 0 } else { c.min(src_ch - 1) };
                let s0 = scratch[i0 * src_ch + sc] as f32;
                let s1 = scratch[i1 * src_ch + sc] as f32;
                let mixed = s0 + (s1 - s0) * frac;
                out_i16[f * dev_channels + c] = mixed.clamp(-32768.0, 32767.0).round() as i16;
            }
        }
    }

    /// Native desktop audio player backed by `cpal` (WASAPI on Windows, CoreAudio on macOS,
    /// ALSA/Pulse/PipeWire on Linux).
    pub struct CpalAudioPlayer {
        provider: Arc<dyn AudioProvider>,
        state: Arc<PullPlayerState>,
        stream: Option<Stream>,
    }

    impl CpalAudioPlayer {
        /// Construct a `CpalAudioPlayer` and open the default system audio output stream.
        pub fn new(provider: Arc<dyn AudioProvider>) -> Result<Self> {
            let state = Arc::new(PullPlayerState::new(Arc::clone(&provider)));
            let mut player = Self {
                provider,
                state,
                stream: None,
            };
            player.open()?;
            Ok(player)
        }

        /// Access the underlying audio provider.
        pub fn provider(&self) -> &Arc<dyn AudioProvider> {
            &self.provider
        }
    }

    impl AudioPlayer for CpalAudioPlayer {
        fn open(&mut self) -> Result<()> {
            if self.stream.is_some() {
                return Ok(());
            }

            let host = cpal::default_host();
            let device = host
                .default_output_device()
                .ok_or_else(|| AudioError::PlayerOpen("No default audio output device".into()))?;

            let target_ch = self.state.channels as u16;
            let target_sr = self.state.sample_rate;

            // Prefer an exact match for provider channels & sample rate when supported by device.
            let chosen_config = device
                .supported_output_configs()
                .ok()
                .and_then(|mut configs| {
                    configs.find_map(|range| {
                        let fmt = range.sample_format();
                        let fmt_ok = matches!(
                            fmt,
                            SampleFormat::F32 | SampleFormat::I16 | SampleFormat::U16
                        );
                        if fmt_ok
                            && range.channels() == target_ch
                            && range.min_sample_rate().0 <= target_sr
                            && range.max_sample_rate().0 >= target_sr
                        {
                            Some(range.with_sample_rate(SampleRate(target_sr)))
                        } else {
                            None
                        }
                    })
                });

            let supported = match chosen_config {
                Some(cfg) => cfg,
                None => device
                    .default_output_config()
                    .map_err(|e| AudioError::PlayerOpen(format!("Default output config failed: {e}")))?,
            };

            let sample_format = supported.sample_format();
            let stream_config: StreamConfig = supported.into();
            let dev_rate = stream_config.sample_rate.0;
            let dev_channels = stream_config.channels as usize;
            let state = Arc::clone(&self.state);

            let err_fn = |err: cpal::StreamError| {
                tracing::error!("cpal output stream error: {err}");
            };

            let stream = match sample_format {
                SampleFormat::F32 => {
                    let mut i16_buf: Vec<i16> = Vec::new();
                    let mut scratch: Vec<i16> = Vec::new();
                    device
                        .build_output_stream(
                            &stream_config,
                            move |data: &mut [f32], _: &cpal::OutputCallbackInfo| {
                                if i16_buf.len() < data.len() {
                                    i16_buf.resize(data.len(), 0);
                                }
                                fill_device_i16(
                                    &state,
                                    &mut i16_buf[..data.len()],
                                    dev_rate,
                                    dev_channels,
                                    &mut scratch,
                                );
                                for (out, &s) in data.iter_mut().zip(i16_buf.iter()) {
                                    *out = (s as f32) / 32768.0_f32;
                                }
                            },
                            err_fn,
                            None,
                        )
                        .map_err(|e| AudioError::PlayerOpen(format!("Build F32 stream failed: {e}")))?
                }
                SampleFormat::I16 => {
                    let mut scratch: Vec<i16> = Vec::new();
                    device
                        .build_output_stream(
                            &stream_config,
                            move |data: &mut [i16], _: &cpal::OutputCallbackInfo| {
                                fill_device_i16(&state, data, dev_rate, dev_channels, &mut scratch);
                            },
                            err_fn,
                            None,
                        )
                        .map_err(|e| AudioError::PlayerOpen(format!("Build I16 stream failed: {e}")))?
                }
                SampleFormat::U16 => {
                    let mut i16_buf: Vec<i16> = Vec::new();
                    let mut scratch: Vec<i16> = Vec::new();
                    device
                        .build_output_stream(
                            &stream_config,
                            move |data: &mut [u16], _: &cpal::OutputCallbackInfo| {
                                if i16_buf.len() < data.len() {
                                    i16_buf.resize(data.len(), 0);
                                }
                                fill_device_i16(
                                    &state,
                                    &mut i16_buf[..data.len()],
                                    dev_rate,
                                    dev_channels,
                                    &mut scratch,
                                );
                                for (out, &s) in data.iter_mut().zip(i16_buf.iter()) {
                                    *out = (s as i32 + 32768) as u16;
                                }
                            },
                            err_fn,
                            None,
                        )
                        .map_err(|e| AudioError::PlayerOpen(format!("Build U16 stream failed: {e}")))?
                }
                other => {
                    return Err(AudioError::PlayerOpen(format!(
                        "Unsupported cpal output sample format: {other:?}"
                    )));
                }
            };

            stream
                .play()
                .map_err(|e| AudioError::PlayerOpen(format!("Start cpal stream failed: {e}")))?;
            self.stream = Some(stream);
            Ok(())
        }

        fn play(&mut self, start: i64, count: i64) {
            self.state.play(start, count);
        }

        fn stop(&mut self) {
            self.state.stop();
        }

        fn is_playing(&self) -> bool {
            self.state.is_playing()
        }

        fn get_end_position(&self) -> i64 {
            self.state.get_end_position()
        }

        fn get_current_position(&self) -> i64 {
            self.state.get_current_position()
        }

        fn set_end_position(&mut self, pos: i64) {
            self.state.set_end_position(pos);
        }

        fn set_volume(&mut self, volume: f64) {
            self.state.set_volume(volume);
        }

        fn set_playback_speed(&mut self, speed: f64) {
            self.state.set_playback_speed(speed);
        }
    }
}

#[cfg(not(target_os = "android"))]
pub use desktop_cpal::CpalAudioPlayer;

/// Create the default platform audio player for `provider`.
///
/// On desktop platforms (Windows, macOS, Linux) this opens [`CpalAudioPlayer`];
/// on Android it returns [`PullAudioPlayer`] (driven by the host's Oboe/AudioTrack callback).
pub fn open_default_audio_player(provider: Arc<dyn AudioProvider>) -> Result<Box<dyn AudioPlayer>> {
    #[cfg(not(target_os = "android"))]
    {
        Ok(Box::new(CpalAudioPlayer::new(provider)?))
    }
    #[cfg(target_os = "android")]
    {
        Ok(Box::new(PullAudioPlayer::new(provider)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::DummyAudioProvider;

    #[test]
    fn host_pull_handle_drives_the_attached_controller_player() {
        let mut player: Box<dyn AudioPlayer> =
            Box::new(PullAudioPlayer::new(Arc::new(DummyAudioProvider::noise())));
        let output = player.pull_handle().unwrap();
        player.play(125, 256);
        let mut pcm = [0_i16; 128];
        assert_eq!(output.render_frames(&mut pcm), 128);
        assert!(pcm.iter().any(|&sample| sample != 0));
        assert_eq!(player.get_current_position(), 253);
        player.stop();
        assert_eq!(output.render_frames(&mut pcm), 0);
        assert!(pcm.iter().all(|&sample| sample == 0));
    }
}
