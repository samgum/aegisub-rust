//! Timing Post-Processor tool.
//!
//! Faithful port of `DialogTimingProcessor` in upstream `src/dialog_timing_processor.cpp`.
//! Supports style filtering, selection filtering, Lead-in/Lead-out (with non-colliding
//! safe-time clamping), adjacent continuous snapping with configurable `adjacent_bias`,
//! and keyframe snapping with independent before/after thresholds.

use std::collections::BTreeSet;

use aegisub_ass::{AssDialogue, AssFile};
use aegisub_core::{Framerate, Time, TimeMode};
use serde::{Deserialize, Serialize};

use crate::{Result, ToolError};

/// Configuration for [`run_timing_post_processor`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TimingPostProcessorConfig {
    /// If `Some(set)`, only process dialogue lines whose style is in `set`.
    /// If `None`, process all styles.
    pub styles: Option<BTreeSet<String>>,
    /// Only process lines present in `selection`.
    pub selection_only: bool,

    /// Enable adding lead-in before start times.
    pub enable_lead_in: bool,
    /// Lead-in duration in milliseconds.
    pub lead_in_ms: i32,

    /// Enable adding lead-out after end times.
    pub enable_lead_out: bool,
    /// Lead-out duration in milliseconds.
    pub lead_out_ms: i32,

    /// Enable snapping adjacent lines to be continuous.
    pub enable_adjacent: bool,
    /// Maximum positive gap (in ms) to close.
    pub adjacent_gap_ms: i32,
    /// Maximum overlap (in ms) to resolve.
    pub adjacent_overlap_ms: i32,
    /// Bias in `[0.0, 1.0]`: `0.0` shifts only the second line's start, `1.0` shifts only the
    /// first line's end.
    pub adjacent_bias: f64,

    /// Enable snapping start/end times to nearby video keyframes.
    pub enable_keyframes: bool,
    /// Maximum ms a line may start before a keyframe to snap forward to it.
    pub key_start_before_ms: i32,
    /// Maximum ms a line may start after a keyframe to snap backward to it.
    pub key_start_after_ms: i32,
    /// Maximum ms a line may end before a keyframe to snap forward to it.
    pub key_end_before_ms: i32,
    /// Maximum ms a line may end after a keyframe to snap backward to it.
    pub key_end_after_ms: i32,
}

impl Default for TimingPostProcessorConfig {
    fn default() -> Self {
        Self {
            styles: None,
            selection_only: false,
            enable_lead_in: false,
            lead_in_ms: 50,
            enable_lead_out: false,
            lead_out_ms: 100,
            enable_adjacent: false,
            adjacent_gap_ms: 300,
            adjacent_overlap_ms: 50,
            adjacent_bias: 0.8,
            enable_keyframes: false,
            key_start_before_ms: 150,
            key_start_after_ms: 250,
            key_end_before_ms: 150,
            key_end_after_ms: 250,
        }
    }
}

/// Summary report returned by [`run_timing_post_processor`].
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimingPostProcessorReport {
    pub processed_lines: usize,
    pub changed_lines: usize,
}

fn get_closest_kf(kf: &[i32], frame: i32) -> i32 {
    let pos = kf.partition_point(|&k| k <= frame);
    if pos == kf.len() {
        return *kf.last().unwrap_or(&0);
    }
    if pos == 0 || kf[pos] - frame < frame - kf[pos - 1] {
        kf[pos]
    } else {
        kf[pos - 1]
    }
}

fn collides(a: &AssDialogue, b: &AssDialogue) -> bool {
    a.collides_with(b)
}

