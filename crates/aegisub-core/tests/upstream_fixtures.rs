//! Regression test suite against ALL upstream Aegisub test fixtures in `tests/fixtures/`.
//!
//! Covers:
//! - ALL 36 `tests/fixtures/vfr/*` files (matching `tests/tests/vfr.cpp`)
//! - ALL 5 `tests/fixtures/keyframe/*` files (matching `tests/tests/keyframe.cpp`)
//! - ALL 6 `tests/fixtures/charset/*` files (matching `tests/tests/charset.cpp`)
//! - ALL 3 `tests/fixtures/options/*` files (matching `tests/tests/option.cpp`)

use std::fs;
use std::path::{Path, PathBuf};

use aegisub_core::charset::{decode_bytes, detect_encoding_file, DetectReason};
use aegisub_core::color::Color;
use aegisub_core::keyframe::{load_keyframes, save_keyframes};
use aegisub_core::options::{OptionValue, Options};
use aegisub_core::vfr::{Framerate, TimeMode};

fn fixtures_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures")
}

/// Faithful port of `validate_save` from upstream `tests/tests/vfr.cpp`.
fn validate_save(
    good_path: &Path,
    check_path: &Path,
    v2_lines: Option<usize>,
    allow_longer: bool,
) -> bool {
    let good_text = fs::read_to_string(good_path).expect("read good v2 file");
    let check_text = fs::read_to_string(check_path).expect("read check v2 file");

    let mut good_lines = good_text.lines().map(|l| l.trim());
    let mut check_lines = check_text.lines().map(|l| l.trim());

    // Skip header lines
    if good_lines.next().is_none() || check_lines.next().is_none() {
        return false;
    }

    let good_vals: Vec<f64> = good_lines
        .filter(|l| !l.is_empty())
        .filter_map(|l| l.parse::<f64>().ok())
        .collect();
    let check_vals: Vec<f64> = check_lines
        .filter(|l| !l.is_empty())
        .filter_map(|l| l.parse::<f64>().ok())
        .collect();

    if check_vals.len() < good_vals.len() {
        return false;
    }
    if !allow_longer && check_vals.len() != good_vals.len() {
        return false;
    }

    let compare_count = v2_lines.unwrap_or(good_vals.len()).min(good_vals.len());
    for i in 0..compare_count {
        if (good_vals[i] - check_vals[i]).abs() > 1e-9 {
            return false;
        }
    }
    true
}

// ============================================================================
// VFR fixture tests (ALL 36 files in tests/fixtures/vfr/)
// ============================================================================

#[test]
fn vfr_all_36_fixtures_accounted_for() {
    let dir = fixtures_dir().join("vfr");
    let count = fs::read_dir(&dir)
        .expect("read vfr fixtures dir")
        .filter_map(|e| e.ok())
        .filter(|e| e.path().is_file())
        .count();
    assert_eq!(count, 36, "expected all 36 upstream VFR fixtures");
}

