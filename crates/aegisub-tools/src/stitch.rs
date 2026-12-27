//! Stitch Timings tool with JSON history persistence.
//!
//! Faithful port of `DialogStitchTimings` in upstream `src/dialog_timing_tools.cpp`.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use aegisub_ass::AssFile;
use aegisub_core::{Framerate, Time, TimeMode};
use serde::{Deserialize, Serialize};

use crate::Result;

/// Maximum number of history entries retained in `stitch_timings_history.json`.
pub const MAX_STITCH_HISTORY_ENTRIES: usize = 50;

/// Which boundary to anchor when closing a small gap between consecutive lines.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum StitchAnchor {
    /// Keep the previous line's end time and pull the next line's start earlier.
    #[default]
    PrevEnd,
    /// Keep the next line's start time and extend the previous line's end later.
    NextStart,
}

/// Configuration for [`stitch_timings`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StitchConfig {
    pub anchor: StitchAnchor,
    /// When `true` and a valid [`Framerate`] is loaded, snap across frame boundaries.
    pub use_frames: bool,
    /// Only consider lines present in `selection`.
    pub selection_only: bool,
    /// Maximum gap (in milliseconds) to stitch (`0 < gap <= max_gap_ms`).
    pub max_gap_ms: i32,
}

impl Default for StitchConfig {
    fn default() -> Self {
        Self {
            anchor: StitchAnchor::PrevEnd,
            use_frames: false,
            selection_only: false,
            max_gap_ms: 500,
        }
    }
}

/// Result summary from [`stitch_timings`].
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct StitchReport {
    /// Number of line gaps stitched.
    pub changed: usize,
}

/// Persistent history entry matching upstream `stitch_timings_history.json` schema.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StitchHistoryEntry {
    pub filename: String,
    #[serde(rename = "anchor previous")]
    pub anchor_previous: bool,
    #[serde(rename = "use frames")]
    pub use_frames: bool,
    #[serde(rename = "selection only")]
    pub selection_only: bool,
    #[serde(rename = "max gap ms")]
    pub max_gap_ms: i32,
    #[serde(default)]
    pub changed: usize,
}

impl StitchHistoryEntry {
    /// Construct a history entry from the executed config and result.
    pub fn from_run(filename: impl Into<String>, config: &StitchConfig, changed: usize) -> Self {
        Self {
            filename: filename.into(),
            anchor_previous: config.anchor == StitchAnchor::PrevEnd,
            use_frames: config.use_frames,
            selection_only: config.selection_only,
            max_gap_ms: config.max_gap_ms,
            changed,
        }
    }

    /// Format a human-readable summary matching upstream `get_history_string`.
    pub fn display_summary(&self) -> String {
        let name = if self.filename.is_empty() {
            "unsaved"
        } else {
            self.filename.as_str()
        };
        let anchor = if self.anchor_previous {
            "previous line end"
        } else {
            "next line start"
        };
        let units = if self.use_frames { "frames" } else { "time" };
        let affect = if self.selection_only {
            "selected rows"
        } else {
            "all rows"
        };
        format!(
            "{name}: {anchor}, {units}, {affect}, gap <= {:.3}s",
            self.max_gap_ms as f64 / 1000.0
        )
    }

    /// Convert this history entry back into a [`StitchConfig`].
    pub fn to_config(&self, has_fps: bool, has_selection: bool) -> StitchConfig {
        StitchConfig {
            anchor: if self.anchor_previous {
                StitchAnchor::PrevEnd
            } else {
                StitchAnchor::NextStart
            },
            use_frames: self.use_frames && has_fps,
            selection_only: self.selection_only && has_selection,
            max_gap_ms: self.max_gap_ms.max(0),
        }
    }
}

