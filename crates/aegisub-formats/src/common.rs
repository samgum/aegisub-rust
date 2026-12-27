//! Common `SubtitleFormat` trait, text file I/O helpers, dialogue transformation
//! utilities, and `FormatRegistry`.
//!
//! Faithful port of `src/subtitle_format.h` and `src/subtitle_format.cpp`.

use std::fs;
use std::path::Path;

use aegisub_ass::{AssDialogue, AssFile};
use aegisub_core::charset::{decode_bytes, detect_encoding, encode_string};
use aegisub_core::vfr::Framerate;

use crate::ass::AssSubtitleFormat;
use crate::ebu3264::Ebu3264SubtitleFormat;
use crate::encore::EncoreSubtitleFormat;
use crate::lrc::LrcSubtitleFormat;
use crate::microdvd::MicroDvdSubtitleFormat;
use crate::mkv::MkvSubtitleFormat;
use crate::srt::SrtSubtitleFormat;
use crate::ssa::SsaSubtitleFormat;
use crate::transtation::TranStationSubtitleFormat;
use crate::ttml::TtmlSubtitleFormat;
use crate::ttxt::TtxtSubtitleFormat;
use crate::txt::TxtSubtitleFormat;
use crate::{Error, Result};

/// Case-insensitive file extension check supporting multi-dot extensions
/// such as `"encore.txt"` and `"transtation.txt"` (matching `agi::fs::HasExtension`).
pub fn has_extension(path: &Path, ext: &str) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let clean_ext = ext.strip_prefix('.').unwrap_or(ext);
    let suffix = format!(".{}", clean_ext);
    name.len() >= suffix.len()
        && name.as_bytes()[name.len() - suffix.len()..].eq_ignore_ascii_case(suffix.as_bytes())
}

/// Read a text file from disk using an explicit encoding or auto-detection.
pub fn read_text_file(path: &Path, encoding: Option<&str>) -> Result<String> {
    let bytes = fs::read(path)?;
    let enc = match encoding {
        Some(e) if !e.trim().is_empty() => e.trim().to_string(),
        _ => {
            let (detected, _) = detect_encoding(&bytes);
            if detected == "binary" {
                "utf-8".to_string()
            } else {
                detected
            }
        }
    };
    let decoded = decode_bytes(&bytes, &enc)?;
    Ok(decoded.strip_prefix('\u{FEFF}').unwrap_or(&decoded).to_string())
}

/// The lower-level encoder may substitute question marks or HTML numeric
/// references. Never replace a user's subtitle with a lossy conversion.
pub(crate) fn encode_checked(content: &str, encoding: &str) -> Result<Vec<u8>> {
    let bytes = encode_string(content, encoding)?;
    if decode_bytes(&bytes, encoding)? != content {
        return Err(Error::Unsupported(format!(
            "{encoding} cannot represent this subtitle without loss. Choose UTF-8."
        )));
    }
    Ok(bytes)
}

/// Write text in the requested encoding. Keep XML declarations and byte order
/// marks consistent so other programs can open the result without a UI override.
pub fn write_text_file(path: &Path, content: &str, encoding: Option<&str>) -> Result<()> {
    let enc = encoding.unwrap_or_default().trim().to_ascii_lowercase();
    let (label, bom): (&str, &[u8]) = match enc.as_str() {
        "" | "utf-8" | "utf8" => {
            fs::write(path, content.as_bytes())?;
            return Ok(());
        }
        "utf-16" | "utf-16le" | "utf16le" => ("utf-16le", &[0xff, 0xfe]),
        "utf-16be" | "utf16be" => ("utf-16be", &[0xfe, 0xff]),
        "utf-32le" | "utf32le" => ("utf-32le", &[0xff, 0xfe, 0, 0]),
        "utf-32be" | "utf32be" => ("utf-32be", &[0, 0, 0xfe, 0xff]),
        other => (other, &[]),
    };
    let mut text = std::borrow::Cow::Borrowed(content);
    if content.starts_with("<?xml ") && ["ttml", "dfxp", "ttxt"].iter().any(|ext| has_extension(path, ext)) {
        let xml_label = match bom.len() {
            2 => "UTF-16",
            4 => "UTF-32",
            _ => label,
        };
        text = std::borrow::Cow::Owned(content.replacen("encoding=\"UTF-8\"", &format!("encoding=\"{xml_label}\""), 1));
    }
    let bytes = if bom.is_empty() {
        encode_checked(&text, label)?
    } else {
        let mut bytes = bom.to_vec();
        bytes.extend(encode_string(text.trim_start_matches('\u{feff}'), label)?);
        bytes
    };
    fs::write(path, bytes)?;
    Ok(())
}

