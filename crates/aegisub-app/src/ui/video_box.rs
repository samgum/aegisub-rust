//! `VideoBox` — live composited video + pure-Rust ASS subtitle preview, all 7 interactive
//! visual typesetting tools (plus 8 Vector Clip subtools), keyframe-annotated `VideoSlider`,
//! overscan mask guide, playback controls, zoom selector, and `video_context` menu.

use crate::ui::tr;
use aegisub_ass::{
    parse_tags, update_text, AssDialogue, AssDialogueBlock, AssDialogueBlockOverride,
    AssOverrideTag, CommitType,
};
use aegisub_commands::{AppContext, CommandRegistry, MenuConfig};
use aegisub_core::{Time, TimeMode};
use aegisub_render::SubtitlesProvider;
use aegisub_video::{
    OverlayColor, Vector2D, VectorClipSubtool, VideoFrame, VisualInputEvent, VisualLineState,
    VisualModifiers, VisualOverlayDraw, VisualTagEdit, VisualToolKind,
};
use egui::{
    Color32, ColorImage, FontId, Pos2, Rect, RichText, Sense, Shape, Stroke, TextureHandle,
    TextureOptions, Ui, Vec2,
};

use crate::ui::icons::IconCache;

/// Cached rendering state for [`show_video_box`].
#[derive(Default)]
pub struct VideoBoxState {
    pub texture: Option<TextureHandle>,
    source_id: u64,
    synced_frame: i32,
    pub last_frame_n: i32,
    pub last_commit_id: i32,
    last_used_libass: bool,
    pub last_frame_size: (u32, u32),
    pub last_synced_commit: i32,
    pub last_synced_active: Option<usize>,
    pub was_pointer_down: bool,
    pub last_hover_pos: Option<Pos2>,
    pub pan_mode: bool,
    initial_fit: bool,
}

impl VideoBoxState {
    pub fn new() -> Self {
        Self {
            texture: None,
            source_id: 0,
            synced_frame: -1,
            last_frame_n: -1,
            last_commit_id: -1,
            last_used_libass: false,
            last_frame_size: (0, 0),
            last_synced_commit: -1,
            last_synced_active: None,
            was_pointer_down: false,
            last_hover_pos: None,
            pan_mode: false,
            initial_fit: true,
        }
    }

    pub fn invalidate(&mut self) {
        self.last_frame_n = -1;
        self.last_commit_id = -1;
    }
}

/// Convert [`OverlayColor`] into `egui::Color32`.
#[inline]
fn to_egui_color(c: OverlayColor) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r, c.g, c.b, c.a)
}

