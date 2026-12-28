//! Main cross-platform `AegisubApp` (`eframe::App`) and headless-testable [`AegisubAppState`].
//!
//! Supports both Desktop 4-quadrant layout (Windows, macOS, Linux) and touch-friendly adaptive
//! tab layout (Android / narrow screens `< 860 px`), CJK system font fallback, bundled 16x16
//! bitmap toolbar icons (`IconCache`), `MenuConfig`-driven 11-menu bar + dynamic Automation &
//! Recent submenus, `ToolbarConfig`-driven main toolbar, 3-pane status bar, drag-and-drop
//! media/subtitle routing, embedded MKV subtitle track selector dialog, real multi-viewport
//! detached video (`egui::ViewportId`), live audio/video synced playback timer, main-thread
//! marshaled embedded `ControlBridgeServer`, non-blocking Tokio async jobs, keyboard shortcuts
//! via `HotkeyMap`, and full `DialogRequest` handling across all standard & SGMY dialogs.

use crate::ui::tr;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use aegisub_ass::AssDialogue;
use aegisub_audio::{save_audio_clip, TimeRange};
use aegisub_collab::{CollabController, CollabUiEvent, TransportEvent};
use aegisub_commands::{
    AppContext, CommandFlags, CommandRegistry, DialogRequest, DisplayMode, MenuConfig, MenuEntry,
    ToolbarConfig,
};
use aegisub_core::{keyframe, Time, TimeMode};
use aegisub_formats::{list_mkv_subtitle_tracks, read_mkv_subtitles, MkvSubtitleTrack};
use aegisub_render::SubtitlesProvider;
use aegisub_tools::{ControlBridgeConfig, ControlBridgeHandler, ControlBridgeServer};
use aegisub_video::VideoFrame;
use egui::{Color32, RichText, Ui, Vec2};

use crate::async_jobs::{AsyncJobResult, CollabTransportDriver};
use crate::bridge::{execute_bridge_command, BridgeUiRequest, GuiBridgeState};
use crate::ui::audio_box::{show_audio_box, AudioBoxState};
use crate::ui::dialogs_sgmy::{show_sgmy_dialogs, SgmyDialogsState};
use crate::ui::dialogs_standard::{show_standard_dialogs, StandardDialogsState};
use crate::ui::edit_box::{show_edit_box, EditBoxState};
use crate::ui::grid::{show_subtitle_grid, GridState};
use crate::ui::icons::IconCache;
use crate::ui::preferences::{show_preferences_window, PreferencesState};
use crate::ui::video_box::{show_video_box, VideoBoxState};
use crate::ui::{native_open_file, native_save_file, strip_mnemonic};

#[path = "document_guard.rs"]
mod document_guard;

/// Touch-friendly bottom/top tabs used on Android and narrow screens (`width < 860.0`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum MobileTab {
    #[default]
    Grid,
    Edit,
    Video,
    Audio,
    Tools,
}

impl MobileTab {
    pub const ALL: [Self; 5] = [
        Self::Grid,
        Self::Edit,
        Self::Video,
        Self::Audio,
        Self::Tools,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Grid => "Grid",
            Self::Edit => "Edit",
            Self::Video => "Video",
            Self::Audio => "Audio",
            Self::Tools => "Tools",
        }
    }
}

/// Action kind for the cross-platform file path modal (used on Android or fallback).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilePathModalKind {
    OpenSubtitles,
    OpenSubtitlesCharset,
    SaveSubtitlesAs,
    OpenVideo,
    OpenAudio,
    SaveAudioClip,
    OpenKeyframes,
    SaveKeyframes,
    OpenTimecodes,
    SaveTimecodes,
    SaveFrameSnapshot { raw: bool, subs_only: bool },
}

/// Cross-platform file path input modal (essential on Android where `rfd` is unavailable).
#[derive(Debug, Clone, Default)]
pub struct FilePathModalState {
    pub open: bool,
    pub kind: Option<FilePathModalKind>,
    pub title: String,
    pub path_buf: String,
    pub charset_buf: String,
}

/// Interactive state for the `"Select Embedded MKV Subtitle Track"` dialog
/// (upstream `PromptLoadVideoSubtitles` equivalent).
#[derive(Debug, Clone, Default)]
pub struct MkvTrackPickerState {
    pub open: bool,
    pub path: Option<PathBuf>,
    pub tracks: Vec<MkvSubtitleTrack>,
    /// `None` keeps the current subtitles untouched; `Some(track_number)` loads that track.
    pub selected_track: Option<u64>,
}

impl MkvTrackPickerState {
    /// Match Project::PromptLoadVideoSubtitles: opening media must never
    /// replace an existing script or select a subtitle track by default.
    pub(crate) fn auto_prompt(&mut self, path: &Path, ctx: &AppContext) -> bool {
        let events = &ctx.subs.file().events;
        if ctx.subs.is_modified()
            || ctx.subs.filename().is_some()
            || events.len() > 1
            || events.first().is_some_and(|line| !line.text.is_empty())
        {
            return false;
        }
        if !self.probe_video_path(path, ctx) {
            return false;
        }
        self.selected_track = None;
        true
    }

    /// Populate and open the picker dialog with discovered Matroska subtitle tracks.
    pub fn open_for_tracks(&mut self, path: PathBuf, tracks: Vec<MkvSubtitleTrack>) {
        self.selected_track = tracks.first().map(|t| t.track_number);
        self.path = Some(path);
        self.tracks = tracks;
        self.open = true;
    }

    /// Inspect `path` for embedded Matroska subtitle tracks when `Video/Open Subtitles` is enabled.
    ///
    /// Returns `true` if tracks were found and the selector dialog was opened.
    pub fn probe_video_path(&mut self, path: &Path, ctx: &AppContext) -> bool {
        ctx.options.get_bool("Video/Open Subtitles").unwrap_or(true)
            && self.pick_explicit_track(path)
    }

    /// Explicit Open Subtitles remains available even if automatic prompting
    /// is disabled. Closing the picker leaves the current document unchanged.
    pub(crate) fn pick_explicit_track(&mut self, path: &Path) -> bool {
        let is_mkv = path.extension().and_then(|e| e.to_str()).is_some_and(|e| {
            e.eq_ignore_ascii_case("mkv")
                || e.eq_ignore_ascii_case("mka")
                || e.eq_ignore_ascii_case("mks")
        });
        if !is_mkv {
            return false;
        }
        match list_mkv_subtitle_tracks(path) {
            Ok(tracks) if !tracks.is_empty() => {
                self.open_for_tracks(path.to_path_buf(), tracks);
                true
            }
            _ => false,
        }
    }

    /// Confirm the user's track selection, loading the chosen track via `read_mkv_subtitles`
    /// or leaving the current subtitles untouched when `selected_track` is `None`.
    pub fn confirm(&mut self, ctx: &mut AppContext) -> bool {
        let mut loaded = false;
        if let (Some(track_num), Some(mkv_path)) = (self.selected_track, self.path.as_ref()) {
            match read_mkv_subtitles(mkv_path, Some(track_num)) {
                Ok(mut file) => {
                    if file.events.is_empty() {
                        file.events.push(AssDialogue::new());
                    }
                    file.reindex_rows();
                    // Embedded MKV subtitles are loaded untitled so Save won't overwrite the .mkv
                    ctx.subs.reset(file, None);
                    let mut sel = BTreeSet::new();
                    sel.insert(0);
                    ctx.selection.set_selection(sel, Some(0));
                    ctx.refresh_original_text();
                    ctx.sync_subtitles_provider();
                    ctx.sync_audio_timing_from_selection();
                    ctx.set_status(format!(
                        "Loaded embedded MKV subtitle track #{track_num} from {}",
                        mkv_path.display()
                    ));
                    loaded = true;
                }
                Err(e) => {
                    ctx.set_status(format!(
                        "Failed to load MKV subtitle track #{track_num}: {e}"
                    ));
                }
            }
        } else {
            ctx.set_status("Kept current subtitles");
        }
        self.open = false;
        loaded
    }
}

/// Aggregate state for every dialog in the application (standard + SGMY + Preferences + File/MKV modals).
#[derive(Default)]
pub struct DialogState {
    pub standard: StandardDialogsState,
    pub sgmy: SgmyDialogsState,
    pub preferences: PreferencesState,
    pub file_modal: FilePathModalState,
    pub mkv_picker: MkvTrackPickerState,
    #[cfg(feature = "desktop")]
    clipboard: Option<arboard::Clipboard>,
}