/// Base trait implemented by all 12 subtitle format handlers.
pub trait SubtitleFormat: Send + Sync {
    /// Human-readable format name (matching upstream `SubtitleFormat::GetName`).
    fn name(&self) -> &'static str;

    /// File extensions supported for reading (without leading dot).
    fn read_wildcards(&self) -> &'static [&'static str] {
        &[]
    }

    /// File extensions supported for writing (without leading dot).
    fn write_wildcards(&self) -> &'static [&'static str] {
        &[]
    }

    /// Returns `true` if this format can read the given path.
    fn can_read_file(&self, path: &Path, _encoding: Option<&str>) -> bool {
        self.read_wildcards()
            .iter()
            .any(|ext| has_extension(path, ext))
    }

    /// Returns `true` if this format can write the given path.
    fn can_write_file(&self, path: &Path) -> bool {
        self.write_wildcards()
            .iter()
            .any(|ext| has_extension(path, ext))
    }

    /// Returns `true` if `file` can be saved losslessly in this format.
    fn can_save(&self, file: &AssFile) -> bool {
        default_can_save(file)
    }

    /// Read subtitles from a file on disk into `target`.
    fn read_file(
        &self,
        target: &mut AssFile,
        path: &Path,
        fps: &Framerate,
        encoding: Option<&str>,
    ) -> Result<()> {
        if self.read_wildcards().is_empty() {
            return Err(Error::Unsupported(format!(
                "{} format does not support reading",
                self.name()
            )));
        }
        let content = read_text_file(path, encoding)?;
        self.read_str(target, &content, fps)
    }

    /// Parse subtitles from an in-memory UTF-8 string into `target`.
    fn read_str(&self, _target: &mut AssFile, _content: &str, _fps: &Framerate) -> Result<()> {
        Err(Error::Unsupported(format!(
            "{} format does not support reading from string",
            self.name()
        )))
    }

    /// Write `src` to `path` on disk.
    fn write_file(
        &self,
        src: &AssFile,
        path: &Path,
        fps: &Framerate,
        encoding: Option<&str>,
    ) -> Result<()> {
        if self.write_wildcards().is_empty() {
            return Err(Error::Unsupported(format!(
                "{} format does not support writing",
                self.name()
            )));
        }
        let content = self.write_string(src, fps)?;
        write_text_file(path, &content, encoding)
    }

    /// Serialize `src` into an in-memory string.
    fn write_string(&self, _src: &AssFile, _fps: &Framerate) -> Result<String> {
        Err(Error::Unsupported(format!(
            "{} format does not support writing to string",
            self.name()
        )))
    }

    /// Export `src` to `path` (may omit project-specific metadata such as ASS garbage/extradata).
    fn export_file(
        &self,
        src: &AssFile,
        path: &Path,
        fps: &Framerate,
        encoding: Option<&str>,
    ) -> Result<()> {
        self.write_file(src, path, fps, encoding)
    }
}

/// Default losslessness check: rejects files with attachments, non-`"Default"` styles,
/// or any override tags/comments/drawings.
pub fn default_can_save(file: &AssFile) -> bool {
    if !file.attachments.is_empty() {
        return false;
    }
    for line in &file.events {
        if line.style != "Default" || line.get_stripped_text() != line.text {
            return false;
        }
    }
    true
}

/// Strip all ASS override tags, comments, and drawings from every dialogue event.
pub fn strip_tags(file: &mut AssFile) {
    for ev in &mut file.events {
        ev.strip_tags();
    }
}

/// Remove all commented or empty dialogue lines from `file`.
pub fn strip_comments(file: &mut AssFile) {
    file.events.retain(|diag| !diag.comment && !diag.text.is_empty());
    file.reindex_rows();
}

