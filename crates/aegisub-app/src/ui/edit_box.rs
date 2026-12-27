//! `SubsEditBox` & `SubsTextEditCtrl` — full subtitle line metadata & ASS syntax-highlighted editor.
//!
//! Features:
//! - Comment checkbox, Style combobox + Edit Style button, Actor & Effect fields, Char/CPS readout
//! - Layer DragValue, Start/End/Duration editors (supporting both Time `H:MM:SS.cc` and Frame modes)
//! - Left / Right / Vertical margin DragValues
//! - Quick format buttons (`B`, `I`, `U`, `S`, `Font`, `1c`, `2c`, `3c`, `4c`, `Next/Commit`)
//! - Time/Frame toggle, `Show Original` checkbox + readonly original editor + Revert / Clear /
//!   Clear Text / Insert Original bar, and AI Grammar Analysis trigger button
//! - `SubsTextEditCtrl`: `egui::TextEdit::multiline` with custom [`LayoutJob`] layouter powered by
//!   `aegisub_core::dialogue_parser::{tokenize_dialogue_body, split_words, syntax_highlight}`
//!   covering all 13+ ASS syntax styles, live tag calltip bar via `aegisub_core::calltip::get_calltip`,
//!   and overflow warning badge via `SubtitleOverflowChecker`.

use crate::ui::tr;
use aegisub_ass::CommitType;
use aegisub_commands::{AppContext, DialogRequest};
use aegisub_core::calltip::get_calltip;
use aegisub_core::dialogue_parser::{
    split_words, syntax_highlight, tokenize_dialogue_body, SyntaxStyle,
};
use aegisub_core::{character_count, IgnoreFlags, Time, TimeMode};
use egui::text::LayoutJob;
use egui::{Color32, FontId, RichText, Stroke, TextFormat, Ui};

use crate::ui::grid::compute_cps;
use crate::ui::icons::IconCache;

/// Persistent UI state for [`show_edit_box`].
#[derive(Debug, Clone)]
pub struct EditBoxState {
    pub by_frame: bool,
    pub show_original: bool,
    pub start_buf: String,
    pub end_buf: String,
    pub dur_buf: String,
    pub synced_line_id: Option<i32>,
    pub synced_start_ms: i32,
    pub synced_end_ms: i32,
    pub synced_by_frame: bool,
    pub last_commit_id: Option<i32>,
    overflow_due: Option<std::time::Instant>,
    pub edit_style_requested: Option<String>,
}

impl Default for EditBoxState {
    fn default() -> Self {
        Self {
            by_frame: false,
            show_original: false,
            start_buf: "0:00:00.00".to_string(),
            end_buf: "0:00:05.00".to_string(),
            dur_buf: "0:00:05.00".to_string(),
            synced_line_id: None,
            synced_start_ms: -1,
            synced_end_ms: -1,
            synced_by_frame: false,
            last_commit_id: None,
            overflow_due: None,
            edit_style_requested: None,
        }
    }
}

