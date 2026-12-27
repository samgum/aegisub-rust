//! All standard Aegisub interactive `egui::Window` dialogs.
//!
//! Includes: About, Language Picker (35 languages via `aegisub-i18n`), Attachments,
//! Automation Manager, Autosave Recovery, Color Picker (RGB/HSL/HSV + ASS/HTML + Alpha),
//! Font Picker, Dummy Video, Export + EBU Tech 3264 STL Config, Fonts Collector, Jump To,
//! Kanji Timer, Log Viewer, Paste Over (11 fields), Script Properties, Resample Resolution,
//! Search & Replace, Select Lines, Shift Times, Spellchecker, Style Editor (live preview),
//! Style Manager, Styling Assistant, Plain Text Import, Timing Post-Processor, Translation
//! Assistant, Version Check, Video Details, and Custom Aspect Ratio / Video Properties.

use crate::ui::tr;
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::mpsc;

use aegisub_ass::{
    resample_resolution, AssDialogue, AssExportFilterRegistry, AssExporter, AssFile, AssStyle,
    AssStyleStorage, CommitType, ResampleARMode, ResampleSettings, SearchField, SearchSettings,
};
use aegisub_commands::{AppContext, CommandRegistry, TranslationAssistantOp};
use aegisub_core::update_checker::Release;
use aegisub_core::{
    hsl_to_rgb, hsv_to_rgb, rgb_to_hsl, rgb_to_hsv, Color, HeaderColorspace, KaraokeMatcher, Time,
    TimeMode, YCbCrMatrix, YCbCrRange,
};
use aegisub_formats::{
    write_ebu3264_bytes, EbuDisplayStandard, EbuExportSettings, EbuLineWrappingMode,
    EbuTextEncoding, EbuTvStandard, SubtitleFormat, TxtImportOptions, TxtSubtitleFormat,
};
use aegisub_render::{collect_fonts, FontFileLister, FontsCollectorAction, FontsCollectorReport};
use aegisub_tools::{
    run_timing_post_processor, HunspellDictSpellchecker, SpellCheckOptions, Spellchecker,
    SpellingError, TimingPostProcessorConfig,
};
use aegisub_video::DummyVideoProvider;
use egui::{Color32, RichText, ScrollArea, Ui};

use crate::async_jobs::{spawn_update_check, AsyncJobResult};
use crate::ui::{
    native_open_file, native_pick_folder, native_save_file,
};

/// State for ALL standard Aegisub dialogs.
pub struct StandardDialogsState {
    pub about_open: bool,
    pub language_open: bool,
    pub selected_lang: String,

    pub attachments_open: bool,
    pub attach_path_input: String,

    pub automation_open: bool,
    pub automation_script_path: String,
    pub automation_status: String,

    pub autosave_open: bool,
    pub autosave_files: Vec<PathBuf>,

    pub color_picker_open: bool,
    pub color_target: u8, // 1..4 for \1c..\4c
    pub color_rgb: [u8; 3],
    pub color_alpha: u8,
    pub color_hex_buf: String,
    pub color_ass_buf: String,
    pub recent_colors: Vec<Color>,

    pub font_picker_open: bool,
    pub font_search: String,
    pub font_selected: String,
    pub font_cache: Vec<String>,

    pub dummy_video_open: bool,
    pub dummy_width: u32,
    pub dummy_height: u32,
    pub dummy_fps: String,
    pub dummy_frames: i32,
    pub dummy_color: [u8; 3],
    pub dummy_checkerboard: bool,

    pub export_open: bool,
    pub export_path: String,
    pub export_encoding: String,
    pub export_selected_filters: BTreeSet<String>,
    pub ebu_settings: EbuExportSettings,
    pub export_status: String,

    pub fonts_collector_open: bool,
    pub fc_action: FontsCollectorAction,
    pub fc_dest_dir: String,
    pub fc_report: Option<FontsCollectorReport>,

    pub jump_to_open: bool,
    pub jump_time_buf: String,
    pub jump_frame: i32,

    pub kanji_timer_open: bool,
    pub kt_src_style: String,
    pub kt_dst_style: String,
    pub kt_src_idx: usize,
    pub kt_dst_idx: usize,
    pub kt_matcher: KaraokeMatcher,
    pub kt_status: String,

    pub log_viewer_open: bool,
    pub log_entries: Vec<String>,

    pub paste_over_open: bool,
    pub po_fields: [bool; 11], // Layer,Start,End,Style,Actor,ML,MR,MV,Effect,Text,Comment

    pub properties_open: bool,
    pub prop_title: String,
    pub prop_script: String,
    pub prop_translation: String,
    pub prop_editing: String,
    pub prop_timing: String,
    pub prop_synch: String,
    pub prop_updated_by: String,
    pub prop_update_details: String,
    pub prop_res_x: i32,
    pub prop_res_y: i32,
    pub prop_wrap_style: i32,
    pub prop_scaled_bs: bool,
    pub prop_ycbcr: String,

    pub resample_open: bool,
    pub resample_cfg: ResampleSettings,
    pub resample_change_matrix: bool,
    pub resample_src_matrix: YCbCrMatrix,
    pub resample_dst_matrix: YCbCrMatrix,

    pub search_replace_open: bool,
    pub search_show_replace: bool,
    pub search_settings: SearchSettings,
    pub search_status: String,

    pub select_lines_open: bool,
    pub sl_text: String,
    pub sl_field: SearchField,
    pub sl_match_case: bool,
    pub sl_regex: bool,
    pub sl_invert: bool,
    pub sl_dialogue: bool,
    pub sl_comments: bool,
    pub sl_action: u8, // 0=Set, 1=Add, 2=Subtract, 3=Intersect

    pub shift_times_open: bool,
    pub shift_by_frames: bool,
    pub shift_time_buf: String,
    pub shift_frames: i32,
    pub shift_backward: bool,
    pub shift_affect: u8, // 0=All, 1=Selected, 2=Selection onward
    pub shift_times: u8,  // 0=Start&End, 1=Start only, 2=End only

    pub spellchecker_open: bool,
    pub spell_checker: HunspellDictSpellchecker,
    pub spell_errors: Vec<SpellingError>,
    pub spell_cursor: usize,
    pub spell_replace_buf: String,
    pub spell_skip_comments: bool,
    pub spell_skip_upper: bool,

    pub style_editor_open: bool,
    pub style_editor_orig_name: String,
    pub style_editor_draft: AssStyle,
    pub style_editor_preview_text: String,
    style_preview: Option<StylePreview>,

    pub style_manager_open: bool,
    pub style_storage: AssStyleStorage,
    pub sm_selected_script: Option<usize>,
    pub sm_selected_storage: Option<usize>,

    pub styling_assistant_open: bool,
    pub sa_filter: String,

    pub txt_import_open: bool,
    pub txt_import_path: String,
    pub txt_import_opts: TxtImportOptions,

    pub timing_pp_open: bool,
    pub timing_pp_cfg: TimingPostProcessorConfig,
    pub timing_pp_status: String,

    pub translation_assistant_open: bool,
    pub ta_translation_buf: String,

    pub version_check_open: bool,
    pub version_check_busy: bool,
    pub version_check_status: String,
    pub version_check_release: Option<Release>,
    pub video_details_open: bool,
    pub custom_ar_open: bool,
    pub custom_ar_value: f64,
}

impl Default for StandardDialogsState {
    fn default() -> Self {
        let mut storage = AssStyleStorage::default();
        storage.styles.push(AssStyle::default());
        Self {
            about_open: false,
            language_open: false,
            selected_lang: aegisub_i18n::current_language(),

            attachments_open: false,
            attach_path_input: String::new(),

            automation_open: false,
            automation_script_path: String::new(),
            automation_status: String::new(),

            autosave_open: false,
            autosave_files: Vec::new(),

            color_picker_open: false,
            color_target: 1,
            color_rgb: [255, 255, 255],
            color_alpha: 0,
            color_hex_buf: "#FFFFFF".to_string(),
            color_ass_buf: "&HFFFFFF&".to_string(),
            recent_colors: vec![
                Color::rgb(255, 255, 255),
                Color::rgb(255, 255, 0),
                Color::rgb(0, 200, 255),
                Color::rgb(255, 90, 90),
                Color::rgb(0, 0, 0),
            ],

            font_picker_open: false,
            font_search: String::new(),
            font_selected: "Arial".to_string(),
            font_cache: Vec::new(),

            dummy_video_open: false,
            dummy_width: 1280,
            dummy_height: 720,
            dummy_fps: "24000/1001".to_string(),
            dummy_frames: 40000,
            dummy_color: [32, 48, 64],
            dummy_checkerboard: true,

            export_open: false,
            export_path: String::new(),
            export_encoding: "UTF-8".to_string(),
            export_selected_filters: BTreeSet::new(),
            ebu_settings: EbuExportSettings::default(),
            export_status: String::new(),

            fonts_collector_open: false,
            fc_action: FontsCollectorAction::CheckOnly,
            fc_dest_dir: String::new(),
            fc_report: None,

            jump_to_open: false,
            jump_time_buf: "0:00:00.00".to_string(),
            jump_frame: 0,

            kanji_timer_open: false,
            kt_src_style: "Default".to_string(),
            kt_dst_style: "Default".to_string(),
            kt_src_idx: 0,
            kt_dst_idx: 0,
            kt_matcher: KaraokeMatcher::new(),
            kt_status: String::new(),

            log_viewer_open: false,
            log_entries: vec!["Aegisub-Rust (SGMY Fork 3.5.1) initialized.".to_string()],

            paste_over_open: false,
            po_fields: [false, false, false, false, false, false, false, false, false, true, false],

            properties_open: false,
            prop_title: String::new(),
            prop_script: String::new(),
            prop_translation: String::new(),
            prop_editing: String::new(),
            prop_timing: String::new(),
            prop_synch: String::new(),
            prop_updated_by: String::new(),
            prop_update_details: String::new(),
            prop_res_x: 1280,
            prop_res_y: 720,
            prop_wrap_style: 0,
            prop_scaled_bs: true,
            prop_ycbcr: "TV.709".to_string(),

            resample_open: false,
            resample_cfg: ResampleSettings {
                margin: [0; 4],
                source_x: 1280,
                source_y: 720,
                dest_x: 1920,
                dest_y: 1080,
                ar_mode: ResampleARMode::Stretch,
                matrix_conversion: None,
            },
            resample_change_matrix: false,
            resample_src_matrix: YCbCrMatrix::Smpte170M,
            resample_dst_matrix: YCbCrMatrix::Bt709,

            search_replace_open: false,
            search_show_replace: false,
            search_settings: SearchSettings::default(),
            search_status: String::new(),

            select_lines_open: false,
            sl_text: String::new(),
            sl_field: SearchField::Text,
            sl_match_case: false,
            sl_regex: false,
            sl_invert: false,
            sl_dialogue: true,
            sl_comments: false,
            sl_action: 0,

            shift_times_open: false,
            shift_by_frames: false,
            shift_time_buf: "0:00:00.00".to_string(),
            shift_frames: 0,
            shift_backward: false,
            shift_affect: 0,
            shift_times: 0,

            spellchecker_open: false,
            spell_checker: HunspellDictSpellchecker::from_dic_and_aff_str(
                "5\nthe\nand\nhello\nworld\nsubtitle\n",
                None,
            ),
            spell_errors: Vec::new(),
            spell_cursor: 0,
            spell_replace_buf: String::new(),
            spell_skip_comments: true,
            spell_skip_upper: true,

            style_editor_open: false,
            style_editor_orig_name: "Default".to_string(),
            style_editor_draft: AssStyle::default(),
            style_editor_preview_text: "Aegisub 字幕预览 あいう 123".to_string(),
            style_preview: None,

            style_manager_open: false,
            style_storage: storage,
            sm_selected_script: Some(0),
            sm_selected_storage: None,

            styling_assistant_open: false,
            sa_filter: String::new(),

            txt_import_open: false,
            txt_import_path: String::new(),
            txt_import_opts: TxtImportOptions::default(),

            timing_pp_open: false,
            timing_pp_cfg: TimingPostProcessorConfig::default(),
            timing_pp_status: String::new(),

            translation_assistant_open: false,
            ta_translation_buf: String::new(),

            version_check_open: false,
            version_check_busy: false,
            version_check_status: String::new(),
            version_check_release: None,
            video_details_open: false,
            custom_ar_open: false,
            custom_ar_value: 16.0 / 9.0,
        }
    }
}

impl StandardDialogsState {
    pub fn push_log(&mut self, msg: impl Into<String>) {
        self.log_entries.push(msg.into());
        if self.log_entries.len() > 1000 {
            self.log_entries.drain(0..200);
        }
    }

    /// Apply a completed non-blocking GitHub Releases API update check result.
    pub fn apply_update_check_result(&mut self, res: Result<Option<Release>, String>) {
        self.version_check_busy = false;
        match res {
            Ok(Some(rel)) => {
                self.version_check_status =
                    format!("Latest SGMY release: {} ({})", rel.name, rel.tag);
                self.version_check_release = Some(rel);
            }
            Ok(None) => {
                self.version_check_status =
                    "You are up to date (no newer stable SGMY release published).".to_string();
                self.version_check_release = None;
            }
            Err(e) => {
                self.version_check_status = format!("Update check failed: {e}");
            }
        }
    }

