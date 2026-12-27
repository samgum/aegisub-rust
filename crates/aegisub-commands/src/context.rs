//! Live application state (`AppContext`), view/tag enums, and UI dialog request queue.
//!
//! Bridges all domain crates (`aegisub-core`, `aegisub-ass`, `aegisub-formats`, `aegisub-audio`,
//! `aegisub-video`, `aegisub-render`, `aegisub-automation`) for both GUI (`egui`) and CLI/tests.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use aegisub_ass::{
    AssExportFilterRegistry, AssFile, CommitType, SearchReplaceEngine, SelectionController,
    SubsController,
};
use aegisub_audio::{
    open_audio_provider, open_default_audio_player, AudioController, AudioPlayer, AudioProvider,
    DialogueTimingController, DialogueTimingLine, KaraokeTimingController, PullAudioPlayer,
    TimeRange,
};
use aegisub_automation::{
    AutomationHost, ConfigDialogSpec, DefaultAutomationHost, DialogResponse, ScriptManager,
    VideoSize,
};
use aegisub_core::{
    keyframe, Framerate, HotkeyMap, Karaoke, MruManager, OptionValue, Options, PathManager,
    TimeMode,
};
use aegisub_formats::FormatRegistry;
use aegisub_render::{
    OverflowConfig, OverflowMode, PureRustSubtitlesProvider, SubtitleOverflowChecker,
    SubtitlesProvider,
};
use aegisub_video::{
    DummyVideoProvider, Vector2D, VideoController, VideoProvider, VisualToolKind, VisualToolState,
    Yuv4MpegVideoProvider,
};
use serde::{Deserialize, Serialize};

use crate::resources::{
    apply_hotkey_migrations, DEFAULT_CONFIG_JSON, DEFAULT_HOTKEY_JSON, DEFAULT_MRU_JSON,
};
use crate::{CommandError, Result};

/// Main window layout view mode matching upstream `FrameMain::SetDisplayMode`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum DisplayMode {
    /// Subtitles grid and edit box only.
    #[default]
    SubsOnly,
    /// Video display + subtitles grid.
    VideoSubs,
    /// Audio display + subtitles grid.
    AudioSubs,
    /// Video + audio + subtitles grid (full 4-quadrant layout).
    Full,
}

impl DisplayMode {
    #[inline]
    pub const fn shows_video(self) -> bool {
        matches!(self, Self::VideoSubs | Self::Full)
    }

    #[inline]
    pub const fn shows_audio(self) -> bool {
        matches!(self, Self::AudioSubs | Self::Full)
    }

    /// Construct from `(video_shown, audio_shown)` flags.
    #[inline]
    pub const fn from_flags(video: bool, audio: bool) -> Self {
        match (video, audio) {
            (false, false) => Self::SubsOnly,
            (true, false) => Self::VideoSubs,
            (false, true) => Self::AudioSubs,
            (true, true) => Self::Full,
        }
    }
}

/// Subtitle grid ASS override tag visibility mode (`Subtitle/Grid/Hide Overrides`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[repr(u8)]
pub enum TagHideMode {
    /// Mode 0: Show full ASS override tags.
    Show = 0,
    /// Mode 1: Replace override blocks with simplified placeholder (`☀`).
    #[default]
    Simplify = 1,
    /// Mode 2: Hide override tags completely.
    Hide = 2,
}

impl TagHideMode {
    pub const fn from_i64(val: i64) -> Self {
        match val {
            0 => Self::Show,
            2 => Self::Hide,
            _ => Self::Simplify,
        }
    }

    pub const fn as_i64(self) -> i64 {
        self as i64
    }

    pub const fn cycle(self) -> Self {
        match self {
            Self::Show => Self::Simplify,
            Self::Simplify => Self::Hide,
            Self::Hide => Self::Show,
        }
    }
}

/// Target alignment when scrolling the audio display to the active selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum AudioScrollTarget {
    Center,
    Start,
    End,
}

/// Every UI dialog, modal picker, window action, or external action a command can request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum DialogRequest {
    About,
    Preferences,
    Language,
    Log,
    Updates,
    OpenSubtitles,
    OpenSubtitlesCharset,
    SaveSubtitlesAs,
    OpenAutosave,
    Properties,
    Attachments,
    Spellchecker,
    FindReplace { replace: bool },
    OpenVideo,
    DummyVideo,
    VideoDetails,
    JumpTo,
    OpenAudio,
    SaveAudioClip,
    OpenKeyframes,
    SaveKeyframes,
    OpenTimecodes,
    SaveTimecodes,
    AutomationManager,
    Export,
    FontsCollector,
    SelectLines,
    ResampleResolution,
    StyleManager,
    StylingAssistant,
    TimingPostProcessor,
    KanjiTimer,
    TranslationAssistant,
    ShiftTimes,
    PasteOver,
    /// Color picker for ASS color channel: `1`=primary, `2`=secondary, `3`=outline, `4`=shadow.
    ColorPicker { target: u8 },
    FontPicker,
    LyricsScroll,
    LrcTtmlEditor,
    FixCommonErrors,
    StitchTimings,
    StyleOverlapCheck,
    TextCleanup,
    ChineseConvert,
    PairCheck,
    Furigana,
    AiAnalysisSettings,
    AiAnalysis,
    AiTranslate,
    AiReview,
    AiTiming,
    ControlBridge,
    CollabHost,
    CollabJoin,
    CollabPanel,
    CollabSaveCopy,
    CustomAspectRatio,
    OpenUrl(String),
    NewWindow,
    Exit,
    DetachedVideoToggle,
    CloseWindow,
    MinimizeWindow,
    MaximizeWindow,
    BringAllToFront,
    HideApp,
    HideOthers,
    ShowAllApps,
    FocusVideoSeek,
    SaveFrameSnapshot { raw: bool, subs_only: bool },
    CopyFrameToClipboard { raw: bool, subs_only: bool },
    StylingAssistantAction { commit_and_next: bool },
    TranslationAssistantAction(TranslationAssistantOp),
}

