//! All SGMY Fork v3.5.1 interactive `egui::Window` dialogs wired directly to
//! `aegisub-tools`, `aegisub-ai`, and `aegisub-collab`.
//!
//! Includes:
//! - AI Analysis & Settings (all 10 LLM presets, session-only key, Fetch Models, Test Connection,
//!   Grammar Analysis result viewer)
//! - AI Batch Translate (all 4 output modes, glossary, tag guard, Pass 2 auto-review)
//! - AI Batch Review (checkable suggestion list + before/after diff + apply)
//! - AI Timing (all 8 audio presets, chunk/silence settings, Whisper/Multimodal/Local Aligner)
//! - Collaboration: Host, Join, Panel (members, roles/permissions, invites, chat, freeze, locks)
//! - LRC / TTML Workbench Editor (all 8 utilities + load/apply to project)
//! - Fix Common Errors, Stitch Timings, Check Style Overlaps, Subtitle Text Cleanup,
//!   Chinese S2T/T2S Conversion, Paired Punctuation Check, Japanese Furigana Annotation (+SudachiPy),
//!   Music Lyrics Scroll Generator (Common/Advanced tabs + live preview), and Control Bridge + MCP JSON.

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};

use aegisub_ai::{
    audio_timing_presets, get_session_api_key, provider_presets, set_session_api_key, AiClient,
    AlignedLine, AnalysisConfig, AudioEngineKind, ChunkSpan, GrammarAnalysisService, ReviewConfig,
    ReviewItem, ReviewService, ReviewSuggestion, TimingConfig, TimingOutputMode, TimingRangeMode,
    TimingService, TimingTaskMode, TranslateConfig, TranslateDomain, TranslateItem,
    TranslateOutputMode, TranslateReport, TranslateService, REVIEW_LANGUAGES, SOURCE_LANGUAGES,
    TARGET_LANGUAGES, TIMING_LANGUAGES,
};
use aegisub_ass::{AssDialogue, AssFile, CommitType, SelectionController, SubsController};
use aegisub_audio::{extract_mono_16k_wav, plan_silence_aware_chunks};
use aegisub_collab::{
    parse_sync_target, CollabController, DialogueSnapshot, DocumentShadow, Role, RoomPolicy,
    SyncTargetKind, DEFAULT_LAN_PORT,
};
use aegisub_commands::AppContext;
use aegisub_core::Time;
use aegisub_formats::{LrcSubtitleFormat, SubtitleFormat, TtmlSubtitleFormat};
use aegisub_tools::{
    apply_furigana_annotations, apply_untimed_translation, autofill_readings_sudachipy,
    build_lyric_scroll_preview, check_paired_punctuation, check_style_overlaps,
    clean_genius_section_tags, cleanup_subtitle_text, conversion_table_sizes,
    convert_chinese_subtitles, extract_kanji_terms, fix_common_errors, generate_lyric_scroll,
    linear_time_transform, remove_blank_lines, repair_lrc_syntax, scan_lrc_timing_issues,
    split_bilingual_lrc, stitch_timings, timestamp_safe_case_convert, word_to_line_lrc,
    BilingualSplitMode, CaseMode, ChineseConvertConfig, ChineseConvertDirection,
    ControlBridgeConfig, ControlBridgeServer, DefaultBridgeState, FixCommonErrorsConfig,
    FuriganaConfig, FuriganaPosition, FuriganaReadingsStore, KanaMode, LyricScrollAlignment,
    LyricScrollConfig, LyricScrollLanguageMode, LyricScrollResolutionPreset, LyricScrollScope,
    LyricScrollSourceAction, PairCheckConfig, PairCheckReport, StitchAnchor, StitchConfig,
    StyleOverlapReport, TextCleanupConfig, TranslationApplyMode,
};
use egui::{Color32, RichText, ScrollArea, Ui};
use parking_lot::Mutex;

use crate::ui::native_open_file;

/// Asynchronous task completion messages sent back from Tokio worker tasks to the UI thread.
#[derive(Debug)]
pub enum AsyncTaskResult {
    ModelsFetched(Result<Vec<String>, String>),
    ConnectionTested(Result<String, String>),
    GrammarAnalyzed(Result<String, String>),
    BatchTranslated(Result<TranslateReport, String>),
    BatchReviewed(Result<Vec<ReviewSuggestion>, String>),
    AudioTimed(Result<Vec<AlignedLine>, String>),
}

/// Complete state for all SGMY Fork dialogs.
pub struct SgmyDialogsState {
    // 1. AI Analysis & Settings
    pub ai_settings_open: bool,
    pub ai_analysis_open: bool,
    pub ai_preset_idx: usize,
    pub ai_base_url: String,
    pub ai_model: String,
    pub ai_api_key_input: String,
    pub ai_target_lang: String,
    pub ai_temperature: f64,
    pub ai_max_tokens: u32,
    pub ai_thinking: bool,
    pub ai_fetched_models: Vec<String>,
    pub ai_status: String,
    pub ai_analysis_result: String,
    pub ai_busy: bool,
    pub ai_cancel: Arc<AtomicBool>,

    // 2. AI Batch Translate
    pub ai_translate_open: bool,
    pub tr_source_lang: String,
    pub tr_target_lang: String,
    pub tr_domain: TranslateDomain,
    pub tr_output_mode: TranslateOutputMode,
    pub tr_dual_style: String,
    pub tr_preserve_tags: bool,
    pub tr_auto_review: bool,
    pub tr_batch_size: usize,
    pub tr_selection_only: bool,
    pub tr_glossary: String,
    pub tr_status: String,
    pub tr_last_report: Option<TranslateReport>,

    // 3. AI Batch Review
    pub ai_review_open: bool,
    pub rev_lang: String,
    pub rev_batch_size: usize,
    pub rev_selection_only: bool,
    pub rev_glossary: String,
    pub rev_suggestions: Vec<ReviewSuggestion>,
    pub rev_status: String,

    // 4. AI Timing
    pub ai_timing_open: bool,
    pub tm_preset_idx: usize,
    pub tm_base_url: String,
    pub tm_model: String,
    pub tm_engine: AudioEngineKind,
    pub tm_task_mode: TimingTaskMode,
    pub tm_range_mode: TimingRangeMode,
    pub tm_output_mode: TimingOutputMode,
    pub tm_language_code: String,
    pub tm_chunk_seconds: i32,
    pub tm_silence_window_seconds: i32,
    pub tm_custom_start: String,
    pub tm_custom_end: String,
    pub tm_status: String,
    pub tm_last_lines: Vec<AlignedLine>,

    // 5. Collaboration
    pub collab_host_open: bool,
    pub collab_join_open: bool,
    pub collab_panel_open: bool,
    pub collab_is_relay: bool,
    pub collab_nickname: String,
    pub collab_project_name: String,
    pub collab_relay_url: String,
    pub collab_relay_token: String,
    pub collab_lan_port: u16,
    pub collab_policy: RoomPolicy,
    pub collab_join_target: String,
    pub collab_join_invite: String,
    pub collab_join_pass: String,
    pub collab_chat_input: String,
    pub collab_invite_label: String,
    pub collab_invite_role: Role,
    pub collab_last_invite_code: String,
    pub collab_status: String,

    // 6. LRC / TTML Workbench
    pub lrc_editor_open: bool,
    pub lrc_text: String,
    pub lrc_translation_text: String,
    pub lrc_trans_mode: TranslationApplyMode,
    pub lrc_trans_template: String,
    pub lrc_smart_align: bool,
    pub lrc_preserve_credits: bool,
    pub lrc_linear_scale: f64,
    pub lrc_linear_offset_ms: i64,
    pub lrc_linear_after_ms: i64,
    pub lrc_split_delim: String,
    pub lrc_split_mode: BilingualSplitMode,
    pub lrc_case_mode: CaseMode,
    pub lrc_status: String,

    // 7. Timing / Text / CJK / Furigana Tools
    pub fix_errors_open: bool,
    pub fix_errors_cfg: FixCommonErrorsConfig,
    pub fix_errors_status: String,

    pub stitch_open: bool,
    pub stitch_cfg: StitchConfig,
    pub stitch_status: String,

    pub overlap_open: bool,
    pub overlap_report: Option<StyleOverlapReport>,

    pub cleanup_open: bool,
    pub cleanup_cfg: TextCleanupConfig,
    pub cleanup_status: String,

    pub chinese_open: bool,
    pub chinese_cfg: ChineseConvertConfig,
    pub chinese_status: String,

    pub pair_check_open: bool,
    pub pair_check_cfg: PairCheckConfig,
    pub pair_check_report: Option<PairCheckReport>,

    pub furigana_open: bool,
    pub furigana_cfg: FuriganaConfig,
    pub furigana_readings_text: String,
    pub furigana_status: String,

    // 8. Music Lyrics Scroll Generator
    pub lyric_scroll_open: bool,
    pub lyric_scroll_tab: u8, // 0=Common, 1=Advanced
    pub lyric_scroll_cfg: LyricScrollConfig,
    pub lyric_scroll_status: String,

    // 9. Control Bridge & MCP
    pub control_bridge_open: bool,
    pub bridge_port_input: u16,
    pub bridge_status: String,
}