    pub fn open_properties(&mut self, ctx: &AppContext) {
        let f = ctx.subs.file();
        self.prop_title = f.get_script_info("Title").to_string();
        self.prop_script = f.get_script_info("Original Script").to_string();
        self.prop_translation = f.get_script_info("Original Translation").to_string();
        self.prop_editing = f.get_script_info("Original Editing").to_string();
        self.prop_timing = f.get_script_info("Original Timing").to_string();
        self.prop_synch = f.get_script_info("Synch Point").to_string();
        self.prop_updated_by = f.get_script_info("Script Updated By").to_string();
        self.prop_update_details = f.get_script_info("Update Details").to_string();
        let (rx, ry) = f.get_resolution();
        self.prop_res_x = rx;
        self.prop_res_y = ry;
        self.prop_wrap_style = f.get_script_info_as_int("WrapStyle").clamp(0, 3);
        self.prop_scaled_bs = !f
            .get_script_info("ScaledBorderAndShadow")
            .eq_ignore_ascii_case("no");
        let ycbcr = f.get_script_info("YCbCr Matrix");
        self.prop_ycbcr = if ycbcr.is_empty() {
            "TV.709".to_string()
        } else {
            ycbcr.to_string()
        };
        self.properties_open = true;
    }

    pub fn open_resample(&mut self, ctx: &AppContext) {
        let (rx, ry) = ctx.subs.file().get_resolution();
        self.resample_cfg.source_x = rx.max(1);
        self.resample_cfg.source_y = ry.max(1);
        if ctx.video.is_loaded() {
            let (vw, vh) = ctx.video.display_resolution();
            self.resample_cfg.dest_x = vw.max(1) as i32;
            self.resample_cfg.dest_y = vh.max(1) as i32;
        } else {
            self.resample_cfg.dest_x = rx.max(1);
            self.resample_cfg.dest_y = ry.max(1);
        }
        self.resample_open = true;
    }

    pub fn open_style_editor(&mut self, ctx: &AppContext, style_name: &str) {
        let found = ctx
            .subs
            .file()
            .get_style(style_name)
            .cloned()
            .unwrap_or_else(|| {
                let mut s = AssStyle::default();
                s.name = style_name.to_string();
                s
            });
        self.style_editor_orig_name = found.name.clone();
        self.style_editor_draft = found;
        self.style_preview = None;
        self.style_editor_open = true;
    }

    pub fn open_autosave(&mut self, ctx: &AppContext) {
        self.autosave_files.clear();
        let dir = ctx.paths.decode("?user/autosave");
        if let Ok(entries) = std::fs::read_dir(&dir) {
            for ent in entries.flatten() {
                let p = ent.path();
                if p.extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("ass"))
                {
                    self.autosave_files.push(p);
                }
            }
            self.autosave_files.sort();
            self.autosave_files.reverse();
        }
        self.autosave_open = true;
    }

    pub fn handle_translation_op(&mut self, ctx: &mut AppContext, op: TranslationAssistantOp) {
        let total = ctx.subs.file().events.len();
        if total == 0 {
            return;
        }
        let active = ctx.selection.active_line_idx.unwrap_or(0).min(total - 1);
        match op {
            TranslationAssistantOp::CommitNext => {
                if !self.ta_translation_buf.is_empty() {
                    if let Some(ev) = ctx.subs.file_mut().events.get_mut(active) {
                        ev.text = self.ta_translation_buf.clone();
                    }
                    ctx.subs.commit("translation assistant", CommitType::DIAG_TEXT, None);
                    ctx.sync_subtitles_provider();
                }
                ctx.selection.next_line(total);
                ctx.refresh_original_text();
                self.ta_translation_buf.clear();
            }
            TranslationAssistantOp::Preview => {
                if let Some(ev) = ctx.subs.file_mut().events.get_mut(active) {
                    ev.text = self.ta_translation_buf.clone();
                }
                ctx.sync_subtitles_provider();
            }
            TranslationAssistantOp::Next => {
                ctx.selection.next_line(total);
                ctx.refresh_original_text();
                self.ta_translation_buf.clear();
            }
            TranslationAssistantOp::Prev => {
                ctx.selection.prev_line(total);
                ctx.refresh_original_text();
                self.ta_translation_buf.clear();
            }
            TranslationAssistantOp::InsertOriginal => {
                self.ta_translation_buf = ctx.original_text.clone();
            }
        }
    }
}

/// Render all open standard Aegisub dialogs.
pub fn show_standard_dialogs(
    egui_ctx: &egui::Context,
    ctx: &mut AppContext,
    registry: &mut CommandRegistry,
    rt: Option<&tokio::runtime::Runtime>,
    async_tx: &mpsc::Sender<AsyncJobResult>,
    st: &mut StandardDialogsState,
) {
    // Sync assistant open flags back to AppContext
    ctx.styling_assistant_open = st.styling_assistant_open;
    ctx.translation_assistant_open = st.translation_assistant_open;

    show_about_dialog(egui_ctx, st);
    show_language_dialog(egui_ctx, ctx, st);
    show_attachments_dialog(egui_ctx, ctx, st);
    show_automation_dialog(egui_ctx, ctx, registry, st);
    show_autosave_dialog(egui_ctx, ctx, st);
    show_color_picker_dialog(egui_ctx, ctx, st);
    show_font_picker_dialog(egui_ctx, ctx, st);
    show_dummy_video_dialog(egui_ctx, ctx, st);
    show_export_dialog(egui_ctx, ctx, st);
    show_fonts_collector_dialog(egui_ctx, ctx, st);
    show_jump_to_dialog(egui_ctx, ctx, st);
    show_kanji_timer_dialog(egui_ctx, ctx, st);
    show_log_viewer_dialog(egui_ctx, st);
    show_paste_over_dialog(egui_ctx, ctx, st);
    show_properties_dialog(egui_ctx, ctx, st);
    show_resample_dialog(egui_ctx, ctx, st);
    show_search_replace_dialog(egui_ctx, ctx, st);
    show_select_lines_dialog(egui_ctx, ctx, st);
    show_shift_times_dialog(egui_ctx, ctx, st);
    show_spellchecker_dialog(egui_ctx, ctx, st);
    show_style_editor_dialog(egui_ctx, ctx, st);
    show_style_manager_dialog(egui_ctx, ctx, st);
    show_styling_assistant_dialog(egui_ctx, ctx, st);
    show_txt_import_dialog(egui_ctx, ctx, st);
    show_timing_pp_dialog(egui_ctx, ctx, st);
    show_translation_assistant_dialog(egui_ctx, ctx, st);
    show_version_check_dialog(egui_ctx, rt, async_tx, st);
    show_video_details_dialog(egui_ctx, ctx, st);
    show_custom_ar_dialog(egui_ctx, ctx, st);
}

fn show_about_dialog(egui_ctx: &egui::Context, st: &mut StandardDialogsState) {
    if !st.about_open {
        return;
    }
    let mut open = st.about_open;
    egui::Window::new(tr("About Aegisub-Rust"))
        .open(&mut open)
        .resizable(false)
        .show(egui_ctx, |ui| {
            ui.heading(tr("Aegisub-Rust (SGMY Fork v3.5.1)"));
            ui.label(tr("100% pure-Rust cross-platform subtitle editor for Windows, macOS, Linux, and Android."));
            ui.separator();
            ui.label(tr("• 12 Subtitle Formats (ASS, SSA, SRT, LRC, TTML, EBU STL, MKV, etc.)"));
            ui.label(tr("• Pure-Rust tiny-skia ASS Renderer + 16-bit HDR10/HLG CPU Tonemapper"));
            ui.label(tr("• Real-time E2EE Collaboration (Wire-compatible with samgum/Aegisub 3.5.1)"));
            ui.label(tr("• AI Grammar Analysis, Batch Translate, Proofread & Forced Alignment"));
            ui.label(tr("• Automation 4 (Lua 5.4) + Local Control Bridge & MCP"));
            ui.separator();
            ui.hyperlink_to("https://sgmy.org/", "https://sgmy.org/");
        });
    st.about_open = open;
}

fn show_language_dialog(
    egui_ctx: &egui::Context,
    ctx: &mut AppContext,
    st: &mut StandardDialogsState,
) {
    if !st.language_open {
        return;
    }
    let mut open = st.language_open;
    let mut apply = false;
    egui::Window::new(tr("Language"))
        .open(&mut open)
        .default_size([360.0, 420.0])
        .show(egui_ctx, |ui| {
            ui.label(tr("Please choose a language (all 35 embedded catalogs):"));
            ui.separator();
            ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
                for lang in aegisub_i18n::available_languages() {
                    let lbl = format!("{} — {} ({})", lang.code, lang.native_name, lang.english_name);
                    ui.selectable_value(&mut st.selected_lang, lang.code.to_string(), lbl);
                }
            });
            ui.separator();
            ui.horizontal(|ui| {
                if ui.button(tr("Apply")).clicked() {
                    apply = true;
                }
            });
        });
    if apply {
        match aegisub_i18n::set_language(&st.selected_lang) {
            Ok(()) => {
                ctx.set_string_option("App/Language", st.selected_lang.clone());
                ctx.set_status(format!("Language switched to {}", st.selected_lang));
                open = false;
            }
            Err(e) => ctx.set_status(format!("Language error: {e}")),
        }
    }
    st.language_open = open;
}

fn show_attachments_dialog(
    egui_ctx: &egui::Context,
    ctx: &mut AppContext,
    st: &mut StandardDialogsState,
) {
    if !st.attachments_open {
        return;
    }
    let mut open = st.attachments_open;
    egui::Window::new(tr("Attachment Manager"))
        .open(&mut open)
        .default_size([520.0, 360.0])
        .show(egui_ctx, |ui| {
            let mut remove_idx = None;
            ScrollArea::vertical().max_height(220.0).show(ui, |ui| {
                for (i, att) in ctx.subs.file().attachments.iter().enumerate() {
                    ui.horizontal(|ui| {
                        ui.label(format!("{}. {}", i + 1, att.get_filename(false)));
                        ui.label(
                            RichText::new(format!("({} bytes)", att.decode_bytes().len())).small(),
                        );
                        if ui.small_button(tr("Extract")).clicked() {
                            if let Some(dest) = native_save_file(
                                "Extract Attachment",
                                &att.get_filename(false),
                                "All Files",
                                &[],
                            ) {
                                let _ = std::fs::write(&dest, att.decode_bytes());
                            }
                        }
                        if ui.small_button(tr("Delete")).clicked() {
                            remove_idx = Some(i);
                        }
                    });
                }
                if ctx.subs.file().attachments.is_empty() {
                    ui.label(tr("No embedded font or graphic attachments."));
                }
            });
            if let Some(idx) = remove_idx {
                ctx.subs.file_mut().attachments.remove(idx);
                ctx.subs.commit("delete attachment", CommitType::ATTACHMENT, None);
            }
            ui.separator();
            ui.horizontal(|ui| {
                ui.text_edit_singleline(&mut st.attach_path_input);
                if ui.button(tr("Browse...")).clicked() {
                    if let Some(p) =
                        native_open_file("Attach Font / Graphic", "Fonts/Images", &["ttf", "otf", "ttc", "png", "jpg"])
                    {
                        st.attach_path_input = p.to_string_lossy().into_owned();
                    }
                }
                if ui.button(tr("Attach")).clicked() && !st.attach_path_input.trim().is_empty() {
                    let p = PathBuf::from(st.attach_path_input.trim());
                    if let Ok(bytes) = std::fs::read(&p) {
                        let fname = p
                            .file_name()
                            .and_then(|n| n.to_str())
                            .unwrap_or("attachment.bin");
                        ctx.subs.file_mut().add_attachment_bytes(fname, &bytes);
                        ctx.subs.commit("attach file", CommitType::ATTACHMENT, None);
                        ctx.set_status(format!("Attached {fname}"));
                    }
                }
            });
        });
    st.attachments_open = open;
}

fn show_automation_dialog(
    egui_ctx: &egui::Context,
    ctx: &mut AppContext,
    registry: &mut CommandRegistry,
    st: &mut StandardDialogsState,
) {
    if !st.automation_open {
        return;
    }
    let mut open = st.automation_open;
    let mut run_cmd: Option<String> = None;
    let mut reload_all = false;
    let mut add_path: Option<PathBuf> = None;

    egui::Window::new(tr("Automation Manager"))
        .open(&mut open)
        .default_size([600.0, 420.0])
        .show(egui_ctx, |ui| {
            ui.horizontal(|ui| {
                if ui.button(tr("Reload Autoload Scripts")).clicked() {
                    reload_all = true;
                }
                ui.text_edit_singleline(&mut st.automation_script_path);
                if ui.button(tr("Browse...")).clicked() {
                    if let Some(p) = native_open_file("Add Lua Script", "Lua Scripts", &["lua"]) {
                        st.automation_script_path = p.to_string_lossy().into_owned();
                    }
                }
                if ui.button(tr("Add")).clicked() && !st.automation_script_path.trim().is_empty() {
                    add_path = Some(PathBuf::from(st.automation_script_path.trim()));
                }
            });
            ui.separator();

            ScrollArea::vertical().max_height(280.0).show(ui, |ui| {
                ui.label(RichText::new(tr("Loaded Scripts:")).strong());
                for script in ctx.automation.autoload.scripts() {
                    let info = script.info();
                    ui.horizontal(|ui| {
                        let status = if script.is_loaded() { "✓" } else { "✗" };
                        ui.label(format!("{status} {} ({})", info.name, info.filename.display()));
                        if let Some(ref err) = info.error {
                            ui.label(RichText::new(err).color(Color32::LIGHT_RED).small());
                        }
                    });
                }
                for script in ctx.automation.local.scripts() {
                    let info = script.info();
                    ui.horizontal(|ui| {
                        let status = if script.is_loaded() { "✓" } else { "✗" };
                        ui.label(format!("[Local] {status} {} ({})", info.name, info.filename.display()));
                    });
                }

                ui.separator();
                ui.label(RichText::new(tr("Registered Macros:")).strong());
                for m in ctx.automation.all_macros() {
                    ui.horizontal(|ui| {
                        ui.label(&m.feature.name);
                        ui.label(RichText::new(&m.feature.description).small().weak());
                        if ui.small_button(tr("Run")).clicked() {
                            run_cmd = Some(m.feature.command_name.clone());
                        }
                    });
                }
            });

            if !st.automation_status.is_empty() {
                ui.separator();
                ui.label(&st.automation_status);
            }
        });

    if reload_all {
        ctx.automation.reload_autoload();
        ctx.automation.local.reload_all();
        let n = registry.register_lua_macros(&ctx.automation);
        st.automation_status = format!("Reloaded autoload scripts ({n} macros registered).");
    }
    if let Some(p) = add_path {
        ctx.automation.add_local_script(&p);
        let n = registry.register_lua_macros(&ctx.automation);
        st.automation_status = format!("Added {} ({n} total macros).", p.display());
    }
    if let Some(cmd) = run_cmd {
        match registry.execute(&cmd, ctx) {
            Ok(()) => st.automation_status = format!("Executed {cmd}"),
            Err(e) => st.automation_status = format!("Error: {e}"),
        }
    }
    st.automation_open = open;
}