/// Sub-actions triggered by keyboard shortcuts while Translation Assistant is active.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TranslationAssistantOp {
    CommitNext,
    Preview,
    Next,
    Prev,
    InsertOriginal,
}

/// Available subtitle renderer provider names cycled by `video/subtitles_provider/cycle`.
pub const SUBTITLES_PROVIDERS: [&str; 2] = ["PureRust (tiny-skia)", "libass"];

/// Live central application context shared by commands, GUI panels, CLI, and automation.
pub struct AppContext {
    pub subs: SubsController,
    pub selection: SelectionController,
    pub video: VideoController,
    pub audio: AudioController,
    use_audio_device: bool,
    backup_on_open: bool,
    pub audio_dialogue_timing: DialogueTimingController,
    pub audio_karaoke_timing: KaraokeTimingController,
    pub visual_tool: VisualToolState,
    pub subs_provider: PureRustSubtitlesProvider,
    pub overflow_checker: SubtitleOverflowChecker,
    pub automation: ScriptManager,
    pub options: Options,
    pub hotkeys: HotkeyMap,
    pub mru: MruManager,
    pub paths: PathManager,
    pub format_registry: FormatRegistry,
    pub export_filters: AssExportFilterRegistry,
    pub search_engine: SearchReplaceEngine,

    pub display_mode: DisplayMode,
    pub tag_hide_mode: TagHideMode,
    pub show_toolbar: bool,
    pub karaoke_mode: bool,
    pub audio_spectrum_mode: bool,
    pub audio_autocommit: bool,
    pub audio_autonext: bool,
    pub audio_autoscroll: bool,
    pub audio_vertical_link: bool,
    pub video_detached: bool,
    pub video_overscan: bool,
    pub video_autoscroll: bool,
    pub global_hotkeys: bool,

    pub clipboard_text: String,
    pub status_message: String,
    pub pending_dialogs: Vec<DialogRequest>,
    pub keyframes: Vec<i32>,
    pub timecodes: Option<Framerate>,
    pub collab_active: bool,

    pub edit_cursor_pos: usize,
    pub edit_sel_start: usize,
    pub edit_sel_end: usize,
    pub original_text: String,

    pub video_path: Option<PathBuf>,
    pub audio_path: Option<PathBuf>,
    pub keyframes_from_file: bool,
    pub timecodes_from_file: bool,
    pub audio_scroll_offset_px: i32,
    pub audio_scroll_request: Option<AudioScrollTarget>,
    pub video_mouse_coords: Vector2D,
    pub collab_voice_url: Option<String>,
    pub collab_locked_lines: BTreeSet<usize>,
    pub styling_assistant_open: bool,
    pub translation_assistant_open: bool,
    pub active_subs_provider_name: String,
    pub window_maximized: bool,
    pub window_minimized: bool,
}

impl Default for AppContext {
    fn default() -> Self {
        Self::new()
    }
}

impl AppContext {
    /// Construct a full [`AppContext`] initialized with embedded upstream defaults,
    /// bundled Automation 4 scripts, hotkey migrations, and system fonts.
    pub fn new() -> Self {
        Self::build(true, true)
    }

    /// Headless tests and CLI calls use a pull player without opening the
    /// system audio device or scanning installed fonts.
    pub fn new_headless() -> Self {
        Self::build(false, true)
    }