#[test]
fn vfr_constructors_good_v1_fixtures() {
    let dir = fixtures_dir().join("vfr");

    assert!(Framerate::from_fps(1.0).is_ok());
    assert!(Framerate::from_timecodes(vec![0, 10]).is_ok());

    // Upstream `lagi_vfr.constructors_good`
    for name in [
        "v1_start_equals_end.txt",
        "v1_whitespace.txt",
        "v1_assume_int.txt",
        "v1_out_of_order.txt",
    ] {
        let fr = Framerate::from_file(&dir.join(name))
            .unwrap_or_else(|e| panic!("valid fixture {name} failed: {e}"));
        assert!(fr.is_loaded(), "{name} should be loaded");
        assert!(fr.is_vfr(), "{name} should be VFR");
    }

    // Verify exact values on v1_start_equals_end (5 single-frame overrides at 25fps -> 40ms each)
    let fr = Framerate::from_file(&dir.join("v1_start_equals_end.txt")).unwrap();
    assert_eq!(fr.time_at_frame(0, TimeMode::Exact), 0);
    assert_eq!(fr.time_at_frame(1, TimeMode::Exact), 40);
    assert_eq!(fr.time_at_frame(2, TimeMode::Exact), 80);
    assert_eq!(fr.time_at_frame(3, TimeMode::Exact), 120);
    assert_eq!(fr.time_at_frame(4, TimeMode::Exact), 160);
    assert_eq!(fr.time_at_frame(5, TimeMode::Exact), 200);

    // Verify v1_assume_int (Assume 25, 0..=10 at 30fps)
    let fr_int = Framerate::from_file(&dir.join("v1_assume_int.txt")).unwrap();
    assert!((fr_int.fps() - 25.0).abs() < 1e-6);
    assert_eq!(fr_int.time_at_frame(0, TimeMode::Exact), 0);
    assert_eq!(fr_int.time_at_frame(3, TimeMode::Exact), 100);

    // Verify v1_out_of_order sorts ranges cleanly (0..=10 and 50..=100)
    let fr_ooo = Framerate::from_file(&dir.join("v1_out_of_order.txt")).unwrap();
    assert_eq!(fr_ooo.timecodes().len(), 102);
    assert_eq!(fr_ooo.time_at_frame(0, TimeMode::Exact), 0);
    assert_eq!(fr_ooo.time_at_frame(1, TimeMode::Exact), 40);
}

#[test]
fn vfr_constructors_bad_cfr_and_timecodes() {
    assert!(Framerate::from_fps(-1.0).is_err());
    assert!(Framerate::from_fps(1000.1).is_err());
    assert!(Framerate::from_fps(f64::NAN).is_err());
    assert!(Framerate::from_fps(f64::INFINITY).is_err());
    assert!(Framerate::from_fps(f64::MAX).is_err());

    assert!(Framerate::from_timecodes(vec![]).is_err());
    assert!(Framerate::from_timecodes(vec![0]).is_err());
    assert!(Framerate::from_timecodes(vec![10, 0]).is_err());
    assert!(Framerate::from_timecodes(vec![0, 0]).is_err());
}

#[test]
fn vfr_constructors_bad_v1_and_v2_fixtures() {
    let dir = fixtures_dir().join("vfr");

    // ALL 14 invalid v1 fixtures from upstream `lagi_vfr.constructors_bad_v1`
    let bad_v1 = [
        "v1_bad_seperators.txt",
        "v1_too_few_parts.txt",
        "v1_too_many_parts.txt",
        "v1_float_frame_number.txt",
        "v1_start_end_overlap.txt",
        "v1_fully_contained.txt",
        "v1_assume_over_1000.txt",
        "v1_override_over_1000.txt",
        "v1_override_zero.txt",
        "v1_negative_start_of_range.txt",
        "v1_end_less_than_start.txt",
        "v1_range_too_large.txt",
        "v1_nan_fps.txt",
        "v1_tiny_fps.txt",
    ];
    for name in bad_v1 {
        let res = Framerate::from_file(&dir.join(name));
        assert!(
            res.is_err(),
            "expected invalid v1 fixture {name} to fail, but got Ok"
        );
    }

    // ALL 3 invalid v2 / empty fixtures from upstream `lagi_vfr.constructors_bad_v2`
    for name in ["v2_empty.txt", "v2_out_of_order.txt", "empty.txt"] {
        let res = Framerate::from_file(&dir.join(name));
        assert!(
            res.is_err(),
            "expected invalid v2/empty fixture {name} to fail, but got Ok"
        );
    }
}

#[test]
fn vfr_load_v2_and_comments_fixtures() {
    let dir = fixtures_dir().join("vfr");

    for name in [
        "v2_1fps.txt",
        "v2_comments.txt",
        "v2_number_in_comment.txt",
    ] {
        let fps = Framerate::from_file(&dir.join(name))
            .unwrap_or_else(|e| panic!("failed loading {name}: {e}"));
        assert_eq!(fps.timecodes().len(), 9, "{name} should have 9 explicit timecodes");
        for i in 0..30 {
            assert_eq!(
                fps.time_at_frame(i, TimeMode::Exact),
                i * 1000,
                "{name} frame {i}"
            );
        }
    }
}