fn show_autosave_dialog(
    egui_ctx: &egui::Context,
    ctx: &mut AppContext,
    st: &mut StandardDialogsState,
) {
    if !st.autosave_open {
        return;
    }
    let mut open = st.autosave_open;
    let mut load_path: Option<PathBuf> = None;
    egui::Window::new(tr("Open Autosaved Subtitles"))
        .open(&mut open)
        .default_size([480.0, 300.0])
        .show(egui_ctx, |ui| {
            if st.autosave_files.is_empty() {
                ui.label(tr("No autosaved .ass files found in ?user/autosave."));
            } else {
                ScrollArea::vertical().max_height(240.0).show(ui, |ui| {
                    for p in &st.autosave_files {
                        ui.horizontal(|ui| {
                            ui.label(p.display().to_string());
                            if ui.small_button(tr("Open")).clicked() {
                                load_path = Some(p.clone());
                            }
                        });
                    }
                });
            }
        });
    if let Some(p) = load_path {
        if let Err(e) = ctx.load_subtitles(&p, None) {
            ctx.set_status(format!("Failed to load autosave: {e}"));
        } else {
            open = false;
        }
    }
    st.autosave_open = open;
}

fn show_color_picker_dialog(
    egui_ctx: &egui::Context,
    ctx: &mut AppContext,
    st: &mut StandardDialogsState,
) {
    if !st.color_picker_open {
        return;
    }
    let mut open = st.color_picker_open;
    let mut apply = false;
    let target_name = match st.color_target {
        1 => "Primary (\\1c)",
        2 => "Secondary (\\2c)",
        3 => "Outline (\\3c)",
        _ => "Shadow (\\4c)",
    };

    egui::Window::new(format!("Color Picker — {target_name}"))
        .open(&mut open)
        .default_size([380.0, 390.0])
        .show(egui_ctx, |ui| {
            let mut rgb = st.color_rgb;
            let mut changed = false;

            ui.horizontal(|ui| {
                if ui.color_edit_button_srgb(&mut rgb).changed() {
                    changed = true;
                }
                let preview_col = Color32::from_rgba_unmultiplied(
                    rgb[0],
                    rgb[1],
                    rgb[2],
                    255u8.saturating_sub(st.color_alpha),
                );
                let (rect, _) = ui.allocate_exact_size(egui::vec2(120.0, 28.0), egui::Sense::hover());
                ui.painter().rect_filled(rect, 4.0, preview_col);
            });

            // RGB sliders
            ui.label(RichText::new(tr("RGB")).strong());
            changed |= ui.add(egui::Slider::new(&mut rgb[0], 0..=255).text("R")).changed();
            changed |= ui.add(egui::Slider::new(&mut rgb[1], 0..=255).text("G")).changed();
            changed |= ui.add(egui::Slider::new(&mut rgb[2], 0..=255).text("B")).changed();
            ui.add(egui::Slider::new(&mut st.color_alpha, 0..=255).text("ASS Alpha (0=opaque)"));

            // HSL sliders
            let (mut h, mut s, mut l) = rgb_to_hsl(rgb[0], rgb[1], rgb[2]);
            ui.label(RichText::new(tr("HSL (0..255)")).strong());
            let mut hsl_changed = false;
            hsl_changed |= ui.add(egui::Slider::new(&mut h, 0..=255).text("H")).changed();
            hsl_changed |= ui.add(egui::Slider::new(&mut s, 0..=255).text("S")).changed();
            hsl_changed |= ui.add(egui::Slider::new(&mut l, 0..=255).text("L")).changed();
            if hsl_changed {
                let (r, g, b) = hsl_to_rgb(h as i32, s as i32, l as i32);
                rgb = [r, g, b];
                changed = true;
            }

            // HSV sliders
            let (mut vh, mut vs, mut vv) = rgb_to_hsv(rgb[0], rgb[1], rgb[2]);
            ui.label(RichText::new(tr("HSV (0..255)")).strong());
            let mut hsv_changed = false;
            hsv_changed |= ui.add(egui::Slider::new(&mut vh, 0..=255).text("H")).changed();
            hsv_changed |= ui.add(egui::Slider::new(&mut vs, 0..=255).text("S")).changed();
            hsv_changed |= ui.add(egui::Slider::new(&mut vv, 0..=255).text("V")).changed();
            if hsv_changed {
                let (r, g, b) = hsv_to_rgb(vh as i32, vs as i32, vv as i32);
                rgb = [r, g, b];
                changed = true;
            }

            if changed {
                st.color_rgb = rgb;
                let c = Color::new(rgb[0], rgb[1], rgb[2], st.color_alpha);
                st.color_hex_buf = c.hex_formatted(false);
                st.color_ass_buf = c.ass_override_formatted();
            }

            ui.horizontal(|ui| {
                ui.label(tr("ASS:"));
                if ui
                    .add(egui::TextEdit::singleline(&mut st.color_ass_buf).desired_width(110.0))
                    .lost_focus()
                {
                    if let Ok(c) = Color::parse(&st.color_ass_buf) {
                        st.color_rgb = [c.r, c.g, c.b];
                        st.color_hex_buf = c.hex_formatted(false);
                    }
                }
                ui.label(tr("HTML:"));
                if ui
                    .add(egui::TextEdit::singleline(&mut st.color_hex_buf).desired_width(90.0))
                    .lost_focus()
                {
                    if let Ok(c) = Color::parse(&st.color_hex_buf) {
                        st.color_rgb = [c.r, c.g, c.b];
                        st.color_ass_buf = c.ass_override_formatted();
                    }
                }
            });

            // Recent swatches
            ui.horizontal_wrapped(|ui| {
                ui.label(tr("Recent:"));
                for &rc in &st.recent_colors {
                    let btn = egui::Button::new("  ").fill(Color32::from_rgb(rc.r, rc.g, rc.b));
                    if ui.add(btn).clicked() {
                        st.color_rgb = [rc.r, rc.g, rc.b];
                        st.color_alpha = rc.a;
                        st.color_hex_buf = rc.hex_formatted(false);
                        st.color_ass_buf = rc.ass_override_formatted();
                    }
                }
            });

            ui.separator();
            if ui.button(tr("Insert Tag into Active Line")).clicked() {
                apply = true;
            }
        });

    if apply {
        let c = Color::new(st.color_rgb[0], st.color_rgb[1], st.color_rgb[2], st.color_alpha);
        let tag = match st.color_target {
            1 => format!("{{\\1c{}}}", c.ass_override_formatted()),
            2 => format!("{{\\2c{}}}", c.ass_override_formatted()),
            3 => format!("{{\\3c{}}}", c.ass_override_formatted()),
            _ => format!("{{\\4c{}}}", c.ass_override_formatted()),
        };
        let cursor_pos = ctx.edit_cursor_pos;
        if let Some(ev) = ctx.active_line_mut() {
            let pos = cursor_pos.min(ev.text.len());
            if ev.text.is_char_boundary(pos) {
                ev.text.insert_str(pos, &tag);
            } else {
                ev.text.insert_str(0, &tag);
            }
            ctx.subs.commit("set color", CommitType::DIAG_TEXT, None);
            ctx.sync_subtitles_provider();
        }
        if !st.recent_colors.contains(&c) {
            st.recent_colors.insert(0, c);
            st.recent_colors.truncate(12);
        }
        open = false;
    }
    st.color_picker_open = open;
}

fn show_font_picker_dialog(
    egui_ctx: &egui::Context,
    ctx: &mut AppContext,
    st: &mut StandardDialogsState,
) {
    if !st.font_picker_open {
        return;
    }
    if st.font_cache.is_empty() {
        let lister = FontFileLister::new();
        let mut fams: BTreeSet<String> = BTreeSet::new();
        for f in lister.list_fonts() {
            fams.insert(f.family);
        }
        st.font_cache = fams.into_iter().collect();
    }
    let mut open = st.font_picker_open;
    let mut apply = false;
    egui::Window::new(tr("Select Font (\\fn)"))
        .open(&mut open)
        .default_size([360.0, 380.0])
        .show(egui_ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label(tr("Search:"));
                ui.text_edit_singleline(&mut st.font_search);
            });
            let q = st.font_search.to_ascii_lowercase();
            ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
                for fam in &st.font_cache {
                    if q.is_empty() || fam.to_ascii_lowercase().contains(&q) {
                        ui.selectable_value(&mut st.font_selected, fam.clone(), fam);
                    }
                }
            });
            ui.horizontal(|ui| {
                ui.label(tr("Font:"));
                ui.text_edit_singleline(&mut st.font_selected);
                if ui.button(tr("Insert \\fn")).clicked() {
                    apply = true;
                }
            });
        });
    if apply && !st.font_selected.trim().is_empty() {
        let tag = format!("{{\\fn{}}}", st.font_selected.trim());
        if let Some(ev) = ctx.active_line_mut() {
            ev.text.insert_str(0, &tag);
            ctx.subs.commit("set font", CommitType::DIAG_TEXT, None);
            ctx.sync_subtitles_provider();
        }
        open = false;
    }
    st.font_picker_open = open;
}

fn show_dummy_video_dialog(
    egui_ctx: &egui::Context,
    ctx: &mut AppContext,
    st: &mut StandardDialogsState,
) {
    if !st.dummy_video_open {
        return;
    }
    let mut open = st.dummy_video_open;
    let mut create = false;
    egui::Window::new(tr("Dummy Video Options"))
        .open(&mut open)
        .resizable(false)
        .show(egui_ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label(tr("Resolution:"));
                ui.add(egui::DragValue::new(&mut st.dummy_width).range(64..=3840));
                ui.label("x");
                ui.add(egui::DragValue::new(&mut st.dummy_height).range(64..=2160));
            });
            ui.horizontal(|ui| {
                ui.label(tr("Framerate (fps):"));
                ui.text_edit_singleline(&mut st.dummy_fps);
            });
            ui.horizontal(|ui| {
                ui.label(tr("Duration (frames):"));
                ui.add(egui::DragValue::new(&mut st.dummy_frames).range(1..=1_000_000));
            });
            ui.horizontal(|ui| {
                ui.label(tr("Color:"));
                ui.color_edit_button_srgb(&mut st.dummy_color);
                ui.checkbox(&mut st.dummy_checkerboard, tr("Checkerboard pattern"));
            });
            ui.separator();
            if ui.button(tr("OK")).clicked() {
                create = true;
            }
        });
    if create {
        let uri = DummyVideoProvider::make_filename(
            st.dummy_fps.trim(),
            st.dummy_frames,
            st.dummy_width,
            st.dummy_height,
            Color::rgb(st.dummy_color[0], st.dummy_color[1], st.dummy_color[2]),
            st.dummy_checkerboard,
        );
        match ctx.load_video(&uri) {
            Ok(()) => open = false,
            Err(e) => ctx.set_status(format!("Dummy video error: {e}")),
        }
    }
    st.dummy_video_open = open;
}

