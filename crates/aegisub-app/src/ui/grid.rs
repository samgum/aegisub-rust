//! Virtualized 12-column `BaseGrid` subtitle list widget.
//!
//! Displays `#`, `L`, `Start`, `End`, `CPS`, `Style`, `Actor`, `Effect`, `Left`, `Right`,
//! `Vert`, and `Text` with ASS override tag visibility modes (`Show` / `Simplify` / `Hide`),
//! CPS heat coloring, active/selected/comment/in-frame/collision/overflow/collab row tints,
//! header column-visibility toggle popup, multi-select (`Click`, `Ctrl+Click`, `Shift+Click`),
//! and right-click `grid_context` menu driven by [`MenuConfig`].

use crate::ui::tr;
use std::collections::BTreeSet;

use aegisub_ass::AssDialogue;
use aegisub_commands::{AppContext, CommandRegistry, MenuConfig, TagHideMode};
use aegisub_core::{character_count, IgnoreFlags, TimeMode};
use egui::{Align, Color32, FontId, Layout, Rect, RichText, Sense, Stroke, Ui, Vec2};

/// Visibility toggles for the 12 columns of [`BaseGrid`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GridColumnVisibility {
    pub line_num: bool,
    pub layer: bool,
    pub start: bool,
    pub end: bool,
    pub cps: bool,
    pub style: bool,
    pub actor: bool,
    pub effect: bool,
    pub margin_l: bool,
    pub margin_r: bool,
    pub margin_v: bool,
    pub text: bool,
}

impl Default for GridColumnVisibility {
    fn default() -> Self {
        Self {
            line_num: true,
            layer: true,
            start: true,
            end: true,
            cps: true,
            style: true,
            actor: true,
            effect: true,
            margin_l: true,
            margin_r: true,
            margin_v: true,
            text: true,
        }
    }
}

/// Format dialogue text for display in the grid according to [`TagHideMode`].
pub fn format_grid_text(text: &str, mode: TagHideMode, placeholder: &str) -> String {
    match mode {
        TagHideMode::Show => text.to_string(),
        TagHideMode::Simplify | TagHideMode::Hide => {
            let mut out = String::with_capacity(text.len());
            let mut in_tag = false;
            for ch in text.chars() {
                if ch == '{' && !in_tag {
                    in_tag = true;
                    if mode == TagHideMode::Simplify {
                        out.push_str(placeholder);
                    }
                } else if ch == '}' && in_tag {
                    in_tag = false;
                } else if !in_tag {
                    out.push(ch);
                }
            }
            out
        }
    }
}

/// Compute characters-per-second (CPS) for a dialogue line using upstream `character_count`
/// (ignoring ASS override blocks, whitespace, and punctuation).
pub fn compute_cps(line: &AssDialogue) -> f64 {
    let dur_ms = line.end.ms() - line.start.ms();
    if dur_ms <= 0 {
        return 0.0;
    }
    let flags = IgnoreFlags::BLOCKS | IgnoreFlags::WHITESPACE | IgnoreFlags::PUNCTUATION;
    let chars = character_count(&line.text, flags) as f64;
    chars / (dur_ms as f64 / 1000.0)
}

/// Heat-color a CPS value against configured warn and error thresholds.
pub fn cps_heat_color(cps: f64, warn_threshold: f64, error_threshold: f64) -> Option<Color32> {
    if cps <= 0.0 || cps < warn_threshold {
        return None;
    }
    let err = error_threshold.max(warn_threshold + 1.0);
    let t = ((cps - warn_threshold) / (err - warn_threshold)).clamp(0.0, 1.0) as f32;
    let r = (220.0 + 35.0 * t) as u8;
    let g = (195.0 - 155.0 * t) as u8;
    let b = (60.0 - 40.0 * t) as u8;
    Some(Color32::from_rgba_unmultiplied(r, g, b, 130))
}