/// Map an ASS [`SyntaxStyle`] to an `egui::TextFormat` for dark or light themes.
pub fn syntax_style_format(style: SyntaxStyle, dark_mode: bool, font_size: f32) -> TextFormat {
    let mono = FontId::monospace(font_size);
    let prop = FontId::proportional(font_size);

    let (font_id, color, underline) = match style {
        SyntaxStyle::Normal => (
            prop,
            if dark_mode {
                Color32::from_rgb(235, 238, 244)
            } else {
                Color32::from_rgb(24, 28, 34)
            },
            Stroke::NONE,
        ),
        SyntaxStyle::Comment => (
            mono,
            if dark_mode {
                Color32::from_rgb(155, 165, 180)
            } else {
                Color32::from_rgb(110, 118, 128)
            },
            Stroke::NONE,
        ),
        SyntaxStyle::DrawingCmd => (
            mono,
            if dark_mode {
                Color32::from_rgb(255, 160, 90)
            } else {
                Color32::from_rgb(190, 90, 0)
            },
            Stroke::NONE,
        ),
        SyntaxStyle::DrawingX => (
            mono,
            if dark_mode {
                Color32::from_rgb(120, 210, 255)
            } else {
                Color32::from_rgb(0, 110, 180)
            },
            Stroke::NONE,
        ),
        SyntaxStyle::DrawingY => (
            mono,
            if dark_mode {
                Color32::from_rgb(140, 235, 165)
            } else {
                Color32::from_rgb(20, 140, 60)
            },
            Stroke::NONE,
        ),
        SyntaxStyle::DrawingEndpointX => (
            mono,
            if dark_mode {
                Color32::from_rgb(170, 230, 255)
            } else {
                Color32::from_rgb(0, 145, 210)
            },
            Stroke::NONE,
        ),
        SyntaxStyle::DrawingEndpointY => (
            mono,
            if dark_mode {
                Color32::from_rgb(185, 250, 200)
            } else {
                Color32::from_rgb(35, 165, 85)
            },
            Stroke::NONE,
        ),
        SyntaxStyle::Override => (
            mono,
            if dark_mode {
                Color32::from_rgb(120, 185, 255)
            } else {
                Color32::from_rgb(20, 80, 180)
            },
            Stroke::NONE,
        ),
        SyntaxStyle::Punctuation => (
            mono,
            if dark_mode {
                Color32::from_rgb(220, 160, 255)
            } else {
                Color32::from_rgb(140, 40, 180)
            },
            Stroke::NONE,
        ),
        SyntaxStyle::Tag => (
            mono,
            if dark_mode {
                Color32::from_rgb(100, 215, 210)
            } else {
                Color32::from_rgb(0, 125, 130)
            },
            Stroke::NONE,
        ),
        SyntaxStyle::Error => (
            mono,
            Color32::from_rgb(255, 85, 85),
            Stroke::new(1.5_f32, Color32::from_rgb(255, 70, 70)),
        ),
        SyntaxStyle::Parameter => (
            mono,
            if dark_mode {
                Color32::from_rgb(245, 205, 115)
            } else {
                Color32::from_rgb(160, 95, 0)
            },
            Stroke::NONE,
        ),
        SyntaxStyle::LineBreak => (
            mono,
            if dark_mode {
                Color32::from_rgb(255, 130, 175)
            } else {
                Color32::from_rgb(185, 25, 95)
            },
            Stroke::NONE,
        ),
        SyntaxStyle::KaraokeTemplate => (
            mono,
            if dark_mode {
                Color32::from_rgb(255, 200, 80)
            } else {
                Color32::from_rgb(175, 110, 0)
            },
            Stroke::NONE,
        ),
        SyntaxStyle::KaraokeVariable => (
            mono,
            if dark_mode {
                Color32::from_rgb(175, 230, 110)
            } else {
                Color32::from_rgb(65, 140, 20)
            },
            Stroke::NONE,
        ),
        SyntaxStyle::Spelling => (
            prop,
            if dark_mode {
                Color32::from_rgb(255, 165, 165)
            } else {
                Color32::from_rgb(190, 20, 20)
            },
            Stroke::new(1.5_f32, Color32::from_rgb(230, 60, 60)),
        ),
    };

    TextFormat {
        font_id,
        color,
        underline,
        ..Default::default()
    }
}

/// Build an ASS syntax-highlighted [`egui::text::LayoutJob`] for `text`.
///
/// Uses `tokenize_dialogue_body`, `split_words`, and `syntax_highlight` from `aegisub-core`.
pub fn build_syntax_layout_job(
    text: &str,
    karaoke_templater: bool,
    dark_mode: bool,
    font_size: f32,
    wrap_width: f32,
) -> LayoutJob {
    let mut job = LayoutJob::default();
    job.wrap.max_width = wrap_width;

    if text.is_empty() {
        return job;
    }

    let mut tokens = tokenize_dialogue_body(text, karaoke_templater);
    split_words(text, &mut tokens);
    let styled = syntax_highlight(text, &tokens, None);

    let mut pos = 0usize;
    for span in styled {
        let end = (pos + span.length).min(text.len());
        if end > pos && text.is_char_boundary(pos) && text.is_char_boundary(end) {
            let slice = &text[pos..end];
            let fmt = syntax_style_format(span.style, dark_mode, font_size);
            job.append(slice, 0.0, fmt);
        }
        pos = end;
    }
    if pos < text.len() && text.is_char_boundary(pos) {
        job.append(
            &text[pos..],
            0.0,
            syntax_style_format(SyntaxStyle::Normal, dark_mode, font_size),
        );
    }

    job
}