#[test]
fn vfr_validate_save_and_v1_to_v2_conversion_fixtures() {
    let dir = fixtures_dir().join("vfr");
    let tmp = tempfile::tempdir().expect("tempdir");

    // Upstream `lagi_vfr.validate_save` (exercises all 4 validate_*.txt fixtures)
    let base = dir.join("validate_base.txt");
    let diff = dir.join("validate_different.txt");
    let shorter = dir.join("validate_shorter.txt");
    let longer = dir.join("validate_longer.txt");
    assert!(validate_save(&base, &base, None, false));
    assert!(!validate_save(&base, &diff, None, false));
    assert!(!validate_save(&base, &shorter, None, false));
    assert!(!validate_save(&base, &longer, None, false));
    assert!(validate_save(&base, &longer, None, true));

    // Also verify all 4 validate_*.txt fixtures parse cleanly as Framerate
    for p in [&base, &diff, &shorter, &longer] {
        assert!(Framerate::from_file(p).is_ok());
    }

    // Upstream `lagi_vfr.save_vfr_nolen` -> matches `v2_nolen.txt`
    let fr = Framerate::from_timecodes(vec![0, 100, 200]).unwrap();
    let out_nolen = tmp.path().join("v2_nolen.txt");
    fr.save(&out_nolen, 0).unwrap();
    assert!(validate_save(&dir.join("v2_nolen.txt"), &out_nolen, None, false));

    // Upstream `lagi_vfr.save_vfr_len` -> matches `v2_len_3_10.txt` (first 3 exact, 10 total)
    let out_len = tmp.path().join("v2_len_3_10.txt");
    fr.save(&out_len, 10).unwrap();
    assert!(validate_save(&dir.join("v2_len_3_10.txt"), &out_len, Some(3), false));

    // Upstream `lagi_vfr.load_v1_save_v2` -> `v1_mode5.txt` matches `v2_mode5.txt`
    let fr_mode5 = Framerate::from_file(&dir.join("v1_mode5.txt")).unwrap();
    let out_mode5 = tmp.path().join("v2_mode5.txt");
    fr_mode5.save(&out_mode5, 0).unwrap();
    assert!(validate_save(&dir.join("v2_mode5.txt"), &out_mode5, None, true));

    // Upstream `lagi_vfr.load_v1_save_v2_len` -> `v1_assume_30.txt` matches `v2_100_frames_30_fps.txt`
    let fr_30 = Framerate::from_file(&dir.join("v1_assume_30.txt")).unwrap();
    let out_30 = tmp.path().join("v2_100_frames_30_fps.txt");
    fr_30.save(&out_30, 100).unwrap();
    assert!(validate_save(
        &dir.join("v2_100_frames_30_fps.txt"),
        &out_30,
        None,
        false
    ));

    // Upstream `lagi_vfr.load_v1_save_v2_ovr` -> `v1_assume_30_with_override.txt` matches `v2_100_frames_30_with_override.txt`
    let fr_ovr = Framerate::from_file(&dir.join("v1_assume_30_with_override.txt")).unwrap();
    let out_ovr = tmp.path().join("v2_100_frames_30_with_override.txt");
    fr_ovr.save(&out_ovr, 100).unwrap();
    assert!(validate_save(
        &dir.join("v2_100_frames_30_with_override.txt"),
        &out_ovr,
        None,
        false
    ));
}