/// Replace `\h` with `" "` and `\n`/`\N` with `newline`, optionally collapsing
/// consecutive line breaks into a single `newline`.
pub fn convert_newlines(file: &mut AssFile, newline: &str, merge_line_breaks: bool) {
    for ev in &mut file.events {
        let mut repl = ev.text.replace("\\h", " ");
        repl = replace_ascii_case_insensitive(&repl, "\\n", newline);
        if merge_line_breaks && !newline.is_empty() {
            let dbl = format!("{newline}{newline}");
            while repl.contains(&dbl) {
                repl = repl.replace(&dbl, newline);
            }
        }
        ev.text = repl;
    }
}

fn replace_ascii_case_insensitive(haystack: &str, needle: &str, replacement: &str) -> String {
    if needle.is_empty() || haystack.len() < needle.len() {
        return haystack.to_string();
    }
    let h_bytes = haystack.as_bytes();
    let n_bytes = needle.as_bytes();
    let n_len = n_bytes.len();
    let mut out = String::with_capacity(haystack.len());
    let mut i = 0usize;
    let mut last = 0usize;
    while i + n_len <= h_bytes.len() {
        if h_bytes[i..i + n_len].eq_ignore_ascii_case(n_bytes) {
            out.push_str(&haystack[last..i]);
            out.push_str(replacement);
            i += n_len;
            last = i;
        } else {
            i += 1;
        }
    }
    out.push_str(&haystack[last..]);
    out
}

/// Split and merge overlapping dialogue lines so that no two lines overlap in time.
///
/// Exact port of `SubtitleFormat::RecombineOverlaps` (Split/Merge algorithm).
/// Assumes `file.events` is already sorted by start time.
pub fn recombine_overlaps(file: &mut AssFile) {
    if file.events.len() < 2 {
        return;
    }

    let mut next_idx: usize = 1;
    while next_idx < file.events.len() {
        if next_idx == 0 {
            next_idx = 1;
            continue;
        }
        let cur_idx = next_idx - 1;
        if file.events[cur_idx].end <= file.events[next_idx].start {
            next_idx += 1;
            continue;
        }

        let prevdlg = file.events.remove(cur_idx);
        let curdlg = file.events.remove(cur_idx);
        // The element that followed `curdlg` is now at `cur_idx`.
        next_idx = cur_idx;

        let insert_line =
            |events: &mut Vec<AssDialogue>, next_i: &mut usize, newdlg: AssDialogue| {
                let rel = events[*next_i..]
                    .iter()
                    .position(|pos| pos.start >= newdlg.start)
                    .unwrap_or(events.len() - *next_i);
                let ins_pos = *next_i + rel;
                events.insert(ins_pos, newdlg);
                if ins_pos <= *next_i {
                    *next_i += 1;
                }
            };

        // A part before the overlap
        if curdlg.start > prevdlg.start {
            let mut newdlg = prevdlg.duplicate();
            newdlg.start = prevdlg.start;
            newdlg.end = curdlg.start;
            newdlg.text = prevdlg.text.clone();
            insert_line(&mut file.events, &mut next_idx, newdlg);
        }

        // Overlapping A+B part
        {
            let mut newdlg = prevdlg.duplicate();
            newdlg.start = curdlg.start;
            newdlg.end = prevdlg.end.min(curdlg.end);
            newdlg.text = format!("{}\\N{}", curdlg.text, prevdlg.text);
            insert_line(&mut file.events, &mut next_idx, newdlg);
        }

        // A part after the overlap
        if prevdlg.end > curdlg.end {
            let mut newdlg = prevdlg.duplicate();
            newdlg.start = curdlg.end;
            newdlg.end = prevdlg.end;
            newdlg.text = prevdlg.text.clone();
            insert_line(&mut file.events, &mut next_idx, newdlg);
        }

        // B part after the overlap
        if curdlg.end > prevdlg.end {
            let mut newdlg = prevdlg.duplicate();
            newdlg.start = prevdlg.end;
            newdlg.end = curdlg.end;
            newdlg.text = curdlg.text.clone();
            insert_line(&mut file.events, &mut next_idx, newdlg);
        }
    }

    file.reindex_rows();
}