impl DialogState {
    /// Open or dispatch any [`DialogRequest`] emitted by `aegisub-commands`.
    ///
    /// On desktop, file pickers try `rfd` native dialogs when `use_native_pickers` is `true`
    /// and fall back cleanly to the cross-platform path modal on Android or in headless tests.
    pub fn open_dialog_request(
        &mut self,
        req: DialogRequest,
        ctx: &mut AppContext,
        egui_ctx: Option<&egui::Context>,
        use_native_pickers: bool,
    ) {
        match req {
            DialogRequest::About => self.standard.about_open = true,
            DialogRequest::Preferences => self.preferences.open_from(ctx),
            DialogRequest::Language => {
                self.standard.selected_lang = aegisub_i18n::current_language();
                self.standard.language_open = true;
            }
            DialogRequest::Log => self.standard.log_viewer_open = true,
            DialogRequest::Updates => self.standard.version_check_open = true,
            DialogRequest::OpenSubtitles => {
                if use_native_pickers {
                    if let Some(p) = native_open_file(
                        "Open Subtitles",
                        "Subtitles",
                        &[
                            "ass", "ssa", "srt", "lrc", "ttml", "dfxp", "mkv", "sub", "ttxt", "txt",
                        ],
                    ) {
                        if self.mkv_picker.pick_explicit_track(&p) {
                            return;
                        }
                        if let Err(e) = ctx.load_subtitles(&p, None) {
                            ctx.set_status(format!("Failed to open subtitles: {e}"));
                        }
                        return;
                    }
                    #[cfg(feature = "desktop")]
                    return;
                }
                self.open_file_modal(FilePathModalKind::OpenSubtitles, "Open Subtitles", "");
            }
            DialogRequest::OpenSubtitlesCharset => {
                self.open_file_modal(
                    FilePathModalKind::OpenSubtitlesCharset,
                    "Open Subtitles with Charset",
                    "",
                );
            }
            DialogRequest::SaveSubtitlesAs => {
                if use_native_pickers {
                    if let Some(p) = native_save_file(
                        "Save Subtitles As",
                        "subtitles.ass",
                        "Subtitles",
                        &["ass", "ssa", "srt", "lrc", "ttml", "txt"],
                    ) {
                        if let Err(e) = ctx.save_subtitles(Some(&p)) {
                            ctx.set_status(format!("Failed to save subtitles: {e}"));
                        }
                        return;
                    }
                    #[cfg(feature = "desktop")]
                    return;
                }
                self.open_file_modal(
                    FilePathModalKind::SaveSubtitlesAs,
                    "Save Subtitles As",
                    "subtitles.ass",
                );
            }
            DialogRequest::OpenAutosave => self.standard.open_autosave(ctx),
            DialogRequest::Properties => self.standard.open_properties(ctx),
            DialogRequest::Attachments => self.standard.attachments_open = true,
            DialogRequest::Spellchecker => self.standard.spellchecker_open = true,
            DialogRequest::FindReplace { replace } => {
                self.standard.search_show_replace = replace;
                self.standard.search_replace_open = true;
            }
            DialogRequest::OpenVideo => {
                if use_native_pickers {
                    if let Some(p) = native_open_file(
                        "Open Video",
                        "Video Files",
                        &["mkv", "mp4", "avi", "webm", "mov", "y4m", "ts", "m2ts"],
                    ) {
                        if let Err(e) = ctx.load_video(&p.to_string_lossy()) {
                            ctx.set_status(format!("Failed to open video: {e}"));
                        }
                        self.mkv_picker.auto_prompt(&p, ctx);
                        return;
                    }
                    #[cfg(feature = "desktop")]
                    return;
                }
                self.open_file_modal(FilePathModalKind::OpenVideo, "Open Video File", "");
            }
            DialogRequest::DummyVideo => self.standard.dummy_video_open = true,
            DialogRequest::VideoDetails => self.standard.video_details_open = true,
            DialogRequest::JumpTo => {
                self.standard.jump_frame = ctx.video.frame_n();
                let ms = ctx
                    .video
                    .time_at_frame(ctx.video.frame_n(), TimeMode::Exact);
                self.standard.jump_time_buf = Time::new(ms).ass_formatted(false);
                self.standard.jump_to_open = true;
            }
            DialogRequest::OpenAudio => {
                if use_native_pickers {
                    if let Some(p) = native_open_file(
                        "Open Audio",
                        "Audio / Media",
                        &[
                            "wav", "flac", "mp3", "ogg", "opus", "m4a", "aac", "mkv", "mp4",
                        ],
                    ) {
                        if let Err(e) = ctx.load_audio(&p.to_string_lossy()) {
                            ctx.set_status(format!("Failed to open audio: {e}"));
                        }
                        return;
                    }
                    #[cfg(feature = "desktop")]
                    return;
                }
                self.open_file_modal(FilePathModalKind::OpenAudio, "Open Audio File", "");
            }
            DialogRequest::SaveAudioClip => {
                if use_native_pickers {
                    if let Some(p) =
                        native_save_file("Save Audio Clip", "clip.wav", "WAV Audio", &["wav"])
                    {
                        if let Some(prov) = ctx.audio.provider() {
                            let r = ctx.active_audio_primary_range();
                            match save_audio_clip(prov.as_ref(), &p, r.begin(), r.end()) {
                                Ok(()) => {
                                    ctx.set_status(format!("Saved audio clip: {}", p.display()))
                                }
                                Err(e) => ctx.set_status(format!("Audio clip save error: {e}")),
                            }
                        }
                        return;
                    }
                    #[cfg(feature = "desktop")]
                    return;
                }
                self.open_file_modal(
                    FilePathModalKind::SaveAudioClip,
                    "Save Audio Clip (.wav)",
                    "clip.wav",
                );
            }
            DialogRequest::OpenKeyframes => {
                if use_native_pickers {
                    if let Some(p) = native_open_file(
                        "Open Keyframes",
                        "Keyframes",
                        &["txt", "log", "pass", "stats"],
                    ) {
                        if let Err(e) = ctx.load_keyframes(&p) {
                            ctx.set_status(format!("Keyframes error: {e}"));
                        }
                        return;
                    }
                    #[cfg(feature = "desktop")]
                    return;
                }
                self.open_file_modal(FilePathModalKind::OpenKeyframes, "Open Keyframes", "");
            }
            DialogRequest::SaveKeyframes => {
                if use_native_pickers {
                    if let Some(p) =
                        native_save_file("Save Keyframes", "keyframes.txt", "Keyframes", &["txt"])
                    {
                        if let Err(e) = keyframe::save_keyframes(&p, &ctx.keyframes) {
                            ctx.set_status(format!("Save keyframes error: {e}"));
                        } else {
                            ctx.set_status(format!("Saved keyframes: {}", p.display()));
                        }
                        return;
                    }
                    #[cfg(feature = "desktop")]
                    return;
                }
                self.open_file_modal(
                    FilePathModalKind::SaveKeyframes,
                    "Save Keyframes",
                    "keyframes.txt",
                );
            }
            DialogRequest::OpenTimecodes => {
                if use_native_pickers {
                    if let Some(p) = native_open_file("Open Timecodes", "Timecodes", &["txt"]) {
                        if let Err(e) = ctx.load_timecodes(&p) {
                            ctx.set_status(format!("Timecodes error: {e}"));
                        }
                        return;
                    }
                    #[cfg(feature = "desktop")]
                    return;
                }
                self.open_file_modal(FilePathModalKind::OpenTimecodes, "Open Timecodes", "");
            }
            DialogRequest::SaveTimecodes => {
                #[cfg(feature = "desktop")]
                if use_native_pickers {
                    if let Some(path) = native_save_file(
                        &tr("Save Timecodes"),
                        "timecodes.txt",
                        "Timecodes",
                        &["txt"],
                    ) {
                        save_timecodes(ctx, &path);
                    }
                    return;
                }
                self.open_file_modal(
                    FilePathModalKind::SaveTimecodes,
                    "Save Timecodes",
                    "timecodes.txt",
                );
            }
            DialogRequest::AutomationManager => self.standard.automation_open = true,
            DialogRequest::Export => self.standard.export_open = true,
            DialogRequest::FontsCollector => self.standard.fonts_collector_open = true,
            DialogRequest::SelectLines => self.standard.select_lines_open = true,
            DialogRequest::ResampleResolution => self.standard.open_resample(ctx),
            DialogRequest::StyleManager => self.standard.style_manager_open = true,
            DialogRequest::StylingAssistant => self.standard.styling_assistant_open = true,
            DialogRequest::TimingPostProcessor => self.standard.timing_pp_open = true,
            DialogRequest::KanjiTimer => self.standard.kanji_timer_open = true,
            DialogRequest::TranslationAssistant => self.standard.translation_assistant_open = true,
            DialogRequest::ShiftTimes => self.standard.shift_times_open = true,
            DialogRequest::PasteOver => self.standard.paste_over_open = true,
            DialogRequest::ColorPicker { target } => {
                self.standard.color_target = target.clamp(1, 4);
                self.standard.color_picker_open = true;
            }
            DialogRequest::FontPicker => self.standard.font_picker_open = true,
            DialogRequest::LyricsScroll => self.sgmy.lyric_scroll_open = true,
            DialogRequest::LrcTtmlEditor => self.sgmy.lrc_editor_open = true,
            DialogRequest::FixCommonErrors => self.sgmy.fix_errors_open = true,
            DialogRequest::StitchTimings => self.sgmy.stitch_open = true,
            DialogRequest::StyleOverlapCheck => {
                self.sgmy.overlap_report = None;
                self.sgmy.overlap_open = true;
            }
            DialogRequest::TextCleanup => self.sgmy.cleanup_open = true,
            DialogRequest::ChineseConvert => self.sgmy.chinese_open = true,
            DialogRequest::PairCheck => {
                self.sgmy.pair_check_report = None;
                self.sgmy.pair_check_open = true;
            }
            DialogRequest::Furigana => self.sgmy.furigana_open = true,
            DialogRequest::AiAnalysisSettings => self.sgmy.ai_settings_open = true,
            DialogRequest::AiAnalysis => self.sgmy.ai_analysis_open = true,
            DialogRequest::AiTranslate => self.sgmy.ai_translate_open = true,
            DialogRequest::AiReview => self.sgmy.ai_review_open = true,
            DialogRequest::AiTiming => self.sgmy.ai_timing_open = true,
            DialogRequest::ControlBridge => self.sgmy.control_bridge_open = true,
            DialogRequest::CollabHost => self.sgmy.collab_host_open = true,
            DialogRequest::CollabJoin => self.sgmy.collab_join_open = true,
            DialogRequest::CollabPanel => self.sgmy.collab_panel_open = true,
            DialogRequest::CollabSaveCopy => {
                #[cfg(feature = "desktop")]
                if use_native_pickers {
                    if let Some(path) = native_save_file(
                        "Save Collaboration Copy As",
                        "collab_copy.ass",
                        "ASS",
                        &["ass"],
                    ) {
                        let data = aegisub_formats::write_ass_string(ctx.subs.file(), true, true);
                        if let Err(e) = std::fs::write(path, data) {
                            ctx.set_status(e.to_string());
                        }
                    }
                    return;
                }
                self.open_file_modal(
                    FilePathModalKind::SaveSubtitlesAs,
                    "Save Collaboration Copy As",
                    "collab_copy.ass",
                );
            }
            DialogRequest::CustomAspectRatio => {
                self.standard.custom_ar_value = ctx.video.aspect_ratio_value();
                self.standard.custom_ar_open = true;
            }
            DialogRequest::OpenUrl(url) => {
                if let Some(ec) = egui_ctx {
                    ec.open_url(egui::OpenUrl::new_tab(&url));
                }
                ctx.set_status(format!("Opened URL: {url}"));
            }
            DialogRequest::Exit | DialogRequest::CloseWindow => {
                if let Some(ec) = egui_ctx {
                    ec.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
            DialogRequest::MinimizeWindow => {
                if let Some(ec) = egui_ctx {
                    ec.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
                }
            }
            DialogRequest::MaximizeWindow => {
                if let Some(ec) = egui_ctx {
                    ec.send_viewport_cmd(egui::ViewportCommand::Maximized(ctx.window_maximized));
                }
            }
            DialogRequest::NewWindow =>
            {
                #[cfg(feature = "desktop")]
                if egui_ctx.is_some() {
                    if let Err(e) =
                        std::env::current_exe().and_then(|p| std::process::Command::new(p).spawn())
                    {
                        ctx.set_status(format!("{} {e}", tr("Could not open a new window")));
                    }
                }
            }
            DialogRequest::DetachedVideoToggle => {
                if let Some(ec) = egui_ctx {
                    ec.request_repaint();
                }
            }
            DialogRequest::FocusVideoSeek => {
                if let Some(ec) = egui_ctx {
                    ec.data_mut(|d| d.insert_temp(egui::Id::new("active-hotkeys"), "Video"));
                    ec.memory_mut(|m| m.request_focus(egui::Id::new("video-seek")));
                }
            }
            DialogRequest::BringAllToFront => {
                if let Some(ec) = egui_ctx {
                    if ctx.video_detached {
                        ec.send_viewport_cmd_to(
                            egui::ViewportId::from_hash_of("aegisub_detached_video"),
                            egui::ViewportCommand::Focus,
                        );
                    }
                    ec.send_viewport_cmd(egui::ViewportCommand::Focus);
                }
            }
            DialogRequest::HideApp => {
                if let Some(ec) = egui_ctx {
                    ec.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
                }
            }
            DialogRequest::HideOthers | DialogRequest::ShowAllApps =>
            {
                #[cfg(target_os = "macos")]
                if egui_ctx.is_some() {
                    let script = if matches!(req, DialogRequest::HideOthers) {
                        format!("tell application \"System Events\" to set visible of (every application process whose background only is false and unix id is not {}) to false", std::process::id())
                    } else {
                        "tell application \"System Events\" to set visible of (every application process whose background only is false) to true".to_owned()
                    };
                    if let Err(e) = std::process::Command::new("osascript")
                        .args(["-e", &script])
                        .spawn()
                    {
                        ctx.set_status(e.to_string());
                    }
                }
            }
            DialogRequest::SaveFrameSnapshot { raw, subs_only } => {
                if use_native_pickers {
                    if let Some(p) = native_save_file(
                        "Save Frame Snapshot",
                        "snapshot.png",
                        "PNG Image",
                        &["png"],
                    ) {
                        save_video_snapshot(ctx, &p, raw, subs_only);
                        return;
                    }
                    #[cfg(feature = "desktop")]
                    return;
                }
                self.open_file_modal(
                    FilePathModalKind::SaveFrameSnapshot { raw, subs_only },
                    "Save Frame Snapshot (.png)",
                    "snapshot.png",
                );
            }
            DialogRequest::CopyFrameToClipboard { raw, subs_only } => {
                #[cfg(feature = "desktop")]
                if egui_ctx.is_some() {
                    let result = snapshot_frame(ctx, raw, subs_only)
                        .map_err(|e| e.to_string())
                        .and_then(|frame| {
                            let image = arboard::ImageData {
                                width: frame.width as usize,
                                height: frame.height as usize,
                                bytes: frame.to_rgba().into(),
                            };
                            let clipboard = match self.clipboard.as_mut() {
                                Some(c) => c,
                                None => self
                                    .clipboard
                                    .insert(arboard::Clipboard::new().map_err(|e| e.to_string())?),
                            };
                            clipboard.set_image(image).map_err(|e| e.to_string())
                        });
                    ctx.set_status(result.map_or_else(|e| e, |_| tr("Frame copied")));
                }
                #[cfg(not(feature = "desktop"))]
                {
                    let _ = (raw, subs_only);
                    ctx.set_status(tr("Use Save Frame on this device"));
                }
            }
            DialogRequest::StylingAssistantAction { commit_and_next } => {
                if commit_and_next {
                    let total = ctx.subs.file().events.len();
                    ctx.selection.next_line(total);
                    ctx.refresh_original_text();
                }
            }
            DialogRequest::TranslationAssistantAction(op) => {
                self.standard.handle_translation_op(ctx, op);
            }
        }
    }

    fn open_file_modal(&mut self, kind: FilePathModalKind, title: &str, default_path: &str) {
        self.file_modal.kind = Some(kind);
        self.file_modal.title = title.to_string();
        self.file_modal.path_buf = default_path.to_string();
        if self.file_modal.charset_buf.is_empty() {
            self.file_modal.charset_buf = "UTF-8".to_string();
        }
        self.file_modal.open = true;
    }

    /// Close all currently open dialog windows (helpful for tests & reset).
    pub fn close_all(&mut self) {
        self.standard.about_open = false;
        self.standard.language_open = false;
        self.standard.attachments_open = false;
        self.standard.automation_open = false;
        self.standard.autosave_open = false;
        self.standard.color_picker_open = false;
        self.standard.font_picker_open = false;
        self.standard.dummy_video_open = false;
        self.standard.export_open = false;
        self.standard.fonts_collector_open = false;
        self.standard.jump_to_open = false;
        self.standard.kanji_timer_open = false;
        self.standard.log_viewer_open = false;
        self.standard.paste_over_open = false;
        self.standard.properties_open = false;
        self.standard.resample_open = false;
        self.standard.search_replace_open = false;
        self.standard.select_lines_open = false;
        self.standard.shift_times_open = false;
        self.standard.spellchecker_open = false;
        self.standard.style_editor_open = false;
        self.standard.style_manager_open = false;
        self.standard.styling_assistant_open = false;
        self.standard.txt_import_open = false;
        self.standard.timing_pp_open = false;
        self.standard.translation_assistant_open = false;
        self.standard.version_check_open = false;
        self.standard.video_details_open = false;
        self.standard.custom_ar_open = false;

        self.sgmy.ai_settings_open = false;
        self.sgmy.ai_analysis_open = false;
        self.sgmy.ai_translate_open = false;
        self.sgmy.ai_review_open = false;
        self.sgmy.ai_timing_open = false;
        self.sgmy.collab_host_open = false;
        self.sgmy.collab_join_open = false;
        self.sgmy.collab_panel_open = false;
        self.sgmy.lrc_editor_open = false;
        self.sgmy.fix_errors_open = false;
        self.sgmy.stitch_open = false;
        self.sgmy.overlap_open = false;
        self.sgmy.cleanup_open = false;
        self.sgmy.chinese_open = false;
        self.sgmy.pair_check_open = false;
        self.sgmy.furigana_open = false;
        self.sgmy.lyric_scroll_open = false;
        self.sgmy.control_bridge_open = false;

        self.preferences.open = false;
        self.file_modal.open = false;
        self.mkv_picker.open = false;
    }
}

fn save_timecodes(ctx: &mut AppContext, path: &Path) {
    let length = ctx.video.frame_count().max(0) as usize;
    match ctx.active_framerate().save(path, length) {
        Ok(()) => ctx.set_status(format!("Saved timecodes: {}", path.display())),
        Err(e) => ctx.set_status(format!("Timecode save error: {e}")),
    }
}

fn save_video_snapshot(ctx: &mut AppContext, dest: &Path, raw: bool, subs_only: bool) {
    match write_video_snapshot(ctx, dest, raw, subs_only) {
        Ok(()) => ctx.set_status(format!("Saved frame snapshot: {}", dest.display())),
        Err(e) => ctx.set_status(format!("Snapshot error: {e}")),
    }
}

pub(crate) fn write_video_snapshot(
    ctx: &mut AppContext,
    dest: &Path,
    raw: bool,
    subs_only: bool,
) -> aegisub_video::Result<()> {
    snapshot_frame(ctx, raw, subs_only)?.save_png(dest)
}

fn snapshot_frame(
    ctx: &AppContext,
    raw: bool,
    subs_only: bool,
) -> aegisub_video::Result<VideoFrame> {
    let frame_n = ctx.video.frame_n();
    let time_ms = ctx.video.time_at_frame(frame_n, TimeMode::Exact);
    let (dw, dh) = ctx.video.display_resolution();
    let mut frame = if subs_only {
        VideoFrame::new_blank(dw.max(16), dh.max(16), false)
    } else {
        let provider = ctx
            .video
            .async_provider()
            .ok_or_else(|| aegisub_video::VideoError::OpenError("No video loaded".into()))?;
        match provider.latest_frame() {
            Some((n, frame)) if n == frame_n => (*frame).clone(),
            _ => provider.get_frame_sync(frame_n)?,
        }
    };
    if !raw {
        ctx.subs_provider
            .render(&mut frame, time_ms as f64 / 1000.0);
    }
    Ok(frame)
}

fn current_epoch_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Complete headless-testable application state backing [`AegisubApp`].
pub struct AegisubAppState {
    pub ctx: AppContext,
    pub registry: CommandRegistry,
    pub menus: MenuConfig,
    pub toolbars: ToolbarConfig,
    pub dialogs: DialogState,
    pub grid_state: GridState,
    pub edit_state: EditBoxState,
    pub video_state: VideoBoxState,
    pub audio_state: AudioBoxState,
    pub icons: IconCache,
    pub collab: CollabController,
    pub(crate) live: crate::live_document::LiveDocument,
    pub collab_ui_rx: tokio::sync::mpsc::UnboundedReceiver<CollabUiEvent>,
    pub collab_transport: CollabTransportDriver,
    pub bridge_handler: Arc<GuiBridgeState>,
    pub bridge_req_rx: mpsc::Receiver<BridgeUiRequest>,
    pub bridge_server: Option<ControlBridgeServer>,
    pub mobile_tab: MobileTab,
    pub force_mobile_layout: Option<bool>,

    // Live audio/video playback synchronization state
    #[cfg(all(feature = "android", target_os = "android"))]
    android: crate::android::Platform,
    audio_loader: crate::media_audio::AudioLoader,
    media_index: crate::media_index::MediaIndex,
    guard: document_guard::Guard,
    last_playback_tick: Option<Instant>,
    video_audio_synced: bool,
}

impl AegisubAppState {
    /// Construct full state (scans system fonts + loads bundled Lua macros).
    pub fn new(initial_file: Option<PathBuf>) -> Self {
        Self::build(true, initial_file)
    }

    /// Construct lightweight headless state suitable for fast unit tests.
    pub fn new_headless() -> Self {
        Self::build(false, None)
    }

    fn build(load_system_fonts: bool, initial_file: Option<PathBuf>) -> Self {
        let ctx = if load_system_fonts {
            AppContext::new()
        } else {
            AppContext::new_headless()
        };
        let mut registry = CommandRegistry::with_builtins();
        registry.register_lua_macros(&ctx.automation);

        let menus = MenuConfig::load_default().unwrap_or_default();
        let toolbars = ToolbarConfig::load_default().unwrap_or_default();
        let (collab, collab_ui_rx) = CollabController::new("Translator");
        let (bridge_handler, bridge_req_rx) = GuiBridgeState::new();

        if let Some(lang) = ctx
            .options
            .get_string("App/Language")
            .ok()
            .map(String::from)
        {
            if !lang.is_empty() {
                let _ = aegisub_i18n::set_language(&lang);
            }
        }

        let mut dialogs = DialogState::default();
        dialogs.sgmy.bridge_port_input = ctx
            .options
            .get_int("Tool/Control Bridge/Port")
            .unwrap_or(0)
            .clamp(0, 65535) as u16;

        let mut state = Self {
            ctx,
            registry,
            menus,
            toolbars,
            dialogs,
            grid_state: GridState::default(),
            edit_state: EditBoxState::default(),
            video_state: VideoBoxState::new(),
            audio_state: AudioBoxState::new(),
            icons: IconCache::new(),
            collab,
            live: Default::default(),
            collab_ui_rx,
            collab_transport: CollabTransportDriver::new(),
            bridge_handler,
            bridge_req_rx,
            bridge_server: None,
            mobile_tab: MobileTab::Grid,
            force_mobile_layout: None,
            #[cfg(all(feature = "android", target_os = "android"))]
            android: crate::android::Platform::default(),
            audio_loader: crate::media_audio::AudioLoader::default(),
            media_index: crate::media_index::MediaIndex::default(),
            guard: document_guard::Guard::new(load_system_fonts),
            last_playback_tick: None,
            video_audio_synced: false,
        };

        if let Some(path) = initial_file {
            state.handle_dropped_path(&path);
        }
        state
    }

    /// Start the embedded loopback [`ControlBridgeServer`] automatically when
    /// `Tool/Control Bridge/Enabled` is true in options.
    pub fn start_control_bridge_if_enabled(&mut self) {
        if self.bridge_server.is_some() {
            return;
        }
        let enabled = self
            .ctx
            .options
            .get_bool("Tool/Control Bridge/Enabled")
            .unwrap_or(true);
        if !enabled {
            return;
        }
        let port = self
            .ctx
            .options
            .get_int("Tool/Control Bridge/Port")
            .unwrap_or(0)
            .clamp(0, 65535) as u16;
        self.dialogs.sgmy.bridge_port_input = port;

        let info_file_path = if std::env::var_os("AEGISUB_CONTROL_FILE").is_some() {
            None
        } else {
            Some(self.ctx.paths.decode("?user/control_bridge.json"))
        };
        let cfg = ControlBridgeConfig {
            preferred_port: port,
            info_file_path,
        };
        let handler: Arc<dyn ControlBridgeHandler> = self.bridge_handler.clone();
        match ControlBridgeServer::start(cfg, handler) {
            Ok(srv) => {
                let msg = format!("Control Bridge listening at {}", srv.base_url());
                tracing::info!("{msg}");
                self.dialogs.sgmy.bridge_status = msg.clone();
                self.dialogs.standard.push_log(format!("[BRIDGE] {msg}"));
                self.bridge_server = Some(srv);
            }
            Err(e) => {
                let msg = format!("Control Bridge auto-start skipped: {e}");
                tracing::warn!("{msg}");
                self.dialogs.sgmy.bridge_status = msg.clone();
                self.dialogs.standard.push_log(format!("[BRIDGE] {msg}"));
            }
        }
    }

    /// Drain and execute all queued Control Bridge requests on the UI main thread.
    ///
    /// Returns the number of requests processed.
    pub fn drain_bridge_requests(&mut self) -> usize {
        let mut processed = 0usize;
        let ai_cfg = self.dialogs.sgmy.to_bridge_ai_config();
        while let Ok(req) = self.bridge_req_rx.try_recv() {
            let reply = execute_bridge_command(req.command, &mut self.ctx, &ai_cfg);
            let _ = req.reply_tx.send(reply);
            processed += 1;
        }
        processed
    }

    /// Apply a completed [`AsyncJobResult`] onto the appropriate dialog/context state.
    pub fn apply_async_job_result(&mut self, res: AsyncJobResult) {
        match res {
            AsyncJobResult::UpdateCheck(r) => {
                self.dialogs.standard.apply_update_check_result(r);
                self.dialogs.standard.push_log(format!(
                    "[UPDATE] {}",
                    self.dialogs.standard.version_check_status
                ));
            }
            AsyncJobResult::CollabEvent(ev) => match ev {
                CollabUiEvent::StatusNotice(msg) => {
                    self.ctx.set_status(&msg);
                    self.dialogs.sgmy.collab_status = msg.clone();
                    self.dialogs.standard.push_log(format!("[COLLAB] {msg}"));
                }
                CollabUiEvent::Error(msg) => {
                    self.ctx.set_status(&msg);
                    self.dialogs.sgmy.collab_status = msg.clone();
                    self.dialogs
                        .standard
                        .push_log(format!("[COLLAB ERR] {msg}"));
                }
                CollabUiEvent::ConflictRejected { reason, .. } => {
                    self.ctx.set_status(format!("Collab conflict: {reason}"));
                    self.dialogs
                        .standard
                        .push_log(format!("[COLLAB CONFLICT] {reason}"));
                }
                CollabUiEvent::DocumentUpdated { rev, .. } => {
                    self.ctx
                        .set_status(format!("Collab synced revision #{rev}"));
                    self.receive_shadow(false);
                }
                CollabUiEvent::SnapshotApplied { rev, project_name } => {
                    self.ctx.set_status(format!(
                        "Collab snapshot '{project_name}' loaded (rev #{rev})"
                    ));
                    self.receive_shadow(true);
                }
                CollabUiEvent::ChatReceived(_)
                | CollabUiEvent::ImageReceived(_)
                | CollabUiEvent::StateChanged
                | CollabUiEvent::PresenceChanged => {}
            },
            other => {
                self.dialogs.sgmy.apply_async_result(other, &mut self.ctx);
            }
        }
    }

    /// Pump live collaboration WebSocket/LAN transport events and controller UI events.
    pub fn pump_collab_events(&mut self) {
        self.submit_editor_changes();
        let now_ms = current_epoch_ms();
        for ev in self.collab_transport.drain_events() {
            match ev {
                TransportEvent::Connected => self.collab.on_transport_connected(),
                TransportEvent::Disconnected(reason) => {
                    self.apply_async_job_result(AsyncJobResult::CollabEvent(
                        CollabUiEvent::StatusNotice(format!("Collab disconnected: {reason}")),
                    ));
                }
                TransportEvent::PeerConnected(pid) => self.collab.on_lan_peer_connected(pid),
                TransportEvent::PeerDisconnected(pid) => self.collab.on_lan_peer_disconnected(pid),
                TransportEvent::Text { peer_id, text } => {
                    self.collab.handle_control_text(peer_id, &text, now_ms);
                }
                TransportEvent::Binary { peer_id, data } => {
                    if let Err(e) = self.collab.handle_binary_frame(peer_id, &data, now_ms) {
                        self.apply_async_job_result(AsyncJobResult::CollabEvent(
                            CollabUiEvent::Error(format!("Collab frame error: {e}")),
                        ));
                    }
                }
                TransportEvent::Error(err) => {
                    self.apply_async_job_result(AsyncJobResult::CollabEvent(CollabUiEvent::Error(
                        err,
                    )));
                }
            }
        }

        self.sync_presence_and_locks(now_ms);
        let outgoing = self.collab.drain_outgoing();
        if !outgoing.is_empty() {
            self.collab_transport.send_packets(outgoing);
        }

        while let Ok(ev) = self.collab_ui_rx.try_recv() {
            self.apply_async_job_result(AsyncJobResult::CollabEvent(ev));
        }
        self.ctx.collab_active = self.collab.is_active();
    }

    /// AppContext already opened the desktop device. Only unbound Android pull
    /// players need to be attached to an AudioTrack before playback starts.
    pub fn ensure_audio_player_synced(&mut self) {
        #[cfg(all(feature = "android", target_os = "android"))]
        self.android.attach_audio(&mut self.ctx);
    }

    /// Advance synchronized audio & video playback clocks using `now`.
    ///
    /// Returns `true` while either audio or video playback is active (caller should schedule a
    /// 60 FPS repaint via `request_repaint_after(Duration::from_millis(16))`).
    pub fn tick_playback(&mut self, now: Instant) -> bool {
        let indexing = self.media_index.poll(&mut self.ctx);
        let loading = self.audio_loader.poll(&mut self.ctx) || indexing;
        self.ensure_audio_player_synced();

        // The user may already be playing video when its background audio
        // import completes. Join at the current frame, not the original seek.
        if self.audio_loader.take_attached_video_audio() && self.ctx.video.is_playing() {
            let start = self
                .ctx
                .video
                .time_at_frame(self.ctx.video.frame_n(), TimeMode::Exact);
            self.ctx.audio.play_to_end(start);
            self.video_audio_synced = true;
        }

        let audio_playing = self.ctx.audio.is_playing();
        let video_playing = self.ctx.video.is_playing();

        if !audio_playing && !video_playing {
            self.last_playback_tick = None;
            self.audio_state.playback_pos_ms = None;
            self.video_audio_synced = false;
            return loading;
        }

        #[cfg(not(target_os = "android"))]
        let dt = match self.last_playback_tick {
            Some(prev) => now.saturating_duration_since(prev),
            None => Duration::from_millis(16),
        };
        self.last_playback_tick = Some(now);

        // Only headless desktop backends have no device callback.
        #[cfg(not(target_os = "android"))]
        if audio_playing {
            if let Some(pull) = self.ctx.audio.player().and_then(|p| p.pull_handle()) {
                let sr = pull.sample_rate().max(8000) as f64;
                let ch = pull.channels().max(1) as usize;
                let frames = ((dt.as_secs_f64() * sr).round() as usize).clamp(1, 8192);
                let mut scratch = vec![0i16; frames * ch];
                pull.render_frames(&mut scratch);
            }
        }

        let polled_ms = if self.ctx.audio.is_playing() {
            self.ctx.audio.poll_playback()
        } else {
            None
        };
        self.audio_state.playback_pos_ms = polled_ms;

        if self.ctx.video.is_playing() {
            let advanced = if self.video_audio_synced {
                if let Some(pos_ms) = polled_ms {
                    self.ctx.video.tick_at_ms(pos_ms as i32)
                } else {
                    self.ctx.video.tick()
                }
            } else {
                self.ctx.video.tick()
            };
            if advanced.is_some() {
                self.ctx.sync_video_position();
            }
        }

        // Keep synced audio & video stop states locked together when range completes
        if self.video_audio_synced && !self.ctx.video.is_playing() && self.ctx.audio.is_playing() {
            self.ctx.audio.stop();
            self.audio_state.playback_pos_ms = None;
            self.video_audio_synced = false;
        }

        loading || self.ctx.audio.is_playing() || self.ctx.video.is_playing()
    }

    /// Determine whether to render the narrow-screen / Android touch-tab layout.
    pub fn is_mobile_layout(&self, screen_width: f32) -> bool {
        if let Some(forced) = self.force_mobile_layout {
            return forced;
        }
        cfg!(target_os = "android") || screen_width < 860.0
    }

    /// Execute any registered command by canonical name, logging errors & syncing playback.
    pub fn execute_command(&mut self, name: &str) {
        if self.guard.active() || self.guard.command(&self.ctx, name) {
            return;
        }
        self.execute_confirmed_command(name);
    }

    fn execute_confirmed_command(&mut self, name: &str) {
        if self.room_command(name) {
            return;
        }
        if name.starts_with("automation/lua/") {
            self.dialogs
                .standard
                .start_script(&mut self.ctx, &self.registry, name);
            return;
        }
        self.ensure_audio_player_synced();
        if name == "subtitle/open/video" {
            if let Some(path) = self.ctx.video_path.as_deref() {
                if self.dialogs.mkv_picker.pick_explicit_track(path) {
                    return;
                }
            }
        }
        if name == "audio/open/video" {
            if let Some(path) = self.ctx.video_path.clone() {
                self.audio_loader.start(&mut self.ctx, path, true);
                return;
            }
        }
        if matches!(
            name,
            "audio/close" | "audio/open/blank" | "audio/open/noise"
        ) {
            self.audio_loader.cancel();
        }
        if let Some(idx) = name
            .strip_prefix("recent/audio/")
            .and_then(|s| s.parse::<usize>().ok())
        {
            if let Some(path) = self
                .ctx
                .mru
                .get("Audio")
                .ok()
                .and_then(|items| items.get(idx))
                .cloned()
            {
                self.audio_loader.start(&mut self.ctx, path.into(), false);
                return;
            }
        }
        #[cfg(all(feature = "android", target_os = "android"))]
        if name == "subtitle/save" {
            self.android.save(&mut self.ctx);
            return;
        }
        match self.registry.execute(name, &mut self.ctx) {
            Ok(()) => {
                if matches!(name, "am/reload" | "am/reload/autoload") {
                    self.registry.register_lua_macros(&self.ctx.automation);
                }
                self.ensure_audio_player_synced();
                match name {
                    "audio/open/noise" => self.ctx.set_status(tr("Noise audio loaded")),
                    "audio/open/blank" => self.ctx.set_status(tr("Silent audio loaded")),
                    "video/play" => {
                        if self.ctx.video.is_playing()
                            && self.ctx.audio.provider().is_some()
                            && !self.audio_loader.follows_video()
                        {
                            let start_ms = self
                                .ctx
                                .video
                                .time_at_frame(self.ctx.video.frame_n(), TimeMode::Exact);
                            self.ctx.audio.play_to_end(start_ms);
                            self.video_audio_synced = true;
                        }
                    }
                    "video/play/line" => {
                        if self.ctx.video.is_playing()
                            && self.ctx.audio.provider().is_some()
                            && !self.audio_loader.follows_video()
                        {
                            if let Some(ev) = self.ctx.active_line() {
                                let range = TimeRange::new(ev.start.ms(), ev.end.ms());
                                self.ctx.audio.play_range(range);
                                self.video_audio_synced = true;
                            }
                        }
                    }
                    "video/stop" => {
                        if self.video_audio_synced {
                            self.ctx.audio.stop();
                            self.audio_state.playback_pos_ms = None;
                            self.video_audio_synced = false;
                        }
                    }
                    "audio/stop" => {
                        self.audio_state.playback_pos_ms = None;
                        if self.video_audio_synced {
                            self.ctx.video.stop();
                            self.video_audio_synced = false;
                        }
                    }
                    cmd if cmd.starts_with("audio/play") => {
                        self.video_audio_synced = false;
                    }
                    _ => {}
                }
                self.dialogs
                    .standard
                    .push_log(format!("[CMD] {name}: {}", self.ctx.status_message));
            }
            Err(e) => {
                let msg = format!("Command '{name}' failed: {e}");
                self.ctx.set_status(&msg);
                self.dialogs.standard.push_log(format!("[ERR] {msg}"));
            }
        }
    }

    /// Drain all queued [`DialogRequest`]s from `ctx.pending_dialogs` into [`DialogState`].
    pub fn drain_pending_dialogs(
        &mut self,
        egui_ctx: Option<&egui::Context>,
        use_native_pickers: bool,
    ) {
        let reqs = self.ctx.take_dialogs();
        for req in reqs {
            #[cfg(feature = "desktop")]
            if use_native_pickers && req == DialogRequest::OpenAudio {
                if let Some(path) = native_open_file(
                    "Open Audio",
                    "Audio / Media",
                    &[
                        "wav", "w64", "flac", "mp3", "ogg", "opus", "m4a", "aac", "mkv", "mp4",
                    ],
                ) {
                    self.audio_loader.start(&mut self.ctx, path, false);
                }
                continue;
            }
            #[cfg(all(feature = "android", target_os = "android"))]
            if use_native_pickers && self.android.request(&req, &mut self.ctx) {
                continue;
            }
            self.dialogs
                .open_dialog_request(req, &mut self.ctx, egui_ctx, use_native_pickers);
        }
    }

    /// Route a dropped, CLI-supplied, or Android-intent file path / deep-link URI to the
    /// appropriate loader (subtitles, video + MKV subtitle track prompt, audio, or collab link).
    pub fn handle_dropped_path(&mut self, path: &Path) {
        if self.guard.active() || self.guard.file(&self.ctx, path) {
            return;
        }
        self.open_confirmed_path(path);
    }

    fn open_confirmed_path(&mut self, path: &Path) {
        let raw = path.to_string_lossy();
        if raw.starts_with("aegisub-sync://")
            || raw.starts_with("aegisub://")
            || raw.starts_with("wss://")
            || raw.starts_with("ws://")
            || raw.starts_with("https://")
            || raw.starts_with("http://")
        {
            self.dialogs.sgmy.collab_join_target = raw.into_owned();
            self.dialogs.sgmy.collab_join_open = true;
            self.ctx
                .set_status("Opened Collaboration Join dialog from deep-link URI");
            return;
        }

        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .unwrap_or_default();

        match ext.as_str() {
            "ass" | "ssa" | "srt" | "lrc" | "ttml" | "dfxp" | "sub" | "ttxt" | "txt" => {
                if let Err(e) = self.ctx.load_subtitles(path, None) {
                    self.ctx
                        .set_status(format!("Failed to open subtitles: {e}"));
                }
            }
            "mkv" | "mka" | "mks" => {
                let video_res = self.ctx.load_video(&raw);
                let prompted = self.dialogs.mkv_picker.auto_prompt(path, &self.ctx);
                if let Err(e) = video_res {
                    if !prompted {
                        // Explicitly opening subtitles is still available. Never
                        // reinterpret a failed video open as an implicit script load.
                        self.ctx.set_status(format!("Failed to open MKV: {e}"));
                    }
                }
            }
            "mp4" | "avi" | "webm" | "mov" | "y4m" | "ts" | "m2ts" | "flv" => {
                if let Err(e) = self.ctx.load_video(&raw) {
                    self.ctx.set_status(format!("Failed to open video: {e}"));
                }
            }
            "wav" | "flac" | "mp3" | "ogg" | "opus" | "m4a" | "aac" | "w64" => {
                self.audio_loader
                    .start(&mut self.ctx, path.to_owned(), false);
            }
            _ => {
                if let Err(e) = self.ctx.load_subtitles(path, None) {
                    self.ctx
                        .set_status(format!("Unsupported file {}: {e}", path.display()));
                }
            }
        }
    }
}

/// Top-level `eframe::App` implementing the complete cross-platform Aegisub GUI.
pub struct AegisubApp {
    pub state: AegisubAppState,
    rt: tokio::runtime::Runtime,
    async_tx: mpsc::Sender<AsyncJobResult>,
    async_rx: mpsc::Receiver<AsyncJobResult>,
    recovery: Option<crate::recovery::Autosave>,
}

impl AegisubApp {
    /// Create a new `AegisubApp` from `eframe::CreationContext`, installing CJK fallback fonts,
    /// starting the Tokio async worker runtime, and auto-starting the embedded Control Bridge
    /// if `Tool/Control Bridge/Enabled` is true.
    pub fn new(cc: &eframe::CreationContext<'_>, initial_file: Option<PathBuf>) -> Self {
        Self::create(cc, initial_file, true)
    }

    pub(crate) fn create(
        cc: &eframe::CreationContext<'_>,
        initial_file: Option<PathBuf>,
        interactive: bool,
    ) -> Self {
        aegisub_i18n::init_from_system_locale();
        #[cfg(all(feature = "android", target_os = "android"))]
        crate::android::apply_device_language();
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("failed to create tokio runtime");
        let (async_tx, async_rx) = mpsc::channel();
        let mut state = AegisubAppState::new(None);
        state.guard.enabled = interactive;
        if interactive {
            if let Some(storage) = cc.storage {
                crate::profile::restore(&mut state, storage);
            }
            crate::profile::load_automation_paths(&mut state);
            state.bridge_handler.set_egui_ctx(cc.egui_ctx.clone());
            state.start_control_bridge_if_enabled();
        }
        install_cjk_fallback_fonts(&cc.egui_ctx);
        if let Some(path) = initial_file {
            state.handle_dropped_path(&path);
        }
        Self {
            state,
            rt,
            async_tx,
            async_rx,
            recovery: interactive.then(crate::recovery::Autosave::default),
        }
    }
}

pub use crate::fonts::install_cjk_fallback_fonts;

impl eframe::App for AegisubApp {
    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        crate::profile::save(&self.state, storage);
    }

    #[cfg(all(feature = "android", target_os = "android"))]
    fn raw_input_hook(&mut self, ctx: &egui::Context, input: &mut egui::RawInput) {
        self.state.android.input(ctx, input);
    }

    fn update(&mut self, egui_ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.state.guard.intercept_close(&self.state.ctx, egui_ctx);
        if self.state.guard.active() {
            egui_ctx.memory_mut(|memory| {
                if let Some(focus) = memory.focused() {
                    memory.surrender_focus(focus);
                }
            });
        }
        if self
            .state
            .dialogs
            .standard
            .poll_script(egui_ctx, &mut self.state.ctx)
        {
            return;
        }
        #[cfg(all(feature = "android", target_os = "android"))]
        {
            let state = &mut self.state;
            if let Some(path) = state.android.poll(
                egui_ctx,
                &mut state.ctx,
                &mut state.dialogs.mkv_picker,
                &mut state.mobile_tab,
                &mut state.audio_loader,
            ) {
                state.handle_dropped_path(&path);
            }
        }
        // 1. Drain embedded Control Bridge requests marshaled onto the UI main thread
        #[cfg(all(feature = "android-smoke", target_os = "android"))]
        crate::android::smoke::update(&mut self.state);
        self.state.drain_bridge_requests();

        // 2. Drain unified non-blocking Tokio async worker results (AI, Updates, Collab)
        while let Ok(res) = self.async_rx.try_recv() {
            self.state.apply_async_job_result(res);
        }

        // 3. Pump live Collaboration transport & controller UI events
        self.state.pump_collab_events();
        if self.state.collab.is_active() {
            egui_ctx.request_repaint_after(Duration::from_millis(100));
        }

        // 4. Advance live cross-platform audio & synced video playback timers
        if self.state.tick_playback(Instant::now()) {
            egui_ctx.request_repaint_after(Duration::from_millis(16));
        }

        // 5. Handle Drag-and-Drop files
        let dropped = egui_ctx.input(|i| i.raw.dropped_files.clone());
        for f in dropped {
            if let Some(path) = f.path {
                self.state.handle_dropped_path(&path);
            }
        }

        // 6. Respect the focused editor and scoped shortcuts before drawing widgets.
        let shortcut = crate::shortcuts::capture(egui_ctx, &mut self.state);

        let screen_w = egui_ctx.screen_rect().width();
        let mobile = self.state.is_mobile_layout(screen_w);
        let mut pending_cmd = shortcut;

        // 7. Top Menu Bar (driven by MenuConfig::load_default())
        egui::TopBottomPanel::top("aegisub_menu_bar").show(egui_ctx, |ui| {
            let mut show_menus = |ui: &mut Ui| {
                let main_entries = self
                    .state
                    .menus
                    .get("main")
                    .map(|s| s.to_vec())
                    .unwrap_or_default();
                for entry in &main_entries {
                    match entry {
                        MenuEntry::Submenu { submenu, text, .. } => {
                            let label = crate::ui::menu_title(text);
                            ui.menu_button(label, |ui| {
                                render_menu_by_name(
                                    ui,
                                    submenu,
                                    &self.state.menus,
                                    &self.state.ctx,
                                    &self.state.registry,
                                    &mut pending_cmd,
                                );
                            });
                        }
                        MenuEntry::Automation { text, .. } => {
                            let label = crate::ui::menu_title(text);
                            ui.menu_button(label, |ui| {
                                if ui.button(tr("Automation...")).clicked() {
                                    pending_cmd = Some("am/meta".to_string());
                                    ui.close_menu();
                                }
                                if ui.button(tr("Reload Autoload Scripts")).clicked() {
                                    pending_cmd = Some("am/reload/autoload".to_string());
                                    ui.close_menu();
                                }
                                ui.separator();
                                for macro_cmd in self.state.registry.lua_macro_names() {
                                    if let Some(cmd) = self.state.registry.get(macro_cmd) {
                                        let enabled = !cmd.flags().contains(CommandFlags::VALIDATE)
                                            || cmd.validate(&self.state.ctx);
                                        if ui
                                            .add_enabled(
                                                enabled,
                                                egui::Button::new(
                                                    cmd.display_name(&self.state.ctx),
                                                ),
                                            )
                                            .clicked()
                                        {
                                            pending_cmd = Some(macro_cmd.clone());
                                            ui.close_menu();
                                        }
                                    }
                                }
                            });
                        }
                        _ => {}
                    }
                }
            };
            if mobile {
                ui.spacing_mut().interact_size.y = 40.0;
                ui.menu_button(format!("☰  {}", tr("Menu")), |ui| show_menus(ui));
            } else {
                egui::menu::bar(ui, show_menus);
            }
        });

        // 8. Main Toolbar (driven by ToolbarConfig::load_default() with crisp 16x16 bitmap icons)
        if self.state.ctx.show_toolbar && !mobile {
            egui::TopBottomPanel::top("aegisub_main_toolbar").show(egui_ctx, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 1.0;
                    let items = self
                        .state
                        .toolbars
                        .get("main")
                        .map(|s| s.to_vec())
                        .unwrap_or_default();
                    let btn_sz = Vec2::splat(22.0);
                    for cmd_name in &items {
                        if cmd_name.is_empty() {
                            ui.separator();
                            continue;
                        }
                        if let Some(cmd) = self.state.registry.get(cmd_name) {
                            let enabled = !cmd.flags().contains(CommandFlags::VALIDATE)
                                || cmd.validate(&self.state.ctx);
                            let short_lbl =
                                toolbar_short_label(cmd_name, &cmd.display_name(&self.state.ctx));
                            let active = (cmd.flags().contains(CommandFlags::TOGGLE)
                                || cmd.flags().contains(CommandFlags::RADIO))
                                && cmd.is_active(&self.state.ctx);
                            let tip = cmd.help(&self.state.ctx);
                            if self
                                .state
                                .icons
                                .icon_button(
                                    ui, cmd_name, &short_lbl, &tip, enabled, active, btn_sz,
                                )
                                .clicked()
                            {
                                pending_cmd = Some(
                                    if cmd_name == "am/meta" && ui.input(|i| i.modifiers.command) {
                                        if ui.input(|i| i.modifiers.shift) {
                                            "am/reload".to_owned()
                                        } else {
                                            "am/reload/autoload".to_owned()
                                        }
                                    } else {
                                        cmd_name.clone()
                                    },
                                );
                            }
                        }
                    }
                });
            });
        }

        // 9. Adaptive Mobile / Android Touch Tab Bar
        if mobile {
            egui::TopBottomPanel::top("aegisub_mobile_tabs").show(egui_ctx, |ui| {
                ui.horizontal(|ui| {
                    let tab_w = (ui.available_width() - 4.0 * ui.spacing().item_spacing.x) / 5.0;
                    for tab in MobileTab::ALL {
                        let sel = self.state.mobile_tab == tab;
                        if ui
                            .add_sized(
                                egui::vec2(tab_w, 44.0),
                                egui::SelectableLabel::new(
                                    sel,
                                    RichText::new(tr(tab.label())).strong(),
                                ),
                            )
                            .clicked()
                        {
                            self.state.mobile_tab = tab;
                        }
                    }
                });
            });
        }

        // 10. 3-Pane Status Bar
        egui::TopBottomPanel::bottom("aegisub_status_bar").show(egui_ctx, |ui| {
            ui.horizontal(|ui| {
                if mobile {
                    let message = &self.state.ctx.status_message;
                    ui.add(
                        egui::Label::new(if message.is_empty() {
                            tr("Ready")
                        } else {
                            message.clone()
                        })
                        .truncate(),
                    )
                    .on_hover_text(message);
                    return;
                }
                // Pane 1: Status message
                let status = if self.state.ctx.status_message.is_empty() {
                    tr("Ready")
                } else {
                    self.state.ctx.status_message.clone()
                };
                ui.add_sized(
                    [ui.available_width() * 0.34, 20.0],
                    egui::Label::new(RichText::new(&status).small()).truncate(),
                )
                .on_hover_text(status);

                ui.separator();

                // Pane 2: Active line / video / audio readout
                let line_num = self
                    .state
                    .ctx
                    .selection
                    .active_line_idx
                    .map(|i| i + 1)
                    .unwrap_or(0);
                let total_lines = self.state.ctx.subs.file().events.len();
                let video_info = if self.state.ctx.video.is_loaded() {
                    format!(
                        "{}  {}/{}",
                        tr("Video"),
                        self.state.ctx.video.frame_n(),
                        self.state.ctx.video.frame_count()
                    )
                } else {
                    format!("{}  —", tr("Video"))
                };
                let audio_info = if self.state.ctx.audio.provider().is_some() {
                    format!(
                        "{}  {:.1}s",
                        tr("Audio"),
                        self.state.ctx.audio.duration_ms() as f64 / 1000.0
                    )
                } else {
                    format!("{}  —", tr("Audio"))
                };
                ui.label(
                    RichText::new(format!(
                        "{} {line_num}/{total_lines}  |  {video_info}  |  {audio_info}",
                        tr("Line")
                    ))
                    .monospace()
                    .small(),
                );

                // Pane 3: Clickable Collab & Bridge Status Badges
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let (badge_txt, badge_col) = if self.state.collab.is_active() {
                        (
                            format!(
                                "● Collab: {} ({} peers)",
                                self.state.collab.room_code(),
                                self.state.collab.members().len()
                            ),
                            Color32::from_rgb(95, 225, 130),
                        )
                    } else {
                        (
                            format!("○ {} · {}", tr("Collaboration"), tr("Offline")),
                            Color32::GRAY,
                        )
                    };
                    if ui
                        .small_button(RichText::new(badge_txt).color(badge_col))
                        .clicked()
                    {
                        self.state.dialogs.sgmy.collab_panel_open = true;
                    }

                    if let Some(ref srv) = self.state.bridge_server {
                        if ui
                            .small_button(
                                RichText::new(format!("Bridge :{}", srv.port()))
                                    .color(Color32::from_rgb(23, 93, 155)),
                            )
                            .on_hover_text(tr("Open Control Bridge & MCP Settings"))
                            .clicked()
                        {
                            self.state.dialogs.sgmy.control_bridge_open = true;
                        }
                    }
                });
            });
        });

        // 11. Central Responsive Body
        egui::CentralPanel::default().show(egui_ctx, |ui| {
            if mobile {
                ui.spacing_mut().interact_size.y = 40.0;
                match self.state.mobile_tab {
                    MobileTab::Grid => {
                        if let Some(cmd) = show_subtitle_grid(
                            ui,
                            &mut self.state.ctx,
                            &self.state.registry,
                            &self.state.menus,
                            &mut self.state.grid_state,
                            true,
                        ) {
                            pending_cmd = Some(cmd);
                        }
                    }
                    MobileTab::Edit => {
                        if let Some(cmd) = show_edit_box(
                            ui,
                            &mut self.state.ctx,
                            &mut self.state.edit_state,
                            &mut self.state.icons,
                            true,
                        ) {
                            pending_cmd = Some(cmd);
                        }
                    }
                    MobileTab::Video => {
                        if let Some(cmd) = show_video_box(
                            ui,
                            &mut self.state.ctx,
                            &self.state.registry,
                            &self.state.menus,
                            &mut self.state.video_state,
                            &mut self.state.icons,
                            true,
                        ) {
                            pending_cmd = Some(cmd);
                        }
                    }
                    MobileTab::Audio => {
                        if let Some(cmd) = show_audio_box(
                            ui,
                            &mut self.state.ctx,
                            &mut self.state.audio_state,
                            &mut self.state.icons,
                            true,
                        ) {
                            pending_cmd = Some(cmd);
                        }
                    }
                    MobileTab::Tools => {
                        show_mobile_tools_tab(ui, &mut pending_cmd);
                    }
                }
            } else {
                // Allocate both media panes independently so a narrow time field cannot
                // force the video or subtitle grid outside the main viewport.
                let mode = self.state.ctx.display_mode;
                let space = ui.available_rect_before_wrap();
                let top_id = ui.make_persistent_id(("editor-height", mode as u8));
                let side_id = ui.make_persistent_id("video-width");
                let ratio = ui.data_mut(|d| d.get_persisted::<f32>(top_id));
                let top_h = (space.height()
                    * ratio.unwrap_or(if mode == DisplayMode::SubsOnly {
                        0.27
                    } else if mode.shows_audio() && space.height() < 780.0 {
                        0.63
                    } else {
                        0.56
                    }))
                .clamp(
                    if mode.shows_video() { 240.0 } else { 135.0 },
                    (space.height() - 105.0).max(240.0),
                );
                let (_, top) = ui.allocate_space(egui::vec2(space.width(), top_h));
                let mut edit = top;
                if mode.shows_video() {
                    let fraction = ui
                        .data_mut(|d| d.get_persisted::<f32>(side_id))
                        .unwrap_or(0.5);
                    let left_w =
                        (fraction * space.width()).clamp(305.0, (space.width() - 365.0).max(305.0));
                    let mut video = top;
                    video.max.x = top.min.x + left_w - 3.0;
                    edit.min.x = video.max.x + 6.0;
                    let divider = egui::Rect::from_min_max(video.right_top(), edit.left_bottom());
                    resize_divider(ui, divider, side_id, space, true);
                    let mut pane = ui.new_child(
                        egui::UiBuilder::new()
                            .id_salt("desktop-video")
                            .max_rect(video),
                    );
                    pane.set_clip_rect(video.intersect(ui.clip_rect()));
                    if let Some(cmd) = show_video_box(
                        &mut pane,
                        &mut self.state.ctx,
                        &self.state.registry,
                        &self.state.menus,
                        &mut self.state.video_state,
                        &mut self.state.icons,
                        false,
                    ) {
                        pending_cmd = Some(cmd);
                    }
                }
                let mut pane = ui.new_child(
                    egui::UiBuilder::new()
                        .id_salt("desktop-editor")
                        .max_rect(edit),
                );
                pane.set_clip_rect(edit.intersect(ui.clip_rect()));
                egui::ScrollArea::vertical()
                    .id_salt("editor-scroll")
                    .auto_shrink([false, false])
                    .show(&mut pane, |ui| {
                        ui.set_max_height(edit.height());
                        if mode.shows_audio() {
                            if let Some(cmd) = show_audio_box(
                                ui,
                                &mut self.state.ctx,
                                &mut self.state.audio_state,
                                &mut self.state.icons,
                                false,
                            ) {
                                pending_cmd = Some(cmd);
                            }
                            ui.separator();
                        }
                        if let Some(cmd) = show_edit_box(
                            ui,
                            &mut self.state.ctx,
                            &mut self.state.edit_state,
                            &mut self.state.icons,
                            false,
                        ) {
                            pending_cmd = Some(cmd);
                        }
                    });
                let (_, divider) = ui.allocate_space(egui::vec2(space.width(), 5.0));
                resize_divider(ui, divider, top_id, space, false);

                if let Some(cmd) = show_subtitle_grid(
                    ui,
                    &mut self.state.ctx,
                    &self.state.registry,
                    &self.state.menus,
                    &mut self.state.grid_state,
                    false,
                ) {
                    pending_cmd = Some(cmd);
                }
            }
        });

        if mobile
            && egui_ctx
                .data_mut(|d| d.remove_temp::<bool>(egui::Id::new("open-selected-editor")))
                .unwrap_or(false)
        {
            self.state.mobile_tab = MobileTab::Edit;
        }

        // 12. Real Multi-Viewport Detached Video (`egui::ViewportId`)
        if self.state.ctx.video_detached && self.state.ctx.video.is_loaded() {
            let vp_id = egui::ViewportId::from_hash_of("aegisub_detached_video");
            let vp_builder = egui::ViewportBuilder::default()
                .with_title("Aegisub-Rust — Video")
                .with_inner_size([800.0_f32, 520.0_f32])
                .with_min_inner_size([320.0_f32, 240.0_f32]);

            egui_ctx.show_viewport_immediate(vp_id, vp_builder, |vp_ctx, class| {
                if vp_ctx.input(|i| i.viewport().close_requested()) {
                    self.state.ctx.video_detached = false;
                    self.state
                        .ctx
                        .set_bool_option("Video/Detached/Enabled", false);
                    self.state.ctx.set_display_mode(Some(true), None);
                    return;
                }
                if class == egui::ViewportClass::Embedded {
                    let mut open = self.state.ctx.video_detached;
                    egui::Window::new(tr("Aegisub-Rust — Video"))
                        .open(&mut open)
                        .default_size([800.0_f32, 520.0_f32])
                        .show(vp_ctx, |ui| {
                            if let Some(cmd) = show_video_box(
                                ui,
                                &mut self.state.ctx,
                                &self.state.registry,
                                &self.state.menus,
                                &mut self.state.video_state,
                                &mut self.state.icons,
                                false,
                            ) {
                                pending_cmd = Some(cmd);
                            }
                        });
                    if !open {
                        self.state.ctx.video_detached = false;
                        self.state
                            .ctx
                            .set_bool_option("Video/Detached/Enabled", false);
                        self.state.ctx.set_display_mode(Some(true), None);
                    }
                } else {
                    egui::CentralPanel::default().show(vp_ctx, |ui| {
                        if let Some(cmd) = show_video_box(
                            ui,
                            &mut self.state.ctx,
                            &self.state.registry,
                            &self.state.menus,
                            &mut self.state.video_state,
                            &mut self.state.icons,
                            false,
                        ) {
                            pending_cmd = Some(cmd);
                        }
                    });
                }
            });
        }

        // Handle Edit Style button triggered from SubsEditBox
        if let Some(sname) = self.state.edit_state.edit_style_requested.take() {
            self.state
                .dialogs
                .standard
                .open_style_editor(&self.state.ctx, &sname);
        }

        // Execute triggered command & drain queued DialogRequests
        if let Some(cmd) = pending_cmd {
            #[cfg(feature = "desktop")]
            if matches!(cmd.as_str(), "edit/line/paste" | "edit/line/paste/over") {
                self.state.ctx.clipboard_text = arboard::Clipboard::new()
                    .and_then(|mut c| c.get_text())
                    .unwrap_or_default();
            }
            self.state.execute_command(&cmd);
            if matches!(
                cmd.as_str(),
                "edit/line/copy" | "edit/line/cut" | "video/copy_coordinates"
            ) {
                egui_ctx.copy_text(self.state.ctx.clipboard_text.clone());
            }
        }
        self.state.drain_pending_dialogs(Some(egui_ctx), true);

        // 13. Render all open dialogs (Standard, SGMY, Preferences, File Modal, MKV Track Picker)
        show_standard_dialogs(
            egui_ctx,
            &mut self.state.ctx,
            &mut self.state.registry,
            Some(&self.rt),
            &self.async_tx,
            &mut self.state.dialogs.standard,
        );
        show_sgmy_dialogs(
            egui_ctx,
            &mut self.state.ctx,
            &mut self.state.collab,
            &mut self.state.collab_transport,
            &mut self.state.bridge_server,
            &self.state.bridge_handler,
            Some(&self.rt),
            &self.async_tx,
            &mut self.state.dialogs.sgmy,
        );
        show_preferences_window(
            egui_ctx,
            &mut self.state.ctx,
            &self.state.registry,
            &mut self.state.dialogs.preferences,
        );
        show_file_path_modal(
            egui_ctx,
            &mut self.state.ctx,
            &mut self.state.dialogs.file_modal,
            &mut self.state.dialogs.mkv_picker,
        );
        show_mkv_track_picker_dialog(
            egui_ctx,
            &mut self.state.ctx,
            &mut self.state.dialogs.mkv_picker,
        );
        self.state.show_unsaved_prompt(egui_ctx);
        if self.state.collab.is_active() {
            self.state.submit_editor_changes();
        }
        if let Some(recovery) = &mut self.recovery {
            recovery.poll(egui_ctx, &mut self.state.ctx);
        }
    }
}