    fn build(use_system_services: bool, load_bundled_automation: bool) -> Self {
        let mut options = Options::load_defaults(None, DEFAULT_CONFIG_JSON).unwrap_or_default();
        let mut hotkeys = HotkeyMap::from_json(DEFAULT_HOTKEY_JSON).unwrap_or_default();
        apply_hotkey_migrations(&mut hotkeys, &mut options);

        let mru = MruManager::load(None, DEFAULT_MRU_JSON, Some(&options)).unwrap_or_default();
        let paths = PathManager::new();

        let subs = SubsController::default();
        let mut selection = SelectionController::new();
        if !subs.file().events.is_empty() {
            let mut sel = BTreeSet::new();
            sel.insert(0);
            selection.set_selection(sel, Some(0));
        }

        let original_text = subs
            .file()
            .events
            .first()
            .map(|e| e.text.clone())
            .unwrap_or_default();

        let tag_hide_mode = TagHideMode::from_i64(
            options
                .get_int("Subtitle/Grid/Hide Overrides")
                .unwrap_or(1),
        );
        let show_toolbar = options.get_bool("App/Show Toolbar").unwrap_or(true);
        let audio_spectrum_mode = options.get_bool("Audio/Spectrum").unwrap_or(true);
        let audio_autocommit = options.get_bool("Audio/Auto/Commit").unwrap_or(false);
        let audio_autonext = options.get_bool("Audio/Next Line on Commit").unwrap_or(true);
        let audio_autoscroll = options.get_bool("Audio/Auto/Scroll").unwrap_or(true);
        let audio_vertical_link = options.get_bool("Audio/Link").unwrap_or(true);
        let video_overscan = options.get_bool("Video/Overscan Mask").unwrap_or(false);
        let video_autoscroll = options.get_bool("Video/Subtitle Sync").unwrap_or(true);
        let global_hotkeys = options
            .get_bool("Audio/Medusa Timing Hotkeys")
            .unwrap_or(false);
        let prefer_libass = use_system_services
            && options.get_string("Subtitle/Provider").is_ok_and(|name| name == SUBTITLES_PROVIDERS[1]);

        let overflow_cfg = OverflowConfig {
            enabled: options
                .get_bool("Subtitle/Overflow Highlight/Enabled")
                .unwrap_or(true),
            mode: if options
                .get_int("Subtitle/Overflow Highlight/Mode")
                .unwrap_or(0)
                == 1
            {
                OverflowMode::CharacterLimit
            } else {
                OverflowMode::RenderedWidth
            },
            character_limit: options
                .get_int("Subtitle/Overflow Highlight/Character Limit")
                .unwrap_or(40)
                .max(1) as usize,
        };

        let mut subs_provider = if use_system_services {
            PureRustSubtitlesProvider::new()
        } else {
            PureRustSubtitlesProvider::without_system_fonts()
        };
        subs_provider.load_subtitles(subs.file(), None);

        if prefer_libass {
            subs_provider.set_libass_enabled(true, subs.file());
        }
        let active_subs_provider_name = SUBTITLES_PROVIDERS[usize::from(subs_provider.using_libass())].to_owned();
        options.insert("Subtitle/Provider", OptionValue::String(active_subs_provider_name.clone()));

        let automation = if load_bundled_automation {
            ScriptManager::with_bundled_defaults(Vec::new())
        } else {
            ScriptManager::new(Vec::new())
        };

        let mut audio_dialogue_timing = DialogueTimingController::new();
        let lead_in = options.get_int("Audio/Lead/IN").unwrap_or(100) as i32;
        let lead_out = options.get_int("Audio/Lead/OUT").unwrap_or(350) as i32;
        audio_dialogue_timing.set_lead_times(lead_in, lead_out);

        let mut audio_karaoke_timing = KaraokeTimingController::new(0, 5000, Karaoke::new());
        audio_karaoke_timing.set_lead_times(lead_in, lead_out);

        let mut video = VideoController::new();
        let fast_jump = options
            .get_int("Video/Slider/Fast Jump Step")
            .unwrap_or(10)
            .max(1) as i32;
        video.set_large_jump_frames(fast_jump);
        video.set_overscan_mask(video_overscan);

        let mut audio = AudioController::new();
        let init_speed = options.get_int("Audio/Playback Speed").unwrap_or(100) as f64 / 100.0;
        audio.set_playback_speed(init_speed);

        let (sw, sh) = subs.file().get_resolution();
        let res_vec = Vector2D::new(sw.max(1) as f32, sh.max(1) as f32);

        let mut ctx = Self {
            subs,
            selection,
            video,
            audio,
            use_audio_device: use_system_services,
            backup_on_open: use_system_services,
            audio_dialogue_timing,
            audio_karaoke_timing,
            visual_tool: VisualToolState::new(VisualToolKind::Cross, res_vec, res_vec),
            subs_provider,
            overflow_checker: SubtitleOverflowChecker::new(overflow_cfg),
            automation,
            options,
            hotkeys,
            mru,
            paths,
            format_registry: FormatRegistry::new(),
            export_filters: AssExportFilterRegistry::with_builtins(),
            search_engine: SearchReplaceEngine::default(),

            display_mode: DisplayMode::SubsOnly,
            tag_hide_mode,
            show_toolbar,
            karaoke_mode: false,
            audio_spectrum_mode,
            audio_autocommit,
            audio_autonext,
            audio_autoscroll,
            audio_vertical_link,
            video_detached: false,
            video_overscan,
            video_autoscroll,
            global_hotkeys,

            clipboard_text: String::new(),
            status_message: String::new(),
            pending_dialogs: Vec::new(),
            keyframes: Vec::new(),
            timecodes: None,
            collab_active: false,

            edit_cursor_pos: 0,
            edit_sel_start: 0,
            edit_sel_end: 0,
            original_text,

            video_path: None,
            audio_path: None,
            keyframes_from_file: false,
            timecodes_from_file: false,
            audio_scroll_offset_px: 0,
            audio_scroll_request: None,
            video_mouse_coords: Vector2D::ZERO,
            collab_voice_url: None,
            collab_locked_lines: BTreeSet::new(),
            styling_assistant_open: false,
            translation_assistant_open: false,
            active_subs_provider_name,
            window_maximized: false,
            window_minimized: false,
        };
        ctx.sync_audio_timing_from_selection();
        ctx
    }

    // ------------------------------------------------------------------------
    // Dialog & Status Helpers
    // ------------------------------------------------------------------------

    /// Enqueue a UI dialog or modal request to be processed by the host frontend.
    pub fn push_dialog(&mut self, req: DialogRequest) {
        self.pending_dialogs.push(req);
    }

    /// Drain all queued dialog requests.
    pub fn take_dialogs(&mut self) -> Vec<DialogRequest> {
        std::mem::take(&mut self.pending_dialogs)
    }