/// Merge sequential dialogue lines that touch (`cur.end == next.start`) and have identical text.
pub fn merge_identical(file: &mut AssFile) {
    if file.events.len() < 2 {
        return;
    }
    let mut i = 0usize;
    while i + 1 < file.events.len() {
        if file.events[i].end == file.events[i + 1].start
            && file.events[i].text == file.events[i + 1].text
        {
            let merged_start = file.events[i].start.min(file.events[i + 1].start);
            let merged_end = file.events[i].end.max(file.events[i + 1].end);
            file.events[i + 1].start = merged_start;
            file.events[i + 1].end = merged_end;
            file.events.remove(i);
        } else {
            i += 1;
        }
    }
    file.reindex_rows();
}

/// Registry holding all 12 built-in subtitle formats in exact upstream registration order:
/// ASS, EBU3264, LRC, Encore, MKV, MicroDVD, SRT, SSA, TTXT, TXT, TranStation, TTML.
pub struct FormatRegistry {
    formats: Vec<Box<dyn SubtitleFormat>>,
}

impl Default for FormatRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl FormatRegistry {
    /// Create a new `FormatRegistry` populated with all 12 built-in subtitle formats
    /// in canonical upstream order.
    pub fn new() -> Self {
        let formats: Vec<Box<dyn SubtitleFormat>> = vec![
            Box::new(AssSubtitleFormat::default()),
            Box::new(Ebu3264SubtitleFormat::default()),
            Box::new(LrcSubtitleFormat),
            Box::new(EncoreSubtitleFormat),
            Box::new(MkvSubtitleFormat),
            Box::new(MicroDvdSubtitleFormat),
            Box::new(SrtSubtitleFormat),
            Box::new(SsaSubtitleFormat),
            Box::new(TtxtSubtitleFormat::default()),
            Box::new(TxtSubtitleFormat::default()),
            Box::new(TranStationSubtitleFormat),
            Box::new(TtmlSubtitleFormat),
        ];
        Self { formats }
    }

    /// Return all registered format handlers in registration order.
    pub fn formats(&self) -> &[Box<dyn SubtitleFormat>] {
        &self.formats
    }

    /// Find the first registered format that can read `path`.
    pub fn get_reader(
        &self,
        path: &Path,
        encoding: Option<&str>,
    ) -> Result<&dyn SubtitleFormat> {
        self.formats
            .iter()
            .find(|f| f.can_read_file(path, encoding))
            .map(|f| f.as_ref())
            .ok_or_else(|| {
                Error::UnknownFormat(format!(
                    "Subtitle format for extension not found: {}",
                    path.display()
                ))
            })
    }

    /// Find the first registered format that can write `path`.
    pub fn get_writer(&self, path: &Path) -> Result<&dyn SubtitleFormat> {
        self.formats
            .iter()
            .find(|f| f.can_write_file(path))
            .map(|f| f.as_ref())
            .ok_or_else(|| {
                Error::UnknownFormat(format!(
                    "Subtitle format for extension not found: {}",
                    path.display()
                ))
            })
    }

    /// Look up a format handler by its exact name (case-insensitive).
    pub fn get_by_name(&self, name: &str) -> Option<&dyn SubtitleFormat> {
        self.formats
            .iter()
            .find(|f| f.name().eq_ignore_ascii_case(name))
            .map(|f| f.as_ref())
    }

    /// Build a file-dialog wildcard string matching upstream `SubtitleFormat::GetWildcards(mode)`
    /// (`for_write = false` for load dialog, `true` for save dialog).
    pub fn wildcards_filter(&self, for_write: bool) -> String {
        let mut all = Vec::new();
        let mut per_format = String::new();

        for fmt in &self.formats {
            let exts = if for_write {
                fmt.write_wildcards()
            } else {
                fmt.read_wildcards()
            };
            if exts.is_empty() {
                continue;
            }
            let patterns: Vec<String> = exts.iter().map(|e| format!("*.{e}")).collect();
            all.extend(patterns.iter().cloned());
            per_format.push('|');
            per_format.push_str(fmt.name());
            per_format.push_str(" (");
            per_format.push_str(&patterns.join(","));
            per_format.push_str(")|");
            per_format.push_str(&patterns.join(";"));
        }

        format!(
            "All Supported Formats ({})|{}{}",
            all.join(","),
            all.join(";"),
            per_format
        )
    }
}