impl Default for SgmyDialogsState {
    fn default() -> Self {
        let llm_presets = provider_presets();
        let audio_presets = audio_timing_presets();
        Self {
            ai_settings_open: false,
            ai_analysis_open: false,
            ai_preset_idx: 0,
            ai_base_url: llm_presets[0].base_url.to_string(),
            ai_model: llm_presets[0].model.to_string(),
            ai_api_key_input: get_session_api_key(),
            ai_target_lang: "Simplified Chinese".to_string(),
            ai_temperature: 0.7,
            ai_max_tokens: 2048,
            ai_thinking: false,
            ai_fetched_models: Vec::new(),
            ai_status: String::new(),
            ai_analysis_result: String::new(),
            ai_busy: false,
            ai_cancel: Arc::new(AtomicBool::new(false)),

            ai_translate_open: false,
            tr_source_lang: "Auto-detect".to_string(),
            tr_target_lang: "Simplified Chinese".to_string(),
            tr_domain: TranslateDomain::FilmTv,
            tr_output_mode: TranslateOutputMode::Replace,
            tr_dual_style: "Default".to_string(),
            tr_preserve_tags: true,
            tr_auto_review: false,
            tr_batch_size: 20,
            tr_selection_only: false,
            tr_glossary: String::new(),
            tr_status: String::new(),
            tr_last_report: None,

            ai_review_open: false,
            rev_lang: "Simplified Chinese".to_string(),
            rev_batch_size: 25,
            rev_selection_only: false,
            rev_glossary: String::new(),
            rev_suggestions: Vec::new(),
            rev_status: String::new(),

            ai_timing_open: false,
            tm_preset_idx: 2,
            tm_base_url: audio_presets[2].base_url.to_string(),
            tm_model: audio_presets[2].model.to_string(),
            tm_engine: audio_presets[2].engine,
            tm_task_mode: TimingTaskMode::SpeechToSubtitles,
            tm_range_mode: TimingRangeMode::FullTrack,
            tm_output_mode: TimingOutputMode::ReplaceAll,
            tm_language_code: String::new(),
            tm_chunk_seconds: 180,
            tm_silence_window_seconds: 15,
            tm_custom_start: "0:00:00.00".to_string(),
            tm_custom_end: "0:01:00.00".to_string(),
            tm_status: String::new(),
            tm_last_lines: Vec::new(),

            collab_host_open: false,
            collab_join_open: false,
            collab_panel_open: false,
            collab_is_relay: false,
            collab_nickname: "Translator".to_string(),
            collab_project_name: "Untitled".to_string(),
            collab_relay_url: "wss://sync.sgmy.org/ws".to_string(),
            collab_relay_token: String::new(),
            collab_lan_port: DEFAULT_LAN_PORT,
            collab_policy: RoomPolicy::default(),
            collab_join_target: String::new(),
            collab_join_invite: String::new(),
            collab_join_pass: String::new(),
            collab_chat_input: String::new(),
            collab_invite_label: "Guest".to_string(),
            collab_invite_role: Role::Editor,
            collab_last_invite_code: String::new(),
            collab_status: String::new(),

            lrc_editor_open: false,
            lrc_text: String::new(),
            lrc_translation_text: String::new(),
            lrc_trans_mode: TranslationApplyMode::DualTrack,
            lrc_trans_template: "%orig / %trans".to_string(),
            lrc_smart_align: true,
            lrc_preserve_credits: true,
            lrc_linear_scale: 1.0,
            lrc_linear_offset_ms: 0,
            lrc_linear_after_ms: 0,
            lrc_split_delim: " / ".to_string(),
            lrc_split_mode: BilingualSplitMode::DualLines,
            lrc_case_mode: CaseMode::Sentence,
            lrc_status: String::new(),

            fix_errors_open: false,
            fix_errors_cfg: FixCommonErrorsConfig::default(),
            fix_errors_status: String::new(),

            stitch_open: false,
            stitch_cfg: StitchConfig::default(),
            stitch_status: String::new(),

            overlap_open: false,
            overlap_report: None,

            cleanup_open: false,
            cleanup_cfg: TextCleanupConfig::default(),
            cleanup_status: String::new(),

            chinese_open: false,
            chinese_cfg: ChineseConvertConfig::default(),
            chinese_status: String::new(),

            pair_check_open: false,
            pair_check_cfg: PairCheckConfig::default(),
            pair_check_report: None,

            furigana_open: false,
            furigana_cfg: FuriganaConfig::default(),
            furigana_readings_text: String::new(),
            furigana_status: String::new(),

            lyric_scroll_open: false,
            lyric_scroll_tab: 0,
            lyric_scroll_cfg: LyricScrollConfig::default(),
            lyric_scroll_status: String::new(),

            control_bridge_open: false,
            bridge_port_input: 0,
            bridge_status: String::new(),
        }
    }
}

impl SgmyDialogsState {
    /// Handle completed background async AI results on the UI thread.
    pub fn apply_async_result(&mut self, res: AsyncTaskResult, ctx: &mut AppContext) {
        self.ai_busy = false;
        match res {
            AsyncTaskResult::ModelsFetched(Ok(models)) => {
                self.ai_status = format!("Fetched {} model(s).", models.len());
                self.ai_fetched_models = models;
            }
            AsyncTaskResult::ModelsFetched(Err(e)) => {
                self.ai_status = format!("Fetch models failed: {e}");
            }
            AsyncTaskResult::ConnectionTested(Ok(info)) => {
                self.ai_status = format!("Connection OK: {info}");
            }
            AsyncTaskResult::ConnectionTested(Err(e)) => {
                self.ai_status = format!("Connection failed: {e}");
            }
            AsyncTaskResult::GrammarAnalyzed(Ok(text)) => {
                self.ai_analysis_result = text;
                self.ai_status = "Analysis complete.".to_string();
            }
            AsyncTaskResult::GrammarAnalyzed(Err(e)) => {
                self.ai_status = format!("Analysis failed: {e}");
            }
            AsyncTaskResult::BatchTranslated(Ok(report)) => {
                self.tr_status = format!(
                    "Translated {} line(s) in {} batch(es) (refined: {}).",
                    report.translations.len(),
                    report.batches_completed,
                    report.refined_count
                );
                self.tr_last_report = Some(report);
                ctx.set_status(&self.tr_status);
            }
            AsyncTaskResult::BatchTranslated(Err(e)) => {
                self.tr_status = format!("Translation failed: {e}");
            }
            AsyncTaskResult::BatchReviewed(Ok(suggs)) => {
                self.rev_status = format!("Found {} proofreading suggestion(s).", suggs.len());
                self.rev_suggestions = suggs;
            }
            AsyncTaskResult::BatchReviewed(Err(e)) => {
                self.rev_status = format!("Review failed: {e}");
            }
            AsyncTaskResult::AudioTimed(Ok(lines)) => {
                self.tm_status = format!("Generated {} timed line(s). Click Apply.", lines.len());
                self.tm_last_lines = lines;
            }
            AsyncTaskResult::AudioTimed(Err(e)) => {
                self.tm_status = format!("AI Timing failed: {e}");
            }
        }
    }
}

/// Convert an [`AssFile`] into a wire-compatible [`DocumentShadow`] for starting collaboration.
pub fn ass_file_to_shadow(file: &AssFile) -> DocumentShadow {
    let mut sh = DocumentShadow::default();
    sh.info = file
        .info
        .iter()
        .map(|i| (i.key.clone(), i.value.clone()))
        .collect();
    sh.styles_raw = file
        .styles
        .iter()
        .map(|s| s.get_entry_data().to_string())
        .collect();
    for (idx, ev) in file.events.iter().enumerate() {
        let uid = if ev.sync_uid != 0 {
            ev.sync_uid
        } else {
            (idx as u64) + 1
        };
        sh.line_order.push(uid);
        sh.lines.insert(
            uid,
            DialogueSnapshot {
                uid,
                comment: ev.comment,
                layer: ev.layer,
                margin: ev.margin,
                start_ms: ev.start.ms(),
                end_ms: ev.end.ms(),
                style: ev.style.clone(),
                actor: ev.actor.clone(),
                effect: ev.effect.clone(),
                text: ev.text.clone(),
                extradata_ids: ev.extradata_ids.clone(),
            },
        );
    }
    sh.next_extradata_id = file.next_extradata_id;
    sh
}

/// Render all open SGMY Fork dialogs.
#[allow(clippy::too_many_arguments)]
pub fn show_sgmy_dialogs(
    egui_ctx: &egui::Context,
    ctx: &mut AppContext,
    collab: &mut CollabController,
    bridge_server: &mut Option<ControlBridgeServer>,
    rt: Option<&tokio::runtime::Runtime>,
    async_tx: &mpsc::Sender<AsyncTaskResult>,
    st: &mut SgmyDialogsState,
) {
    ctx.collab_active = collab.is_active();

    show_ai_settings_and_analysis(egui_ctx, ctx, rt, async_tx, st);
    show_ai_translate_dialog(egui_ctx, ctx, rt, async_tx, st);
    show_ai_review_dialog(egui_ctx, ctx, rt, async_tx, st);
    show_ai_timing_dialog(egui_ctx, ctx, rt, async_tx, st);
    show_collab_host_dialog(egui_ctx, ctx, collab, st);
    show_collab_join_dialog(egui_ctx, ctx, collab, st);
    show_collab_panel_dialog(egui_ctx, ctx, collab, st);
    show_lrc_ttml_workbench(egui_ctx, ctx, st);
    show_fix_errors_dialog(egui_ctx, ctx, st);
    show_stitch_dialog(egui_ctx, ctx, st);
    show_overlap_dialog(egui_ctx, ctx, st);
    show_cleanup_dialog(egui_ctx, ctx, st);
    show_chinese_dialog(egui_ctx, ctx, st);
    show_pair_check_dialog(egui_ctx, ctx, st);
    show_furigana_dialog(egui_ctx, ctx, st);
    show_lyric_scroll_dialog(egui_ctx, ctx, st);
    show_control_bridge_dialog(egui_ctx, ctx, bridge_server, st);
}

// ============================================================================
// 1. AI Settings & Grammar Analysis
// ============================================================================