#[test]
fn vfr_upstream_smpte_and_roundtrip_regression() {
    // NTSC 30000/1001 drop-frame exact checkpoints from upstream `vfr.cpp`
    let ntsc = Framerate::from_rational(30_000, 1001, true).unwrap();
    assert!(ntsc.is_drop_frame());
    assert_eq!(ntsc.smpte_at_frame(0), (0, 0, 0, 0));
    assert_eq!(ntsc.smpte_at_frame(1799), (0, 0, 59, 29));
    assert_eq!(ntsc.smpte_at_frame(1800), (0, 1, 0, 2));
    assert_eq!(ntsc.smpte_at_frame(3597), (0, 1, 59, 29));
    assert_eq!(ntsc.smpte_at_frame(3598), (0, 2, 0, 2));
    assert_eq!(ntsc.smpte_at_frame(107_892), (1, 0, 0, 0));
    assert_eq!(ntsc.frame_at_smpte(0, 1, 0, 0), 1800);
    assert_eq!(ntsc.frame_at_smpte(0, 1, 0, 1), 1800);
    assert_eq!(ntsc.frame_at_smpte(0, 1, 0, 2), 1800);
    assert_eq!(ntsc.frame_at_smpte(1, 0, 0, 0), 107_892);

    // Double NTSC 60000/1001
    let ntsc60 = Framerate::from_rational(60_000, 1001, true).unwrap();
    assert!(ntsc60.is_drop_frame());
    assert_eq!(ntsc60.smpte_at_frame(3599), (0, 0, 59, 59));
    assert_eq!(ntsc60.smpte_at_frame(3600), (0, 1, 0, 4));
    assert_eq!(ntsc60.smpte_at_frame(215_784), (1, 0, 0, 0));
    assert_eq!(ntsc60.frame_at_smpte(0, 3, 0, 0), 10_792);
    assert_eq!(ntsc60.frame_at_smpte(0, 3, 0, 4), 10_792);
    assert_eq!(ntsc60.frame_at_smpte(0, 3, 0, 5), 10_793);

    // Duplicate timestamps (upstream `lagi_vfr.duplicate_timestamps`)
    let dup = Framerate::from_timecodes(vec![0, 0, 1, 2, 2, 3]).unwrap();
    assert_eq!(dup.frame_at_time(0, TimeMode::Exact), 1);
    assert_eq!(dup.frame_at_time(1, TimeMode::Exact), 2);
    assert_eq!(dup.frame_at_time(2, TimeMode::Exact), 4);
    assert_eq!(dup.frame_at_time(3, TimeMode::Exact), 5);
}

// ============================================================================
// Keyframe fixture tests (ALL 5 files in tests/fixtures/keyframe/)
// ============================================================================

