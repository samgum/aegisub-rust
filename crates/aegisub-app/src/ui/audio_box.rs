//! `AudioBox` — live waveform & FFT spectrum renderer with interactive dialogue/karaoke
//! timing markers, horizontal/vertical zoom & volume sliders, playback speed selector,
//! karaoke syllable split/join bar, and audio toolbar.

use crate::ui::tr;
use std::sync::Arc;

use aegisub_audio::{
    ms_per_pixel, AudioSpectrumRenderer, AudioStyleRangeMerger, AudioWaveformRenderer, MarkerFeet,
    MarkerHandle, MarkerKind, Rgb24Tile, TimeRange, WaveformStyle, MAX_ZOOM_LEVEL, MIN_ZOOM_LEVEL,
    PLAYBACK_SPEED_PRESETS,
};
use aegisub_commands::{AppContext, AudioScrollTarget};
use aegisub_core::Time;
use egui::{
    Color32, ColorImage, FontId, Pos2, Rect, RichText, Sense, Shape, Stroke, TextureHandle,
    TextureOptions, Ui, Vec2,
};

use crate::ui::color_to_egui_opaque;
use crate::ui::icons::IconCache;

/// Persistent UI & renderer state for [`show_audio_box`].
pub struct AudioBoxState {
    pub waveform: AudioWaveformRenderer,
    pub spectrum: AudioSpectrumRenderer,
    pub texture: Option<TextureHandle>,
    pub horiz_zoom: i32,
    pub vert_zoom: f32,
    pub volume_pct: f32,
    pub scroll_px: i32,
    pub dragging_dialogue: Vec<MarkerHandle>,
    pub dragging_karaoke: Vec<usize>,
    pub attached_provider_ptr: usize,
    pub last_render_key: (i32, usize, usize, i32, i32, bool, bool, i32),
    pub split_char_idx: usize,
    pub playback_pos_ms: Option<i64>,
}

impl Default for AudioBoxState {
    fn default() -> Self {
        Self::new()
    }
}

impl AudioBoxState {
    pub fn new() -> Self {
        Self {
            waveform: AudioWaveformRenderer::new("Green", WaveformStyle::MaxAvg),
            spectrum: AudioSpectrumRenderer::new("Icy Blue"),
            texture: None,
            horiz_zoom: 0,
            vert_zoom: 1.0,
            volume_pct: 100.0,
            scroll_px: 0,
            dragging_dialogue: Vec::new(),
            dragging_karaoke: Vec::new(),
            attached_provider_ptr: 0,
            last_render_key: (-1, 0, 0, -1, -1, false, false, -1),
            split_char_idx: 1,
            playback_pos_ms: None,
        }
    }

    pub fn invalidate(&mut self) {
        self.last_render_key = (-1, 0, 0, -1, -1, false, false, -1);
    }

    fn sync_provider(&mut self, ctx: &AppContext) {
        let ptr = ctx
            .audio
            .provider()
            .map(|p| Arc::as_ptr(p) as *const () as usize)
            .unwrap_or(0);
        if ptr != self.attached_provider_ptr {
            let prov = ctx.audio.provider().cloned();
            self.waveform.set_provider(prov.clone());
            self.spectrum.set_provider(prov);
            self.attached_provider_ptr = ptr;
            self.invalidate();
        }
    }