/// Close small gaps between consecutive non-comment dialogue lines.
///
/// Supports both millisecond-exact stitching and frame-boundary stitching (when `use_frames`
/// is enabled and `fps` is loaded).
pub fn stitch_timings(
    file: &mut AssFile,
    selection: Option<&BTreeSet<usize>>,
    fps: Option<&Framerate>,
    config: &StitchConfig,
) -> StitchReport {
    let max_gap_ms = config.max_gap_ms.max(0);
    let active_fps = if config.use_frames {
        fps.filter(|f| f.is_loaded())
    } else {
        None
    };

    let indices: Vec<usize> = file
        .events
        .iter()
        .enumerate()
        .filter(|(idx, line)| {
            if line.comment {
                return false;
            }
            if config.selection_only {
                selection.is_some_and(|sel| sel.contains(idx))
            } else {
                true
            }
        })
        .map(|(idx, _)| idx)
        .collect();

    let mut changed = 0usize;
    for pair in indices.windows(2) {
        let prev_idx = pair[0];
        let next_idx = pair[1];
        let prev_end_ms = file.events[prev_idx].end.ms();
        let next_start_ms = file.events[next_idx].start.ms();
        let gap = next_start_ms - prev_end_ms;
        if gap <= 0 || gap > max_gap_ms {
            continue;
        }

        if let Some(vfr) = active_fps {
            let prev_end_f = vfr.frame_at_time(prev_end_ms, TimeMode::End);
            let next_start_f = vfr.frame_at_time(next_start_ms, TimeMode::Start);
            if next_start_f <= prev_end_f + 1 {
                continue;
            }
            match config.anchor {
                StitchAnchor::PrevEnd => {
                    let snapped = vfr.time_at_frame(prev_end_f + 1, TimeMode::Start);
                    file.events[next_idx].start = Time::new(snapped);
                }
                StitchAnchor::NextStart => {
                    let snapped = vfr.time_at_frame(next_start_f - 1, TimeMode::End);
                    file.events[prev_idx].end = Time::new(snapped);
                }
            }
        } else {
            match config.anchor {
                StitchAnchor::PrevEnd => {
                    let target = file.events[prev_idx].end;
                    file.events[next_idx].start = target;
                }
                StitchAnchor::NextStart => {
                    let target = file.events[next_idx].start;
                    file.events[prev_idx].end = target;
                }
            }
        }

        changed += 1;
    }

    StitchReport { changed }
}

/// Load stitch history entries from a JSON file. Returns an empty `Vec` if the file does not exist.
pub fn load_stitch_history(path: &Path) -> Result<Vec<StitchHistoryEntry>> {
    match fs::read_to_string(path) {
        Ok(content) => {
            let mut entries: Vec<StitchHistoryEntry> = serde_json::from_str(&content)?;
            if entries.len() > MAX_STITCH_HISTORY_ENTRIES {
                entries.truncate(MAX_STITCH_HISTORY_ENTRIES);
            }
            Ok(entries)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e.into()),
    }
}

/// Save stitch history entries to a JSON file, capping at [`MAX_STITCH_HISTORY_ENTRIES`] (50).
pub fn save_stitch_history(path: &Path, entries: &[StitchHistoryEntry]) -> Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    let capped = if entries.len() > MAX_STITCH_HISTORY_ENTRIES {
        &entries[..MAX_STITCH_HISTORY_ENTRIES]
    } else {
        entries
    };
    let json = serde_json::to_string_pretty(capped)?;
    fs::write(path, json)?;
    Ok(())
}

/// Prepend a new history entry to `path`, cap at 50 entries, save, and return the updated history.
pub fn record_stitch_history(
    path: &Path,
    entry: StitchHistoryEntry,
) -> Result<Vec<StitchHistoryEntry>> {
    let mut history = load_stitch_history(path).unwrap_or_default();
    history.insert(0, entry);
    if history.len() > MAX_STITCH_HISTORY_ENTRIES {
        history.truncate(MAX_STITCH_HISTORY_ENTRIES);
    }
    save_stitch_history(path, &history)?;
    Ok(history)
}