fn show_ai_settings_and_analysis(
    egui_ctx: &egui::Context,
    ctx: &mut AppContext,
    rt: Option<&tokio::runtime::Runtime>,
    async_tx: &mpsc::Sender<AsyncTaskResult>,
    st: &mut SgmyDialogsState,
) {
    if st.ai_settings_open {
        let mut open = st.ai_settings_open;
        let presets = provider_presets();
        egui::Window::new("AI Settings (All 10 Presets)")
            .open(&mut open)
            .default_size([520.0, 380.0])
            .show(egui_ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label("Provider Preset:");
                    let cur_name = presets
                        .get(st.ai_preset_idx)
                        .map(|p| p.name)
                        .unwrap_or("Custom");
                    egui::ComboBox::from_id_salt("ai_preset_combo")
                        .selected_text(cur_name)
                        .width(240.0)
                        .show_ui(ui, |ui| {
                            for (i, p) in presets.iter().enumerate() {
                                if ui.selectable_label(st.ai_preset_idx == i, p.name).clicked() {
                                    st.ai_preset_idx = i;
                                    if !p.base_url.is_empty() {
                                        st.ai_base_url = p.base_url.to_string();
                                    }
                                    if !p.model.is_empty() {
                                        st.ai_model = p.model.to_string();
                                    }
                                }
                            }
                        });
                });

                ui.horizontal(|ui| {
                    ui.label("Base URL:");
                    ui.text_edit_singleline(&mut st.ai_base_url);
                });
                ui.horizontal(|ui| {
                    ui.label("Session API Key (RAM only):");
                    if ui
                        .add(egui::TextEdit::singleline(&mut st.ai_api_key_input).password(true))
                        .changed()
                    {
                        set_session_api_key(&st.ai_api_key_input);
                    }
                });
                ui.horizontal(|ui| {
                    ui.label("Model ID:");
                    ui.text_edit_singleline(&mut st.ai_model);
                    if !st.ai_fetched_models.is_empty() {
                        egui::ComboBox::from_id_salt("ai_fetched_models_combo")
                            .selected_text("Pick...")
                            .width(120.0)
                            .show_ui(ui, |ui| {
                                for m in &st.ai_fetched_models {
                                    ui.selectable_value(&mut st.ai_model, m.clone(), m);
                                }
                            });
                    }
                });
                ui.horizontal(|ui| {
                    ui.label("Target Language:");
                    ui.text_edit_singleline(&mut st.ai_target_lang);
                    ui.checkbox(&mut st.ai_thinking, "Enable Thinking");
                });
                ui.horizontal(|ui| {
                    ui.label("Temp:");
                    ui.add(egui::DragValue::new(&mut st.ai_temperature).range(0.0..=2.0).speed(0.05));
                    ui.label("Max Tokens:");
                    ui.add(egui::DragValue::new(&mut st.ai_max_tokens).range(128..=32768));
                });

                ui.separator();
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(!st.ai_busy, egui::Button::new("Fetch Models"))
                        .clicked()
                    {
                        if let Some(runtime) = rt {
                            st.ai_busy = true;
                            st.ai_status = "Fetching models...".to_string();
                            let url = st.ai_base_url.clone();
                            let key = if st.ai_api_key_input.is_empty() {
                                None
                            } else {
                                Some(st.ai_api_key_input.clone())
                            };
                            let tx = async_tx.clone();
                            runtime.spawn(async move {
                                let res = match AiClient::new() {
                                    Ok(c) => c
                                        .fetch_models(&url, key.as_deref(), 20)
                                        .await
                                        .map_err(|e| e.to_string()),
                                    Err(e) => Err(e.to_string()),
                                };
                                let _ = tx.send(AsyncTaskResult::ModelsFetched(res));
                            });
                        }
                    }
                    if ui
                        .add_enabled(!st.ai_busy, egui::Button::new("Test Connection"))
                        .clicked()
                    {
                        if let Some(runtime) = rt {
                            st.ai_busy = true;
                            st.ai_status = "Testing connection...".to_string();
                            let url = st.ai_base_url.clone();
                            let model = st.ai_model.clone();
                            let key = if st.ai_api_key_input.is_empty() {
                                None
                            } else {
                                Some(st.ai_api_key_input.clone())
                            };
                            let tx = async_tx.clone();
                            runtime.spawn(async move {
                                let res = match AiClient::new() {
                                    Ok(c) => c
                                        .test_connection(&url, key.as_deref(), &model)
                                        .await
                                        .map_err(|e| e.to_string()),
                                    Err(e) => Err(e.to_string()),
                                };
                                let _ = tx.send(AsyncTaskResult::ConnectionTested(res));
                            });
                        }
                    }
                });
                if !st.ai_status.is_empty() {
                    ui.label(&st.ai_status);
                }
            });
        st.ai_settings_open = open;
    }

    if st.ai_analysis_open {
        let mut open = st.ai_analysis_open;
        let active_text = ctx
            .active_line()
            .map(|l| l.text.clone())
            .unwrap_or_default();
        egui::Window::new("AI Grammar & Translation Analysis")
            .open(&mut open)
            .default_size([560.0, 420.0])
            .show(egui_ctx, |ui| {
                ui.label(RichText::new(format!("Active Line: {active_text}")).strong());
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(!st.ai_busy && !active_text.is_empty(), egui::Button::new("Analyze Active Line"))
                        .clicked()
                    {
                        if let Some(runtime) = rt {
                            st.ai_busy = true;
                            st.ai_cancel.store(false, Ordering::Relaxed);
                            st.ai_status = "Analyzing...".to_string();
                            let cfg = AnalysisConfig {
                                base_url: st.ai_base_url.clone(),
                                api_key: if st.ai_api_key_input.is_empty() {
                                    None
                                } else {
                                    Some(st.ai_api_key_input.clone())
                                },
                                model: st.ai_model.clone(),
                                target_language: st.ai_target_lang.clone(),
                                temperature: st.ai_temperature,
                                max_tokens: st.ai_max_tokens,
                                thinking: st.ai_thinking,
                                cache_enabled: true,
                                timeout_seconds: 60,
                            };
                            let cancel = Arc::clone(&st.ai_cancel);
                            let tx = async_tx.clone();
                            let raw = active_text.clone();
                            runtime.spawn(async move {
                                let res = match AiClient::new() {
                                    Ok(c) => {
                                        let svc = GrammarAnalysisService::new(c);
                                        svc.analyze_raw(&cfg, &raw, Some(cancel))
                                            .await
                                            .map(|r| r.content)
                                            .map_err(|e| e.to_string())
                                    }
                                    Err(e) => Err(e.to_string()),
                                };
                                let _ = tx.send(AsyncTaskResult::GrammarAnalyzed(res));
                            });
                        }
                    }
                    if ui.button("Settings...").clicked() {
                        st.ai_settings_open = true;
                    }
                    if st.ai_busy && ui.button("Cancel").clicked() {
                        st.ai_cancel.store(true, Ordering::Relaxed);
                    }
                });
                if !st.ai_status.is_empty() {
                    ui.label(RichText::new(&st.ai_status).small());
                }
                ui.separator();
                ScrollArea::vertical().max_height(300.0).show(ui, |ui| {
                    ui.add(
                        egui::TextEdit::multiline(&mut st.ai_analysis_result)
                            .desired_width(f32::INFINITY)
                            .desired_rows(14),
                    );
                });
            });
        st.ai_analysis_open = open;
    }
}

// ============================================================================
// 2. AI Batch Translate
// ============================================================================

fn show_ai_translate_dialog(
    egui_ctx: &egui::Context,
    ctx: &mut AppContext,
    rt: Option<&tokio::runtime::Runtime>,
    async_tx: &mpsc::Sender<AsyncTaskResult>,
    st: &mut SgmyDialogsState,
) {
    if !st.ai_translate_open {
        return;
    }
    let mut open = st.ai_translate_open;
    let mut do_apply = false;

    egui::Window::new("AI Batch Translate")
        .open(&mut open)
        .default_size([560.0, 460.0])
        .show(egui_ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label("Source:");
                egui::ComboBox::from_id_salt("tr_src_combo")
                    .selected_text(&st.tr_source_lang)
                    .show_ui(ui, |ui| {
                        for &l in SOURCE_LANGUAGES {
                            ui.selectable_value(&mut st.tr_source_lang, l.to_string(), l);
                        }
                    });
                ui.label("Target:");
                egui::ComboBox::from_id_salt("tr_dst_combo")
                    .selected_text(&st.tr_target_lang)
                    .show_ui(ui, |ui| {
                        for &l in TARGET_LANGUAGES {
                            ui.selectable_value(&mut st.tr_target_lang, l.to_string(), l);
                        }
                    });
            });
            ui.horizontal(|ui| {
                ui.label("Domain:");
                egui::ComboBox::from_id_salt("tr_domain_combo")
                    .selected_text(format!("{:?}", st.tr_domain))
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut st.tr_domain, TranslateDomain::FilmTv, "Film / TV");
                        ui.selectable_value(&mut st.tr_domain, TranslateDomain::SongLyrics, "Song Lyrics");
                        ui.selectable_value(&mut st.tr_domain, TranslateDomain::Documentary, "Documentary");
                    });
                ui.label("Output Mode:");
                egui::ComboBox::from_id_salt("tr_out_combo")
                    .selected_text(format!("{:?}", st.tr_output_mode))
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut st.tr_output_mode, TranslateOutputMode::Replace, "Replace");
                        ui.selectable_value(&mut st.tr_output_mode, TranslateOutputMode::BilingualTransTop, "Bilingual (Trans Top)");
                        ui.selectable_value(&mut st.tr_output_mode, TranslateOutputMode::BilingualOrigTop, "Bilingual (Orig Top)");
                        ui.selectable_value(&mut st.tr_output_mode, TranslateOutputMode::DualTrack, "Dual Track");
                    });
            });
            ui.horizontal_wrapped(|ui| {
                ui.checkbox(&mut st.tr_preserve_tags, "ASS Tag Guard (⟦0⟧)");
                ui.checkbox(&mut st.tr_auto_review, "Auto-Review Pass 2");
                ui.checkbox(&mut st.tr_selection_only, "Selected lines only");
                ui.label("Batch:");
                ui.add(egui::DragValue::new(&mut st.tr_batch_size).range(1..=100));
            });
            ui.label("Glossary / Style Notes:");
            ui.add(
                egui::TextEdit::multiline(&mut st.tr_glossary)
                    .desired_width(f32::INFINITY)
                    .desired_rows(3),
            );
            ui.separator();
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(!st.ai_busy, egui::Button::new("Start Translation"))
                    .clicked()
                {
                    if let Some(runtime) = rt {
                        let sel = &ctx.selection.selected_indices;
                        let items: Vec<TranslateItem> = ctx
                            .subs
                            .file()
                            .events
                            .iter()
                            .enumerate()
                            .filter(|(i, ev)| !ev.comment && (!st.tr_selection_only || sel.contains(i)))
                            .map(|(_, ev)| TranslateItem {
                                id: ev.id as i64,
                                text: ev.text.clone(),
                                style: ev.style.clone(),
                                actor: ev.actor.clone(),
                            })
                            .collect();
                        if items.is_empty() {
                            st.tr_status = "No eligible lines to translate.".to_string();
                        } else {
                            st.ai_busy = true;
                            st.ai_cancel.store(false, Ordering::Relaxed);
                            st.tr_status = format!("Translating {} line(s)...", items.len());
                            let cfg = TranslateConfig {
                                base_url: st.ai_base_url.clone(),
                                api_key: if st.ai_api_key_input.is_empty() {
                                    None
                                } else {
                                    Some(st.ai_api_key_input.clone())
                                },
                                model: st.ai_model.clone(),
                                source_language: st.tr_source_lang.clone(),
                                target_language: st.tr_target_lang.clone(),
                                domain: st.tr_domain,
                                output_mode: st.tr_output_mode,
                                dual_style: st.tr_dual_style.clone(),
                                preserve_tags: st.tr_preserve_tags,
                                auto_review: st.tr_auto_review,
                                batch_size: st.tr_batch_size,
                                glossary: st.tr_glossary.clone(),
                                temperature: st.ai_temperature,
                                max_tokens: st.ai_max_tokens,
                                thinking: st.ai_thinking,
                                timeout_seconds: 180,
                            };
                            let cancel = Arc::clone(&st.ai_cancel);
                            let tx = async_tx.clone();
                            runtime.spawn(async move {
                                let res = match AiClient::new() {
                                    Ok(c) => TranslateService::new(c)
                                        .translate_lines(&cfg, &items, Some(cancel))
                                        .await
                                        .map_err(|e| e.to_string()),
                                    Err(e) => Err(e.to_string()),
                                };
                                let _ = tx.send(AsyncTaskResult::BatchTranslated(res));
                            });
                        }
                    }
                }
                if st.tr_last_report.is_some() && ui.button("Apply Translations").clicked() {
                    do_apply = true;
                }
                if st.ai_busy && ui.button("Cancel").clicked() {
                    st.ai_cancel.store(true, Ordering::Relaxed);
                }
                if ui.button("AI Settings...").clicked() {
                    st.ai_settings_open = true;
                }
            });
            if !st.tr_status.is_empty() {
                ui.label(&st.tr_status);
            }
        });

    if do_apply {
        if let Some(ref rep) = st.tr_last_report {
            let mut applied = 0usize;
            if st.tr_output_mode == TranslateOutputMode::DualTrack {
                let mut extras = Vec::new();
                for tl in &rep.translations {
                    if let Some(orig) = ctx.subs.file().events.iter().find(|e| e.id as i64 == tl.id) {
                        let mut dup = orig.duplicate();
                        dup.text = tl.formatted_output.clone();
                        dup.style = st.tr_dual_style.clone();
                        extras.push(dup);
                        applied += 1;
                    }
                }
                ctx.subs.file_mut().events.extend(extras);
            } else {
                for tl in &rep.translations {
                    if let Some(ev) = ctx
                        .subs
                        .file_mut()
                        .events
                        .iter_mut()
                        .find(|e| e.id as i64 == tl.id)
                    {
                        ev.text = tl.formatted_output.clone();
                        applied += 1;
                    }
                }
            }
            if applied > 0 {
                ctx.subs.commit(
                    "AI batch translate",
                    CommitType::DIAG_ADDREM | CommitType::DIAG_TEXT,
                    None,
                );
                ctx.sync_subtitles_provider();
                st.tr_status = format!("Applied {applied} translated line(s).");
            }
        }
    }
    st.ai_translate_open = open;
}

// ============================================================================
// 3. AI Batch Review
// ============================================================================