    fn render_styled_tile(
        &mut self,
        ctx: &AppContext,
        width: usize,
        height: usize,
        start_px: i32,
        pixel_ms: f64,
    ) -> Rgb24Tile {
        let mut merger = AudioStyleRangeMerger::new();
        if ctx.karaoke_mode {
            ctx.audio_karaoke_timing.get_rendering_styles(&mut merger);
        } else {
            ctx.audio_dialogue_timing.get_rendering_styles(&mut merger);
        }

        let spectrum_mode = ctx.audio_spectrum_mode;
        if spectrum_mode {
            self.spectrum.set_ms_per_pixel(pixel_ms);
            self.spectrum.set_amplitude_scale(self.vert_zoom);
        } else {
            self.waveform.set_ms_per_pixel(pixel_ms);
            self.waveform.set_amplitude_scale(self.vert_zoom);
        }

        // Partition [0..width) into contiguous style runs and blit each styled slice
        let mut out = Rgb24Tile::new(width, height);
        let mut x = 0usize;
        while x < width {
            let ms = ((start_px as f64 + x as f64) * pixel_ms).round() as i32;
            let style = merger.style_at(ms);
            let run_start = x;
            x += 1;
            while x < width {
                let next_ms = ((start_px as f64 + x as f64) * pixel_ms).round() as i32;
                if merger.style_at(next_ms) != style {
                    break;
                }
                x += 1;
            }
            let run_w = x - run_start;
            let sub_tile = if spectrum_mode {
                self.spectrum
                    .render(run_w, height, start_px + run_start as i32, style)
            } else {
                self.waveform
                    .render(run_w, height, start_px + run_start as i32, style)
            };

            for row in 0..height {
                let dst_off = (row * width + run_start) * 3;
                let src_off = row * run_w * 3;
                out.data[dst_off..dst_off + run_w * 3]
                    .copy_from_slice(&sub_tile.data[src_off..src_off + run_w * 3]);
            }
        }
        out
    }
}