fn show_export_dialog(
    egui_ctx: &egui::Context,
    ctx: &mut AppContext,
    st: &mut StandardDialogsState,
) {
    if !st.export_open {
        return;
    }
    let mut open = st.export_open;
    let mut run_export = false;
    let filter_names: Vec<String> = ctx
        .export_filters
        .filter_names()
        .into_iter()
        .map(String::from)
        .collect();

    egui::Window::new(tr("Export Subtitles"))
        .open(&mut open)
        .default_size([480.0, 460.0])
        .show(egui_ctx, |ui| {
            ui.label(RichText::new(tr("Export Filters:")).strong());
            for name in &filter_names {
                let mut checked = st.export_selected_filters.contains(name);
                if ui.checkbox(&mut checked, name).changed() {
                    if checked {
                        st.export_selected_filters.insert(name.clone());
                    } else {
                        st.export_selected_filters.remove(name);
                    }
                }
            }
            ui.separator();
            ui.horizontal(|ui| {
                ui.label(tr("Text Encoding:"));
                egui::ComboBox::from_id_salt("export_enc_combo")
                    .selected_text(&st.export_encoding)
                    .show_ui(ui, |ui| {
                        for enc in ["UTF-8", "UTF-16LE", "Shift_JIS", "GB18030", "Big5", "Windows-1252"] {
                            ui.selectable_value(&mut st.export_encoding, enc.to_string(), enc);
                        }
                    });
            });
            ui.horizontal(|ui| {
                ui.label(tr("Output File:"));
                ui.text_edit_singleline(&mut st.export_path);
                if ui.button(tr("Browse...")).clicked() {
                    if let Some(p) = native_save_file(
                        "Export Subtitles",
                        "export.ass",
                        "Subtitles",
                        &["ass", "ssa", "srt", "stl", "lrc", "ttml", "txt"],
                    ) {
                        st.export_path = p.to_string_lossy().into_owned();
                    }
                }
            });

            // EBU Tech 3264 STL Config section
            if st.export_path.to_ascii_lowercase().ends_with(".stl") {
                ui.separator();
                ui.label(RichText::new(tr("EBU Tech 3264 STL Options")).strong());
                ui.horizontal(|ui| {
                    ui.label(tr("TV Standard:"));
                    egui::ComboBox::from_id_salt("ebu_tv_std")
                        .selected_text(format!("{:?}", st.ebu_settings.tv_standard))
                        .show_ui(ui, |ui| {
                            for v in [
                                EbuTvStandard::Stl23,
                                EbuTvStandard::Stl24,
                                EbuTvStandard::Stl25,
                                EbuTvStandard::Stl29,
                                EbuTvStandard::Stl29Drop,
                                EbuTvStandard::Stl30,
                            ] {
                                ui.selectable_value(&mut st.ebu_settings.tv_standard, v, format!("{v:?}"));
                            }
                        });
                });
                ui.horizontal(|ui| {
                    ui.label(tr("Encoding:"));
                    egui::ComboBox::from_id_salt("ebu_enc")
                        .selected_text(format!("{:?}", st.ebu_settings.text_encoding))
                        .show_ui(ui, |ui| {
                            for v in [
                                EbuTextEncoding::Iso6937_2,
                                EbuTextEncoding::Iso8859_5,
                                EbuTextEncoding::Iso8859_6,
                                EbuTextEncoding::Iso8859_7,
                                EbuTextEncoding::Iso8859_8,
                                EbuTextEncoding::Utf8,
                            ] {
                                ui.selectable_value(&mut st.ebu_settings.text_encoding, v, format!("{v:?}"));
                            }
                        });
                });
                ui.horizontal(|ui| {
                    ui.label(tr("Max Line Len:"));
                    ui.add(egui::DragValue::new(&mut st.ebu_settings.max_line_length).range(10..=100));
                    egui::ComboBox::from_id_salt("ebu_wrap")
                        .selected_text(format!("{:?}", st.ebu_settings.line_wrapping_mode))
                        .show_ui(ui, |ui| {
                            for v in [
                                EbuLineWrappingMode::AutoWrap,
                                EbuLineWrappingMode::AutoWrapBalance,
                                EbuLineWrappingMode::AbortOverLength,
                                EbuLineWrappingMode::IgnoreOverLength,
                            ] {
                                ui.selectable_value(&mut st.ebu_settings.line_wrapping_mode, v, format!("{v:?}"));
                            }
                        });
                });
                ui.horizontal(|ui| {
                    ui.checkbox(&mut st.ebu_settings.translate_alignments, tr("Translate Alignments"));
                    ui.checkbox(&mut st.ebu_settings.inclusive_end_times, tr("Inclusive End Times"));
                    egui::ComboBox::from_id_salt("ebu_dsc")
                        .selected_text(format!("{:?}", st.ebu_settings.display_standard))
                        .show_ui(ui, |ui| {
                            for v in [
                                EbuDisplayStandard::Open,
                                EbuDisplayStandard::Level1,
                                EbuDisplayStandard::Level2,
                            ] {
                                ui.selectable_value(&mut st.ebu_settings.display_standard, v, format!("{v:?}"));
                            }
                        });
                });
            }

            ui.separator();
            if ui.button(tr("Export...")).clicked() {
                run_export = true;
            }
            if !st.export_status.is_empty() {
                ui.label(&st.export_status);
            }
        });

    if run_export {
        let dest = PathBuf::from(st.export_path.trim());
        if dest.as_os_str().is_empty() {
            st.export_status = "Please choose an output file path.".to_string();
        } else {
            let mut exporter = AssExporter::new(AssExportFilterRegistry::with_builtins());
            for f in &st.export_selected_filters {
                let _ = exporter.add_filter(f);
            }
            match exporter.export(ctx.subs.file()) {
                Ok(exported_file) => {
                    if dest
                        .extension()
                        .and_then(|e| e.to_str())
                        .is_some_and(|e| e.eq_ignore_ascii_case("stl"))
                    {
                        match write_ebu3264_bytes(&exported_file, &st.ebu_settings) {
                            Ok(bytes) => match std::fs::write(&dest, bytes) {
                                Ok(()) => st.export_status = format!("Exported EBU STL to {}", dest.display()),
                                Err(e) => st.export_status = format!("Write error: {e}"),
                            },
                            Err(e) => st.export_status = format!("EBU STL error: {e}"),
                        }
                    } else {
                        let fps = ctx.active_framerate();
                        match ctx.format_registry.get_writer(&dest) {
                            Ok(writer) => {
                                match writer.write_file(
                                    &exported_file,
                                    &dest,
                                    &fps,
                                    Some(&st.export_encoding),
                                ) {
                                    Ok(()) => {
                                        st.export_status = format!("Exported to {}", dest.display())
                                    }
                                    Err(e) => st.export_status = format!("Export error: {e}"),
                                }
                            }
                            Err(e) => st.export_status = format!("Unsupported format: {e}"),
                        }
                    }
                }
                Err(e) => st.export_status = format!("Filter error: {e}"),
            }
        }
    }
    st.export_open = open;
}

fn show_fonts_collector_dialog(
    egui_ctx: &egui::Context,
    ctx: &mut AppContext,
    st: &mut StandardDialogsState,
) {
    if !st.fonts_collector_open {
        return;
    }
    let mut open = st.fonts_collector_open;
    let mut run = false;
    egui::Window::new(tr("Fonts Collector"))
        .open(&mut open)
        .default_size([560.0, 420.0])
        .show(egui_ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label(tr("Action:"));
                egui::ComboBox::from_id_salt("fc_action_combo")
                    .selected_text(format!("{:?}", st.fc_action))
                    .show_ui(ui, |ui| {
                        for a in [
                            FontsCollectorAction::CheckOnly,
                            FontsCollectorAction::CopyToFolder,
                            FontsCollectorAction::CopyToScriptFolder,
                            FontsCollectorAction::ZipArchive,
                            FontsCollectorAction::Symlink,
                        ] {
                            ui.selectable_value(&mut st.fc_action, a, format!("{a:?}"));
                        }
                    });
            });
            if st.fc_action != FontsCollectorAction::CheckOnly {
                ui.horizontal(|ui| {
                    ui.label(tr("Destination:"));
                    ui.text_edit_singleline(&mut st.fc_dest_dir);
                    if ui.button(tr("Browse...")).clicked() {
                        if let Some(d) = native_pick_folder("Fonts Destination Folder") {
                            st.fc_dest_dir = d.to_string_lossy().into_owned();
                        }
                    }
                });
            }
            if ui.button(tr("Start")).clicked() {
                run = true;
            }
            ui.separator();
            if let Some(ref rep) = st.fc_report {
                ui.label(format!(
                    "Found: {} | Missing: {} | Copied: {}",
                    rep.found_fonts.len(),
                    rep.missing_fonts.len(),
                    rep.copied_files.len()
                ));
                ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
                    for line in &rep.log_lines {
                        ui.label(RichText::new(line).monospace().small());
                    }
                });
            }
        });
    if run {
        let lister = FontFileLister::new();
        let dest = if st.fc_dest_dir.trim().is_empty() {
            ctx.subs
                .filename()
                .and_then(|p| p.parent())
                .map(PathBuf::from)
        } else {
            Some(PathBuf::from(st.fc_dest_dir.trim()))
        };
        match collect_fonts(ctx.subs.file(), &lister, st.fc_action, dest.as_deref()) {
            Ok(rep) => st.fc_report = Some(rep),
            Err(e) => ctx.set_status(format!("Fonts Collector error: {e}")),
        }
    }
    st.fonts_collector_open = open;
}

fn show_jump_to_dialog(
    egui_ctx: &egui::Context,
    ctx: &mut AppContext,
    st: &mut StandardDialogsState,
) {
    if !st.jump_to_open {
        return;
    }
    let mut open = st.jump_to_open;
    let mut should_close = false;
    egui::Window::new(tr("Jump To"))
        .open(&mut open)
        .resizable(false)
        .show(egui_ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label(tr("Frame:"));
                ui.add(egui::DragValue::new(&mut st.jump_frame).range(0..=ctx.video.frame_count().max(1) - 1));
                if ui.button(tr("Jump Frame")).clicked() {
                    ctx.video.jump_to_frame(st.jump_frame);
                    ctx.sync_audio_keyframes_and_video_pos();
                    should_close = true;
                }
            });
            ui.horizontal(|ui| {
                ui.label(tr("Time:"));
                ui.text_edit_singleline(&mut st.jump_time_buf);
                if ui.button(tr("Jump Time")).clicked() {
                    let ms = Time::from_ass_str(&st.jump_time_buf).ms();
                    ctx.video.jump_to_time(ms, TimeMode::Exact);
                    ctx.sync_audio_keyframes_and_video_pos();
                    should_close = true;
                }
            });
        });
    st.jump_to_open = open && !should_close;
}

fn show_kanji_timer_dialog(
    egui_ctx: &egui::Context,
    ctx: &mut AppContext,
    st: &mut StandardDialogsState,
) {
    if !st.kanji_timer_open {
        return;
    }
    let mut open = st.kanji_timer_open;
    let styles: Vec<String> = ctx
        .subs
        .file()
        .styles
        .iter()
        .map(|s| s.name.clone())
        .collect();

    egui::Window::new(tr("Kanji Timer"))
        .open(&mut open)
        .default_size([500.0, 340.0])
        .show(egui_ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label(tr("Source Style (Timed):"));
                egui::ComboBox::from_id_salt("kt_src_style")
                    .selected_text(&st.kt_src_style)
                    .show_ui(ui, |ui| {
                        for s in &styles {
                            ui.selectable_value(&mut st.kt_src_style, s.clone(), s);
                        }
                    });
                ui.label(tr("Dest Style (Untimed):"));
                egui::ComboBox::from_id_salt("kt_dst_style")
                    .selected_text(&st.kt_dst_style)
                    .show_ui(ui, |ui| {
                        for s in &styles {
                            ui.selectable_value(&mut st.kt_dst_style, s.clone(), s);
                        }
                    });
            });

            if ui.button(tr("Start / Load Pair")).clicked() {
                let events = &ctx.subs.file().events;
                let src = events
                    .iter()
                    .enumerate()
                    .find(|(_, e)| !e.comment && e.style == st.kt_src_style);
                let dst = events
                    .iter()
                    .enumerate()
                    .find(|(_, e)| !e.comment && e.style == st.kt_dst_style);
                if let (Some((si, se)), Some((di, de))) = (src, dst) {
                    st.kt_src_idx = si;
                    st.kt_dst_idx = di;
                    let syls = AssFile::parse_karaoke_syllables(se);
                    st.kt_matcher.set_input_data(syls, de.get_stripped_text());
                    st.kt_matcher.auto_match_japanese();
                    st.kt_status = format!("Loaded src row {} -> dst row {}", si + 1, di + 1);
                } else {
                    st.kt_status = "No matching source/destination lines found.".to_string();
                }
            }

            ui.separator();
            let src_sel: String = st
                .kt_matcher
                .current_source_selection()
                .iter()
                .map(|s| s.text.as_str())
                .collect();
            let dst_sel = st.kt_matcher.current_destination_selection().to_string();
            ui.label(format!("Source selection: [{src_sel}]"));
            ui.label(format!("Dest selection:   [{dst_sel}]"));
            ui.label(format!("Preview output:   {}", st.kt_matcher.get_output_line()));

            ui.horizontal(|ui| {
                if ui.button(tr("Src +")).clicked() {
                    st.kt_matcher.increase_source_match();
                }
                if ui.button(tr("Src -")).clicked() {
                    st.kt_matcher.decrease_source_match();
                }
                if ui.button(tr("Dst +")).clicked() {
                    st.kt_matcher.increase_destination_match();
                }
                if ui.button(tr("Dst -")).clicked() {
                    st.kt_matcher.decrease_destination_match();
                }
                if ui.button(tr("Auto-Match")).clicked() {
                    st.kt_matcher.auto_match_japanese();
                }
                if ui.button(tr("Accept Link")).clicked() {
                    st.kt_matcher.accept_match();
                    st.kt_matcher.auto_match_japanese();
                }
                if ui.button(tr("Undo Link")).clicked() {
                    st.kt_matcher.undo_match();
                }
            });

            if ui.button(tr("Apply Matched Karaoke to Dest Line")).clicked() {
                let out = st.kt_matcher.get_output_line();
                if let Some(ev) = ctx.subs.file_mut().events.get_mut(st.kt_dst_idx) {
                    ev.text = out;
                    ctx.subs.commit("kanji timer", CommitType::DIAG_TEXT, None);
                    ctx.sync_subtitles_provider();
                    st.kt_status = "Applied kanji timing.".to_string();
                }
            }
            if !st.kt_status.is_empty() {
                ui.label(&st.kt_status);
            }
        });
    st.kanji_timer_open = open;
}