    /// Update the status bar message.
    pub fn set_status(&mut self, msg: impl Into<String>) {
        self.status_message = msg.into();
    }

    /// Return the configured default subtitle duration in milliseconds (`Timing/Default Duration`).
    pub fn default_duration_ms(&self) -> i32 {
        self.options
            .get_int("Timing/Default Duration")
            .unwrap_or(3000)
            .max(0) as i32
    }

    /// Sync the boolean option key with an in-memory field.
    pub fn set_bool_option(&mut self, key: &str, value: bool) {
        self.options.insert(key, OptionValue::Bool(value));
    }

    /// Sync an integer option key.
    pub fn set_int_option(&mut self, key: &str, value: i64) {
        self.options.insert(key, OptionValue::Int(value));
    }

    /// Sync a string option key.
    pub fn set_string_option(&mut self, key: &str, value: impl Into<String>) {
        self.options
            .insert(key, OptionValue::String(value.into()));
    }

    // ------------------------------------------------------------------------
    // Subtitle File Operations (via FormatRegistry)
    // ------------------------------------------------------------------------

    /// Active framerate (explicit timecodes file > video framerate > default 24000/1001).
    pub fn active_framerate(&self) -> Framerate {
        if let Some(ref tc) = self.timecodes {
            if tc.is_loaded() {
                return tc.clone();
            }
        }
        if self.video.is_loaded() && self.video.timecodes().is_loaded() {
            return self.video.timecodes().clone();
        }
        Framerate::from_fps(24000.0 / 1001.0).unwrap_or_default()
    }

    /// Create a fresh default subtitle script, clearing filename and resetting selection.
    pub fn new_subtitles(&mut self) {
        let mut file = AssFile::new();
        let (w, h) = if self.video.is_loaded() {
            let (vw, vh) = self.video.display_resolution();
            (vw as i32, vh as i32)
        } else {
            (
                self.options
                    .get_int("Subtitle/Default Resolution/Width")
                    .unwrap_or(1280) as i32,
                self.options
                    .get_int("Subtitle/Default Resolution/Height")
                    .unwrap_or(720) as i32,
            )
        };
        file.load_default_with_resolution(true, Some((w.max(1), h.max(1))));
        self.subs.reset(file, None);
        let mut sel = BTreeSet::new();
        sel.insert(0);
        self.selection.set_selection(sel, Some(0));
        self.original_text.clear();
        self.edit_cursor_pos = 0;
        self.edit_sel_start = 0;
        self.edit_sel_end = 0;
        self.sync_subtitles_provider();
        self.sync_audio_timing_from_selection();
        self.set_status("Created new subtitles");
    }

    /// Load a subtitle file from disk using [`FormatRegistry`], updating MRU, `?script`,
    /// renderer, selection, and audio timing controllers.
    pub fn load_subtitles(&mut self, path: &Path, encoding: Option<&str>) -> Result<()> {
        let reader = self.format_registry.get_reader(path, encoding)?;
        let mut file = AssFile::new();
        file.load_default(false);
        let fps = self.active_framerate();
        reader.read_file(&mut file, path, &fps, encoding)?;
        if file.events.is_empty() {
            file.events.push(aegisub_ass::AssDialogue::new());
        }
        file.reindex_rows();

        let active_row = (file.properties.active_row.max(0) as usize)
            .min(file.events.len().saturating_sub(1));

        let backup_error = if self.backup_on_open
            && self.options.get_bool("App/Auto/Backup").unwrap_or(true)
            && self.format_registry.get_writer(path).is_ok_and(|w| w.can_save(&file)) {
            self.backup_original(path).err()
        } else { None };
        self.subs.reset(file, Some(path.to_path_buf()));
        let mut sel = BTreeSet::new();
        sel.insert(active_row);
        self.selection.set_selection(sel, Some(active_row));

        let _ = self.paths.set_token("?script", path);
        let _ = self.mru.add("Subtitle", path.to_string_lossy().into_owned());
        self.refresh_original_text();
        self.sync_subtitles_provider();
        self.sync_audio_timing_from_selection();
        if let Some(error)=backup_error {
            self.set_status(format!("Loaded {}. Backup failed: {error}",path.display()));
        } else {
            self.set_status(format!("Loaded subtitles: {}", path.display()));
        }
        Ok(())
    }

    fn backup_original(&self,path:&Path)->std::io::Result<()> {
        use std::fs::{self,OpenOptions};
        let option=self.options.get_string("Path/Auto/Backup").unwrap_or("?state/autoback");
        let dir=if option.is_empty() {path.parent().unwrap_or(Path::new(".")).to_path_buf()} else { self.paths.decode(option) };
        if path.parent()==Some(dir.as_path()) && path.file_stem().is_some_and(|x|x.to_string_lossy().ends_with(".ORIGINAL")) {return Ok(());}
        fs::create_dir_all(&dir)?;
        let mut name=path.file_stem().unwrap_or_default().to_owned();
        name.push(".ORIGINAL");
        if let Some(ext)=path.extension(){name.push(".");name.push(ext);}
        let target=dir.join(name);
        let mut source=fs::File::open(path)?;
        let mut copy=match OpenOptions::new().write(true).create_new(true).open(&target) {
            Ok(f)=>f,
            Err(e) if e.kind()==std::io::ErrorKind::AlreadyExists=>return Ok(()),
            Err(e)=>return Err(e),
        };
        if let Err(e)=std::io::copy(&mut source,&mut copy).and_then(|_|copy.sync_all()) {
            drop(copy);
            let _=fs::remove_file(target);
            return Err(e);
        }
        Ok(())
    }

