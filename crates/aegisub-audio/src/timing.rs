//! Audio playback controller, markers, and dialogue & karaoke timing controllers.
//!
//! Faithful port of `src/time_range.h`, `src/audio_marker.h`, `src/audio_controller.cpp`,
//! `src/audio_timing_dialogue.cpp`, and `src/audio_timing_karaoke.cpp`.

use std::collections::BTreeSet;
use std::sync::Arc;

use aegisub_core::{Color, Karaoke, KaraokeSyllable};
use serde::{Deserialize, Serialize};

use crate::colorscheme::{AudioRenderingStyle, AudioStyleRangeMerger};
use crate::player::AudioPlayer;
use crate::provider::AudioProvider;
use crate::safety::{clamp_playback_speed, clean_volume};

/// Immutable half-open millisecond time range `[begin, end)`.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TimeRange {
    begin: i32,
    end: i32,
}

impl TimeRange {
    /// Construct a `TimeRange`, clamping `end >= begin`.
    #[inline]
    pub fn new(begin: i32, end: i32) -> Self {
        Self {
            begin,
            end: end.max(begin),
        }
    }

    /// Inclusive start time in milliseconds.
    #[inline]
    pub const fn begin(self) -> i32 {
        self.begin
    }

    /// Exclusive end time in milliseconds.
    #[inline]
    pub const fn end(self) -> i32 {
        self.end
    }

    /// Length in milliseconds (`end - begin`).
    #[inline]
    pub const fn length(self) -> i32 {
        self.end - self.begin
    }

    /// Whether `ms` lies in `[begin, end)`.
    #[inline]
    pub const fn contains(self, ms: i32) -> bool {
        ms >= self.begin && ms < self.end
    }

    /// Whether `self` and `other` overlap.
    #[inline]
    pub const fn overlaps(self, other: TimeRange) -> bool {
        other.contains(self.begin) || self.contains(other.begin)
    }
}

/// Triangular foot indicator style drawn at top/bottom of audio markers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MarkerFeet {
    None = 0,
    Left = 1,
    Right = 2,
    Both = 3,
}

/// Semantic kind of an [`AudioMarker`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MarkerKind {
    LineStart,
    LineEnd,
    InactiveLine,
    Syllable,
    Keyframe,
    VideoPosition,
    Seconds,
}

/// A vertical marker or shaded range rendered on the audio display.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioMarker {
    /// Marker position in milliseconds.
    pub position: i32,
    /// Width in milliseconds (`0` for a 1-line marker, `> 0` for a shaded frame range).
    pub width: i32,
    /// Foot direction style.
    pub feet: MarkerFeet,
    /// Semantic kind.
    pub kind: MarkerKind,
    /// Display color.
    pub color: Color,
    /// Priority style for sorting/Z-order.
    pub style: AudioRenderingStyle,
}

/// A text label displayed over a millisecond range (e.g. karaoke syllable text).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioLabel {
    pub text: String,
    pub range: TimeRange,
}

/// Active audio playback mode matching `AudioController::PlaybackMode`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PlaybackMode {
    NotPlaying,
    Range,
    PrimaryRange,
    ToEnd,
}

/// Timing advance mode matching `AudioTimingController::NextMode`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum NextMode {
    /// Advance to next timing unit (syllable in karaoke, line in dialogue).
    TimingUnit = 0,
    /// Advance to next dialogue line without overwriting existing timing.
    Line = 1,
    /// Advance to next dialogue line and reset its timing to default duration.
    LineResetDefault = 2,
}

// ============================================================================
// AudioController
// ============================================================================

/// High-level audio playback controller managing ms<->sample conversions,
/// playback modes, volume, and playback speed.
///
/// Faithful port of `src/audio_controller.cpp`.
pub struct AudioController {
    provider: Option<Arc<dyn AudioProvider>>,
    player: Option<Box<dyn AudioPlayer>>,
    playback_mode: PlaybackMode,
    playback_speed: f64,
    volume: f64,
    primary_range: TimeRange,
}

impl Default for AudioController {
    fn default() -> Self {
        Self::new()
    }
}

impl AudioController {
    /// Construct an idle `AudioController`.
    pub fn new() -> Self {
        Self {
            provider: None,
            player: None,
            playback_mode: PlaybackMode::NotPlaying,
            playback_speed: 1.0,
            volume: 1.0,
            primary_range: TimeRange::new(0, 0),
        }
    }

    /// Attach an audio provider and player.
    pub fn set_audio(
        &mut self,
        provider: Option<Arc<dyn AudioProvider>>,
        mut player: Option<Box<dyn AudioPlayer>>,
    ) {
        self.stop();
        if let Some(ref mut p) = player {
            p.set_volume(self.volume);
            p.set_playback_speed(self.playback_speed);
        }
        self.provider = provider;
        self.player = player;
    }

    /// Access the active audio provider.
    pub fn provider(&self) -> Option<&Arc<dyn AudioProvider>> {
        self.provider.as_ref()
    }

    /// Access the active audio player.
    pub fn player(&self) -> Option<&dyn AudioPlayer> {
        self.player.as_deref()
    }

    /// Mutable access to the active audio player.
    pub fn player_mut(&mut self) -> Option<&mut (dyn AudioPlayer + 'static)> {
        self.player.as_deref_mut()
    }

    /// Convert milliseconds to sample frame index using upstream ceiling math:
    /// `(ms * sample_rate + 999) / 1000`.
    pub fn samples_from_ms(&self, ms: i64) -> i64 {
        let Some(ref p) = self.provider else {
            return 0;
        };
        let sr = p.sample_rate() as i64;
        if sr <= 0 {
            return 0;
        }
        (ms * sr + 999) / 1000
    }

    /// Convert sample frame index to milliseconds using upstream floor math:
    /// `samples * 1000 / sample_rate`.
    pub fn ms_from_samples(&self, samples: i64) -> i64 {
        let Some(ref p) = self.provider else {
            return 0;
        };
        let sr = p.sample_rate() as i64;
        if sr <= 0 {
            return 0;
        }
        samples * 1000 / sr
    }