fn show_log_viewer_dialog(egui_ctx: &egui::Context, st: &mut StandardDialogsState) {
    if !st.log_viewer_open {
        return;
    }
    let mut open = st.log_viewer_open;
    egui::Window::new(tr("Log Viewer"))
        .open(&mut open)
        .default_size([560.0, 340.0])
        .show(egui_ctx, |ui| {
            ui.horizontal(|ui| {
                if ui.button(tr("Copy All")).clicked() {
                    ui.ctx().copy_text(st.log_entries.join("\n"));
                }
                if ui.button(tr("Clear")).clicked() {
                    st.log_entries.clear();
                }
            });
            ui.separator();
            ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
                for line in &st.log_entries {
                    ui.label(RichText::new(line).monospace().small());
                }
            });
        });
    st.log_viewer_open = open;
}

fn show_paste_over_dialog(
    egui_ctx: &egui::Context,
    ctx: &mut AppContext,
    st: &mut StandardDialogsState,
) {
    if !st.paste_over_open {
        return;
    }
    let mut open = st.paste_over_open;
    let mut do_paste = false;
    let labels = [
        "Layer",
        "Start Time",
        "End Time",
        "Style",
        "Actor",
        "Margin Left",
        "Margin Right",
        "Margin Vertical",
        "Effect",
        "Text",
        "Comment",
    ];
    egui::Window::new(tr("Paste Over"))
        .open(&mut open)
        .resizable(false)
        .show(egui_ctx, |ui| {
            ui.label(tr("Select fields to overwrite from clipboard:"));
            for (i, lbl) in labels.iter().enumerate() {
                ui.checkbox(&mut st.po_fields[i], *lbl);
            }
            ui.horizontal(|ui| {
                if ui.small_button(tr("All")).clicked() {
                    st.po_fields = [true; 11];
                }
                if ui.small_button(tr("None")).clicked() {
                    st.po_fields = [false; 11];
                }
                if ui.small_button(tr("Times")).clicked() {
                    st.po_fields = [false; 11];
                    st.po_fields[1] = true;
                    st.po_fields[2] = true;
                }
                if ui.small_button(tr("Text")).clicked() {
                    st.po_fields = [false; 11];
                    st.po_fields[9] = true;
                }
            });
            ui.separator();
            if ui.button(tr("Paste Over")).clicked() {
                do_paste = true;
            }
        });

    if do_paste {
        let clip_lines: Vec<AssDialogue> = ctx
            .clipboard_text
            .lines()
            .filter_map(|l| AssDialogue::parse(l.trim()).ok())
            .collect();
        let sel = ctx.selection.sorted_selection();
        let mut applied = 0usize;
        for (i, &row) in sel.iter().enumerate() {
            let Some(src) = clip_lines.get(i) else {
                break;
            };
            if let Some(dst) = ctx.subs.file_mut().events.get_mut(row) {
                if st.po_fields[0] {
                    dst.layer = src.layer;
                }
                if st.po_fields[1] {
                    dst.start = src.start;
                }
                if st.po_fields[2] {
                    dst.end = src.end;
                }
                if st.po_fields[3] {
                    dst.style = src.style.clone();
                }
                if st.po_fields[4] {
                    dst.actor = src.actor.clone();
                }
                if st.po_fields[5] {
                    dst.margin[0] = src.margin[0];
                }
                if st.po_fields[6] {
                    dst.margin[1] = src.margin[1];
                }
                if st.po_fields[7] {
                    dst.margin[2] = src.margin[2];
                }
                if st.po_fields[8] {
                    dst.effect = src.effect.clone();
                }
                if st.po_fields[9] {
                    dst.text = src.text.clone();
                }
                if st.po_fields[10] {
                    dst.comment = src.comment;
                }
                applied += 1;
            }
        }
        if applied > 0 {
            ctx.subs.commit("paste over", CommitType::DIAG_FULL, None);
            ctx.sync_subtitles_provider();
            ctx.sync_audio_timing_from_selection();
            ctx.set_status(format!("Pasted over {applied} line(s)"));
        }
        open = false;
    }
    st.paste_over_open = open;
}

fn show_properties_dialog(
    egui_ctx: &egui::Context,
    ctx: &mut AppContext,
    st: &mut StandardDialogsState,
) {
    if !st.properties_open {
        return;
    }
    let mut open = st.properties_open;
    let mut save = false;
    egui::Window::new(tr("Script Properties"))
        .open(&mut open)
        .default_size([440.0, 440.0])
        .show(egui_ctx, |ui| {
            let row = |ui: &mut Ui, lbl: &str, buf: &mut String| {
                ui.horizontal(|ui| {
                    ui.label(lbl);
                    ui.text_edit_singleline(buf);
                });
            };
            row(ui, "Title:", &mut st.prop_title);
            row(ui, "Original Script:", &mut st.prop_script);
            row(ui, "Translation:", &mut st.prop_translation);
            row(ui, "Editing:", &mut st.prop_editing);
            row(ui, "Timing:", &mut st.prop_timing);
            row(ui, "Synch Point:", &mut st.prop_synch);
            row(ui, "Updated By:", &mut st.prop_updated_by);
            row(ui, "Update Details:", &mut st.prop_update_details);
            ui.separator();
            ui.horizontal(|ui| {
                ui.label(tr("Resolution:"));
                ui.add(egui::DragValue::new(&mut st.prop_res_x).range(1..=16384));
                ui.label("x");
                ui.add(egui::DragValue::new(&mut st.prop_res_y).range(1..=16384));
                if ui
                    .add_enabled(ctx.video.is_loaded(), egui::Button::new(tr("From Video")))
                    .clicked()
                {
                    let (vw, vh) = ctx.video.display_resolution();
                    st.prop_res_x = vw as i32;
                    st.prop_res_y = vh as i32;
                }
            });
            ui.horizontal(|ui| {
                ui.label(tr("Wrap Style:"));
                egui::ComboBox::from_id_salt("prop_wrap_combo")
                    .selected_text(format!("Mode {}", st.prop_wrap_style))
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut st.prop_wrap_style, 0, tr("0: Smart (top wider)"));
                        ui.selectable_value(&mut st.prop_wrap_style, 1, tr("1: End-of-line"));
                        ui.selectable_value(&mut st.prop_wrap_style, 2, tr("2: No word wrap"));
                        ui.selectable_value(&mut st.prop_wrap_style, 3, tr("3: Smart (bottom wider)"));
                    });
            });
            ui.checkbox(&mut st.prop_scaled_bs, tr("Scale Border and Shadow"));
            ui.horizontal(|ui| {
                ui.label(tr("YCbCr Matrix:"));
                egui::ComboBox::from_id_salt("prop_ycbcr_combo")
                    .selected_text(&st.prop_ycbcr)
                    .show_ui(ui, |ui| {
                        for m in ["None", "TV.601", "PC.601", "TV.709", "PC.709", "TV.240M", "PC.240M", "TV.FCC", "PC.FCC"] {
                            ui.selectable_value(&mut st.prop_ycbcr, m.to_string(), m);
                        }
                    });
            });
            ui.separator();
            if ui.button(tr("OK")).clicked() {
                save = true;
            }
        });

    if save {
        let f = ctx.subs.file_mut();
        f.set_script_info("Title", &st.prop_title);
        f.set_script_info("Original Script", &st.prop_script);
        f.set_script_info("Original Translation", &st.prop_translation);
        f.set_script_info("Original Editing", &st.prop_editing);
        f.set_script_info("Original Timing", &st.prop_timing);
        f.set_script_info("Synch Point", &st.prop_synch);
        f.set_script_info("Script Updated By", &st.prop_updated_by);
        f.set_script_info("Update Details", &st.prop_update_details);
        f.set_script_info("PlayResX", &st.prop_res_x.to_string());
        f.set_script_info("PlayResY", &st.prop_res_y.to_string());
        f.set_script_info("WrapStyle", &st.prop_wrap_style.to_string());
        f.set_script_info(
            "ScaledBorderAndShadow",
            if st.prop_scaled_bs { "yes" } else { "no" },
        );
        f.set_script_info("YCbCr Matrix", &st.prop_ycbcr);
        ctx.subs.commit("script properties", CommitType::SCRIPTINFO, None);
        ctx.sync_subtitles_provider();
        open = false;
    }
    st.properties_open = open;
}

fn show_resample_dialog(
    egui_ctx: &egui::Context,
    ctx: &mut AppContext,
    st: &mut StandardDialogsState,
) {
    if !st.resample_open {
        return;
    }
    let mut open = st.resample_open;
    let mut run = false;
    egui::Window::new(tr("Resample Resolution"))
        .open(&mut open)
        .resizable(false)
        .show(egui_ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label(tr("Source:"));
                ui.add(egui::DragValue::new(&mut st.resample_cfg.source_x).range(1..=16384));
                ui.label("x");
                ui.add(egui::DragValue::new(&mut st.resample_cfg.source_y).range(1..=16384));
            });
            ui.horizontal(|ui| {
                ui.label(tr("Destination:"));
                ui.add(egui::DragValue::new(&mut st.resample_cfg.dest_x).range(1..=16384));
                ui.label("x");
                ui.add(egui::DragValue::new(&mut st.resample_cfg.dest_y).range(1..=16384));
                if ui
                    .add_enabled(ctx.video.is_loaded(), egui::Button::new(tr("From Video")))
                    .clicked()
                {
                    let (vw, vh) = ctx.video.display_resolution();
                    st.resample_cfg.dest_x = vw as i32;
                    st.resample_cfg.dest_y = vh as i32;
                }
            });
            ui.horizontal(|ui| {
                ui.label(tr("AR Mode:"));
                egui::ComboBox::from_id_salt("resample_ar_mode")
                    .selected_text(format!("{:?}", st.resample_cfg.ar_mode))
                    .show_ui(ui, |ui| {
                        for m in [
                            ResampleARMode::Stretch,
                            ResampleARMode::AddBorder,
                            ResampleARMode::RemoveBorder,
                            ResampleARMode::Manual,
                        ] {
                            ui.selectable_value(&mut st.resample_cfg.ar_mode, m, format!("{m:?}"));
                        }
                    });
            });
            ui.horizontal(|ui| {
                ui.label(tr("Margins (L/R/T/B):"));
                for m in &mut st.resample_cfg.margin {
                    ui.add(egui::DragValue::new(m).range(-4000..=4000));
                }
            });
            ui.checkbox(&mut st.resample_change_matrix, tr("Convert YCbCr Colorspace Matrix"));
            if st.resample_change_matrix {
                ui.horizontal(|ui| {
                    ui.label(tr("From:"));
                    egui::ComboBox::from_id_salt("resamp_src_m")
                        .selected_text(format!("{:?}", st.resample_src_matrix))
                        .show_ui(ui, |ui| {
                            for m in [YCbCrMatrix::Smpte170M, YCbCrMatrix::Bt709, YCbCrMatrix::Fcc, YCbCrMatrix::Smpte240M] {
                                ui.selectable_value(&mut st.resample_src_matrix, m, format!("{m:?}"));
                            }
                        });
                    ui.label(tr("To:"));
                    egui::ComboBox::from_id_salt("resamp_dst_m")
                        .selected_text(format!("{:?}", st.resample_dst_matrix))
                        .show_ui(ui, |ui| {
                            for m in [YCbCrMatrix::Smpte170M, YCbCrMatrix::Bt709, YCbCrMatrix::Fcc, YCbCrMatrix::Smpte240M] {
                                ui.selectable_value(&mut st.resample_dst_matrix, m, format!("{m:?}"));
                            }
                        });
                });
            }
            ui.separator();
            if ui.button(tr("Resample")).clicked() {
                run = true;
            }
        });
    if run {
        st.resample_cfg.matrix_conversion = if st.resample_change_matrix {
            Some((
                (st.resample_src_matrix, YCbCrRange::Mpeg),
                (st.resample_dst_matrix, YCbCrRange::Mpeg),
            ))
        } else {
            None
        };
        match resample_resolution(ctx.subs.file_mut(), st.resample_cfg.clone()) {
            Ok(()) => {
                ctx.subs.commit(
                    "resample resolution",
                    CommitType::SCRIPTINFO | CommitType::STYLES | CommitType::DIAG_FULL,
                    None,
                );
                ctx.sync_subtitles_provider();
                ctx.set_status("Resampled resolution");
                open = false;
            }
            Err(e) => ctx.set_status(format!("Resample error: {e}")),
        }
    }
    st.resample_open = open;
}