    /// Save the current subtitle document to `path` (or the current associated filename)
    /// using [`FormatRegistry`].
    pub fn save_subtitles(&mut self, path_override: Option<&Path>) -> Result<PathBuf> {
        let target = match path_override {
            Some(p) => p.to_path_buf(),
            None => self
                .subs
                .filename()
                .map(Path::to_path_buf)
                .ok_or_else(|| CommandError::Execution("No subtitle filename set".into()))?,
        };

        let writer = self.format_registry.get_writer(&target)?;
        let fps = self.active_framerate();
        let charset = self
            .options
            .get_string("App/Save Charset")
            .unwrap_or("UTF-8")
            .to_string();

        // Record active row into project properties before saving
        if let Some(active) = self.selection.active_line_idx {
            self.subs.file_mut().properties.active_row = active as i32;
        }

        writer.write_file(self.subs.file(), &target, &fps, Some(&charset))?;
        self.subs.set_filename(Some(target.clone()));
        self.subs.mark_saved();
        let _ = self.paths.set_token("?script", &target);
        let _ = self
            .mru
            .add("Subtitle", target.to_string_lossy().into_owned());
        self.set_status(format!("Saved subtitles: {}", target.display()));
        Ok(target)
    }

    /// Apply the selected renderer to the current script. Keep the visible
    /// option and cycle command aligned with the backend that actually loaded.
    pub fn select_subtitle_provider(&mut self, name: &str) -> bool {
        let previous = self.subs_provider.using_libass();
        let native = name == SUBTITLES_PROVIDERS[1];
        self.subs_provider.set_libass_enabled(native, self.subs.file());
        let loaded = self.subs_provider.using_libass();
        if previous != loaded {
            self.overflow_checker.invalidate_all();
        }
        let active = SUBTITLES_PROVIDERS[usize::from(loaded)];
        self.active_subs_provider_name = active.to_owned();
        self.set_string_option("Subtitle/Provider", active);
        name == active
    }

    /// Refresh the active subtitle renderer snapshot from `self.subs`.
    pub fn sync_subtitles_provider(&mut self) {
        self.subs_provider.load_subtitles(self.subs.file(), None);
        if self.active_subs_provider_name == SUBTITLES_PROVIDERS[1] && !self.subs_provider.using_libass() {
            self.select_subtitle_provider(SUBTITLES_PROVIDERS[0]);
            self.set_status("libass could not load this script. Using PureRust (tiny-skia).");
        }
        self.overflow_checker.invalidate_all();
    }

    /// Refresh `original_text` from the currently active dialogue line.
    pub fn refresh_original_text(&mut self) {
        self.original_text = self
            .active_line()
            .map(|l| l.text.clone())
            .unwrap_or_default();
    }

    /// Clamp `selection` to valid indices in `self.subs.file().events`.
    pub fn clamp_selection(&mut self) {
        let len = self.subs.file().events.len();
        if len == 0 {
            self.selection.selected_indices.clear();
            self.selection.active_line_idx = None;
            return;
        }
        self.selection.selected_indices.retain(|&idx| idx < len);
        if self.selection.selected_indices.is_empty() {
            self.selection.selected_indices.insert(0);
        }
        match self.selection.active_line_idx {
            Some(idx) if idx < len => {}
            _ => {
                self.selection.active_line_idx =
                    self.selection.selected_indices.iter().next().copied();
            }
        }
    }

    /// Borrow the active dialogue line, if any.
    pub fn active_line(&self) -> Option<&aegisub_ass::AssDialogue> {
        let idx = self.selection.active_line_idx?;
        self.subs.file().events.get(idx)
    }

    /// Mutably borrow the active dialogue line, if any.
    pub fn active_line_mut(&mut self) -> Option<&mut aegisub_ass::AssDialogue> {
        let idx = self.selection.active_line_idx?;
        self.subs.file_mut().events.get_mut(idx)
    }

    // ------------------------------------------------------------------------
    // Video / Audio / Keyframes / Timecodes Loading & Sync
    // ------------------------------------------------------------------------

    /// Attach a [`VideoProvider`], syncing keyframes, timecodes, visual tools, and display mode.
    pub fn attach_video_provider(&mut self, provider: Arc<dyn VideoProvider>, path: Option<PathBuf>) {
        self.video.attach_provider(provider);
        if !self.keyframes_from_file {
            self.keyframes = self.video.keyframes().to_vec();
        } else {
            self.video.set_keyframes(self.keyframes.clone());
        }
        if !self.timecodes_from_file {
            self.timecodes = Some(self.video.timecodes().clone());
        } else if let Some(ref tc) = self.timecodes {
            self.video.set_timecodes(tc.clone());
        }
        self.video_path = path.clone();
        if let Some(ref p) = path {
            let _ = self.paths.set_token("?video", p);
            let _ = self.mru.add("Video", p.to_string_lossy().into_owned());
        }

        let (vw, vh) = self.video.display_resolution();
        let (sw, sh) = self.subs.file().get_resolution();
        self.visual_tool.set_viewport(
            Vector2D::new(vw.max(1) as f32, vh.max(1) as f32),
            Vector2D::ZERO,
            Vector2D::new(vw.max(1) as f32, vh.max(1) as f32),
            Vector2D::new(sw.max(1) as f32, sh.max(1) as f32),
            Vector2D::new(sw.max(1) as f32, sh.max(1) as f32),
        );

        self.update_display_mode_for_media();
        self.sync_audio_keyframes_and_video_pos();
    }

