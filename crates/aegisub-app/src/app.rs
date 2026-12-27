//! Main cross-platform `AegisubApp` (`eframe::App`) and headless-testable [`AegisubAppState`].
//!
//! Supports both Desktop 4-quadrant layout (Windows, macOS, Linux) and touch-friendly adaptive
//! tab layout (Android / narrow screens `< 860 px`), CJK system font fallback, `MenuConfig`-driven
//! 11-menu bar + dynamic Automation & Recent submenus, `ToolbarConfig`-driven main toolbar,
//! 3-pane status bar, drag-and-drop media/subtitle routing, keyboard shortcuts via `HotkeyMap`,
//! and full `DialogRequest` handling across all standard & SGMY dialogs.

use std::path::{Path, PathBuf};
use std::sync::mpsc;

use aegisub_audio::save_audio_clip;
use aegisub_collab::{CollabController, CollabUiEvent};
use aegisub_commands::{
    AppContext, CommandFlags, CommandRegistry, DialogRequest, DisplayMode, MenuConfig, MenuEntry,
    ToolbarConfig,
};
use aegisub_core::{keyframe, Time, TimeMode};
use aegisub_render::{FontFileLister, SubtitlesProvider};
use aegisub_tools::ControlBridgeServer;
use aegisub_video::VideoFrame;
use egui::{Color32, FontDefinitions, FontFamily, RichText, Ui};

use crate::ui::audio_box::{show_audio_box, AudioBoxState};
use crate::ui::dialogs_sgmy::{show_sgmy_dialogs, AsyncTaskResult, SgmyDialogsState};
use crate::ui::dialogs_standard::{show_standard_dialogs, StandardDialogsState};
use crate::ui::edit_box::{show_edit_box, EditBoxState};
use crate::ui::grid::{show_subtitle_grid, GridState};
use crate::ui::preferences::{show_preferences_window, PreferencesState};
use crate::ui::video_box::{show_video_box, VideoBoxState};
use crate::ui::{native_open_file, native_save_file, strip_mnemonic};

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