fn show_search_replace_dialog(
    egui_ctx: &egui::Context,
    ctx: &mut AppContext,
    st: &mut StandardDialogsState,
) {
    if !st.search_replace_open {
        return;
    }
    let mut open = st.search_replace_open;
    let title = if st.search_show_replace {
        "Replace"
    } else {
        "Find"
    };
    egui::Window::new(title)
        .open(&mut open)
        .default_size([440.0, 260.0])
        .show(egui_ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label(tr("Find what:"));
                ui.text_edit_singleline(&mut st.search_settings.find);
            });
            if st.search_show_replace {
                ui.horizontal(|ui| {
                    ui.label(tr("Replace with:"));
                    ui.text_edit_singleline(&mut st.search_settings.replace_with);
                });
            }
            ui.horizontal_wrapped(|ui| {
                ui.checkbox(&mut st.search_settings.match_case, tr("Match case"));
                ui.checkbox(&mut st.search_settings.use_regex, tr("Regular expression"));
                ui.checkbox(&mut st.search_settings.skip_comments, tr("Skip comments"));
                ui.checkbox(&mut st.search_settings.skip_tags, tr("Skip override tags"));
                ui.checkbox(&mut st.search_settings.affect_selected, tr("Selected lines only"));
                ui.checkbox(&mut st.search_settings.exact_match, tr("Exact match"));
            });
            ui.horizontal(|ui| {
                ui.label(tr("In field:"));
                for (f, lbl) in [
                    (SearchField::Text, "Text"),
                    (SearchField::Style, "Style"),
                    (SearchField::Actor, "Actor"),
                    (SearchField::Effect, "Effect"),
                ] {
                    ui.selectable_value(&mut st.search_settings.field, f, lbl);
                }
            });
            ui.separator();
            ui.horizontal(|ui| {
                if ui.button(tr("Find Next")).clicked() {
                    ctx.search_engine.configure(st.search_settings.clone());
                    let start_line = ctx.selection.active_line_idx.unwrap_or(0);
                    let start_byte = ctx.edit_sel_end;
                    match ctx.search_engine.find_next(
                        ctx.subs.file(),
                        Some(&ctx.selection.selected_indices),
                        start_line,
                        start_byte,
                    ) {
                        Ok(Some(m)) => {
                            let mut sel = BTreeSet::new();
                            sel.insert(m.line_idx);
                            ctx.selection.set_selection(sel, Some(m.line_idx));
                            ctx.edit_sel_start = m.start;
                            ctx.edit_sel_end = m.end;
                            ctx.refresh_original_text();
                            st.search_status = format!("Found on line {}", m.line_idx + 1);
                        }
                        Ok(None) => st.search_status = "No match found.".to_string(),
                        Err(e) => st.search_status = format!("Error: {e}"),
                    }
                }
                if st.search_show_replace && ui.button(tr("Replace Next")).clicked() {
                    ctx.search_engine.configure(st.search_settings.clone());
                    let start_line = ctx.selection.active_line_idx.unwrap_or(0);
                    let sel_clone = ctx.selection.selected_indices.clone();
                    match ctx.search_engine.replace_next(
                        ctx.subs.file_mut(),
                        Some(&sel_clone),
                        start_line,
                        ctx.edit_sel_start,
                    ) {
                        Ok(Some(m)) => {
                            ctx.subs.commit("replace", CommitType::DIAG_FULL, None);
                            ctx.sync_subtitles_provider();
                            let mut sel = BTreeSet::new();
                            sel.insert(m.line_idx);
                            ctx.selection.set_selection(sel, Some(m.line_idx));
                            ctx.edit_sel_start = m.start;
                            ctx.edit_sel_end = m.end;
                            st.search_status = format!("Replaced on line {}", m.line_idx + 1);
                        }
                        Ok(None) => st.search_status = "No match found.".to_string(),
                        Err(e) => st.search_status = format!("Error: {e}"),
                    }
                }
                if st.search_show_replace && ui.button(tr("Replace All")).clicked() {
                    ctx.search_engine.configure(st.search_settings.clone());
                    let sel_clone = ctx.selection.selected_indices.clone();
                    match ctx
                        .search_engine
                        .replace_all(ctx.subs.file_mut(), Some(&sel_clone))
                    {
                        Ok(cnt) => {
                            if cnt > 0 {
                                ctx.subs.commit("replace all", CommitType::DIAG_FULL, None);
                                ctx.sync_subtitles_provider();
                            }
                            st.search_status = format!("Replaced {cnt} occurrence(s).");
                        }
                        Err(e) => st.search_status = format!("Error: {e}"),
                    }
                }
            });
            if !st.search_status.is_empty() {
                ui.label(&st.search_status);
            }
        });
    st.search_replace_open = open;
}

fn show_select_lines_dialog(
    egui_ctx: &egui::Context,
    ctx: &mut AppContext,
    st: &mut StandardDialogsState,
) {
    if !st.select_lines_open {
        return;
    }
    let mut open = st.select_lines_open;
    let mut run = false;
    egui::Window::new(tr("Select Lines"))
        .open(&mut open)
        .default_size([400.0, 260.0])
        .show(egui_ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label(tr("Match:"));
                ui.text_edit_singleline(&mut st.sl_text);
            });
            ui.horizontal_wrapped(|ui| {
                ui.checkbox(&mut st.sl_match_case, tr("Match case"));
                ui.checkbox(&mut st.sl_regex, tr("Regex"));
                ui.checkbox(&mut st.sl_invert, tr("Doesn't match"));
                ui.checkbox(&mut st.sl_dialogue, tr("Dialogue"));
                ui.checkbox(&mut st.sl_comments, tr("Comments"));
            });
            ui.horizontal(|ui| {
                ui.label(tr("Field:"));
                for (f, lbl) in [
                    (SearchField::Text, "Text"),
                    (SearchField::Style, "Style"),
                    (SearchField::Actor, "Actor"),
                    (SearchField::Effect, "Effect"),
                ] {
                    ui.selectable_value(&mut st.sl_field, f, lbl);
                }
            });
            ui.horizontal(|ui| {
                ui.label(tr("Action:"));
                ui.selectable_value(&mut st.sl_action, 0, tr("Set"));
                ui.selectable_value(&mut st.sl_action, 1, tr("Add"));
                ui.selectable_value(&mut st.sl_action, 2, tr("Subtract"));
                ui.selectable_value(&mut st.sl_action, 3, tr("Intersect"));
            });
            ui.separator();
            if ui.button(tr("OK")).clicked() {
                run = true;
            }
        });

    if run {
        let mut matched = BTreeSet::new();
        let regex = if st.sl_regex {
            match regex::RegexBuilder::new(&st.sl_text).case_insensitive(!st.sl_match_case).build() {
                Ok(pattern) => Some(pattern),
                Err(e) => {
                    ctx.set_status(e.to_string());
                    return;
                }
            }
        } else { None };
        let needle_lower = st.sl_text.to_lowercase();
        for (i, ev) in ctx.subs.file().events.iter().enumerate() {
            if ev.comment && !st.sl_comments {
                continue;
            }
            if !ev.comment && !st.sl_dialogue {
                continue;
            }
            let hay = match st.sl_field {
                SearchField::Text => &ev.text,
                SearchField::Style => &ev.style,
                SearchField::Actor => &ev.actor,
                SearchField::Effect => &ev.effect,
            };
            let hit = if let Some(re) = &regex { re.is_match(hay) } else if st.sl_text.is_empty() {
                true
            } else if st.sl_match_case {
                hay.contains(&st.sl_text)
            } else {
                hay.to_lowercase().contains(&needle_lower)
            };
            if hit ^ st.sl_invert {
                matched.insert(i);
            }
        }
        let next_sel = match st.sl_action {
            0 => matched,
            1 => ctx.selection.selected_indices.union(&matched).copied().collect(),
            2 => ctx.selection.selected_indices.difference(&matched).copied().collect(),
            _ => ctx.selection.selected_indices.intersection(&matched).copied().collect(),
        };
        let active = next_sel.iter().next().copied();
        ctx.selection.set_selection(next_sel, active);
        ctx.clamp_selection();
        ctx.refresh_original_text();
        ctx.sync_audio_timing_from_selection();
        ctx.set_status(format!(
            "Selected {} line(s)",
            ctx.selection.selected_indices.len()
        ));
        open = false;
    }
    st.select_lines_open = open;
}

fn show_shift_times_dialog(
    egui_ctx: &egui::Context,
    ctx: &mut AppContext,
    st: &mut StandardDialogsState,
) {
    if !st.shift_times_open {
        return;
    }
    let mut open = st.shift_times_open;
    let mut apply = false;
    egui::Window::new(tr("Shift Times"))
        .open(&mut open)
        .resizable(false)
        .show(egui_ctx, |ui| {
            ui.horizontal(|ui| {
                ui.radio_value(&mut st.shift_by_frames, false, tr("Time:"));
                ui.add_enabled(
                    !st.shift_by_frames,
                    egui::TextEdit::singleline(&mut st.shift_time_buf).desired_width(90.0),
                );
            });
            ui.horizontal(|ui| {
                ui.radio_value(&mut st.shift_by_frames, true, tr("Frames:"));
                ui.add_enabled(
                    st.shift_by_frames,
                    egui::DragValue::new(&mut st.shift_frames).range(0..=1_000_000),
                );
            });
            ui.horizontal(|ui| {
                ui.radio_value(&mut st.shift_backward, false, tr("Forward"));
                ui.radio_value(&mut st.shift_backward, true, tr("Backward"));
            });
            ui.separator();
            ui.label(tr("Affect:"));
            ui.radio_value(&mut st.shift_affect, 0, tr("All rows"));
            ui.radio_value(&mut st.shift_affect, 1, tr("Selected rows"));
            ui.radio_value(&mut st.shift_affect, 2, tr("Selection onward"));
            ui.separator();
            ui.label(tr("Times:"));
            ui.radio_value(&mut st.shift_times, 0, tr("Start and End times"));
            ui.radio_value(&mut st.shift_times, 1, tr("Start times only"));
            ui.radio_value(&mut st.shift_times, 2, tr("End times only"));
            ui.separator();
            if ui.button(tr("OK")).clicked() {
                apply = true;
            }
        });

    if apply {
        let sign = if st.shift_backward { -1 } else { 1 };
        let delta_ms = Time::from_ass_str(&st.shift_time_buf).ms() * sign;
        let delta_frames = st.shift_frames * sign;
        let fps = ctx.active_framerate();
        let first_sel = ctx
            .selection
            .selected_indices
            .iter()
            .next()
            .copied()
            .unwrap_or(0);
        let sel = ctx.selection.selected_indices.clone();

        for (i, ev) in ctx.subs.file_mut().events.iter_mut().enumerate() {
            let include = match st.shift_affect {
                0 => true,
                1 => sel.contains(&i),
                _ => i >= first_sel,
            };
            if !include {
                continue;
            }
            if st.shift_times == 0 || st.shift_times == 1 {
                let ns = if st.shift_by_frames && fps.is_loaded() {
                    let f = fps.frame_at_time(ev.start.ms(), TimeMode::Start) + delta_frames;
                    fps.time_at_frame(f.max(0), TimeMode::Start)
                } else {
                    ev.start.ms() + delta_ms
                };
                ev.start = Time::new(ns);
            }
            if st.shift_times == 0 || st.shift_times == 2 {
                let ne = if st.shift_by_frames && fps.is_loaded() {
                    let f = fps.frame_at_time(ev.end.ms(), TimeMode::End) + delta_frames;
                    fps.time_at_frame(f.max(0), TimeMode::End)
                } else {
                    ev.end.ms() + delta_ms
                };
                ev.end = Time::new(ne.max(ev.start.ms()));
            }
        }
        ctx.subs.commit("shift times", CommitType::DIAG_TIME, None);
        ctx.sync_subtitles_provider();
        ctx.sync_audio_timing_from_selection();
        open = false;
    }
    st.shift_times_open = open;
}

fn show_spellchecker_dialog(
    egui_ctx: &egui::Context,
    ctx: &mut AppContext,
    st: &mut StandardDialogsState,
) {
    if !st.spellchecker_open {
        return;
    }
    let mut open = st.spellchecker_open;
    egui::Window::new(tr("Spell Checker"))
        .open(&mut open)
        .default_size([440.0, 320.0])
        .show(egui_ctx, |ui| {
            ui.horizontal(|ui| {
                ui.checkbox(&mut st.spell_skip_comments, tr("Skip comments"));
                ui.checkbox(&mut st.spell_skip_upper, tr("Skip UPPERCASE"));
                if ui.button(tr("Scan Subtitles")).clicked() {
                    st.spell_errors = st.spell_checker.check_file(
                        ctx.subs.file(),
                        &SpellCheckOptions {
                            skip_comments: st.spell_skip_comments,
                            skip_uppercase: st.spell_skip_upper,
                        },
                    );
                    st.spell_cursor = 0;
                    st.spell_replace_buf = st
                        .spell_errors
                        .first()
                        .and_then(|e| e.suggestions.first().cloned())
                        .unwrap_or_default();
                }
            });
            ui.separator();

            if let Some(err) = st.spell_errors.get(st.spell_cursor).cloned() {
                ui.label(format!(
                    "Error {}/{} — Row {}: \"{}\"",
                    st.spell_cursor + 1,
                    st.spell_errors.len(),
                    err.row,
                    err.word
                ));
                ui.horizontal(|ui| {
                    ui.label(tr("Replace with:"));
                    ui.text_edit_singleline(&mut st.spell_replace_buf);
                });
                ui.label(tr("Suggestions:"));
                ScrollArea::vertical().max_height(110.0).show(ui, |ui| {
                    for s in &err.suggestions {
                        ui.selectable_value(&mut st.spell_replace_buf, s.clone(), s);
                    }
                });
                ui.horizontal(|ui| {
                    if ui.button(tr("Replace")).clicked() && !st.spell_replace_buf.is_empty() {
                        let line_idx = err.row.saturating_sub(1);
                        if let Some(ev) = ctx.subs.file_mut().events.get_mut(line_idx) {
                            if err.end_byte <= ev.text.len()
                                && ev.text.is_char_boundary(err.start_byte)
                                && ev.text.is_char_boundary(err.end_byte)
                            {
                                ev.text.replace_range(
                                    err.start_byte..err.end_byte,
                                    &st.spell_replace_buf,
                                );
                                ctx.subs.commit("spellcheck", CommitType::DIAG_TEXT, None);
                                ctx.sync_subtitles_provider();
                            }
                        }
                        st.spell_cursor += 1;
                    }
                    if ui.button(tr("Ignore")).clicked() {
                        st.spell_cursor += 1;
                    }
                    if ui.button(tr("Add to Dictionary")).clicked() {
                        st.spell_checker.add_word(&err.word);
                        st.spell_cursor += 1;
                    }
                });
            } else {
                ui.label(tr("No spelling errors remaining."));
            }
        });
    st.spellchecker_open = open;
}