    /// Total duration of loaded audio in milliseconds (ceiling).
    pub fn duration_ms(&self) -> i64 {
        let Some(ref p) = self.provider else {
            return 0;
        };
        let sr = p.sample_rate() as i64;
        if sr <= 0 {
            return 0;
        }
        (p.num_sample_frames() * 1000 + sr - 1) / sr
    }

    /// Current playback mode.
    pub fn playback_mode(&self) -> PlaybackMode {
        self.playback_mode
    }

    /// Current primary playback range.
    pub fn primary_range(&self) -> TimeRange {
        self.primary_range
    }

    /// Update the primary playback range (also dynamically updates player end position if playing primary).
    pub fn set_primary_range(&mut self, range: TimeRange) {
        self.primary_range = range;
        if self.playback_mode == PlaybackMode::PrimaryRange {
            let end_sample = self.samples_from_ms(range.end() as i64);
            if let Some(ref mut player) = self.player {
                player.set_end_position(end_sample);
            }
        }
    }

    /// Play an explicit millisecond range.
    pub fn play_range(&mut self, range: TimeRange) {
        let start = self.samples_from_ms(range.begin() as i64);
        let count = self.samples_from_ms(range.length() as i64);
        if let Some(ref mut player) = self.player {
            player.play(start, count);
            self.playback_mode = PlaybackMode::Range;
        }
    }

    /// Play the current primary range (follows dynamic edits to primary end).
    pub fn play_primary_range(&mut self) {
        let range = self.primary_range;
        self.play_range(range);
        if self.playback_mode == PlaybackMode::Range {
            self.playback_mode = PlaybackMode::PrimaryRange;
        }
    }

    /// Play from `start_ms` to the end of the primary range.
    pub fn play_to_end_of_primary(&mut self, start_ms: i32) {
        let range = TimeRange::new(start_ms, self.primary_range.end());
        self.play_range(range);
        if self.playback_mode == PlaybackMode::Range {
            self.playback_mode = PlaybackMode::PrimaryRange;
        }
    }

    /// Play from `start_ms` through the end of the loaded audio stream.
    pub fn play_to_end(&mut self, start_ms: i32) {
        let Some(total_frames) = self.provider.as_ref().map(|p| p.num_sample_frames()) else {
            return;
        };
        let start_sample = self.samples_from_ms(start_ms as i64);
        let count = (total_frames - start_sample).max(0);
        if let Some(ref mut player) = self.player {
            player.play(start_sample, count);
            self.playback_mode = PlaybackMode::ToEnd;
        }
    }

    /// Stop playback.
    pub fn stop(&mut self) {
        if let Some(ref mut player) = self.player {
            player.stop();
        }
        self.playback_mode = PlaybackMode::NotPlaying;
    }

    /// Whether playback is active.
    pub fn is_playing(&self) -> bool {
        self.player.is_some() && self.playback_mode != PlaybackMode::NotPlaying
    }

    /// Current playback cursor in milliseconds (`0` if not playing).
    pub fn playback_position_ms(&self) -> i64 {
        if !self.is_playing() {
            return 0;
        }
        let pos = self
            .player
            .as_ref()
            .map(|p| p.get_current_position())
            .unwrap_or(0);
        self.ms_from_samples(pos)
    }

    /// Poll playback status (call on ~20ms UI timer). Returns `Some(pos_ms)` while playing,
    /// or `None` once playback stops cleanly.
    pub fn poll_playback(&mut self) -> Option<i64> {
        let (playing, pos, end) = match self.player.as_ref() {
            Some(p) => (p.is_playing(), p.get_current_position(), p.get_end_position()),
            None => return None,
        };
        if !playing || (self.playback_mode != PlaybackMode::ToEnd && pos >= end + 200) {
            self.stop();
            None
        } else {
            Some(self.ms_from_samples(pos))
        }
    }

    /// Set playback volume (`[0.0, 8.0]`).
    pub fn set_volume(&mut self, volume: f64) {
        self.volume = clean_volume(volume);
        if let Some(ref mut player) = self.player {
            player.set_volume(self.volume);
        }
    }

    /// Current playback volume multiplier.
    pub fn volume(&self) -> f64 {
        self.volume
    }

    /// Set playback speed multiplier (`[0.25, 4.0]`).
    pub fn set_playback_speed(&mut self, speed: f64) {
        self.playback_speed = clamp_playback_speed(speed);
        if let Some(ref mut player) = self.player {
            player.set_playback_speed(self.playback_speed);
        }
    }

    /// Current playback speed multiplier.
    pub fn playback_speed(&self) -> f64 {
        self.playback_speed
    }
}

// ============================================================================
// DialogueTimingController
// ============================================================================

/// Lightweight representation of a dialogue line tracked by [`DialogueTimingController`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DialogueTimingLine {
    pub id: usize,
    pub start_ms: i32,
    pub end_ms: i32,
    pub is_comment: bool,
}

/// Stable handle identifying a draggable marker endpoint even if left/right swap mid-drag.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct MarkerHandle {
    pub line_id: usize,
    /// Physical endpoint slot (`0` or `1`) inside the tracked `TimeableLine`.
    pub slot: u8,
}

#[derive(Debug, Clone)]
struct TimeableLine {
    id: usize,
    style: AudioRenderingStyle,
    /// Two physical endpoint positions `[slot 0, slot 1]`.
    positions: [i32; 2],
    /// Which slot (`0` or `1`) is currently the left (start) marker.
    left_slot: usize,
}

impl TimeableLine {
    fn new(id: usize, start_ms: i32, end_ms: i32, style: AudioRenderingStyle) -> Self {
        let mut line = Self {
            id,
            style,
            positions: [start_ms, end_ms],
            left_slot: 0,
        };
        line.check_markers();
        line
    }