/// Render the complete `AudioBox` panel.
///
/// Returns an optional command name triggered from the audio toolbar.
pub fn show_audio_box(
    ui: &mut Ui,
    ctx: &mut AppContext,
    state: &mut AudioBoxState,
    icons: &mut IconCache,
    touch_friendly: bool,
) -> Option<String> {
    let mut triggered_cmd: Option<String> = None;

    state.sync_provider(ctx);

    // Use live playback cursor synced by AegisubApp::tick_playback (or poll directly if standalone)
    let playback_pos_ms = state.playback_pos_ms.or_else(|| {
        if ctx.audio.is_playing() {
            ctx.audio.poll_playback()
        } else {
            None
        }
    });

    if ctx.audio.provider().is_none() {
        ui.vertical_centered(|ui| {
            ui.add_space(18.0);
            ui.label(RichText::new(tr("No audio loaded")).strong());
            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                if touch_friendly {
                    ui.spacing_mut().interact_size.y = 44.0;
                }
                if ui.button(tr("Open Audio...")).clicked() {
                    triggered_cmd = Some("audio/open".to_string());
                }
                if ui.button(tr("Open 2h30m Blank")).clicked() {
                    triggered_cmd = Some("audio/open/blank".to_string());
                }
                if ui.button(tr("Open 2h30m Noise")).clicked() {
                    triggered_cmd = Some("audio/open/noise".to_string());
                }
            });
        });
        return triggered_cmd;
    }

    let pixel_ms = ms_per_pixel(state.horiz_zoom);
    let total_dur_ms = ctx.audio.duration_ms().max(1);
    let total_px = ((total_dur_ms as f64) / pixel_ms).ceil() as i32;

    // Handle pending scroll requests from AppContext commands (go_to / scroll)
    let avail_w_est = (ui.available_width() - if touch_friendly { 138.0 } else { 80.0 }).max(120.0);
    let max_scroll = total_px.saturating_sub(avail_w_est.round() as i32).max(0);
    if let Some(target) = ctx.audio_scroll_request.take() {
        let primary = ctx.active_audio_primary_range();
        let target_ms = match target {
            AudioScrollTarget::Start => primary.begin(),
            AudioScrollTarget::End => primary.end(),
            AudioScrollTarget::Center => (primary.begin() + primary.end()) / 2,
        };
        let target_px = (target_ms as f64 / pixel_ms).round() as i32;
        state.scroll_px = (target_px - (avail_w_est * 0.5) as i32).clamp(0, max_scroll);
        ctx.audio_scroll_offset_px = state.scroll_px;
    } else {
        state.scroll_px = ctx.audio_scroll_offset_px.clamp(0, max_scroll);
        ctx.audio_scroll_offset_px = state.scroll_px;
    }

    // Main Audio Display Canvas + Right-Side Sliders
    let canvas_height: f32 = if touch_friendly { 190.0 } else { (ui.available_height()*0.35).clamp(116.0,205.0) };
    ui.horizontal(|ui| {
        let canvas_w = avail_w_est;
        let tile_w = (canvas_w.round() as usize).clamp(64, 2048);
        let tile_h = (canvas_height.round() as usize).clamp(48, 512);

        let primary = ctx.active_audio_primary_range();
        let render_key = (
            state.scroll_px,
            tile_w,
            tile_h,
            state.horiz_zoom,
            (state.vert_zoom * 100.0).round() as i32,
            ctx.audio_spectrum_mode,
            ctx.karaoke_mode,
            primary.begin() ^ (primary.end().wrapping_shl(1)),
        );

        if state.texture.is_none() || state.last_render_key != render_key {
            let tile = state.render_styled_tile(ctx, tile_w, tile_h, state.scroll_px, pixel_ms);
            let img = ColorImage::from_rgb([tile.width, tile.height], &tile.data);
            if let Some(ref mut tex) = state.texture {
                tex.set(img, TextureOptions::NEAREST);
            } else {
                state.texture = Some(ui.ctx().load_texture(
                    "aegisub_audio_display",
                    img,
                    TextureOptions::NEAREST,
                ));
            }
            state.last_render_key = render_key;
        }

        let (rect, response) =
            ui.allocate_exact_size(Vec2::new(canvas_w, canvas_height), Sense::click_and_drag());
        if response.hovered() {
            ui.ctx().data_mut(|d| d.insert_temp(egui::Id::new("active-hotkeys"), "Audio"));
        }
        let painter = ui.painter_at(rect);

        if let Some(ref tex) = state.texture {
            painter.image(
                tex.id(),
                rect,
                Rect::from_min_max(Pos2::new(0.0, 0.0), Pos2::new(1.0, 1.0)),
                Color32::WHITE,
            );
        }

        // Visible millisecond range
        let scroll_px_snapshot = state.scroll_px;
        let vis_start_ms = (scroll_px_snapshot as f64 * pixel_ms).round() as i32;
        let vis_end_ms = ((scroll_px_snapshot as f64 + canvas_w as f64) * pixel_ms).round() as i32;
        let vis_range = TimeRange::new(vis_start_ms.max(0), vis_end_ms.max(vis_start_ms + 1));

        let ms_to_x = |ms: i32| -> f32 {
            rect.left() + ((ms as f64 / pixel_ms) - scroll_px_snapshot as f64) as f32
        };
        let x_to_ms = |x: f32| -> i32 {
            (((x - rect.left()) as f64 + scroll_px_snapshot as f64) * pixel_ms)
                .round()
                .max(0.0) as i32
        };

        // Paint markers in Z-order
        let markers = if ctx.karaoke_mode {
            ctx.audio_karaoke_timing.get_markers(vis_range)
        } else {
            ctx.audio_dialogue_timing.get_markers(vis_range)
        };

        for m in &markers {
            let x = ms_to_x(m.position);
            if x < rect.left() - 8.0 || x > rect.right() + 8.0 {
                continue;
            }
            let key = match m.kind {
                MarkerKind::LineStart => "Line boundary Start",
                MarkerKind::LineEnd => "Line boundary End",
                MarkerKind::Keyframe => "Keyframe",
                MarkerKind::InactiveLine => "Line Boundary Inactive Line",
                MarkerKind::Seconds => "Seconds Line",
                MarkerKind::Syllable => "Syllable Boundaries",
                MarkerKind::VideoPosition => "Current Frame Range",
            };
            let c = color_to_egui_opaque(ctx.options.get_color(&format!("Colour/Audio Display/{key}")).unwrap_or(m.color));
            match m.kind {
                MarkerKind::Seconds => {
                    painter.line_segment(
                        [Pos2::new(x, rect.top()), Pos2::new(x, rect.bottom())],
                        Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), 80)),
                    );
                    let sec_txt = Time::new(m.position).ass_formatted(false);
                    painter.text(
                        Pos2::new(x + 2.0, rect.top() + 2.0),
                        egui::Align2::LEFT_TOP,
                        sec_txt,
                        FontId::monospace(10.0),
                        Color32::from_rgba_unmultiplied(220, 230, 245, 190),
                    );
                }
                MarkerKind::VideoPosition => {
                    let w_px = ((m.width as f64 / pixel_ms) as f32).max(2.0);
                    painter.rect_filled(
                        Rect::from_min_size(Pos2::new(x, rect.top()), Vec2::new(w_px, rect.height())),
                        0.0_f32,
                        Color32::from_rgba_unmultiplied(255, 255, 255, 45),
                    );
                    painter.line_segment(
                        [Pos2::new(x, rect.top()), Pos2::new(x, rect.bottom())],
                        Stroke::new(1.5_f32, Color32::WHITE),
                    );
                }
                MarkerKind::Keyframe => {
                    painter.line_segment(
                        [Pos2::new(x, rect.top()), Pos2::new(x, rect.bottom())],
                        Stroke::new(1.5_f32, c),
                    );
                }
                MarkerKind::InactiveLine => {
                    painter.line_segment(
                        [Pos2::new(x, rect.top()), Pos2::new(x, rect.bottom())],
                        Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), 150)),
                    );
                }
                MarkerKind::LineStart | MarkerKind::LineEnd | MarkerKind::Syllable => {
                    painter.line_segment(
                        [Pos2::new(x, rect.top()), Pos2::new(x, rect.bottom())],
                        Stroke::new(2.0_f32, c),
                    );
                    // Draw triangular feet at top & bottom
                    let foot = 7.0;
                    if matches!(m.feet, MarkerFeet::Right | MarkerFeet::Both) {
                        painter.add(Shape::convex_polygon(
                            vec![
                                Pos2::new(x, rect.top()),
                                Pos2::new(x + foot, rect.top()),
                                Pos2::new(x, rect.top() + foot),
                            ],
                            c,
                            Stroke::NONE,
                        ));
                        painter.add(Shape::convex_polygon(
                            vec![
                                Pos2::new(x, rect.bottom()),
                                Pos2::new(x + foot, rect.bottom()),
                                Pos2::new(x, rect.bottom() - foot),
                            ],
                            c,
                            Stroke::NONE,
                        ));
                    }
                    if matches!(m.feet, MarkerFeet::Left | MarkerFeet::Both) {
                        painter.add(Shape::convex_polygon(
                            vec![
                                Pos2::new(x, rect.top()),
                                Pos2::new(x - foot, rect.top()),
                                Pos2::new(x, rect.top() + foot),
                            ],
                            c,
                            Stroke::NONE,
                        ));
                        painter.add(Shape::convex_polygon(
                            vec![
                                Pos2::new(x, rect.bottom()),
                                Pos2::new(x - foot, rect.bottom()),
                                Pos2::new(x, rect.bottom() - foot),
                            ],
                            c,
                            Stroke::NONE,
                        ));
                    }
                }
            }
        }

        // Karaoke syllable labels overlaid on canvas
        if ctx.karaoke_mode {
            let labels = ctx.audio_karaoke_timing.get_labels(vis_range);
            for lbl in &labels {
                let x0 = ms_to_x(lbl.range.begin()).max(rect.left());
                let x1 = ms_to_x(lbl.range.end()).min(rect.right());
                if x1 > x0 + 8.0 {
                    let bounds = Rect::from_min_max(
                        Pos2::new(x0, rect.bottom() - 30.0),
                        Pos2::new(x1, rect.bottom()),
                    );
                    painter.with_clip_rect(bounds).text(
                        Pos2::new((x0 + x1) * 0.5, rect.bottom() - 16.0),
                        egui::Align2::CENTER_CENTER,
                        &lbl.text,
                        FontId::proportional(13.0),
                        Color32::from_rgb(255, 245, 160),
                    );
                }
            }
        }

        // Live playback cursor
        if let Some(pos_ms) = playback_pos_ms {
            let px = ms_to_x(pos_ms as i32);
            if px >= rect.left() && px <= rect.right() {
                painter.line_segment(
                    [Pos2::new(px, rect.top()), Pos2::new(px, rect.bottom())],
                    Stroke::new(2.0_f32, Color32::from_rgb(255, 255, 100)),
                );
            }
        }

        // Pointer timing interactions (Left click/drag, Right click, Mouse wheel scroll)
        let sensitivity_ms = (8.0 * pixel_ms).round().max(15.0) as i32;
        let snap_range_ms = (10.0 * pixel_ms).round().max(20.0) as i32;
        let mods = ui.ctx().input(|i| i.modifiers);

        if response.hovered() {
            let scroll_delta = ui.ctx().input(|i| i.raw_scroll_delta);
            if scroll_delta.x.abs() > 0.1 || scroll_delta.y.abs() > 0.1 {
                let delta_px = if scroll_delta.x.abs() > scroll_delta.y.abs() {
                    -scroll_delta.x
                } else {
                    -scroll_delta.y
                };
                state.scroll_px = (state.scroll_px + delta_px.round() as i32).clamp(0, max_scroll);
                ctx.audio_scroll_offset_px = state.scroll_px;
            }
        }

        if let Some(pos) = response.interact_pointer_pos() {
            let click_ms = x_to_ms(pos.x);
            if response.clicked_by(egui::PointerButton::Primary)
                || response.drag_started_by(egui::PointerButton::Primary)
            {
                if ctx.karaoke_mode {
                    state.dragging_karaoke = ctx.audio_karaoke_timing.on_left_click(
                        click_ms,
                        mods.ctrl || mods.command,
                        sensitivity_ms,
                    );
                } else {
                    state.dragging_dialogue = ctx.audio_dialogue_timing.on_left_click(
                        click_ms,
                        mods.ctrl || mods.command,
                        mods.alt,
                        sensitivity_ms,
                        snap_range_ms,
                    );
                }
                let primary = ctx.active_audio_primary_range();
                ctx.audio.set_primary_range(primary);
                state.invalidate();
            } else if response.dragged_by(egui::PointerButton::Primary) {
                if ctx.karaoke_mode && !state.dragging_karaoke.is_empty() {
                    ctx.audio_karaoke_timing
                        .on_marker_drag(&state.dragging_karaoke, click_ms);
                    state.invalidate();
                } else if !state.dragging_dialogue.is_empty() {
                    ctx.audio_dialogue_timing.on_marker_drag(
                        &state.dragging_dialogue,
                        click_ms,
                        snap_range_ms,
                    );
                    state.invalidate();
                }
                let primary = ctx.active_audio_primary_range();
                ctx.audio.set_primary_range(primary);
            } else if response.secondary_clicked() {
                if ctx.karaoke_mode {
                    let range = ctx.audio_karaoke_timing.on_right_click(click_ms);
                    ctx.audio.set_primary_range(range);
                    triggered_cmd = Some("audio/play/selection".into());
                    state.invalidate();
                } else {
                    let _ = ctx.audio_dialogue_timing.on_right_click(click_ms, snap_range_ms);
                    let primary = ctx.active_audio_primary_range();
                    ctx.audio.set_primary_range(primary);
                    if ctx.audio_autocommit {
                        ctx.commit_audio_timing();
                    }
                    state.invalidate();
                }
            }
        }

        if response.drag_stopped() {
            if ctx.audio_autocommit
                && (!state.dragging_dialogue.is_empty() || !state.dragging_karaoke.is_empty())
            {
                ctx.commit_audio_timing();
            }
            state.dragging_dialogue.clear();
            state.dragging_karaoke.clear();
        }

        let ruler = Rect::from_min_size(rect.min, Vec2::new(rect.width(), 18.0));
        painter.rect_filled(ruler, 0.0, Color32::from_rgb(11,24,44));
        let step = [100,200,500,1000,2000,5000,10000,30000,60000,300000]
            .into_iter().find(|v| *v as f64/pixel_ms >= 50.0).unwrap_or(600000);
        let mut tick = vis_start_ms - vis_start_ms.rem_euclid(step);
        while tick <= vis_end_ms {
            let x = ms_to_x(tick);
            painter.vline(x, ruler.y_range(),Stroke::new(1.0_f32,Color32::from_rgb(80,142,220)));
            let t = if step < 1000 { format!("{:.1}",tick as f64/1000.0) }
                else { format!("{:02}:{:02}",tick/60000,(tick/1000)%60) };
            let label=painter.layout_no_wrap(t,FontId::monospace(12.0),Color32::LIGHT_BLUE);
            if x>=ruler.left() && x+label.size().x+4.0<=ruler.right() {
                painter.galley(Pos2::new(x+3.0,ruler.center().y-label.size().y/2.0),label,Color32::LIGHT_BLUE);
            }
            let Some(next) = tick.checked_add(step) else {break};
            tick = next;
        }

        // The three vertical controls follow the stock AudioBox order.
        ui.vertical(|ui| {
            ui.set_width(if touch_friendly { 132.0 } else { 74.0 });
            ui.spacing_mut().slider_width = canvas_height - if touch_friendly {68.0} else {25.0};
            if touch_friendly {
                ui.horizontal(|ui| {
                    for caption in ["Horiz.", "Vert.", "Vol."] {
                        ui.add_sized(Vec2::new(40.0, 18.0),
                            egui::Label::new(RichText::new(tr(caption)).small()).truncate());
                    }
                });
            }
            ui.horizontal(|ui| {
                ui.spacing_mut().interact_size.y = if touch_friendly {40.0} else {21.0};
                if ui.add(egui::Slider::new(&mut state.horiz_zoom, MIN_ZOOM_LEVEL..=MAX_ZOOM_LEVEL).vertical().show_value(false))
                    .on_hover_text(tr("H-Zoom")).changed() { state.invalidate(); }
                if ui.add(egui::Slider::new(&mut state.vert_zoom, 0.2..=6.0).vertical().logarithmic(true).show_value(false))
                    .on_hover_text(tr("V-Zoom")).changed() {
                    if ctx.audio_vertical_link {
                        state.volume_pct=(state.vert_zoom*100.0).clamp(0.0,200.0);
                        ctx.audio.set_volume(state.volume_pct as f64/100.0);
                    }
                    state.invalidate();
                }
                if ui.add(egui::Slider::new(&mut state.volume_pct,0.0..=200.0).vertical().show_value(false))
                    .on_hover_text(tr("Volume")).changed() {
                    ctx.audio.set_volume(state.volume_pct as f64/100.0);
                    if ctx.audio_vertical_link {
                        state.vert_zoom=(state.volume_pct/100.0).clamp(0.2,6.0);
                        state.invalidate();
                    }
                }
            });
            let mut linked=ctx.audio_vertical_link;
            if ui.checkbox(&mut linked,tr("Link")).changed() {
                triggered_cmd=Some("audio/opt/vertical_link".to_string());
            }
        });
    });

    // Horizontal timeline scrollbar
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(tr("Scroll:")).small());
        let mut s_val = state.scroll_px;
        if ui
            .add_enabled(
                max_scroll > 0,
                egui::Slider::new(&mut s_val, 0..=max_scroll.max(1))
                    .show_value(false),
            )
            .changed()
        {
            state.scroll_px = s_val;
            ctx.audio_scroll_offset_px = s_val;
        }
        let primary = ctx.active_audio_primary_range();
        ui.label(
            RichText::new(format!(
                "{} -> {} ({:.2}s)",
                Time::new(primary.begin()).ass_formatted(false),
                Time::new(primary.end()).ass_formatted(false),
                primary.length() as f64 / 1000.0
            ))
            .monospace()
            .small(),
        );
    });

    // Audio Toolbar (crisp 16x16 bitmap icons with text fallback)
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 1.0;
        let btn_sz = if touch_friendly {
            Vec2::splat(44.0)
        } else {
            Vec2::splat(22.0)
        };
        let audio_actions: &[(&str, &str, &str)] = &[
            ("time/prev", "⏴", "Previous line"),
            ("time/next", "⏵", "Next line"),
            ("audio/play/selection", "▶ Sel", "Play current selection"),
            ("audio/play/line", "▶ Line", "Play current line"),
            ("audio/stop", "⏹", "Stop playback"),
            ("audio/play/selection/before", "◀ Pre", "Play 500ms before selection"),
            ("audio/play/selection/after", "Post ▶", "Play 500ms after selection"),
            ("audio/play/selection/begin", "▶|", "Play first 500ms of selection"),
            ("audio/play/selection/end", "|▶", "Play last 500ms of selection"),
            ("audio/play/to_end", "▶▶", "Play to end of audio"),
            ("time/lead/in", "+In", "Add Lead-In"),
            ("time/lead/out", "+Out", "Add Lead-Out"),
            ("audio/commit", "✓", "Commit timing changes"),
            ("audio/go_to", "◎", "Scroll audio display to selection"),
        ];
        for &(cmd, fallback, tip) in audio_actions {
            if icons
                .icon_button(ui, cmd, fallback, tip, true, false, btn_sz)
                .clicked()
            {
                triggered_cmd = Some(cmd.to_string());
            }
        }

        ui.separator();
        if icons
            .icon_button(
                ui,
                "audio/opt/spectrum",
                if ctx.audio_spectrum_mode { "Spec" } else { "Wave" },
                "Toggle Spectrum / Waveform Analyzer",
                true,
                ctx.audio_spectrum_mode,
                btn_sz,
            )
            .clicked()
        {
            triggered_cmd = Some("audio/opt/spectrum".to_string());
        }
        if icons
            .icon_button(
                ui,
                "audio/karaoke",
                "Kara",
                "Toggle Karaoke Timing Mode",
                true,
                ctx.karaoke_mode,
                btn_sz,
            )
            .clicked()
        {
            triggered_cmd = Some("audio/karaoke".to_string());
        }
        if icons
            .icon_button(
                ui,
                "audio/opt/autocommit",
                "AutoC",
                "Automatically commit all timing changes",
                true,
                ctx.audio_autocommit,
                btn_sz,
            )
            .clicked()
        {
            triggered_cmd = Some("audio/opt/autocommit".to_string());
        }
        if icons
            .icon_button(
                ui,
                "audio/opt/autonext",
                "NextC",
                "Auto go to next line on commit",
                true,
                ctx.audio_autonext,
                btn_sz,
            )
            .clicked()
        {
            triggered_cmd = Some("audio/opt/autonext".to_string());
        }
        if icons
            .icon_button(
                ui,
                "audio/opt/autoscroll",
                "AutoS",
                "Auto scroll audio display to selected line",
                true,
                ctx.audio_autoscroll,
                btn_sz,
            )
            .clicked()
        {
            triggered_cmd = Some("audio/opt/autoscroll".to_string());
        }
        if icons
            .icon_button(
                ui,
                "audio/opt/vertical_link",
                "Link",
                "Link vertical zoom and volume sliders",
                true,
                ctx.audio_vertical_link,
                btn_sz,
            )
            .clicked()
        {
            triggered_cmd = Some("audio/opt/vertical_link".to_string());
        }

        // Playback speed selector (25%..400%)
        let cur_speed_pct = (ctx.audio.playback_speed() * 100.0).round() as i32;
        egui::ComboBox::from_id_salt("audio_speed_combo")
            .selected_text(format!("{cur_speed_pct}%"))
            .width(64.0)
            .show_ui(ui, |ui| {
                for &pct in &PLAYBACK_SPEED_PRESETS {
                    if ui
                        .selectable_label(cur_speed_pct == pct as i32, format!("{pct}%"))
                        .clicked()
                    {
                        ctx.set_int_option("Audio/Playback Speed", pct as i64);
                        ctx.audio.set_playback_speed(pct as f64 / 100.0);
                        ctx.video.set_playback_speed(pct as f64 / 100.0);
                    }
                }
            });
    });

    // Karaoke syllable split/join bar when Karaoke Mode is enabled
    if ctx.karaoke_mode {
        ui.separator();
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(tr("Karaoke:")).strong().small());
            let action = |key: &str| {
                let button = egui::Button::new(tr(key));
                if touch_friendly { button.min_size(Vec2::splat(40.0)) } else { button.small() }
            };
            let cur_tag = ctx.audio_karaoke_timing.tag_type().to_string();
            for tag in ["\\k", "\\kf", "\\ko"] {
                if ui.selectable_label(cur_tag == tag, tag).clicked() {
                    ctx.audio_karaoke_timing.set_tag_type(tag);
                }
            }
            ui.separator();
            let syl_count = ctx.audio_karaoke_timing.karaoke().len();
            let cur_syl = ctx.audio_karaoke_timing.current_syllable();
            for i in 0..syl_count {
                let text = ctx
                    .audio_karaoke_timing
                    .karaoke()
                    .syllables()
                    .get(i)
                    .map(|s| s.text.clone())
                    .unwrap_or_default();
                let label = if text.is_empty() {
                    format!("[{i}]")
                } else {
                    text
                };
                let syllable = ui.selectable_label(i == cur_syl, label);
                if syllable.clicked() || syllable.secondary_clicked() {
                    ctx.audio_karaoke_timing.set_current_syllable(i);
                    let r = ctx.active_audio_primary_range();
                    ctx.audio.set_primary_range(r);
                    if syllable.secondary_clicked() {
                        triggered_cmd = Some("audio/play/selection".into());
                    }
                    state.invalidate();
                }
            }
            ui.separator();
            let selected = ctx.audio_karaoke_timing.karaoke().syllables().get(cur_syl);
            let characters = selected.map_or(0, |s| s.text.chars().count());
            if characters > 1 {
                state.split_char_idx = state.split_char_idx.clamp(1, characters - 1);
                ui.add(egui::DragValue::new(&mut state.split_char_idx).range(1..=characters - 1))
                    .on_hover_text(tr("Split after character"));
            }
            if ui.add_enabled(characters > 1, action("Split")).clicked() {
                if let Some((offset, _)) = selected.and_then(|s| s.text.char_indices().nth(state.split_char_idx)) {
                    ctx.audio_karaoke_timing.split_syllable(cur_syl, offset);
                    ctx.audio.set_primary_range(ctx.active_audio_primary_range());
                    state.invalidate();
                }
            }
            if ui
                .add_enabled(cur_syl > 0, action("Join Prev"))
                .clicked()
            {
                ctx.audio_karaoke_timing.join_syllable(cur_syl);
                ctx.audio.set_primary_range(ctx.active_audio_primary_range());
                state.invalidate();
            }
            let pending = ctx.audio_karaoke_timing.has_pending_changes();
            if ui.add_enabled(pending, action("Apply Karaoke")).clicked() {
                ctx.commit_audio_timing();
                state.invalidate();
            }
            if ui.add_enabled(pending, action("Cancel")).clicked() {
                ctx.sync_audio_timing_from_selection();
                ctx.sync_audio_keyframes_and_video_pos();
                state.invalidate();
            }
        });
    }

    triggered_cmd
}