fn show_ai_review_dialog(
    egui_ctx: &egui::Context,
    ctx: &mut AppContext,
    rt: Option<&tokio::runtime::Runtime>,
    async_tx: &mpsc::Sender<AsyncTaskResult>,
    st: &mut SgmyDialogsState,
) {
    if !st.ai_review_open {
        return;
    }
    let mut open = st.ai_review_open;
    let mut apply_checked = false;

    egui::Window::new("AI Batch Proofread & Review")
        .open(&mut open)
        .default_size([620.0, 460.0])
        .show(egui_ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label("Language:");
                egui::ComboBox::from_id_salt("rev_lang_combo")
                    .selected_text(&st.rev_lang)
                    .show_ui(ui, |ui| {
                        for &l in REVIEW_LANGUAGES {
                            ui.selectable_value(&mut st.rev_lang, l.to_string(), l);
                        }
                    });
                ui.checkbox(&mut st.rev_selection_only, "Selected only");
                if ui
                    .add_enabled(!st.ai_busy, egui::Button::new("Run Review"))
                    .clicked()
                {
                    if let Some(runtime) = rt {
                        let sel = &ctx.selection.selected_indices;
                        let items: Vec<ReviewItem> = ctx
                            .subs
                            .file()
                            .events
                            .iter()
                            .enumerate()
                            .filter(|(i, ev)| !ev.comment && (!st.rev_selection_only || sel.contains(i)))
                            .map(|(_, ev)| ReviewItem {
                                id: ev.id as i64,
                                text: ev.text.clone(),
                                actor: ev.actor.clone(),
                            })
                            .collect();
                        st.ai_busy = true;
                        st.ai_cancel.store(false, Ordering::Relaxed);
                        st.rev_status = format!("Reviewing {} line(s)...", items.len());
                        let cfg = ReviewConfig {
                            base_url: st.ai_base_url.clone(),
                            api_key: if st.ai_api_key_input.is_empty() {
                                None
                            } else {
                                Some(st.ai_api_key_input.clone())
                            },
                            model: st.ai_model.clone(),
                            subtitle_language: st.rev_lang.clone(),
                            batch_size: st.rev_batch_size,
                            glossary: st.rev_glossary.clone(),
                            temperature: 0.4,
                            max_tokens: st.ai_max_tokens,
                            thinking: st.ai_thinking,
                            timeout_seconds: 180,
                        };
                        let cancel = Arc::clone(&st.ai_cancel);
                        let tx = async_tx.clone();
                        runtime.spawn(async move {
                            let res = match AiClient::new() {
                                Ok(c) => ReviewService::new(c)
                                    .review_lines(&cfg, &items, Some(cancel))
                                    .await
                                    .map_err(|e| e.to_string()),
                                Err(e) => Err(e.to_string()),
                            };
                            let _ = tx.send(AsyncTaskResult::BatchReviewed(res));
                        });
                    }
                }
            });

            if !st.rev_status.is_empty() {
                ui.label(&st.rev_status);
            }
            ui.separator();

            ScrollArea::vertical().max_height(280.0).show(ui, |ui| {
                for s in &mut st.rev_suggestions {
                    ui.group(|ui| {
                        ui.horizontal(|ui| {
                            ui.checkbox(&mut s.selected, format!("ID {}", s.id));
                            ui.label(RichText::new(&s.reason).italics().small());
                        });
                        ui.label(
                            RichText::new(format!("- {}", s.original))
                                .color(Color32::from_rgb(245, 130, 130)),
                        );
                        ui.label(
                            RichText::new(format!("+ {}", s.suggested))
                                .color(Color32::from_rgb(130, 235, 145)),
                        );
                    });
                }
                if st.rev_suggestions.is_empty() {
                    ui.label("No suggestions yet. Click Run Review.");
                }
            });

            ui.separator();
            ui.horizontal(|ui| {
                if ui.button("Select All").clicked() {
                    for s in &mut st.rev_suggestions {
                        s.selected = true;
                    }
                }
                if ui.button("Select None").clicked() {
                    for s in &mut st.rev_suggestions {
                        s.selected = false;
                    }
                }
                if ui.button("Apply Checked").clicked() {
                    apply_checked = true;
                }
            });
        });

    if apply_checked {
        let mut applied = 0usize;
        for s in &st.rev_suggestions {
            if !s.selected {
                continue;
            }
            if let Some(ev) = ctx
                .subs
                .file_mut()
                .events
                .iter_mut()
                .find(|e| e.id as i64 == s.id)
            {
                ev.text = s.suggested.clone();
                applied += 1;
            }
        }
        if applied > 0 {
            ctx.subs.commit("AI review apply", CommitType::DIAG_TEXT, None);
            ctx.sync_subtitles_provider();
            st.rev_status = format!("Applied {applied} revision(s).");
        }
    }
    st.ai_review_open = open;
}

// ============================================================================
// 4. AI Timing (All 8 Audio Presets)
// ============================================================================

fn show_ai_timing_dialog(
    egui_ctx: &egui::Context,
    ctx: &mut AppContext,
    rt: Option<&tokio::runtime::Runtime>,
    async_tx: &mpsc::Sender<AsyncTaskResult>,
    st: &mut SgmyDialogsState,
) {
    if !st.ai_timing_open {
        return;
    }
    let mut open = st.ai_timing_open;
    let mut apply_timed = false;
    let presets = audio_timing_presets();

    egui::Window::new("AI Auto-Timing & Forced Alignment (8 Presets)")
        .open(&mut open)
        .default_size([560.0, 440.0])
        .show(egui_ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label("Audio Preset:");
                let pname = presets
                    .get(st.tm_preset_idx)
                    .map(|p| p.name)
                    .unwrap_or("Custom");
                egui::ComboBox::from_id_salt("tm_preset_combo")
                    .selected_text(pname)
                    .width(260.0)
                    .show_ui(ui, |ui| {
                        for (i, p) in presets.iter().enumerate() {
                            if ui.selectable_label(st.tm_preset_idx == i, p.name).clicked() {
                                st.tm_preset_idx = i;
                                st.tm_base_url = p.base_url.to_string();
                                st.tm_model = p.model.to_string();
                                st.tm_engine = p.engine;
                            }
                        }
                    });
            });
            ui.horizontal(|ui| {
                ui.label("Endpoint URL:");
                ui.text_edit_singleline(&mut st.tm_base_url);
            });
            ui.horizontal(|ui| {
                ui.label("Model:");
                ui.text_edit_singleline(&mut st.tm_model);
                ui.label("Language:");
                egui::ComboBox::from_id_salt("tm_lang_combo")
                    .selected_text(
                        TIMING_LANGUAGES
                            .iter()
                            .find(|(c, _)| *c == st.tm_language_code)
                            .map(|(_, l)| *l)
                            .unwrap_or("Auto-detect"),
                    )
                    .show_ui(ui, |ui| {
                        for &(code, lbl) in TIMING_LANGUAGES {
                            ui.selectable_value(&mut st.tm_language_code, code.to_string(), lbl);
                        }
                    });
            });
            ui.horizontal(|ui| {
                ui.label("Task:");
                ui.radio_value(&mut st.tm_task_mode, TimingTaskMode::SpeechToSubtitles, "Transcribe");
                ui.radio_value(&mut st.tm_task_mode, TimingTaskMode::LineForcedAlignment, "Line Align");
                ui.radio_value(&mut st.tm_task_mode, TimingTaskMode::WordKaraoke, "Word Karaoke (\\kf)");
            });
            ui.horizontal(|ui| {
                ui.label("Range:");
                ui.radio_value(&mut st.tm_range_mode, TimingRangeMode::FullTrack, "Full Track");
                ui.radio_value(&mut st.tm_range_mode, TimingRangeMode::SelectedLines, "Selection");
                ui.radio_value(&mut st.tm_range_mode, TimingRangeMode::CustomRange, "Custom");
            });
            if st.tm_range_mode == TimingRangeMode::CustomRange {
                ui.horizontal(|ui| {
                    ui.label("From:");
                    ui.add(egui::TextEdit::singleline(&mut st.tm_custom_start).desired_width(85.0));
                    ui.label("To:");
                    ui.add(egui::TextEdit::singleline(&mut st.tm_custom_end).desired_width(85.0));
                });
            }
            ui.horizontal(|ui| {
                ui.label("Chunk (s):");
                ui.add(egui::DragValue::new(&mut st.tm_chunk_seconds).range(30..=900));
                ui.label("Silence search (s):");
                ui.add(egui::DragValue::new(&mut st.tm_silence_window_seconds).range(0..=60));
            });
            ui.horizontal(|ui| {
                ui.label("Output:");
                ui.radio_value(&mut st.tm_output_mode, TimingOutputMode::ReplaceAll, "Replace All");
                ui.radio_value(&mut st.tm_output_mode, TimingOutputMode::Append, "Append");
                ui.radio_value(&mut st.tm_output_mode, TimingOutputMode::UpdateInPlace, "Update In-Place");
            });

            ui.separator();
            let has_audio = ctx.audio.provider().is_some();
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(has_audio && !st.ai_busy, egui::Button::new("Run AI Timing"))
                    .clicked()
                {
                    if let (Some(runtime), Some(prov)) = (rt, ctx.audio.provider().cloned()) {
                        let dur_ms = ctx.audio.duration_ms().max(1);
                        let (r_start, r_end) = match st.tm_range_mode {
                            TimingRangeMode::FullTrack => (0, dur_ms),
                            TimingRangeMode::SelectedLines => {
                                let pr = ctx.active_audio_line_range();
                                (pr.begin() as i64, pr.end() as i64)
                            }
                            TimingRangeMode::CustomRange => (
                                Time::from_ass_str(&st.tm_custom_start).ms() as i64,
                                Time::from_ass_str(&st.tm_custom_end).ms() as i64,
                            ),
                        };
                        let target_lines: Vec<(i64, String)> = ctx
                            .subs
                            .file()
                            .events
                            .iter()
                            .filter(|e| !e.comment)
                            .map(|e| (e.id as i64, e.get_stripped_text()))
                            .collect();
                        st.ai_busy = true;
                        st.ai_cancel.store(false, Ordering::Relaxed);
                        st.tm_status = "Chunking audio & calling AI timing...".to_string();
                        let cfg = TimingConfig {
                            task_mode: st.tm_task_mode,
                            engine: st.tm_engine,
                            base_url: st.tm_base_url.clone(),
                            api_key: if st.ai_api_key_input.is_empty() {
                                None
                            } else {
                                Some(st.ai_api_key_input.clone())
                            },
                            model: st.tm_model.clone(),
                            language: if st.tm_language_code.is_empty() {
                                None
                            } else {
                                Some(st.tm_language_code.clone())
                            },
                            timeout_seconds: 300,
                        };
                        let chunk_s = st.tm_chunk_seconds;
                        let win_s = st.tm_silence_window_seconds;
                        let cancel = Arc::clone(&st.ai_cancel);
                        let tx = async_tx.clone();
                        runtime.spawn(async move {
                            let plan = plan_silence_aware_chunks(
                                prov.as_ref(),
                                r_start,
                                r_end,
                                chunk_s,
                                win_s,
                                Some(&cancel),
                            );
                            let mut wav_chunks = Vec::new();
                            for c in plan {
                                let wav = extract_mono_16k_wav(
                                    prov.as_ref(),
                                    c.start_ms,
                                    c.end_ms,
                                    Some(&cancel),
                                );
                                wav_chunks.push((
                                    ChunkSpan {
                                        start_ms: c.start_ms,
                                        end_ms: c.end_ms,
                                    },
                                    wav,
                                ));
                            }
                            let res = match AiClient::new() {
                                Ok(client) => TimingService::new(client)
                                    .align_chunks(
                                        &cfg,
                                        &wav_chunks,
                                        &target_lines,
                                        r_start,
                                        r_end,
                                        Some(cancel),
                                    )
                                    .await
                                    .map_err(|e| e.to_string()),
                                Err(e) => Err(e.to_string()),
                            };
                            let _ = tx.send(AsyncTaskResult::AudioTimed(res));
                        });
                    }
                }
                if !st.tm_last_lines.is_empty() && ui.button("Apply Result").clicked() {
                    apply_timed = true;
                }
                if !has_audio {
                    ui.label(RichText::new("Load audio first.").color(Color32::YELLOW));
                }
            });
            if !st.tm_status.is_empty() {
                ui.label(&st.tm_status);
            }
        });

    if apply_timed && !st.tm_last_lines.is_empty() {
        match st.tm_output_mode {
            TimingOutputMode::ReplaceAll => {
                ctx.subs.file_mut().events.clear();
                for al in &st.tm_last_lines {
                    let mut d = AssDialogue::new();
                    d.start = Time::new(al.start_ms as i32);
                    d.end = Time::new(al.end_ms as i32);
                    d.text = al.text.clone();
                    ctx.subs.file_mut().events.push(d);
                }
            }
            TimingOutputMode::UpdateInPlace => {
                for al in &st.tm_last_lines {
                    if let Some(ev) = ctx
                        .subs
                        .file_mut()
                        .events
                        .iter_mut()
                        .find(|e| e.id as i64 == al.source_line_id)
                    {
                        ev.start = Time::new(al.start_ms as i32);
                        ev.end = Time::new(al.end_ms as i32);
                        if !al.text.is_empty() {
                            ev.text = al.text.clone();
                        }
                    }
                }
            }
            TimingOutputMode::Append | TimingOutputMode::ReplaceInRange => {
                for al in &st.tm_last_lines {
                    let mut d = AssDialogue::new();
                    d.start = Time::new(al.start_ms as i32);
                    d.end = Time::new(al.end_ms as i32);
                    d.text = al.text.clone();
                    ctx.subs.file_mut().events.push(d);
                }
            }
        }
        ctx.subs.commit(
            "AI timing",
            CommitType::DIAG_ADDREM | CommitType::DIAG_TIME | CommitType::DIAG_TEXT,
            None,
        );
        ctx.clamp_selection();
        ctx.sync_subtitles_provider();
        ctx.sync_audio_timing_from_selection();
        st.tm_status = format!("Applied {} timed line(s).", st.tm_last_lines.len());
    }
    st.ai_timing_open = open;
}