    #[inline]
    fn right_slot(&self) -> usize {
        1 - self.left_slot
    }

    #[inline]
    fn left_pos(&self) -> i32 {
        self.positions[self.left_slot]
    }

    #[inline]
    fn right_pos(&self) -> i32 {
        self.positions[self.right_slot()]
    }

    #[inline]
    fn left_handle(&self) -> MarkerHandle {
        MarkerHandle {
            line_id: self.id,
            slot: self.left_slot as u8,
        }
    }

    #[inline]
    fn right_handle(&self) -> MarkerHandle {
        MarkerHandle {
            line_id: self.id,
            slot: self.right_slot() as u8,
        }
    }

    #[inline]
    fn range(&self) -> TimeRange {
        TimeRange::new(self.left_pos(), self.right_pos())
    }

    #[inline]
    fn contains_marker(&self, range: TimeRange) -> bool {
        range.contains(self.positions[0]) || range.contains(self.positions[1])
    }

    fn set_slot_position(&mut self, slot: usize, pos: i32) {
        self.positions[slot] = pos;
        self.check_markers();
    }

    fn check_markers(&mut self) {
        if self.positions[self.right_slot()] < self.positions[self.left_slot] {
            self.left_slot = 1 - self.left_slot;
        }
    }
}

/// Standard dialogue audio timing controller supporting active/selected/inactive markers,
/// Alt rigid shift, Ctrl same-timestamp multi-drag, snapping to keyframes / video frame /
/// adjacent lines, Lead-in/Lead-out, and `modify_start` / `modify_length`.
///
/// Faithful port of `src/audio_timing_dialogue.cpp`.
pub struct DialogueTimingController {
    active_line: Option<TimeableLine>,
    selected_lines: Vec<TimeableLine>,
    inactive_lines: Vec<TimeableLine>,
    keyframes_ms: Vec<i32>,
    video_frame_snap_ms: Option<(i32, i32)>,
    lead_in_ms: i32,
    lead_out_ms: i32,
    drag_timing: bool,
    draw_seconds: bool,
    draw_keyframes: bool,
    clicked_ms: Option<i32>,
    modified_ids: BTreeSet<usize>,
    color_start: Color,
    color_end: Color,
    color_inactive: Color,
    color_keyframe: Color,
    color_video_pos: Color,
    color_seconds: Color,
}

impl Default for DialogueTimingController {
    fn default() -> Self {
        Self::new()
    }
}

impl DialogueTimingController {
    /// Construct a dialogue timing controller with Aegisub default settings
    /// (`lead_in = 100ms`, `lead_out = 350ms`, `drag_timing = true`).
    pub fn new() -> Self {
        Self {
            active_line: None,
            selected_lines: Vec::new(),
            inactive_lines: Vec::new(),
            keyframes_ms: Vec::new(),
            video_frame_snap_ms: None,
            lead_in_ms: 100,
            lead_out_ms: 350,
            drag_timing: true,
            draw_seconds: true,
            draw_keyframes: true,
            clicked_ms: None,
            modified_ids: BTreeSet::new(),
            color_start: Color::rgb(216, 0, 0),
            color_end: Color::rgb(0, 0, 216),
            color_inactive: Color::rgb(190, 190, 190),
            color_keyframe: Color::rgb(255, 0, 255),
            color_video_pos: Color::rgb(255, 255, 255),
            color_seconds: Color::rgb(0, 100, 255),
        }
    }

    /// Configure Lead-in and Lead-out durations in milliseconds.
    pub fn set_lead_times(&mut self, lead_in_ms: i32, lead_out_ms: i32) {
        self.lead_in_ms = lead_in_ms;
        self.lead_out_ms = lead_out_ms;
    }

    /// Enable or disable drag-timing mode (clicking empty space drags the right boundary).
    pub fn set_drag_timing(&mut self, enabled: bool) {
        self.drag_timing = enabled;
    }

    /// Set sorted video keyframe timestamps in milliseconds (used for display and snapping).
    pub fn set_keyframes_ms(&mut self, mut keyframes: Vec<i32>) {
        keyframes.sort_unstable();
        keyframes.dedup();
        self.keyframes_ms = keyframes;
    }

    /// Set the current video frame's `[start_ms, end_ms]` range for snapping & display.
    pub fn set_video_frame_ms(&mut self, frame_range: Option<(i32, i32)>) {
        self.video_frame_snap_ms = frame_range;
    }

    /// Load active, selected, and inactive dialogue lines into the controller.
    pub fn set_lines(
        &mut self,
        active: Option<DialogueTimingLine>,
        selected: &[DialogueTimingLine],
        inactive: &[DialogueTimingLine],
    ) {
        self.modified_ids.clear();
        self.clicked_ms = None;

        self.active_line = active
            .map(|l| TimeableLine::new(l.id, l.start_ms, l.end_ms, AudioRenderingStyle::Primary));

        let active_id = active.map(|l| l.id);
        let mut selected_ids = BTreeSet::new();
        if let Some(id) = active_id {
            selected_ids.insert(id);
        }

        self.selected_lines = selected
            .iter()
            .filter(|l| active_id != Some(l.id))
            .map(|l| {
                selected_ids.insert(l.id);
                TimeableLine::new(l.id, l.start_ms, l.end_ms, AudioRenderingStyle::Selected)
            })
            .collect();

        self.inactive_lines = inactive
            .iter()
            .filter(|l| !selected_ids.contains(&l.id))
            .map(|l| TimeableLine::new(l.id, l.start_ms, l.end_ms, AudioRenderingStyle::Inactive))
            .collect();
    }

    /// Current primary playback range (active line).
    pub fn primary_playback_range(&self) -> TimeRange {
        self.active_line
            .as_ref()
            .map(|l| l.range())
            .unwrap_or_else(|| TimeRange::new(0, 0))
    }

