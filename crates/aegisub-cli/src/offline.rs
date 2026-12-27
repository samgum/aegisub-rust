//! Headless offline subtitle conversion and inspection powered by `aegisub-formats`.
//!
//! Supports all 12+ formats registered in [`aegisub_formats::FormatRegistry`]:
//! `.ass`, `.ssa`, `.srt`, `.lrc`, `.ttml`, `.dfxp`, `.xml`, `.mkv`, `.mka`, `.mks`,
//! `.stl`, `.sub`, `.ttxt`, `.txt`, `.encore.txt`, `.transtation.txt`.

use std::fs;
use std::path::Path;

use aegisub_ass::AssFile;
use aegisub_core::Framerate;
use aegisub_formats::FormatRegistry;
use serde_json::{json, Map, Value};

use crate::{CliError, Result};

/// Convert a subtitle file between any supported input and output formats without needing
/// the Aegisub GUI to be running.
pub fn convert_file(input: &Path, output: &Path, encoding: Option<&str>) -> Result<Value> {
    if !input.exists() {
        return Err(CliError::Io(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!("Input file does not exist: {}", input.display()),
        )));
    }

    let registry = FormatRegistry::new();
    let reader = registry.get_reader(input, encoding)?;
    let writer = registry.get_writer(output)?;
    let fps = Framerate::default();

    let mut file = AssFile::new();
    reader.read_file(&mut file, input, &fps, encoding)?;

    if let Some(parent) = output.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }

    writer.write_file(&file, output, &fps, encoding)?;

    Ok(json!({
        "ok": true,
        "input_path": input.to_string_lossy(),
        "output_path": output.to_string_lossy(),
        "input_format": reader.name(),
        "output_format": writer.name(),
        "line_count": file.events.len(),
    }))
}

/// Inspect a subtitle file offline and return `[Script Info]`, `[V4+ Styles]`, total line count,
/// and 1-based sliced dialogue lines as structured JSON.
pub fn inspect_file(input: &Path, from: Option<usize>, to: Option<usize>) -> Result<Value> {
    inspect_file_with_encoding(input, from, to, None)
}

/// Inspect a subtitle file offline with an optional explicit character encoding.
pub fn inspect_file_with_encoding(
    input: &Path,
    from: Option<usize>,
    to: Option<usize>,
    encoding: Option<&str>,
) -> Result<Value> {
    if !input.exists() {
        return Err(CliError::Io(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!("Input file does not exist: {}", input.display()),
        )));
    }

    let registry = FormatRegistry::new();
    let reader = registry.get_reader(input, encoding)?;
    let fps = Framerate::default();

    let mut file = AssFile::new();
    reader.read_file(&mut file, input, &fps, encoding)?;

    let (script_width, script_height) = file.get_resolution();

    let mut script_info = Map::new();
    for info in &file.info {
        script_info.insert(info.key.clone(), Value::String(info.value.clone()));
    }

    let styles: Vec<Value> = file
        .styles
        .iter()
        .map(|st| {
            json!({
                "name": st.name,
                "font": st.font,
                "fontsize": st.fontsize,
                "bold": st.bold,
                "italic": st.italic,
                "alignment": st.alignment,
                "outline_w": st.outline_w,
                "shadow_w": st.shadow_w,
                "primary": st.primary.ass_style_formatted(),
                "secondary": st.secondary.ass_style_formatted(),
                "outline": st.outline.ass_style_formatted(),
                "shadow": st.shadow.ass_style_formatted(),
            })
        })
        .collect();

    let from_row = from.unwrap_or(1).max(1);
    let to_row = to.unwrap_or(0);

    let mut lines = Vec::new();
    for (idx, d) in file.events.iter().enumerate() {
        let row = idx + 1;
        if row < from_row {
            continue;
        }
        if to_row > 0 && row > to_row {
            break;
        }
        lines.push(json!({
            "row": row,
            "id": d.id,
            "comment": d.comment,
            "layer": d.layer,
            "start_ms": d.start.ms(),
            "end_ms": d.end.ms(),
            "start": d.start.ass_formatted(false),
            "end": d.end.ass_formatted(false),
            "style": d.style,
            "actor": d.actor,
            "effect": d.effect,
            "text": d.text,
            "stripped_text": d.get_stripped_text(),
        }));
    }

    let lrc_title = file.get_script_info("LRC Title");
    let title = if !lrc_title.is_empty() {
        lrc_title
    } else {
        file.get_script_info("Title")
    };
    let artist = file.get_script_info("LRC Artist");

    Ok(json!({
        "ok": true,
        "file": input.to_string_lossy(),
        "format": reader.name(),
        "title": title,
        "artist": artist,
        "script_width": script_width,
        "script_height": script_height,
        "script_info": Value::Object(script_info),
        "styles": styles,
        "line_count": file.events.len(),
        "total_lines": file.events.len(),
        "lines": lines,
    }))
}