// ============================================================================
// 5. Collaboration Host / Join / Panel
// ============================================================================

fn show_collab_host_dialog(
    egui_ctx: &egui::Context,
    ctx: &mut AppContext,
    collab: &mut CollabController,
    st: &mut SgmyDialogsState,
) {
    if !st.collab_host_open {
        return;
    }
    let mut open = st.collab_host_open;
    let mut start = false;
    egui::Window::new("Host Collaboration Room (E2EE)")
        .open(&mut open)
        .default_size([440.0, 340.0])
        .show(egui_ctx, |ui| {
            ui.horizontal(|ui| {
                ui.radio_value(&mut st.collab_is_relay, false, "LAN Host (TCP 36921)");
                ui.radio_value(&mut st.collab_is_relay, true, "Relay Server (WSS)");
            });
            ui.horizontal(|ui| {
                ui.label("Nickname:");
                ui.text_edit_singleline(&mut st.collab_nickname);
            });
            ui.horizontal(|ui| {
                ui.label("Project Name:");
                ui.text_edit_singleline(&mut st.collab_project_name);
            });
            if st.collab_is_relay {
                ui.horizontal(|ui| {
                    ui.label("Relay URL:");
                    ui.text_edit_singleline(&mut st.collab_relay_url);
                });
                ui.horizontal(|ui| {
                    ui.label("Access Token:");
                    ui.add(egui::TextEdit::singleline(&mut st.collab_relay_token).password(true));
                });
            } else {
                ui.horizontal(|ui| {
                    ui.label("LAN Port:");
                    ui.add(egui::DragValue::new(&mut st.collab_lan_port).range(1024..=65535));
                });
            }
            ui.separator();
            ui.checkbox(&mut st.collab_policy.link_enabled, "Allow join via share link");
            ui.checkbox(&mut st.collab_policy.approval_required, "Require host approval");
            ui.horizontal(|ui| {
                ui.label("Default Join Role:");
                egui::ComboBox::from_id_salt("collab_host_role")
                    .selected_text(st.collab_policy.default_join_role.as_str())
                    .show_ui(ui, |ui| {
                        for r in [
                            Role::CoHost,
                            Role::Editor,
                            Role::Translator,
                            Role::Timer,
                            Role::Typesetter,
                            Role::Viewer,
                        ] {
                            ui.selectable_value(&mut st.collab_policy.default_join_role, r, r.as_str());
                        }
                    });
            });
            ui.separator();
            if ui.button("Start Hosting").clicked() {
                start = true;
            }
        });
    if start {
        let shadow = ass_file_to_shadow(ctx.subs.file());
        if st.collab_is_relay {
            collab.start_relay_host(
                st.collab_relay_url.clone(),
                st.collab_relay_token.clone(),
                st.collab_project_name.clone(),
                st.collab_policy.clone(),
                shadow,
            );
        } else {
            collab.start_lan_host(
                st.collab_project_name.clone(),
                "127.0.0.1",
                st.collab_lan_port,
                st.collab_policy.clone(),
                shadow,
            );
        }
        ctx.collab_active = collab.is_active();
        ctx.collab_voice_url = collab.voice_room_url();
        st.collab_panel_open = true;
        open = false;
    }
    st.collab_host_open = open;
}

fn show_collab_join_dialog(
    egui_ctx: &egui::Context,
    ctx: &mut AppContext,
    collab: &mut CollabController,
    st: &mut SgmyDialogsState,
) {
    if !st.collab_join_open {
        return;
    }
    let mut open = st.collab_join_open;
    let mut join = false;
    egui::Window::new("Join Collaboration Room")
        .open(&mut open)
        .default_size([440.0, 260.0])
        .show(egui_ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label("Nickname:");
                ui.text_edit_singleline(&mut st.collab_nickname);
            });
            ui.horizontal(|ui| {
                ui.label("Share Link / Room Code / IP:Port:");
                ui.text_edit_singleline(&mut st.collab_join_target);
            });
            ui.horizontal(|ui| {
                ui.label("Invite Code (optional):");
                ui.text_edit_singleline(&mut st.collab_join_invite);
            });
            ui.horizontal(|ui| {
                ui.label("Join Password (optional):");
                ui.add(egui::TextEdit::singleline(&mut st.collab_join_pass).password(true));
            });
            if ui.button("Join").clicked() {
                join = true;
            }
            if !st.collab_status.is_empty() {
                ui.label(&st.collab_status);
            }
        });

    if join {
        let parsed = parse_sync_target(st.collab_join_target.trim(), &st.collab_relay_url);
        let inv = if st.collab_join_invite.trim().is_empty() {
            if parsed.invite_code.is_empty() {
                None
            } else {
                Some(parsed.invite_code)
            }
        } else {
            Some(st.collab_join_invite.trim().to_string())
        };
        let res = match parsed.kind {
            SyncTargetKind::DirectWs => collab.start_lan_peer(
                parsed.host,
                parsed.port,
                st.collab_nickname.clone(),
                parsed.room_key,
                inv,
            ),
            SyncTargetKind::RelayJoin
            | SyncTargetKind::RelayHostAttach
            | SyncTargetKind::RelayInviteCode => collab.start_relay_peer(
                if parsed.relay_url.is_empty() {
                    st.collab_relay_url.clone()
                } else {
                    parsed.relay_url
                },
                parsed.room_code,
                st.collab_nickname.clone(),
                parsed.room_key,
                inv,
                if st.collab_join_pass.is_empty() {
                    if parsed.join_pass.is_empty() {
                        None
                    } else {
                        Some(parsed.join_pass)
                    }
                } else {
                    Some(st.collab_join_pass.clone())
                },
            ),
            SyncTargetKind::Invalid => Err("Invalid room code, LAN address, or share link.".into()),
        };
        match res {
            Ok(()) => {
                ctx.collab_active = collab.is_active();
                st.collab_panel_open = true;
                st.collab_status.clear();
                open = false;
            }
            Err(e) => st.collab_status = e,
        }
    }
    st.collab_join_open = open;
}

fn show_collab_panel_dialog(
    egui_ctx: &egui::Context,
    ctx: &mut AppContext,
    collab: &mut CollabController,
    st: &mut SgmyDialogsState,
) {
    if !st.collab_panel_open {
        return;
    }
    let mut open = st.collab_panel_open;
    egui::Window::new("Collaboration Panel")
        .open(&mut open)
        .default_size([560.0, 480.0])
        .show(egui_ctx, |ui| {
            if !collab.is_active() {
                ui.label("Not currently in a collaboration session.");
                ui.horizontal(|ui| {
                    if ui.button("Host Room...").clicked() {
                        st.collab_host_open = true;
                    }
                    if ui.button("Join Room...").clicked() {
                        st.collab_join_open = true;
                    }
                });
                return;
            }

            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new(format!(
                        "Mode: {:?} | State: {:?} | Room: {} | Rev: {}",
                        collab.mode(),
                        collab.state(),
                        collab.room_code(),
                        collab.revision()
                    ))
                    .strong(),
                );
                if let Some(link) = collab.share_web_link() {
                    if ui.small_button("Copy Share Link").clicked() {
                        ui.ctx().copy_text(link);
                        ctx.set_status("Copied E2EE collaboration share link");
                    }
                }
                if ui.small_button("Leave").clicked() {
                    collab.leave("Left by user");
                    ctx.collab_active = false;
                }
            });

            if collab.is_host() {
                ui.separator();
                ui.horizontal_wrapped(|ui| {
                    let mut frozen = collab.policy().global_frozen;
                    if ui.checkbox(&mut frozen, "Freeze Document").changed() {
                        collab.set_global_frozen(frozen);
                    }
                    ui.label("Invite label:");
                    ui.add(
                        egui::TextEdit::singleline(&mut st.collab_invite_label).desired_width(90.0),
                    );
                    if ui.small_button("Issue Single-Use Invite").clicked() {
                        if let Ok((code, _)) = collab.issue_local_invite(
                            st.collab_invite_label.clone(),
                            None,
                            st.collab_invite_role,
                            st.collab_invite_role.default_perm_mask(),
                            1,
                        ) {
                            st.collab_last_invite_code = code;
                        }
                    }
                });
                if !st.collab_last_invite_code.is_empty() {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(format!("Invite Code: {}", st.collab_last_invite_code))
                                .monospace(),
                        );
                        if ui.small_button("Copy").clicked() {
                            ui.ctx().copy_text(st.collab_last_invite_code.clone());
                        }
                    });
                }
            }

            ui.separator();
            ui.label(RichText::new("Members:").strong());
            let members = collab.members();
            let mut kick_id = None;
            let mut approve_id = None;
            for m in &members {
                ui.horizontal(|ui| {
                    let badge_c = Color32::from_rgb(m.color_rgb[0], m.color_rgb[1], m.color_rgb[2]);
                    ui.colored_label(badge_c, "●");
                    ui.label(format!(
                        "{} ({}{})",
                        m.nickname,
                        m.role.as_str(),
                        if m.is_self { ", you" } else { "" }
                    ));
                    if collab.is_host() && !m.is_self {
                        if m.pending_approval && ui.small_button("Approve").clicked() {
                            approve_id = Some(m.peer_id);
                        }
                        if ui.small_button("Kick").clicked() {
                            kick_id = Some(m.peer_id);
                        }
                    }
                });
            }
            if let Some(pid) = approve_id {
                collab.approve_pending_peer(pid, true);
            }
            if let Some(pid) = kick_id {
                collab.kick_member(pid);
            }

            ui.separator();
            ui.label(RichText::new("Chat:").strong());
            ScrollArea::vertical()
                .id_salt("collab_chat_scroll")
                .max_height(150.0)
                .show(ui, |ui| {
                    for msg in collab.chat_history() {
                        if msg.is_system {
                            ui.label(RichText::new(format!("[System] {}", msg.text)).italics().small());
                        } else {
                            ui.label(format!("{}: {}", msg.sender_name, msg.text));
                        }
                    }
                });
            ui.horizontal(|ui| {
                let enter = ui
                    .text_edit_singleline(&mut st.collab_chat_input)
                    .lost_focus()
                    && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if (ui.button("Send").clicked() || enter) && !st.collab_chat_input.trim().is_empty() {
                    collab.send_chat(&st.collab_chat_input);
                    st.collab_chat_input.clear();
                }
            });
        });
    st.collab_panel_open = open;
}