    /// Active line's current `[start_ms, end_ms]` range.
    pub fn active_line_range(&self) -> TimeRange {
        self.primary_playback_range()
    }

    /// Look up the current `(start_ms, end_ms)` of any tracked line by `id`.
    pub fn line_times(&self, line_id: usize) -> Option<(i32, i32)> {
        self.find_line(line_id)
            .map(|l| (l.left_pos(), l.right_pos()))
    }

    /// Return all modified `(line_id, start_ms, end_ms)` tuples and clear the dirty set.
    pub fn commit_changes(&mut self) -> Vec<(usize, i32, i32)> {
        let ids: Vec<usize> = self.modified_ids.iter().copied().collect();
        self.modified_ids.clear();
        ids.into_iter()
            .filter_map(|id| self.line_times(id).map(|(s, e)| (id, s, e)))
            .collect()
    }

    /// Whether there are uncommitted timing modifications.
    pub fn has_pending_changes(&self) -> bool {
        !self.modified_ids.is_empty()
    }

    /// Populate rendering styles into `merger` for active, selected, and inactive lines.
    pub fn get_rendering_styles(&self, merger: &mut AudioStyleRangeMerger) {
        if let Some(ref active) = self.active_line {
            merger.add_range(active.left_pos(), active.right_pos(), active.style);
        }
        for line in &self.selected_lines {
            merger.add_range(line.left_pos(), line.right_pos(), line.style);
        }
        for line in &self.inactive_lines {
            merger.add_range(line.left_pos(), line.right_pos(), line.style);
        }
    }

    /// Collect all visible markers in `range`, in upstream Z-order
    /// (seconds -> line markers sorted by position & priority -> video position -> keyframes).
    pub fn get_markers(&self, range: TimeRange) -> Vec<AudioMarker> {
        let mut out = Vec::new();

        // 1. Seconds lines
        if self.draw_seconds {
            let first_sec = ((range.begin().max(0) + 999) / 1000) * 1000;
            let mut ms = first_sec;
            while ms < range.end() {
                out.push(AudioMarker {
                    position: ms,
                    width: 0,
                    feet: MarkerFeet::None,
                    kind: MarkerKind::Seconds,
                    color: self.color_seconds,
                    style: AudioRenderingStyle::Normal,
                });
                ms += 1000;
            }
        }

        // 2. Line markers (sorted by position, then style so active draws on top of inactive)
        let mut line_markers = Vec::new();
        for line in self
            .inactive_lines
            .iter()
            .chain(self.selected_lines.iter())
            .chain(self.active_line.iter())
        {
            let lp = line.left_pos();
            let rp = line.right_pos();
            let (l_kind, r_kind, l_color, r_color) = if line.style == AudioRenderingStyle::Primary {
                (
                    MarkerKind::LineStart,
                    MarkerKind::LineEnd,
                    self.color_start,
                    self.color_end,
                )
            } else {
                (
                    MarkerKind::InactiveLine,
                    MarkerKind::InactiveLine,
                    self.color_inactive,
                    self.color_inactive,
                )
            };
            if range.contains(lp) {
                line_markers.push(AudioMarker {
                    position: lp,
                    width: 0,
                    feet: MarkerFeet::Right,
                    kind: l_kind,
                    color: l_color,
                    style: line.style,
                });
            }
            if range.contains(rp) {
                line_markers.push(AudioMarker {
                    position: rp,
                    width: 0,
                    feet: MarkerFeet::Left,
                    kind: r_kind,
                    color: r_color,
                    style: line.style,
                });
            }
        }
        line_markers.sort_by_key(|m| (m.position, m.style));
        out.extend(line_markers);

        // 3. Video position
        if let Some((vf_start, vf_end)) = self.video_frame_snap_ms {
            let vf_range = TimeRange::new(vf_start, vf_end);
            if range.overlaps(vf_range) || range.contains(vf_start) {
                out.push(AudioMarker {
                    position: vf_start,
                    width: (vf_end - vf_start).max(0),
                    feet: MarkerFeet::None,
                    kind: MarkerKind::VideoPosition,
                    color: self.color_video_pos,
                    style: AudioRenderingStyle::Normal,
                });
            }
        }

        // 4. Keyframes
        if self.draw_keyframes {
            let start_idx = self.keyframes_ms.partition_point(|&k| k < range.begin());
            for &kf in &self.keyframes_ms[start_idx..] {
                if kf >= range.end() {
                    break;
                }
                out.push(AudioMarker {
                    position: kf,
                    width: 0,
                    feet: MarkerFeet::None,
                    kind: MarkerKind::Keyframe,
                    color: self.color_keyframe,
                    style: AudioRenderingStyle::Normal,
                });
            }
        }

        out
    }

    /// Hit-test whether `ms` is within `sensitivity` ms of a draggable marker (always true if `alt_down`).
    pub fn is_nearby_marker(&self, ms: i32, sensitivity: i32, alt_down: bool) -> bool {
        if alt_down {
            return self.active_line.is_some();
        }
        let Some(ref active) = self.active_line else {
            return false;
        };
        let s = sensitivity.max(0);
        active.contains_marker(TimeRange::new(ms - s, ms + s + 1))
    }