#[test]
fn keyframe_all_5_upstream_fixtures() {
    let dir = fixtures_dir().join("keyframe");

    // 1 & 2. Bad files: nonexistent, empty.txt, garbage.txt
    assert!(load_keyframes(Path::new("")).is_err());
    assert!(load_keyframes(&dir.join("empty.txt")).is_err());
    assert!(load_keyframes(&dir.join("garbage.txt")).is_err());

    // 3. aegi.txt -> 135 entries: i * 250
    let expected_aegi: Vec<i32> = (0..135).map(|i| i * 250).collect();
    let actual_aegi = load_keyframes(&dir.join("aegi.txt")).expect("load aegi.txt");
    assert_eq!(actual_aegi, expected_aegi);

    // 4. x264.log -> 41 entries: i * 250
    let expected_x264: Vec<i32> = (0..41).map(|i| i * 250).collect();
    let actual_x264 = load_keyframes(&dir.join("x264.log")).expect("load x264.log");
    assert_eq!(actual_x264, expected_x264);

    // 5. xvid.txt -> exact 496-frame list from upstream `tests/tests/keyframe.cpp`
    let expected_xvid: Vec<i32> = vec![
        0, 52, 53, 55, 57, 80, 114, 168, 182, 234, 240, 242, 244, 250, 251,
        274, 290, 336, 364, 431, 465, 535, 596, 654, 700, 744, 976, 982, 983,
        984, 985, 993, 994, 995, 996, 997, 998, 1006, 1007, 1008, 1009, 1022,
        1066, 1071, 1072, 1073, 1074, 1075, 1081, 1086, 1092, 1096, 1097,
        1099, 1100, 1429, 1445, 1511, 1559, 1575, 1605, 1624, 1634, 1696,
        1760, 1795, 1820, 1873, 1900, 1948, 1958, 1966, 1974, 1983, 1991,
        1999, 2012, 2032, 2194, 2195, 2325, 2354, 2355, 2404, 2411, 2412,
        2414, 2446, 2487, 2489, 2495, 2496, 2497, 2498, 2522, 2538, 2544,
        2552, 2558, 2564, 2575, 2583, 2591, 2599, 2607, 2690, 2695, 2703,
        2711, 2719, 2727, 2735, 2753, 2754, 2756, 2757, 2765, 2766, 2768,
        2769, 2777, 2900, 3048, 3093, 3104, 3116, 3184, 3439, 3605, 3645,
        3649, 3655, 3657, 3659, 3679, 3681, 3749, 3770, 3794, 3815, 3837,
        3862, 3969, 4007, 4044, 4090, 4113, 4157, 4246, 4293, 4480, 4520,
        4573, 4619, 4644, 4661, 4682, 4684, 4686, 4708, 4737, 4739, 4741,
        4777, 4779, 4780, 4783, 4839, 4851, 4863, 4872, 4878, 4884, 4890,
        4896, 4901, 4953, 4975, 4986, 4988, 4990, 4992, 5004, 5068, 5093,
        5160, 5183, 5212, 5233, 5275, 5281, 5326, 5360, 5380, 5493, 5497,
        5498, 5499, 5500, 5517, 5562, 5684, 5708, 5762, 5764, 5821, 5857,
        5975, 5993, 6053, 6099, 6172, 6224, 6248, 6272, 6305, 6329, 6353,
        6377, 6414, 6438, 6465, 6499, 6567, 6677, 6736, 6781, 6809, 6873,
        6985, 7031, 7115, 7199, 7283, 7367, 7451, 7535, 7619, 7703, 8177,
        8232, 8484, 8505, 8595, 8659, 8699, 8967, 9004, 9021, 9064, 9116,
        9164, 9271, 9293, 9327, 9379, 9505, 9663, 9754, 9800, 9845, 9911,
        9936, 9976, 9992, 10186, 10452, 10523, 10677, 10716, 10816, 10852,
        10950, 11102, 11149, 11169, 11295, 11314, 11377, 11417, 11458, 11641,
        11681, 11712, 11892, 11920, 11978, 12016, 12119, 12195, 12561, 12661,
        12725, 12727, 12728, 12729, 12839, 12983, 12988, 13032, 13096, 13173,
        13175, 13203, 13215, 13239, 13251, 13268, 13300, 13324, 13332, 13390,
        13429, 13531, 13588, 13661, 13828, 13873, 13932, 13964, 14013, 14151,
        14239, 14356, 14384, 14596, 14625, 14655, 14736, 14797, 14921, 14965,
        15001, 15048, 15141, 15181, 15264, 15328, 15416, 15595, 15636, 15706,
        15758, 15867, 15908, 16150, 16416, 16457, 16504, 16569, 16622, 16686,
        16723, 16814, 16982, 17138, 17210, 17243, 17273, 17303, 17333, 17438,
        17516, 17591, 17687, 17747, 17894, 17960, 17984, 18032, 18056, 18080,
        18116, 18227, 18301, 18407, 18467, 18605, 18695, 18803, 18917, 18989,
        19049, 19304, 19415, 19502, 19583, 19688, 19847, 19961, 20069, 20093,
        20126, 20165, 20228, 20276, 20318, 20363, 20423, 20456, 20570, 20651,
        20701, 20789, 20834, 20922, 20968, 21075, 21112, 21145, 21185, 21232,
        21274, 21313, 21354, 21382, 21410, 21444, 21469, 21473, 21482, 21484,
        21486, 21488, 21489, 21514, 21516, 21518, 21542, 21594, 21634, 21700,
        21752, 21798, 21800, 21810, 21812, 21828, 21830, 21840, 21842, 21844,
        21846, 21848, 21850, 21854, 21885, 21901, 21916, 21933, 21988, 21999,
        22016, 22035, 22037, 22038, 22040, 22042, 22044, 22054, 22055, 22057,
        22059, 22061, 22066, 22068, 22069, 22189, 22229, 22296, 22312, 22388,
        22464, 22496, 22578, 22636, 22664, 22665, 22699, 22730, 22777, 22800,
        22882, 22904, 23042, 23069, 23178, 23196, 23198, 23206, 23222, 23230,
        23238, 23240, 23302, 23353, 23424, 23502, 23526, 23549, 23632, 23674,
        23724, 23805, 23845, 23906, 23937, 24038, 24106, 24174, 24194, 24226,
        24290, 24294, 24315, 24356, 24609, 24638, 24698, 24721, 24858, 24898,
        24948, 25068, 25218, 25253, 25298, 25375, 25421, 25461, 25575, 25725,
        25785, 25926, 26067, 26196, 26280, 26322, 26358, 26424, 26460, 26490,
        26514, 26537, 26572, 26674, 26696, 26781, 26806, 26824, 27150, 27177,
        27201, 27301, 27358, 27402, 27460, 27494, 27601, 27708, 27786, 27860,
        27905, 27981, 28009, 28034, 28061, 28086, 28114, 28140, 28221, 28285,
        28538, 28573, 28724, 28762, 28966, 29138, 29166, 29231, 29364, 29434,
        29474, 29569, 29585, 29677, 29753, 29882, 29929, 30094, 30160, 30185,
        30217, 30229, 30233, 30234, 30235, 30236, 30237, 30242, 30243, 30268,
        30282, 30289, 30301, 30329, 30412, 30426, 30433, 30445, 30477, 30602,
        30635, 30744, 30783, 30894, 30927, 31110, 31375, 31377, 31379, 31381,
        31383, 31384, 31388, 31437, 31458, 31474, 31620, 31770, 32139, 32317,
        32321, 32323, 32326, 32344, 32346, 32347, 32349, 32354, 32433, 32518,
        32594, 32801, 32820, 32881, 32989, 33060, 33130, 33162, 33233, 33273,
        33325, 33344, 33362, 33388, 33408, 33438, 33458, 33561, 33644, 33700,
        33880, 33923, 33969, 33982, 33991, 34010, 34025, 34043, 34055, 34065,
        34082, 34102, 34112, 34122, 34142, 34158, 34170, 34187, 34211,
    ];
    let actual_xvid = load_keyframes(&dir.join("xvid.txt")).expect("load xvid.txt");
    assert_eq!(actual_xvid, expected_xvid);

    // Save + reload roundtrip (upstream `lagi_keyframe.save`)
    let tmp = tempfile::tempdir().expect("tempdir");
    let out_path = tmp.path().join("out.txt");
    let kfs = vec![0, 5, 70, 180, 300];
    save_keyframes(&out_path, &kfs).expect("save keyframes");
    assert_eq!(load_keyframes(&out_path).expect("reload keyframes"), kfs);
}