    /// Load a video file or `?dummy:...` URI.
    pub fn load_video(&mut self, spec: &str) -> Result<()> {
        if spec.starts_with("?dummy:") {
            let prov = DummyVideoProvider::from_uri(spec)?;
            self.attach_video_provider(Arc::new(prov), Some(PathBuf::from(spec)));
            self.set_status(format!("Loaded dummy video: {spec}"));
            return Ok(());
        }

        let path = Path::new(spec);
        let is_y4m = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("y4m"));
        if is_y4m {
            let prov = Yuv4MpegVideoProvider::open(path)?;
            self.attach_video_provider(Arc::new(prov), Some(path.to_path_buf()));
            self.set_status(format!("Loaded video: {}", path.display()));
            return Ok(());
        }

        #[cfg(not(target_os = "android"))]
        {
            let cs = self.subs.file().get_ycbcr_matrix();
            let prov = aegisub_video::FfmpegVideoProvider::open(path, cs)?;
            let mb = self.options.get_int("Provider/Video/Cache/Size").unwrap_or(128).clamp(0,4096) as usize;
            let cached = aegisub_video::VideoProviderCache::new(Arc::new(prov), mb);
            self.attach_video_provider(Arc::new(cached), Some(path.to_path_buf()));
            self.set_status(format!("Loaded video: {}", path.display()));
            Ok(())
        }
        #[cfg(target_os = "android")]
        {
            Err(CommandError::Execution(format!(
                "External video decoding on Android requires platform decoder for {}",
                path.display()
            )))
        }
    }

    /// Close the currently loaded video and update display mode.
    pub fn close_video(&mut self) {
        self.video.detach_provider();
        self.video_path = None;
        self.video_detached = false;
        if !self.keyframes_from_file {
            self.keyframes.clear();
        }
        if !self.timecodes_from_file {
            self.timecodes = None;
        }
        self.update_display_mode_for_media();
        self.sync_audio_keyframes_and_video_pos();
        self.set_status("Closed video");
    }

    /// Attach an [`AudioProvider`] with a playback backend (falling back to [`PullAudioPlayer`]
    /// on headless systems where no audio hardware exists).
    pub fn attach_audio_provider(&mut self, provider: Arc<dyn AudioProvider>, path: Option<PathBuf>) {
        let player: Box<dyn AudioPlayer> = if self.use_audio_device {
            open_default_audio_player(Arc::clone(&provider))
                .unwrap_or_else(|_| Box::new(PullAudioPlayer::new(Arc::clone(&provider))))
        } else {
            Box::new(PullAudioPlayer::new(Arc::clone(&provider)))
        };
        self.audio.set_audio(Some(provider), Some(player));
        self.audio_path = path.clone();
        if let Some(ref p) = path {
            if !PathManager::is_dummy_path(p) {
                let _ = self.paths.set_token("?audio", p);
                let _ = self.mru.add("Audio", p.to_string_lossy().into_owned());
            }
        }
        self.update_display_mode_for_media();
        self.sync_audio_timing_from_selection();
        self.sync_audio_keyframes_and_video_pos();
    }

    /// Load an audio file or `dummy-audio:...` URI.
    pub fn load_audio(&mut self, spec: &str) -> Result<()> {
        let provider = open_audio_provider(spec)?;
        self.attach_audio_provider(provider, Some(PathBuf::from(spec)));
        self.set_status(format!("Loaded audio: {spec}"));
        Ok(())
    }

    /// Close the currently loaded audio and update display mode.
    pub fn close_audio(&mut self) {
        self.audio.set_audio(None, None);
        self.audio_path = None;
        self.update_display_mode_for_media();
        self.set_status("Closed audio");
    }

    /// Load a keyframe list from disk and apply it to video & audio controllers.
    pub fn load_keyframes(&mut self, path: &Path) -> Result<()> {
        let kfs = keyframe::load_keyframes(path)?;
        self.keyframes = kfs.clone();
        self.keyframes_from_file = true;
        self.video.set_keyframes(kfs);
        let _ = self
            .mru
            .add("Keyframes", path.to_string_lossy().into_owned());
        self.sync_audio_keyframes_and_video_pos();
        self.set_status(format!("Loaded keyframes: {}", path.display()));
        Ok(())
    }

    /// Discard externally loaded keyframes and revert to video keyframes (if any).
    pub fn close_keyframes(&mut self) {
        self.keyframes_from_file = false;
        self.keyframes = self
            .video
            .async_provider()
            .map(|p| p.provider().keyframes())
            .unwrap_or_default();
        self.video.set_keyframes(self.keyframes.clone());
        self.sync_audio_keyframes_and_video_pos();
        self.set_status("Closed keyframes");
    }

    /// Load a VFR timecode v1/v2 file from disk and apply it to video & audio controllers.
    pub fn load_timecodes(&mut self, path: &Path) -> Result<()> {
        let tc = Framerate::from_file(path)?;
        self.timecodes = Some(tc.clone());
        self.timecodes_from_file = true;
        self.video.set_timecodes(tc);
        let _ = self
            .mru
            .add("Timecodes", path.to_string_lossy().into_owned());
        self.sync_audio_keyframes_and_video_pos();
        self.set_status(format!("Loaded timecodes: {}", path.display()));
        Ok(())
    }

    /// Discard externally loaded timecodes and revert to video CFR/VFR framerate.
    pub fn close_timecodes(&mut self) {
        self.timecodes_from_file = false;
        if let Some(prov) = self.video.async_provider() {
            let fps = prov.provider().fps();
            self.timecodes = Some(fps.clone());
            self.video.set_timecodes(fps);
        } else {
            self.timecodes = None;
            self.video.set_timecodes(Framerate::default());
        }
        self.sync_audio_keyframes_and_video_pos();
        self.set_status("Closed timecodes");
    }

    /// Set display mode respecting media availability (`video` and `audio` flags:
    /// `Some(true)` = show, `Some(false)` = hide, `None` = keep current).
    pub fn set_display_mode(&mut self, video: Option<bool>, audio: Option<bool>) {
        let want_video = video.unwrap_or(self.display_mode.shows_video())
            && self.video.is_loaded()
            && !self.video_detached;
        let want_audio =
            audio.unwrap_or(self.display_mode.shows_audio()) && self.audio.provider().is_some();
        self.display_mode = DisplayMode::from_flags(want_video, want_audio);
    }

    fn update_display_mode_for_media(&mut self) {
        let has_video = self.video.is_loaded() && !self.video_detached;
        let has_audio = self.audio.provider().is_some();
        self.display_mode = DisplayMode::from_flags(has_video, has_audio);
    }

    /// Synchronize [`DialogueTimingController`], [`KaraokeTimingController`], and
    /// [`AudioController::primary_range`] from the current subtitle selection.
    pub fn sync_audio_timing_from_selection(&mut self) {
        self.clamp_selection();
        let events = &self.subs.file().events;
        let active_idx = self.selection.active_line_idx;

        let to_timing_line = |idx: usize, ev: &aegisub_ass::AssDialogue| DialogueTimingLine {
            id: idx,
            start_ms: ev.start.ms(),
            end_ms: ev.end.ms(),
            is_comment: ev.comment,
        };

        let active = active_idx
            .and_then(|idx| events.get(idx).map(|ev| to_timing_line(idx, ev)));
        let selected: Vec<DialogueTimingLine> = self
            .selection
            .selected_indices
            .iter()
            .filter_map(|&idx| events.get(idx).map(|ev| to_timing_line(idx, ev)))
            .collect();
        let inactive: Vec<DialogueTimingLine> = events
            .iter()
            .enumerate()
            .filter(|(idx, _)| !self.selection.selected_indices.contains(idx))
            .map(|(idx, ev)| to_timing_line(idx, ev))
            .collect();

        self.audio_dialogue_timing
            .set_lines(active, &selected, &inactive);

        if let Some(idx) = active_idx {
            if let Some(ev) = events.get(idx) {
                let syls = AssFile::parse_karaoke_syllables(ev);
                let mut karaoke = Karaoke::new();
                karaoke.set_line(syls, true, Some(ev.end.ms()));
                let mut kt = KaraokeTimingController::new(ev.start.ms(), ev.end.ms(), karaoke);
                let lead_in = self.options.get_int("Audio/Lead/IN").unwrap_or(100) as i32;
                let lead_out = self.options.get_int("Audio/Lead/OUT").unwrap_or(350) as i32;
                kt.set_lead_times(lead_in, lead_out);
                self.audio_karaoke_timing = kt;
            }
        }

        let primary = self.active_audio_primary_range();
        self.audio.set_primary_range(primary);
    }

    /// Synchronize keyframe timestamps and current video frame range into the audio timing controllers.
    pub fn sync_audio_keyframes_and_video_pos(&mut self) {
        let kfs_ms: Vec<i32> = if self.video.is_loaded() {
            self.keyframes
                .iter()
                .map(|&f| self.video.time_at_frame(f, TimeMode::Start))
                .collect()
        } else {
            Vec::new()
        };
        self.audio_dialogue_timing.set_keyframes_ms(kfs_ms.clone());
        self.audio_karaoke_timing.set_keyframes_ms(kfs_ms);
        self.sync_video_position();
    }

    /// Cursor-only update. Keyframe timestamps only change when media or timecodes change.
    pub fn sync_video_position(&mut self) {

        let vf = if self.video.is_loaded() {
            let f = self.video.frame_n();
            Some((
                self.video.time_at_frame(f, TimeMode::Start),
                self.video.time_at_frame(f, TimeMode::End),
            ))
        } else {
            None
        };
        self.audio_dialogue_timing.set_video_frame_ms(vf);
    }

    /// Return the primary playback range for the currently active timing controller
    /// (karaoke syllable range when `karaoke_mode` is active, else active dialogue line range).
    pub fn active_audio_primary_range(&self) -> TimeRange {
        if self.karaoke_mode {
            self.audio_karaoke_timing.primary_playback_range()
        } else {
            self.audio_dialogue_timing.primary_playback_range()
        }
    }

    /// Return the full active line range from the currently active timing controller.
    pub fn active_audio_line_range(&self) -> TimeRange {
        if self.karaoke_mode {
            self.audio_karaoke_timing.active_line_range()
        } else {
            self.audio_dialogue_timing.active_line_range()
        }
    }

    /// Commit any pending changes from the active audio timing controller back into `self.subs`.
    pub fn commit_audio_timing(&mut self) -> bool {
        if self.karaoke_mode {
            if !self.audio_karaoke_timing.has_pending_changes() {
                return false;
            }
            let (start_ms, end_ms, text) = self.audio_karaoke_timing.commit();
            if let Some(line) = self.active_line_mut() {
                line.start = aegisub_core::Time::new(start_ms);
                line.end = aegisub_core::Time::new(end_ms);
                line.text = text;
                self.subs.commit(
                    "karaoke timing",
                    CommitType::DIAG_TIME | CommitType::DIAG_TEXT,
                    None,
                );
                self.sync_subtitles_provider();
                return true;
            }
            false
        } else {
            let changes = self.audio_dialogue_timing.commit_changes();
            if changes.is_empty() {
                return false;
            }
            let events = &mut self.subs.file_mut().events;
            for (idx, start_ms, end_ms) in changes {
                if let Some(ev) = events.get_mut(idx) {
                    ev.start = aegisub_core::Time::new(start_ms);
                    ev.end = aegisub_core::Time::new(end_ms);
                }
            }
            self.subs.commit("timing", CommitType::DIAG_TIME, None);
            self.sync_subtitles_provider();
            true
        }
    }

    /// Build a snapshot [`AutomationHost`] reflecting the current context state for running
    /// Automation 4 Lua scripts.
    pub fn make_automation_host(&self) -> Arc<dyn AutomationHost> {
        let video_size = if self.video.is_loaded() {
            let (w, h) = self.video.display_resolution();
            Some(VideoSize {
                width: w as i32,
                height: h as i32,
                aspect_ratio: self.video.aspect_ratio_value(),
                aspect_ratio_type: self.video.aspect_ratio_type() as i32,
            })
        } else {
            None
        };
        let audio_sel = if self.audio.provider().is_some() {
            let r = self.active_audio_primary_range();
            Some((r.begin(), r.end()))
        } else {
            None
        };
        let framerate = if self.video.is_loaded() || self.timecodes.is_some() {
            Some(self.active_framerate())
        } else {
            None
        };

        Arc::new(ContextAutomationHost {
            inner: DefaultAutomationHost::new(),
            metrics: self.subs_provider.measurement_snapshot(),
            video_size,
            keyframes: if self.keyframes.is_empty() {
                None
            } else {
                Some(self.keyframes.clone())
            },
            framerate,
            file_name: self
                .subs
                .filename()
                .map(|p| p.to_string_lossy().into_owned()),
            audio_selection: audio_sel,
            properties: Some(self.subs.file().properties.clone()),
            paths: self.paths.clone(),
        })
    }
}

