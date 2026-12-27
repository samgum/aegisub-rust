//! `aegisub-audio`: Cross-platform audio decoding, playback, pitch-preserving WSOLA tempo
//! stretching, FFT, waveform/spectrum rendering, dialogue/karaoke timing controllers, and
//! silence-aware audio chunking for `aegisub-rust` (SGMY Fork v3.5.1).
//!
//! Portable across Windows, macOS, Linux, and Android (`aarch64-linux-android`).

pub mod chunker;
pub mod colorscheme;
pub mod error;
pub mod fft;
pub mod player;
pub mod provider;
pub mod renderer;
pub mod safety;
pub mod tempo;
pub mod timing;

// Top-level re-exports
pub use chunker::{
    build_wav_from_mono_pcm, extract_mono_16k_wav, plan_silence_aware_chunks, AudioChunk,
    ChunkPlan, TARGET_SAMPLE_RATE,
};
pub use colorscheme::{
    AudioColorScheme, AudioColorSchemePreset, AudioRenderingStyle, AudioSchemeUiColors,
    AudioStyleRangeMerger, HslPaletteParams, AUDIO_STYLE_COUNT,
};
pub use error::{AudioError, Result};
pub use fft::FftProcessor;
#[cfg(not(target_os = "android"))]
pub use player::CpalAudioPlayer;
pub use player::{
    open_default_audio_player, AndroidAudioPlayer, AudioPlayer, PullAudioPlayer,
};
pub use provider::{
    create_convert_audio_provider, get_audio, get_audio_i16, get_audio_with_volume,
    open_audio_provider, save_audio_clip, AudioProvider, DummyAudioProvider,
    HdCacheAudioProvider, LockAudioProvider, MonoDownmixAudioProvider, PcmAudioProvider,
    RamCacheAudioProvider, SymphoniaAudioProvider, DUMMY_AUDIO_FRAMES, RAM_CACHE_BLOCK_SIZE,
};
pub use renderer::{
    ms_per_pixel, zoom_level_to_factor, AudioSpectrumRenderer, AudioWaveformRenderer, FreqCurve,
    Rgb24Tile, WaveformStyle, BASE_MS_PER_PIXEL, BASE_PIXELS_PER_SECOND, MAX_ZOOM_LEVEL,
    MIN_ZOOM_LEVEL, SPECTRUM_DERIVATION_DIST, SPECTRUM_DERIVATION_SIZE, SPECTRUM_FREF_POS,
};
pub use safety::{
    apply_gain_limiter, clamp_playback_speed, clean_volume, convert_float_to_int16_limited,
    playback_speed_selection, slider_to_volume_or_zoom, to_int16, INT16_MAX, INT16_MIN,
    MAX_PLAYBACK_SPEED, MAX_PREVIEW_VOLUME, MIN_PLAYBACK_SPEED, PLAYBACK_SPEED_PRESETS,
    PREVIEW_CEILING, SOUNDTOUCH_INPUT_HEADROOM,
};
pub use tempo::{TempoProcessor, WsolaStretcher};
pub use timing::{
    AudioController, AudioLabel, AudioMarker, DialogueTimingController, DialogueTimingLine,
    KaraokeTimingController, MarkerFeet, MarkerHandle, MarkerKind, NextMode, PlaybackMode,
    TimeRange,
};

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::PI;
    use std::fs;
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;
    use std::thread;
    use std::time::Duration;

    // ========================================================================
    // Test Helper Providers (matching upstream tests/tests/audio.cpp)
    // ========================================================================

    struct TestU16Provider {
        channels: i32,
        num_sample_frames: i64,
        sample_rate: i32,
        bias: i64,
    }

    impl TestU16Provider {
        fn new(duration_secs: i64, sample_rate: i32, channels: i32) -> Self {
            Self {
                channels,
                num_sample_frames: duration_secs * 48000,
                sample_rate,
                bias: 0,
            }
        }
    }

    impl AudioProvider for TestU16Provider {
        fn channels(&self) -> i32 {
            self.channels
        }
        fn num_sample_frames(&self) -> i64 {
            self.num_sample_frames
        }
        fn sample_rate(&self) -> i32 {
            self.sample_rate
        }
        fn bytes_per_sample(&self) -> i32 {
            2
        }
        fn float_samples(&self) -> bool {
            false
        }
        fn fill_buffer(&self, buf: &mut [u8], start: i64, count: i64) {
            let mut off = 0usize;
            for frame in start..(start + count) {
                let sample = (frame.wrapping_add(self.bias)) as u16;
                let bytes = sample.to_ne_bytes();
                for _ in 0..self.channels {
                    buf[off..off + 2].copy_from_slice(&bytes);
                    off += 2;
                }
            }
        }
    }

    struct TestU8Provider {
        num_sample_frames: i64,
        bias: i64,
    }

    impl TestU8Provider {
        fn new(bias: i64) -> Self {
            Self {
                num_sample_frames: 90 * 48000,
                bias,
            }
        }
    }

    impl AudioProvider for TestU8Provider {
        fn channels(&self) -> i32 {
            1
        }
        fn num_sample_frames(&self) -> i64 {
            self.num_sample_frames
        }
        fn sample_rate(&self) -> i32 {
            48000
        }
        fn bytes_per_sample(&self) -> i32 {
            1
        }
        fn float_samples(&self) -> bool {
            false
        }
        fn fill_buffer(&self, buf: &mut [u8], start: i64, count: i64) {
            for (i, frame) in (start..(start + count)).enumerate() {
                buf[i] = (frame.wrapping_add(self.bias)) as u8;
            }
        }
    }

    struct TestU32Provider {
        num_sample_frames: i64,
        bias: i64,
    }

    impl AudioProvider for TestU32Provider {
        fn channels(&self) -> i32 {
            1
        }
        fn num_sample_frames(&self) -> i64 {
            self.num_sample_frames
        }
        fn sample_rate(&self) -> i32 {
            48000
        }
        fn bytes_per_sample(&self) -> i32 {
            4
        }
        fn float_samples(&self) -> bool {
            false
        }
        fn fill_buffer(&self, buf: &mut [u8], start: i64, count: i64) {
            for (i, frame) in (start..(start + count)).enumerate() {
                let val = (frame.wrapping_add(self.bias)) as u32;
                buf[i * 4..i * 4 + 4].copy_from_slice(&val.to_ne_bytes());
            }
        }
    }

    struct FloatProvider<const IS_F64: bool>;

    impl<const IS_F64: bool> AudioProvider for FloatProvider<IS_F64> {
        fn channels(&self) -> i32 {
            1
        }
        fn num_sample_frames(&self) -> i64 {
            90 * 480000
        }
        fn sample_rate(&self) -> i32 {
            480000
        }
        fn bytes_per_sample(&self) -> i32 {
            if IS_F64 {
                8
            } else {
                4
            }
        }
        fn float_samples(&self) -> bool {
            true
        }
        fn fill_buffer(&self, buf: &mut [u8], start: i64, count: i64) {
            for (i, frame) in (start..(start + count)).enumerate() {
                let shifted = frame + (i16::MIN as i64);
                let denom = if shifted < 0 {
                    -(i16::MIN as f64)
                } else {
                    i16::MAX as f64
                };
                let val = (shifted as f64) / denom;
                if IS_F64 {
                    buf[i * 8..i * 8 + 8].copy_from_slice(&val.to_ne_bytes());
                } else {
                    buf[i * 4..i * 4 + 4].copy_from_slice(&(val as f32).to_ne_bytes());
                }
            }
        }
    }

    struct SineWaveProvider {
        sample_rate: i32,
        channels: i32,
        num_frames: i64,
        freq_hz: f64,
        amplitude: f64,
    }

    impl AudioProvider for SineWaveProvider {
        fn channels(&self) -> i32 {
            self.channels
        }
        fn num_sample_frames(&self) -> i64 {
            self.num_frames
        }
        fn sample_rate(&self) -> i32 {
            self.sample_rate
        }
        fn bytes_per_sample(&self) -> i32 {
            2
        }
        fn float_samples(&self) -> bool {
            false
        }
        fn fill_buffer(&self, buf: &mut [u8], start: i64, count: i64) {
            let mut off = 0usize;
            for frame in start..(start + count) {
                let t = (frame as f64) / (self.sample_rate as f64);
                let s = ((2.0 * PI * self.freq_hz * t).sin() * self.amplitude).round() as i16;
                let bytes = s.to_ne_bytes();
                for _ in 0..self.channels {
                    buf[off..off + 2].copy_from_slice(&bytes);
                    off += 2;
                }
            }
        }
    }

    // ========================================================================
    // Port of ALL 24 Upstream Tests from tests/tests/audio.cpp
    // ========================================================================

    // 1. lagi_audio::dummy_blank
    #[test]
    fn lagi_audio_dummy_blank() {
        let provider = DummyAudioProvider::open("dummy-audio:").unwrap();
        let mut buff = [1u8; 1024];
        provider.get_audio(&mut buff, 12356, 512);
        assert!(buff.iter().all(|&b| b == 0));
    }

    // 2. lagi_audio::dummy_noise
    #[test]
    fn lagi_audio_dummy_noise() {
        let short=DummyAudioProvider::open("dummy-audio:noise?sr=44100&ln=2116800").unwrap();
        assert_eq!(short.num_sample_frames(),2116800);
        let provider = DummyAudioProvider::open("dummy-audio:noise?").unwrap();
        let mut buff = [0u8; 1024];
        provider.get_audio(&mut buff, 12356, 512);
        assert!(buff.iter().any(|&b| b != 0));
        // Deterministic & bounded within [-5000, 5000]
        let mut buff2 = [0u8; 1024];
        provider.get_audio(&mut buff2, 12356, 512);
        assert_eq!(buff, buff2);
        for chunk in buff.chunks_exact(2) {
            let s = i16::from_ne_bytes([chunk[0], chunk[1]]);
            assert!((-5000..=5000).contains(&s));
        }
    }

    // 3. lagi_audio::dummy_rejects_non_dummy_url
    #[test]
    fn lagi_audio_dummy_rejects_non_dummy_url() {
        assert!(DummyAudioProvider::open("/tmp").is_none());
    }

    // 4. lagi_audio::before_sample_zero
    #[test]
    fn lagi_audio_before_sample_zero() {
        let provider = TestU16Provider::new(90, 48000, 1);
        let mut buff = [1u16; 16];
        let mut raw = [1u8; 32];
        provider.get_audio(&mut raw, -8, 16);
        for (dst, ch) in buff.iter_mut().zip(raw.chunks_exact(2)) {
            *dst = u16::from_ne_bytes([ch[0], ch[1]]);
        }
        for i in 0..8 {
            assert_eq!(0, buff[i]);
        }
        for i in 8..16 {
            assert_eq!((i - 8) as u16, buff[i]);
        }
    }

    // 5. lagi_audio::before_sample_zero_8bit
    #[test]
    fn lagi_audio_before_sample_zero_8bit() {
        let provider = TestU8Provider::new(128);
        let mut buff = [1u8; 16];
        provider.get_audio(&mut buff, -8, 16);
        for i in 0..8 {
            assert_eq!(128, buff[i]);
        }
        for i in 8..16 {
            assert_eq!((128 + i - 8) as u8, buff[i]);
        }
    }

    // 6. lagi_audio::after_end
    #[test]
    fn lagi_audio_after_end() {
        let provider = TestU16Provider::new(1, 48000, 1);
        let mut raw = [1u8; 32];
        provider.get_audio(&mut raw, provider.num_sample_frames() - 8, 16);
        let buff: Vec<u16> = raw
            .chunks_exact(2)
            .map(|c| u16::from_ne_bytes([c[0], c[1]]))
            .collect();
        for i in 0..8 {
            assert_ne!(0, buff[i]);
        }
        for i in 8..16 {
            assert_eq!(0, buff[i]);
        }
    }

    // 7. lagi_audio::save_audio_clip
    #[test]
    fn lagi_audio_save_audio_clip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("save_clip.wav");
        let provider = DummyAudioProvider::noise();
        save_audio_clip(&provider, &path, 60 * 60 * 1000, (60 * 60 + 10) * 1000).unwrap();
        let meta = fs::metadata(&path).unwrap();
        assert_eq!(10 * 44100 * 2 + 44, meta.len());
    }

    // 8. lagi_audio::save_audio_clip_out_of_audio_range
    #[test]
    fn lagi_audio_save_audio_clip_out_of_audio_range() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("save_clip_range.wav");
        let provider = DummyAudioProvider::noise();
        let end_time = 150 * 60 * 1000;

        // Start time after end of clip: empty WAV (44-byte header only)
        save_audio_clip(&provider, &path, end_time, end_time + 1).unwrap();
        assert_eq!(44, fs::metadata(&path).unwrap().len());

        // Start time >= end time: empty WAV
        save_audio_clip(&provider, &path, end_time - 1, end_time - 1).unwrap();
        assert_eq!(44, fs::metadata(&path).unwrap().len());

        // Start inside clip, end past end of clip: save only existing part (1s)
        save_audio_clip(&provider, &path, end_time - 1000, end_time + 1000).unwrap();
        assert_eq!(44100 * 2 + 44, fs::metadata(&path).unwrap().len());
    }

    // 9. lagi_audio::get_with_volume
    #[test]
    fn lagi_audio_get_with_volume() {
        let provider = TestU16Provider::new(90, 48000, 1);
        let mut buff = [0i16; 4];

        get_audio_with_volume(&provider, &mut buff, 0, 4, 1.0).unwrap();
        assert_eq!([0, 1, 2, 3], buff);

        get_audio_with_volume(&provider, &mut buff, 0, 4, 0.0).unwrap();
        assert_eq!([0, 0, 0, 0], buff);

        get_audio_with_volume(&provider, &mut buff, 0, 4, 2.0).unwrap();
        assert_eq!([0, 2, 4, 6], buff);
    }

    // 10. lagi_audio::volume_should_clamp_rather_than_wrap
    #[test]
    fn lagi_audio_volume_should_clamp_rather_than_wrap() {
        let provider = TestU16Provider::new(90, 48000, 1);
        let mut buff = [0i16; 1];
        get_audio_with_volume(&provider, &mut buff, 30000, 1, 2.0).unwrap();
        assert_eq!(i16::MAX, buff[0]);
    }

    // 11. lagi_audio::ram_cache
    #[test]
    fn lagi_audio_ram_cache() {
        let src = Arc::new(TestU16Provider::new(90, 48000, 3));
        let provider = RamCacheAudioProvider::new(src);
        assert_eq!(3, provider.channels());
        assert_eq!(90 * 48000, provider.num_sample_frames());
        assert_eq!(48000, provider.sample_rate());
        assert_eq!(2, provider.bytes_per_sample());
        assert!(!provider.float_samples());
        assert!(!provider.needs_cache());

        while provider.decoded_sample_frames() != provider.num_sample_frames() {
            thread::sleep(Duration::from_millis(1));
        }

        let start = (1_i64 << 22) - 256;
        let mut raw = vec![0u8; 3 * 512 * 2];
        provider.get_audio(&mut raw, start, 512);
        let buff: Vec<u16> = raw
            .chunks_exact(2)
            .map(|c| u16::from_ne_bytes([c[0], c[1]]))
            .collect();

        for i in 0..512usize {
            let expected = (start + i as i64) as u16;
            assert_eq!(expected, buff[3 * i]);
            assert_eq!(expected, buff[3 * i + 1]);
            assert_eq!(expected, buff[3 * i + 2]);
        }
    }

    // 12. lagi_audio::hd_cache
    #[test]
    fn lagi_audio_hd_cache() {
        let dir = tempfile::tempdir().unwrap();
        let src = Arc::new(TestU16Provider::new(90, 48000, 3));
        let provider = HdCacheAudioProvider::new(src, dir.path()).unwrap();

        while provider.decoded_sample_frames() != provider.num_sample_frames() {
            thread::sleep(Duration::from_millis(1));
        }

        let start = (1_i64 << 22) - 256;
        let mut raw = vec![0u8; 3 * 512 * 2];
        provider.get_audio(&mut raw, start, 512);
        let buff: Vec<u16> = raw
            .chunks_exact(2)
            .map(|c| u16::from_ne_bytes([c[0], c[1]]))
            .collect();

        for i in 0..512usize {
            let expected = (start + i as i64) as u16;
            assert_eq!(expected, buff[3 * i]);
            assert_eq!(expected, buff[3 * i + 1]);
            assert_eq!(expected, buff[3 * i + 2]);
        }

        let cache_path = provider.cache_path().to_path_buf();
        assert!(cache_path.exists());
        drop(provider);
        assert!(!cache_path.exists());
    }

    // 13. lagi_audio::convert_8bit
    #[test]
    fn lagi_audio_convert_8bit() {
        let src = Arc::new(TestU8Provider::new(0));
        let provider = create_convert_audio_provider(src).unwrap();
        let mut data = [0i16; 256];
        get_audio_i16(provider.as_ref(), &mut data, 0, 256);
        for i in 0..256 {
            assert_eq!(((i as i32 - 128) * 256) as i16, data[i]);
        }
    }

    // 14. lagi_audio::convert_32bit
    #[test]
    fn lagi_audio_convert_32bit() {
        let src = Arc::new(TestU32Provider {
            num_sample_frames: 100_000 * 48_000,
            bias: i32::MIN as i64,
        });
        let provider = create_convert_audio_provider(src).unwrap();

        let mut sample = [0i16; 1];
        get_audio_i16(provider.as_ref(), &mut sample, 0, 1);
        assert_eq!(i16::MIN, sample[0]);

        get_audio_i16(provider.as_ref(), &mut sample, 1_i64 << 31, 1);
        assert_eq!(0, sample[0]);

        get_audio_i16(provider.as_ref(), &mut sample, (1_i64 << 32) - 1, 1);
        assert_eq!(i16::MAX, sample[0]);
    }

    // 15. lagi_audio::sample_doubling
    #[test]
    fn lagi_audio_sample_doubling() {
        struct LowRateProvider;
        impl AudioProvider for LowRateProvider {
            fn channels(&self) -> i32 {
                1
            }
            fn num_sample_frames(&self) -> i64 {
                90 * 20000
            }
            fn sample_rate(&self) -> i32 {
                20000
            }
            fn bytes_per_sample(&self) -> i32 {
                2
            }
            fn float_samples(&self) -> bool {
                false
            }
            fn fill_buffer(&self, buf: &mut [u8], start: i64, count: i64) {
                for (i, frame) in (start..(start + count)).enumerate() {
                    let s = (frame * 2) as i16;
                    buf[i * 2..i * 2 + 2].copy_from_slice(&s.to_ne_bytes());
                }
            }
        }

        let provider = create_convert_audio_provider(Arc::new(LowRateProvider)).unwrap();
        assert_eq!(40000, provider.sample_rate());

        let mut samples = [0i16; 6];
        for k in 0..6i64 {
            for i in k..6i64 {
                samples.fill(0);
                get_audio_i16(provider.as_ref(), &mut samples, k, i - k);
                for j in 0..(i - k) as usize {
                    assert_eq!((j as i64 + k) as i16, samples[j]);
                }
                for j in (i - k) as usize..(6 - k) as usize {
                    assert_eq!(0, samples[j]);
                }
            }
        }
    }

    // 16. lagi_audio::stereo_downmix
    #[test]
    fn lagi_audio_stereo_downmix() {
        struct StereoProvider;
        impl AudioProvider for StereoProvider {
            fn channels(&self) -> i32 {
                2
            }
            fn num_sample_frames(&self) -> i64 {
                90 * 480000
            }
            fn sample_rate(&self) -> i32 {
                480000
            }
            fn bytes_per_sample(&self) -> i32 {
                2
            }
            fn float_samples(&self) -> bool {
                false
            }
            fn fill_buffer(&self, buf: &mut [u8], start: i64, count: i64) {
                for (i, frame) in (start..(start + count)).enumerate() {
                    let s0 = (frame * 2) as i16;
                    let s1 = 0i16;
                    buf[i * 4..i * 4 + 2].copy_from_slice(&s0.to_ne_bytes());
                    buf[i * 4 + 2..i * 4 + 4].copy_from_slice(&s1.to_ne_bytes());
                }
            }
        }

        let provider = MonoDownmixAudioProvider::new(Arc::new(StereoProvider));
        assert_eq!(1, provider.channels());
        let mut samples = [0i16; 100];
        get_audio_i16(&provider, &mut samples, 0, 100);
        for i in 0..100 {
            assert_eq!(i as i16, samples[i]);
        }
    }

    // 17. lagi_audio::float_conversion
    #[test]
    fn lagi_audio_float_conversion() {
        let provider = create_convert_audio_provider(Arc::new(FloatProvider::<false>)).unwrap();
        assert!(!provider.float_samples());
        let mut samples = vec![0i16; 1 << 16];
        get_audio_i16(provider.as_ref(), &mut samples, 0, 1 << 16);
        for i in 0..(1 << 16) {
            assert_eq!((i as i32 + i16::MIN as i32) as i16, samples[i]);
        }
    }

    // 18. lagi_audio::double_conversion
    #[test]
    fn lagi_audio_double_conversion() {
        let provider = create_convert_audio_provider(Arc::new(FloatProvider::<true>)).unwrap();
        assert!(!provider.float_samples());
        let mut samples = vec![0i16; 1 << 16];
        get_audio_i16(provider.as_ref(), &mut samples, 0, 1 << 16);
        for i in 0..(1 << 16) {
            assert_eq!((i as i32 + i16::MIN as i32) as i16, samples[i]);
        }
    }

    // 19. lagi_audio::pcm_simple
    #[test]
    fn lagi_audio_pcm_simple() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pcm_simple.wav");
        let src = TestU16Provider::new(90, 48000, 1);
        save_audio_clip(&src, &path, 0, 1000).unwrap();

        let provider = PcmAudioProvider::open(&path).unwrap();
        assert_eq!(1, provider.channels());
        assert_eq!(48000, provider.num_sample_frames());
        assert_eq!(48000, provider.sample_rate());
        assert_eq!(2, provider.bytes_per_sample());
        assert!(!provider.float_samples());
        assert!(!provider.needs_cache());

        for i in 0..100i64 {
            let mut raw = [0u8; 2];
            provider.get_audio(&mut raw, i, 1);
            assert_eq!(i as u16, u16::from_ne_bytes(raw));
        }
    }

    // 20. lagi_audio::pcm_truncated
    #[test]
    fn lagi_audio_pcm_truncated() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pcm_truncated.wav");
        let src = TestU16Provider::new(90, 48000, 1);
        save_audio_clip(&src, &path, 0, 1000).unwrap();

        let full = fs::read(&path).unwrap();
        fs::write(&path, &full[..1000]).unwrap();

        let provider = PcmAudioProvider::open(&path).unwrap();
        assert_eq!(48000, provider.num_sample_frames());

        let sample_count = (1000 - 44) / 2;
        let mut raw = [0u8; 2];
        provider.get_audio(&mut raw, sample_count - 1, 1);
        assert_eq!((sample_count - 1) as u16, u16::from_ne_bytes(raw));

        provider.get_audio(&mut raw, sample_count, 1);
        assert_eq!(0, u16::from_ne_bytes(raw));
    }

    const RIFF_HDR: &[u8] = b"RIFF\x00\x00\x00\x60WAVE";
    const FMT_VALID: &[u8] =
        b"fmt \x10\x00\x00\x00\x01\x00\x01\x00\x10\x00\x00\x00\x20\x00\x00\x00\x02\x00\x10\x00";
    const DATA_VALID: &[u8] = b"data\x01\x00\x00\x00\x00\x00";

    // 21. lagi_audio::pcm_incomplete
    #[test]
    fn lagi_audio_pcm_incomplete() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pcm_incomplete.wav");

        assert!(matches!(
            PcmAudioProvider::open(&path),
            Err(AudioError::FileNotFound(_))
        ));

        fs::write(&path, b"").unwrap();
        assert!(matches!(
            PcmAudioProvider::open(&path),
            Err(AudioError::DataNotFound(_))
        ));

        // Invalid tags
        fs::write(&path, b"ASDF").unwrap();
        assert!(matches!(
            PcmAudioProvider::open(&path),
            Err(AudioError::DataNotFound(_))
        ));

        fs::write(&path, b"RIFF\x00\x00\x00\x60ASDF").unwrap();
        assert!(matches!(
            PcmAudioProvider::open(&path),
            Err(AudioError::DataNotFound(_))
        ));

        // Incomplete files
        let mut valid_file = Vec::new();
        valid_file.extend_from_slice(RIFF_HDR);
        valid_file.extend_from_slice(FMT_VALID);
        valid_file.extend_from_slice(DATA_VALID);

        for i in 0..(valid_file.len() - 3) {
            fs::write(&path, &valid_file[..i]).unwrap();
            assert!(
                matches!(
                    PcmAudioProvider::open(&path),
                    Err(AudioError::DataNotFound(_))
                ),
                "Expected DataNotFound at truncation len {i}"
            );
        }

        // fmt must come before data
        let mut data_first = Vec::new();
        data_first.extend_from_slice(RIFF_HDR);
        data_first.extend_from_slice(b"data\x00\x00\x00\x60");
        fs::write(&path, &data_first).unwrap();
        assert!(matches!(
            PcmAudioProvider::open(&path),
            Err(AudioError::Provider(_))
        ));

        // Bad compression format (2 != PCM 1)
        let mut bad_comp = Vec::new();
        bad_comp.extend_from_slice(RIFF_HDR);
        bad_comp.extend_from_slice(b"fmt \x60\x00\x00\x00\x02\x00");
        fs::write(&path, &bad_comp).unwrap();
        assert!(matches!(
            PcmAudioProvider::open(&path),
            Err(AudioError::Provider(_))
        ));

        // Multiple fmt chunks not supported
        let mut dup_fmt = Vec::new();
        dup_fmt.extend_from_slice(RIFF_HDR);
        dup_fmt.extend_from_slice(FMT_VALID);
        dup_fmt.extend_from_slice(FMT_VALID);
        fs::write(&path, &dup_fmt).unwrap();
        assert!(matches!(
            PcmAudioProvider::open(&path),
            Err(AudioError::Provider(_))
        ));
    }

    // 22. lagi_audio::multiple_data_chunks
    #[test]
    fn lagi_audio_multiple_data_chunks() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("multiple_data.wav");

        let mut bytes = Vec::new();
        bytes.extend_from_slice(RIFF_HDR);
        bytes.extend_from_slice(FMT_VALID);
        bytes.extend_from_slice(b"data\x02\x00\x00\x00\x01\x00");
        bytes.extend_from_slice(b"data\x02\x00\x00\x00\x02\x00");
        bytes.extend_from_slice(b"data\x02\x00\x00\x00\x03\x00");
        fs::write(&path, &bytes).unwrap();

        let provider = PcmAudioProvider::open(&path).unwrap();
        assert_eq!(3, provider.num_sample_frames());

        let mut samples = [0i16; 3];
        get_audio_i16(&provider, &mut samples, 0, 3);
        assert_eq!([1, 2, 3], samples);

        samples[1] = 5;
        get_audio_i16(&provider, &mut samples, 2, 1);
        assert_eq!(3, samples[0]);
        assert_eq!(5, samples[1]);

        get_audio_i16(&provider, &mut samples, 1, 1);
        assert_eq!(2, samples[0]);
        assert_eq!(5, samples[1]);

        get_audio_i16(&provider, &mut samples, 0, 1);
        assert_eq!(1, samples[0]);
        assert_eq!(5, samples[1]);
    }

    const WAVE64_FILE: &[u8] = b"\
        riff\x2e\x91\xcf\x11\xa5\xd6\x28\xdb\x04\xc1\x00\x00\
        \x74\x00\x00\x00\x00\x00\x00\x00\
        wave\xf3\xac\xd3\x11\x8c\xd1\x00\xc0\x4f\x8e\xdb\x8a\
        fmt \xf3\xac\xd3\x11\x8c\xd1\x00\xc0\x4f\x8e\xdb\x8a\
        \x30\x00\x00\x00\x00\x00\x00\x00\
        \x01\x00\x01\x00\x10\x00\x00\x00\x20\x00\x00\x00\x02\x00\x10\x00\x00\x00\x00\x00\x00\x00\x00\x00\
        data\xf3\xac\xd3\x11\x8c\xd1\x00\xc0\x4f\x8e\xdb\x8a\
        \x1c\x00\x00\x00\x00\x00\x00\x00\
        \x01\x00\x02\x00";

    // 23. lagi_audio::wave64_simple
    #[test]
    fn lagi_audio_wave64_simple() {
        assert_eq!(116, WAVE64_FILE.len());
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("w64_valid.w64");
        fs::write(&path, WAVE64_FILE).unwrap();

        let provider = PcmAudioProvider::open(&path).unwrap();
        assert_eq!(2, provider.num_sample_frames());

        let mut samples = [0i16; 2];
        get_audio_i16(&provider, &mut samples, 0, 2);
        assert_eq!([1, 2], samples);
    }

    // 24. lagi_audio::wave64_truncated
    #[test]
    fn lagi_audio_wave64_truncated() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("w64_truncated.w64");

        // Invalid until at least 1 complete 2-byte sample exists (len 114)
        for i in 0..=(WAVE64_FILE.len() - 3) {
            fs::write(&path, &WAVE64_FILE[..i]).unwrap();
            assert!(
                matches!(
                    PcmAudioProvider::open(&path),
                    Err(AudioError::DataNotFound(_))
                ),
                "Expected DataNotFound at wave64 len {i}"
            );
        }

        // At 114 bytes (2 bytes of data = 1 sample), opening succeeds
        fs::write(&path, &WAVE64_FILE[..(WAVE64_FILE.len() - 2)]).unwrap();
        let provider = PcmAudioProvider::open(&path).unwrap();
        let mut sample = [0i16; 1];
        get_audio_i16(&provider, &mut sample, 0, 1);
        assert_eq!(1, sample[0]);
    }

    // ========================================================================
    // Extended Parity Tests: Safety, WSOLA Tempo, Player, FFT, Colorscheme,
    // Renderers, Timing Controllers, Chunker, and Symphonia
    // ========================================================================

    #[test]
    fn safety_gain_limiter_and_sliders() {
        assert_eq!(PLAYBACK_SPEED_PRESETS.len(), 11);
        assert_eq!(playback_speed_selection(100), 3);
        assert_eq!(playback_speed_selection(400), 10);
        assert_eq!(playback_speed_selection(999), 3);

        assert!((slider_to_volume_or_zoom(50) - 1.0).abs() < 1e-12);
        assert!((slider_to_volume_or_zoom(100) - 8.0).abs() < 1e-12);
        assert!((slider_to_volume_or_zoom(0) - (1.0 / 50.0_f64).powi(3)).abs() < 1e-12);

        assert_eq!(clean_volume(f64::NAN), 1.0);
        assert_eq!(clean_volume(f64::INFINITY), 1.0);
        assert_eq!(clean_volume(-5.0), 0.0);
        assert_eq!(clean_volume(20.0), MAX_PREVIEW_VOLUME);

        // Peak limiting at PREVIEW_CEILING = 30145.64
        let mut samples = vec![10000i16, -20000, 15000, 0];
        apply_gain_limiter(&mut samples, 4.0);
        let peak = samples.iter().map(|s| s.unsigned_abs()).max().unwrap();
        assert!(peak <= PREVIEW_CEILING.round() as u16 + 1);
        assert!(peak >= (PREVIEW_CEILING as u16) - 2);
        // Preserves relative ratio: 10000 / -20000 = -0.5
        assert!(((samples[0] as f64) / (samples[1] as f64) + 0.5).abs() < 0.01);

        // Float -> i16 limited conversion
        let src_f = [0.5_f32, -1.0, 0.25];
        let mut dst_i = [0i16; 3];
        convert_float_to_int16_limited(&mut dst_i, &src_f, 2.0);
        assert!(dst_i.iter().all(|&s| (s as f64).abs() <= PREVIEW_CEILING + 1.0));
        assert_eq!(dst_i[1], -(PREVIEW_CEILING.round() as i16));
    }

    #[test]
    fn tempo_wsola_speeds_and_pitch_preservation() {
        let sr = 44100;
        let sine = Arc::new(SineWaveProvider {
            sample_rate: sr,
            channels: 1,
            num_frames: sr as i64 * 2, // 2 seconds
            freq_hz: 440.0,
            amplitude: 16000.0,
        });

        // 1.0x exact bypass
        let mut proc = TempoProcessor::new(sine.clone());
        proc.reset(0, sr as i64, 1.0, 1.0);
        let mut out_1x = Vec::new();
        let mut chunk = vec![0i16; 1024];
        while !proc.is_finished() {
            let n = proc.fill(&mut chunk, 1024);
            out_1x.extend_from_slice(&chunk[..n]);
        }
        assert_eq!(out_1x.len(), sr as usize);

        // 2.0x speed => ~0.5x frames (within 5%), preserving ~440 Hz pitch
        proc.reset(0, sr as i64, 2.0, 1.0);
        let mut out_2x = Vec::new();
        while !proc.is_finished() {
            let n = proc.fill(&mut chunk, 1024);
            out_2x.extend_from_slice(&chunk[..n]);
        }
        let expected_2x = (sr / 2) as usize;
        assert!(
            (out_2x.len() as isize - expected_2x as isize).abs() < (expected_2x as isize / 10),
            "2x output len {} far from {}",
            out_2x.len(),
            expected_2x
        );

        // 0.5x speed => ~2.0x frames (within 10%), preserving ~440 Hz pitch
        proc.reset(0, sr as i64, 0.5, 1.0);
        let mut out_05x = Vec::new();
        while !proc.is_finished() {
            let n = proc.fill(&mut chunk, 1024);
            out_05x.extend_from_slice(&chunk[..n]);
        }
        let expected_05x = (sr * 2) as usize;
        assert!(
            (out_05x.len() as isize - expected_05x as isize).abs() < (expected_05x as isize / 10),
            "0.5x output len {} far from {}",
            out_05x.len(),
            expected_05x
        );

        // Verify pitch preservation of 0.5x stretched signal via FFT (dominant peak near 440 Hz)
        let n_fft = 4096usize;
        let mid_start = out_05x.len() / 3;
        let fft_in: Vec<f32> = out_05x[mid_start..mid_start + n_fft]
            .iter()
            .map(|&s| s as f32 / 32768.0)
            .collect();
        let mut mag = vec![0.0_f32; n_fft / 2];
        let mut fft = FftProcessor::new();
        fft.power_spectrum(&fft_in, &mut mag).unwrap();
        let (peak_bin, _) = mag
            .iter()
            .enumerate()
            .skip(1)
            .max_by(|a, b| a.1.partial_cmp(b.1).unwrap())
            .unwrap();
        let peak_hz = FftProcessor::frequency_at_index(sr as u32, n_fft, peak_bin);
        assert!(
            (peak_hz - 440.0).abs() < 30.0,
            "Expected ~440 Hz pitch after 0.5x WSOLA stretch, got {peak_hz} Hz"
        );
    }

    #[test]
    fn pull_audio_player_and_controller() {
        let sine = Arc::new(SineWaveProvider {
            sample_rate: 48000,
            channels: 2,
            num_frames: 48000 * 5,
            freq_hz: 1000.0,
            amplitude: 12000.0,
        });

        let mut player = PullAudioPlayer::new(sine.clone());
        player.set_volume(1.0);
        player.set_playback_speed(1.0);
        player.play(0, 4800);
        assert!(player.is_playing());
        assert_eq!(player.get_end_position(), 4800);

        let mut buf_i16 = vec![0i16; 2400 * 2];
        let got = player.render_frames(&mut buf_i16);
        assert_eq!(got, 2400);
        assert_eq!(player.get_current_position(), 2400);
        assert!(buf_i16.iter().any(|&s| s != 0));

        let mut buf_f32 = vec![0.0_f32; 2400 * 2];
        let got2 = player.render_frames_f32(&mut buf_f32);
        assert_eq!(got2, 2400);
        assert!(!player.is_playing());

        // AudioController ms<->sample conversion parity
        let mut ctrl = AudioController::new();
        ctrl.set_audio(Some(sine.clone()), Some(Box::new(PullAudioPlayer::new(sine))));
        assert_eq!(ctrl.samples_from_ms(1000), 48000);
        assert_eq!(ctrl.samples_from_ms(1), 48);
        assert_eq!(ctrl.ms_from_samples(48000), 1000);
        assert_eq!(ctrl.duration_ms(), 5000);

        ctrl.set_primary_range(TimeRange::new(500, 1500));
        ctrl.play_primary_range();
        assert!(ctrl.is_playing());
        assert_eq!(ctrl.playback_mode(), PlaybackMode::PrimaryRange);
        ctrl.stop();
        assert!(!ctrl.is_playing());
    }

    #[test]
    fn fft_roundtrip_and_helpers() {
        assert!(!FftProcessor::is_power_of_two(0));
        assert!(!FftProcessor::is_power_of_two(1));
        assert!(FftProcessor::is_power_of_two(2));
        assert!(FftProcessor::is_power_of_two(1024));
        assert!(!FftProcessor::is_power_of_two(1000));
        assert_eq!(FftProcessor::number_of_bits_needed(1024), 10);
        assert_eq!(FftProcessor::reverse_bits(0b1100, 4), 0b0011);
        assert!((FftProcessor::frequency_at_index(48000, 1024, 512) - 24000.0).abs() < 1e-3);

        let mut fft = FftProcessor::new();
        let input: Vec<f32> = (0..64).map(|i| ((i as f32) * 0.25).sin()).collect();
        let mut re = vec![0.0_f32; 64];
        let mut im = vec![0.0_f32; 64];
        fft.transform(&input, &mut re, &mut im).unwrap();

        let mut inv_re = vec![0.0_f32; 64];
        let mut inv_im = vec![0.0_f32; 64];
        fft.inverse_transform(&re, &im, &mut inv_re, &mut inv_im)
            .unwrap();
        for i in 0..64 {
            assert!((inv_re[i] - input[i]).abs() < 1e-4);
            assert!(inv_im[i].abs() < 1e-4);
        }
    }

    #[test]
    fn colorscheme_presets_and_style_merger() {
        let green = AudioColorSchemePreset::by_name("Green").unwrap();
        let icy = AudioColorSchemePreset::by_name("Icy Blue").unwrap();
        assert_eq!(green.normal.hue_offset, 85.0);
        assert_eq!(icy.normal.hue_offset, 191.0);

        let wf_pal = AudioColorScheme::from_preset(6, &green, AudioRenderingStyle::Normal);
        assert_eq!(wf_pal.len(), 65);
        assert_eq!(wf_pal.map(0.0), [0, 0, 0]);
        assert!(wf_pal.map(0.5)[1] > wf_pal.map(0.5)[0]); // Green dominant

        let sp_pal = AudioColorScheme::from_preset(12, &icy, AudioRenderingStyle::Primary);
        assert_eq!(sp_pal.len(), 4097);

        let mut merger = AudioStyleRangeMerger::new();
        merger.add_range(100, 500, AudioRenderingStyle::Inactive);
        merger.add_range(200, 400, AudioRenderingStyle::Selected);
        merger.add_range(250, 350, AudioRenderingStyle::Primary);
        // Adding lower priority over higher must NOT downgrade
        merger.add_range(0, 600, AudioRenderingStyle::Inactive);

        assert_eq!(merger.style_at(50), AudioRenderingStyle::Inactive);
        assert_eq!(merger.style_at(220), AudioRenderingStyle::Selected);
        assert_eq!(merger.style_at(300), AudioRenderingStyle::Primary);
        assert_eq!(merger.style_at(380), AudioRenderingStyle::Selected);
        assert_eq!(merger.style_at(700), AudioRenderingStyle::Normal);
    }

    #[test]
    fn zoom_waveform_and_spectrum_rendering() {
        // Exact upstream zoom factor curve
        assert_eq!(zoom_level_to_factor(30), 850);
        assert_eq!(zoom_level_to_factor(4), 200);
        assert_eq!(zoom_level_to_factor(0), 100);
        assert_eq!(zoom_level_to_factor(-5), 50);
        assert_eq!(zoom_level_to_factor(-6), 45);
        assert_eq!(zoom_level_to_factor(-11), 20);
        assert_eq!(zoom_level_to_factor(-12), 19);
        assert_eq!(zoom_level_to_factor(-30), 1);
        assert_eq!(zoom_level_to_factor(-50), 1);
        assert!((ms_per_pixel(0) - 20.0).abs() < 1e-12);
        assert!((ms_per_pixel(4) - 10.0).abs() < 1e-12);
        assert!((ms_per_pixel(-5) - 40.0).abs() < 1e-12);

        let sine = Arc::new(SineWaveProvider {
            sample_rate: 48000,
            channels: 2,
            num_frames: 48000 * 2,
            freq_hz: 1000.0,
            amplitude: 24000.0,
        });

        // Waveform renderer (Normal + MaxAvg)
        let mut wf = AudioWaveformRenderer::new("Green", WaveformStyle::MaxAvg);
        wf.set_provider(Some(sine.clone()));
        wf.set_ms_per_pixel(ms_per_pixel(0));
        let tile = wf.render(32, 64, 0, AudioRenderingStyle::Normal);
        assert_eq!(tile.data.len(), 32 * 64 * 3);
        let bg = wf.palette(AudioRenderingStyle::Normal).map(0.0);
        assert!(tile.data.chunks_exact(3).any(|px| px != bg));

        // Spectrum renderer (48 kHz vs 96 kHz high-SR scaling + all 5 FreqCurve modes)
        let mut sp = AudioSpectrumRenderer::new("Icy Blue");
        sp.set_quality(2);
        sp.set_provider(Some(sine));
        assert_eq!(sp.derivation_size(), SPECTRUM_DERIVATION_SIZE[2]);
        assert_eq!(sp.derivation_dist(), SPECTRUM_DERIVATION_DIST[2]);

        for curve_idx in 0..5 {
            sp.set_freq_curve(FreqCurve::from_index(curve_idx));
            let sp_tile = sp.render(16, 48, 0, AudioRenderingStyle::Primary);
            assert_eq!(sp_tile.data.len(), 16 * 48 * 3);
            let sp_bg = sp.palette(AudioRenderingStyle::Primary).map(0.0);
            assert!(sp_tile.data.chunks_exact(3).any(|px| px != sp_bg));
        }

        // High sample rate (> 50 kHz) must double FFT window & hop
        let hi_sr = Arc::new(SineWaveProvider {
            sample_rate: 96000,
            channels: 1,
            num_frames: 96000,
            freq_hz: 2000.0,
            amplitude: 20000.0,
        });
        sp.set_provider(Some(hi_sr));
        assert_eq!(sp.derivation_size(), SPECTRUM_DERIVATION_SIZE[2] + 1);
        assert_eq!(sp.derivation_dist(), SPECTRUM_DERIVATION_DIST[2] + 1);
    }

    #[test]
    fn dialogue_timing_alt_ctrl_snap_and_lead() {
        let mut ctrl = DialogueTimingController::new();
        ctrl.set_lead_times(100, 350);
        ctrl.set_keyframes_ms(vec![1000, 2500, 5000]);
        ctrl.set_video_frame_ms(Some((1480, 1520)));

        let active = DialogueTimingLine {
            id: 1,
            start_ms: 1000,
            end_ms: 2000,
            is_comment: false,
        };
        let next_line = DialogueTimingLine {
            id: 2,
            start_ms: 2000,
            end_ms: 3000,
            is_comment: false,
        };
        ctrl.set_lines(Some(active), &[], &[next_line]);

        // Ctrl-drag on shared boundary 2000 moves BOTH line 1's end and line 2's start,
        // and snaps to keyframe at 2500 within snap_range=40!
        let handles = ctrl.on_left_click(2005, true, false, 20, 40);
        assert_eq!(handles.len(), 2);
        ctrl.on_marker_drag(&handles, 2480, 40);
        assert_eq!(ctrl.line_times(1), Some((1000, 2500)));
        assert_eq!(ctrl.line_times(2), Some((2500, 3000)));

        // Alt-drag shifts entire active line rigidly (+200 ms)
        let alt_handles = ctrl.on_left_click(1200, false, true, 20, 0);
        assert_eq!(alt_handles.len(), 2);
        ctrl.on_marker_drag(&alt_handles, 1400, 0);
        assert_eq!(ctrl.line_times(1), Some((1200, 2700)));

        // Lead-in / Lead-out
        ctrl.add_lead_in();
        ctrl.add_lead_out();
        assert_eq!(ctrl.line_times(1), Some((1100, 3050)));

        // ModifyStart / ModifyLength (in centiseconds)
        ctrl.modify_start(10); // +100ms
        ctrl.modify_length(-5); // -50ms
        assert_eq!(ctrl.line_times(1), Some((1200, 3000)));

        let committed = ctrl.commit_changes();
        assert_eq!(committed.len(), 2);
        assert!(!ctrl.has_pending_changes());
    }

    #[test]
    fn karaoke_timing_split_join_drag_and_tags() {
        let mut ctrl =
            KaraokeTimingController::from_plain_text(1000, 3000, "hello world", "\\k", true);
        assert_eq!(ctrl.karaoke().len(), 2);
        assert_eq!(ctrl.active_line_range(), TimeRange::new(1000, 3000));

        // Drag divider to 1837 ms -> quantized to 1840 ms in karaoke model
        let div_pos = ctrl.karaoke().syllables()[1].start_time;
        let handles = ctrl.on_left_click(div_pos, false, 50);
        assert_eq!(handles, vec![0]);
        ctrl.on_marker_drag(&handles, 1837);
        assert_eq!(ctrl.karaoke().syllables()[1].start_time, 1840);
        assert_eq!(ctrl.karaoke().syllables()[0].duration, 840);

        // Split syllable 1 ("world") into "wo" + "rld", then switch tag type to \kf
        ctrl.split_syllable(1, 2);
        assert_eq!(ctrl.karaoke().len(), 3);
        ctrl.set_tag_type("\\kf");
        assert!(ctrl.get_ass_text().contains("\\kf"));

        // Join back
        ctrl.join_syllable(2);
        assert_eq!(ctrl.karaoke().len(), 2);

        // Lead-in / Lead-out updates immobile start/end
        ctrl.add_lead_in();
        ctrl.add_lead_out();
        assert_eq!(ctrl.active_line_range(), TimeRange::new(900, 3350));
    }

    #[test]
    fn silence_aware_chunker_and_mono_16k_wav() {
        // 80-second 48 kHz stereo provider: loud tone everywhere EXCEPT a 1-second silent gap at [35s, 36s]
        struct GappedToneProvider;
        impl AudioProvider for GappedToneProvider {
            fn channels(&self) -> i32 {
                2
            }
            fn num_sample_frames(&self) -> i64 {
                80 * 48000
            }
            fn sample_rate(&self) -> i32 {
                48000
            }
            fn bytes_per_sample(&self) -> i32 {
                2
            }
            fn float_samples(&self) -> bool {
                false
            }
            fn fill_buffer(&self, buf: &mut [u8], start: i64, count: i64) {
                for (i, frame) in (start..(start + count)).enumerate() {
                    let ms = (frame * 1000) / 48000;
                    let s: i16 = if (35_000..36_000).contains(&ms) {
                        0
                    } else {
                        let t = (frame as f64) / 48000.0;
                        ((2.0 * PI * 440.0 * t).sin() * 20000.0) as i16
                    };
                    let b = s.to_ne_bytes();
                    buf[i * 4..i * 4 + 2].copy_from_slice(&b);
                    buf[i * 4 + 2..i * 4 + 4].copy_from_slice(&b);
                }
            }
        }

        let provider = GappedToneProvider;
        let cancel = AtomicBool::new(false);
        // Chunk size 30s, search window +/- 10s around 30s -> searches [20s, 40s], must cut inside [35s, 36s] silence!
        let chunks = plan_silence_aware_chunks(&provider, 0, 80_000, 30, 10, Some(&cancel));
        assert!(chunks.len() >= 2);
        let first_cut = chunks[0].end_ms;
        assert!(
            (35_000..=36_000).contains(&first_cut),
            "Expected silence valley cut inside [35000, 36000], got {first_cut}"
        );
        assert_eq!(chunks.last().unwrap().end_ms, 80_000);

        // Extract 2 seconds as 16 kHz mono WAV
        let wav = extract_mono_16k_wav(&provider, 0, 2000, Some(&cancel));
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(&wav[8..12], b"WAVE");
        let channels = u16::from_le_bytes([wav[22], wav[23]]);
        let sr = u32::from_le_bytes([wav[24], wav[25], wav[26], wav[27]]);
        let bits = u16::from_le_bytes([wav[34], wav[35]]);
        assert_eq!(channels, 1);
        assert_eq!(sr, 16000);
        assert_eq!(bits, 16);
        // 2 seconds at 16 kHz * 2 bytes + 44 header = 64044 bytes
        assert_eq!(wav.len(), 44 + 2 * 16000 * 2);
    }

    #[test]
    fn symphonia_and_open_audio_provider_factory() {
        let dir = tempfile::tempdir().unwrap();
        let wav_path = dir.path().join("symphonia_test.wav");

        let sine = SineWaveProvider {
            sample_rate: 44100,
            channels: 1,
            num_frames: 4410, // 0.1s
            freq_hz: 440.0,
            amplitude: 16000.0,
        };
        save_audio_clip(&sine, &wav_path, 0, 100).unwrap();

        // Direct Symphonia decode of WAV
        let sym = SymphoniaAudioProvider::open(&wav_path).unwrap();
        assert_eq!(sym.channels(), 1);
        assert_eq!(sym.sample_rate(), 44100);
        assert_eq!(sym.num_sample_frames(), 4410);
        let mut samples = [0i16; 100];
        get_audio_i16(&sym, &mut samples, 0, 100);
        assert!(samples.iter().any(|&s| s != 0));

        // Factory: dummy URI & file path
        let dummy = open_audio_provider("dummy-audio:noise?").unwrap();
        assert_eq!(dummy.sample_rate(), 44100);
        assert_eq!(dummy.bytes_per_sample(), 2);

        let opened = open_audio_provider(&wav_path).unwrap();
        assert_eq!(opened.sample_rate(), 44100);
        assert_eq!(opened.bytes_per_sample(), 2);
    }
}