/// Determine the background tint for a grid row.
pub fn row_background_color(
    is_selected: bool,
    is_active: bool,
    is_comment: bool,
    in_frame: bool,
    collides_with_active: bool,
    is_overflow: bool,
    is_locked: bool,
    dark_mode: bool,
) -> Color32 {
    if is_selected {
        if dark_mode {
            if is_active {
                Color32::from_rgb(44, 78, 120)
            } else {
                Color32::from_rgb(36, 62, 96)
            }
        } else if is_active {
            Color32::from_rgb(204, 255, 240)
        } else {
            Color32::from_rgb(212, 232, 250)
        }
    } else if is_overflow {
        if dark_mode {
            Color32::from_rgb(92, 34, 34)
        } else {
            Color32::from_rgb(255, 210, 210)
        }
    } else if is_comment {
        if dark_mode {
            Color32::from_rgb(56, 52, 74)
        } else {
            Color32::from_rgb(218, 214, 240)
        }
    } else if in_frame {
        if dark_mode {
            Color32::from_rgb(34, 62, 52)
        } else {
            Color32::from_rgb(255, 253, 233)
        }
    } else if collides_with_active {
        if dark_mode {
            Color32::from_rgb(76, 56, 36)
        } else {
            Color32::from_rgb(255, 236, 206)
        }
    } else if is_locked {
        if dark_mode {
            Color32::from_rgb(64, 44, 64)
        } else {
            Color32::from_rgb(240, 220, 242)
        }
    } else if dark_mode {
        Color32::from_rgb(28, 30, 34)
    } else {
        Color32::from_rgb(255, 255, 255)
    }
}

/// Interactive state persisted across frames for [`show_subtitle_grid`].
#[derive(Debug, Clone)]
pub struct GridState {
    pub columns: GridColumnVisibility,
    pub show_by_frame: bool,
    pub anchor_row: Option<usize>,
    pub scroll_to_active: bool,
    last_active: Option<usize>,
    last_scroll: f32,
}

impl Default for GridState {
    fn default() -> Self {
        Self {
            columns: GridColumnVisibility::default(),
            show_by_frame: false,
            anchor_row: Some(0),
            scroll_to_active: false,
            last_active: None,
            last_scroll: 0.0,
        }
    }
}

