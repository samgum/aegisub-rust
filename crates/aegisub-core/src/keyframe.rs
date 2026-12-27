//! Keyframe file loading (all 7 formats) and saving (Aegisub v1).
//!
//! Faithful port of `libaegisub/common/keyframe.cpp`.
//!
//! Supported formats:
//! 1. Aegisub keyframe format v1 (`# keyframe format v1`)
//! 2. XviD 2-pass stat file (`# XviD 2pass stat file`)
//! 3. FFmpeg 2-pass xvid log (`# ffmpeg 2-pass log file, using xvid codec`)
//! 4. avconv 2-pass xvid log (`# avconv 2-pass log file, using xvid codec`)
//! 5. DivX (`##map version`)
//! 6. x264 2-pass stats (`#options:`)
//! 7. WWXD qpfile log (`# WWXD log file, using qpfile format`)

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;

use crate::{Error, Result};

fn parse_agi_keyframes<'a>(mut lines: impl Iterator<Item = &'a str>) -> Vec<i32> {
    // Skip the `fps <val>` line (matching upstream `file >> fps_str; file >> fps;`)
    let mut ret = Vec::new();
    let mut skipped_fps = false;
    for line in &mut lines {
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        if !skipped_fps && t.starts_with("fps") {
            skipped_fps = true;
            continue;
        }
        skipped_fps = true;
        if let Ok(frame) = t.parse::<i32>() {
            ret.push(frame);
        }
    }
    ret
}

fn parse_enumerated<'a>(
    lines: impl Iterator<Item = &'a str>,
    classify: impl Fn(&str) -> Option<char>,
) -> Vec<i32> {
    let mut count = 0i32;
    let mut ret = Vec::new();
    for line in lines {
        if let Some(c) = classify(line) {
            match c.to_ascii_lowercase() {
                'i' => {
                    ret.push(count);
                    count += 1;
                }
                'p' | 'b' => {
                    count += 1;
                }
                _ => {}
            }
        }
    }
    ret
}

fn classify_xvid(line: &str) -> Option<char> {
    line.chars().next()
}

fn classify_divx(line: &str) -> Option<char> {
    for target in ['I', 'P', 'B'] {
        if line.contains(target) {
            return Some(target);
        }
    }
    None
}

fn classify_x264(line: &str) -> Option<char> {
    let pos = line.find("type:")?;
    line[pos + 5..].chars().next()
}

fn parse_wwxd<'a>(lines: impl Iterator<Item = &'a str>) -> Result<Vec<i32>> {
    let mut ret = Vec::new();
    for line in lines {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let frame_str = parts.next().ok_or_else(|| {
            Error::InvalidKeyframe("WWXD keyframe file not in qpfile format".into())
        })?;
        let type_str = parts.next().ok_or_else(|| {
            Error::InvalidKeyframe("WWXD keyframe file not in qpfile format".into())
        })?;
        let frame_no: i32 = frame_str.parse().map_err(|_| {
            Error::InvalidKeyframe("WWXD keyframe file not in qpfile format".into())
        })?;
        let frame_type = type_str.chars().next().ok_or_else(|| {
            Error::InvalidKeyframe("WWXD keyframe file not in qpfile format".into())
        })?;
        if frame_type == 'I' && frame_no >= 0 {
            ret.push(frame_no);
        }
    }
    Ok(ret)
}

/// Parse keyframes from text content in any of the 7 supported formats.
pub fn load_keyframes_str(content: &str) -> Result<Vec<i32>> {
    let mut lines = content.lines().map(|l| l.trim_end_matches('\r'));
    let header = lines
        .next()
        .ok_or_else(|| Error::InvalidKeyframe("Empty keyframe file".into()))?;

    if header == "# keyframe format v1" {
        return Ok(parse_agi_keyframes(lines));
    }
    if header.starts_with("# XviD 2pass stat file")
        || header.starts_with("# ffmpeg 2-pass log file, using xvid codec")
        || header.starts_with("# avconv 2-pass log file, using xvid codec")
    {
        return Ok(parse_enumerated(lines, classify_xvid));
    }
    if header.starts_with("##map version") {
        return Ok(parse_enumerated(lines, classify_divx));
    }
    if header.starts_with("#options:") {
        return Ok(parse_enumerated(lines, classify_x264));
    }
    if header.starts_with("# WWXD log file, using qpfile format") {
        return parse_wwxd(lines);
    }

    Err(Error::InvalidKeyframe(
        "File header does not match any known formats".into(),
    ))
}

/// Load keyframes from a file on disk.
pub fn load_keyframes(path: &Path) -> Result<Vec<i32>> {
    let content = std::fs::read_to_string(path)?;
    load_keyframes_str(&content)
}

/// Save keyframes to a file in Aegisub keyframe format v1.
pub fn save_keyframes(path: &Path, keyframes: &[i32]) -> Result<()> {
    let file = File::create(path)?;
    let mut out = BufWriter::new(file);
    writeln!(out, "# keyframe format v1")?;
    writeln!(out, "fps 0")?;
    for &kf in keyframes {
        writeln!(out, "{kf}")?;
    }
    out.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn load_all_7_formats() {
        // 1. Aegisub v1
        assert_eq!(
            load_keyframes_str("# keyframe format v1\nfps 0\n0\n12\n45\n").unwrap(),
            vec![0, 12, 45]
        );
        // 2. XviD
        assert_eq!(
            load_keyframes_str("# XviD 2pass stat file\ni 1\np 2\nb 3\ni 4\n").unwrap(),
            vec![0, 3]
        );
        // 3. FFmpeg
        assert_eq!(
            load_keyframes_str("# ffmpeg 2-pass log file, using xvid codec\ni\np\ni\n").unwrap(),
            vec![0, 2]
        );
        // 4. avconv
        assert_eq!(
            load_keyframes_str("# avconv 2-pass log file, using xvid codec\nI\nB\nP\nI\n").unwrap(),
            vec![0, 3]
        );
        // 5. DivX
        assert_eq!(
            load_keyframes_str("##map version 1\n0 I\n1 P\n2 B\n3 I\n").unwrap(),
            vec![0, 3]
        );
        // 6. x264
        assert_eq!(
            load_keyframes_str("#options: 1280x720\nin:0 out:0 type:I q:20\nin:1 out:1 type:P q:22\nin:2 out:2 type:i q:21\n").unwrap(),
            vec![0, 2]
        );
        // 7. WWXD
        assert_eq!(
            load_keyframes_str("# WWXD log file, using qpfile format\n# comment\n0 I\n1 P\n42 I -1\n").unwrap(),
            vec![0, 42]
        );
        // Unknown header
        assert!(load_keyframes_str("# unknown\n0\n").is_err());
    }

    #[test]
    fn save_and_reload() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("kf.txt");
        let kfs = vec![0, 24, 120, 500];
        save_keyframes(&path, &kfs).unwrap();
        assert_eq!(load_keyframes(&path).unwrap(), kfs);
    }
}