/// Drag the pane boundary, double click to return to the default ratio.
fn resize_divider(ui: &mut Ui, rect: egui::Rect, id: egui::Id, space: egui::Rect, vertical: bool) {
    let response = ui
        .interact(rect, id, egui::Sense::click_and_drag())
        .on_hover_cursor(if vertical {
            egui::CursorIcon::ResizeHorizontal
        } else {
            egui::CursorIcon::ResizeVertical
        });
    if response.double_clicked() {
        ui.data_mut(|d| d.remove::<f32>(id));
    } else if response.dragged() {
        if let Some(pos) = response.interact_pointer_pos() {
            let fraction = if vertical {
                (pos.x - space.left()) / space.width()
            } else {
                (pos.y - space.top()) / space.height()
            };
            ui.data_mut(|d| d.insert_persisted(id, fraction.clamp(0.1, 0.9)));
        }
    }
    let stroke = if response.hovered() || response.dragged() {
        egui::Stroke::new(2.0_f32, Color32::from_rgb(0, 110, 190))
    } else {
        ui.visuals().widgets.noninteractive.bg_stroke
    };
    if vertical {
        ui.painter().vline(rect.center().x, rect.y_range(), stroke);
    } else {
        ui.painter().hline(rect.x_range(), rect.center().y, stroke);
    }
}