struct StylePreview {
    draft: AssStyle,
    text: String,
    size: (u32, u32),
    pixels_per_point: f32,
    commit_id: i32,
    texture: egui::TextureHandle,
}

fn show_style_preview(
    ui: &mut Ui,
    ctx: &AppContext,
    draft: &AssStyle,
    text: &str,
    cache: &mut Option<StylePreview>,
) {
    let width = ui.available_width().clamp(120.0, 1200.0);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, 80.0), egui::Sense::hover());
    if !ui.is_rect_visible(rect) {
        return;
    }
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 4.0, Color32::from_rgb(34, 41, 54));
    let ppp = ui.ctx().pixels_per_point();
    let size = ((rect.width() * ppp).round() as u32, (rect.height() * ppp).round() as u32);
    let commit_id = ctx.subs.commit_id();
    let fresh = cache.as_ref().is_some_and(|preview| {
        preview.draft == *draft && preview.text == text && preview.size == size
            && preview.pixels_per_point == ppp && preview.commit_id == commit_id
    });
    if !fresh {
        let Some(rgba) = ctx.subs_provider.render_style_preview(draft, text, size, ppp) else {
            return;
        };
        let image = egui::ColorImage::from_rgba_premultiplied([size.0 as usize, size.1 as usize], &rgba);
        let texture = if let Some(mut old) = cache.take() {
            old.texture.set(image, egui::TextureOptions::LINEAR);
            old.texture
        } else {
            ui.ctx().load_texture("ass-style-preview", image, egui::TextureOptions::LINEAR)
        };
        *cache = Some(StylePreview {
            draft: draft.clone(),
            text: text.to_owned(),
            size,
            pixels_per_point: ppp,
            commit_id,
            texture,
        });
    }
    if let Some(preview) = cache {
        let uv = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
        painter.image(preview.texture.id(), rect, uv, Color32::WHITE);
    }
}

fn show_style_editor_dialog(
    egui_ctx: &egui::Context,
    ctx: &mut AppContext,
    st: &mut StandardDialogsState,
) {
    if !st.style_editor_open {
        return;
    }
    let mut open = st.style_editor_open;
    let mut apply = false;
    let mut ok = false;

    egui::Window::new(format!("{} — {}", tr("Style Editor"), st.style_editor_draft.name))
        .open(&mut open)
        .default_size([560.0, 520.0])
        .show(egui_ctx, |ui| {
            let s = &mut st.style_editor_draft;
            ScrollArea::vertical().max_height((egui_ctx.screen_rect().height()-170.0).clamp(240.0,720.0)).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(tr("Style Name:"));
                    ui.text_edit_singleline(&mut s.name);
                });
                ui.horizontal(|ui| {
                    ui.label(tr("Font:"));
                    ui.text_edit_singleline(&mut s.font);
                    ui.label(tr("Size:"));
                    ui.add(egui::DragValue::new(&mut s.fontsize).range(1.0..=400.0));
                });
                ui.horizontal(|ui| {
                    ui.checkbox(&mut s.bold, tr("Bold"));
                    ui.checkbox(&mut s.italic, tr("Italic"));
                    ui.checkbox(&mut s.underline, tr("Underline"));
                    ui.checkbox(&mut s.strikeout, tr("Strikeout"));
                });
                ui.separator();

                let color_row = |ui: &mut Ui, label: &str, c: &mut Color| {
                    ui.horizontal(|ui| {
                        ui.label(tr(label));
                        let mut rgb = [c.r, c.g, c.b];
                        if ui.color_edit_button_srgb(&mut rgb).changed() {
                            c.r = rgb[0];
                            c.g = rgb[1];
                            c.b = rgb[2];
                        }
                        ui.label(tr("Alpha:"));
                        ui.add(egui::DragValue::new(&mut c.a).range(0..=255));
                    });
                };
                color_row(ui, "Primary:", &mut s.primary);
                color_row(ui, "Secondary:", &mut s.secondary);
                color_row(ui, "Outline:", &mut s.outline);
                color_row(ui, "Shadow:", &mut s.shadow);

                ui.separator();
                ui.horizontal(|ui| {
                    ui.label(tr("Scale X%:"));
                    ui.add(egui::DragValue::new(&mut s.scalex).range(1.0..=1000.0));
                    ui.label(tr("Scale Y%:"));
                    ui.add(egui::DragValue::new(&mut s.scaley).range(1.0..=1000.0));
                    ui.label(tr("Spacing:"));
                    ui.add(egui::DragValue::new(&mut s.spacing).range(-100.0..=100.0));
                    ui.label(tr("Angle:"));
                    ui.add(egui::DragValue::new(&mut s.angle).range(-360.0..=360.0));
                });
                ui.horizontal(|ui| {
                    ui.label(tr("Outline:"));
                    ui.add(egui::DragValue::new(&mut s.outline_w).range(0.0..=50.0).speed(0.1));
                    ui.label(tr("Shadow:"));
                    ui.add(egui::DragValue::new(&mut s.shadow_w).range(0.0..=50.0).speed(0.1));
                    ui.radio_value(&mut s.borderstyle, 1, tr("Outline"));
                    ui.radio_value(&mut s.borderstyle, 3, tr("Opaque Box"));
                });
                ui.horizontal(|ui| {
                    ui.label(tr("Margins L/R/V:"));
                    for m in &mut s.margin {
                        ui.add(egui::DragValue::new(m).range(0..=9999));
                    }
                    ui.label(tr("Encoding:"));
                    ui.add(egui::DragValue::new(&mut s.encoding).range(0..=255));
                });

                // 3x3 Alignment grid (ASS numpad 7..9 / 4..6 / 1..3)
                ui.label(tr("Alignment:"));
                for row in [[7, 8, 9], [4, 5, 6], [1, 2, 3]] {
                    ui.horizontal(|ui| {
                        for an in row {
                            ui.selectable_value(&mut s.alignment, an, format!("\\an{an}"));
                        }
                    });
                }

                // Live Preview Box
                ui.separator();
                ui.label(tr("Live Preview:"));
                ui.text_edit_singleline(&mut st.style_editor_preview_text);
                show_style_preview(ui, ctx, s, &st.style_editor_preview_text, &mut st.style_preview);
            });

            ui.separator();
            ui.horizontal(|ui| {
                if ui.button(tr("Apply")).clicked() {
                    apply = true;
                }
                if ui.button(tr("OK")).clicked() {
                    ok = true;
                }
            });
        });

    if apply || ok {
        let mut updated = st.style_editor_draft.clone();
        updated.update_data();
        let old_name = st.style_editor_orig_name.clone();
        let f = ctx.subs.file_mut();
        if let Some(existing) = f
            .styles
            .iter_mut()
            .find(|s| s.name.eq_ignore_ascii_case(&old_name))
        {
            *existing = updated.clone();
        } else {
            f.styles.push(updated.clone());
        }
        if !old_name.eq_ignore_ascii_case(&updated.name) {
            for ev in &mut f.events {
                if ev.style.eq_ignore_ascii_case(&old_name) {
                    ev.style = updated.name.clone();
                }
            }
            st.style_editor_orig_name = updated.name;
        }
        ctx.subs.commit("edit style", CommitType::STYLES, None);
        ctx.sync_subtitles_provider();
        if ok {
            open = false;
        }
    }
    st.style_editor_open = open;
}

fn show_style_manager_dialog(
    egui_ctx: &egui::Context,
    ctx: &mut AppContext,
    st: &mut StandardDialogsState,
) {
    if !st.style_manager_open {
        return;
    }
    let mut open = st.style_manager_open;
    let mut edit_style_name: Option<String> = None;

    egui::Window::new(tr("Styles Manager"))
        .open(&mut open)
        .default_size([620.0, 400.0])
        .show(egui_ctx, |ui| {
            ui.columns(2, |cols| {
                // Left: Storage catalog
                cols[0].label(RichText::new(tr("Storage Catalog")).strong());
                ScrollArea::vertical()
                    .id_salt("sm_storage_scroll")
                    .max_height(260.0)
                    .show(&mut cols[0], |ui| {
                        for (i, s) in st.style_storage.styles.iter().enumerate() {
                            let sel = st.sm_selected_storage == Some(i);
                            if ui.selectable_label(sel, &s.name).clicked() {
                                st.sm_selected_storage = Some(i);
                            }
                        }
                    });
                cols[0].horizontal(|ui| {
                    if ui.button(tr("Copy to Script ->")).clicked() {
                        if let Some(idx) = st.sm_selected_storage {
                            if let Some(s) = st.style_storage.styles.get(idx).cloned() {
                                if ctx.subs.file().get_style(&s.name).is_none() {
                                    ctx.subs.file_mut().styles.push(s);
                                    ctx.subs.commit("copy style to script", CommitType::STYLES, None);
                                }
                            }
                        }
                    }
                    if ui.button(tr("Delete")).clicked() {
                        if let Some(idx) = st.sm_selected_storage {
                            if idx < st.style_storage.styles.len() {
                                st.style_storage.styles.remove(idx);
                                st.sm_selected_storage = None;
                            }
                        }
                    }
                });

                // Right: Current Script Styles
                cols[1].label(RichText::new(tr("Current Script")).strong());
                let script_names: Vec<String> = ctx
                    .subs
                    .file()
                    .styles
                    .iter()
                    .map(|s| s.name.clone())
                    .collect();
                ScrollArea::vertical()
                    .id_salt("sm_script_scroll")
                    .max_height(260.0)
                    .show(&mut cols[1], |ui| {
                        for (i, name) in script_names.iter().enumerate() {
                            let sel = st.sm_selected_script == Some(i);
                            if ui.selectable_label(sel, name).clicked() {
                                st.sm_selected_script = Some(i);
                            }
                        }
                    });
                cols[1].horizontal_wrapped(|ui| {
                    if ui.button(tr("New")).clicked() {
                        let mut s = AssStyle::default();
                        s.name = format!("Style {}", ctx.subs.file().styles.len() + 1);
                        s.update_data();
                        let name = s.name.clone();
                        ctx.subs.file_mut().styles.push(s);
                        ctx.subs.commit("new style", CommitType::STYLES, None);
                        edit_style_name = Some(name);
                    }
                    if ui.button(tr("Edit")).clicked() {
                        if let Some(idx) = st.sm_selected_script {
                            if let Some(s) = ctx.subs.file().styles.get(idx) {
                                edit_style_name = Some(s.name.clone());
                            }
                        }
                    }
                    if ui.button(tr("Duplicate")).clicked() {
                        if let Some(idx) = st.sm_selected_script {
                            if let Some(mut s) = ctx.subs.file().styles.get(idx).cloned() {
                                s.name = format!("{} Copy", s.name);
                                s.update_data();
                                ctx.subs.file_mut().styles.push(s);
                                ctx.subs.commit("duplicate style", CommitType::STYLES, None);
                            }
                        }
                    }
                    if ui.button(tr("<- Copy to Storage")).clicked() {
                        if let Some(idx) = st.sm_selected_script {
                            if let Some(s) = ctx.subs.file().styles.get(idx).cloned() {
                                st.style_storage.styles.push(s);
                            }
                        }
                    }
                    if ui
                        .add_enabled(ctx.subs.file().styles.len() > 1, egui::Button::new(tr("Delete")))
                        .clicked()
                    {
                        if let Some(idx) = st.sm_selected_script {
                            if idx < ctx.subs.file().styles.len() {
                                ctx.subs.file_mut().styles.remove(idx);
                                ctx.subs.commit("delete style", CommitType::STYLES, None);
                                st.sm_selected_script = Some(0);
                            }
                        }
                    }
                });
            });
        });

    if let Some(name) = edit_style_name {
        st.open_style_editor(ctx, &name);
    }
    st.style_manager_open = open;
}