/// Build a [`VisualLineState`] snapshot from an [`AssDialogue`] for visual typesetting tools.
pub fn extract_visual_line_state(
    line_id: usize,
    ev: &AssDialogue,
    selected: bool,
    active: bool,
    script_w: f32,
    script_h: f32,
) -> VisualLineState {
    let mut st = VisualLineState {
        line_id,
        start_ms: ev.start.ms(),
        end_ms: ev.end.ms(),
        pos: Vector2D::new(script_w * 0.5, script_h * 0.85),
        selected,
        active,
        ..Default::default()
    };

    let blocks = parse_tags(&ev.text);
    for blk in &blocks {
        if let AssDialogueBlock::Override(ovr) = blk {
            for tag in &ovr.tags {
                match tag.name.as_str() {
                    "\\pos" if tag.params.len() >= 2 => {
                        let x = tag.params[0].get_float(st.pos.x as f64) as f32;
                        let y = tag.params[1].get_float(st.pos.y as f64) as f32;
                        st.pos = Vector2D::new(x, y);
                    }
                    "\\move" if tag.params.len() >= 4 => {
                        let x1 = tag.params[0].get_float(st.pos.x as f64) as f32;
                        let y1 = tag.params[1].get_float(st.pos.y as f64) as f32;
                        let x2 = tag.params[2].get_float(x1 as f64) as f32;
                        let y2 = tag.params[3].get_float(y1 as f64) as f32;
                        st.pos = Vector2D::new(x1, y1);
                        st.move_end = Some(Vector2D::new(x2, y2));
                        if tag.params.len() >= 6 {
                            st.move_t1 = tag.params[4].get_int(0);
                            st.move_t2 = tag.params[5].get_int(0);
                        }
                    }
                    "\\org" if tag.params.len() >= 2 => {
                        let x = tag.params[0].get_float(st.pos.x as f64) as f32;
                        let y = tag.params[1].get_float(st.pos.y as f64) as f32;
                        st.org = Some(Vector2D::new(x, y));
                    }
                    "\\frx" if !tag.params.is_empty() => {
                        st.frx = tag.params[0].get_float(0.0) as f32;
                    }
                    "\\fry" if !tag.params.is_empty() => {
                        st.fry = tag.params[0].get_float(0.0) as f32;
                    }
                    "\\frz" | "\\fr" if !tag.params.is_empty() => {
                        st.frz = tag.params[0].get_float(0.0) as f32;
                    }
                    "\\fscx" if !tag.params.is_empty() => {
                        st.fscx = tag.params[0].get_float(100.0) as f32;
                    }
                    "\\fscy" if !tag.params.is_empty() => {
                        st.fscy = tag.params[0].get_float(100.0) as f32;
                    }
                    "\\fax" if !tag.params.is_empty() => {
                        st.fax = tag.params[0].get_float(0.0) as f32;
                    }
                    "\\fay" if !tag.params.is_empty() => {
                        st.fay = tag.params[0].get_float(0.0) as f32;
                    }
                    "\\clip" | "\\iclip" => {
                        st.clip_inverse = tag.name == "\\iclip";
                        if tag.params.len() >= 4 {
                            let x1 = tag.params[0].get_float(0.0) as f32;
                            let y1 = tag.params[1].get_float(0.0) as f32;
                            let x2 = tag.params[2].get_float(script_w as f64) as f32;
                            let y2 = tag.params[3].get_float(script_h as f64) as f32;
                            st.clip_rect = Some((Vector2D::new(x1, y1), Vector2D::new(x2, y2)));
                        } else if tag.params.len() == 2 {
                            let scale = tag.params[0].get_int(1).max(1);
                            let cmd = tag.params[1].get_str().unwrap_or_default().to_string();
                            st.vector_clip = Some((scale, cmd));
                        } else if tag.params.len() == 1 {
                            let cmd = tag.params[0].get_str().unwrap_or_default().to_string();
                            st.vector_clip = Some((1, cmd));
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    st
}

/// Apply [`VisualTagEdit`] entries emitted by `VisualToolState` directly to the ASS lines in `ctx`.
pub fn apply_visual_tag_edits(
    ctx: &mut AppContext,
    edits: &[VisualTagEdit],
    commit_message: Option<&str>,
) -> bool {
    if edits.is_empty() {
        return false;
    }

    let mut changed = false;
    for edit in edits {
        let Some(ev) = ctx.subs.file_mut().events.get_mut(edit.line_id) else {
            continue;
        };

        let mut blocks = parse_tags(&ev.text);
        let target_tag = edit.tag.as_str();
        let mutually_exclusive: &[&str] = match target_tag {
            "\\pos" => &["\\pos", "\\move"],
            "\\move" => &["\\pos", "\\move"],
            "\\clip" => &["\\clip", "\\iclip"],
            "\\iclip" => &["\\clip", "\\iclip"],
            "\\frz" => &["\\frz", "\\fr"],
            _ => &[target_tag],
        };

        // Remove any previous instances of the target (or mutually exclusive) tag
        for blk in &mut blocks {
            if let AssDialogueBlock::Override(ovr) = blk {
                ovr.tags
                    .retain(|t| !mutually_exclusive.contains(&t.name.as_str()));
            }
        }

        // Insert new tag into the first override block, or prepend a new override block
        let raw_tag_str = format!("{}{}", edit.tag, edit.value);
        let parsed_new = parse_tags(&format!("{{{raw_tag_str}}}"));
        let new_tags: Vec<AssOverrideTag> = parsed_new
            .into_iter()
            .filter_map(|b| match b {
                AssDialogueBlock::Override(o) => Some(o.tags),
                _ => None,
            })
            .flatten()
            .collect();

        if let Some(AssDialogueBlock::Override(first_ovr)) = blocks.first_mut() {
            first_ovr.tags.extend(new_tags);
        } else {
            let mut ovr = AssDialogueBlockOverride {
                text: String::new(),
                tags: new_tags,
            };
            ovr.text = ovr.get_text();
            blocks.insert(0, AssDialogueBlock::Override(ovr));
        }

        let updated = update_text(&blocks);
        if updated != ev.text {
            ev.text = updated;
            changed = true;
        }
    }

    if changed {
        ctx.subs.commit(
            commit_message.unwrap_or("visual typesetting"),
            CommitType::DIAG_TEXT,
            None,
        );
        ctx.sync_subtitles_provider();
    }
    changed
}

/// Paint every [`VisualOverlayDraw`] command emitted by `VisualToolState::build_overlay()`
/// onto `painter` shifted by `origin`.
pub fn paint_visual_overlays(
    painter: &egui::Painter,
    origin: Pos2,
    overlays: &[VisualOverlayDraw],
) {
    let to_pos = |v: Vector2D| Pos2::new(origin.x + v.x, origin.y + v.y);

    for cmd in overlays {
        match cmd {
            VisualOverlayDraw::Line {
                start,
                end,
                color,
                width,
                dashed,
                ..
            } => {
                let p1 = to_pos(*start);
                let p2 = to_pos(*end);
                let stroke = Stroke::new((*width).max(1.0), to_egui_color(*color));
                if *dashed {
                    let delta = p2 - p1;
                    let len = delta.length();
                    if len > 1.0 {
                        let dir = delta / len;
                        let dash = 6.0;
                        let gap = 4.0;
                        let mut d = 0.0;
                        while d < len {
                            let seg_end = (d + dash).min(len);
                            painter.line_segment([p1 + dir * d, p1 + dir * seg_end], stroke);
                            d += dash + gap;
                        }
                    }
                } else {
                    painter.line_segment([p1, p2], stroke);
                }
            }
            VisualOverlayDraw::Polyline {
                points,
                color,
                width,
                closed,
            } => {
                if points.len() >= 2 {
                    let stroke = Stroke::new((*width).max(1.0), to_egui_color(*color));
                    let pts: Vec<Pos2> = points.iter().map(|&p| to_pos(p)).collect();
                    for w in pts.windows(2) {
                        painter.line_segment([w[0], w[1]], stroke);
                    }
                    if *closed && pts.len() >= 3 {
                        painter.line_segment([*pts.last().unwrap(), pts[0]], stroke);
                    }
                }
            }
            VisualOverlayDraw::Circle {
                center,
                radius,
                stroke,
                fill,
                stroke_width,
            } => {
                let c = to_pos(*center);
                let fill_c = fill.map(to_egui_color).unwrap_or(Color32::TRANSPARENT);
                let st = Stroke::new((*stroke_width).max(1.0), to_egui_color(*stroke));
                painter.circle(c, *radius, fill_c, st);
            }
            VisualOverlayDraw::Ring {
                center,
                outer_radius,
                inner_radius,
                start_deg,
                end_deg,
                stroke,
                fill,
            } => {
                let c = to_pos(*center);
                let st = Stroke::new(1.5_f32, to_egui_color(*stroke));
                let segments = 32usize;
                let a0 = start_deg.to_radians();
                let a1 = end_deg.to_radians();
                let mut outer_pts = Vec::with_capacity(segments + 1);
                let mut inner_pts = Vec::with_capacity(segments + 1);
                for i in 0..=segments {
                    let t = i as f32 / segments as f32;
                    let ang = a0 + (a1 - a0) * t;
                    outer_pts.push(Pos2::new(
                        c.x + ang.cos() * *outer_radius,
                        c.y + ang.sin() * *outer_radius,
                    ));
                    inner_pts.push(Pos2::new(
                        c.x + ang.cos() * *inner_radius,
                        c.y + ang.sin() * *inner_radius,
                    ));
                }
                if let Some(fc) = fill {
                    let fill_c = to_egui_color(*fc);
                    for i in 0..segments {
                        painter.add(Shape::convex_polygon(
                            vec![
                                outer_pts[i],
                                outer_pts[i + 1],
                                inner_pts[i + 1],
                                inner_pts[i],
                            ],
                            fill_c,
                            Stroke::NONE,
                        ));
                    }
                }
                for w in outer_pts.windows(2) {
                    painter.line_segment([w[0], w[1]], st);
                }
                for w in inner_pts.windows(2) {
                    painter.line_segment([w[0], w[1]], st);
                }
            }
            VisualOverlayDraw::Triangle {
                p1,
                p2,
                p3,
                stroke,
                fill,
            } => {
                let pts = vec![to_pos(*p1), to_pos(*p2), to_pos(*p3)];
                let fill_c = fill.map(to_egui_color).unwrap_or(Color32::TRANSPARENT);
                let st = Stroke::new(1.5_f32, to_egui_color(*stroke));
                painter.add(Shape::convex_polygon(pts, fill_c, st));
            }
            VisualOverlayDraw::Rect {
                min,
                max,
                stroke,
                fill,
                stroke_width,
            } => {
                let p1 = to_pos(*min);
                let p2 = to_pos(*max);
                let rect = Rect::from_two_pos(p1, p2);
                let fill_c = fill.map(to_egui_color).unwrap_or(Color32::TRANSPARENT);
                let st = stroke
                    .map(|c| Stroke::new((*stroke_width).max(1.0), to_egui_color(c)))
                    .unwrap_or(Stroke::NONE);
                painter.rect(rect, 0.0, fill_c, st);
            }
            VisualOverlayDraw::Text {
                pos,
                text,
                color,
                font_size,
            } => {
                let p = to_pos(*pos);
                let font = FontId::monospace((*font_size).max(10.0));
                // Dark readability backdrop
                painter.text(
                    p + Vec2::new(1.0, 1.0),
                    egui::Align2::LEFT_TOP,
                    text,
                    font.clone(),
                    Color32::from_rgba_unmultiplied(0, 0, 0, 200),
                );
                painter.text(p, egui::Align2::LEFT_TOP, text, font, to_egui_color(*color));
            }
            VisualOverlayDraw::PerspectiveGrid3D { lines, axes, .. } => {
                for &(s, e, alpha) in lines {
                    let a = (alpha.clamp(0.0, 1.0) * 200.0) as u8;
                    painter.line_segment(
                        [to_pos(s), to_pos(e)],
                        Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(120, 190, 255, a)),
                    );
                }
                let axis_colors = [
                    Color32::from_rgb(255, 90, 90),
                    Color32::from_rgb(90, 255, 110),
                    Color32::from_rgb(90, 170, 255),
                ];
                for (i, &(s, e)) in axes.iter().enumerate() {
                    let c = axis_colors[i % axis_colors.len()];
                    painter.line_segment([to_pos(s), to_pos(e)], Stroke::new(2.0_f32, c));
                }
            }
            VisualOverlayDraw::ClipShade {
                polygons,
                bounds_min,
                bounds_max,
                inverse,
                fill,
            } => {
                let shade = to_egui_color(*fill);
                if polygons.is_empty() {
                    if !*inverse {
                        let rect = Rect::from_two_pos(to_pos(*bounds_min), to_pos(*bounds_max));
                        painter.rect_filled(rect, 0.0, shade);
                    }
                } else {
                    for poly in polygons {
                        if poly.len() >= 3 {
                            let pts: Vec<Pos2> = poly.iter().map(|&p| to_pos(p)).collect();
                            let outline = Stroke::new(1.5_f32, Color32::from_rgb(255, 200, 70));
                            if *inverse {
                                painter.add(Shape::convex_polygon(pts, shade, outline));
                            } else {
                                for w in pts.windows(2) {
                                    painter.line_segment([w[0], w[1]], outline);
                                }
                                painter.line_segment([*pts.last().unwrap(), pts[0]], outline);
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Render the full `VideoBox` panel (visual tools sidebar + composited canvas + slider + controls).
///
/// Returns an optional command name triggered from buttons or the right-click `video_context` menu.
pub fn show_video_box(
    ui: &mut Ui,
    ctx: &mut AppContext,
    registry: &CommandRegistry,
    menus: &MenuConfig,
    state: &mut VideoBoxState,
    icons: &mut IconCache,
    touch_friendly: bool,
) -> Option<String> {
    let mut triggered_cmd: Option<String> = None;

    if !ctx.video.is_loaded() {
        ui.vertical_centered(|ui| {
            ui.add_space(24.0);
            ui.label(RichText::new(tr("No video loaded")).strong());
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.button(tr("Open Video...")).clicked() {
                    triggered_cmd = Some("video/open".to_string());
                }
                if ui.button(tr("Use Dummy Video...")).clicked() {
                    triggered_cmd = Some("video/open/dummy".to_string());
                }
            });
        });
        return triggered_cmd;
    }

    // Main area: Left visual tools toolbar + right video display & bottom controls
    let full_height = ui.available_height();
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        // Left Visual Tools Toolbar (7 tools + dynamic Vector Clip 8 subtools)
        ui.vertical(|ui| {
            ui.set_width(if touch_friendly { 44.0 } else { 25.0 });
            ui.spacing_mut().item_spacing.y = 1.0;
            let cur_tool = ctx.visual_tool.tool();
            let tools = [
                (
                    VisualToolKind::Cross,
                    "✛",
                    "Standard Crosshair",
                    "video/tool/cross",
                ),
                (
                    VisualToolKind::Drag,
                    "✥",
                    "Drag Subtitles (\\pos / \\move)",
                    "video/tool/drag",
                ),
                (
                    VisualToolKind::RotateZ,
                    "↻",
                    "Rotate Z (\\frz)",
                    "video/tool/rotate/z",
                ),
                (
                    VisualToolKind::RotateXY,
                    "🌐",
                    "Rotate XY (\\frx / \\fry)",
                    "video/tool/rotate/xy",
                ),
                (
                    VisualToolKind::Scale,
                    "⤢",
                    "Scale (\\fscx / \\fscy)",
                    "video/tool/scale",
                ),
                (
                    VisualToolKind::Clip,
                    "▭",
                    "Rectangular Clip (\\clip)",
                    "video/tool/clip",
                ),
                (
                    VisualToolKind::VectorClip,
                    "✎",
                    "Vector Clip (\\clip drawing)",
                    "video/tool/vector_clip",
                ),
            ];
            let btn_sz = if touch_friendly {
                Vec2::splat(44.0)
            } else {
                Vec2::new(24.0, 22.0)
            };
            for (kind, icon, tip, cmd) in tools {
                let selected = cur_tool == kind;
                if icons
                    .icon_button(ui, cmd, icon, tip, true, selected, btn_sz)
                    .clicked()
                {
                    triggered_cmd = Some(cmd.to_string());
                }
            }

            if cur_tool == VisualToolKind::Drag {
                ui.separator();
                if icons
                    .icon_button(
                        ui,
                        "video/tool/drag/toggle",
                        "⇄",
                        "Toggle \\move / \\pos on selected lines",
                        true,
                        false,
                        btn_sz,
                    )
                    .clicked()
                {
                    let fps = ctx.active_framerate();
                    let res = ctx.visual_tool.toggle_drag_move_pos(&fps);
                    apply_visual_tag_edits(ctx, &res.edits, res.commit_message.as_deref());
                }
            }

            if cur_tool == VisualToolKind::VectorClip {
                ui.separator();
                let cur_sub = ctx.visual_tool.vector_clip_subtool();
                let subs = [
                    (
                        VectorClipSubtool::Drag,
                        "D",
                        "Drag points",
                        "video/tool/vclip/drag",
                    ),
                    (
                        VectorClipSubtool::Line,
                        "L",
                        "Add line segment",
                        "video/tool/vclip/line",
                    ),
                    (
                        VectorClipSubtool::Bicubic,
                        "B",
                        "Add bicubic curve",
                        "video/tool/vclip/bicubic",
                    ),
                    (
                        VectorClipSubtool::Convert,
                        "C",
                        "Convert line <-> bicubic",
                        "video/tool/vclip/convert",
                    ),
                    (
                        VectorClipSubtool::Insert,
                        "+",
                        "Insert control point",
                        "video/tool/vclip/insert",
                    ),
                    (
                        VectorClipSubtool::Remove,
                        "-",
                        "Remove control point",
                        "video/tool/vclip/remove",
                    ),
                    (
                        VectorClipSubtool::Freehand,
                        "F",
                        "Freehand draw",
                        "video/tool/vclip/freehand",
                    ),
                    (
                        VectorClipSubtool::FreehandSmooth,
                        "S",
                        "Freehand smooth",
                        "video/tool/vclip/freehand_smooth",
                    ),
                ];
                for (sub, lbl, tip, cmd) in subs {
                    let sel = cur_sub == sub;
                    if icons
                        .icon_button(ui, cmd, lbl, tip, true, sel, btn_sz)
                        .clicked()
                    {
                        triggered_cmd = Some(cmd.to_string());
                    }
                }
            }
        });

        ui.separator();

        // Video Canvas + Slider + Controls
        ui.vertical(|ui| {
            let frame_n = ctx.video.frame_n();
            let frame_count = ctx.video.frame_count().max(1);
            let time_ms = ctx.video.time_at_frame(frame_n, TimeMode::Exact);
            let commit_id = ctx.subs.commit_id();

            // Never run FFmpeg or wait for the worker on the UI thread.
            let provider = ctx.video.async_provider().expect("loaded video");
            if state.source_id != provider.source_id() {
                state.source_id = provider.source_id();
                state.initial_fit = true;
                state.invalidate();
                state.texture = None;
                state.synced_frame = -1;
                let repaint = ui.ctx().clone();
                provider.set_frame_callback(Some(std::sync::Arc::new(move |_, _| {
                    repaint.request_repaint()
                })));
            }
            let ready = provider.latest_frame().filter(|(n, _)| {
                *n == frame_n
                    || (ctx.video.is_playing() && *n <= frame_n && *n >= state.last_frame_n)
            });
            if let Some((decoded_n, source)) = ready {
                if state.texture.is_none()
                    || state.last_frame_n != decoded_n
                    || state.last_commit_id != commit_id
                    || state.last_used_libass != ctx.subs_provider.using_libass()
                {
                    let pts = ctx.video.time_at_frame(decoded_n, TimeMode::Exact);
                    let mut frame: VideoFrame = (*source).clone();
                    ctx.subs_provider.render(&mut frame, pts as f64 / 1000.0);
                    let img = frame_image(&frame);
                    if let Some(tex) = state.texture.as_mut() {
                        tex.set(img, TextureOptions::LINEAR);
                    } else {
                        state.texture = Some(ui.ctx().load_texture(
                            "aegisub_video_frame",
                            img,
                            TextureOptions::LINEAR,
                        ));
                    }
                    state.last_frame_n = decoded_n;
                    state.last_commit_id = commit_id;
                    state.last_used_libass = ctx.subs_provider.using_libass();
                    state.last_frame_size = (frame.width.max(1), frame.height.max(1));
                }
            } else if let Some(error) = provider.frame_error(frame_n) {
                ctx.set_status(error);
            }

            // Compute fitted display rect respecting zoom & aspect ratio
            let avail = ui.available_size();
            let controls_reserve = if touch_friendly {
                178.0
            } else if avail.x < 470.0 {
                85.0
            } else {
                56.0
            };
            let canvas_h = (full_height - controls_reserve).max(120.0);
            let canvas_h = if touch_friendly {
                canvas_h.min(avail.x * 1.1)
            } else {
                canvas_h
            };
            let canvas_w = avail.x.max(160.0);
            let (canvas_rect, response) =
                ui.allocate_exact_size(Vec2::new(canvas_w, canvas_h), Sense::click_and_drag());

            if response.hovered() {
                ui.ctx()
                    .data_mut(|d| d.insert_temp(egui::Id::new("active-hotkeys"), "Video"));
            }
            let painter = ui.painter_at(canvas_rect);
            painter.rect_filled(canvas_rect, 0.0, Color32::from_rgb(16, 18, 22));

            let ar = ctx.video.aspect_ratio_value().clamp(0.5, 5.0) as f32;
            let native_h =
                ctx.video.display_resolution().1.max(1) as f32 / ui.ctx().pixels_per_point();
            let native_size = egui::vec2(native_h * ar, native_h);
            let fit =
                (canvas_rect.width() / native_size.x).min(canvas_rect.height() / native_size.y);
            let default_zoom = (ctx
                .options
                .get_int("Video/Default Zoom")
                .unwrap_or(7)
                .clamp(0, 63)
                + 1) as f64
                * 0.125;
            ctx.video.update_fit_zoom(if state.initial_fit {
                f64::from(fit).min(default_zoom)
            } else {
                f64::from(fit)
            });
            let old_zoom = ctx.video.zoom() as f32;
            let (px, py) = ctx.video.pan_offset();
            let mut pan = egui::vec2(px, py);
            if let Some(pointer) = response.hover_pos() {
                let (scroll, pinch) =
                    ui.input(|i| (i.raw_scroll_delta.y, i.multi_touch().map(|m| m.zoom_delta)));
                if scroll != 0.0 || pinch.is_some() {
                    let ratio = pinch.unwrap_or_else(|| (scroll / 300.0).clamp(-0.5, 0.5).exp());
                    ctx.video.set_zoom(f64::from(old_zoom * ratio));
                    let anchor = pointer - canvas_rect.center();
                    pan = anchor + (pan - anchor) * (ctx.video.zoom() as f32 / old_zoom);
                }
            }
            let panning = state.pan_mode
                || ui.input(|i| i.pointer.middle_down() || i.multi_touch().is_some());
            if response.dragged_by(egui::PointerButton::Middle)
                || (state.pan_mode && response.dragged_by(egui::PointerButton::Primary))
            {
                pan += response.drag_delta();
            }
            if panning && response.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
            }
            let video_rect = preview_rect(canvas_rect, native_size, ctx.video.zoom() as f32, pan);
            let offset = video_rect.center() - canvas_rect.center();
            ctx.video.set_pan_offset(offset.x, offset.y);

            if let Some(ref tex) = state.texture {
                painter.image(
                    tex.id(),
                    video_rect,
                    Rect::from_min_max(Pos2::new(0.0, 0.0), Pos2::new(1.0, 1.0)),
                    Color32::WHITE,
                );
            }

            // Optional Overscan Mask (5% Action Safe / 10% Title Safe)
            if ctx.video_overscan {
                let action_safe = video_rect.shrink2(video_rect.size() * 0.05);
                let title_safe = video_rect.shrink2(video_rect.size() * 0.10);
                painter.rect_stroke(
                    action_safe,
                    0.0_f32,
                    Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 220, 80, 160)),
                );
                painter.rect_stroke(
                    title_safe,
                    0.0_f32,
                    Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(90, 200, 255, 160)),
                );
            }

            // Sync VisualToolState viewport and line snapshots
            let (sw, sh) = ctx.subs.file().get_resolution();
            let sw_f = sw.max(1) as f32;
            let sh_f = sh.max(1) as f32;
            let vpos = Vector2D::new(
                video_rect.left() - canvas_rect.left(),
                video_rect.top() - canvas_rect.top(),
            );
            let vsize = Vector2D::new(video_rect.width().max(1.0), video_rect.height().max(1.0));
            let csize = Vector2D::new(canvas_rect.width().max(1.0), canvas_rect.height().max(1.0));
            ctx.visual_tool.set_viewport(
                csize,
                vpos,
                vsize,
                Vector2D::new(sw_f, sh_f),
                Vector2D::new(sw_f, sh_f),
            );

            if state.synced_frame != frame_n
                || state.last_synced_commit != commit_id
                || state.last_synced_active != ctx.selection.active_line_idx
            {
                let active_idx = ctx.selection.active_line_idx;
                let mut vis_lines = Vec::new();
                for (i, ev) in ctx.subs.file().events.iter().enumerate() {
                    let is_act = active_idx == Some(i);
                    let visible = !ev.comment && ev.start.ms() <= time_ms && time_ms < ev.end.ms();
                    if is_act || visible {
                        let is_sel = ctx.selection.is_selected(i);
                        vis_lines
                            .push(extract_visual_line_state(i, ev, is_sel, is_act, sw_f, sh_f));
                    }
                }
                ctx.visual_tool.set_lines(vis_lines, time_ms);
                state.synced_frame = frame_n;
                state.last_synced_commit = commit_id;
                state.last_synced_active = active_idx;
            }

            // Translate pointer input into VisualInputEvent
            let egui_mods = ui.ctx().input(|i| i.modifiers);
            let mods = VisualModifiers {
                shift: egui_mods.shift,
                ctrl: egui_mods.ctrl || egui_mods.command,
                alt: egui_mods.alt,
            };

            let mut vis_events = Vec::new();
            if let Some(pos) = response.hover_pos().filter(|_| !panning) {
                let local = Vector2D::new(pos.x - canvas_rect.left(), pos.y - canvas_rect.top());
                ctx.video_mouse_coords = ctx.visual_tool.to_script_coords(local);
                if state.last_hover_pos != Some(pos) {
                    vis_events.push(VisualInputEvent::MouseMove {
                        pos: local,
                        modifiers: mods,
                    });
                    state.last_hover_pos = Some(pos);
                }
                if response.double_clicked() {
                    vis_events.push(VisualInputEvent::DoubleClick {
                        pos: local,
                        modifiers: mods,
                    });
                }
                let down_now = ui.ctx().input(|i| i.pointer.primary_down());
                if down_now && !state.was_pointer_down && response.hovered() {
                    vis_events.push(VisualInputEvent::MouseDown {
                        pos: local,
                        modifiers: mods,
                    });
                    state.was_pointer_down = true;
                } else if !down_now && state.was_pointer_down {
                    vis_events.push(VisualInputEvent::MouseUp {
                        pos: local,
                        modifiers: mods,
                    });
                    state.was_pointer_down = false;
                }
            } else if state.last_hover_pos.is_some() {
                if state.was_pointer_down {
                    let p = state.last_hover_pos.unwrap();
                    let local = Vector2D::new(p.x - canvas_rect.left(), p.y - canvas_rect.top());
                    vis_events.push(VisualInputEvent::MouseUp {
                        pos: local,
                        modifiers: mods,
                    });
                    state.was_pointer_down = false;
                }
                vis_events.push(VisualInputEvent::MouseLeave);
                state.last_hover_pos = None;
            }

            for ev in vis_events {
                let res = ctx.visual_tool.handle_event(ev);
                if !res.edits.is_empty() {
                    apply_visual_tag_edits(ctx, &res.edits, res.commit_message.as_deref());
                }
            }

            // Paint all visual tool overlays
            let overlays = ctx.visual_tool.build_overlay();
            paint_visual_overlays(&painter, canvas_rect.left_top(), &overlays);

            // Right-click `video_context` menu
            response.context_menu(|ui| {
                crate::app::render_menu_by_name(
                    ui,
                    "video_context",
                    menus,
                    ctx,
                    registry,
                    &mut triggered_cmd,
                );
            });

            // Bottom VideoSlider with magenta keyframe ticks
            ui.add_space(1.0);
            let slider_h = if touch_friendly { 32.0 } else { 15.0 };
            let (_, slider_rect) =
                ui.allocate_space(Vec2::new(ui.available_width().max(120.0), slider_h));
            let slider_resp = ui.interact(
                slider_rect,
                egui::Id::new("video-seek"),
                Sense::click_and_drag(),
            );
            if slider_resp.clicked() {
                slider_resp.request_focus();
            }
            let sp = ui.painter_at(slider_rect);
            sp.rect_filled(slider_rect, 1.0, Color32::from_gray(228));
            sp.rect_stroke(
                slider_rect,
                1.0,
                Stroke::new(
                    1.0_f32,
                    if slider_resp.has_focus() {
                        Color32::from_rgb(40, 113, 185)
                    } else {
                        Color32::from_gray(172)
                    },
                ),
            );

            let denom = (frame_count - 1).max(1) as f32;
            // Draw magenta keyframe ticks
            let key_color = ctx
                .options
                .get_color("Colour/Audio Display/Keyframe")
                .map(super::color_to_egui_opaque)
                .unwrap_or(Color32::from_rgb(240, 60, 235));
            let mut last_x = f32::NEG_INFINITY;
            for &kf in ctx.video.keyframes() {
                if kf >= 0 && kf < frame_count {
                    let x = slider_rect.left() + (kf as f32 / denom) * slider_rect.width();
                    if x - last_x < 1.0 {
                        continue;
                    }
                    last_x = x;
                    sp.line_segment(
                        [
                            Pos2::new(x, slider_rect.top() + 2.0),
                            Pos2::new(x, slider_rect.bottom() - 2.0),
                        ],
                        Stroke::new(1.5_f32, key_color),
                    );
                }
            }
            // Current frame thumb
            let thumb_x = slider_rect.left() + (frame_n as f32 / denom) * slider_rect.width();
            sp.rect_filled(
                Rect::from_center_size(
                    Pos2::new(thumb_x, slider_rect.center().y),
                    Vec2::new(6.0, slider_h - 2.0),
                ),
                2.0,
                Color32::from_rgb(95, 190, 255),
            );

            if (slider_resp.clicked() || slider_resp.dragged()) && slider_rect.width() > 0.0 {
                if let Some(p) = slider_resp.interact_pointer_pos() {
                    let frac = ((p.x - slider_rect.left()) / slider_rect.width()).clamp(0.0, 1.0);
                    let target = (frac * denom).round() as i32;
                    if target != frame_n {
                        ctx.video.jump_to_frame(target);
                        ctx.sync_video_position();
                    }
                }
            }

            // Playback controls + time/frame readout + zoom selector
            ui.horizontal_wrapped(|ui| {
                if touch_friendly {
                    ui.spacing_mut().interact_size.y = 42.0;
                }
                let vbtn_sz = if touch_friendly {
                    Vec2::splat(44.0)
                } else {
                    Vec2::splat(22.0)
                };
                let play_key = if ctx.video.is_playing() {
                    "video/pause"
                } else {
                    "video/play"
                };
                let play_lbl = if ctx.video.is_playing() {
                    "⏸ Pause"
                } else {
                    "▶ Play"
                };
                if icons
                    .icon_button(
                        ui,
                        play_key,
                        play_lbl,
                        if ctx.video.is_playing() {
                            "Pause video playback"
                        } else {
                            "Play video from current position"
                        },
                        true,
                        ctx.video.is_playing(),
                        vbtn_sz,
                    )
                    .clicked()
                {
                    triggered_cmd = Some(if ctx.video.is_playing() {
                        "video/stop".to_string()
                    } else {
                        "video/play".to_string()
                    });
                }
                if icons
                    .icon_button(
                        ui,
                        "video/play/line",
                        "▶ Line",
                        "Play video for the active subtitle line",
                        true,
                        false,
                        vbtn_sz,
                    )
                    .clicked()
                {
                    triggered_cmd = Some("video/play/line".to_string());
                }
                if icons
                    .icon_button(
                        ui,
                        "video/stop",
                        "⏹ Stop",
                        "Stop video playback",
                        true,
                        false,
                        vbtn_sz,
                    )
                    .clicked()
                {
                    triggered_cmd = Some("video/stop".to_string());
                }
                if icons
                    .icon_button(
                        ui,
                        "video/opt/autoscroll",
                        "Auto",
                        "Toggle auto-seeking video to selected subtitle line",
                        true,
                        ctx.video_autoscroll,
                        vbtn_sz,
                    )
                    .clicked()
                {
                    triggered_cmd = Some("video/opt/autoscroll".to_string());
                }
                if icons
                    .icon_button(
                        ui,
                        "video/detach",
                        "Detach",
                        if ctx.video_detached {
                            "Re-attach video to main window"
                        } else {
                            "Detach video into separate window"
                        },
                        true,
                        ctx.video_detached,
                        vbtn_sz,
                    )
                    .clicked()
                {
                    triggered_cmd = Some("video/detach".to_string());
                }

                if touch_friendly {
                    ui.end_row();
                }
                let time_str = Time::new(time_ms).ass_formatted(true);
                ui.label(
                    RichText::new(format!("{time_str}  ·  {frame_n}"))
                        .monospace()
                        .small(),
                );

                if !touch_friendly && ui.available_width() >= 320.0 {
                    ui.add_space(8.0);
                    ui.separator();
                    if let Some(line) = ctx.active_line() {
                        ui.monospace(format!(
                            "{:+} ms  {:+} ms",
                            time_ms - line.start.ms(),
                            time_ms - line.end.ms()
                        ));
                    }
                }
                if touch_friendly {
                    ui.end_row();
                }
                // Zoom selector
                let cur_zoom_pct = (ctx.video.zoom() * 100.0).round() as i32;
                egui::ComboBox::from_id_salt("video_zoom_combo")
                    .selected_text(format!("{cur_zoom_pct}%"))
                    .width(64.0)
                    .show_ui(ui, |ui| {
                        if ui
                            .selectable_label(ctx.video.is_fitting(), tr("Fit"))
                            .clicked()
                        {
                            state.initial_fit = false;
                            ctx.video.fit_window();
                        }
                        for pct in [5, 10, 25, 50, 75, 100, 150, 200, 300, 400, 600, 800] {
                            if ui
                                .selectable_label(
                                    !ctx.video.is_fitting() && cur_zoom_pct == pct,
                                    format!("{pct}%"),
                                )
                                .clicked()
                            {
                                ctx.video.set_zoom(pct as f64 / 100.0);
                            }
                        }
                    });
                if ui.button(tr("Fit")).clicked() {
                    state.initial_fit = false;
                    ctx.video.fit_window();
                }
                ui.toggle_value(&mut state.pan_mode, tr("Pan"))
                    .on_hover_text(tr("Drag to pan, or hold the middle mouse button"));
            });
        });
    });

    triggered_cmd
}

/// Preserve the source aspect. The painter clips to the canvas, never the geometry itself.
fn preview_rect(canvas: Rect, source: Vec2, zoom: f32, pan: Vec2) -> Rect {
    let size = source * zoom;
    let bound = ((size - canvas.size()) * 0.5).max(Vec2::ZERO);
    Rect::from_center_size(canvas.center() + pan.clamp(-bound, bound), size)
}

#[test]
fn zoom_can_exceed_the_canvas_without_stretching_or_panning_past_edges() {
    let canvas = Rect::from_min_size(Pos2::ZERO, egui::vec2(640.0, 480.0));
    let source = egui::vec2(1280.0, 720.0);
    let fit = preview_rect(canvas, source, 0.5, egui::vec2(100.0, 80.0));
    assert_eq!(fit.center(), canvas.center());
    let enlarged = preview_rect(canvas, source, 2.0, egui::vec2(9999.0, 9999.0));
    assert_eq!(enlarged.size(), fit.size() * 4.0);
    assert_eq!(enlarged.min, canvas.min);
}

/// Single pass from BGRA, retaining stride/flip support for platform decoders.
fn frame_image(frame: &VideoFrame) -> ColorImage {
    let size = [frame.width as usize, frame.height as usize];
    if frame.flipped || frame.pitch != size[0] * 4 || frame.data.len() != frame.pitch * size[1] {
        return ColorImage::from_rgba_unmultiplied(size, &frame.to_rgba());
    }
    let pixels = frame
        .data
        .chunks_exact(4)
        .map(|p| Color32::from_rgba_unmultiplied(p[2], p[1], p[0], p[3]))
        .collect();
    ColorImage { size, pixels }
}