/// Aggregate state for every dialog in the application (standard + SGMY + Preferences + File modal).
#[derive(Default)]
pub struct DialogState {
    pub standard: StandardDialogsState,
    pub sgmy: SgmyDialogsState,
    pub preferences: PreferencesState,
    pub file_modal: FilePathModalState,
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
                        &["ass", "ssa", "srt", "lrc", "ttml", "dfxp", "mkv", "sub", "ttxt", "txt"],
                    ) {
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
                        &["wav", "flac", "mp3", "ogg", "opus", "m4a", "aac", "mkv", "mp4"],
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
                            match save_audio_clip(prov.as_ref(), &p, r.begin() as i64, r.end() as i64) {
                                Ok(()) => ctx.set_status(format!("Saved audio clip: {}", p.display())),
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
                    if let Some(p) = native_save_file(
                        "Save Keyframes",
                        "keyframes.txt",
                        "Keyframes",
                        &["txt"],
                    ) {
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
            DialogRequest::NewWindow
            | DialogRequest::DetachedVideoToggle
            | DialogRequest::BringAllToFront
            | DialogRequest::HideApp
            | DialogRequest::HideOthers
            | DialogRequest::ShowAllApps
            | DialogRequest::FocusVideoSeek => {}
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
                let tmp = std::env::temp_dir().join("aegisub_snapshot.png");
                save_video_snapshot(ctx, &tmp, raw, subs_only);
                ctx.set_status(format!("Snapshot captured to {}", tmp.display()));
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
    }
}

fn save_video_snapshot(ctx: &mut AppContext, dest: &Path, raw: bool, subs_only: bool) {
    let frame_n = ctx.video.frame_n();
    let time_ms = ctx.video.time_at_frame(frame_n, TimeMode::Exact);
    let (dw, dh) = ctx.video.display_resolution();
    let mut frame = if subs_only {
        VideoFrame::new_blank(dw.max(16), dh.max(16), false)
    } else {
        ctx.video
            .async_provider()
            .and_then(|ap| ap.get_frame_sync(frame_n).ok())
            .unwrap_or_else(|| VideoFrame::new_blank(dw.max(16), dh.max(16), false))
    };
    if !raw {
        ctx.subs_provider.render(&mut frame, time_ms as f64 / 1000.0);
    }
    match frame.save_png(dest) {
        Ok(()) => ctx.set_status(format!("Saved frame snapshot: {}", dest.display())),
        Err(e) => ctx.set_status(format!("Snapshot error: {e}")),
    }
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
    pub collab: CollabController,
    pub collab_ui_rx: tokio::sync::mpsc::UnboundedReceiver<CollabUiEvent>,
    pub bridge_server: Option<ControlBridgeServer>,
    pub mobile_tab: MobileTab,
    pub force_mobile_layout: Option<bool>,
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
        let mut ctx = if load_system_fonts {
            AppContext::new()
        } else {
            AppContext::new_headless()
        };
        let mut registry = CommandRegistry::with_builtins();
        registry.register_lua_macros(&ctx.automation);

        let menus = MenuConfig::load_default().unwrap_or_default();
        let toolbars = ToolbarConfig::load_default().unwrap_or_default();
        let (collab, collab_ui_rx) = CollabController::new("Translator");

        if let Some(lang) = ctx.options.get_string("App/Language").ok().map(String::from) {
            if !lang.is_empty() {
                let _ = aegisub_i18n::set_language(&lang);
            }
        }

        let mut state = Self {
            ctx,
            registry,
            menus,
            toolbars,
            dialogs: DialogState::default(),
            grid_state: GridState::default(),
            edit_state: EditBoxState::default(),
            video_state: VideoBoxState::new(),
            audio_state: AudioBoxState::new(),
            collab,
            collab_ui_rx,
            bridge_server: None,
            mobile_tab: MobileTab::Grid,
            force_mobile_layout: None,
        };

        if let Some(path) = initial_file {
            state.handle_dropped_path(&path);
        }
        state
    }

    /// Determine whether to render the narrow-screen / Android touch-tab layout.
    pub fn is_mobile_layout(&self, screen_width: f32) -> bool {
        if let Some(forced) = self.force_mobile_layout {
            return forced;
        }
        cfg!(target_os = "android") || screen_width < 860.0
    }

    /// Execute any registered command by canonical name, logging errors & draining dialogs.
    pub fn execute_command(&mut self, name: &str) {
        match self.registry.execute(name, &mut self.ctx) {
            Ok(()) => {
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
            self.dialogs
                .open_dialog_request(req, &mut self.ctx, egui_ctx, use_native_pickers);
        }
    }

    /// Route a dropped or CLI-supplied file path to subtitles, video, or audio loader.
    pub fn handle_dropped_path(&mut self, path: &Path) {
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .unwrap_or_default();

        match ext.as_str() {
            "ass" | "ssa" | "srt" | "lrc" | "ttml" | "dfxp" | "sub" | "ttxt" | "txt" => {
                if let Err(e) = self.ctx.load_subtitles(path, None) {
                    self.ctx.set_status(format!("Failed to open subtitles: {e}"));
                }
            }
            "mkv" => {
                // MKV can contain subtitles AND video; load subtitles if present and try video
                let _ = self.ctx.load_subtitles(path, None);
                let _ = self.ctx.load_video(&path.to_string_lossy());
            }
            "mp4" | "avi" | "webm" | "mov" | "y4m" | "ts" | "m2ts" | "flv" => {
                if let Err(e) = self.ctx.load_video(&path.to_string_lossy()) {
                    self.ctx.set_status(format!("Failed to open video: {e}"));
                }
            }
            "wav" | "flac" | "mp3" | "ogg" | "opus" | "m4a" | "aac" | "w64" => {
                if let Err(e) = self.ctx.load_audio(&path.to_string_lossy()) {
                    self.ctx.set_status(format!("Failed to open audio: {e}"));
                }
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
    async_tx: mpsc::Sender<AsyncTaskResult>,
    async_rx: mpsc::Receiver<AsyncTaskResult>,
}

impl AegisubApp {
    /// Create a new `AegisubApp` from `eframe::CreationContext`, installing CJK fallback fonts.
    pub fn new(cc: &eframe::CreationContext<'_>, initial_file: Option<PathBuf>) -> Self {
        install_cjk_fallback_fonts(&cc.egui_ctx);
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("failed to create tokio runtime");
        let (async_tx, async_rx) = mpsc::channel();
        let state = AegisubAppState::new(initial_file);
        Self {
            state,
            rt,
            async_tx,
            async_rx,
        }
    }
}

/// Install a system CJK fallback font (if discovered via `FontFileLister`) into `egui` so
/// Chinese, Japanese, and Korean subtitles render cleanly out-of-the-box on Windows, macOS,
/// Linux, and Android.
pub fn install_cjk_fallback_fonts(egui_ctx: &egui::Context) {
    let preferred = [
        "Microsoft YaHei",
        "Noto Sans CJK SC",
        "Noto Sans SC",
        "Noto Sans CJK JP",
        "PingFang SC",
        "Hiragino Sans",
        "Source Han Sans",
        "WenQuanYi Micro Hei",
        "Droid Sans Fallback",
        "SimHei",
        "Meiryo",
        "Malgun Gothic",
    ];
    let lister = FontFileLister::new();
    let discovered = lister.list_fonts();

    let mut chosen_path: Option<PathBuf> = None;
    for target in preferred {
        if let Some(info) = discovered
            .iter()
            .find(|f| !f.bold && !f.italic && f.family.eq_ignore_ascii_case(target))
            .or_else(|| {
                discovered
                    .iter()
                    .find(|f| f.family.to_ascii_lowercase().contains(&target.to_ascii_lowercase()))
            })
        {
            chosen_path = Some(info.path.clone());
            break;
        }
    }

    if let Some(path) = chosen_path {
        if let Ok(bytes) = std::fs::read(&path) {
            let mut fonts = FontDefinitions::default();
            let name = "aegisub_cjk_fallback".to_string();
            fonts
                .font_data
                .insert(name.clone(), egui::FontData::from_owned(bytes).into());
            fonts
                .families
                .entry(FontFamily::Proportional)
                .or_default()
                .push(name.clone());
            fonts
                .families
                .entry(FontFamily::Monospace)
                .or_default()
                .push(name);
            egui_ctx.set_fonts(fonts);
        }
    }
}

impl eframe::App for AegisubApp {
    fn update(&mut self, egui_ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // 1. Drain async AI worker results
        while let Ok(res) = self.async_rx.try_recv() {
            self.state
                .dialogs
                .sgmy
                .apply_async_result(res, &mut self.state.ctx);
        }

        // 2. Drain Collab UI events
        while let Ok(ev) = self.state.collab_ui_rx.try_recv() {
            match ev {
                CollabUiEvent::StatusNotice(msg) | CollabUiEvent::Error(msg) => {
                    self.state.ctx.set_status(msg);
                }
                _ => {}
            }
        }

        // 3. Handle Drag-and-Drop files
        let dropped = egui_ctx.input(|i| i.raw.dropped_files.clone());
        for f in dropped {
            if let Some(path) = f.path {
                self.state.handle_dropped_path(&path);
            }
        }

        // 4. Dispatch global keyboard shortcuts (when no text widget has focus)
        if !egui_ctx.wants_keyboard_input() {
            if let Some(key_str) = capture_egui_hotkey(egui_ctx) {
                let cmd_opt = self
                    .state
                    .ctx
                    .hotkeys
                    .scan("Subtitle Grid", &key_str, true)
                    .map(String::from);
                if let Some(cmd) = cmd_opt {
                    self.state.execute_command(&cmd);
                }
            }
        }

        let screen_w = egui_ctx.screen_rect().width();
        let mobile = self.state.is_mobile_layout(screen_w);
        let mut pending_cmd: Option<String> = None;

        // 5. Top Menu Bar (driven by MenuConfig::load_default())
        egui::TopBottomPanel::top("aegisub_menu_bar").show(egui_ctx, |ui| {
            egui::menu::bar(ui, |ui| {
                let main_entries = self
                    .state
                    .menus
                    .get("main")
                    .map(|s| s.to_vec())
                    .unwrap_or_default();
                for entry in &main_entries {
                    match entry {
                        MenuEntry::Submenu { submenu, text, .. } => {
                            let label = strip_mnemonic(text);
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
                            let label = strip_mnemonic(text);
                            ui.menu_button(label, |ui| {
                                if ui.button("Automation...").clicked() {
                                    pending_cmd = Some("am/meta".to_string());
                                    ui.close_menu();
                                }
                                if ui.button("Reload Autoload Scripts").clicked() {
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
                                                egui::Button::new(cmd.display_name(&self.state.ctx)),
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
            });
        });

        // 6. Main Toolbar (driven by ToolbarConfig::load_default(), hidden when toggled off)
        if self.state.ctx.show_toolbar && !mobile {
            egui::TopBottomPanel::top("aegisub_main_toolbar").show(egui_ctx, |ui| {
                ui.horizontal_wrapped(|ui| {
                    let items = self
                        .state
                        .toolbars
                        .get("main")
                        .map(|s| s.to_vec())
                        .unwrap_or_default();
                    for cmd_name in &items {
                        if cmd_name.is_empty() {
                            ui.separator();
                            continue;
                        }
                        if let Some(cmd) = self.state.registry.get(cmd_name) {
                            let enabled = !cmd.flags().contains(CommandFlags::VALIDATE)
                                || cmd.validate(&self.state.ctx);
                            let short_lbl = toolbar_short_label(cmd_name, &cmd.display_name(&self.state.ctx));
                            let active = (cmd.flags().contains(CommandFlags::TOGGLE)
                                || cmd.flags().contains(CommandFlags::RADIO))
                                && cmd.is_active(&self.state.ctx);
                            let resp = if active {
                                ui.add_enabled(enabled, egui::SelectableLabel::new(true, short_lbl))
                            } else {
                                ui.add_enabled(enabled, egui::Button::new(short_lbl).small())
                            };
                            if resp.on_hover_text(cmd.help(&self.state.ctx)).clicked() {
                                pending_cmd = Some(cmd_name.clone());
                            }
                        }
                    }
                });
            });
        }

        // 7. Adaptive Mobile / Android Touch Tab Bar
        if mobile {
            egui::TopBottomPanel::top("aegisub_mobile_tabs").show(egui_ctx, |ui| {
                ui.horizontal(|ui| {
                    let tab_w = (ui.available_width() / 5.0 - 6.0).max(54.0);
                    for tab in MobileTab::ALL {
                        let sel = self.state.mobile_tab == tab;
                        if ui
                            .add_sized(
                                egui::vec2(tab_w, 34.0),
                                egui::SelectableLabel::new(sel, RichText::new(tab.label()).strong()),
                            )
                            .clicked()
                        {
                            self.state.mobile_tab = tab;
                        }
                    }
                });
            });
        }

        // 8. 3-Pane Status Bar
        egui::TopBottomPanel::bottom("aegisub_status_bar").show(egui_ctx, |ui| {
            ui.horizontal(|ui| {
                // Pane 1: Status message
                let status = if self.state.ctx.status_message.is_empty() {
                    "Ready".to_string()
                } else {
                    self.state.ctx.status_message.clone()
                };
                ui.label(RichText::new(status).small());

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
                        "Video: {}/{}",
                        self.state.ctx.video.frame_n(),
                        self.state.ctx.video.frame_count()
                    )
                } else {
                    "Video: None".to_string()
                };
                let audio_info = if self.state.ctx.audio.provider().is_some() {
                    format!(
                        "Audio: {:.1}s",
                        self.state.ctx.audio.duration_ms() as f64 / 1000.0
                    )
                } else {
                    "Audio: None".to_string()
                };
                ui.label(
                    RichText::new(format!(
                        "Line {line_num}/{total_lines}  |  {video_info}  |  {audio_info}"
                    ))
                    .monospace()
                    .small(),
                );

                // Pane 3: Clickable Collab Status Badge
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
                        ("○ Collab: Offline".to_string(), Color32::GRAY)
                    };
                    if ui
                        .small_button(RichText::new(badge_txt).color(badge_col))
                        .clicked()
                    {
                        self.state.dialogs.sgmy.collab_panel_open = true;
                    }
                });
            });
        });

        // 9. Central Responsive Body
        egui::CentralPanel::default().show(egui_ctx, |ui| {
            if mobile {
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
                        if let Some(cmd) =
                            show_edit_box(ui, &mut self.state.ctx, &mut self.state.edit_state, true)
                        {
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
                            true,
                        ) {
                            pending_cmd = Some(cmd);
                        }
                    }
                    MobileTab::Audio => {
                        if let Some(cmd) =
                            show_audio_box(ui, &mut self.state.ctx, &mut self.state.audio_state, true)
                        {
                            pending_cmd = Some(cmd);
                        }
                    }
                    MobileTab::Tools => {
                        show_mobile_tools_tab(ui, &mut pending_cmd);
                    }
                }
            } else {
                // Classic Desktop 4-Quadrant Layout respecting DisplayMode
                let mode = self.state.ctx.display_mode;
                let avail_h = ui.available_height();
                let top_h = match mode {
                    DisplayMode::SubsOnly => (avail_h * 0.30).clamp(165.0, 260.0),
                    DisplayMode::VideoSubs | DisplayMode::AudioSubs | DisplayMode::Full => {
                        (avail_h * 0.52).clamp(260.0, 520.0)
                    }
                };

                ui.allocate_ui(egui::vec2(ui.available_width(), top_h), |ui| {
                    match mode {
                        DisplayMode::SubsOnly => {
                            if let Some(cmd) = show_edit_box(
                                ui,
                                &mut self.state.ctx,
                                &mut self.state.edit_state,
                                false,
                            ) {
                                pending_cmd = Some(cmd);
                            }
                        }
                        DisplayMode::AudioSubs => {
                            if let Some(cmd) = show_audio_box(
                                ui,
                                &mut self.state.ctx,
                                &mut self.state.audio_state,
                                false,
                            ) {
                                pending_cmd = Some(cmd);
                            }
                            ui.separator();
                            if let Some(cmd) = show_edit_box(
                                ui,
                                &mut self.state.ctx,
                                &mut self.state.edit_state,
                                false,
                            ) {
                                pending_cmd = Some(cmd);
                            }
                        }
                        DisplayMode::VideoSubs => {
                            ui.columns(2, |cols| {
                                if let Some(cmd) = show_video_box(
                                    &mut cols[0],
                                    &mut self.state.ctx,
                                    &self.state.registry,
                                    &self.state.menus,
                                    &mut self.state.video_state,
                                    false,
                                ) {
                                    pending_cmd = Some(cmd);
                                }
                                if let Some(cmd) = show_edit_box(
                                    &mut cols[1],
                                    &mut self.state.ctx,
                                    &mut self.state.edit_state,
                                    false,
                                ) {
                                    pending_cmd = Some(cmd);
                                }
                            });
                        }
                        DisplayMode::Full => {
                            ui.columns(2, |cols| {
                                if let Some(cmd) = show_video_box(
                                    &mut cols[0],
                                    &mut self.state.ctx,
                                    &self.state.registry,
                                    &self.state.menus,
                                    &mut self.state.video_state,
                                    false,
                                ) {
                                    pending_cmd = Some(cmd);
                                }
                                if let Some(cmd) = show_audio_box(
                                    &mut cols[1],
                                    &mut self.state.ctx,
                                    &mut self.state.audio_state,
                                    false,
                                ) {
                                    pending_cmd = Some(cmd);
                                }
                                cols[1].separator();
                                if let Some(cmd) = show_edit_box(
                                    &mut cols[1],
                                    &mut self.state.ctx,
                                    &mut self.state.edit_state,
                                    false,
                                ) {
                                    pending_cmd = Some(cmd);
                                }
                            });
                        }
                    }
                });

                ui.separator();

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

        // Handle Edit Style button triggered from SubsEditBox
        if let Some(sname) = self.state.edit_state.edit_style_requested.take() {
            self.state
                .dialogs
                .standard
                .open_style_editor(&self.state.ctx, &sname);
        }

        // Execute triggered command & drain queued DialogRequests
        if let Some(cmd) = pending_cmd {
            self.state.execute_command(&cmd);
        }
        self.state.drain_pending_dialogs(Some(egui_ctx), true);

        // 10. Render all open dialogs (Standard, SGMY, Preferences, Cross-Platform File Modal)
        show_standard_dialogs(
            egui_ctx,
            &mut self.state.ctx,
            &mut self.state.registry,
            &mut self.state.dialogs.standard,
        );
        show_sgmy_dialogs(
            egui_ctx,
            &mut self.state.ctx,
            &mut self.state.collab,
            &mut self.state.bridge_server,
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
        show_file_path_modal(egui_ctx, &mut self.state.ctx, &mut self.state.dialogs.file_modal);
    }
}

fn render_menu_by_name(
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
                    let label = strip_mnemonic(&raw);
                    let active = (cmd.flags().contains(CommandFlags::TOGGLE)
                        || cmd.flags().contains(CommandFlags::RADIO))
                        && cmd.is_active(ctx);
                    let mut display = if active {
                        format!("✓ {label}")
                    } else {
                        label
                    };
                    if let Some(hk) = ctx.hotkeys.get_hotkey("Default", command) {
                        display.push_str(&format!("   [{hk}]"));
                    }
                    if ui
                        .add_enabled(enabled, egui::Button::new(display))
                        .clicked()
                    {
                        *triggered_cmd = Some(command.clone());
                        ui.close_menu();
                    }
                }
            }
            MenuEntry::Submenu { submenu, text, .. } => {
                let label = strip_mnemonic(text);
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
                        ui.add_enabled(false, egui::Button::new("(Empty)"));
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
        ui.heading("Quick Actions & SGMY Tools");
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
                    ("Music Lyrics Scroll", "tool/lyrics/scroll"),
                    ("Fix Common Errors", "tool/fix_common_errors"),
                    ("Stitch Timings", "tool/stitch"),
                    ("Check Style Overlaps", "tool/overlap_check"),
                    ("Subtitle Text Cleanup", "tool/text_cleanup"),
                    ("Chinese S2T / T2S", "tool/chinese_convert"),
                    ("Paired Punctuation Check", "tool/pair_check"),
                    ("Japanese Furigana", "tool/furigana"),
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
            ui.label(RichText::new(*title).strong());
            ui.horizontal_wrapped(|ui| {
                for &(label, cmd) in *buttons {
                    if ui
                        .add_sized(egui::vec2(148.0, 36.0), egui::Button::new(label))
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
                ui.label("Path:");
                ui.text_edit_singleline(&mut st.path_buf);
            });
            if st.kind == Some(FilePathModalKind::OpenSubtitlesCharset) {
                ui.horizontal(|ui| {
                    ui.label("Charset:");
                    ui.text_edit_singleline(&mut st.charset_buf);
                });
            }
            ui.separator();
            if ui.button("OK").clicked() {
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
                }
                FilePathModalKind::OpenAudio => {
                    if let Err(e) = ctx.load_audio(&p.to_string_lossy()) {
                        ctx.set_status(format!("Audio error: {e}"));
                    }
                }
                FilePathModalKind::SaveAudioClip => {
                    if let Some(prov) = ctx.audio.provider() {
                        let r = ctx.active_audio_primary_range();
                        let _ = save_audio_clip(prov.as_ref(), &p, r.begin() as i64, r.end() as i64);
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
                    ctx.set_status(format!("Timecodes path: {}", p.display()));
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

fn capture_egui_hotkey(egui_ctx: &egui::Context) -> Option<String> {
    egui_ctx.input(|i| {
        let mut prefix = String::new();
        if i.modifiers.ctrl || i.modifiers.command {
            prefix.push_str("Ctrl-");
        }
        if i.modifiers.alt {
            prefix.push_str("Alt-");
        }
        if i.modifiers.shift {
            prefix.push_str("Shift-");
        }
        let checks: &[(egui::Key, &str)] = &[
            (egui::Key::Z, "Z"),
            (egui::Key::Y, "Y"),
            (egui::Key::S, "S"),
            (egui::Key::O, "O"),
            (egui::Key::N, "N"),
            (egui::Key::F, "F"),
            (egui::Key::H, "H"),
            (egui::Key::I, "I"),
            (egui::Key::D, "D"),
            (egui::Key::G, "G"),
            (egui::Key::Delete, "Delete"),
            (egui::Key::ArrowLeft, "Left"),
            (egui::Key::ArrowRight, "Right"),
            (egui::Key::ArrowUp, "Up"),
            (egui::Key::ArrowDown, "Down"),
            (egui::Key::Space, "Space"),
        ];
        for &(key, name) in checks {
            if i.key_pressed(key) && (!prefix.is_empty() || matches!(key, egui::Key::Delete)) {
                return Some(format!("{prefix}{name}"));
            }
        }
        None
    })
}