// ============================================================================
// 6. LRC / TTML Workbench Editor (All 8 Utilities)
// ============================================================================

fn show_lrc_ttml_workbench(
    egui_ctx: &egui::Context,
    ctx: &mut AppContext,
    st: &mut SgmyDialogsState,
) {
    if !st.lrc_editor_open {
        return;
    }
    let mut open = st.lrc_editor_open;
    egui::Window::new("LRC / TTML Lyrics Workbench")
        .open(&mut open)
        .default_size([720.0, 540.0])
        .show(egui_ctx, |ui| {
            ui.horizontal_wrapped(|ui| {
                if ui.button("Load from Project (LRC)").clicked() {
                    let fps = ctx.active_framerate();
                    if let Ok(s) = LrcSubtitleFormat.write_string(ctx.subs.file(), &fps) {
                        st.lrc_text = s;
                        st.lrc_status = "Loaded project as LRC.".to_string();
                    }
                }
                if ui.button("Load from Project (TTML)").clicked() {
                    let fps = ctx.active_framerate();
                    if let Ok(s) = TtmlSubtitleFormat.write_string(ctx.subs.file(), &fps) {
                        st.lrc_text = s;
                        st.lrc_status = "Loaded project as TTML.".to_string();
                    }
                }
                if ui.button("Open File...").clicked() {
                    if let Some(p) = native_open_file("Open LRC / TTML", "Lyrics", &["lrc", "ttml", "xml", "txt"]) {
                        if let Ok(content) = std::fs::read_to_string(&p) {
                            st.lrc_text = content;
                            st.lrc_status = format!("Loaded {}", p.display());
                        }
                    }
                }
                if ui.button("Apply to Project").clicked() {
                    let mut file = AssFile::new();
                    let fps = ctx.active_framerate();
                    let is_ttml = st.lrc_text.trim_start().starts_with('<');
                    let res = if is_ttml {
                        TtmlSubtitleFormat.read_str(&mut file, &st.lrc_text, &fps)
                    } else {
                        LrcSubtitleFormat.read_str(&mut file, &st.lrc_text, &fps)
                    };
                    match res {
                        Ok(()) => {
                            ctx.subs.reset(file, ctx.subs.filename().map(|p| p.to_path_buf()));
                            ctx.clamp_selection();
                            ctx.sync_subtitles_provider();
                            ctx.sync_audio_timing_from_selection();
                            st.lrc_status = "Applied lyrics to project.".to_string();
                        }
                        Err(e) => st.lrc_status = format!("Parse error: {e}"),
                    }
                }
            });

            ui.separator();
            // All 8 Workbench Tools Bar
            ui.horizontal_wrapped(|ui| {
                if ui.small_button("1. Diagnostics").clicked() {
                    let issues = scan_lrc_timing_issues(&st.lrc_text);
                    st.lrc_status = if issues.is_empty() {
                        "Diagnostics: 0 issues found.".to_string()
                    } else {
                        format!(
                            "Diagnostics: {} issue(s). First: line {} ({:?})",
                            issues.len(),
                            issues[0].line_num,
                            issues[0].kind
                        )
                    };
                }
                if ui.small_button("2. Repair Syntax").clicked() {
                    let (repaired, n) = repair_lrc_syntax(&st.lrc_text);
                    st.lrc_text = repaired;
                    st.lrc_status = format!("Repaired {n} timestamp syntax issue(s).");
                }
                if ui.small_button("3. Word -> Line").clicked() {
                    st.lrc_text = word_to_line_lrc(&st.lrc_text);
                    st.lrc_status = "Converted enhanced word-level LRC to line-level.".to_string();
                }
                if ui.small_button("4. Clean Genius Tags").clicked() {
                    let (out, n) = clean_genius_section_tags(&st.lrc_text);
                    st.lrc_text = out;
                    st.lrc_status = format!("Removed {n} section marker line(s).");
                }
                if ui.small_button("5. Remove Blanks").clicked() {
                    let (out, n) = remove_blank_lines(&st.lrc_text);
                    st.lrc_text = out;
                    st.lrc_status = format!("Removed {n} blank line(s).");
                }
                egui::ComboBox::from_id_salt("lrc_case_combo")
                    .selected_text(format!("{:?}", st.lrc_case_mode))
                    .width(90.0)
                    .show_ui(ui, |ui| {
                        for m in [CaseMode::Sentence, CaseMode::Title, CaseMode::Lower] {
                            ui.selectable_value(&mut st.lrc_case_mode, m, format!("{m:?}"));
                        }
                    });
                if ui.small_button("6. Case Convert").clicked() {
                    st.lrc_text = timestamp_safe_case_convert(&st.lrc_text, st.lrc_case_mode);
                    st.lrc_status = "Converted case (timestamp-safe).".to_string();
                }
            });

            // Tool 7: Linear Time Transform & Tool 8: Bilingual Split
            ui.horizontal_wrapped(|ui| {
                ui.label("Scale:");
                ui.add(egui::DragValue::new(&mut st.lrc_linear_scale).range(0.1..=10.0).speed(0.01));
                ui.label("Offset(ms):");
                ui.add(egui::DragValue::new(&mut st.lrc_linear_offset_ms).range(-600_000..=600_000));
                if ui.small_button("7. Transform Times").clicked() {
                    let (out, n) = linear_time_transform(
                        &st.lrc_text,
                        st.lrc_linear_scale,
                        st.lrc_linear_offset_ms,
                        st.lrc_linear_after_ms,
                        false,
                    );
                    st.lrc_text = out;
                    st.lrc_status = format!("Transformed {n} timestamp(s).");
                }
                ui.separator();
                ui.label("Split delim:");
                ui.add(egui::TextEdit::singleline(&mut st.lrc_split_delim).desired_width(45.0));
                if ui.small_button("8. Bilingual Split").clicked() {
                    let (out, n) = split_bilingual_lrc(&st.lrc_text, &st.lrc_split_delim, st.lrc_split_mode);
                    st.lrc_text = out;
                    st.lrc_status = format!("Split {n} bilingual line(s).");
                }
            });

            ui.separator();
            ui.columns(2, |cols| {
                cols[0].label(RichText::new("Primary LRC / TTML:").strong());
                ScrollArea::vertical()
                    .id_salt("lrc_main_scroll")
                    .max_height(270.0)
                    .show(&mut cols[0], |ui| {
                        ui.add(
                            egui::TextEdit::multiline(&mut st.lrc_text)
                                .font(egui::TextStyle::Monospace)
                                .desired_width(f32::INFINITY)
                                .desired_rows(16),
                        );
                    });

                cols[1].label(RichText::new("Untimed Translation Alignment:").strong());
                cols[1].horizontal(|ui| {
                    ui.checkbox(&mut st.lrc_smart_align, "Smart Align");
                    ui.checkbox(&mut st.lrc_preserve_credits, "Preserve Credits");
                    if ui.small_button("Align").clicked() {
                        let (out, n) = apply_untimed_translation(
                            &st.lrc_text,
                            &st.lrc_translation_text,
                            st.lrc_trans_mode,
                            &st.lrc_trans_template,
                            st.lrc_smart_align,
                            st.lrc_preserve_credits,
                        );
                        st.lrc_text = out;
                        st.lrc_status = format!("Aligned {n} translation line(s).");
                    }
                });
                ScrollArea::vertical()
                    .id_salt("lrc_trans_scroll")
                    .max_height(240.0)
                    .show(&mut cols[1], |ui| {
                        ui.add(
                            egui::TextEdit::multiline(&mut st.lrc_translation_text)
                                .desired_width(f32::INFINITY)
                                .desired_rows(14),
                        );
                    });
            });

            if !st.lrc_status.is_empty() {
                ui.separator();
                ui.label(&st.lrc_status);
            }
        });
    st.lrc_editor_open = open;
}

// ============================================================================
// 7. SGMY Timing, Text, CJK & Furigana Tools
// ============================================================================

fn show_fix_errors_dialog(
    egui_ctx: &egui::Context,
    ctx: &mut AppContext,
    st: &mut SgmyDialogsState,
) {
    if !st.fix_errors_open {
        return;
    }
    let mut open = st.fix_errors_open;
    let mut run = false;
    egui::Window::new("Fix Common Subtitle Errors")
        .open(&mut open)
        .resizable(false)
        .show(egui_ctx, |ui| {
            let c = &mut st.fix_errors_cfg;
            ui.checkbox(&mut c.fix_overlaps, "Trim overlapping timings");
            ui.checkbox(&mut c.fix_short_gaps, "Enforce minimum gap");
            ui.checkbox(&mut c.fix_short_durations, "Extend short durations");
            ui.checkbox(&mut c.fix_long_durations, "Trim overly long durations");
            ui.checkbox(&mut c.remove_empty, "Remove whitespace-only empty lines");
            ui.checkbox(&mut c.strip_trailing_whitespace, "Strip trailing whitespace");
            ui.checkbox(&mut c.selection_only, "Selected lines only");
            ui.horizontal(|ui| {
                ui.label("Min gap (ms):");
                ui.add(egui::DragValue::new(&mut c.min_gap_ms).range(0..=5000));
            });
            ui.horizontal(|ui| {
                ui.label("Min dur (ms):");
                ui.add(egui::DragValue::new(&mut c.min_duration_ms).range(0..=10000));
                ui.label("Max dur (ms):");
                ui.add(egui::DragValue::new(&mut c.max_duration_ms).range(500..=60000));
            });
            ui.separator();
            if ui.button("Fix Errors").clicked() {
                run = true;
            }
            if !st.fix_errors_status.is_empty() {
                ui.label(&st.fix_errors_status);
            }
        });
    if run {
        let sel = ctx.selection.selected_indices.clone();
        let rep = fix_common_errors(ctx.subs.file_mut(), Some(&sel), &st.fix_errors_cfg);
        ctx.subs.commit(
            "fix common errors",
            CommitType::DIAG_ADDREM | CommitType::DIAG_TIME | CommitType::DIAG_TEXT,
            None,
        );
        ctx.clamp_selection();
        ctx.sync_subtitles_provider();
        ctx.sync_audio_timing_from_selection();
        st.fix_errors_status = format!(
            "Overlaps: {}, Gaps: {}, Short: {}, Long: {}, Empty removed: {}, Trailing WS: {}",
            rep.overlaps_trimmed,
            rep.short_gaps_fixed,
            rep.short_durations_extended,
            rep.long_durations_trimmed,
            rep.empty_lines_removed,
            rep.trailing_whitespace_stripped
        );
    }
    st.fix_errors_open = open;
}