pub(crate) fn render_menu_by_name(
    ui: &mut Ui,
    menu_name: &str,
    menus: &MenuConfig,
    ctx: &AppContext,
    registry: &CommandRegistry,
    triggered_cmd: &mut Option<String>,
) {
    let Some(entries) = menus.get(menu_name) else {
        return;
    };
    for entry in entries {
        match entry {
            MenuEntry::Separator => {
                ui.separator();
            }
            MenuEntry::Command { command, text, .. } => {
                if let Some(cmd) = registry.get(command) {
                    let enabled =
                        !cmd.flags().contains(CommandFlags::VALIDATE) || cmd.validate(ctx);
                    let raw = text.clone().unwrap_or_else(|| cmd.menu_name(ctx));
                    let label = strip_mnemonic(&tr(&raw));
                    let active = (cmd.flags().contains(CommandFlags::TOGGLE)
                        || cmd.flags().contains(CommandFlags::RADIO))
                        && cmd.is_active(ctx);
                    let display = if active {
                        format!("✓ {label}")
                    } else {
                        label
                    };
                    let mut button = if let Some(image) = crate::ui::icons::menu_image(ui, command)
                    {
                        egui::Button::image_and_text(image, display)
                    } else {
                        egui::Button::new(display)
                    };
                    if let Some(hk) = ctx.hotkeys.get_hotkey("Default", command) {
                        button = button.shortcut_text(hk);
                    }
                    let paste = cfg!(feature = "desktop")
                        && matches!(command.as_str(), "edit/line/paste" | "edit/line/paste/over");
                    if ui.add_enabled(enabled || paste, button).clicked() {
                        *triggered_cmd = Some(command.clone());
                        ui.close_menu();
                    }
                }
            }
            MenuEntry::Submenu { submenu, text, .. } => {
                let label = strip_mnemonic(&tr(text));
                ui.menu_button(label, |ui| {
                    render_menu_by_name(ui, submenu, menus, ctx, registry, triggered_cmd);
                });
            }
            MenuEntry::Recent(mru_key) => {
                let prefix = match mru_key.as_str() {
                    "Subtitle" => "recent/subtitle/",
                    "Video" => "recent/video/",
                    "Audio" => "recent/audio/",
                    "Keyframes" => "recent/keyframes/",
                    "Timecodes" => "recent/timecodes/",
                    _ => "",
                };
                if let Ok(items) = ctx.mru.get(mru_key) {
                    if items.is_empty() {
                        ui.add_enabled(false, egui::Button::new(tr("(Empty)")));
                    } else {
                        for (i, item) in items.iter().take(16).enumerate() {
                            if ui.button(format!("{}. {item}", i + 1)).clicked() {
                                *triggered_cmd = Some(format!("{prefix}{i}"));
                                ui.close_menu();
                            }
                        }
                    }
                }
            }
            MenuEntry::Automation { .. } => {}
        }
    }
}