    /// Handle left mouse click at `ms` milliseconds.
    ///
    /// - `alt_down`: initiates rigid shift of active + selected lines.
    /// - `ctrl_down`: grabs all markers (active, selected, inactive) sharing the clicked boundary's timestamp.
    /// - Clicking far from both boundaries jumps the start marker(s) to `ms` and returns right marker(s)
    ///   when `drag_timing` is enabled.
    pub fn on_left_click(
        &mut self,
        ms: i32,
        ctrl_down: bool,
        alt_down: bool,
        sensitivity: i32,
        snap_range: i32,
    ) -> Vec<MarkerHandle> {
        self.clicked_ms = None;
        let Some((active_left_handle, active_right_handle, left_pos, right_pos)) =
            self.active_line.as_ref().map(|a| {
                (
                    a.left_handle(),
                    a.right_handle(),
                    a.left_pos(),
                    a.right_pos(),
                )
            })
        else {
            return Vec::new();
        };

        if alt_down {
            self.clicked_ms = Some(ms);
            let mut ret = vec![active_left_handle, active_right_handle];
            for line in &self.selected_lines {
                ret.push(line.left_handle());
                ret.push(line.right_handle());
            }
            return ret;
        }

        let dist_l = (left_pos - ms).abs();
        let dist_r = (right_pos - ms).abs();

        if dist_l > sensitivity && dist_r > sensitivity {
            let jump = self.left_markers();
            let ret = if self.drag_timing {
                self.right_markers()
            } else {
                jump.clone()
            };
            self.set_markers(&jump, ms, snap_range);
            return ret;
        }

        let clicked_left = dist_l <= dist_r;
        let clicked_handle = if clicked_left {
            active_left_handle
        } else {
            active_right_handle
        };
        let clicked_pos = if clicked_left { left_pos } else { right_pos };

        let ret = if ctrl_down {
            let mut multi = Vec::new();
            for line in self
                .inactive_lines
                .iter()
                .chain(self.selected_lines.iter())
                .chain(self.active_line.iter())
            {
                if line.positions[0] == clicked_pos {
                    multi.push(MarkerHandle {
                        line_id: line.id,
                        slot: 0,
                    });
                }
                if line.positions[1] == clicked_pos {
                    multi.push(MarkerHandle {
                        line_id: line.id,
                        slot: 1,
                    });
                }
            }
            multi
        } else {
            vec![clicked_handle]
        };

        if clicked_left {
            self.set_markers(&ret, ms, snap_range);
        }

        ret
    }

    /// Handle right mouse click at `ms` milliseconds: moves right boundary(s) to `ms` with snapping.
    pub fn on_right_click(&mut self, ms: i32, snap_range: i32) -> Vec<MarkerHandle> {
        self.clicked_ms = None;
        let ret = self.right_markers();
        self.set_markers(&ret, ms, snap_range);
        ret
    }

    /// Drag previously returned `handles` to `new_position` ms with optional `snap_range` ms.
    pub fn on_marker_drag(
        &mut self,
        handles: &[MarkerHandle],
        new_position: i32,
        snap_range: i32,
    ) {
        self.set_markers(handles, new_position, snap_range);
    }

    /// Extend active line's start earlier by `lead_in_ms`.
    pub fn add_lead_in(&mut self) {
        if let Some((handle, target)) = self
            .active_line
            .as_ref()
            .map(|a| (a.left_handle(), (a.left_pos() - self.lead_in_ms).max(0)))
        {
            self.clicked_ms = None;
            self.set_markers(&[handle], target, 0);
        }
    }

    /// Extend active line's end later by `lead_out_ms`.
    pub fn add_lead_out(&mut self) {
        if let Some((handle, target)) = self
            .active_line
            .as_ref()
            .map(|a| (a.right_handle(), a.right_pos() + self.lead_out_ms))
        {
            self.clicked_ms = None;
            self.set_markers(&[handle], target, 0);
        }
    }

    /// Adjust active line start by `delta_cs` centiseconds (`delta_cs * 10` ms), clamped `<= end`.
    pub fn modify_start(&mut self, delta_cs: i32) {
        if let Some((handle, target)) = self.active_line.as_ref().map(|a| {
            (
                a.left_handle(),
                (a.left_pos() + delta_cs * 10).min(a.right_pos()).max(0),
            )
        }) {
            self.clicked_ms = None;
            self.set_markers(&[handle], target, 0);
        }
    }

    /// Adjust active line length by `delta_cs` centiseconds (`delta_cs * 10` ms), clamped `>= start`.
    pub fn modify_length(&mut self, delta_cs: i32) {
        if let Some((handle, target)) = self.active_line.as_ref().map(|a| {
            (
                a.right_handle(),
                (a.right_pos() + delta_cs * 10).max(a.left_pos()),
            )
        }) {
            self.clicked_ms = None;
            self.set_markers(&[handle], target, 0);
        }
    }

    fn left_markers(&self) -> Vec<MarkerHandle> {
        let mut ret = Vec::with_capacity(self.selected_lines.len() + 1);
        if let Some(ref active) = self.active_line {
            ret.push(active.left_handle());
        }
        for line in &self.selected_lines {
            ret.push(line.left_handle());
        }
        ret
    }

    fn right_markers(&self) -> Vec<MarkerHandle> {
        let mut ret = Vec::with_capacity(self.selected_lines.len() + 1);
        if let Some(ref active) = self.active_line {
            ret.push(active.right_handle());
        }
        for line in &self.selected_lines {
            ret.push(line.right_handle());
        }
        ret
    }

    fn find_line(&self, line_id: usize) -> Option<&TimeableLine> {
        if let Some(ref a) = self.active_line {
            if a.id == line_id {
                return Some(a);
            }
        }
        if let Some(l) = self.selected_lines.iter().find(|l| l.id == line_id) {
            return Some(l);
        }
        self.inactive_lines.iter().find(|l| l.id == line_id)
    }

    fn find_line_mut(&mut self, line_id: usize) -> Option<&mut TimeableLine> {
        if let Some(ref mut a) = self.active_line {
            if a.id == line_id {
                return Some(a);
            }
        }
        if let Some(l) = self.selected_lines.iter_mut().find(|l| l.id == line_id) {
            return Some(l);
        }
        self.inactive_lines.iter_mut().find(|l| l.id == line_id)
    }

    fn handle_pos(&self, h: MarkerHandle) -> Option<i32> {
        self.find_line(h.line_id)
            .map(|l| l.positions[h.slot as usize])
    }