fn show_stitch_dialog(
    egui_ctx: &egui::Context,
    ctx: &mut AppContext,
    st: &mut SgmyDialogsState,
) {
    if !st.stitch_open {
        return;
    }
    let mut open = st.stitch_open;
    let mut run = false;
    egui::Window::new("Stitch Timings")
        .open(&mut open)
        .resizable(false)
        .show(egui_ctx, |ui| {
            let c = &mut st.stitch_cfg;
            ui.horizontal(|ui| {
                ui.label("Anchor:");
                ui.radio_value(&mut c.anchor, StitchAnchor::PrevEnd, "Previous End");
                ui.radio_value(&mut c.anchor, StitchAnchor::NextStart, "Next Start");
            });
            ui.horizontal(|ui| {
                ui.label("Max Gap (ms):");
                ui.add(egui::DragValue::new(&mut c.max_gap_ms).range(0..=30000));
            });
            ui.checkbox(&mut c.use_frames, "Snap to video frame boundaries");
            ui.checkbox(&mut c.selection_only, "Selected lines only");
            if ui.button("Stitch").clicked() {
                run = true;
            }
            if !st.stitch_status.is_empty() {
                ui.label(&st.stitch_status);
            }
        });
    if run {
        let sel = ctx.selection.selected_indices.clone();
        let fps = ctx.active_framerate();
        let rep = stitch_timings(ctx.subs.file_mut(), Some(&sel), Some(&fps), &st.stitch_cfg);
        if rep.changed > 0 {
            ctx.subs.commit("stitch timings", CommitType::DIAG_TIME, None);
            ctx.sync_subtitles_provider();
            ctx.sync_audio_timing_from_selection();
        }
        st.stitch_status = format!("Stitched {} line(s).", rep.changed);
    }
    st.stitch_open = open;
}

fn show_overlap_dialog(
    egui_ctx: &egui::Context,
    ctx: &AppContext,
    st: &mut SgmyDialogsState,
) {
    if !st.overlap_open {
        return;
    }
    let mut open = st.overlap_open;
    egui::Window::new("Check Style Overlaps")
        .open(&mut open)
        .default_size([520.0, 360.0])
        .show(egui_ctx, |ui| {
            if ui.button("Re-scan").clicked() || st.overlap_report.is_none() {
                st.overlap_report = Some(check_style_overlaps(ctx.subs.file()));
            }
            ui.separator();
            if let Some(ref rep) = st.overlap_report {
                ScrollArea::vertical().max_height(280.0).show(ui, |ui| {
                    ui.label(RichText::new(rep.format_text()).monospace().small());
                });
            }
        });
    st.overlap_open = open;
}

fn show_cleanup_dialog(
    egui_ctx: &egui::Context,
    ctx: &mut AppContext,
    st: &mut SgmyDialogsState,
) {
    if !st.cleanup_open {
        return;
    }
    let mut open = st.cleanup_open;
    let mut run = false;
    egui::Window::new("Subtitle Text Cleanup")
        .open(&mut open)
        .resizable(false)
        .show(egui_ctx, |ui| {
            let c = &mut st.cleanup_cfg;
            ui.checkbox(&mut c.replace_commas, "Replace CJK commas (，) with space");
            ui.checkbox(&mut c.clean_periods, "Clean CJK periods (。)");
            ui.checkbox(&mut c.replace_quotes, "Normalize curly quotes (“”) to ASCII");
            ui.checkbox(&mut c.check_double_spaces, "Check double spaces");
            ui.checkbox(&mut c.fix_double_spaces, "Collapse double spaces");
            ui.checkbox(&mut c.selection_only, "Selected lines only");
            if ui.button("Run Cleanup").clicked() {
                run = true;
            }
            if !st.cleanup_status.is_empty() {
                ui.label(&st.cleanup_status);
            }
        });
    if run {
        let sel = ctx.selection.selected_indices.clone();
        let rep = cleanup_subtitle_text(ctx.subs.file_mut(), Some(&sel), &st.cleanup_cfg);
        if rep.changed_lines > 0 {
            ctx.subs.commit("subtitle text cleanup", CommitType::DIAG_TEXT, None);
            ctx.sync_subtitles_provider();
        }
        st.cleanup_status = format!(
            "Checked {}, changed {} (commas: {}, periods: {}/{}, quotes: {}, spaces: {}).",
            rep.checked_lines,
            rep.changed_lines,
            rep.comma_replacements,
            rep.periods_spaced,
            rep.periods_removed,
            rep.quote_replacements,
            rep.double_space_runs_fixed
        );
    }
    st.cleanup_open = open;
}

fn show_chinese_dialog(
    egui_ctx: &egui::Context,
    ctx: &mut AppContext,
    st: &mut SgmyDialogsState,
) {
    if !st.chinese_open {
        return;
    }
    let mut open = st.chinese_open;
    let mut run = false;
    let (s2t_n, t2s_n) = conversion_table_sizes();
    egui::Window::new("Chinese S2T / T2S Conversion")
        .open(&mut open)
        .resizable(false)
        .show(egui_ctx, |ui| {
            ui.label(
                RichText::new(format!(
                    "Pure-Rust offline table ({s2t_n} S2T / {t2s_n} T2S chars + context phrases, tag-safe)"
                ))
                .small(),
            );
            ui.radio_value(
                &mut st.chinese_cfg.direction,
                ChineseConvertDirection::ToTraditional,
                "Simplified -> Traditional (简 -> 繁)",
            );
            ui.radio_value(
                &mut st.chinese_cfg.direction,
                ChineseConvertDirection::ToSimplified,
                "Traditional -> Simplified (繁 -> 简)",
            );
            ui.checkbox(&mut st.chinese_cfg.selection_only, "Selected lines only");
            if ui.button("Convert").clicked() {
                run = true;
            }
            if !st.chinese_status.is_empty() {
                ui.label(&st.chinese_status);
            }
        });
    if run {
        let sel = ctx.selection.selected_indices.clone();
        let rep = convert_chinese_subtitles(ctx.subs.file_mut(), Some(&sel), &st.chinese_cfg);
        if rep.changed_lines > 0 {
            ctx.subs.commit("chinese conversion", CommitType::DIAG_TEXT, None);
            ctx.sync_subtitles_provider();
        }
        st.chinese_status = format!(
            "Converted {} line(s) ({} plain blocks).",
            rep.changed_lines, rep.plain_blocks_changed
        );
    }
    st.chinese_open = open;
}

fn show_pair_check_dialog(
    egui_ctx: &egui::Context,
    ctx: &mut AppContext,
    st: &mut SgmyDialogsState,
) {
    if !st.pair_check_open {
        return;
    }
    let mut open = st.pair_check_open;
    let mut jump_row: Option<usize> = None;
    egui::Window::new("Check Paired Punctuation")
        .open(&mut open)
        .default_size([500.0, 340.0])
        .show(egui_ctx, |ui| {
            ui.horizontal(|ui| {
                ui.checkbox(&mut st.pair_check_cfg.selection_only, "Selected only");
                if ui.button("Scan").clicked() || st.pair_check_report.is_none() {
                    st.pair_check_report = Some(check_paired_punctuation(
                        ctx.subs.file(),
                        Some(&ctx.selection.selected_indices),
                        &st.pair_check_cfg,
                    ));
                }
            });
            ui.separator();
            if let Some(ref rep) = st.pair_check_report {
                ui.label(format!(
                    "Checked {} lines — {} line(s) with issues ({} total).",
                    rep.checked_lines,
                    rep.issue_lines,
                    rep.issues.len()
                ));
                ScrollArea::vertical().max_height(220.0).show(ui, |ui| {
                    for iss in &rep.issues {
                        if ui
                            .selectable_label(false, format!("Row {}: {:?}", iss.row, iss.kind))
                            .clicked()
                        {
                            jump_row = Some(iss.row.saturating_sub(1));
                        }
                    }
                });
            }
        });
    if let Some(idx) = jump_row {
        let mut sel = BTreeSet::new();
        sel.insert(idx);
        ctx.selection.set_selection(sel, Some(idx));
        ctx.clamp_selection();
        ctx.refresh_original_text();
    }
    st.pair_check_open = open;
}

fn show_furigana_dialog(
    egui_ctx: &egui::Context,
    ctx: &mut AppContext,
    st: &mut SgmyDialogsState,
) {
    if !st.furigana_open {
        return;
    }
    let mut open = st.furigana_open;
    let mut apply = false;
    egui::Window::new("Japanese Furigana Annotation")
        .open(&mut open)
        .default_size([540.0, 440.0])
        .show(egui_ctx, |ui| {
            let c = &mut st.furigana_cfg;
            ui.horizontal(|ui| {
                ui.label("Position:");
                ui.radio_value(&mut c.position, FuriganaPosition::Above, "Above");
                ui.radio_value(&mut c.position, FuriganaPosition::Below, "Below");
                ui.label("Kana:");
                ui.radio_value(&mut c.kana_mode, KanaMode::Hiragana, "Hiragana");
                ui.radio_value(&mut c.kana_mode, KanaMode::Katakana, "Katakana");
            });
            ui.horizontal(|ui| {
                ui.label("Size %:");
                ui.add(egui::DragValue::new(&mut c.size_percent).range(10..=100));
                ui.label("Outline %:");
                ui.add(egui::DragValue::new(&mut c.outline_percent).range(0..=100));
                ui.checkbox(&mut c.selection_only, "Selected only");
            });
            ui.horizontal(|ui| {
                if ui.button("Extract Kanji Terms").clicked() {
                    let mut terms = BTreeSet::new();
                    for ev in &ctx.subs.file().events {
                        if !ev.comment {
                            for t in extract_kanji_terms(&ev.text) {
                                terms.insert(t);
                            }
                        }
                    }
                    let mut lines = Vec::new();
                    for t in terms {
                        lines.push(format!("{t}="));
                    }
                    st.furigana_readings_text = lines.join("\n");
                    st.furigana_status = format!("Extracted {} kanji term(s).", lines.len());
                }
                if ui.button("Auto-fill via SudachiPy").clicked() {
                    let mut store = FuriganaReadingsStore::parse_text(&st.furigana_readings_text);
                    let sel = ctx.selection.selected_indices.clone();
                    match autofill_readings_sudachipy(
                        ctx.subs.file(),
                        Some(&sel),
                        &mut store,
                        &st.furigana_cfg,
                    ) {
                        Ok((filled, preserved)) => {
                            st.furigana_readings_text = store
                                .entries
                                .iter()
                                .map(|(k, v)| format!("{k}={v}"))
                                .collect::<Vec<_>>()
                                .join("\n");
                            st.furigana_status = format!(
                                "SudachiPy filled {filled} reading(s) (preserved {preserved})."
                            );
                        }
                        Err(e) => st.furigana_status = format!("SudachiPy unavailable: {e}"),
                    }
                }
            });
            ui.label("Readings (format: 漢字=かんじ or row#occ 漢字=かんじ):");
            ScrollArea::vertical().max_height(220.0).show(ui, |ui| {
                ui.add(
                    egui::TextEdit::multiline(&mut st.furigana_readings_text)
                        .desired_width(f32::INFINITY)
                        .desired_rows(10),
                );
            });
            ui.separator();
            if ui.button("Apply Furigana").clicked() {
                apply = true;
            }
            if !st.furigana_status.is_empty() {
                ui.label(&st.furigana_status);
            }
        });
    if apply {
        let store = FuriganaReadingsStore::parse_text(&st.furigana_readings_text);
        let sel = ctx.selection.selected_indices.clone();
        let rep = apply_furigana_annotations(ctx.subs.file_mut(), Some(&sel), &store, &st.furigana_cfg);
        if rep.changed_lines > 0 {
            ctx.subs.commit("furigana annotation", CommitType::DIAG_TEXT, None);
            ctx.sync_subtitles_provider();
        }
        st.furigana_status = format!(
            "Annotated {} line(s) (changed: {}).",
            rep.annotated_lines, rep.changed_lines
        );
    }
    st.furigana_open = open;
}