/// Execute the Timing Post-Processor on `file`.
///
/// Mirrors upstream `DialogTimingProcessor::Process`:
/// 1. Validates that no targeted line has negative duration (`start > end`).
/// 2. Sorts targeted non-comment lines stably by start time.
/// 3. Applies Lead-in and Lead-out without creating new collisions with non-colliding neighbors.
/// 4. Snaps adjacent lines within `adjacent_gap_ms` / `adjacent_overlap_ms` using `adjacent_bias`.
/// 5. Snaps start and end times to nearest video keyframes within configured thresholds.
pub fn run_timing_post_processor(
    file: &mut AssFile,
    selection: Option<&BTreeSet<usize>>,
    keyframes: &[i32],
    fps: Option<&Framerate>,
    frame_count: Option<i32>,
    config: &TimingPostProcessorConfig,
) -> Result<TimingPostProcessorReport> {
    let mut sorted: Vec<usize> = file
        .events
        .iter()
        .enumerate()
        .filter(|(idx, line)| {
            if line.comment {
                return false;
            }
            if config.selection_only && !selection.is_some_and(|sel| sel.contains(idx)) {
                return false;
            }
            if let Some(ref styles) = config.styles {
                if !styles.contains(&line.style) {
                    return false;
                }
            }
            true
        })
        .map(|(idx, _)| idx)
        .collect();

    if sorted.is_empty() {
        return Ok(TimingPostProcessorReport::default());
    }

    // Check for negative durations (matches upstream abort behavior)
    for &idx in &sorted {
        if file.events[idx].start > file.events[idx].end {
            return Err(ToolError::InvalidTiming(format!(
                "Line {} has negative duration ({} > {})",
                idx + 1,
                file.events[idx].start.ms(),
                file.events[idx].end.ms()
            )));
        }
    }

    // Record original timings to count changed lines accurately
    let orig_times: Vec<(i32, i32)> = sorted
        .iter()
        .map(|&idx| (file.events[idx].start.ms(), file.events[idx].end.ms()))
        .collect();

    sorted.sort_by_key(|&idx| file.events[idx].start.ms());

    // Step 1: Lead-in (clamped against end times of all earlier non-colliding lines)
    if config.enable_lead_in && config.lead_in_ms > 0 {
        for i in 0..sorted.len() {
            let cur_idx = sorted[i];
            let mut target_start = file.events[cur_idx].start.ms() - config.lead_in_ms;
            for &prev_idx in sorted[..i].iter().rev() {
                if !collides(&file.events[cur_idx], &file.events[prev_idx]) {
                    target_start = target_start.max(file.events[prev_idx].end.ms());
                }
            }
            file.events[cur_idx].start = Time::new(target_start);
        }
    }

    // Step 2: Lead-out (clamped against start times of all later non-colliding lines)
    if config.enable_lead_out && config.lead_out_ms > 0 {
        for i in 0..sorted.len() {
            let cur_idx = sorted[i];
            let mut target_end = file.events[cur_idx].end.ms() + config.lead_out_ms;
            for &next_idx in &sorted[i + 1..] {
                if !collides(&file.events[cur_idx], &file.events[next_idx]) {
                    target_end = target_end.min(file.events[next_idx].start.ms());
                }
            }
            file.events[cur_idx].end = Time::new(target_end);
        }
    }

    // Step 3: Make adjacent subtitles continuous
    if config.enable_adjacent {
        let bias = config.adjacent_bias.clamp(0.0, 1.0);
        let max_gap = config.adjacent_gap_ms.max(0);
        let max_overlap = config.adjacent_overlap_ms.max(0);

        for i in 1..sorted.len() {
            let prev_idx = sorted[i - 1];
            let cur_idx = sorted[i];
            let prev_end = file.events[prev_idx].end.ms();
            let cur_start = file.events[cur_idx].start.ms();
            let dist = cur_start - prev_end;

            if (dist < 0 && -dist <= max_overlap) || (dist > 0 && dist <= max_gap) {
                let set_pos = prev_end + (dist as f64 * bias) as i32;
                let snapped = Time::new(set_pos);
                file.events[cur_idx].start = snapped;
                file.events[prev_idx].end = snapped;
            }
        }
    }

    // Step 4: Keyframe snapping
    if config.enable_keyframes {
        if let Some(vfr) = fps.filter(|f| f.is_loaded()) {
            let mut kf = keyframes.to_vec();
            if let Some(fc) = frame_count {
                if fc > 0 {
                    kf.push(fc - 1);
                }
            }
            kf.sort_unstable();
            kf.dedup();

            if !kf.is_empty() {
                for &idx in &sorted {
                    let cur_start = file.events[idx].start.ms();
                    let cur_end = file.events[idx].end.ms();
                    let start_f = vfr.frame_at_time(cur_start, TimeMode::Start);
                    let end_f = vfr.frame_at_time(cur_end, TimeMode::End);

                    let closest_start = get_closest_kf(&kf, start_f);
                    let start_time = vfr.time_at_frame(closest_start, TimeMode::Start);
                    if (closest_start > start_f
                        && start_time - cur_start <= config.key_start_before_ms)
                        || (closest_start < start_f
                            && cur_start - start_time <= config.key_start_after_ms)
                    {
                        file.events[idx].start = Time::new(start_time);
                    }

                    let closest_end = get_closest_kf(&kf, end_f) - 1;
                    let end_time = vfr.time_at_frame(closest_end, TimeMode::End);
                    if (closest_end > end_f && end_time - cur_end <= config.key_end_before_ms)
                        || (closest_end < end_f && cur_end - end_time <= config.key_end_after_ms)
                    {
                        file.events[idx].end = Time::new(end_time);
                    }
                }
            }
        }
    }

    // Recompute changed count against original order
    let mut changed_lines = 0usize;
    let orig_indices: Vec<usize> = file
        .events
        .iter()
        .enumerate()
        .filter(|(idx, line)| {
            if line.comment {
                return false;
            }
            if config.selection_only && !selection.is_some_and(|sel| sel.contains(idx)) {
                return false;
            }
            if let Some(ref styles) = config.styles {
                if !styles.contains(&line.style) {
                    return false;
                }
            }
            true
        })
        .map(|(idx, _)| idx)
        .collect();

    for (&idx, &(orig_s, orig_e)) in orig_indices.iter().zip(&orig_times) {
        if file.events[idx].start.ms() != orig_s || file.events[idx].end.ms() != orig_e {
            changed_lines += 1;
        }
    }

    Ok(TimingPostProcessorReport {
        processed_lines: sorted.len(),
        changed_lines,
    })
}