fn show_mobile_tools_tab(ui: &mut Ui, pending_cmd: &mut Option<String>) {
    egui::ScrollArea::vertical().show(ui, |ui| {
        ui.heading(tr("Quick Actions & SGMY Tools"));
        ui.separator();
        let groups: &[(&str, &[(&str, &str)])] = &[
            (
                "File & Media",
                &[
                    ("New Subtitles", "subtitle/new"),
                    ("Open Subtitles...", "subtitle/open"),
                    ("Save Subtitles", "subtitle/save"),
                    ("Open Video...", "video/open"),
                    ("Dummy Video...", "video/open/dummy"),
                    ("Open Audio...", "audio/open"),
                    ("Export...", "tool/export"),
                ],
            ),
            (
                "AI Assistants (SGMY)",
                &[
                    ("AI Settings", "tool/ai/analysis_settings"),
                    ("AI Batch Translate", "tool/ai/translate"),
                    ("AI Batch Review", "tool/ai/review"),
                    ("AI Auto-Timing", "tool/ai/timing"),
                ],
            ),
            (
                "Lyrics & Subtitle Tools",
                &[
                    ("LRC / TTML Workbench", "tool/lyrics/lrc_ttml_editor"),
                    ("Music Lyrics Scroll", "tool/lyrics_scroll"),
                    ("Fix Common Errors", "tool/time/fix_common_errors"),
                    ("Stitch Timings", "tool/time/stitch"),
                    ("Check Style Overlaps", "tool/style/overlap_check"),
                    ("Subtitle Text Cleanup", "tool/text/cleanup"),
                    ("Chinese S2T / T2S", "tool/text/chinese_convert"),
                    ("Paired Punctuation Check", "tool/text/pair_check"),
                    ("Japanese Furigana", "tool/text/furigana"),
                ],
            ),
            (
                "Collaboration & Settings",
                &[
                    ("Host Collab Room", "collab/host"),
                    ("Join Collab Room", "collab/join"),
                    ("Collab Panel", "collab/panel"),
                    ("Control Bridge & MCP", "tool/control_bridge"),
                    ("Style Manager", "tool/style/manager"),
                    ("Language (35)", "app/language"),
                    ("Preferences", "app/options"),
                ],
            ),
        ];

        for (title, buttons) in groups {
            ui.label(RichText::new(tr(title)).strong());
            ui.horizontal_wrapped(|ui| {
                for &(label, cmd) in *buttons {
                    if ui
                        .add_sized(
                            egui::vec2((ui.max_rect().width() - 6.0) / 2.0, 44.0),
                            egui::Button::new(tr(label)),
                        )
                        .clicked()
                    {
                        *pending_cmd = Some(cmd.to_string());
                    }
                }
            });
            ui.add_space(6.0);
        }
    });
}