// ============================================================================
// 8. Music Lyrics Scroll Generator
// ============================================================================

fn show_lyric_scroll_dialog(
    egui_ctx: &egui::Context,
    ctx: &mut AppContext,
    st: &mut SgmyDialogsState,
) {
    if !st.lyric_scroll_open {
        return;
    }
    let mut open = st.lyric_scroll_open;
    let mut generate = false;

    egui::Window::new("Music Lyrics Scroll Generator")
        .open(&mut open)
        .default_size([560.0, 480.0])
        .show(egui_ctx, |ui| {
            ui.horizontal(|ui| {
                ui.selectable_value(&mut st.lyric_scroll_tab, 0, "Common");
                ui.selectable_value(&mut st.lyric_scroll_tab, 1, "Advanced");
            });
            ui.separator();
            let c = &mut st.lyric_scroll_cfg;

            if st.lyric_scroll_tab == 0 {
                ui.horizontal(|ui| {
                    ui.label("Scope:");
                    ui.radio_value(&mut c.scope, LyricScrollScope::All, "All Lines");
                    ui.radio_value(&mut c.scope, LyricScrollScope::Selected, "Selected");
                });
                ui.horizontal(|ui| {
                    ui.label("Language:");
                    ui.radio_value(&mut c.language_mode, LyricScrollLanguageMode::Single, "Single");
                    ui.radio_value(&mut c.language_mode, LyricScrollLanguageMode::Bilingual, "Bilingual");
                });
                ui.horizontal(|ui| {
                    ui.label("Source Action:");
                    ui.radio_value(&mut c.source_action, LyricScrollSourceAction::CommentHide, "Hide as Comment");
                    ui.radio_value(&mut c.source_action, LyricScrollSourceAction::Keep, "Keep");
                    ui.radio_value(&mut c.source_action, LyricScrollSourceAction::Delete, "Delete");
                });
                ui.horizontal(|ui| {
                    ui.label("Resolution:");
                    egui::ComboBox::from_id_salt("ls_res_combo")
                        .selected_text(format!("{:?}", c.resolution_preset))
                        .show_ui(ui, |ui| {
                            for p in [
                                LyricScrollResolutionPreset::ScriptPlayRes,
                                LyricScrollResolutionPreset::Uhd4K,
                                LyricScrollResolutionPreset::Fhd1080p,
                                LyricScrollResolutionPreset::Hd720p,
                                LyricScrollResolutionPreset::Vertical1080x1920,
                                LyricScrollResolutionPreset::Vertical720x1280,
                                LyricScrollResolutionPreset::Custom,
                            ] {
                                ui.selectable_value(&mut c.resolution_preset, p, format!("{p:?}"));
                            }
                        });
                    ui.label("Align:");
                    ui.radio_value(&mut c.horizontal_alignment, LyricScrollAlignment::Left, "L");
                    ui.radio_value(&mut c.horizontal_alignment, LyricScrollAlignment::Center, "C");
                    ui.radio_value(&mut c.horizontal_alignment, LyricScrollAlignment::Right, "R");
                });
                ui.horizontal(|ui| {
                    ui.label("Visible Surrounding Lines:");
                    ui.add(egui::DragValue::new(&mut c.visible_lines).range(0..=10));
                    ui.label("Transition (ms):");
                    ui.add(egui::DragValue::new(&mut c.transition_ms).range(0..=3000));
                });
                ui.horizontal(|ui| {
                    ui.checkbox(&mut c.animate, "Animate cubic-out \\move");
                    ui.checkbox(&mut c.clear_previous, "Clear previous generated");
                });
            } else {
                ui.horizontal(|ui| {
                    ui.label("Active Color:");
                    ui.text_edit_singleline(&mut c.active_color);
                    ui.label("Inactive Color:");
                    ui.text_edit_singleline(&mut c.inactive_color);
                });
                ui.horizontal(|ui| {
                    ui.label("Active Primary Font:");
                    ui.text_edit_singleline(&mut c.active_primary_font);
                });
                ui.horizontal(|ui| {
                    ui.label("Active Secondary Font:");
                    ui.text_edit_singleline(&mut c.active_secondary_font);
                });
                ui.horizontal(|ui| {
                    ui.label("Layer:");
                    ui.add(egui::DragValue::new(&mut c.layer).range(0..=999));
                    ui.label("Inactive Alpha:");
                    ui.add(egui::DragValue::new(&mut c.inactive_alpha).range(0..=255));
                    ui.label("Wrap After:");
                    ui.add(egui::DragValue::new(&mut c.wrap_after).range(0..=100));
                });
            }

            // Live Preview Snapshot
            ui.separator();
            let preview = build_lyric_scroll_preview(
                ctx.subs.file(),
                Some(&ctx.selection.selected_indices),
                c,
            );
            ui.group(|ui| {
                ui.label(
                    RichText::new(format!(
                        "Live Preview ({}x{}) — Active: {}",
                        preview.target_width, preview.target_height, preview.active_text
                    ))
                    .strong()
                    .small(),
                );
                if !preview.inactive_text.is_empty() {
                    ui.label(RichText::new(format!("Inactive: {}", preview.inactive_text)).small());
                }
            });

            ui.separator();
            if ui.button("Generate Lyric Scroll").clicked() {
                generate = true;
            }
            if !st.lyric_scroll_status.is_empty() {
                ui.label(&st.lyric_scroll_status);
            }
        });

    if generate {
        let sel = ctx.selection.selected_indices.clone();
        let rep = generate_lyric_scroll(ctx.subs.file_mut(), Some(&sel), &st.lyric_scroll_cfg);
        ctx.subs.commit(
            "generate lyric scroll",
            CommitType::DIAG_ADDREM | CommitType::STYLES | CommitType::SCRIPTINFO,
            None,
        );
        ctx.clamp_selection();
        ctx.sync_subtitles_provider();
        st.lyric_scroll_status = format!(
            "Generated {} line(s) from {} lyric rows (cleared {} previous).",
            rep.generated_lines, rep.lyric_rows, rep.removed_previous
        );
    }
    st.lyric_scroll_open = open;
}

// ============================================================================
// 9. Control Bridge & MCP JSON Copy
// ============================================================================

fn show_control_bridge_dialog(
    egui_ctx: &egui::Context,
    ctx: &AppContext,
    bridge_server: &mut Option<ControlBridgeServer>,
    st: &mut SgmyDialogsState,
) {
    if !st.control_bridge_open {
        return;
    }
    let mut open = st.control_bridge_open;
    egui::Window::new("Control Bridge & MCP Settings")
        .open(&mut open)
        .default_size([540.0, 360.0])
        .show(egui_ctx, |ui| {
            ui.label("Loopback HTTP REST API (127.0.0.1) with Bearer token authentication for aegisub-cli & MCP agents.");
            ui.separator();

            if let Some(ref srv) = bridge_server {
                ui.label(
                    RichText::new(format!("Status: RUNNING at {}", srv.base_url()))
                        .color(Color32::from_rgb(100, 230, 130))
                        .strong(),
                );
                ui.horizontal(|ui| {
                    ui.label(format!("Bearer Token: {}", srv.token()));
                    if ui.small_button("Copy Token").clicked() {
                        ui.ctx().copy_text(srv.token().to_string());
                    }
                });
                let mcp_json = serde_json::json!({
                    "mcpServers": {
                        "aegisub-rust": {
                            "command": "aegisub-cli",
                            "args": ["mcp"],
                            "env": {
                                "AEGISUB_BRIDGE_URL": srv.base_url(),
                                "AEGISUB_BRIDGE_TOKEN": srv.token()
                            }
                        }
                    }
                });
                let mut mcp_str =
                    serde_json::to_string_pretty(&mcp_json).unwrap_or_default();
                ui.label(RichText::new("MCP Configuration JSON:").strong());
                ui.add(
                    egui::TextEdit::multiline(&mut mcp_str)
                        .font(egui::TextStyle::Monospace)
                        .desired_width(f32::INFINITY)
                        .desired_rows(8),
                );
                ui.horizontal(|ui| {
                    if ui.button("Copy MCP JSON").clicked() {
                        ui.ctx().copy_text(mcp_str);
                        st.bridge_status = "Copied MCP JSON to clipboard.".to_string();
                    }
                    if ui.button("Stop Control Bridge").clicked() {
                        if let Some(mut s) = bridge_server.take() {
                            s.stop();
                        }
                        st.bridge_status = "Control Bridge stopped.".to_string();
                    }
                });
            } else {
                ui.label("Status: STOPPED");
                ui.horizontal(|ui| {
                    ui.label("Preferred Port (0 = auto):");
                    ui.add(egui::DragValue::new(&mut st.bridge_port_input).range(0..=65535));
                    if ui.button("Start Control Bridge").clicked() {
                        let state = Arc::new(DefaultBridgeState::new(
                            Arc::new(Mutex::new(SubsController::new(ctx.subs.file().clone()))),
                            Arc::new(Mutex::new(SelectionController::new())),
                            Arc::new(Mutex::new(None)),
                        ));
                        let cfg = ControlBridgeConfig {
                            preferred_port: st.bridge_port_input,
                            info_file_path: None,
                        };
                        match ControlBridgeServer::start(cfg, state) {
                            Ok(srv) => {
                                st.bridge_status =
                                    format!("Started Control Bridge at {}", srv.base_url());
                                *bridge_server = Some(srv);
                            }
                            Err(e) => st.bridge_status = format!("Start failed: {e}"),
                        }
                    }
                });
            }

            if !st.bridge_status.is_empty() {
                ui.separator();
                ui.label(&st.bridge_status);
            }
        });
    st.control_bridge_open = open;
}