struct ContextAutomationHost {
    inner: DefaultAutomationHost,
    metrics: PureRustSubtitlesProvider,
    video_size: Option<VideoSize>,
    keyframes: Option<Vec<i32>>,
    framerate: Option<Framerate>,
    file_name: Option<String>,
    audio_selection: Option<(i32, i32)>,
    properties: Option<aegisub_ass::ProjectProperties>,
    paths: PathManager,
}

impl AutomationHost for ContextAutomationHost {
    fn text_extents(
        &self,
        style: &aegisub_ass::AssStyle,
        text: &str,
    ) -> aegisub_automation::Result<aegisub_automation::TextExtents> {
        let (width, height, descent, extlead) = self.metrics.measure_text_extents(style, text);
        Ok(aegisub_automation::TextExtents {
            width,
            height,
            descent,
            extlead,
        })
    }

    fn display_dialog(&self, spec: &ConfigDialogSpec) -> DialogResponse {
        self.inner.display_dialog(spec)
    }

    fn video_size(&self) -> Option<VideoSize> {
        self.video_size
    }

    fn keyframes(&self) -> Option<Vec<i32>> {
        self.keyframes.clone()
    }

    fn frame_from_ms(&self, ms: i32) -> Option<i32> {
        self.framerate
            .as_ref()
            .map(|fr| fr.frame_at_time(ms, TimeMode::Exact))
    }