    fn set_markers(&mut self, handles: &[MarkerHandle], ms: i32, snap_range: i32) {
        if handles.is_empty() {
            return;
        }

        let shift = if let Some(prev) = self.clicked_ms {
            self.clicked_ms = Some(ms);
            Some(ms - prev)
        } else {
            None
        };

        for &h in handles {
            if let Some(line) = self.find_line_mut(h.line_id) {
                let new_pos = match shift {
                    Some(delta) => (line.positions[h.slot as usize] + delta).max(0),
                    None => ms.max(0),
                };
                line.set_slot_position(h.slot as usize, new_pos);
                self.modified_ids.insert(h.line_id);
            }
        }

        let snap = self.snap_markers(snap_range, handles);
        if snap != 0 {
            if let Some(ref mut clicked) = self.clicked_ms {
                *clicked += snap;
            }
        }
    }

    fn snap_markers(&mut self, snap_range: i32, handles: &[MarkerHandle]) -> i32 {
        if snap_range <= 0 || handles.is_empty() {
            return 0;
        }

        let active_positions: Vec<i32> = handles
            .iter()
            .filter_map(|&h| self.handle_pos(h))
            .collect();
        if active_positions.is_empty() {
            return 0;
        }

        let min_p = *active_positions.iter().min().unwrap();
        let max_p = *active_positions.iter().max().unwrap();
        let search_range = TimeRange::new(min_p - snap_range, max_p + snap_range + 1);

        let mut candidates: Vec<i32> = Vec::new();
        let moving_entire_selection = self.clicked_ms.is_some();

        let is_dragged = |line_id: usize, slot: u8| -> bool {
            handles
                .iter()
                .any(|h| h.line_id == line_id && h.slot == slot)
        };

        // Inactive line markers
        for line in &self.inactive_lines {
            for slot in 0..2usize {
                let pos = line.positions[slot];
                if search_range.contains(pos)
                    && (moving_entire_selection || !is_dragged(line.id, slot as u8))
                {
                    candidates.push(pos);
                }
            }
        }

        // Selected and active line non-dragged markers
        if !moving_entire_selection {
            for line in self
                .selected_lines
                .iter()
                .chain(self.active_line.iter())
            {
                for slot in 0..2usize {
                    let pos = line.positions[slot];
                    if search_range.contains(pos) && !is_dragged(line.id, slot as u8) {
                        candidates.push(pos);
                    }
                }
            }
        }

        // Keyframes
        let kf_start = self
            .keyframes_ms
            .partition_point(|&k| k < search_range.begin());
        for &kf in &self.keyframes_ms[kf_start..] {
            if kf >= search_range.end() {
                break;
            }
            candidates.push(kf);
        }

        // Video frame boundaries
        if let Some((vf_start, vf_end)) = self.video_frame_snap_ms {
            if search_range.contains(vf_start) {
                candidates.push(vf_start);
            }
            if search_range.contains(vf_end) {
                candidates.push(vf_end);
            }
        }

        if candidates.is_empty() {
            return 0;
        }

        let mut best_dist = i32::MAX;
        for &pos in &active_positions {
            for &target in &candidates {
                let dist = target - pos;
                if dist.abs() < best_dist.abs() {
                    best_dist = dist;
                    if best_dist == 0 {
                        return 0;
                    }
                }
            }
        }

        if best_dist.abs() > snap_range {
            return 0;
        }

        for &h in handles {
            if let Some(line) = self.find_line_mut(h.line_id) {
                let new_pos = (line.positions[h.slot as usize] + best_dist).max(0);
                line.set_slot_position(h.slot as usize, new_pos);
            }
        }
        best_dist
    }
}

// ============================================================================
// KaraokeTimingController
// ============================================================================

/// Karaoke audio timing controller managing immobile line start/end boundaries,
/// draggable centisecond-quantized syllable dividers, split/join operations, and
/// `\k`/`\kf`/`\ko` tags.
///
/// Faithful port of `src/audio_timing_karaoke.cpp`.
pub struct KaraokeTimingController {
    karaoke: Karaoke,
    start_ms: i32,
    end_ms: i32,
    markers: Vec<i32>,
    cur_syl: usize,
    lead_in_ms: i32,
    lead_out_ms: i32,
    keyframes_ms: Vec<i32>,
    pending_changes: bool,
    color_start: Color,
    color_end: Color,
    color_syllable: Color,
    color_keyframe: Color,
}

impl KaraokeTimingController {
    /// Construct a karaoke timing controller from an existing [`Karaoke`] model and line `[start_ms, end_ms]`.
    pub fn new(start_ms: i32, end_ms: i32, karaoke: Karaoke) -> Self {
        let mut ctrl = Self {
            karaoke,
            start_ms,
            end_ms: end_ms.max(start_ms),
            markers: Vec::new(),
            cur_syl: 0,
            lead_in_ms: 100,
            lead_out_ms: 350,
            keyframes_ms: Vec::new(),
            pending_changes: false,
            color_start: Color::rgb(216, 0, 0),
            color_end: Color::rgb(0, 0, 216),
            color_syllable: Color::rgb(255, 255, 0),
            color_keyframe: Color::rgb(255, 0, 255),
        };
        ctrl.rebuild_markers();
        ctrl
    }

    /// Convenience constructor building a [`Karaoke`] model from a plain dialogue line,
    /// optionally auto-splitting on spaces.
    pub fn from_plain_text(
        start_ms: i32,
        end_ms: i32,
        text: impl Into<String>,
        tag_type: &str,
        auto_split: bool,
    ) -> Self {
        let end_clamped = end_ms.max(start_ms);
        let mut karaoke = Karaoke::new();
        karaoke.set_line(
            vec![KaraokeSyllable {
                start_time: start_ms,
                duration: end_clamped - start_ms,
                text: text.into(),
                tag_type: tag_type.to_string(),
                ovr_tags: Default::default(),
            }],
            auto_split,
            Some(end_clamped),
        );
        Self::new(start_ms, end_clamped, karaoke)
    }