// ============================================================================
// Charset fixture tests (ALL 6 files in tests/fixtures/charset/)
// ============================================================================

#[test]
fn charset_all_6_upstream_fixtures() {
    let dir = fixtures_dir().join("charset");

    // 1. utf-8.txt -> ("utf-8", ValidUtf8)
    let (enc, reason) = detect_encoding_file(&dir.join("utf-8.txt")).unwrap();
    assert_eq!(reason, DetectReason::ValidUtf8);
    assert_eq!(enc, "utf-8");

    // 2. ascii.txt -> ("utf-8", ValidUtf8)
    let (enc, reason) = detect_encoding_file(&dir.join("ascii.txt")).unwrap();
    assert_eq!(reason, DetectReason::ValidUtf8);
    assert_eq!(enc, "utf-8");

    // 3. utf-8-bom.txt -> ("utf-8", Signature)
    let (enc, reason) = detect_encoding_file(&dir.join("utf-8-bom.txt")).unwrap();
    assert_eq!(reason, DetectReason::Signature);
    assert_eq!(enc, "utf-8");

    // 4. binary.png -> ("binary", BinaryHeuristic)
    let (enc, reason) = detect_encoding_file(&dir.join("binary.png")).unwrap();
    assert_eq!(reason, DetectReason::BinaryHeuristic);
    assert_eq!(enc, "binary");

    // 5. windows-1250.txt -> statistical detector (`Chardet`), decodes Czech text cleanly
    let win1250_path = dir.join("windows-1250.txt");
    let (enc, reason) = detect_encoding_file(&win1250_path).unwrap();
    assert_eq!(reason, DetectReason::Chardet);
    assert!(
        !enc.is_empty() && enc != "utf-8" && enc != "binary",
        "unexpected encoding for windows-1250.txt: {enc}"
    );
    let raw_win1250 = fs::read(&win1250_path).unwrap();
    let decoded = decode_bytes(&raw_win1250, "windows-1250").unwrap();
    assert!(
        decoded.contains("českém jazyce"),
        "expected Czech text after windows-1250 decode, got: {decoded}"
    );

    // 6. utf-8-truncated.txt -> invalid UTF-8 tail triggers statistical detector (`Chardet`)
    let (_enc, reason) = detect_encoding_file(&dir.join("utf-8-truncated.txt")).unwrap();
    assert_eq!(reason, DetectReason::Chardet);
}