fn show_styling_assistant_dialog(
    egui_ctx: &egui::Context,
    ctx: &mut AppContext,
    st: &mut StandardDialogsState,
) {
    if !st.styling_assistant_open {
        return;
    }
    let mut open = st.styling_assistant_open;
    let styles: Vec<String> = ctx
        .subs
        .file()
        .styles
        .iter()
        .map(|s| s.name.clone())
        .collect();
    let cur_text = ctx
        .active_line()
        .map(|l| l.text.clone())
        .unwrap_or_default();
    let cur_style = ctx
        .active_line()
        .map(|l| l.style.clone())
        .unwrap_or_default();

    egui::Window::new(tr("Styling Assistant"))
        .open(&mut open)
        .default_size([440.0, 320.0])
        .show(egui_ctx, |ui| {
            ui.label(RichText::new(tr("Current Line:")).strong());
            ui.label(&cur_text);
            ui.label(format!("Current Style: {cur_style}"));
            ui.separator();
            ui.horizontal(|ui| {
                ui.label(tr("Type style:"));
                ui.text_edit_singleline(&mut st.sa_filter);
            });
            let q = st.sa_filter.to_ascii_lowercase();
            let mut chosen: Option<String> = None;
            ScrollArea::vertical().max_height(140.0).show(ui, |ui| {
                for s in &styles {
                    if q.is_empty() || s.to_ascii_lowercase().contains(&q) {
                        if ui.button(s).clicked() {
                            chosen = Some(s.clone());
                        }
                    }
                }
            });
            if let Some(style_name) = chosen {
                if let Some(ev) = ctx.active_line_mut() {
                    ev.style = style_name;
                    ctx.subs.commit("styling assistant", CommitType::DIAG_META, None);
                    ctx.sync_subtitles_provider();
                }
                let total = ctx.subs.file().events.len();
                ctx.selection.next_line(total);
                ctx.refresh_original_text();
            }
            ui.horizontal(|ui| {
                if ui.button(tr("Play Audio")).clicked() {
                    let r = ctx.active_audio_line_range();
                    ctx.audio.play_range(r);
                }
                if ui.button(tr("Prev Line")).clicked() {
                    let total = ctx.subs.file().events.len();
                    ctx.selection.prev_line(total);
                }
                if ui.button(tr("Next Line")).clicked() {
                    let total = ctx.subs.file().events.len();
                    ctx.selection.next_line(total);
                }
            });
        });
    st.styling_assistant_open = open;
}

fn show_txt_import_dialog(
    egui_ctx: &egui::Context,
    ctx: &mut AppContext,
    st: &mut StandardDialogsState,
) {
    if !st.txt_import_open {
        return;
    }
    let mut open = st.txt_import_open;
    let mut do_import = false;
    egui::Window::new(tr("Plain Text Import Options"))
        .open(&mut open)
        .resizable(false)
        .show(egui_ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label(tr("File:"));
                ui.text_edit_singleline(&mut st.txt_import_path);
                if ui.button(tr("Browse...")).clicked() {
                    if let Some(p) = native_open_file("Import Plain Text", "Text", &["txt"]) {
                        st.txt_import_path = p.to_string_lossy().into_owned();
                    }
                }
            });
            ui.horizontal(|ui| {
                ui.label(tr("Actor separator:"));
                ui.text_edit_singleline(&mut st.txt_import_opts.actor_separator);
            });
            ui.horizontal(|ui| {
                ui.label(tr("Comment starter:"));
                ui.text_edit_singleline(&mut st.txt_import_opts.comment_starter);
            });
            ui.checkbox(&mut st.txt_import_opts.include_blank, tr("Include blank lines"));
            ui.separator();
            if ui.button(tr("Import")).clicked() {
                do_import = true;
            }
        });
    if do_import && !st.txt_import_path.trim().is_empty() {
        let p = PathBuf::from(st.txt_import_path.trim());
        let fmt = TxtSubtitleFormat {
            import_options: st.txt_import_opts.clone(),
        };
        let mut file = AssFile::new();
        let fps = ctx.active_framerate();
        match fmt.read_file(&mut file, &p, &fps, None) {
            Ok(()) => {
                ctx.subs.reset(file, None);
                ctx.clamp_selection();
                ctx.sync_subtitles_provider();
                ctx.set_status(format!("Imported plain text: {}", p.display()));
                open = false;
            }
            Err(e) => ctx.set_status(format!("Plain text import error: {e}")),
        }
    }
    st.txt_import_open = open;
}

fn show_timing_pp_dialog(
    egui_ctx: &egui::Context,
    ctx: &mut AppContext,
    st: &mut StandardDialogsState,
) {
    if !st.timing_pp_open {
        return;
    }
    let mut open = st.timing_pp_open;
    let mut run = false;
    egui::Window::new(tr("Timing Post-Processor"))
        .open(&mut open)
        .default_size([440.0, 420.0])
        .show(egui_ctx, |ui| {
            let c = &mut st.timing_pp_cfg;
            ui.checkbox(&mut c.selection_only, tr("Affect selected lines only"));
            ui.separator();

            ui.checkbox(&mut c.enable_lead_in, tr("Add Lead-In"));
            ui.horizontal(|ui| {
                ui.label(tr("Lead-In (ms):"));
                ui.add(egui::DragValue::new(&mut c.lead_in_ms).range(0..=5000));
            });
            ui.checkbox(&mut c.enable_lead_out, tr("Add Lead-Out"));
            ui.horizontal(|ui| {
                ui.label(tr("Lead-Out (ms):"));
                ui.add(egui::DragValue::new(&mut c.lead_out_ms).range(0..=5000));
            });

            ui.separator();
            ui.checkbox(&mut c.enable_adjacent, tr("Make adjacent subtitles continuous"));
            ui.horizontal(|ui| {
                ui.label(tr("Max gap (ms):"));
                ui.add(egui::DragValue::new(&mut c.adjacent_gap_ms).range(0..=10000));
                ui.label(tr("Max overlap (ms):"));
                ui.add(egui::DragValue::new(&mut c.adjacent_overlap_ms).range(0..=5000));
            });
            ui.add(egui::Slider::new(&mut c.adjacent_bias, 0.0..=1.0).text("Adjacent bias"));

            ui.separator();
            ui.checkbox(&mut c.enable_keyframes, tr("Snap to video keyframes"));
            ui.horizontal(|ui| {
                ui.label(tr("Start before/after:"));
                ui.add(egui::DragValue::new(&mut c.key_start_before_ms).range(0..=2000));
                ui.add(egui::DragValue::new(&mut c.key_start_after_ms).range(0..=2000));
            });
            ui.horizontal(|ui| {
                ui.label(tr("End before/after:"));
                ui.add(egui::DragValue::new(&mut c.key_end_before_ms).range(0..=2000));
                ui.add(egui::DragValue::new(&mut c.key_end_after_ms).range(0..=2000));
            });

            ui.separator();
            if ui.button(tr("Process")).clicked() {
                run = true;
            }
            if !st.timing_pp_status.is_empty() {
                ui.label(&st.timing_pp_status);
            }
        });

    if run {
        let sel = ctx.selection.selected_indices.clone();
        let kfs = ctx.keyframes.clone();
        let fps = ctx.active_framerate();
        let fc = if ctx.video.is_loaded() {
            Some(ctx.video.frame_count())
        } else {
            None
        };
        match run_timing_post_processor(
            ctx.subs.file_mut(),
            Some(&sel),
            &kfs,
            Some(&fps),
            fc,
            &st.timing_pp_cfg,
        ) {
            Ok(rep) => {
                if rep.changed_lines > 0 {
                    ctx.subs
                        .commit("timing post-processor", CommitType::DIAG_TIME, None);
                    ctx.sync_subtitles_provider();
                    ctx.sync_audio_timing_from_selection();
                }
                st.timing_pp_status = format!(
                    "Processed {} lines, modified {}.",
                    rep.processed_lines, rep.changed_lines
                );
            }
            Err(e) => st.timing_pp_status = format!("Error: {e}"),
        }
    }
    st.timing_pp_open = open;
}

fn show_translation_assistant_dialog(
    egui_ctx: &egui::Context,
    ctx: &mut AppContext,
    st: &mut StandardDialogsState,
) {
    if !st.translation_assistant_open {
        return;
    }
    let mut open = st.translation_assistant_open;
    let mut op: Option<TranslationAssistantOp> = None;
    let orig = ctx.original_text.clone();
    let row_num = ctx.selection.active_line_idx.map(|i| i + 1).unwrap_or(0);
    let total = ctx.subs.file().events.len();

    egui::Window::new(format!("Translation Assistant ({row_num}/{total})"))
        .open(&mut open)
        .default_size([480.0, 280.0])
        .show(egui_ctx, |ui| {
            ui.label(RichText::new(tr("Original:")).strong());
            ui.label(&orig);
            ui.separator();
            ui.label(RichText::new(tr("Translation:")).strong());
            ui.add(
                egui::TextEdit::multiline(&mut st.ta_translation_buf)
                    .desired_width(f32::INFINITY)
                    .desired_rows(3),
            );
            ui.horizontal_wrapped(|ui| {
                if ui.button(tr("Commit & Next")).clicked() {
                    op = Some(TranslationAssistantOp::CommitNext);
                }
                if ui.button(tr("Preview")).clicked() {
                    op = Some(TranslationAssistantOp::Preview);
                }
                if ui.button(tr("Insert Original")).clicked() {
                    op = Some(TranslationAssistantOp::InsertOriginal);
                }
                if ui.button(tr("Prev")).clicked() {
                    op = Some(TranslationAssistantOp::Prev);
                }
                if ui.button(tr("Next")).clicked() {
                    op = Some(TranslationAssistantOp::Next);
                }
            });
        });
    if let Some(o) = op {
        st.handle_translation_op(ctx, o);
    }
    st.translation_assistant_open = open;
}

fn show_version_check_dialog(
    egui_ctx: &egui::Context,
    rt: Option<&tokio::runtime::Runtime>,
    async_tx: &mpsc::Sender<AsyncJobResult>,
    st: &mut StandardDialogsState,
) {
    if !st.version_check_open {
        return;
    }
    let mut open = st.version_check_open;
    egui::Window::new(tr("Version Check"))
        .open(&mut open)
        .default_size([460.0, 260.0])
        .show(egui_ctx, |ui| {
            ui.label(RichText::new(tr("Current Version: Aegisub-Rust 3.5.1 (SGMY Fork)")).strong());
            ui.separator();
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(!st.version_check_busy, egui::Button::new(tr("Check for Updates")))
                    .clicked()
                {
                    if let Some(runtime) = rt {
                        st.version_check_busy = true;
                        st.version_check_status =
                            "Checking GitHub Releases (samgum/Aegisub)...".to_string();
                        spawn_update_check(runtime, async_tx.clone(), Some(egui_ctx.clone()));
                    } else {
                        st.version_check_status =
                            "Async runtime unavailable in headless mode.".to_string();
                    }
                }
                if st.version_check_busy {
                    ui.spinner();
                }
            });

            if !st.version_check_status.is_empty() {
                ui.add_space(4.0);
                ui.label(&st.version_check_status);
            }

            if let Some(ref rel) = st.version_check_release {
                ui.separator();
                ui.hyperlink_to(format!("Open Release: {}", rel.name), &rel.url);
                if !rel.description.is_empty() {
                    ScrollArea::vertical().max_height(130.0).show(ui, |ui| {
                        ui.label(RichText::new(&rel.description).small());
                    });
                }
            }

            ui.separator();
            ui.hyperlink_to(
                "View All Releases on GitHub",
                "https://github.com/samgum/Aegisub/releases",
            );
        });
    st.version_check_open = open;
}

fn show_video_details_dialog(
    egui_ctx: &egui::Context,
    ctx: &AppContext,
    st: &mut StandardDialogsState,
) {
    if !st.video_details_open {
        return;
    }
    let mut open = st.video_details_open;
    egui::Window::new(tr("Video Details"))
        .open(&mut open)
        .resizable(false)
        .show(egui_ctx, |ui| {
            if let Some(ap) = ctx.video.async_provider() {
                let p = ap.provider();
                let (dw, dh) = ap.display_resolution();
                ui.label(format!("Decoder: {}", p.decoder_name()));
                ui.label(format!("Resolution: {} x {} (Display: {} x {})", p.width(), p.height(), dw, dh));
                ui.label(format!("Frame Count: {}", p.frame_count()));
                ui.label(format!("Aspect Ratio: {:.4} ({:?})", ctx.video.aspect_ratio_value(), ctx.video.aspect_ratio_type()));
                ui.label(format!("Keyframes: {}", ctx.video.keyframes().len()));
                let cs: HeaderColorspace = p.color_space();
                ui.label(format!(
                    "Colorspace: {}",
                    cs.to_header_string().unwrap_or("Unknown")
                ));
                let csi = p.color_space_info();
                ui.label(format!(
                    "HDR Transfer: {} | Primaries: {} | MaxCLL: {} | DV: {}",
                    csi.transfer, csi.primaries, csi.max_cll, csi.has_dolby_vision
                ));
                for w in p.warnings() {
                    ui.label(RichText::new(format!("⚠ {w}")).color(Color32::YELLOW));
                }
            } else {
                ui.label(tr("No video currently loaded."));
            }
        });
    st.video_details_open = open;
}

fn show_custom_ar_dialog(
    egui_ctx: &egui::Context,
    ctx: &mut AppContext,
    st: &mut StandardDialogsState,
) {
    if !st.custom_ar_open {
        return;
    }
    let mut open = st.custom_ar_open;
    let mut should_close = false;
    egui::Window::new(tr("Custom Aspect Ratio"))
        .open(&mut open)
        .resizable(false)
        .show(egui_ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label(tr("Aspect Ratio (0.5 .. 5.0):"));
                ui.add(egui::DragValue::new(&mut st.custom_ar_value).range(0.5..=5.0).speed(0.01));
            });
            ui.horizontal(|ui| {
                if ui.small_button("4:3").clicked() {
                    st.custom_ar_value = 4.0 / 3.0;
                }
                if ui.small_button("16:9").clicked() {
                    st.custom_ar_value = 16.0 / 9.0;
                }
                if ui.small_button("2.35:1").clicked() {
                    st.custom_ar_value = 2.35;
                }
                if ui.small_button("9:16").clicked() {
                    st.custom_ar_value = 9.0 / 16.0;
                }
            });
            if ui.button(tr("Apply")).clicked() {
                ctx.video.set_custom_aspect_ratio(st.custom_ar_value);
                should_close = true;
            }
        });
    st.custom_ar_open = open && !should_close;
}