fn show_file_path_modal(
    egui_ctx: &egui::Context,
    ctx: &mut AppContext,
    st: &mut FilePathModalState,
    mkv_picker: &mut MkvTrackPickerState,
) {
    if !st.open {
        return;
    }
    let mut open = st.open;
    let mut confirm = false;
    let title = st.title.clone();
    egui::Window::new(title)
        .open(&mut open)
        .resizable(false)
        .show(egui_ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label(tr("Path:"));
                ui.text_edit_singleline(&mut st.path_buf);
            });
            if st.kind == Some(FilePathModalKind::OpenSubtitlesCharset) {
                ui.horizontal(|ui| {
                    ui.label(tr("Charset:"));
                    ui.text_edit_singleline(&mut st.charset_buf);
                });
            }
            ui.separator();
            if ui.button(tr("OK")).clicked() {
                confirm = true;
            }
        });

    if confirm {
        let p = PathBuf::from(st.path_buf.trim());
        if let Some(kind) = st.kind {
            match kind {
                FilePathModalKind::OpenSubtitles => {
                    if let Err(e) = ctx.load_subtitles(&p, None) {
                        ctx.set_status(format!("Open error: {e}"));
                    }
                }
                FilePathModalKind::OpenSubtitlesCharset => {
                    let cs = st.charset_buf.trim();
                    let enc = if cs.is_empty() { None } else { Some(cs) };
                    if let Err(e) = ctx.load_subtitles(&p, enc) {
                        ctx.set_status(format!("Open error: {e}"));
                    }
                }
                FilePathModalKind::SaveSubtitlesAs => {
                    if let Err(e) = ctx.save_subtitles(Some(&p)) {
                        ctx.set_status(format!("Save error: {e}"));
                    }
                }
                FilePathModalKind::OpenVideo => {
                    if let Err(e) = ctx.load_video(&p.to_string_lossy()) {
                        ctx.set_status(format!("Video error: {e}"));
                    }
                    mkv_picker.auto_prompt(&p, ctx);
                }
                FilePathModalKind::OpenAudio => {
                    if let Err(e) = ctx.load_audio(&p.to_string_lossy()) {
                        ctx.set_status(format!("Audio error: {e}"));
                    }
                }
                FilePathModalKind::SaveAudioClip => {
                    if let Some(prov) = ctx.audio.provider() {
                        let r = ctx.active_audio_primary_range();
                        let _ = save_audio_clip(prov.as_ref(), &p, r.begin(), r.end());
                    }
                }
                FilePathModalKind::OpenKeyframes => {
                    let _ = ctx.load_keyframes(&p);
                }
                FilePathModalKind::SaveKeyframes => {
                    let _ = keyframe::save_keyframes(&p, &ctx.keyframes);
                }
                FilePathModalKind::OpenTimecodes => {
                    let _ = ctx.load_timecodes(&p);
                }
                FilePathModalKind::SaveTimecodes => {
                    save_timecodes(ctx, &p);
                }
                FilePathModalKind::SaveFrameSnapshot { raw, subs_only } => {
                    save_video_snapshot(ctx, &p, raw, subs_only);
                }
            }
        }
        open = false;
    }
    st.open = open;
}

