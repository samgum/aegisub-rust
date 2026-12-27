//! Plain-Text (`.txt`) untimed subtitle reader & writer.
//!
//! Faithful port of `src/subtitle_format_txt.h` and `src/subtitle_format_txt.cpp`.

use std::path::Path;

use aegisub_ass::{AssDialogue, AssFile};
use aegisub_core::time::Time;
use aegisub_core::vfr::Framerate;
use serde::{Deserialize, Serialize};

use crate::common::{has_extension, SubtitleFormat};
use crate::{Error, Result};

/// Configuration options for plain-text subtitle import.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TxtImportOptions {
    /// Separator string between actor name and dialogue text (default: `":"`).
    pub actor_separator: String,
    /// Prefix marking a comment line (default: `"#"`).
    pub comment_starter: String,
    /// Whether to keep blank lines as empty comment events (default: `false`).
    pub include_blank: bool,
}

impl Default for TxtImportOptions {
    fn default() -> Self {
        Self {
            actor_separator: ":".to_string(),
            comment_starter: "#".to_string(),
            include_blank: false,
        }
    }
}

/// Plain-Text (`.txt`) subtitle format handler.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct TxtSubtitleFormat {
    pub import_options: TxtImportOptions,
}

impl SubtitleFormat for TxtSubtitleFormat {
    fn name(&self) -> &'static str {
        "Plain-Text"
    }

    fn read_wildcards(&self) -> &'static [&'static str] {
        &["txt"]
    }

    fn write_wildcards(&self) -> &'static [&'static str] {
        &["txt"]
    }

    fn can_write_file(&self, path: &Path) -> bool {
        has_extension(path, "txt")
            && !has_extension(path, "encore.txt")
            && !has_extension(path, "transtation.txt")
    }

    fn read_str(&self, target: &mut AssFile, content: &str, _fps: &Framerate) -> Result<()> {
        target.load_default(false);

        let content = content.strip_prefix('\u{FEFF}').unwrap_or(content);
        let separator = &self.import_options.actor_separator;
        let comment_starter = &self.import_options.comment_starter;
        let mut actor = String::new();

        for raw_line in content.lines() {
            let mut value = raw_line.trim_end_matches('\r').to_string();
            if value.is_empty() && !self.import_options.include_blank {
                continue;
            }

            if value.starts_with("# timecode") {
                return Err(Error::Parse(
                    "File is a timecode file, cannot load as subtitles.".into(),
                ));
            }

            let mut is_comment = false;
            if !comment_starter.is_empty() && value.starts_with(comment_starter.as_str()) {
                is_comment = true;
                value = value[comment_starter.len()..].to_string();
            }

            if !is_comment && !separator.is_empty() && !value.is_empty() {
                let first = value.as_bytes()[0];
                if first != b' ' && first != b'\t' {
                    if let Some(pos) = value.find(separator.as_str()) {
                        actor = value[..pos].trim().to_string();
                        value = value[pos + separator.len()..].to_string();
                    }
                }
            }

            let trimmed = value.trim_start().to_string();
            if trimmed.is_empty() {
                is_comment = true;
            }

            let mut line = AssDialogue::new();
            line.actor = if is_comment {
                String::new()
            } else {
                actor.clone()
            };
            line.comment = is_comment;
            line.text = trimmed;
            line.start = Time::new(0);
            line.end = Time::new(0);
            target.events.push(line);
        }

        target.reindex_rows();
        Ok(())
    }

    fn write_string(&self, src: &AssFile, _fps: &Framerate) -> Result<String> {
        let mut num_actor_names = 0usize;
        let mut num_dialogue_lines = 0usize;

        for dia in &src.events {
            if !dia.comment {
                num_dialogue_lines += 1;
                if !dia.actor.is_empty() {
                    num_actor_names += 1;
                }
            }
        }

        let write_actors = num_actor_names > num_dialogue_lines / 2;

        let mut out = format!("# Exported by Aegisub {}\n", env!("CARGO_PKG_VERSION"));
        for dia in &src.events {
            let out_text = dia.get_stripped_text();
            if out_text.is_empty() {
                continue;
            }
            if dia.comment {
                out.push_str("# ");
            }
            if write_actors {
                out.push_str(&dia.actor);
                out.push_str(": ");
            }
            out.push_str(&out_text);
            out.push('\n');
        }

        Ok(out)
    }
}