/// Render the virtualized 12-column subtitle grid.
///
/// Returns an optional command name triggered from the right-click context menu.
pub fn show_subtitle_grid(
    ui: &mut Ui,
    ctx: &mut AppContext,
    registry: &CommandRegistry,
    menus: &MenuConfig,
    state: &mut GridState,
    touch_friendly: bool,
) -> Option<String> {
    let mut triggered_cmd: Option<String> = None;
    let dark_mode = ui.visuals().dark_mode;

    let color = |key: &str, fallback: Color32| {
        ctx.options
            .get_color(key)
            .map(super::color_to_egui_opaque)
            .unwrap_or(fallback)
    };
    let standard = color("Colour/Subtitle Grid/Standard", Color32::BLACK);
    let collision = color("Colour/Subtitle Grid/Collision", Color32::RED);
    let selected = color(
        "Colour/Subtitle Grid/Background/Selection",
        Color32::from_rgb(206, 255, 231),
    );
    let selected_comment = color("Colour/Subtitle Grid/Background/Selected Comment", selected);
    let note = color(
        "Colour/Subtitle Grid/Background/Comment",
        Color32::from_rgb(216, 222, 245),
    );
    let stroke = color(
        "Colour/Subtitle Grid/Active Border",
        Color32::from_rgb(255, 91, 239),
    );
    let header_fill = color(
        "Colour/Subtitle Grid/Header",
        Color32::from_rgb(165, 207, 231),
    );
    let inframe_fill = color(
        "Colour/Subtitle Grid/Background/Inframe",
        Color32::from_rgb(255, 253, 234),
    );
    let overflow_fill = color(
        "Colour/Subtitle Grid/Background/Overflow",
        Color32::from_rgb(255, 246, 143),
    );
    let warn_cps = ctx
        .options
        .get_int("Subtitle/Grid/CPS Warn Threshold")
        .unwrap_or(15) as f64;
    let err_cps = ctx
        .options
        .get_int("Subtitle/Grid/CPS Error Threshold")
        .unwrap_or(20) as f64;
    let hide_char = ctx
        .options
        .get_string("Subtitle/Grid/Hide Overrides Char")
        .unwrap_or("☀")
        .to_string();

    let total_rows = ctx.subs.file().events.len();
    let row_height = if touch_friendly { 62.0 } else { 21.0 };
    let header_height = if touch_friendly { 28.0 } else { 22.0 };

    // The rasterizer works at storage resolution, before the DAR/zoom transforms.
    let mut overflow_budget =
        usize::from(!ctx.video.is_playing() && !ui.ctx().wants_keyboard_input());
    let initial_budget = overflow_budget;
    let video_resolution = ctx
        .video
        .async_provider()
        .map(|video| (video.provider().width(), video.provider().height()))
        .unwrap_or_default();
    let video_time_ms = if ctx.video.is_loaded() {
        Some(
            ctx.video
                .time_at_frame(ctx.video.frame_n(), TimeMode::Exact),
        )
    } else {
        None
    };

    let active_idx = ctx.selection.active_line_idx;
    let active_bounds = active_idx
        .and_then(|i| ctx.subs.file().events.get(i))
        .map(|l| (l.start.ms(), l.end.ms()));

    // Column widths
    let w_num = 40.0;
    let w_layer = 28.0;
    let w_time = 90.0;
    let w_cps = 42.0;
    let w_style = 86.0;
    let w_actor = 76.0;
    let w_effect = 72.0;
    let w_margin = 36.0;

    // Header bar with column toggle popup
    if touch_friendly {
        ui.horizontal(|ui| {
            ui.strong(tr("Text"));
            ui.label(format!(
                "{} / {total_rows}",
                active_idx.map_or(0, |i| i + 1)
            ));
            ui.checkbox(&mut state.show_by_frame, tr("Frames"));
        });
    } else {
        let header = ui.painter().add(egui::Shape::Noop);
        let header_resp = ui.horizontal(|ui| {
            ui.set_min_height(header_height);
            ui.spacing_mut().item_spacing.x = 4.0;
            let hdr_color = if dark_mode {
                Color32::from_rgb(190, 198, 212)
            } else {
                Color32::from_rgb(50, 56, 68)
            };
            let hdr = |ui: &mut Ui, label: &str, width: f32| {
                ui.add_sized(
                    Vec2::new(width, header_height),
                    egui::Label::new(RichText::new(tr(label)).strong().small().color(hdr_color))
                        .truncate(),
                );
            };

            if state.columns.line_num {
                hdr(ui, "#", w_num);
            }
            if state.columns.layer {
                hdr(ui, "L", w_layer);
            }
            if state.columns.start {
                hdr(ui, "Start", w_time);
            }
            if state.columns.end {
                hdr(ui, "End", w_time);
            }
            if state.columns.cps {
                hdr(ui, "CPS", w_cps);
            }
            if state.columns.style {
                hdr(ui, "Style", w_style);
            }
            if state.columns.actor {
                hdr(ui, "Actor", w_actor);
            }
            if state.columns.effect {
                hdr(ui, "Effect", w_effect);
            }
            if state.columns.margin_l {
                hdr(ui, "Left", w_margin);
            }
            if state.columns.margin_r {
                hdr(ui, "Right", w_margin);
            }
            if state.columns.margin_v {
                hdr(ui, "Vert", w_margin);
            }
            if state.columns.text {
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.label(RichText::new(tr("Text")).strong().small().color(hdr_color));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.menu_button(tr("Cols"), |ui| {
                            ui.checkbox(&mut state.columns.line_num, tr("# (Line)"));
                            ui.checkbox(&mut state.columns.layer, tr("L (Layer)"));
                            ui.checkbox(&mut state.columns.start, tr("Start"));
                            ui.checkbox(&mut state.columns.end, tr("End"));
                            ui.checkbox(&mut state.columns.cps, tr("CPS"));
                            ui.checkbox(&mut state.columns.style, tr("Style"));
                            ui.checkbox(&mut state.columns.actor, tr("Actor"));
                            ui.checkbox(&mut state.columns.effect, tr("Effect"));
                            ui.checkbox(&mut state.columns.margin_l, tr("Left Margin"));
                            ui.checkbox(&mut state.columns.margin_r, tr("Right Margin"));
                            ui.checkbox(&mut state.columns.margin_v, tr("Vert Margin"));
                            ui.separator();
                            ui.checkbox(&mut state.show_by_frame, tr("Show Times as Frames"));
                        });
                    });
                });
            }
        });

        if !dark_mode {
            ui.painter().set(
                header,
                egui::Shape::rect_filled(header_resp.response.rect, 0.0, header_fill),
            );
        }
        header_resp.response.context_menu(|ui| {
            ui.label(RichText::new(tr("Visible Columns")).strong());
            ui.checkbox(&mut state.columns.line_num, "#");
            ui.checkbox(&mut state.columns.layer, tr("Layer"));
            ui.checkbox(&mut state.columns.start, tr("Start"));
            ui.checkbox(&mut state.columns.end, tr("End"));
            ui.checkbox(&mut state.columns.cps, tr("CPS"));
            ui.checkbox(&mut state.columns.style, tr("Style"));
            ui.checkbox(&mut state.columns.actor, tr("Actor"));
            ui.checkbox(&mut state.columns.effect, tr("Effect"));
            ui.checkbox(&mut state.columns.margin_l, tr("Left"));
            ui.checkbox(&mut state.columns.margin_r, tr("Right"));
            ui.checkbox(&mut state.columns.margin_v, tr("Vert"));
        });
    }
    ui.spacing_mut().item_spacing.y = if touch_friendly { 3.0 } else { 0.0 };

    let mut clicked_row: Option<(usize, bool, bool)> = None;
    let available_width = (ui.available_width() - 12.0).max(100.0);

    let mut scroll = egui::ScrollArea::vertical()
        .id_salt("subtitle_base_grid_scroll")
        .auto_shrink([false, false]);
    if state.last_active != active_idx || state.scroll_to_active {
        if let Some(active) = active_idx {
            let pitch = row_height + ui.spacing().item_spacing.y;
            let top = active as f32 * pitch;
            let height = ui.available_height();
            if top < state.last_scroll
                || top + pitch > state.last_scroll + height
                || state.scroll_to_active
            {
                scroll = scroll.vertical_scroll_offset((top - height * 0.45).max(0.0));
            }
        }
        state.last_active = active_idx;
        state.scroll_to_active = false;
    }
    let viewport = scroll.show_rows(ui, row_height, total_rows, |ui, row_range| {
        let mut fixed_width = 8.0;
        if state.columns.line_num {
            fixed_width += w_num + 4.0;
        }
        if state.columns.layer {
            fixed_width += w_layer + 4.0;
        }
        if state.columns.start {
            fixed_width += w_time + 4.0;
        }
        if state.columns.end {
            fixed_width += w_time + 4.0;
        }
        if state.columns.cps {
            fixed_width += w_cps + 4.0;
        }
        if state.columns.style {
            fixed_width += w_style + 4.0;
        }
        if state.columns.actor {
            fixed_width += w_actor + 4.0;
        }
        if state.columns.effect {
            fixed_width += w_effect + 4.0;
        }
        if state.columns.margin_l {
            fixed_width += w_margin + 4.0;
        }
        if state.columns.margin_r {
            fixed_width += w_margin + 4.0;
        }
        if state.columns.margin_v {
            fixed_width += w_margin + 4.0;
        }
        let text_col_w = (available_width - fixed_width).max(160.0);

        for row_idx in row_range {
            let Some(line) = ctx.subs.file().events.get(row_idx) else {
                continue;
            };

            let is_selected = ctx.selection.is_selected(row_idx);
            let is_active = active_idx == Some(row_idx);
            let in_frame = video_time_ms
                .is_some_and(|t| !line.comment && line.start.ms() <= t && t < line.end.ms());
            let collides = !is_active
                && active_bounds.is_some_and(|(as_ms, ae_ms)| {
                    !line.comment && line.start.ms() < ae_ms && as_ms < line.end.ms()
                });
            let is_locked = ctx.collab_locked_lines.contains(&row_idx);

            let is_overflow = ctx
                .overflow_checker
                .check_visible_line(
                    ctx.subs.file(),
                    line,
                    video_resolution,
                    &ctx.subs_provider,
                    &mut overflow_budget,
                )
                .overflows;

            let bg = if !dark_mode && is_selected {
                if line.comment {
                    selected_comment
                } else {
                    selected
                }
            } else if !dark_mode && is_overflow {
                overflow_fill
            } else if !dark_mode && line.comment {
                note
            } else if !dark_mode && in_frame {
                inframe_fill
            } else {
                row_background_color(
                    is_selected,
                    is_active,
                    line.comment,
                    in_frame,
                    collides,
                    is_overflow,
                    is_locked,
                    dark_mode,
                )
            };

            let (rect, response) =
                ui.allocate_exact_size(Vec2::new(available_width, row_height), Sense::click());

            let painter = ui.painter();
            painter.rect_filled(rect, 0.0, bg);

            // Row separator line
            let sep_color = if dark_mode {
                Color32::from_gray(46)
            } else {
                Color32::from_gray(189)
            };
            painter.line_segment(
                [rect.left_bottom(), rect.right_bottom()],
                Stroke::new(0.5_f32, sep_color),
            );

            // Active line border
            if is_active {
                painter.rect_stroke(
                    rect.shrink(0.5_f32),
                    0.0_f32,
                    Stroke::new(
                        1.0_f32,
                        if dark_mode {
                            Color32::LIGHT_BLUE
                        } else {
                            stroke
                        },
                    ),
                );
            }

            let text_color = if collides && !dark_mode {
                collision
            } else if line.comment {
                if dark_mode {
                    Color32::from_rgb(175, 165, 210)
                } else {
                    Color32::from_rgb(90, 75, 120)
                }
            } else if dark_mode {
                Color32::from_rgb(232, 236, 244)
            } else {
                standard
            };

            let font = FontId::monospace(if touch_friendly { 14.5 } else { 13.5 });
            let prop_font = FontId::proportional(if touch_friendly { 16.0 } else { 15.0 });
            let mut x = rect.left() + 4.0;
            let cy = rect.center().y;

            let draw_cell = |painter: &egui::Painter,
                             x: &mut f32,
                             w: f32,
                             val: &str,
                             font: FontId,
                             color: Color32,
                             cell_bg: Option<Color32>| {
                let cell_rect =
                    Rect::from_min_size(egui::pos2(*x, rect.top()), Vec2::new(w, row_height));
                if let Some(cbg) = cell_bg {
                    painter.rect_filled(cell_rect.shrink(1.0), 2.0, cbg);
                }
                if !touch_friendly && *x > rect.left() + 4.0 {
                    let left = *x - 2.0;
                    painter.vline(left, rect.y_range(), Stroke::new(1.0_f32, sep_color));
                }
                let clipped = painter.with_clip_rect(cell_rect);
                clipped.text(
                    egui::pos2(*x + 2.0, cy),
                    egui::Align2::LEFT_CENTER,
                    val,
                    font,
                    color,
                );
                *x += w + 4.0;
            };

            if touch_friendly {
                let times = if state.show_by_frame && ctx.video.is_loaded() {
                    format!(
                        "{} – {}",
                        ctx.video.frame_at_time(line.start.ms(), TimeMode::Start),
                        ctx.video.frame_at_time(line.end.ms(), TimeMode::End)
                    )
                } else {
                    format!(
                        "{} – {}",
                        line.start.ass_formatted(false),
                        line.end.ass_formatted(false)
                    )
                };
                let p = painter.with_clip_rect(rect.shrink(3.0));
                let top = rect.left_top() + egui::vec2(7.0, 7.0);
                p.text(
                    top,
                    egui::Align2::LEFT_TOP,
                    format!("{}   {times}   {}", row_idx + 1, line.style),
                    font,
                    text_color,
                );
                p.text(
                    top + egui::vec2(0.0, 23.0),
                    egui::Align2::LEFT_TOP,
                    format_grid_text(&line.text, TagHideMode::Hide, &hide_char)
                        .replace("\\N", "  "),
                    prop_font,
                    text_color,
                );
            } else {
                if state.columns.line_num {
                    let prefix = if is_locked { "🔒" } else { "" };
                    let num_str = format!("{prefix}{}", row_idx + 1);
                    draw_cell(
                        painter,
                        &mut x,
                        w_num,
                        &num_str,
                        font.clone(),
                        text_color,
                        None,
                    );
                }
                if state.columns.layer {
                    let s = line.layer.to_string();
                    draw_cell(painter, &mut x, w_layer, &s, font.clone(), text_color, None);
                }
                if state.columns.start {
                    let s = if state.show_by_frame && ctx.video.is_loaded() {
                        ctx.video
                            .frame_at_time(line.start.ms(), TimeMode::Start)
                            .to_string()
                    } else {
                        line.start.ass_formatted(false)
                    };
                    draw_cell(painter, &mut x, w_time, &s, font.clone(), text_color, None);
                }
                if state.columns.end {
                    let s = if state.show_by_frame && ctx.video.is_loaded() {
                        ctx.video
                            .frame_at_time(line.end.ms(), TimeMode::End)
                            .to_string()
                    } else {
                        line.end.ass_formatted(false)
                    };
                    draw_cell(painter, &mut x, w_time, &s, font.clone(), text_color, None);
                }
                if state.columns.cps {
                    let cps = compute_cps(line);
                    let cps_str = if cps > 0.0 {
                        format!("{cps:.0}")
                    } else {
                        String::new()
                    };
                    let heat = cps_heat_color(cps, warn_cps, err_cps);
                    draw_cell(
                        painter,
                        &mut x,
                        w_cps,
                        &cps_str,
                        font.clone(),
                        text_color,
                        heat,
                    );
                }
                if state.columns.style {
                    draw_cell(
                        painter,
                        &mut x,
                        w_style,
                        &line.style,
                        prop_font.clone(),
                        text_color,
                        None,
                    );
                }
                if state.columns.actor {
                    draw_cell(
                        painter,
                        &mut x,
                        w_actor,
                        &line.actor,
                        prop_font.clone(),
                        text_color,
                        None,
                    );
                }
                if state.columns.effect {
                    draw_cell(
                        painter,
                        &mut x,
                        w_effect,
                        &line.effect,
                        prop_font.clone(),
                        text_color,
                        None,
                    );
                }
                if state.columns.margin_l {
                    let s = line.margin[0].to_string();
                    draw_cell(
                        painter,
                        &mut x,
                        w_margin,
                        &s,
                        font.clone(),
                        text_color,
                        None,
                    );
                }
                if state.columns.margin_r {
                    let s = line.margin[1].to_string();
                    draw_cell(
                        painter,
                        &mut x,
                        w_margin,
                        &s,
                        font.clone(),
                        text_color,
                        None,
                    );
                }
                if state.columns.margin_v {
                    let s = line.margin[2].to_string();
                    draw_cell(
                        painter,
                        &mut x,
                        w_margin,
                        &s,
                        font.clone(),
                        text_color,
                        None,
                    );
                }
                if state.columns.text {
                    let display_text = format_grid_text(&line.text, ctx.tag_hide_mode, &hide_char);
                    draw_cell(
                        painter,
                        &mut x,
                        text_col_w,
                        &display_text,
                        prop_font,
                        text_color,
                        None,
                    );
                }
            }
            if response.hovered() {
                ui.ctx()
                    .data_mut(|d| d.insert_temp(egui::Id::new("active-hotkeys"), "Subtitle Grid"));
            }
            if touch_friendly && response.double_clicked() {
                ui.ctx()
                    .data_mut(|d| d.insert_temp(egui::Id::new("open-selected-editor"), true));
            }
            if response.clicked() {
                let mods = ui.ctx().input(|i| i.modifiers);
                clicked_row = Some((row_idx, mods.ctrl || mods.command, mods.shift));
            }

            // Right-click context menu driven by `grid_context`
            response.context_menu(|ui| {
                if !ctx.selection.is_selected(row_idx) {
                    let mut sel = BTreeSet::new();
                    sel.insert(row_idx);
                    ctx.selection.set_selection(sel, Some(row_idx));
                    ctx.refresh_original_text();
                    ctx.sync_audio_timing_from_selection();
                }
                if menus.get("grid_context").is_some() {
                    crate::app::render_menu_by_name(
                        ui,
                        "grid_context",
                        menus,
                        ctx,
                        registry,
                        &mut triggered_cmd,
                    );
                }
            });
        }
    });

    state.last_scroll = viewport.state.offset.y;

    // Only one new exact rasterization per idle frame. The checker caches
    // completed rows, so stop requesting repaints as soon as all are known.
    if overflow_budget < initial_budget {
        ui.ctx().request_repaint();
    }

    // Apply selection changes cleanly after the borrow of `events` ends
    if let Some((row_idx, ctrl, shift)) = clicked_row {
        if shift {
            let anchor = state.anchor_row.unwrap_or(row_idx);
            let lo = anchor.min(row_idx);
            let hi = anchor.max(row_idx);
            let mut sel = if ctrl {
                ctx.selection.selected_indices.clone()
            } else {
                BTreeSet::new()
            };
            for i in lo..=hi {
                sel.insert(i);
            }
            ctx.selection.set_selection(sel, Some(row_idx));
        } else if ctrl {
            let mut sel = ctx.selection.selected_indices.clone();
            if sel.contains(&row_idx) && sel.len() > 1 {
                sel.remove(&row_idx);
            } else {
                sel.insert(row_idx);
            }
            ctx.selection.set_selection(sel, Some(row_idx));
            state.anchor_row = Some(row_idx);
        } else {
            let mut sel = BTreeSet::new();
            sel.insert(row_idx);
            ctx.selection.set_selection(sel, Some(row_idx));
            state.anchor_row = Some(row_idx);
        }
        ctx.refresh_original_text();
        ctx.sync_audio_timing_from_selection();
        if ctx.video.is_loaded() && ctx.video_autoscroll {
            if let Some(line) = ctx.active_line() {
                let start_ms = line.start.ms();
                ctx.video.jump_to_time(start_ms, TimeMode::Start);
                ctx.sync_video_position();
            }
        }
    }

    triggered_cmd
}