    fn ms_from_frame(&self, frame: i32) -> Option<i32> {
        self.framerate
            .as_ref()
            .map(|fr| fr.time_at_frame(frame, TimeMode::Exact))
    }

    fn file_name(&self) -> Option<String> {
        self.file_name.clone()
    }

    fn audio_selection(&self) -> Option<(i32, i32)> {
        self.audio_selection
    }

    fn project_properties(&self) -> Option<aegisub_ass::ProjectProperties> {
        self.properties.clone()
    }

    fn decode_path(&self, encoded: &str) -> String {
        self.paths.decode(encoded).to_string_lossy().into_owned()
    }
}

#[cfg(test)]
mod automation_metrics_tests {
    use super::*;

    #[test]
    fn lua_measures_the_same_mixed_script_glyphs_as_the_video_renderer() {
        let context = AppContext::new_headless();
        let host = context.make_automation_host();
        let mut style = aegisub_ass::AssStyle::default();
        style.spacing = 2.5;
        style.scalex = 115.0;
        for sample in ["Wi iW", "简繁國字", "かんじ ABC", ""] {
            let ext = host.text_extents(&style, sample).unwrap();
            assert_eq!(
                (ext.width, ext.height, ext.descent, ext.extlead),
                context.subs_provider.measure_text_extents(&style, sample)
            );
        }
        assert!(
            host.text_extents(&style, "Wi").unwrap().width
                > host.text_extents(&style, "ii").unwrap().width
        );
    }
}