fn show_mkv_track_picker_dialog(
    egui_ctx: &egui::Context,
    ctx: &mut AppContext,
    picker: &mut MkvTrackPickerState,
) {
    if !picker.open {
        return;
    }
    let mut open = picker.open;
    let mut confirmed = false;
    let mut cancelled = false;

    egui::Window::new(tr("Select Embedded MKV Subtitle Track"))
        .open(&mut open)
        .default_size([460.0_f32, 300.0_f32])
        .show(egui_ctx, |ui| {
            if let Some(ref p) = picker.path {
                ui.label(
                    RichText::new(format!("{}  {}", tr("Container"),p.display()))
                        .small()
                        .strong(),
                );
            }
            ui.label(tr(
                "Choose an embedded subtitle track to load, or keep your current subtitles:",
            ));
            ui.separator();

            egui::ScrollArea::vertical()
                .max_height(190.0)
                .show(ui, |ui| {
                    ui.radio_value(
                        &mut picker.selected_track,
                        None,
                        tr("Do not load embedded subtitles (keep current)"),
                    );
                    for track in &picker.tracks {
                        ui.radio_value(
                            &mut picker.selected_track,
                            Some(track.track_number),
                            track.display_name(),
                        );
                    }
                });

            ui.separator();
            ui.horizontal(|ui| {
                if ui.button(tr("Load Selected")).clicked() {
                    confirmed = true;
                }
                if ui.button(tr("Cancel")).clicked() {
                    cancelled = true;
                }
            });
        });

    if confirmed {
        picker.confirm(ctx);
    } else if cancelled || !open {
        picker.open = false;
    }
}

fn toolbar_short_label(cmd: &str, fallback: &str) -> String {
    match cmd {
        "subtitle/new" => "New".into(),
        "subtitle/open" => "Open".into(),
        "subtitle/save" => "Save".into(),
        "edit/undo" => "Undo".into(),
        "edit/redo" => "Redo".into(),
        "edit/find_replace" => "Find".into(),
        "tool/style/manager" => "Styles".into(),
        "subtitle/properties" => "Props".into(),
        "time/shift" => "Shift".into(),
        "tool/export" => "Export".into(),
        "app/options" => "Prefs".into(),
        "grid/tag/cycle_hiding" => "Tags".into(),
        _ => {
            let clean = fallback.trim();
            if clean.len() <= 10 {
                clean.to_string()
            } else {
                clean.chars().take(8).collect()
            }
        }
    }
}