/// Convert a character index (from `egui::text::CCursor`) into a UTF-8 byte offset in `s`.
pub fn char_index_to_byte_offset(s: &str, char_idx: usize) -> usize {
    s.char_indices()
        .nth(char_idx)
        .map(|(b, _)| b)
        .unwrap_or(s.len())
}

/// Render the full `SubsEditBox` panel.
///
/// Returns an optional command name to execute (e.g. `"edit/style/bold"`, `"grid/line/next/create"`).
pub fn show_edit_box(
    ui: &mut Ui,
    ctx: &mut AppContext,
    state: &mut EditBoxState,
    icons: &mut IconCache,
    touch_friendly: bool,
) -> Option<String> {
    let mut triggered_cmd: Option<String> = None;
    let dark_mode = ui.visuals().dark_mode;

    ctx.clamp_selection();
    let Some(active_idx) = ctx.selection.active_line_idx else {
        ui.label(tr("No active subtitle line."));
        return None;
    };

    let Some(line_snapshot) = ctx.subs.file().events.get(active_idx).cloned() else {
        return None;
    };

    let style_names: Vec<String> = ctx
        .subs
        .file()
        .styles
        .iter()
        .map(|s| s.name.clone())
        .collect();

    // Sync time/frame text buffers when selection or timing changed externally
    let needs_sync = state.synced_line_id != Some(line_snapshot.id)
        || state.synced_start_ms != line_snapshot.start.ms()
        || state.synced_end_ms != line_snapshot.end.ms()
        || state.synced_by_frame != state.by_frame;

    if needs_sync {
        if state.by_frame && ctx.video.is_loaded() {
            let sf = ctx
                .video
                .frame_at_time(line_snapshot.start.ms(), TimeMode::Start);
            let ef = ctx
                .video
                .frame_at_time(line_snapshot.end.ms(), TimeMode::End);
            state.start_buf = sf.to_string();
            state.end_buf = ef.to_string();
            state.dur_buf = (ef - sf + 1).max(0).to_string();
        } else {
            state.start_buf = line_snapshot.start.ass_formatted(false);
            state.end_buf = line_snapshot.end.ass_formatted(false);
            let dur = (line_snapshot.end.ms() - line_snapshot.start.ms()).max(0);
            state.dur_buf = Time::new(dur).ass_formatted(false);
        }
        if state.synced_line_id != Some(line_snapshot.id) {
            state.last_commit_id = None;
        }
        state.synced_line_id = Some(line_snapshot.id);
        state.synced_start_ms = line_snapshot.start.ms();
        state.synced_end_ms = line_snapshot.end.ms();
        state.synced_by_frame = state.by_frame;
    }

    let mut comment = line_snapshot.comment;
    let mut style = line_snapshot.style.clone();
    let mut actor = line_snapshot.actor.clone();
    let mut effect = line_snapshot.effect.clone();
    let mut layer = line_snapshot.layer;
    let mut margin = line_snapshot.margin;
    let mut text = line_snapshot.text.clone();

    let mut meta_changed = false;
    let mut time_changed = false;
    let mut text_changed = false;
    let mut new_start_ms = line_snapshot.start.ms();
    let mut new_end_ms = line_snapshot.end.ms();

    // Row 1: Comment, Style + Edit Style, Actor, Effect, Char/CPS count
    ui.horizontal_wrapped(|ui| {
        if ui.checkbox(&mut comment, tr("Comment")).changed() {
            meta_changed = true;
        }

        ui.label(tr("Style:"));
        egui::ComboBox::from_id_salt("edit_box_style_combo")
            .selected_text(&style)
            .width(120.0)
            .show_ui(ui, |ui| {
                for sname in &style_names {
                    if ui.selectable_value(&mut style, sname.clone(), sname).changed() {
                        meta_changed = true;
                    }
                }
            });

        if ui
            .small_button(tr("Edit"))
            .on_hover_text(tr("Edit current style"))
            .clicked()
        {
            state.edit_style_requested = Some(style.clone());
        }

        if touch_friendly { ui.end_row(); }
        ui.label(tr("Actor:"));
        if ui
            .add(egui::TextEdit::singleline(&mut actor).desired_width(90.0))
            .changed()
        {
            meta_changed = true;
        }

        ui.label(tr("Effect:"));
        if ui
            .add(egui::TextEdit::singleline(&mut effect).desired_width(90.0))
            .changed()
        {
            meta_changed = true;
        }

        let char_cnt = character_count(
            &text,
            IgnoreFlags::BLOCKS | IgnoreFlags::WHITESPACE | IgnoreFlags::PUNCTUATION,
        );
        let cps = compute_cps(&line_snapshot);
        ui.label(
            RichText::new(format!("{char_cnt} ch | {cps:.1} CPS"))
                .monospace()
                .small(),
        );
    });

    // Row 2: Layer, Start, End, Duration, Margins, Time/Frame toggle
    ui.horizontal_wrapped(|ui| {
        if !touch_friendly && ui.available_width()<720.0 {
            ui.spacing_mut().item_spacing.x=2.0;
            ui.spacing_mut().interact_size.x=32.0;
        }
        ui.label(tr("L:"));
        if ui
            .add(egui::DragValue::new(&mut layer).range(0..=999).speed(0.2))
            .changed()
        {
            meta_changed = true;
        }

        ui.label(tr("Start:"));
        let start_resp =
            ui.add(egui::TextEdit::singleline(&mut state.start_buf).font(egui::TextStyle::Monospace).desired_width(92.0));
        if start_resp.lost_focus()
        {
            if state.by_frame && ctx.video.is_loaded() {
                if let Ok(f) = state.start_buf.trim().parse::<i32>() {
                    let ms = ctx.video.time_at_frame(f, TimeMode::Start);
                    if ms != new_start_ms {
                        new_start_ms = ms;
                        if new_end_ms < new_start_ms {
                            new_end_ms = new_start_ms;
                        }
                        time_changed = true;
                    }
                }
            } else {
                let parsed = Time::from_ass_str(&state.start_buf).ms();
                if parsed != new_start_ms {
                    new_start_ms = parsed;
                    if new_end_ms < new_start_ms {
                        new_end_ms = new_start_ms;
                    }
                    time_changed = true;
                }
            }
        }

        ui.label(tr("End:"));
        let end_resp = ui.add(egui::TextEdit::singleline(&mut state.end_buf).font(egui::TextStyle::Monospace).desired_width(92.0));
        if end_resp.lost_focus() {
            if state.by_frame && ctx.video.is_loaded() {
                if let Ok(f) = state.end_buf.trim().parse::<i32>() {
                    let ms = ctx.video.time_at_frame(f, TimeMode::End);
                    if ms != new_end_ms {
                        new_end_ms = ms.max(new_start_ms);
                        time_changed = true;
                    }
                }
            } else {
                let parsed = Time::from_ass_str(&state.end_buf).ms();
                if parsed != new_end_ms {
                    new_end_ms = parsed.max(new_start_ms);
                    time_changed = true;
                }
            }
        }

        if touch_friendly { ui.end_row(); }
        ui.label(tr("Dur:"));
        let dur_resp = ui.add(egui::TextEdit::singleline(&mut state.dur_buf).font(egui::TextStyle::Monospace).desired_width(92.0));
        if dur_resp.lost_focus() {
            if state.by_frame && ctx.video.is_loaded() {
                if let Ok(df) = state.dur_buf.trim().parse::<i32>() {
                    let sf = ctx.video.frame_at_time(new_start_ms, TimeMode::Start);
                    let ef = sf + df.max(1) - 1;
                    let ms = ctx.video.time_at_frame(ef, TimeMode::End);
                    if ms != new_end_ms {
                        new_end_ms = ms.max(new_start_ms);
                        time_changed = true;
                    }
                }
            } else {
                let dur_ms = Time::from_ass_str(&state.dur_buf).ms();
                let target_end = new_start_ms.saturating_add(dur_ms.max(0));
                if target_end != new_end_ms {
                    new_end_ms = target_end;
                    time_changed = true;
                }
            }
        }

        if touch_friendly { ui.end_row(); }
        ui.label(tr("M(L/R/V):"));
        for m in &mut margin {
            if ui
                .add(egui::DragValue::new(m).range(-9999..=99999).speed(1.0))
                .changed()
            {
                meta_changed = true;
            }
        }

        let by_frame_enabled = ctx.video.is_loaded();
        ui.add_enabled(
            by_frame_enabled,
            egui::Checkbox::new(&mut state.by_frame, tr("Frames")),
        );
    });

    // Row 3: Quick format buttons + Show Original + AI Grammar Analysis
    ui.horizontal_wrapped(|ui| {
        let btn_h = if touch_friendly { 44.0_f32 } else { 22.0_f32 };
        let btn_sz = egui::vec2(if touch_friendly {44.0} else {22.0}, btn_h);
        let quick_buttons: &[(&str, &str, &str)] = &[
            ("edit/style/bold", "B", "Bold (\\b)"),
            ("edit/style/italic", "I", "Italic (\\i)"),
            ("edit/style/underline", "U", "Underline (\\u)"),
            ("edit/style/strikeout", "S", "Strikeout (\\s)"),
            ("edit/font", "Font", "Select font (\\fn)"),
            ("edit/color/primary", "1c", "Primary Color (\\1c)"),
            ("edit/color/secondary", "2c", "Secondary Color (\\2c)"),
            ("edit/color/outline", "3c", "Outline Color (\\3c)"),
            ("edit/color/shadow", "4c", "Shadow Color (\\4c)"),
        ];
        for &(cmd, fallback, tip) in quick_buttons {
            if icons
                .icon_button(ui, cmd, fallback, tip, true, false, btn_sz)
                .clicked()
            {
                triggered_cmd = Some(cmd.to_string());
            }
        }
        if ui
            .button(tr("Next line"))
            .on_hover_text(tr("Commit and go to next line"))
            .clicked()
        {
            triggered_cmd = Some("grid/line/next/create".to_string());
        }

        ui.separator();
        ui.checkbox(&mut state.show_original, tr("Show Original"));

        if ui
            .button(tr("AI Analyze"))
            .on_hover_text(tr("Run AI Grammar & Translation Analysis on active line"))
            .clicked()
        {
            ctx.push_dialog(DialogRequest::AiAnalysis);
        }
    });

    // Optional Secondary Original Text Box + Revert/Clear/Insert Original bar
    if state.show_original {
        ui.horizontal(|ui| {
            ui.label(RichText::new(tr("Original:")).small().strong());
            if ui.small_button(tr("Revert")).clicked() {
                triggered_cmd = Some("edit/revert".to_string());
            }
            if ui.small_button(tr("Clear")).clicked() {
                triggered_cmd = Some("edit/clear".to_string());
            }
            if ui.small_button(tr("Clear Text")).clicked() {
                triggered_cmd = Some("edit/clear/text".to_string());
            }
            if ui.small_button(tr("Insert Original")).clicked() {
                triggered_cmd = Some("edit/insert_original".to_string());
            }
        });
        let mut orig_readonly = ctx.original_text.clone();
        ui.add_enabled(
            false,
            egui::TextEdit::multiline(&mut orig_readonly)
                .desired_width(f32::INFINITY)
                .desired_rows(2),
        );
    }

    // Syntax-highlighted SubsTextEditCtrl
    let karaoke_templater = effect.to_ascii_lowercase().starts_with("template")
        || effect.to_ascii_lowercase().starts_with("code");
    let points = ctx.options.get_int("Subtitle/Edit Box/Font Size").unwrap_or(10).clamp(6,72);
    let font_size = (points as f32 * 96.0 / 72.0).max(if touch_friendly {17.0} else {14.0});
    let highlight = ctx.options.get_bool("Subtitle/Highlight/Syntax").unwrap_or(true);

    let mut layouter = |ui: &Ui, string: &str, wrap_width: f32| {
        let job = if highlight {
            build_syntax_layout_job(string, karaoke_templater, dark_mode, font_size, wrap_width)
        } else {
            LayoutJob::simple(string.to_owned(), FontId::monospace(font_size), ui.visuals().text_color(),wrap_width)
        };
        ui.fonts(|f| f.layout_job(job))
    };

    let output = egui::TextEdit::multiline(&mut text)
        .id(egui::Id::new("subs_text_edit_ctrl"))
        .desired_width(f32::INFINITY)
        .desired_rows(if touch_friendly { 6 } else { 3 })
        .min_size(egui::vec2(60.0, (ui.available_height()-28.0).clamp(58.0, if touch_friendly { 185.0 } else { 310.0 })))
        .layouter(&mut layouter)
        .show(ui);

    #[cfg(all(feature = "android-smoke", target_os = "android"))]
    crate::android::smoke::editor(&output.response);

    if output.response.changed() {
        text_changed = true;
    }

    // Track cursor & selection byte offsets for style toggle commands & calltips
    if let Some(cr) = output.cursor_range {
        let char_range = cr.as_sorted_char_range();
        let start_b = char_index_to_byte_offset(&text, char_range.start);
        let end_b = char_index_to_byte_offset(&text, char_range.end);
        let primary_b = char_index_to_byte_offset(&text, cr.primary.ccursor.index);
        ctx.edit_cursor_pos = primary_b;
        ctx.edit_sel_start = start_b;
        ctx.edit_sel_end = end_b;
    }

    // Live ASS Tag Calltip & Overflow Warning bar
    let tokens = tokenize_dialogue_body(&text, karaoke_templater);
    let calltip = if ctx.options.get_bool("App/Call Tips").unwrap_or(false) { get_calltip(&tokens, &text, ctx.edit_cursor_pos) } else { None };
    let resolution = ctx.video.async_provider()
        .map(|video| (video.provider().width(), video.provider().height()))
        .unwrap_or_default();
    let now = std::time::Instant::now();
    if text_changed || meta_changed || time_changed {
        state.overflow_due = Some(now + std::time::Duration::from_millis(150));
    }
    let overflow = if let Some(due) = state.overflow_due.filter(|due| *due > now) {
        ui.ctx().request_repaint_after(due - now);
        ctx.overflow_checker.check_text(
            ctx.subs.file(), &line_snapshot, &text, resolution.0, resolution.1, &ctx.subs_provider,
        )
    } else {
        state.overflow_due = None;
        let mut budget = usize::from(!ctx.video.is_playing());
        ctx.overflow_checker.check_visible_line(
            ctx.subs.file(), &line_snapshot, resolution, &ctx.subs_provider, &mut budget,
        )
    };

    if calltip.is_some() || overflow.overflows {
        ui.horizontal_wrapped(|ui| {
            if let Some(ct) = calltip {
                let mut ct_job = LayoutJob::default();
                let base_fmt = TextFormat {
                    font_id: FontId::monospace(12.0),
                    color: if dark_mode {
                        Color32::from_rgb(190, 210, 235)
                    } else {
                        Color32::from_rgb(35, 50, 75)
                    },
                    ..Default::default()
                };
                let hi_fmt = TextFormat {
                    font_id: FontId::monospace(12.0),
                    color: Color32::from_rgb(255, 215, 80),
                    background: Color32::from_rgba_unmultiplied(80, 120, 210, 140),
                    ..Default::default()
                };
                let hs = ct.highlight_start.min(ct.text.len());
                let he = ct.highlight_end.min(ct.text.len()).max(hs);
                ct_job.append(&ct.text[..hs], 0.0, base_fmt.clone());
                ct_job.append(&ct.text[hs..he], 0.0, hi_fmt);
                ct_job.append(&ct.text[he..], 0.0, base_fmt);
                ui.label(RichText::new(tr("Tag:")).small().strong());
                ui.label(ct_job);
            }
            if overflow.overflows {
                ui.label(
                    RichText::new(tr("⚠ Subtitle Overflow"))
                        .color(Color32::from_rgb(255, 95, 95))
                        .strong()
                        .small(),
                );
            }
        });
    }

    // Commit edits into AppContext
    if meta_changed || time_changed || text_changed {
        let mut ctype = CommitType::empty();
        if let Some(ev) = ctx.subs.file_mut().events.get_mut(active_idx) {
            if meta_changed {
                ev.comment = comment;
                ev.style = style;
                ev.actor = actor;
                ev.effect = effect;
                ev.layer = layer;
                ev.margin = margin;
                ctype |= CommitType::DIAG_META;
            }
            if time_changed {
                ev.start = Time::new(new_start_ms);
                ev.end = Time::new(new_end_ms);
                ctype |= CommitType::DIAG_TIME;
            }
            if text_changed {
                ev.text = text;
                ctype |= CommitType::DIAG_TEXT;
            }
        }
        let desc = if text_changed {
            "editing"
        } else if time_changed {
            "timing"
        } else {
            "line metadata"
        };
        let amend = if text_changed && !meta_changed && !time_changed {
            state.last_commit_id
        } else {
            None
        };
        let cid = ctx.subs.commit(desc, ctype, amend);
        if text_changed {
            state.last_commit_id = Some(cid);
        }
        ctx.sync_subtitles_provider();
        if time_changed {
            ctx.sync_audio_timing_from_selection();
        }
    }

    triggered_cmd
}
