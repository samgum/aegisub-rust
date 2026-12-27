//! `aegisub-video`: Video providers, 16-bit HDR10/HLG CPU tonemapper, asynchronous
//! playback controller, 2D vectors/splines, and all 7 Aegisub visual typesetting tools.
//!
//! Cross-platform across Windows, macOS, Linux, and Android (`aarch64-linux-android`).

pub mod controller;
pub mod frame;
pub mod hdr_tonemap;
pub mod provider;
pub mod spline;
pub mod vector2d;
pub mod visual_tools;

use thiserror::Error;

/// Unified error type for `aegisub-video`.
#[derive(Debug, Error)]
pub enum VideoError {
    #[error("Video format not supported: {0}")]
    NotSupported(String),

    #[error("Failed to open video: {0}")]
    OpenError(String),

    #[error("Failed to decode video frame: {0}")]
    DecodeError(String),

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("PNG encoding error: {0}")]
    Png(#[from] png::EncodingError),

    #[error("Core library error: {0}")]
    Core(#[from] aegisub_core::Error),

    #[error("Invalid parameter: {0}")]
    InvalidParameter(String),
}

/// Convenience `Result` alias using [`VideoError`].
pub type Result<T> = std::result::Result<T, VideoError>;

// Top-level re-exports
pub use controller::{AspectRatioType, AsyncVideoProvider, FrameCallback, VideoController};
pub use frame::{ColorSpaceInfo, VideoFrame};
pub use hdr_tonemap::{
    dolby_vision_action, hdr_preview_dimensions, is_hdr_source, is_supported_input_matrix,
    DolbyVisionAction, HdrTonemap, HDR_PREVIEW_MAX_WIDTH, HLG_LUT_SIZE, LUT_SIZE,
    PRIMARIES_BT2020, TRANSFER_HLG, TRANSFER_PQ,
};
#[cfg(not(target_os = "android"))]
pub use provider::FfmpegVideoProvider;
pub use provider::{
    parse_ffprobe_json, DummyVideoProvider, EmbeddedSubtitleTrack, ExternalFrameDecoder,
    ExternalFrameVideoProvider, ExternalVideoMetadata, FfmpegProbeInfo, VideoProvider,
    VideoProviderCache, Yuv4MpegVideoProvider,
};
pub use spline::{CoordTransform, Spline, SplineCurve, SplineCurveType};
pub use vector2d::{float_to_string, Vector2D};
pub use visual_tools::{
    format_g4, FeatureShape, OverlayColor, VectorClipSubtool, VisualActionResult, VisualFeature,
    VisualInputEvent, VisualLineState, VisualModifiers, VisualOverlayDraw, VisualTagEdit,
    VisualToolKind, VisualToolState,
};

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    use aegisub_core::{Color, Framerate, HeaderColorspace, TimeMode, YCbCrMatrix, YCbCrRange};

    // ========================================================================
    // Upstream tests/tests/hdr_tonemap.cpp — 100% ported
    // ========================================================================

    fn encode_pq(nits: f32) -> u16 {
        let mut low = 0.0_f32;
        let mut high = 1.0_f32;
        for _ in 0..24 {
            let middle = (low + high) * 0.5;
            if HdrTonemap::pq_eotf(middle) < nits {
                low = middle;
            } else {
                high = middle;
            }
        }
        ((low + high) * 32767.5) as u16
    }

    fn store_le16(dest: &mut [u8], value: u16) {
        let bytes = value.to_le_bytes();
        dest[0] = bytes[0];
        dest[1] = bytes[1];
    }

    #[test]
    fn hdr_transfer_functions_have_correct_endpoints_and_are_monotonic() {
        assert_eq!(HdrTonemap::pq_eotf(0.0), 0.0);
        assert!((HdrTonemap::pq_eotf(1.0) - 10000.0).abs() <= 1.0);
        assert_eq!(HdrTonemap::hlg_inverse_oetf(0.0), 0.0);
        assert!((HdrTonemap::hlg_inverse_oetf(0.5) - 1.0 / 12.0).abs() <= 1e-6);
        assert!((HdrTonemap::hlg_inverse_oetf(1.0) - 1.0).abs() <= 1e-5);

        let mut prev_pq = -1.0_f32;
        let mut prev_hlg = -1.0_f32;
        for i in 0..=1000 {
            let code = i as f32 / 1000.0;
            let pq = HdrTonemap::pq_eotf(code);
            let hlg = HdrTonemap::hlg_inverse_oetf(code);
            assert!(pq >= prev_pq, "PQ non-monotonic at {i}");
            assert!(hlg >= prev_hlg, "HLG non-monotonic at {i}");
            prev_pq = pq;
            prev_hlg = hlg;
        }
    }

    #[test]
    fn hdr_neutral_pixels_remain_neutral_for_pq_and_hlg() {
        for transfer in [TRANSFER_PQ, TRANSFER_HLG] {
            let mapper = HdrTonemap::new(transfer, true, 1000, true, true);
            for value in [0u16, 16384, 32768, 65535] {
                let (b, g, r) = mapper.tone_map_pixel(value, value, value, 3, 4);
                let max_c = r.max(g).max(b);
                let min_c = r.min(g).min(b);
                assert!(max_c - min_c <= 1, "transfer={transfer} val={value}: ({r},{g},{b})");
            }
        }
    }

    #[test]
    fn hdr_hlg_uses_one_consistent_nominal_display_transform() {
        let nominal = HdrTonemap::new(TRANSFER_HLG, true, 1000, true, true);
        let misleading = HdrTonemap::new(TRANSFER_HLG, true, 4000, true, true);
        for value in [8192u16, 32768, 57344] {
            assert_eq!(
                nominal.tone_map_pixel(value, value, value, 2, 5),
                misleading.tone_map_pixel(value, value, value, 2, 5)
            );
        }
    }

    #[test]
    fn hdr_highlight_shoulder_retains_separation_past_reference_white() {
        let mapper = HdrTonemap::new(TRANSFER_PQ, false, 1000, true, true);
        let nits = [203.0_f32, 400.0, 700.0, 1000.0];
        let mut results = [0u8; 4];
        for (i, &n) in nits.iter().enumerate() {
            let value = encode_pq(n);
            let (_, _, r) = mapper.tone_map_pixel(value, value, value, 0, 0);
            results[i] = r;
        }
        assert!(results[0] < results[1]);
        assert!(results[1] < results[2]);
        assert!(results[2] < results[3]);
    }

    #[test]
    fn hdr_dither_uses_only_adjacent_codes_and_actually_varies() {
        let mapper = HdrTonemap::default();
        let mut found_varying = false;
        let mut sample = 1usize;
        while sample < 65535 && !found_varying {
            let linear = sample as f32 / 65535.0;
            let mut codes = BTreeSet::new();
            for y in 0..8 {
                for x in 0..8 {
                    codes.insert(mapper.encode_linear(linear, x, y));
                }
            }
            assert!(codes.len() <= 2);
            if codes.len() == 2 {
                let first = *codes.iter().next().unwrap();
                let last = *codes.iter().next_back().unwrap();
                assert_eq!(last - first, 1);
                found_varying = true;
            }
            sample += 17;
        }
        assert!(found_varying);
    }

    #[test]
    fn hdr_rgb48_conversion_honours_both_strides_and_produces_bgra() {
        const WIDTH: usize = 3;
        const HEIGHT: usize = 2;
        const SRC_STRIDE: usize = WIDTH * 6 + 7;
        const DST_STRIDE: usize = WIDTH * 4 + 5;

        let mut source = vec![0xcd_u8; SRC_STRIDE * HEIGHT];
        let mut destination = vec![0xa5_u8; DST_STRIDE * HEIGHT];
        for y in 0..HEIGHT {
            for x in 0..WIDTH {
                let value = encode_pq(100.0 * (x + 1) as f32 + 50.0 * y as f32);
                let px = y * SRC_STRIDE + x * 6;
                store_le16(&mut source[px..px + 2], value);
                store_le16(&mut source[px + 2..px + 4], value);
                store_le16(&mut source[px + 4..px + 6], value);
            }
        }

        let mapper = HdrTonemap::new(TRANSFER_PQ, false, 1000, true, true);
        mapper.tone_map_rgb48_to_bgra8(
            &source,
            0,
            SRC_STRIDE as isize,
            &mut destination,
            DST_STRIDE,
            WIDTH,
            HEIGHT,
        );

        for y in 0..HEIGHT {
            for x in 0..WIDTH {
                let px = y * DST_STRIDE + x * 4;
                assert!((destination[px] as i32 - destination[px + 1] as i32).abs() <= 1);
                assert!((destination[px + 1] as i32 - destination[px + 2] as i32).abs() <= 1);
                assert_eq!(destination[px + 3], 255);
            }
            for i in (WIDTH * 4)..DST_STRIDE {
                assert_eq!(destination[y * DST_STRIDE + i], 0xa5);
            }
        }

        let mut reversed = vec![0xa5_u8; DST_STRIDE * HEIGHT];
        mapper.tone_map_rgb48_to_bgra8(
            &source,
            SRC_STRIDE * (HEIGHT - 1),
            -(SRC_STRIDE as isize),
            &mut reversed,
            DST_STRIDE,
            WIDTH,
            HEIGHT,
        );

        for x in 0..WIDTH {
            for ch in 0..3 {
                assert!(
                    (reversed[x * 4 + ch] as i32 - destination[DST_STRIDE + x * 4 + ch] as i32)
                        .abs()
                        <= 1
                );
                assert!(
                    (reversed[DST_STRIDE + x * 4 + ch] as i32 - destination[x * 4 + ch] as i32)
                        .abs()
                        <= 1
                );
            }
        }
    }

    #[test]
    fn hdr_saturated_bt2020_input_is_compressed_into_legal_output() {
        let mapper = HdrTonemap::new(TRANSFER_PQ, true, 1000, true, true);
        let (b, g, r) = mapper.tone_map_pixel(encode_pq(1000.0), 0, 0, 1, 1);
        assert!(r > g);
        assert!(r > b);
        assert!(!(r == 255 && g == 255 && b == 255));
    }

    #[test]
    fn hdr_yuv_neutral_ramp_matches_rgb_for_both_ranges_and_transfers() {
        for transfer in [TRANSFER_PQ, TRANSFER_HLG] {
            for limited in [false, true] {
                let mapper = HdrTonemap::new(transfer, true, 1000, true, limited);
                let mut last: i32 = -1;
                for step in 0..=16 {
                    let code = step as f32 / 16.0;
                    let y = if limited {
                        (4096.0 + code * 56064.0) as u16
                    } else {
                        (code * 65535.0) as u16
                    };
                    let rgb = (code * 65535.0 + 0.5) as u16;
                    let (b, g, r) = mapper.tone_map_yuv_pixel(y, 32768, 32768, 0, 0);
                    let (rb, rg, rr) = mapper.tone_map_pixel(rgb, rgb, rgb, 0, 0);
                    assert!((b as i32 - rb as i32).abs() <= 1);
                    assert!((g as i32 - rg as i32).abs() <= 1);
                    assert!((r as i32 - rr as i32).abs() <= 1);
                    assert!(r as i32 >= last);
                    last = r as i32;
                }
                assert_eq!(last, 255);
            }
        }
    }

    #[test]
    fn hdr_yuv_ncl_colours_reconstruct_rgb_before_inverse_transfer() {
        for transfer in [TRANSFER_PQ, TRANSFER_HLG] {
            for bt2020 in [false, true] {
                for limited in [false, true] {
                    let mapper = HdrTonemap::new(transfer, bt2020, 1000, bt2020, limited);
                    let kr = if bt2020 { 0.2627_f64 } else { 0.2126_f64 };
                    let kb = if bt2020 { 0.0593_f64 } else { 0.0722_f64 };
                    for rgb in [[0.7_f64, 0.4, 0.2], [0.2, 0.6, 0.4], [0.4, 0.2, 0.7]] {
                        let y = kr * rgb[0] + (1.0 - kr - kb) * rgb[1] + kb * rgb[2];
                        let cb = (rgb[2] - y) / (2.0 * (1.0 - kb));
                        let cr = (rgb[0] - y) / (2.0 * (1.0 - kr));

                        let y16 = if limited {
                            (4096.0 + y * 56064.0).round() as u16
                        } else {
                            (y * 65535.0).round() as u16
                        };
                        let cb16 =
                            (32768.0 + cb * if limited { 57344.0 } else { 65535.0 }).round() as u16;
                        let cr16 =
                            (32768.0 + cr * if limited { 57344.0 } else { 65535.0 }).round() as u16;

                        let (b, g, r) = mapper.tone_map_yuv_pixel(y16, cb16, cr16, 3, 4);
                        let (rb, rg, rr) = mapper.tone_map_pixel(
                            (rgb[0] * 65535.0).round() as u16,
                            (rgb[1] * 65535.0).round() as u16,
                            (rgb[2] * 65535.0).round() as u16,
                            3,
                            4,
                        );
                        assert!((b as i32 - rb as i32).abs() <= 1);
                        assert!((g as i32 - rg as i32).abs() <= 1);
                        assert!((r as i32 - rr as i32).abs() <= 1);
                    }
                }
            }
        }
    }

    #[test]
    fn hdr_yuv_planes_honour_independent_and_negative_strides() {
        let mut yp = [0u8; 12];
        let mut up = [0u8; 12];
        let mut vp = [0u8; 12];
        let mut output = [0xa5_u8; 16];

        store_le16(&mut yp[0..2], 4096);
        store_le16(&mut yp[6..8], 60160);
        store_le16(&mut up[0..2], 32768);
        store_le16(&mut up[8..10], 32768);
        store_le16(&mut vp[0..2], 32768);
        store_le16(&mut vp[10..12], 32768);

        let mapper = HdrTonemap::default();
        mapper.tone_map_yuv444p16_to_bgra8(
            &yp,
            6,
            -6,
            &up,
            8,
            -8,
            &vp,
            10,
            -10,
            &mut output,
            8,
            1,
            2,
        );

        for ch in 0..3 {
            assert_eq!(output[ch], 255);
            assert_eq!(output[8 + ch], 0);
        }
        assert_eq!(output[3], 255);
        assert_eq!(output[11], 255);
        assert_eq!(output[4], 0xa5);
        assert_eq!(output[12], 0xa5);
    }

    #[test]
    fn hdr_preview_cap_and_dolby_vision_policy() {
        assert!(is_hdr_source(TRANSFER_PQ, 9));
        assert!(is_hdr_source(TRANSFER_HLG, 9));
        assert!(!is_hdr_source(1, 1));

        assert_eq!(hdr_preview_dimensions(3840, 2160, true), (1920, 1080));
        assert_eq!(hdr_preview_dimensions(3840, 2160, false), (3840, 2160));
        assert_eq!(hdr_preview_dimensions(1920, 1080, true), (1920, 1080));
        // Odd scaled height is rounded down to even >= 2
        assert_eq!(hdr_preview_dimensions(3840, 3, true), (1920, 2));

        let dv8 = ColorSpaceInfo {
            matrix: YCbCrMatrix::Bt2020Ncl,
            range: YCbCrRange::Mpeg,
            transfer: TRANSFER_PQ,
            primaries: PRIMARIES_BT2020,
            max_cll: 1000,
            has_dolby_vision: true,
            is_dv_ipt: false,
        };
        assert_eq!(dolby_vision_action(&dv8), DolbyVisionAction::BaseLayerTonemap);

        let dv5 = ColorSpaceInfo {
            matrix: YCbCrMatrix::ICtCp,
            range: YCbCrRange::Jpeg,
            transfer: TRANSFER_PQ,
            primaries: PRIMARIES_BT2020,
            max_cll: 0,
            has_dolby_vision: true,
            is_dv_ipt: true,
        };
        assert_eq!(
            dolby_vision_action(&dv5),
            DolbyVisionAction::UnsupportedIptWarning
        );

        let sdr = ColorSpaceInfo::default();
        assert_eq!(dolby_vision_action(&sdr), DolbyVisionAction::None);
    }

    // ========================================================================
    // VideoFrame tests
    // ========================================================================

    #[test]
    fn video_frame_rgba_png_and_alpha_extraction() {
        let mut frame = VideoFrame::new_solid(4, 3, 200, 100, 50, 255);
        assert_eq!(frame.data[0], 50); // B
        assert_eq!(frame.data[1], 100); // G
        assert_eq!(frame.data[2], 200); // R
        assert_eq!(frame.data[3], 255); // A

        let rgba = frame.to_rgba();
        assert_eq!(&rgba[0..4], &[200, 100, 50, 255]);

        // Test flipped frame row reversal
        frame.data[0] = 10; // row 0 pixel 0 B = 10
        frame.flipped = true;
        let flipped_rgba = frame.to_rgba();
        // Logical bottom row (row 2) should have B = 10
        assert_eq!(flipped_rgba[2 * 4 * 4 + 2], 10);

        // Save PNG to tempdir
        let dir = tempfile::tempdir().unwrap();
        let png_path = dir.path().join("frame.png");
        frame.save_png(&png_path).unwrap();
        let bytes = std::fs::read(&png_path).unwrap();
        assert_eq!(&bytes[0..8], b"\x89PNG\r\n\x1a\n");

        // Extract alpha from black/white composite:
        // 50% alpha (a=128) red=(200, 100, 50) over black -> (100, 50, 25), over white -> (227, 177, 152)
        let mut black = VideoFrame::new_blank(2, 1, false);
        let mut white = VideoFrame::new_blank(2, 1, true);
        // Pixel 0: transparent (black=0, white=255)
        // Pixel 1: opaque blue (B=200, G=40, R=10)
        black.data[4..8].copy_from_slice(&[200, 40, 10, 255]);
        white.data[4..8].copy_from_slice(&[200, 40, 10, 255]);

        let extracted = VideoFrame::extract_alpha_from_bw(&black, &white).unwrap();
        assert_eq!(&extracted.data[0..4], &[0, 0, 0, 0]);
        assert_eq!(&extracted.data[4..8], &[200, 40, 10, 255]);
    }

    // ========================================================================
    // DummyVideoProvider, Yuv4MpegVideoProvider, FFprobe JSON & Cache tests
    // ========================================================================

    #[test]
    fn dummy_video_provider_uri_solid_and_checkerboard() {
        let uri = DummyVideoProvider::make_filename(
            "24000/1001",
            100,
            32,
            24,
            Color::rgb(40, 80, 120),
            true,
        );
        assert_eq!(uri, "?dummy:24000/1001:100:32:24:40:80:120:c");

        let prov = DummyVideoProvider::from_uri(&uri).unwrap();
        assert_eq!(prov.frame_count(), 100);
        assert_eq!(prov.width(), 32);
        assert_eq!(prov.height(), 24);
        assert_eq!(prov.decoder_name(), "Dummy Video");
        assert!(!prov.should_set_video_properties());

        let frame = prov.get_frame(42).unwrap();
        assert_eq!(frame.width, 32);
        assert_eq!(frame.height, 24);
        // Pixel (0,0) is primary tile (row 0, col 0), pixel (8,0) is secondary tile (row 0, col 1)
        let p00 = &frame.data[0..4];
        let p80 = &frame.data[8 * 4..8 * 4 + 4];
        let p88 = &frame.data[(8 * 32 + 8) * 4..(8 * 32 + 8) * 4 + 4];
        assert_eq!(p00, &[120, 80, 40, 255]);
        assert_ne!(p00, p80);
        assert_eq!(p00, p88);

        // Oversized > 256 MiB rejected
        assert!(DummyVideoProvider::from_uri("?dummy:25:10:16384:16384:0:0:0:").is_err());
        // Bad URI rejected
        assert!(DummyVideoProvider::from_uri("?dummy:bad:10:16:16:0:0:0:").is_err());
    }

    #[test]
    fn yuv4mpeg_provider_parse_concat_and_seek() {
        // Build a valid 4x2 4:2:0 Y4M with 2 frames and a repeated header in between
        let mut y4m = Vec::new();
        y4m.extend_from_slice(b"YUV4MPEG2 W4 H2 F24000:1001 Ip C420jpeg\n");
        y4m.extend_from_slice(b"FRAME\n");
        // Frame 0: black in limited range (Y=16, U=128, V=128)
        y4m.extend_from_slice(&[16u8; 8]);
        y4m.extend_from_slice(&[128u8; 2]);
        y4m.extend_from_slice(&[128u8; 2]);
        // Repeated identical stream header (concatenated y4m)
        y4m.extend_from_slice(b"YUV4MPEG2 W4 H2 F24000:1001 Ip C420jpeg\n");
        y4m.extend_from_slice(b"FRAME\n");
        // Frame 1: white in limited range (Y=235, U=128, V=128)
        y4m.extend_from_slice(&[235u8; 8]);
        y4m.extend_from_slice(&[128u8; 2]);
        y4m.extend_from_slice(&[128u8; 2]);

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("clip.y4m");
        std::fs::write(&path, &y4m).unwrap();

        let prov = Yuv4MpegVideoProvider::open(&path).unwrap();
        assert_eq!(prov.frame_count(), 2);
        assert_eq!(prov.width(), 4);
        assert_eq!(prov.height(), 2);
        assert_eq!(prov.decoder_name(), "YUV4MPEG");
        assert!(prov.wants_caching());

        let f0 = prov.get_frame(0).unwrap();
        assert_eq!(&f0.data[0..4], &[0, 0, 0, 255]);
        let f1 = prov.get_frame(1).unwrap();
        assert_eq!(&f1.data[0..4], &[255, 255, 255, 255]);

        // Odd dimensions rejected
        let bad_odd = b"YUV4MPEG2 W3 H2 F25:1\nFRAME\n123456789".to_vec();
        assert!(Yuv4MpegVideoProvider::from_bytes(bad_odd).is_err());

        // Unsupported 4:4:4 format rejected
        let bad_444 = b"YUV4MPEG2 W4 H2 F25:1 C444\nFRAME\n012345678901234567890123".to_vec();
        assert!(Yuv4MpegVideoProvider::from_bytes(bad_444).is_err());
    }

    #[test]
    fn ffprobe_json_parsing_hdr_dolby_vision_and_subtitles() {
        let hdr10_json = r#"{
            "streams": [
                {
                    "index": 0,
                    "codec_type": "video",
                    "width": 3840,
                    "height": 2160,
                    "sample_aspect_ratio": "1:1",
                    "avg_frame_rate": "24000/1001",
                    "nb_frames": "1200",
                    "color_space": "bt2020nc",
                    "color_range": "tv",
                    "color_transfer": "smpte2084",
                    "color_primaries": "bt2020",
                    "side_data_list": [
                        { "side_data_type": "Content light level metadata", "max_content": 1500 },
                        { "side_data_type": "DOVI configuration record", "dv_profile": 8 }
                    ]
                },
                { "index": 1, "codec_type": "audio" },
                {
                    "index": 2,
                    "codec_type": "subtitle",
                    "codec_name": "ass",
                    "tags": { "language": "eng", "title": "Full Subtitles" }
                }
            ],
            "format": { "duration": "50.05" }
        }"#;

        let info = parse_ffprobe_json(hdr10_json, None).unwrap();
        assert_eq!(info.width, 3840);
        assert_eq!(info.height, 2160);
        assert_eq!(info.preview_width, 1920);
        assert_eq!(info.preview_height, 1080);
        assert_eq!(info.frame_count, 1200);
        assert!(info.has_audio);
        assert!(info.use_cpu_tonemap);
        assert!(info.use_yuv_decode_path);
        assert_eq!(info.color_info.max_cll, 1500);
        assert_eq!(info.dolby_vision_action, DolbyVisionAction::BaseLayerTonemap);
        assert_eq!(info.subtitle_tracks.len(), 1);
        assert_eq!(info.subtitle_tracks[0].codec_name, "ass");
        assert_eq!(info.subtitle_tracks[0].language.as_deref(), Some("eng"));
        assert!(!info.warnings.is_empty());

        // Dolby Vision Profile 5 (IPT/ICtCp) disables CPU tonemap and warns
        let dv5_json = r#"{
            "streams": [{
                "index": 0,
                "codec_type": "video",
                "width": 1920,
                "height": 1080,
                "avg_frame_rate": "24/1",
                "nb_frames": "100",
                "color_space": "ictcp",
                "color_range": "pc",
                "color_transfer": "smpte2084",
                "color_primaries": "bt2020",
                "side_data_list": [
                    { "side_data_type": "DOVI configuration record", "dv_profile": 5 }
                ]
            }]
        }"#;
        let dv5 = parse_ffprobe_json(dv5_json, None).unwrap();
        assert!(!dv5.use_cpu_tonemap);
        assert_eq!(
            dv5.dolby_vision_action,
            DolbyVisionAction::UnsupportedIptWarning
        );
        assert!(!dv5.warnings.is_empty());
    }

    #[test]
    fn video_provider_cache_lru_oversized_and_invalidation() {
        let decode_calls = Arc::new(AtomicUsize::new(0));
        let calls_clone = Arc::clone(&decode_calls);

        let meta = ExternalVideoMetadata {
            frame_count: 10,
            width: 10,
            height: 10,
            dar: 1.0,
            fps: Framerate::from_fps(25.0).unwrap(),
            keyframes: vec![0, 5],
            color_space: HeaderColorspace::new(YCbCrMatrix::Bt709, YCbCrRange::Mpeg),
            color_space_info: ColorSpaceInfo::default(),
            has_audio: false,
            decoder_name: "TestExternal".into(),
            wants_caching: true,
            warnings: vec![],
        };
        let ext = Arc::new(
            ExternalFrameVideoProvider::from_closure(meta, move |n| {
                calls_clone.fetch_add(1, Ordering::SeqCst);
                Ok(VideoFrame::new_solid(10, 10, n as u8, 0, 0, 255))
            })
            .unwrap(),
        );

        // Each 10x10 BGRA frame is 400 bytes. Budget = 800 bytes -> holds 2 frames.
        let cache = VideoProviderCache::with_byte_budget(ext.clone(), 800);
        assert_eq!(cache.get_frame(0).unwrap().data[2], 0);
        assert_eq!(cache.get_frame(1).unwrap().data[2], 1);
        assert_eq!(decode_calls.load(Ordering::SeqCst), 2);
        // Hit on 0 promotes 0 to MRU
        assert_eq!(cache.get_frame(0).unwrap().data[2], 0);
        assert_eq!(decode_calls.load(Ordering::SeqCst), 2);
        // Miss on 2 evicts LRU (1), keeps 0 and 2
        assert_eq!(cache.get_frame(2).unwrap().data[2], 2);
        assert_eq!(cache.cached_frame_count(), 2);
        assert_eq!(cache.get_frame(0).unwrap().data[2], 0);
        assert_eq!(decode_calls.load(Ordering::SeqCst), 3);

        // set_color_space clears cache
        cache
            .set_color_space(HeaderColorspace::new(YCbCrMatrix::Smpte170M, YCbCrRange::Mpeg))
            .unwrap();
        assert_eq!(cache.cached_frame_count(), 0);
        assert_eq!(cache.cached_bytes(), 0);

        // Single oversized frame (400 bytes > budget 100 bytes) is still cached alone!
        let tiny_cache = VideoProviderCache::with_byte_budget(ext.clone(), 100);
        let before = decode_calls.load(Ordering::SeqCst);
        let _ = tiny_cache.get_frame(3).unwrap();
        let _ = tiny_cache.get_frame(3).unwrap();
        assert_eq!(decode_calls.load(Ordering::SeqCst), before + 1);
        assert_eq!(tiny_cache.cached_frame_count(), 1);

        // Zero budget disables caching completely
        let disabled_cache = VideoProviderCache::with_byte_budget(ext, 0);
        let before = decode_calls.load(Ordering::SeqCst);
        let _ = disabled_cache.get_frame(4).unwrap();
        let _ = disabled_cache.get_frame(4).unwrap();
        assert_eq!(decode_calls.load(Ordering::SeqCst), before + 2);
        assert_eq!(disabled_cache.cached_frame_count(), 0);
    }

    // ========================================================================
    // AsyncVideoProvider & VideoController tests
    // ========================================================================

    #[test]
    fn video_controller_navigation_keyframes_ar_and_playback() {
        let meta = ExternalVideoMetadata {
            frame_count: 100,
            width: 1280,
            height: 720,
            dar: 0.0,
            fps: Framerate::from_fps(25.0).unwrap(),
            keyframes: vec![0, 20, 50, 80],
            color_space: HeaderColorspace::None,
            color_space_info: ColorSpaceInfo::default(),
            has_audio: false,
            decoder_name: "Mock".into(),
            wants_caching: false,
            warnings: vec![],
        };
        let prov = Arc::new(
            ExternalFrameVideoProvider::from_closure(meta, |n| {
                Ok(VideoFrame::new_solid(16, 16, n as u8, 0, 0, 255))
            })
            .unwrap(),
        );

        let mut vc = VideoController::new();
        vc.attach_provider(prov);
        assert!(vc.is_loaded());
        assert_eq!(vc.frame_n(), 0);

        vc.next_frame();
        assert_eq!(vc.frame_n(), 1);
        vc.prev_frame();
        assert_eq!(vc.frame_n(), 0);

        vc.next_keyframe();
        assert_eq!(vc.frame_n(), 20);
        vc.next_keyframe();
        assert_eq!(vc.frame_n(), 50);
        vc.prev_keyframe();
        assert_eq!(vc.frame_n(), 20);

        vc.set_large_jump_frames(30);
        vc.jump_large(true);
        assert_eq!(vc.frame_n(), 50);
        vc.jump_large(false);
        assert_eq!(vc.frame_n(), 20);

        // Time <-> frame conversion (25 fps = 40 ms per frame)
        assert_eq!(vc.time_at_frame(10, TimeMode::Exact), 400);
        vc.jump_to_time(400, TimeMode::Exact);
        assert_eq!(vc.frame_n(), 10);

        // Deterministic playback tick
        vc.play();
        assert!(vc.is_playing());
        assert_eq!(vc.tick_at_ms(800), Some(20));
        assert_eq!(vc.frame_n(), 20);
        vc.stop();
        assert!(!vc.is_playing());

        // AR / zoom / overscan / pan
        vc.set_aspect_ratio_type(AspectRatioType::Cinematic);
        assert!((vc.aspect_ratio_value() - 2.35).abs() < 1e-6);
        vc.set_custom_aspect_ratio(10.0);
        assert_eq!(vc.aspect_ratio_value(), 5.0);
        vc.set_zoom(2.0);
        assert_eq!(vc.zoom(), 2.0);
        assert!(vc.toggle_overscan_mask());
        vc.set_pan_offset(12.5, -8.0);
        assert_eq!(vc.pan_offset(), (12.5, -8.0));
        vc.reset_pan();
        assert_eq!(vc.pan_offset(), (0.0, 0.0));
    }

    // ========================================================================
    // Vector2D & Spline tests
    // ========================================================================

    #[test]
    fn vector2d_operations_and_formatting() {
        assert!(!Vector2D::default().is_valid());
        assert!(!Vector2D::INVALID.is_valid());
        assert_eq!(Vector2D::INVALID.x, f32::MIN);

        let v = Vector2D::new(3.0, 4.0);
        assert!(v.is_valid());
        assert_eq!(v.len(), 5.0);
        assert_eq!(v.square_len(), 25.0);
        assert!((v.unit().len() - 1.0).abs() < 1e-6);
        assert_eq!(v.single_axis(), Vector2D::new(0.0, 4.0));
        assert_eq!(Vector2D::new(5.0, 2.0).single_axis(), Vector2D::new(5.0, 0.0));
        assert_eq!(Vector2D::new(37.0, 62.0).round(25.0), Vector2D::new(25.0, 50.0));
        assert_eq!(Vector2D::new(38.0, 63.0).round(25.0), Vector2D::new(50.0, 75.0));

        assert_eq!(Vector2D::new(10.5, 20.0).str_fmt(',', 2), "10.5,20");
        assert_eq!(Vector2D::new(10.5, 20.0).p_str(','), "(10.5,20)");
        assert_eq!(Vector2D::new(10.9, 20.1).d_str(','), "10,20");

        let a = Vector2D::from_angle(0.0);
        assert!((a.x - 1.0).abs() < 1e-6 && a.y.abs() < 1e-6);
        assert_eq!(2.0 * Vector2D::new(3.0, 4.0), Vector2D::new(6.0, 8.0));
    }

    #[test]
    fn spline_parse_encode_split_smooth_and_scale() {
        let mut spline = Spline::default();
        spline.set_scale(2);
        assert_eq!(spline.scale(), 2);
        assert_eq!(spline.scale_multiplier(), 2);

        spline.decode_from_ass("m 0 0 l 200 0 200 100 b 150 150 50 150 0 100");
        assert_eq!(spline.len(), 4);
        // Scale 2 halves coordinates from script into video space
        assert_eq!(spline.curves[1].p2, Vector2D::new(100.0, 0.0));
        assert_eq!(spline.curves[3].curve_type, SplineCurveType::Bicubic);

        // Encoding omits repeated `l` command and re-applies scale 2
        let encoded = spline.encode_to_ass();
        assert_eq!(
            encoded.trim(),
            "m 0 0 l 200 0 200 100 b 150 150 50 150 0 100"
        );

        // de Casteljau split preserves curve points
        let curve = spline.curves[3];
        let (left, right) = curve.split(0.5);
        assert_eq!(left.end_point(), right.p1);
        assert!((left.end_point() - curve.get_point(0.5)).len() < 1e-4);

        // Move point keeps neighbors synchronized
        spline.move_point(1, 1, Vector2D::new(120.0, 10.0));
        assert_eq!(spline.curves[1].p2, Vector2D::new(120.0, 10.0));
        assert_eq!(spline.curves[2].p1, Vector2D::new(120.0, 10.0));

        // Anti-Grain smooth converts Line segments to Bicubic
        let mut poly = Spline::default();
        poly.decode_from_ass("m 0 0 l 100 0 100 100 0 100");
        poly.smooth(1.0);
        assert_eq!(poly.curves[1].curve_type, SplineCurveType::Bicubic);
        assert_eq!(poly.curves[2].curve_type, SplineCurveType::Bicubic);

        let (pts, first, count) = poly.get_point_list();
        assert_eq!(first, vec![0]);
        assert!(!count.is_empty());
        assert_eq!(pts.len(), count[0] * 2);
    }

    // ========================================================================
    // All 7 Visual Tools & FeatureShape hit-testing tests
    // ========================================================================

    #[test]
    fn feature_shape_hit_testing() {
        let c = Vector2D::new(100.0, 100.0);
        assert!(FeatureShape::BigSquare.hit_test(c, Vector2D::new(105.0, 105.0)));
        assert!(!FeatureShape::BigSquare.hit_test(c, Vector2D::new(106.0, 100.0)));
        assert!(FeatureShape::BigCircle.hit_test(c, Vector2D::new(104.0, 104.0)));
        assert!(!FeatureShape::BigCircle.hit_test(c, Vector2D::new(105.0, 105.0)));
        assert!(FeatureShape::BigTriangle.hit_test(c, Vector2D::new(100.0, 100.0)));
        assert!(!FeatureShape::BigTriangle.hit_test(c, Vector2D::new(100.0, 107.0)));
        assert!(FeatureShape::SmallSquare.hit_test(c, Vector2D::new(102.0, 98.0)));
        assert!(!FeatureShape::SmallSquare.hit_test(c, Vector2D::new(103.0, 100.0)));
        assert!(FeatureShape::SmallCircle.hit_test(c, Vector2D::new(102.0, 102.0)));
        assert!(!FeatureShape::SmallCircle.hit_test(c, Vector2D::new(103.0, 100.0)));
    }

    #[test]
    fn visual_tool_1_cross_overlay_and_double_click() {
        let mut st = VisualToolState::new(
            VisualToolKind::Cross,
            Vector2D::new(640.0, 480.0),
            Vector2D::new(640.0, 480.0),
        );
        st.set_lines(
            vec![VisualLineState {
                line_id: 1,
                pos: Vector2D::new(100.0, 100.0),
                org: Some(Vector2D::new(120.0, 120.0)),
                ..Default::default()
            }],
            0,
        );

        // Shift inverted readout in Cross overlay
        st.handle_event(VisualInputEvent::MouseMove {
            pos: Vector2D::new(100.0, 80.0),
            modifiers: VisualModifiers {
                shift: true,
                ..Default::default()
            },
        });
        let overlay = st.build_overlay();
        assert!(overlay.iter().any(|cmd| matches!(
            cmd,
            VisualOverlayDraw::Text { text, .. } if text == "540,400"
        )));

        // Double-click shifts \pos and \org
        let res = st.handle_event(VisualInputEvent::DoubleClick {
            pos: Vector2D::new(200.0, 150.0),
            modifiers: VisualModifiers::default(),
        });
        assert_eq!(res.edits.len(), 2);
        assert_eq!(res.edits[0].tag, "\\pos");
        assert_eq!(res.edits[0].value, "(200,150)");
        assert_eq!(res.edits[1].tag, "\\org");
        assert_eq!(res.edits[1].value, "(220,170)");
    }

    #[test]
    fn visual_tool_2_drag_and_move_pos_toggle() {
        let mut st = VisualToolState::new(
            VisualToolKind::Drag,
            Vector2D::new(640.0, 480.0),
            Vector2D::new(640.0, 480.0),
        );
        st.set_lines(
            vec![VisualLineState {
                line_id: 7,
                start_ms: 1000,
                end_ms: 3000,
                pos: Vector2D::new(200.0, 150.0),
                ..Default::default()
            }],
            1500,
        );

        // Drag \pos handle by (+50, +30)
        st.handle_event(VisualInputEvent::MouseDown {
            pos: Vector2D::new(200.0, 150.0),
            modifiers: VisualModifiers::default(),
        });
        let res = st.handle_event(VisualInputEvent::MouseMove {
            pos: Vector2D::new(250.0, 180.0),
            modifiers: VisualModifiers::default(),
        });
        assert!(res
            .edits
            .iter()
            .any(|e| e.tag == "\\pos" && e.value == "(250,180)"));

        // Toggle \pos -> \move -> \pos
        let fps = Framerate::from_fps(25.0).unwrap();
        let to_move = st.toggle_drag_move_pos(&fps);
        assert_eq!(to_move.edits[0].tag, "\\move");
        assert!(to_move.edits[0].value.starts_with("(250,180,250,180,"));

        let back_to_pos = st.toggle_drag_move_pos(&fps);
        assert_eq!(back_to_pos.edits[0].tag, "\\pos");
        assert_eq!(back_to_pos.edits[0].value, "(250,180)");
    }

    #[test]
    fn visual_tool_3_rotate_z_and_ctrl_snap() {
        let mut st = VisualToolState::new(
            VisualToolKind::RotateZ,
            Vector2D::new(640.0, 480.0),
            Vector2D::new(640.0, 480.0),
        );
        st.set_lines(
            vec![VisualLineState {
                line_id: 2,
                pos: Vector2D::new(320.0, 240.0),
                frz: 0.0,
                ..Default::default()
            }],
            0,
        );

        // Start hold at (420, 240) (right of origin), drag up-right to ~45 deg with Ctrl -> snaps to 30 or 60
        st.handle_event(VisualInputEvent::MouseDown {
            pos: Vector2D::new(420.0, 240.0),
            modifiers: VisualModifiers::default(),
        });
        let res = st.handle_event(VisualInputEvent::MouseMove {
            pos: Vector2D::new(320.0, 140.0), // 90 deg CCW -> frz = 90
            modifiers: VisualModifiers {
                ctrl: true,
                ..Default::default()
            },
        });
        assert_eq!(res.edits.len(), 1);
        assert_eq!(res.edits[0].tag, "\\frz");
        assert_eq!(res.edits[0].value, "90");

        let overlay = st.build_overlay();
        assert!(overlay
            .iter()
            .any(|cmd| matches!(cmd, VisualOverlayDraw::Ring { .. })));
    }

    #[test]
    fn visual_tool_4_rotate_xy_shift_lock_and_3d_grid() {
        let mut st = VisualToolState::new(
            VisualToolKind::RotateXY,
            Vector2D::new(640.0, 480.0),
            Vector2D::new(640.0, 480.0),
        );
        st.set_lines(
            vec![VisualLineState {
                line_id: 3,
                pos: Vector2D::new(320.0, 240.0),
                ..Default::default()
            }],
            0,
        );

        st.handle_event(VisualInputEvent::MouseDown {
            pos: Vector2D::new(100.0, 100.0),
            modifiers: VisualModifiers::default(),
        });
        let res = st.handle_event(VisualInputEvent::MouseMove {
            pos: Vector2D::new(115.0, 102.0), // delta=(30, 4) -> Shift locks to X -> fry=30, frx=0
            modifiers: VisualModifiers {
                shift: true,
                ctrl: true,
                alt: false,
            },
        });
        assert!(res
            .edits
            .iter()
            .any(|e| e.tag == "\\frx" && e.value == "0"));
        assert!(res
            .edits
            .iter()
            .any(|e| e.tag == "\\fry" && e.value == "30"));

        let overlay = st.build_overlay();
        assert!(overlay.iter().any(|cmd| matches!(
            cmd,
            VisualOverlayDraw::PerspectiveGrid3D { lines, axes, .. }
                if !lines.is_empty() && axes.len() == 3
        )));
    }

    #[test]
    fn visual_tool_5_scale_modifiers() {
        let mut st = VisualToolState::new(
            VisualToolKind::Scale,
            Vector2D::new(640.0, 480.0),
            Vector2D::new(640.0, 480.0),
        );
        st.set_lines(
            vec![VisualLineState {
                line_id: 4,
                pos: Vector2D::new(320.0, 240.0),
                fscx: 100.0,
                fscy: 100.0,
                ..Default::default()
            }],
            0,
        );

        // Alt aspect lock + Ctrl 25% snap
        st.handle_event(VisualInputEvent::MouseDown {
            pos: Vector2D::new(200.0, 200.0),
            modifiers: VisualModifiers::default(),
        });
        let res = st.handle_event(VisualInputEvent::MouseMove {
            pos: Vector2D::new(240.0, 195.0), // dx=40 -> *1.25 = +50 -> 150%
            modifiers: VisualModifiers {
                alt: true,
                ctrl: true,
                shift: false,
            },
        });
        assert!(res
            .edits
            .iter()
            .any(|e| e.tag == "\\fscx" && e.value == "150"));
        assert!(res
            .edits
            .iter()
            .any(|e| e.tag == "\\fscy" && e.value == "150"));
    }

    #[test]
    fn visual_tool_6_clip_linked_corners_and_iclip() {
        let mut st = VisualToolState::new(
            VisualToolKind::Clip,
            Vector2D::new(640.0, 480.0),
            Vector2D::new(640.0, 480.0),
        );
        st.set_lines(
            vec![VisualLineState {
                line_id: 5,
                clip_rect: Some((Vector2D::new(100.0, 100.0), Vector2D::new(300.0, 200.0))),
                clip_inverse: true,
                ..Default::default()
            }],
            0,
        );

        // Drag top-left corner (100,100) to (120,110)
        st.handle_event(VisualInputEvent::MouseDown {
            pos: Vector2D::new(100.0, 100.0),
            modifiers: VisualModifiers::default(),
        });
        let res = st.handle_event(VisualInputEvent::MouseMove {
            pos: Vector2D::new(120.0, 110.0),
            modifiers: VisualModifiers::default(),
        });
        assert_eq!(res.edits.len(), 1);
        assert_eq!(res.edits[0].tag, "\\iclip");
        assert_eq!(res.edits[0].value, "(120,110,300,200)");
    }

    #[test]
    fn visual_tool_7_vector_clip_all_8_subtools() {
        let mut st = VisualToolState::new(
            VisualToolKind::VectorClip,
            Vector2D::new(640.0, 480.0),
            Vector2D::new(640.0, 480.0),
        );
        st.set_lines(
            vec![VisualLineState {
                line_id: 6,
                vector_clip: Some((1, "m 100 100 l 200 100 200 200".into())),
                ..Default::default()
            }],
            0,
        );
        assert_eq!(st.spline().len(), 3);

        // 1. Drag subtool: move point (200, 100) to (220, 100)
        st.set_vector_clip_subtool(VectorClipSubtool::Drag);
        st.handle_event(VisualInputEvent::MouseDown {
            pos: Vector2D::new(200.0, 100.0),
            modifiers: VisualModifiers::default(),
        });
        let drag_res = st.handle_event(VisualInputEvent::MouseMove {
            pos: Vector2D::new(220.0, 100.0),
            modifiers: VisualModifiers::default(),
        });
        st.handle_event(VisualInputEvent::MouseUp {
            pos: Vector2D::new(220.0, 100.0),
            modifiers: VisualModifiers::default(),
        });
        assert_eq!(drag_res.edits[0].tag, "\\clip");
        assert!(drag_res.edits[0].value.contains("220 100"));

        // 2. Line subtool: append line to (100, 200)
        st.set_vector_clip_subtool(VectorClipSubtool::Line);
        st.handle_event(VisualInputEvent::MouseDown {
            pos: Vector2D::new(100.0, 200.0),
            modifiers: VisualModifiers::default(),
        });
        st.handle_event(VisualInputEvent::MouseUp {
            pos: Vector2D::new(100.0, 200.0),
            modifiers: VisualModifiers::default(),
        });
        assert_eq!(st.spline().len(), 4);

        // 3. Convert subtool: convert top line to Bicubic
        st.set_vector_clip_subtool(VectorClipSubtool::Convert);
        let conv_res = st.handle_event(VisualInputEvent::MouseDown {
            pos: Vector2D::new(160.0, 100.0),
            modifiers: VisualModifiers::default(),
        });
        assert!(conv_res.edits[0].value.contains(" b "));
        assert_eq!(st.spline().curves[1].curve_type, SplineCurveType::Bicubic);

        // 4. Insert subtool: split segment
        let before_insert = st.spline().len();
        st.set_vector_clip_subtool(VectorClipSubtool::Insert);
        st.handle_event(VisualInputEvent::MouseDown {
            pos: Vector2D::new(220.0, 150.0),
            modifiers: VisualModifiers::default(),
        });
        assert_eq!(st.spline().len(), before_insert + 1);

        // 5. Remove subtool: click point (100, 200)
        let before_remove = st.spline().len();
        st.set_vector_clip_subtool(VectorClipSubtool::Remove);
        st.handle_event(VisualInputEvent::MouseDown {
            pos: Vector2D::new(100.0, 200.0),
            modifiers: VisualModifiers::default(),
        });
        assert_eq!(st.spline().len(), before_remove - 1);

        // 6. Bicubic subtool
        let before_bicubic = st.spline().len();
        st.set_vector_clip_subtool(VectorClipSubtool::Bicubic);
        st.handle_event(VisualInputEvent::MouseDown {
            pos: Vector2D::new(80.0, 180.0),
            modifiers: VisualModifiers::default(),
        });
        st.handle_event(VisualInputEvent::MouseUp {
            pos: Vector2D::new(80.0, 180.0),
            modifiers: VisualModifiers::default(),
        });
        assert_eq!(st.spline().len(), before_bicubic + 1);
        assert_eq!(
            st.spline().curves.last().unwrap().curve_type,
            SplineCurveType::Bicubic
        );

        // 7. Freehand subtool (threshold 900 -> 30px)
        st.set_vector_clip_subtool(VectorClipSubtool::Freehand);
        st.handle_event(VisualInputEvent::MouseDown {
            pos: Vector2D::new(10.0, 10.0),
            modifiers: VisualModifiers::default(),
        });
        st.handle_event(VisualInputEvent::MouseMove {
            pos: Vector2D::new(50.0, 10.0),
            modifiers: VisualModifiers::default(),
        });
        st.handle_event(VisualInputEvent::MouseMove {
            pos: Vector2D::new(50.0, 50.0),
            modifiers: VisualModifiers::default(),
        });
        st.handle_event(VisualInputEvent::MouseUp {
            pos: Vector2D::new(50.0, 50.0),
            modifiers: VisualModifiers::default(),
        });
        assert_eq!(st.vector_clip_subtool(), VectorClipSubtool::Drag);
        assert_eq!(st.spline().len(), 3);

        // 8. FreehandSmooth subtool (threshold 3600 -> 60px, smooths on mouse up)
        st.set_vector_clip_subtool(VectorClipSubtool::FreehandSmooth);
        st.handle_event(VisualInputEvent::MouseDown {
            pos: Vector2D::new(0.0, 0.0),
            modifiers: VisualModifiers::default(),
        });
        st.handle_event(VisualInputEvent::MouseMove {
            pos: Vector2D::new(100.0, 0.0),
            modifiers: VisualModifiers::default(),
        });
        st.handle_event(VisualInputEvent::MouseMove {
            pos: Vector2D::new(100.0, 100.0),
            modifiers: VisualModifiers::default(),
        });
        let smooth_res = st.handle_event(VisualInputEvent::MouseUp {
            pos: Vector2D::new(100.0, 100.0),
            modifiers: VisualModifiers::default(),
        });
        assert_eq!(st.vector_clip_subtool(), VectorClipSubtool::Drag);
        assert!(smooth_res.edits[0].value.contains(" b "));
    }
}