// ============================================================================
// Options fixture tests (ALL 3 files in tests/fixtures/options/)
// ============================================================================

const DEFAULT_OPT: &str = r#"{"Valid" : "This is valid"}"#;
const ALL_TYPES: &str = r#"{
    "Integer" : 0,
    "Double" : 0.1,
    "String" : "",
    "Color" : "rgb(0, 0, 0)",
    "Boolean" : false,
    "Array" : {
        "Integer" : [{ "int" : 0 }, {"int" : 0}],
        "Double" : [{ "double" : 0.1 }, {"double" : 0.1}],
        "String" : [{ "string" : "" }, {"string" : ""}],
        "Color" : [{ "color" : "rgb(0,0,0)" }, {"color" : "rgb(0,0,0)"}],
        "Boolean" : [{ "bool" : false }, {"bool" : false}]
    }
}"#;

#[test]
fn options_all_3_upstream_fixtures_and_regression_cases() {
    let dir = fixtures_dir().join("options");
    let string_json = dir.join("string.json");
    let null_json = dir.join("null.json");
    let all_bool_json = dir.join("all_bool.json");

    // 1. string.json: construct, get existing, reject nonexistent
    let mut opt = Options::load_defaults(Some(&string_json), DEFAULT_OPT).unwrap();
    opt.config_user().unwrap();
    assert_eq!(opt.get_string("Valid").unwrap(), "This is valid");
    assert!(opt.get("Nonexistent option").is_err());

    // Nonexistent user config path is tolerated cleanly
    let mut nonexist = Options::load_defaults(Some(Path::new("")), DEFAULT_OPT).unwrap();
    nonexist.config_user().unwrap();
    assert_eq!(nonexist.get_string("Valid").unwrap(), "This is valid");

    // 2. null.json: invalid user config falls back to default, whereas null in defaults is rejected
    let mut opt_null = Options::load_defaults(Some(&null_json), DEFAULT_OPT).unwrap();
    opt_null.config_user().unwrap();
    assert_eq!(opt_null.get_string("Valid").unwrap(), "This is valid");
    assert!(opt_null.get("Null").is_err());
    assert!(Options::load_defaults(None, r#"{"Null" : null}"#).is_err());

    // 3. all_bool.json: mixed valid and invalid types in user config loads all valid entries
    let def_mixed = r#"{"1" : false, "2" : 1, "3" : false }"#;
    let mut opt_mixed = Options::load_defaults(Some(&all_bool_json), def_mixed).unwrap();
    opt_mixed.config_user().unwrap();
    assert!(opt_mixed.get_bool("1").unwrap());
    assert_eq!(opt_mixed.get_int("2").unwrap(), 1);
    assert!(opt_mixed.get_bool("3").unwrap());

    // Nested options, arrays, heterogeneous/unknown/malformed arrays, empty object
    let opt_nested = Options::load_defaults(
        None,
        r#"{ "a" : { "b" : { "c" : { "c" : "value" } } } }"#,
    )
    .unwrap();
    assert_eq!(opt_nested.get_string("a/b/c/c").unwrap(), "value");

    assert!(Options::load_defaults(None, r#"{ "obj" : {} }"#).is_ok());
    assert!(Options::load_defaults(None, r#"{ "key" : [ { "bool" : true }] }"#).is_ok());
    assert!(Options::load_defaults(
        None,
        r#"{ "key" : [ { "bool" : true }, { "double" : 1.0 } ] }"#
    )
    .is_err());
    assert!(Options::load_defaults(None, r#"{ "arr" : [ { "float" : 5.0 } ] }"#).is_err());
    assert!(Options::load_defaults(None, r#"{ "arr" : [ {} ] }"#).is_err());
    assert!(
        Options::load_defaults(None, r#"{ "arr" : [ { "double" : 5.0 }, {} ] }"#).is_err()
    );
    assert!(Options::load_defaults(
        None,
        r#"{ "arr" : [ { "double" : 5.0, "int" : 5 } ] }"#
    )
    .is_err());

    // int vs double
    let opt_num = Options::load_defaults(None, r#"{ "int" : 5, "double" : 5.0 }"#).unwrap();
    assert_eq!(opt_num.get_int("int").unwrap(), 5);
    assert!((opt_num.get_double("double").unwrap() - 5.0).abs() < 1e-12);

    // color vs string (exact matrix from upstream `lagi_option.color_vs_string`)
    for s in ["#", "#a", "#aabb", "&"] {
        let json = format!(r#"{{ "{s}" : "{s}" }}"#);
        let o = Options::load_defaults(None, &json).unwrap();
        assert_eq!(o.get_string(s).unwrap(), s, "expected string for {s}");
    }
    for s in ["#abc", "#aabbcc", "&H000000&", "&H00000000"] {
        let json = format!(r#"{{ "{s}" : "{s}" }}"#);
        let o = Options::load_defaults(None, &json).unwrap();
        assert!(o.get_color(s).is_ok(), "expected color for {s}");
    }

    // Flush roundtrip across all 10 OptionValue types (upstream `lagi_option.flush_roundtrip`)
    let tmp = tempfile::tempdir().expect("tempdir");
    let cfg_path = tmp.path().join("options_roundtrip.json");
    {
        let mut o = Options::load_defaults(Some(&cfg_path), ALL_TYPES).unwrap();
        o.set("Integer", OptionValue::Int(1)).unwrap();
        o.set("Double", OptionValue::Double(1.1)).unwrap();
        o.set("String", OptionValue::String("hello".into())).unwrap();
        o.set(
            "Color",
            OptionValue::Color(Color::parse("rgb(255,255,255)").unwrap()),
        )
        .unwrap();
        o.set("Boolean", OptionValue::Bool(true)).unwrap();
        o.set("Array/Integer", OptionValue::ListInt(vec![1]))
            .unwrap();
        o.set("Array/Double", OptionValue::ListDouble(vec![1.1]))
            .unwrap();
        o.set(
            "Array/String",
            OptionValue::ListString(vec!["hello".into()]),
        )
        .unwrap();
        o.set(
            "Array/Color",
            OptionValue::ListColor(vec![Color::parse("rgb(255,255,255)").unwrap()]),
        )
        .unwrap();
        o.set("Array/Boolean", OptionValue::ListBool(vec![true]))
            .unwrap();
        o.flush(None).unwrap();
    }
    {
        let mut o = Options::load_defaults(Some(&cfg_path), ALL_TYPES).unwrap();
        o.config_user().unwrap();
        assert_eq!(o.get_int("Integer").unwrap(), 1);
        assert!((o.get_double("Double").unwrap() - 1.1).abs() < 1e-12);
        assert_eq!(o.get_string("String").unwrap(), "hello");
        assert_eq!(o.get_color("Color").unwrap().rgb_formatted(), "rgb(255, 255, 255)");
        assert!(o.get_bool("Boolean").unwrap());
        assert_eq!(o.get("Array/Integer").unwrap().as_list_int().unwrap(), &[1]);
        assert_eq!(
            o.get("Array/Double").unwrap().as_list_double().unwrap(),
            &[1.1]
        );
        assert_eq!(
            o.get("Array/String").unwrap().as_list_string().unwrap(),
            &["hello".to_string()]
        );
        assert_eq!(
            o.get("Array/Color").unwrap().as_list_color().unwrap()[0].rgb_formatted(),
            "rgb(255, 255, 255)"
        );
        assert_eq!(
            o.get("Array/Boolean").unwrap().as_list_bool().unwrap(),
            &[true]
        );
    }
}