    fn rebuild_markers(&mut self) {
        self.markers.clear();
        for syl in self.karaoke.syllables().iter().skip(1) {
            self.markers.push(syl.start_time);
        }
        if self.cur_syl > self.markers.len() {
            self.cur_syl = self.markers.len();
        }
    }

    /// Access underlying [`Karaoke`] model.
    pub fn karaoke(&self) -> &Karaoke {
        &self.karaoke
    }

    /// Current selected syllable index (`0..syllables.len()`).
    pub fn current_syllable(&self) -> usize {
        self.cur_syl
    }

    /// Select a syllable by index.
    pub fn set_current_syllable(&mut self, idx: usize) {
        self.cur_syl = idx.min(self.markers.len());
    }

    /// Configure Lead-in / Lead-out durations in milliseconds.
    pub fn set_lead_times(&mut self, lead_in_ms: i32, lead_out_ms: i32) {
        self.lead_in_ms = lead_in_ms;
        self.lead_out_ms = lead_out_ms;
    }

    /// Set sorted video keyframe timestamps in milliseconds.
    pub fn set_keyframes_ms(&mut self, mut keyframes: Vec<i32>) {
        keyframes.sort_unstable();
        keyframes.dedup();
        self.keyframes_ms = keyframes;
    }

    /// Current karaoke tag type (`"\\k"`, `"\\kf"`, `"\\ko"`, `"\\K"`).
    pub fn tag_type(&self) -> &str {
        self.karaoke.tag_type()
    }

    /// Change karaoke tag type on all syllables (`"\\k"`, `"\\kf"`, `"\\ko"`).
    pub fn set_tag_type(&mut self, new_type: &str) {
        self.karaoke.set_tag_type(new_type);
        self.pending_changes = true;
    }

    /// Render the complete ASS line text with karaoke tags.
    pub fn get_ass_text(&self) -> String {
        self.karaoke.get_text()
    }

    /// Split syllable `syl_idx` at UTF-8 byte offset `byte_pos`.
    pub fn split_syllable(&mut self, syl_idx: usize, byte_pos: usize) {
        self.karaoke.add_split(syl_idx, byte_pos);
        self.rebuild_markers();
        self.pending_changes = true;
    }

    /// Join syllable `syl_idx` with the preceding syllable (`syl_idx == 0` is a no-op).
    pub fn join_syllable(&mut self, syl_idx: usize) {
        if syl_idx == 0 || syl_idx >= self.karaoke.len() {
            return;
        }
        self.karaoke.remove_split(syl_idx);
        self.rebuild_markers();
        self.pending_changes = true;
    }

    /// Active line's overall `[start_ms, end_ms]` range.
    pub fn active_line_range(&self) -> TimeRange {
        TimeRange::new(self.start_ms, self.end_ms)
    }

    /// Primary playback range: the currently selected syllable's range.
    pub fn primary_playback_range(&self) -> TimeRange {
        let begin = if self.cur_syl > 0 {
            self.markers[self.cur_syl - 1]
        } else {
            self.start_ms
        };
        let end = if self.cur_syl < self.markers.len() {
            self.markers[self.cur_syl]
        } else {
            self.end_ms
        };
        TimeRange::new(begin, end)
    }

    /// Populate rendering styles (`Primary` for current syllable, `Selected` for whole line).
    pub fn get_rendering_styles(&self, merger: &mut AudioStyleRangeMerger) {
        let primary = self.primary_playback_range();
        merger.add_range(primary.begin(), primary.end(), AudioRenderingStyle::Primary);
        merger.add_range(self.start_ms, self.end_ms, AudioRenderingStyle::Selected);
    }

    /// Get syllable labels overlapping `range`.
    pub fn get_labels(&self, range: TimeRange) -> Vec<AudioLabel> {
        self.karaoke
            .syllables()
            .iter()
            .filter_map(|syl| {
                let r = TimeRange::new(syl.start_time, syl.start_time + syl.duration);
                if range.overlaps(r) {
                    Some(AudioLabel {
                        text: syl.text.clone(),
                        range: r,
                    })
                } else {
                    None
                }
            })
            .collect()
    }

    /// Get visible markers (syllable dividers, immobile start/end, keyframes) inside `range`.
    pub fn get_markers(&self, range: TimeRange) -> Vec<AudioMarker> {
        let mut out = Vec::new();
        for &pos in &self.markers {
            if range.contains(pos) {
                out.push(AudioMarker {
                    position: pos,
                    width: 0,
                    feet: MarkerFeet::None,
                    kind: MarkerKind::Syllable,
                    color: self.color_syllable,
                    style: AudioRenderingStyle::Primary,
                });
            }
        }
        if range.contains(self.start_ms) {
            out.push(AudioMarker {
                position: self.start_ms,
                width: 0,
                feet: MarkerFeet::Right,
                kind: MarkerKind::LineStart,
                color: self.color_start,
                style: AudioRenderingStyle::Primary,
            });
        }
        if range.contains(self.end_ms) {
            out.push(AudioMarker {
                position: self.end_ms,
                width: 0,
                feet: MarkerFeet::Left,
                kind: MarkerKind::LineEnd,
                color: self.color_end,
                style: AudioRenderingStyle::Primary,
            });
        }
        let kf_start = self.keyframes_ms.partition_point(|&k| k < range.begin());
        for &kf in &self.keyframes_ms[kf_start..] {
            if kf >= range.end() {
                break;
            }
            out.push(AudioMarker {
                position: kf,
                width: 0,
                feet: MarkerFeet::None,
                kind: MarkerKind::Keyframe,
                color: self.color_keyframe,
                style: AudioRenderingStyle::Normal,
            });
        }
        out
    }

    /// Advance to the next syllable (or return `true` if caller should advance to next line).
    pub fn next(&mut self, mode: NextMode) -> bool {
        if mode != NextMode::TimingUnit {
            self.cur_syl = self.markers.len();
        }
        if self.cur_syl < self.markers.len() {
            self.cur_syl += 1;
            false
        } else {
            true
        }
    }

    /// Move to the previous syllable (or return `true` if caller should go to previous line).
    pub fn prev(&mut self) -> bool {
        if self.cur_syl == 0 {
            true
        } else {
            self.cur_syl -= 1;
            false
        }
    }

    /// Extend line start earlier by `lead_in_ms`.
    pub fn add_lead_in(&mut self) {
        self.start_ms = (self.start_ms - self.lead_in_ms).max(0);
        self.karaoke.set_line_times(self.start_ms, self.end_ms);
        self.rebuild_markers();
        self.pending_changes = true;
    }

    /// Extend line end later by `lead_out_ms`.
    pub fn add_lead_out(&mut self) {
        self.end_ms += self.lead_out_ms;
        self.karaoke.set_line_times(self.start_ms, self.end_ms);
        self.rebuild_markers();
        self.pending_changes = true;
    }

    /// Adjust current syllable's start divider by `delta_cs` centiseconds (`delta_cs * 10` ms).
    pub fn modify_start(&mut self, delta_cs: i32) {
        if self.cur_syl == 0 {
            return;
        }
        let idx = self.cur_syl - 1;
        let target = self.markers[idx] + delta_cs * 10;
        self.move_marker(idx, target);
    }

    /// Adjust current syllable's length by `delta_cs` centiseconds (`delta_cs * 10` ms),
    /// optionally shifting all following dividers by the same amount.
    pub fn modify_length(&mut self, delta_cs: i32, shift_following: bool) {
        if self.cur_syl >= self.markers.len() {
            return;
        }
        if delta_cs < 0 {
            let end = if shift_following {
                self.markers.len()
            } else {
                self.cur_syl + 1
            };
            for idx in self.cur_syl..end {
                let target = self.markers[idx] + delta_cs * 10;
                self.move_marker(idx, target);
            }
        } else {
            let start = if shift_following {
                self.markers.len() - 1
            } else {
                self.cur_syl
            };
            for idx in (self.cur_syl..=start).rev() {
                let target = self.markers[idx] + delta_cs * 10;
                self.move_marker(idx, target);
            }
        }
    }

    /// Hit-test whether `ms` is within `sensitivity` ms of any draggable syllable divider.
    pub fn is_nearby_marker(&self, ms: i32, sensitivity: i32) -> bool {
        let range = TimeRange::new(ms - sensitivity.max(0), ms + sensitivity.max(0) + 1);
        self.markers.iter().any(|&m| range.contains(m))
    }

    /// Handle left click at `ms`: returns draggable divider indices (all subsequent dividers if `ctrl_down`),
    /// or selects the clicked syllable if not near any divider.
    pub fn on_left_click(&mut self, ms: i32, ctrl_down: bool, sensitivity: i32) -> Vec<usize> {
        let range = TimeRange::new(ms - sensitivity.max(0), ms + sensitivity.max(0) + 1);
        let syl = self.markers.partition_point(|&m| m < ms);

        if syl < self.markers.len() && range.contains(self.markers[syl]) {
            let end = if ctrl_down {
                self.markers.len()
            } else {
                syl + 1
            };
            return (syl..end).collect();
        }
        if syl > 0 && range.contains(self.markers[syl - 1]) {
            let end = if ctrl_down {
                self.markers.len()
            } else {
                syl
            };
            return (syl - 1..end).collect();
        }

        self.cur_syl = syl;
        Vec::new()
    }

    /// Handle right click at `ms`: selects the syllable at `ms` and returns its playback range.
    pub fn on_right_click(&mut self, ms: i32) -> TimeRange {
        self.cur_syl = self.markers.partition_point(|&m| m < ms);
        self.primary_playback_range()
    }

    /// Drag one or more syllable dividers returned by [`Self::on_left_click`] to `new_position` ms.
    pub fn on_marker_drag(&mut self, marker_indices: &[usize], new_position: i32) {
        let Some(&first_idx) = marker_indices.first() else {
            return;
        };
        if first_idx >= self.markers.len() {
            return;
        }

        let old_pos = self.markers[first_idx];
        if !self.move_marker(first_idx, new_position) {
            return;
        }

        if marker_indices.len() > 1 {
            let delta = self.markers[first_idx] - old_pos;
            if delta > 0 {
                for &idx in marker_indices[1..].iter().rev() {
                    if idx < self.markers.len() {
                        let target = self.markers[idx] + delta;
                        self.move_marker(idx, target);
                    }
                }
            } else if delta < 0 {
                for &idx in &marker_indices[1..] {
                    if idx < self.markers.len() {
                        let target = self.markers[idx] + delta;
                        self.move_marker(idx, target);
                    }
                }
            }
        }
    }

    /// Whether there are uncommitted karaoke edits.
    pub fn has_pending_changes(&self) -> bool {
        self.pending_changes
    }

    /// Commit pending karaoke edits and return `(start_ms, end_ms, ass_text)`.
    pub fn commit(&mut self) -> (i32, i32, String) {
        self.pending_changes = false;
        (self.start_ms, self.end_ms, self.karaoke.get_text())
    }

    fn move_marker(&mut self, idx: usize, new_position: i32) -> bool {
        if idx >= self.markers.len() {
            return false;
        }
        let lo = if idx == 0 {
            self.start_ms
        } else {
            self.markers[idx - 1]
        };
        let hi = if idx + 1 == self.markers.len() {
            self.end_ms
        } else {
            self.markers[idx + 1]
        };
        let clamped = new_position.clamp(lo, hi);
        if clamped == self.markers[idx] {
            return false;
        }
        self.markers[idx] = clamped;
        // Centisecond quantization matching upstream `(new_position + 5) / 10 * 10`
        let quantized = ((clamped + 5) / 10) * 10;
        self.karaoke.set_start_time(idx + 1, quantized);
        self.pending_changes = true;
        true
    }
}
