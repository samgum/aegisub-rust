//! Pure-Rust ASS subtitle rendering provider (`SubtitlesProvider` and `PureRustSubtitlesProvider`).
//!
//! Renders ASS v4+ subtitles onto BGRA8 [`VideoFrame`]s via `tiny-skia`, `ab_glyph`, and `fontdb`,
//! computes exact tight [`RenderedBounds`] with upstream `<= 3 px` vertical band merging, and
//! provides `measure_text_extents` for Automation 4 and overflow checking.

use std::collections::HashMap;
use std::sync::Arc;

mod effects;
mod face;
#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
mod native;
mod overlay;
use aegisub_ass::{
    parse_alpha_hex, AssDialogue, AssDialogueBlock, AssFile, AssOverrideTag, AssStyle,
};
use aegisub_core::Color;
use aegisub_video::VideoFrame;
use face::{FontResolver, Glyph};
use fontdb::Database;
use serde::{Deserialize, Serialize};
use tiny_skia::{
    BlendMode, Color as SkiaColor, FillRule, GradientStop, LineCap, LineJoin, LinearGradient, Mask,
    Paint, Path, PathBuilder, Pixmap, PixmapPaint, Point, Rect, SpreadMode, Stroke, Transform,
};

// ============================================================================
// RenderedBounds
// ============================================================================

/// Tight pixel bounding box and merged vertical bands of rendered subtitle pixels.
///
/// Coordinates use half-open `[left, right)` and `[top, bottom)` intervals in video pixels,
/// matching upstream `libass::RenderedBounds`.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RenderedBounds {
    /// `true` if at least one pixel with non-zero alpha was rendered.
    pub has_pixels: bool,
    /// Leftmost covered pixel column (inclusive).
    pub left: i32,
    /// Topmost covered pixel row (inclusive).
    pub top: i32,
    /// Rightmost covered pixel column (exclusive).
    pub right: i32,
    /// Bottommost covered pixel row (exclusive).
    pub bottom: i32,
    /// Merged vertical `[top, bottom)` bands (adjacent bands separated by `<= 3 px` are merged).
    pub bands: Vec<(i32, i32)>,
}

impl RenderedBounds {
    /// Width of the rendered bounding box in pixels (`0` if empty).
    #[inline]
    pub fn width(&self) -> i32 {
        if self.has_pixels {
            (self.right - self.left).max(0)
        } else {
            0
        }
    }

    /// Height of the rendered bounding box in pixels (`0` if empty).
    #[inline]
    pub fn height(&self) -> i32 {
        if self.has_pixels {
            (self.bottom - self.top).max(0)
        } else {
            0
        }
    }

    /// Number of distinct merged vertical bands.
    #[inline]
    pub fn band_count(&self) -> usize {
        self.bands.len()
    }

    /// Merge raw `(top, bottom)` vertical intervals separated by `<= 3 px`,
    /// matching upstream `libass::count_bands` (`band.first > current_bottom + 3`).
    pub fn merge_vertical_bands(mut raw_bands: Vec<(i32, i32)>) -> Vec<(i32, i32)> {
        raw_bands.retain(|&(top, bottom)| bottom > top);
        if raw_bands.is_empty() {
            return Vec::new();
        }
        raw_bands.sort_unstable();

        let mut merged: Vec<(i32, i32)> = Vec::with_capacity(raw_bands.len());
        let mut cur_top = raw_bands[0].0;
        let mut cur_bottom = raw_bands[0].1;

        for &(top, bottom) in &raw_bands[1..] {
            if top > cur_bottom + 3 {
                merged.push((cur_top, cur_bottom));
                cur_top = top;
                cur_bottom = bottom;
            } else {
                cur_bottom = cur_bottom.max(bottom);
            }
        }
        merged.push((cur_top, cur_bottom));
        merged
    }
}

// ============================================================================
// SubtitlesProvider trait
// ============================================================================

/// Cross-platform subtitle rendering provider interface.
pub trait SubtitlesProvider: Send + Sync {
    /// Load subtitle script data, optionally filtering to lines active at `time_ms`.
    fn load_subtitles(&mut self, file: &AssFile, time_ms: Option<i32>);

    /// Alpha-composite all subtitles active at `time_sec` onto `frame` (BGRA8).
    fn render(&self, frame: &mut VideoFrame, time_sec: f64);

    /// Compute tight pixel bounds and merged vertical bands at `time_sec` for a `width x height` frame.
    fn get_rendered_bounds(&self, time_sec: f64, width: u32, height: u32) -> RenderedBounds;

    /// Measure `(width, height, descent, extlead)` in script pixels for `text` rendered with `style`.
    ///
    /// Matches upstream Automation 4 `aegisub.text_extents` and overflow checker measurement.
    fn measure_text_extents(&self, style: &AssStyle, text: &str) -> (f64, f64, f64, f64);
}

// ============================================================================
// Internal script snapshot & font cache
// ============================================================================

#[derive(Debug, Clone)]
struct LoadedScript {
    play_res_x: i32,
    play_res_y: i32,
    wrap_style: i32,
    scaled_border_and_shadow: bool,
    styles: HashMap<String, AssStyle>,
    events: Vec<AssDialogue>,
}

impl Default for LoadedScript {
    fn default() -> Self {
        Self {
            play_res_x: 384,
            play_res_y: 288,
            wrap_style: 0,
            scaled_border_and_shadow: true,
            styles: HashMap::new(),
            events: Vec::new(),
        }
    }
}

/// Pure-Rust ASS subtitle renderer backed by fontdb, ab_glyph and tiny-skia.
/// Includes Noto Sans CJK SC for missing fonts and missing characters.
pub struct PureRustSubtitlesProvider {
    fonts: Arc<FontResolver>,
    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    native: Option<parking_lot::Mutex<native::Renderer>>,
    overlay: parking_lot::Mutex<Option<Arc<overlay::Window>>>,
    script: LoadedScript,
}

impl Default for PureRustSubtitlesProvider {
    fn default() -> Self {
        Self::new()
    }
}

impl PureRustSubtitlesProvider {
    /// Create a new provider initialized with system fonts.
    pub fn new() -> Self {
        let mut system_db = Database::new();
        system_db.load_system_fonts();
        #[cfg(target_os = "android")]
        if system_db.is_empty() {
            system_db.load_fonts_dir("/system/fonts");
            system_db.load_fonts_dir("/product/fonts");
        }
        Self {
            fonts: Arc::new(FontResolver::new(system_db)),
            #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
            native: None,
            overlay: Default::default(),
            script: LoadedScript::default(),
        }
    }

    /// Create an attachment + bundled font provider without scanning system font directories.
    pub fn without_system_fonts() -> Self {
        Self {
            fonts: Arc::new(FontResolver::new(Database::new())),
            #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
            native: None,
            overlay: Default::default(),
            script: LoadedScript::default(),
        }
    }

    /// Whether the desktop loader can resolve every required libass symbol.
    pub fn libass_available() -> bool {
        #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
        {
            native::available()
        }
        #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
        {
            false
        }
    }

    /// True only when a live libass renderer has accepted the current script.
    pub fn using_libass(&self) -> bool {
        #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
        {
            self.native.is_some()
        }
        #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
        {
            false
        }
    }

    /// Keep the pure renderer ready if a library, renderer or script fails to load.
    pub fn set_libass_enabled(&mut self, enabled: bool, file: &AssFile) -> bool {
        #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
        if enabled != self.using_libass() {
            self.native = None;
            if enabled {
                self.load_subtitles(file, None);
                self.native = native::Renderer::new(&self.fonts).and_then(|mut renderer| {
                    renderer
                        .reload(file, &self.script.events)
                        .then(|| parking_lot::Mutex::new(renderer))
                });
            }
            *self.overlay.get_mut() = None;
        }
        let _ = file;
        self.using_libass() == enabled
    }

    /// Share the current system, registered and attachment fonts with a text
    /// measurement client, without copying any subtitle events. Later font
    /// additions or script changes detach the resolver on write.
    pub fn measurement_snapshot(&self) -> Self {
        Self {
            fonts: Arc::clone(&self.fonts),
            #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
            native: None,
            overlay: Default::default(),
            script: LoadedScript::default(),
        }
    }

    /// Render the Styles dialog preview with the live document's fonts, sharing its
    /// glyph cache. The returned pixels are premultiplied RGBA in physical pixels.
    pub fn render_style_preview(
        &self,
        style: &AssStyle,
        text: &str,
        size: (u32, u32),
        pixels_per_point: f32,
    ) -> Option<Vec<u8>> {
        let (width, height) = size;
        let mut preview = self.measurement_snapshot();
        let mut centered = style.clone();
        centered.name = "Default".into();
        centered.margin = [0; 3];
        centered.alignment = 5;
        let mut line = AssDialogue::new();
        line.text = format!(r"{{\q2}}{text}");
        let evaluated = preview.evaluate_line(&line, &centered, 100.0, 5000.0, 1.0, 1.0);
        let lines = preview.layout_visual_lines(&evaluated.runs, f64::INFINITY, 2, 1.0, 1.0);
        let pad = 2.0 * (style.outline_w + style.shadow_w.abs() + 3.0);
        let w = lines.iter().map(|line| line.width).fold(0.0, f64::max) + pad;
        let h = lines.iter().map(|line| line.height).sum::<f64>() + pad;
        let (sin, cos) = style.angle.to_radians().sin_cos();
        // Use the normal script scale unless the sample would be clipped.
        let zoom = f64::from(pixels_per_point)
            .min(width as f64 / (w * cos.abs() + h * sin.abs()))
            .min(height as f64 / (h * cos.abs() + w * sin.abs()))
            .max(0.001);
        preview.script.play_res_x = (width as f64 / zoom).ceil() as i32;
        preview.script.play_res_y = (height as f64 / zoom).ceil() as i32;
        #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
        if let Some(native) = &self.native {
            let mut sample = AssFile::new();
            sample.load_default_with_resolution(
                false,
                Some((preview.script.play_res_x, preview.script.play_res_y)),
            );
            centered.update_data();
            sample.styles[0] = centered.clone();
            sample.events.push(line.clone());
            if let Some(image) = native.lock().preview(&sample, size) {
                return Some(image);
            }
        }
        preview.script.styles.insert("default".into(), centered);
        preview.script.events.push(line);
        preview
            .render_to_pixmap(0.1, width, height)
            .map(Pixmap::take)
    }

    /// Load raw TTF/OTF/TTC font bytes directly into this provider.
    pub fn load_font_data(&mut self, data: Vec<u8>) {
        #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
        if let Some(native) = &mut self.native {
            native.get_mut().register_font(&data);
        }
        Arc::make_mut(&mut self.fonts).add_font(data);
        *self.overlay.get_mut() = None;
    }

    /// Render all active lines at `time_sec` into a premultiplied RGBA8 `Pixmap`.
    fn render_to_pixmap(&self, time_sec: f64, width: u32, height: u32) -> Option<Pixmap> {
        if width == 0 || height == 0 {
            return None;
        }
        let time_ms = (time_sec * 1000.0 + 1e-6).floor() as i32;

        let (_, _, active) = self.event_window(time_ms);
        self.render_active(time_ms, width, height, &active)
    }

    fn render_active(
        &self,
        time_ms: i32,
        width: u32,
        height: u32,
        active: &[usize],
    ) -> Option<Pixmap> {
        if active.is_empty() {
            return None;
        }
        let mut canvas = Pixmap::new(width, height)?;
        let mut layer = None;
        let mut occupied = Vec::new();
        for &index in active {
            let ev = &self.script.events[index];
            if layer != Some(ev.layer) {
                occupied.clear();
                layer = Some(ev.layer);
            }
            self.render_dialogue_line(
                &mut canvas,
                ev,
                time_ms,
                self.script.wrap_style,
                &mut occupied,
            );
        }

        Some(canvas)
    }

    /// Used by the editor and grid without replacing the live video script.
    pub(crate) fn isolated_bounds(
        &self,
        line: &AssDialogue,
        time_ms: i32,
        resolution: (u32, u32),
        disable_wrap: bool,
    ) -> RenderedBounds {
        #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
        if let Some(native) = &self.native {
            if let Some(bounds) =
                native
                    .lock()
                    .bounds(time_ms, resolution, Some((line, disable_wrap)))
            {
                return bounds;
            }
        }
        let Some(mut canvas) = Pixmap::new(resolution.0, resolution.1) else {
            return RenderedBounds::default();
        };
        let wrap = if disable_wrap {
            2
        } else {
            self.script.wrap_style
        };
        self.render_dialogue_line(&mut canvas, line, time_ms, wrap, &mut Vec::new());
        compute_pixmap_bounds(&canvas)
    }

    fn render_dialogue_line(
        &self,
        canvas: &mut Pixmap,
        line: &AssDialogue,
        time_ms: i32,
        default_wrap: i32,
        occupied: &mut Vec<LineBox>,
    ) {
        let width = canvas.width();
        let height = canvas.height();
        let default_style = AssStyle::default();
        let base_style = self
            .script
            .styles
            .get(&line.style.to_ascii_lowercase())
            .unwrap_or(&default_style);

        let play_w = self.script.play_res_x.max(1) as f64;
        let play_h = self.script.play_res_y.max(1) as f64;
        let scale_x = width as f64 / play_w;
        let scale_y = height as f64 / play_h;

        let start_ms = line.start.ms();
        let end_ms = line.end.ms().max(start_ms + 1);
        let rel_ms = (time_ms - start_ms) as f64;
        let dur_ms = (end_ms - start_ms) as f64;

        let evaluated = self.evaluate_line(line, base_style, rel_ms, dur_ms, scale_x, scale_y);
        if evaluated.runs.is_empty() {
            return;
        }

        // Compute fade multiplier (0..=1).
        let fade_mul = evaluated.fade_multiplier(rel_ms, dur_ms);
        if fade_mul <= 0.0 {
            return;
        }

        // Build optional clip mask.
        let clip_mask = evaluated
            .clip
            .as_ref()
            .and_then(|c| build_clip_mask(c, width, height, scale_x, scale_y));

        // Layout runs into wrapped visual lines.
        let margin_l = if line.margin[0] != 0 {
            line.margin[0]
        } else {
            base_style.margin[0]
        } as f64
            * scale_x;
        let margin_r = if line.margin[1] != 0 {
            line.margin[1]
        } else {
            base_style.margin[1]
        } as f64
            * scale_x;
        let margin_v = if line.margin[2] != 0 {
            line.margin[2]
        } else {
            base_style.margin[2]
        } as f64
            * scale_y;

        let wrap_style = evaluated.wrap_style.unwrap_or(default_wrap);
        let max_line_width = if evaluated.pos.is_some() || wrap_style == 2 {
            f64::INFINITY
        } else {
            (width as f64 - margin_l - margin_r).max(1.0)
        };

        let visual_lines = self.layout_visual_lines(
            &evaluated.runs,
            max_line_width,
            wrap_style,
            scale_x,
            scale_y,
        );
        if visual_lines.is_empty() {
            return;
        }

        let total_height: f64 = visual_lines.iter().map(|vl| vl.height).sum();
        let max_visual_w: f64 = visual_lines
            .iter()
            .map(|vl| vl.width)
            .fold(0.0_f64, f64::max);

        let alignment = evaluated.alignment;
        let h_align = (alignment - 1) % 3; // 0 = left, 1 = center, 2 = right
        let v_align = (alignment - 1) / 3; // 0 = bottom, 1 = middle, 2 = top

        // Anchor point in video coordinates.
        let (anchor_x, mut anchor_y) = if let Some((px, py)) = evaluated.pos {
            (px * scale_x, py * scale_y)
        } else {
            let ax = match h_align {
                0 => margin_l,
                1 => margin_l + (width as f64 - margin_l - margin_r) * 0.5,
                _ => width as f64 - margin_r,
            };
            let ay = match v_align {
                0 => height as f64 - margin_v,
                1 => height as f64 * 0.5,
                _ => margin_v,
            };
            (ax, ay)
        };

        let mut block_top = match v_align {
            0 => anchor_y - total_height,
            1 => anchor_y - total_height * 0.5,
            _ => anchor_y,
        };

        // Explicit positions and animation origins are author-controlled.
        // Other simultaneously active lines in one layer stack independently
        // of explicitly positioned signs and of other layers.
        if evaluated.pos.is_none() && evaluated.org.is_none() && max_visual_w > 0.0 {
            let left = match h_align {
                0 => anchor_x,
                1 => anchor_x - max_visual_w * 0.5,
                _ => anchor_x - max_visual_w,
            };
            let mut area = LineBox {
                left,
                top: block_top,
                width: max_visual_w,
                height: total_height,
            };
            for _ in 0..occupied.len() {
                let Some(other) = occupied.iter().find(|other| area.intersects(other)) else {
                    break;
                };
                area.top = if v_align == 0 {
                    other.top - area.height
                } else {
                    other.top + other.height
                };
            }
            anchor_y += area.top - block_top;
            block_top = area.top;
            occupied.push(area);
        }

        let (org_x, org_y) = match evaluated.org {
            Some((ox, oy)) => (ox * scale_x, oy * scale_y),
            None => (anchor_x, anchor_y),
        };

        // Determine if we need a line-local pixmap (for blur/be or clean compositing).
        let blur = evaluated
            .runs
            .iter()
            .map(|r| r.state().blur)
            .fold(0.0_f64, f64::max)
            * scale_y;
        let be = evaluated
            .runs
            .iter()
            .map(|r| r.state().be)
            .max()
            .unwrap_or(0) as usize;
        let needs_filter = blur > 0.05 || be > 0;
        let filter_border = needs_filter
            && base_style.borderstyle == 1
            && evaluated
                .runs
                .iter()
                .all(|run| run.state().xbord.max(run.state().ybord) > 0.05);
        let needs_layer = needs_filter || clip_mask.is_some();
        let mut line_pixmap_storage = if needs_layer {
            Pixmap::new(width, height)
        } else {
            None
        };

        {
            let target: &mut Pixmap = line_pixmap_storage.as_mut().unwrap_or(canvas);

            let border_scale_x = if self.script.scaled_border_and_shadow {
                scale_x
            } else {
                1.0
            };
            let border_scale_y = if self.script.scaled_border_and_shadow {
                scale_y
            } else {
                1.0
            };

            // Render opaque box (BorderStyle 3 or 4) if applicable.
            if (base_style.borderstyle == 3 || base_style.borderstyle == 4) && max_visual_w > 0.0 {
                let first_state = evaluated.runs[0].state();
                let pad_x = first_state.xbord * border_scale_x;
                let pad_y = first_state.ybord * border_scale_y;
                let box_left = match h_align {
                    0 => anchor_x,
                    1 => anchor_x - max_visual_w * 0.5,
                    _ => anchor_x - max_visual_w,
                } - pad_x;
                let box_top = block_top - pad_y;
                let box_w = max_visual_w + pad_x * 2.0;
                let box_h = total_height + pad_y * 2.0;

                let transform = build_line_transform(first_state, org_x, org_y);

                if base_style.borderstyle == 3
                    && (first_state.xshad.abs() > 0.01 || first_state.yshad.abs() > 0.01)
                {
                    let sx = first_state.xshad * border_scale_x;
                    let sy = first_state.yshad * border_scale_y;
                    if let Some(rect) = Rect::from_xywh(
                        (box_left + sx) as f32,
                        (box_top + sy) as f32,
                        box_w.max(0.1) as f32,
                        box_h.max(0.1) as f32,
                    ) {
                        let mut paint = Paint::default();
                        paint.set_color(ass_color_to_skia(first_state.shadow, fade_mul));
                        paint.anti_alias = true;
                        target.fill_rect(rect, &paint, transform, None);
                    }
                }

                if let Some(rect) = Rect::from_xywh(
                    box_left as f32,
                    box_top as f32,
                    box_w.max(0.1) as f32,
                    box_h.max(0.1) as f32,
                ) {
                    let box_color = if base_style.borderstyle == 3 {
                        first_state.outline
                    } else {
                        first_state.shadow
                    };
                    let mut paint = Paint::default();
                    paint.set_color(ass_color_to_skia(box_color, fade_mul));
                    paint.anti_alias = true;
                    target.fill_rect(rect, &paint, transform, None);
                }
            }

            // Draw visual lines in 3 passes (shadow -> outline -> fill + decorations) so shadows/outlines
            // never overlap adjacent glyph fills on the same line.
            let mut placed_items: Vec<PlacedItem> = Vec::new();
            let mut cursor_y = block_top;

            for vl in &visual_lines {
                let line_left = match h_align {
                    0 => anchor_x,
                    1 => anchor_x - vl.width * 0.5,
                    _ => anchor_x - vl.width,
                };
                let baseline_y = cursor_y + vl.ascent;
                let mut cursor_x = line_left;

                for item in &vl.items {
                    match item {
                        LayoutItem::Glyph { glyph, state, .. } => {
                            placed_items.push(PlacedItem {
                                path: glyph.path(state, cursor_x, baseline_y),
                                x: cursor_x,
                                baseline_y,
                                width: glyph.advance,
                                ascent: glyph.ascent,
                                descent: glyph.descent,
                                state: state.clone(),
                                transform: build_line_transform(state, org_x, org_y),
                                karaoke_fill_frac: state.karaoke_fill_frac,
                                bold_stroke: glyph.bold_stroke(state),
                                is_drawing: false,
                            });
                            cursor_x += glyph.advance;
                        }
                        LayoutItem::Drawing {
                            path,
                            width: dw,
                            height: dh,
                            state,
                        } => {
                            let pbo_y = state.pbo * scale_y;
                            let local_x = cursor_x as f32;
                            let local_y = (cursor_y + pbo_y) as f32;
                            let shifted = path.as_ref().and_then(|p| {
                                p.clone()
                                    .transform(Transform::from_translate(local_x, local_y))
                            });
                            let transform = build_line_transform(state, org_x, org_y);
                            placed_items.push(PlacedItem {
                                path: shifted,
                                x: cursor_x,
                                baseline_y: cursor_y + *dh,
                                width: *dw,
                                ascent: *dh,
                                descent: 0.0,
                                state: state.clone(),
                                transform,
                                karaoke_fill_frac: state.karaoke_fill_frac,
                                bold_stroke: 0.0,
                                is_drawing: true,
                            });
                            cursor_x += *dw;
                        }
                    }
                }
                cursor_y += vl.height;
            }

            for item in &mut placed_items {
                if item.state.frx.abs() > 1e-4 || item.state.fry.abs() > 1e-4 {
                    item.path = item.path.take().and_then(|path| {
                        effects::project(path, &item.state, item.transform, (org_x, org_y), scale_y)
                    });
                    item.transform = Transform::identity();
                }
            }

            // Pass 1: Drop shadows
            if base_style.borderstyle != 3 {
                for item in &placed_items {
                    let Some(ref path) = item.path else { continue };
                    let sx = item.state.xshad * border_scale_x;
                    let sy = item.state.yshad * border_scale_y;
                    if sx.abs() <= 0.01 && sy.abs() <= 0.01 {
                        continue;
                    }
                    let shadow_color = ass_color_to_skia(item.state.shadow, fade_mul);
                    if shadow_color.alpha() <= 0.0 {
                        continue;
                    }
                    let mut paint = Paint::default();
                    paint.set_color(shadow_color);
                    paint.anti_alias = true;
                    let shad_tf = item
                        .transform
                        .post_concat(Transform::from_translate(sx as f32, sy as f32));

                    if base_style.borderstyle == 1 && !item.state.karaoke_hide_outline {
                        item.outline(
                            target,
                            path,
                            &paint,
                            shad_tf,
                            (border_scale_x, border_scale_y),
                        );
                    }
                    target.fill_path(path, &paint, FillRule::Winding, shad_tf, None);
                }
            }

            // Pass 2: Outlines (BorderStyle == 1)
            if base_style.borderstyle == 1 {
                for item in &placed_items {
                    let Some(ref path) = item.path else { continue };
                    if item.state.karaoke_hide_outline {
                        continue;
                    }
                    let outline_color = ass_color_to_skia(item.state.outline, fade_mul);
                    if outline_color.alpha() <= 0.0 {
                        continue;
                    }
                    let mut paint = Paint::default();
                    paint.set_color(outline_color);
                    paint.anti_alias = true;
                    item.outline(
                        target,
                        path,
                        &paint,
                        item.transform,
                        (border_scale_x, border_scale_y),
                    );
                }
            }

            // When a border exists ASS blurs the border/shadow layer only.
            // Preserve the sharp body of each character on top of it.
            if filter_border {
                effects::filter(target, blur, be);
            }

            // Pass 3: \kf and \K sweep across the whole active syllable, even
            // when changes to font or colour split it into several text runs.
            let mut total = 0.0;
            let mut fraction = 0.0;
            for item in &placed_items {
                if item.sweeping() {
                    total += item.width;
                    fraction = item.karaoke_fill_frac;
                }
            }
            let mut remaining = total * fraction;
            for item in &placed_items {
                let mut amount = item.karaoke_fill_frac;
                if item.sweeping() && item.width > 0.0 {
                    amount = (remaining / item.width).clamp(0.0, 1.0);
                    remaining -= item.width;
                }
                let primary = ass_color_to_skia(item.state.primary, fade_mul);
                let secondary = ass_color_to_skia(item.state.secondary, fade_mul);
                let mut paint = Paint::default();
                paint.anti_alias = true;
                if amount >= 1.0 {
                    paint.set_color(primary);
                } else if amount <= 0.0 {
                    paint.set_color(secondary);
                } else {
                    // A one-pixel transition gives a moving edge within the glyph.
                    let edge = (item.x + item.width * amount) as f32;
                    let Some(shader) = LinearGradient::new(
                        Point::from_xy(edge - 0.5, 0.0),
                        Point::from_xy(edge + 0.5, 0.0),
                        vec![
                            GradientStop::new(0.0, primary),
                            GradientStop::new(1.0, secondary),
                        ],
                        SpreadMode::Pad,
                        Transform::identity(),
                    ) else {
                        continue;
                    };
                    paint.shader = shader;
                }
                if let Some(ref path) = item.path {
                    if item.bold_stroke > 0.0 {
                        let stroke = Stroke {
                            width: item.bold_stroke,
                            line_join: LineJoin::Round,
                            ..Default::default()
                        };
                        target.stroke_path(path, &paint, &stroke, item.transform, None);
                    }
                    target.fill_path(path, &paint, FillRule::Winding, item.transform, None);
                }

                if !item.is_drawing && item.width > 0.0 {
                    let thickness = (item.ascent * 0.07).max(1.0) as f32;
                    if item.state.underline {
                        let uy = (item.baseline_y + item.descent * 0.25) as f32;
                        if let Some(rect) =
                            Rect::from_xywh(item.x as f32, uy, item.width as f32, thickness)
                        {
                            target.fill_rect(rect, &paint, item.transform, None);
                        }
                    }
                    if item.state.strikeout {
                        let sy = (item.baseline_y - item.ascent * 0.35) as f32;
                        if let Some(rect) =
                            Rect::from_xywh(item.x as f32, sy, item.width as f32, thickness)
                        {
                            target.fill_rect(rect, &paint, item.transform, None);
                        }
                    }
                }
            }
        }

        // Apply optional blur and composite line layer onto main canvas with clip mask.
        if let Some(mut layer) = line_pixmap_storage {
            if needs_filter && !filter_border {
                effects::filter(&mut layer, blur, be);
            }
            let paint = PixmapPaint {
                opacity: 1.0,
                blend_mode: BlendMode::SourceOver,
                quality: tiny_skia::FilterQuality::Nearest,
            };
            canvas.draw_pixmap(
                0,
                0,
                layer.as_ref(),
                &paint,
                Transform::identity(),
                clip_mask.as_ref(),
            );
        }
    }

    fn evaluate_line(
        &self,
        line: &AssDialogue,
        base_style: &AssStyle,
        rel_ms: f64,
        dur_ms: f64,
        _scale_x: f64,
        _scale_y: f64,
    ) -> EvaluatedLine {
        let base_state = RunState::from_style(base_style);
        let mut state = base_state.clone();
        let mut eval = EvaluatedLine {
            alignment: base_style.alignment,
            pos: None,
            org: None,
            wrap_style: None,
            fad: None,
            fade: None,
            clip: None,
            runs: Vec::new(),
        };

        let mut karaoke_cursor_ms = 0.0_f64;

        for block in line.parse_tags() {
            match block {
                AssDialogueBlock::Override(ovr) => {
                    for tag in &ovr.tags {
                        self.apply_override_tag(
                            tag,
                            &mut state,
                            &base_state,
                            &mut eval,
                            rel_ms,
                            dur_ms,
                            &mut karaoke_cursor_ms,
                            1.0,
                        );
                    }
                }
                AssDialogueBlock::Plain(text) => {
                    if !text.is_empty() {
                        eval.runs.push(EvaluatedRun::Text {
                            text,
                            state: state.clone(),
                        });
                    }
                }
                AssDialogueBlock::Drawing { text, scale } => {
                    if !text.is_empty() && scale > 0 {
                        eval.runs.push(EvaluatedRun::Drawing {
                            commands: text,
                            scale: scale as u32,
                            state: state.clone(),
                        });
                    }
                }
                AssDialogueBlock::Comment(_) => {}
            }
        }

        eval
    }

    #[allow(clippy::too_many_arguments)]
    fn apply_override_tag(
        &self,
        tag: &AssOverrideTag,
        state: &mut RunState,
        base: &RunState,
        eval: &mut EvaluatedLine,
        rel_ms: f64,
        dur_ms: f64,
        karaoke_cursor_ms: &mut f64,
        interp: f64,
    ) {
        if !tag.is_valid() {
            return;
        }
        let lerp = |a: f64, b: f64| a + (b - a) * interp;
        let lerp_u8 = |a: u8, b: u8| {
            (a as f64 + (b as f64 - a as f64) * interp)
                .round()
                .clamp(0.0, 255.0) as u8
        };
        let lerp_rgb = |cur: Color, target: Color| Color {
            r: lerp_u8(cur.r, target.r),
            g: lerp_u8(cur.g, target.g),
            b: lerp_u8(cur.b, target.b),
            a: cur.a,
        };

        match tag.name.as_str() {
            "\\pos" if eval.pos.is_none() && tag.params.len() >= 2 => {
                if !tag.params[0].omitted && !tag.params[1].omitted {
                    eval.pos = Some((tag.params[0].get_float(0.0), tag.params[1].get_float(0.0)));
                }
            }
            "\\move" if eval.pos.is_none() && tag.params.len() >= 4 => {
                if !tag.params[0].omitted && !tag.params[3].omitted {
                    let x1 = tag.params[0].get_float(0.0);
                    let y1 = tag.params[1].get_float(0.0);
                    let x2 = tag.params[2].get_float(x1);
                    let y2 = tag.params[3].get_float(y1);
                    let (t1, t2) = if tag.params.len() >= 6
                        && !tag.params[4].omitted
                        && !tag.params[5].omitted
                    {
                        let a = tag.params[4].get_float(0.0);
                        let b = tag.params[5].get_float(dur_ms);
                        if a == 0.0 && b == 0.0 {
                            (0.0, dur_ms)
                        } else {
                            (a, b)
                        }
                    } else {
                        (0.0, dur_ms)
                    };
                    let u = if rel_ms <= t1 {
                        0.0
                    } else if rel_ms >= t2 || t2 <= t1 {
                        1.0
                    } else {
                        ((rel_ms - t1) / (t2 - t1)).clamp(0.0, 1.0)
                    };
                    eval.pos = Some((x1 + (x2 - x1) * u, y1 + (y2 - y1) * u));
                }
            }
            "\\org" if eval.org.is_none() && tag.params.len() >= 2 => {
                if !tag.params[0].omitted && !tag.params[1].omitted {
                    eval.org = Some((tag.params[0].get_float(0.0), tag.params[1].get_float(0.0)));
                }
            }
            "\\an" => {
                let a = tag.params[0].get_int(eval.alignment);
                if (1..=9).contains(&a) {
                    eval.alignment = a;
                }
            }
            "\\a" => {
                let ssa = tag.params[0].get_int(AssStyle::ass_to_ssa_alignment(eval.alignment));
                let a = AssStyle::ssa_to_ass_alignment(ssa);
                if (1..=9).contains(&a) {
                    eval.alignment = a;
                }
            }
            "\\q" => {
                let q = tag.params[0].get_int(self.script.wrap_style);
                if (0..=3).contains(&q) {
                    eval.wrap_style = Some(q);
                }
            }
            "\\fn" => {
                let name = tag.params[0].get_str().unwrap_or_default();
                let trimmed = name.trim();
                if trimmed.is_empty() || trimmed == "0" {
                    state.font = base.font.clone();
                } else {
                    state.font = trimmed.to_string();
                }
            }
            "\\fs" => {
                let target = tag.params[0].get_float(base.fontsize).max(1.0);
                state.fontsize = lerp(state.fontsize, target).max(1.0);
            }
            "\\fs+" => {
                let delta = tag.params[0].get_float(0.0);
                state.fontsize = (state.fontsize + delta * interp).max(1.0);
            }
            "\\fs-" => {
                let delta = tag.params[0].get_float(0.0);
                state.fontsize = (state.fontsize - delta * interp).max(1.0);
            }
            "\\fscx" => {
                let target = tag.params[0].get_float(base.scalex).max(0.0);
                state.scalex = lerp(state.scalex, target).max(0.0);
            }
            "\\fscy" => {
                let target = tag.params[0].get_float(base.scaley).max(0.0);
                state.scaley = lerp(state.scaley, target).max(0.0);
            }
            "\\fsp" => {
                let target = tag.params[0].get_float(base.spacing);
                state.spacing = lerp(state.spacing, target);
            }
            "\\frz" | "\\fr" => {
                let target = tag.params[0].get_float(base.frz);
                state.frz = lerp(state.frz, target);
            }
            "\\frx" => {
                let target = tag.params[0].get_float(base.frx);
                state.frx = lerp(state.frx, target);
            }
            "\\fry" => {
                let target = tag.params[0].get_float(base.fry);
                state.fry = lerp(state.fry, target);
            }
            "\\fax" => {
                let target = tag.params[0].get_float(base.fax);
                state.fax = lerp(state.fax, target);
            }
            "\\fay" => {
                let target = tag.params[0].get_float(base.fay);
                state.fay = lerp(state.fay, target);
            }
            "\\b" => {
                if tag.params[0].omitted {
                    state.bold = base.bold;
                } else {
                    let v = tag.params[0].get_int(0);
                    state.bold = v == 1 || v >= 600;
                }
            }
            "\\i" => {
                state.italic = tag.params[0].get_bool(base.italic);
            }
            "\\u" => {
                state.underline = tag.params[0].get_bool(base.underline);
            }
            "\\s" => {
                state.strikeout = tag.params[0].get_bool(base.strikeout);
            }
            "\\bord" => {
                let target = tag.params[0].get_float(base.xbord).max(0.0);
                state.xbord = lerp(state.xbord, target).max(0.0);
                state.ybord = lerp(state.ybord, target).max(0.0);
            }
            "\\xbord" => {
                let target = tag.params[0].get_float(base.xbord).max(0.0);
                state.xbord = lerp(state.xbord, target).max(0.0);
            }
            "\\ybord" => {
                let target = tag.params[0].get_float(base.ybord).max(0.0);
                state.ybord = lerp(state.ybord, target).max(0.0);
            }
            "\\shad" => {
                let target = tag.params[0].get_float(base.xshad);
                state.xshad = lerp(state.xshad, target);
                state.yshad = lerp(state.yshad, target);
            }
            "\\xshad" => {
                let target = tag.params[0].get_float(base.xshad);
                state.xshad = lerp(state.xshad, target);
            }
            "\\yshad" => {
                let target = tag.params[0].get_float(base.yshad);
                state.yshad = lerp(state.yshad, target);
            }
            "\\blur" => {
                let target = tag.params[0].get_float(0.0).max(0.0);
                state.blur = lerp(state.blur, target).max(0.0);
            }
            "\\be" => {
                let target = tag.params[0].get_int(0).max(0) as f64;
                state.be = lerp(state.be as f64, target).round().max(0.0) as i32;
            }
            "\\alpha" => {
                let target = if tag.params[0].omitted {
                    base.primary.a
                } else {
                    parse_alpha_hex(&tag.params[0].get_str().unwrap_or_default()) as u8
                };
                state.primary.a = lerp_u8(state.primary.a, target);
                state.secondary.a = lerp_u8(state.secondary.a, target);
                state.outline.a = lerp_u8(state.outline.a, target);
                state.shadow.a = lerp_u8(state.shadow.a, target);
            }
            "\\1a" => {
                let target = if tag.params[0].omitted {
                    base.primary.a
                } else {
                    parse_alpha_hex(&tag.params[0].get_str().unwrap_or_default()) as u8
                };
                state.primary.a = lerp_u8(state.primary.a, target);
            }
            "\\2a" => {
                let target = if tag.params[0].omitted {
                    base.secondary.a
                } else {
                    parse_alpha_hex(&tag.params[0].get_str().unwrap_or_default()) as u8
                };
                state.secondary.a = lerp_u8(state.secondary.a, target);
            }
            "\\3a" => {
                let target = if tag.params[0].omitted {
                    base.outline.a
                } else {
                    parse_alpha_hex(&tag.params[0].get_str().unwrap_or_default()) as u8
                };
                state.outline.a = lerp_u8(state.outline.a, target);
            }
            "\\4a" => {
                let target = if tag.params[0].omitted {
                    base.shadow.a
                } else {
                    parse_alpha_hex(&tag.params[0].get_str().unwrap_or_default()) as u8
                };
                state.shadow.a = lerp_u8(state.shadow.a, target);
            }
            "\\c" | "\\1c" => {
                let target = if tag.params[0].omitted {
                    base.primary
                } else {
                    tag.params[0].get_color(base.primary)
                };
                state.primary = lerp_rgb(state.primary, target);
            }
            "\\2c" => {
                let target = if tag.params[0].omitted {
                    base.secondary
                } else {
                    tag.params[0].get_color(base.secondary)
                };
                state.secondary = lerp_rgb(state.secondary, target);
            }
            "\\3c" => {
                let target = if tag.params[0].omitted {
                    base.outline
                } else {
                    tag.params[0].get_color(base.outline)
                };
                state.outline = lerp_rgb(state.outline, target);
            }
            "\\4c" => {
                let target = if tag.params[0].omitted {
                    base.shadow
                } else {
                    tag.params[0].get_color(base.shadow)
                };
                state.shadow = lerp_rgb(state.shadow, target);
            }
            "\\fad" if tag.params.len() >= 2 => {
                let t1 = tag.params[0].get_float(0.0).max(0.0);
                let t2 = tag.params[1].get_float(0.0).max(0.0);
                eval.fad = Some((t1, t2));
            }
            "\\fade" if tag.params.len() >= 7 => {
                eval.fade = Some(FadeComplex {
                    a1: tag.params[0].get_int(0).clamp(0, 255) as f64,
                    a2: tag.params[1].get_int(0).clamp(0, 255) as f64,
                    a3: tag.params[2].get_int(0).clamp(0, 255) as f64,
                    t1: tag.params[3].get_float(0.0),
                    t2: tag.params[4].get_float(0.0),
                    t3: tag.params[5].get_float(0.0),
                    t4: tag.params[6].get_float(0.0),
                });
            }
            "\\k" | "\\kf" | "\\K" | "\\ko" => {
                let syl_dur = (tag.params[0].get_int(0).max(0) as f64) * 10.0;
                let syl_start = *karaoke_cursor_ms;
                let syl_end = syl_start + syl_dur;
                *karaoke_cursor_ms = syl_end;

                state.karaoke_hide_outline = false;
                if rel_ms >= syl_end {
                    state.karaoke_fill_frac = 1.0;
                } else if rel_ms < syl_start {
                    state.karaoke_fill_frac = 0.0;
                    if tag.name == "\\ko" {
                        state.karaoke_hide_outline = true;
                    }
                } else if tag.name == "\\kf" || tag.name == "\\K" {
                    state.karaoke_fill_frac = if syl_dur > 0.0 {
                        ((rel_ms - syl_start) / syl_dur).clamp(0.0, 1.0)
                    } else {
                        1.0
                    };
                } else {
                    // \k and \ko highlight immediately at syl_start
                    state.karaoke_fill_frac = 1.0;
                }
            }
            "\\pbo" => {
                state.pbo = tag.params[0].get_float(0.0);
            }
            "\\clip" | "\\iclip" => {
                let inverted = tag.name == "\\iclip";
                if tag.params.len() == 4 && !tag.params[0].omitted && !tag.params[3].omitted {
                    let x1 = tag.params[0].get_float(0.0);
                    let y1 = tag.params[1].get_float(0.0);
                    let x2 = tag.params[2].get_float(0.0);
                    let y2 = tag.params[3].get_float(0.0);
                    if interp < 1.0 {
                        if let Some(ClipSpec::Rect {
                            x1: ox1,
                            y1: oy1,
                            x2: ox2,
                            y2: oy2,
                            ..
                        }) = eval.clip
                        {
                            eval.clip = Some(ClipSpec::Rect {
                                x1: lerp(ox1, x1),
                                y1: lerp(oy1, y1),
                                x2: lerp(ox2, x2),
                                y2: lerp(oy2, y2),
                                inverted,
                            });
                            return;
                        }
                    }
                    eval.clip = Some(ClipSpec::Rect {
                        x1,
                        y1,
                        x2,
                        y2,
                        inverted,
                    });
                } else if tag.params.len() == 2 && !tag.params[1].omitted {
                    let scale = if tag.params[0].omitted {
                        1
                    } else {
                        tag.params[0].get_int(1).max(1) as u32
                    };
                    let commands = tag.params[1].get_str().unwrap_or_default();
                    eval.clip = Some(ClipSpec::Vector {
                        scale,
                        commands,
                        inverted,
                    });
                }
            }
            "\\r" => {
                let name = tag.params[0].get_str().unwrap_or_default();
                let trimmed = name.trim();
                if trimmed.is_empty() {
                    *state = base.clone();
                } else if let Some(s) = self.script.styles.get(&trimmed.to_ascii_lowercase()) {
                    *state = RunState::from_style(s);
                } else {
                    *state = base.clone();
                }
            }
            "\\t" if tag.params.len() >= 4 => {
                let t1 = if !tag.params[0].omitted {
                    tag.params[0].get_float(0.0)
                } else {
                    0.0
                };
                let t2 = if !tag.params[1].omitted {
                    tag.params[1].get_float(dur_ms)
                } else {
                    dur_ms
                };
                let accel = if !tag.params[2].omitted {
                    tag.params[2].get_float(1.0).max(0.001)
                } else {
                    1.0
                };

                let u = if rel_ms <= t1 {
                    0.0
                } else if rel_ms >= t2 || t2 <= t1 {
                    1.0
                } else {
                    ((rel_ms - t1) / (t2 - t1)).clamp(0.0, 1.0).powf(accel)
                };

                if u > 0.0 {
                    if let Some(nested) = tag.params[3].get_block() {
                        for subtag in &nested.tags {
                            self.apply_override_tag(
                                subtag,
                                state,
                                base,
                                eval,
                                rel_ms,
                                dur_ms,
                                karaoke_cursor_ms,
                                u * interp,
                            );
                        }
                    }
                }
            }
            _ => {}
        }
    }

    fn layout_visual_lines(
        &self,
        runs: &[EvaluatedRun],
        max_line_width: f64,
        wrap_style: i32,
        scale_x: f64,
        scale_y: f64,
    ) -> Vec<VisualLine> {
        // Step 1: Split into hard lines on \N (and \n when WrapStyle == 2).
        let mut hard_lines: Vec<Vec<LayoutItem>> = vec![Vec::new()];

        for run in runs {
            match run {
                EvaluatedRun::Text { text, state } => {
                    let face = self.fonts.resolve(state);
                    let mut chars = text.chars().peekable();
                    while let Some(mut ch) = chars.next() {
                        if ch == '\\' {
                            match chars.peek().copied() {
                                Some(next @ ('N' | 'n')) if next == 'N' || wrap_style == 2 => {
                                    chars.next();
                                    hard_lines.push(Vec::new());
                                    continue;
                                }
                                Some('n') => {
                                    chars.next();
                                    ch = ' ';
                                }
                                Some('h') => {
                                    chars.next();
                                    ch = '\u{a0}';
                                }
                                _ => {}
                            }
                        }
                        hard_lines.last_mut().unwrap().push(LayoutItem::Glyph {
                            ch,
                            glyph: face.glyph(ch, state, scale_x, scale_y),
                            state: state.clone(),
                        });
                    }
                }
                EvaluatedRun::Drawing {
                    commands,
                    scale,
                    state,
                } => {
                    let sx = scale_x * state.scalex / 100.0;
                    let sy = scale_y * state.scaley / 100.0;
                    let path = parse_ass_drawing(commands, *scale, sx, sy);
                    let (dw, dh) = path
                        .as_ref()
                        .map(|p| {
                            let b = p.bounds();
                            (b.right().max(0.0) as f64, b.bottom().max(0.0) as f64)
                        })
                        .unwrap_or((0.0, 0.0));
                    hard_lines.last_mut().unwrap().push(LayoutItem::Drawing {
                        path,
                        width: dw,
                        height: dh,
                        state: state.clone(),
                    });
                }
            }
        }

        // Step 2: Apply automatic line wrapping to each hard line if it exceeds max_line_width.
        let mut visual_lines = Vec::new();
        for items in hard_lines {
            if !max_line_width.is_finite() || items.is_empty() {
                visual_lines.push(VisualLine::from_items(items));
                continue;
            }

            let total_w: f64 = items.iter().map(LayoutItem::width).sum();
            if total_w <= max_line_width {
                visual_lines.push(VisualLine::from_items(items));
                continue;
            }

            // Determine effective target wrap width for WrapStyle 0 (top wider) / 3 (bottom wider) vs 1 (greedy)
            let effective_max = if wrap_style == 0 || wrap_style == 3 {
                let num_lines = (total_w / max_line_width).ceil().max(2.0);
                let balanced = total_w / num_lines;
                if wrap_style == 0 {
                    (balanced * 1.05).min(max_line_width)
                } else {
                    (balanced * 0.95).min(max_line_width)
                }
            } else {
                max_line_width
            };

            let mut current: Vec<LayoutItem> = Vec::new();
            let mut current_w = 0.0_f64;
            let mut last_space_idx: Option<usize> = None;

            for item in items {
                let iw = item.width();
                let is_space = matches!(item, LayoutItem::Glyph { ch: ' ', .. });

                if !current.is_empty() && current_w + iw > effective_max {
                    if let Some(sp_idx) = last_space_idx {
                        let tail = current.split_off(sp_idx + 1);
                        // Drop trailing space on wrapped line
                        if matches!(current.last(), Some(LayoutItem::Glyph { ch: ' ', .. })) {
                            current.pop();
                        }
                        visual_lines.push(VisualLine::from_items(current));
                        current = tail;
                        current_w = current.iter().map(LayoutItem::width).sum();
                        last_space_idx = current
                            .iter()
                            .rposition(|it| matches!(it, LayoutItem::Glyph { ch: ' ', .. }));
                    } else {
                        // Force break inside long unbroken run / CJK string
                        visual_lines.push(VisualLine::from_items(current));
                        current = Vec::new();
                        current_w = 0.0;
                        last_space_idx = None;
                    }
                }

                if is_space && current.is_empty() {
                    continue;
                }
                if is_space {
                    last_space_idx = Some(current.len());
                }
                current_w += iw;
                current.push(item);
            }

            if !current.is_empty() {
                visual_lines.push(VisualLine::from_items(current));
            }
        }

        visual_lines
    }
}

impl SubtitlesProvider for PureRustSubtitlesProvider {
    fn load_subtitles(&mut self, file: &AssFile, time_ms: Option<i32>) {
        let (play_res_x, play_res_y) = file.get_resolution();
        let wrap_style = file.get_script_info_as_int("WrapStyle").clamp(0, 3);
        let scaled_str = file.get_script_info("ScaledBorderAndShadow").trim();
        let scaled_border_and_shadow =
            !(scaled_str.eq_ignore_ascii_case("no") || scaled_str == "0");

        let mut styles = HashMap::with_capacity(file.styles.len());
        for s in &file.styles {
            styles.insert(s.name.to_ascii_lowercase(), s.clone());
        }

        let events: Vec<AssDialogue> = match time_ms {
            Some(t) => file
                .events
                .iter()
                .filter(|ev| !ev.comment && t >= ev.start.ms() && t < ev.end.ms())
                .cloned()
                .collect(),
            None => file
                .events
                .iter()
                .filter(|ev| !ev.comment)
                .cloned()
                .collect(),
        };

        let _fonts_changed = FontResolver::sync(&mut self.fonts, &file.attachments);
        #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
        if let Some(renderer) = self.native.take() {
            // New fonts require a fresh library and renderer; ordinary edits
            // replace just the track, keeping fontconfig and glyph caches hot.
            let renderer = if _fonts_changed {
                native::Renderer::new(&self.fonts)
            } else {
                Some(renderer.into_inner())
            };
            self.native = renderer.and_then(|mut renderer| {
                renderer
                    .reload(file, &events)
                    .then(|| parking_lot::Mutex::new(renderer))
            });
        }
        *self.overlay.get_mut() = None;

        self.script = LoadedScript {
            play_res_x,
            play_res_y,
            wrap_style,
            scaled_border_and_shadow,
            styles,
            events,
        };
    }

    fn render(&self, frame: &mut VideoFrame, time_sec: f64) {
        if frame.is_empty() {
            return;
        }
        let time_ms = (time_sec * 1000.0 + 1e-6).floor() as i32;
        #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
        if let Some(native) = &self.native {
            native.lock().render(frame, time_ms);
            return;
        }
        self.blend_at(frame, time_ms);
    }

    fn get_rendered_bounds(&self, time_sec: f64, width: u32, height: u32) -> RenderedBounds {
        #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
        if let Some(native) = &self.native {
            let time_ms = (time_sec * 1000.0 + 1e-6).floor() as i32;
            if let Some(bounds) = native.lock().bounds(time_ms, (width, height), None) {
                return bounds;
            }
        }
        let Some(pixmap) = self.render_to_pixmap(time_sec, width, height) else {
            return RenderedBounds::default();
        };

        compute_pixmap_bounds(&pixmap)
    }

    fn measure_text_extents(&self, style: &AssStyle, text: &str) -> (f64, f64, f64, f64) {
        let state = RunState::from_style(style);
        let face = self.fonts.resolve(&state);
        let mut width = 0.0;
        let mut ascent = 0.0_f64;
        let mut descent = 0.0_f64;
        let mut line_gap = 0.0_f64;
        for ch in text.chars() {
            let g = face.glyph(ch, &state, 1.0, 1.0);
            width += g.advance;
            ascent = ascent.max(g.ascent);
            descent = descent.max(g.descent);
            line_gap = line_gap.max(g.line_gap);
        }
        if !text.is_empty() {
            width -= state.spacing * state.scalex / 100.0;
        }
        (width, ascent + descent, descent, line_gap)
    }
}

// ============================================================================
// Helper types & functions for layout, ASS drawings, clip masks, blur, bounds
// ============================================================================

#[derive(Debug, Clone)]
struct RunState {
    font: String,
    fontsize: f64,
    primary: Color,
    secondary: Color,
    outline: Color,
    shadow: Color,
    bold: bool,
    italic: bool,
    underline: bool,
    strikeout: bool,
    scalex: f64,
    scaley: f64,
    spacing: f64,
    frz: f64,
    frx: f64,
    fry: f64,
    fax: f64,
    fay: f64,
    xbord: f64,
    ybord: f64,
    xshad: f64,
    yshad: f64,
    blur: f64,
    be: i32,
    pbo: f64,
    karaoke_fill_frac: f64,
    karaoke_hide_outline: bool,
}

impl RunState {
    fn from_style(style: &AssStyle) -> Self {
        Self {
            font: style.font.clone(),
            fontsize: style.fontsize.max(1.0),
            primary: style.primary,
            secondary: style.secondary,
            outline: style.outline,
            shadow: style.shadow,
            bold: style.bold,
            italic: style.italic,
            underline: style.underline,
            strikeout: style.strikeout,
            scalex: style.scalex,
            scaley: style.scaley,
            spacing: style.spacing,
            frz: style.angle,
            frx: 0.0,
            fry: 0.0,
            fax: 0.0,
            fay: 0.0,
            xbord: style.outline_w.max(0.0),
            ybord: style.outline_w.max(0.0),
            xshad: style.shadow_w,
            yshad: style.shadow_w,
            blur: 0.0,
            be: 0,
            pbo: 0.0,
            karaoke_fill_frac: 1.0,
            karaoke_hide_outline: false,
        }
    }
}

#[derive(Debug, Clone)]
struct FadeComplex {
    a1: f64,
    a2: f64,
    a3: f64,
    t1: f64,
    t2: f64,
    t3: f64,
    t4: f64,
}

#[derive(Debug, Clone)]
enum ClipSpec {
    Rect {
        x1: f64,
        y1: f64,
        x2: f64,
        y2: f64,
        inverted: bool,
    },
    Vector {
        scale: u32,
        commands: String,
        inverted: bool,
    },
}

#[derive(Debug, Clone)]
enum EvaluatedRun {
    Text {
        text: String,
        state: RunState,
    },
    Drawing {
        commands: String,
        scale: u32,
        state: RunState,
    },
}

impl EvaluatedRun {
    fn state(&self) -> &RunState {
        match self {
            Self::Text { state, .. } | Self::Drawing { state, .. } => state,
        }
    }
}

#[derive(Debug, Clone)]
struct EvaluatedLine {
    alignment: i32,
    pos: Option<(f64, f64)>,
    org: Option<(f64, f64)>,
    wrap_style: Option<i32>,
    fad: Option<(f64, f64)>,
    fade: Option<FadeComplex>,
    clip: Option<ClipSpec>,
    runs: Vec<EvaluatedRun>,
}

impl EvaluatedLine {
    fn fade_multiplier(&self, rel_ms: f64, dur_ms: f64) -> f64 {
        if let Some(ref f) = self.fade {
            let ass_alpha = if rel_ms <= f.t1 {
                f.a1
            } else if rel_ms < f.t2 && f.t2 > f.t1 {
                f.a1 + (f.a2 - f.a1) * ((rel_ms - f.t1) / (f.t2 - f.t1))
            } else if rel_ms <= f.t3 {
                f.a2
            } else if rel_ms < f.t4 && f.t4 > f.t3 {
                f.a2 + (f.a3 - f.a2) * ((rel_ms - f.t3) / (f.t4 - f.t3))
            } else {
                f.a3
            };
            return ((255.0 - ass_alpha) / 255.0).clamp(0.0, 1.0);
        }

        if let Some((t1, t2)) = self.fad {
            let mut mul = 1.0_f64;
            if t1 > 0.0 && rel_ms < t1 {
                mul = mul.min((rel_ms / t1).clamp(0.0, 1.0));
            }
            if t2 > 0.0 && rel_ms > dur_ms - t2 {
                mul = mul.min(((dur_ms - rel_ms) / t2).clamp(0.0, 1.0));
            }
            return mul.clamp(0.0, 1.0);
        }

        1.0
    }
}

enum LayoutItem {
    Glyph {
        ch: char,
        glyph: Glyph,
        state: RunState,
    },
    Drawing {
        path: Option<Path>,
        width: f64,
        height: f64,
        state: RunState,
    },
}

impl LayoutItem {
    fn width(&self) -> f64 {
        match self {
            Self::Glyph { glyph, .. } => glyph.advance,
            Self::Drawing { width, .. } => *width,
        }
    }

    fn ascent(&self) -> f64 {
        match self {
            Self::Glyph { glyph, .. } => glyph.ascent,
            Self::Drawing { height, .. } => *height,
        }
    }

    fn descent(&self) -> f64 {
        match self {
            Self::Glyph { glyph, .. } => glyph.descent,
            Self::Drawing { .. } => 0.0,
        }
    }
}

struct LineBox {
    left: f64,
    top: f64,
    width: f64,
    height: f64,
}

impl LineBox {
    fn intersects(&self, other: &Self) -> bool {
        self.left < other.left + other.width
            && self.left + self.width > other.left
            && self.top < other.top + other.height - 1e-6
            && self.top + self.height > other.top + 1e-6
    }
}

struct VisualLine {
    items: Vec<LayoutItem>,
    width: f64,
    ascent: f64,
    height: f64,
}

impl VisualLine {
    fn from_items(items: Vec<LayoutItem>) -> Self {
        let mut width = 0.0_f64;
        let mut max_ascent = 0.0_f64;
        let mut max_descent = 0.0_f64;
        for it in &items {
            width += it.width();
            max_ascent = max_ascent.max(it.ascent());
            max_descent = max_descent.max(it.descent());
        }
        let height = (max_ascent + max_descent).max(1.0);
        Self {
            items,
            width,
            ascent: max_ascent,
            height,
        }
    }
}

struct PlacedItem {
    path: Option<Path>,
    x: f64,
    baseline_y: f64,
    width: f64,
    ascent: f64,
    descent: f64,
    state: RunState,
    transform: Transform,
    karaoke_fill_frac: f64,
    bold_stroke: f32,
    is_drawing: bool,
}

impl PlacedItem {
    fn outline(
        &self,
        target: &mut Pixmap,
        path: &Path,
        paint: &Paint<'_>,
        transform: Transform,
        scale: (f64, f64),
    ) {
        let x = (self.state.xbord * scale.0) as f32;
        let y = (self.state.ybord * scale.1) as f32;
        if x.max(y) <= 0.05 {
            return;
        }
        let (x, y) = (x + self.bold_stroke * 0.5, y + self.bold_stroke * 0.5);
        let radius = x.max(y);
        let stroke = Stroke {
            width: radius * 2.0,
            line_cap: LineCap::Round,
            line_join: LineJoin::Round,
            ..Default::default()
        };
        if (x - y).abs() < 0.01 {
            target.stroke_path(path, paint, &stroke, transform, None);
            return;
        }
        // The pen becomes elliptical when the outline radii differ. Scale
        // the contour into pen space first so its original size is preserved.
        let sx = x.max(0.01) / radius;
        let sy = y.max(0.01) / radius;
        let Some(scaled) = path
            .clone()
            .transform(Transform::from_scale(1.0 / sx, 1.0 / sy))
        else {
            return;
        };
        let tr = transform.pre_concat(Transform::from_scale(sx, sy));
        target.stroke_path(&scaled, paint, &stroke, tr, None);
    }

    fn sweeping(&self) -> bool {
        self.karaoke_fill_frac > 0.0 && self.karaoke_fill_frac < 1.0
    }
}

fn ass_color_to_skia(color: Color, fade_mul: f64) -> SkiaColor {
    let base_opacity = 255u8.saturating_sub(color.a) as f64;
    let final_a = (base_opacity * fade_mul).round().clamp(0.0, 255.0) as u8;
    SkiaColor::from_rgba8(color.r, color.g, color.b, final_a)
}

fn build_line_transform(state: &RunState, org_x: f64, org_y: f64) -> Transform {
    if state.frz.abs() < 1e-4 && state.fax.abs() < 1e-4 && state.fay.abs() < 1e-4 {
        return Transform::identity();
    }

    let ox = org_x as f32;
    let oy = org_y as f32;
    let mut t = Transform::from_translate(ox, oy);

    // ASS \frz is counterclockwise; screen Y is downward so screen rotation is -frz.
    if state.frz.abs() >= 1e-4 {
        t = t.pre_concat(Transform::from_rotate(-state.frz as f32));
    }

    // Horizontal/vertical shear (\fax, \fay).
    if state.fax.abs() >= 1e-4 || state.fay.abs() >= 1e-4 {
        t = t.pre_concat(Transform::from_row(
            1.0,
            state.fay as f32,
            state.fax as f32,
            1.0,
            0.0,
            0.0,
        ));
    }

    t.pre_concat(Transform::from_translate(-ox, -oy))
}

fn build_clip_mask(
    spec: &ClipSpec,
    width: u32,
    height: u32,
    scale_x: f64,
    scale_y: f64,
) -> Option<Mask> {
    let mut mask = Mask::new(width, height)?;
    let (path, inverted) = match spec {
        ClipSpec::Rect {
            x1,
            y1,
            x2,
            y2,
            inverted,
        } => {
            let l = (x1.min(*x2) * scale_x) as f32;
            let t = (y1.min(*y2) * scale_y) as f32;
            let r = (x1.max(*x2) * scale_x) as f32;
            let b = (y1.max(*y2) * scale_y) as f32;
            let path = Rect::from_ltrb(l, t, r, b).map(PathBuilder::from_rect);
            (path, *inverted)
        }
        ClipSpec::Vector {
            scale,
            commands,
            inverted,
        } => {
            let path = parse_ass_drawing(commands, *scale, scale_x, scale_y);
            (path, *inverted)
        }
    };

    if let Some(p) = path {
        mask.fill_path(&p, FillRule::Winding, true, Transform::identity());
    }
    if inverted {
        mask.invert();
    }
    Some(mask)
}

/// Parse ASS vector drawing commands (`m`, `n`, `l`, `b`, `s`, `p`, `c`) into a `tiny_skia::Path`.
pub fn parse_ass_drawing(commands: &str, scale: u32, scale_x: f64, scale_y: f64) -> Option<Path> {
    let div = (1u64 << scale.saturating_sub(1).min(30)) as f64;
    let sx = scale_x / div;
    let sy = scale_y / div;

    let tokens: Vec<&str> = commands.split_whitespace().collect();
    let mut pb = PathBuilder::new();
    let mut cmd: Option<char> = None;
    let mut i = 0usize;
    let mut has_open_contour = false;
    let mut has_segments = false;

    let parse_f = |tok: &str| -> Option<f64> { tok.parse::<f64>().ok() };

    while i < tokens.len() {
        let tok = tokens[i];
        if tok.len() == 1 {
            let c = tok.chars().next().unwrap().to_ascii_lowercase();
            if matches!(c, 'm' | 'n' | 'l' | 'b' | 's' | 'p' | 'c') {
                if c == 'c' {
                    if has_open_contour {
                        pb.close();
                        has_open_contour = false;
                    }
                    cmd = None;
                } else {
                    cmd = Some(c);
                }
                i += 1;
                continue;
            }
        }

        match cmd {
            Some('m') | Some('n') => {
                if i + 1 < tokens.len() {
                    if let (Some(x), Some(y)) = (parse_f(tokens[i]), parse_f(tokens[i + 1])) {
                        if cmd == Some('m') && has_open_contour {
                            pb.close();
                        }
                        pb.move_to((x * sx) as f32, (y * sy) as f32);
                        has_open_contour = true;
                        has_segments = false;
                        i += 2;
                        continue;
                    }
                }
                i += 1;
            }
            Some('l') => {
                if i + 1 < tokens.len() {
                    if let (Some(x), Some(y)) = (parse_f(tokens[i]), parse_f(tokens[i + 1])) {
                        if !has_open_contour {
                            pb.move_to((x * sx) as f32, (y * sy) as f32);
                            has_open_contour = true;
                        } else {
                            pb.line_to((x * sx) as f32, (y * sy) as f32);
                            has_segments = true;
                        }
                        i += 2;
                        continue;
                    }
                }
                i += 1;
            }
            Some('b') => {
                if i + 5 < tokens.len() {
                    if let (Some(x1), Some(y1), Some(x2), Some(y2), Some(x3), Some(y3)) = (
                        parse_f(tokens[i]),
                        parse_f(tokens[i + 1]),
                        parse_f(tokens[i + 2]),
                        parse_f(tokens[i + 3]),
                        parse_f(tokens[i + 4]),
                        parse_f(tokens[i + 5]),
                    ) {
                        if !has_open_contour {
                            pb.move_to((x1 * sx) as f32, (y1 * sy) as f32);
                            has_open_contour = true;
                        }
                        pb.cubic_to(
                            (x1 * sx) as f32,
                            (y1 * sy) as f32,
                            (x2 * sx) as f32,
                            (y2 * sy) as f32,
                            (x3 * sx) as f32,
                            (y3 * sy) as f32,
                        );
                        has_segments = true;
                        i += 6;
                        continue;
                    }
                }
                i += 1;
            }
            Some('s') => {
                // A uniform cubic spline starts at the previous pen. Each
                // additional pair (including \p extensions) adds one segment.
                let mut points: Vec<Point> = pb.last_point().into_iter().collect();
                let first = i;
                while i < tokens.len() {
                    if tokens[i].eq_ignore_ascii_case("p") {
                        i += 1;
                        continue;
                    }
                    let Some(x) = parse_f(tokens[i]) else { break };
                    let Some(y) = tokens.get(i + 1).and_then(|v| parse_f(v)) else {
                        break;
                    };
                    points.push(Point::from_xy((x * sx) as f32, (y * sy) as f32));
                    i += 2;
                }
                if first == i {
                    i += 1;
                }
                if points.len() >= 4 {
                    if tokens
                        .get(i)
                        .is_some_and(|token| token.eq_ignore_ascii_case("c"))
                    {
                        points.extend_from_within(0..3);
                    }
                    // Evaluate the cubic basis at the span endpoints, and
                    // use the endpoint tangents to obtain Bézier controls.
                    let endpoint = |a: Point, b: Point, c: Point| {
                        Point::from_xy((a.x + 4.0 * b.x + c.x) / 6.0, (a.y + 4.0 * b.y + c.y) / 6.0)
                    };
                    if !has_open_contour || !has_segments {
                        let p = endpoint(points[0], points[1], points[2]);
                        pb.move_to(p.x, p.y);
                        has_open_contour = true;
                    }
                    for span in points.windows(4) {
                        let (b, c) = (span[1], span[2]);
                        let p = endpoint(b, c, span[3]);
                        pb.cubic_to(
                            (2.0 * b.x + c.x) / 3.0,
                            (2.0 * b.y + c.y) / 3.0,
                            (b.x + 2.0 * c.x) / 3.0,
                            (b.y + 2.0 * c.y) / 3.0,
                            p.x,
                            p.y,
                        );
                        has_segments = true;
                    }
                }
                cmd = None;
            }
            _ => {
                i += 1;
            }
        }
    }

    if has_open_contour {
        pb.close();
    }
    pb.finish()
}

/// Compute tight non-zero alpha bounding box and merged vertical bands (`gap <= 3 px`).
pub(crate) fn compute_pixmap_bounds(pixmap: &Pixmap) -> RenderedBounds {
    let w = pixmap.width() as usize;
    let h = pixmap.height() as usize;
    let data = pixmap.data();

    let mut has_pixels = false;
    let mut left = i32::MAX;
    let mut top = i32::MAX;
    let mut right = i32::MIN;
    let mut bottom = i32::MIN;
    let mut raw_bands: Vec<(i32, i32)> = Vec::new();
    let mut active_band_top: Option<i32> = None;

    for y in 0..h {
        let row = &data[y * w * 4..(y + 1) * w * 4];
        if let Some((rl, row_right)) = overlay::ink_span(row) {
            has_pixels = true;
            left = left.min(rl as i32);
            right = right.max(row_right as i32);
            top = top.min(y as i32);
            bottom = bottom.max((y + 1) as i32);

            if active_band_top.is_none() {
                active_band_top = Some(y as i32);
            }
        } else if let Some(bt) = active_band_top.take() {
            raw_bands.push((bt, y as i32));
        }
    }

    if let Some(bt) = active_band_top {
        raw_bands.push((bt, h as i32));
    }

    if !has_pixels {
        return RenderedBounds::default();
    }

    RenderedBounds {
        has_pixels: true,
        left,
        top,
        right,
        bottom,
        bands: RenderedBounds::merge_vertical_bands(raw_bands),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aegisub_core::Time;

    fn make_test_file(text: &str) -> AssFile {
        let mut file = AssFile::new();
        file.load_default_with_resolution(false, Some((640, 360)));
        let mut d = AssDialogue::new();
        d.start = Time::new(0);
        d.end = Time::new(5000);
        d.text = text.to_string();
        file.events.push(d);
        file
    }

    #[test]
    fn desktop_libass_renders_bundled_cjk_and_switches_back() {
        let mut file = make_test_file(r"{\an5\pos(320,180)\bord0\shad0}简體あ");
        file.styles[0].font = "Noto Sans CJK SC".into();
        file.styles[0].primary = Color::rgb(255, 0, 0);
        let mut provider = PureRustSubtitlesProvider::without_system_fonts();
        provider.load_subtitles(&file, None);
        assert!(!provider.using_libass());
        if !PureRustSubtitlesProvider::libass_available() {
            assert!(
                std::env::var_os("AEGISUB_REQUIRE_LIBASS").is_none(),
                "missing required libass ABI 9"
            );
            assert!(!provider.set_libass_enabled(true, &file));
            assert!(!provider.using_libass());
            assert!(provider.get_rendered_bounds(1.0, 640, 360).has_pixels);
            return;
        }
        assert!(provider.set_libass_enabled(true, &file));
        assert!(provider.using_libass());
        let bounds = provider.get_rendered_bounds(1.0, 640, 360);
        assert!(
            bounds.has_pixels && bounds.width() > 60 && bounds.height() > 16,
            "{bounds:?}"
        );
        let isolated = provider.isolated_bounds(&file.events[0], 1000, (640, 360), false);
        assert_eq!(bounds, isolated);
        let mut frame = VideoFrame::new(640, 360);
        provider.render(&mut frame, 1.0);
        assert!(frame.data.chunks_exact(4).any(|p| p[0] == 0 && p[2] > 220));
        let preview = provider
            .render_style_preview(&file.styles[0], "漢字", (320, 100), 1.0)
            .unwrap();
        assert!(preview.chunks_exact(4).any(|p| p[0] > 220 && p[2] == 0));
        file.events[0].text = r"{\an7\pos(60,40)\bord0\shad0\p1}m 0 0 l 40 0 40 20 0 20".into();
        provider.load_subtitles(&file, None);
        assert!(provider.using_libass());
        let vector = provider.get_rendered_bounds(0.5, 640, 360);
        assert!(
            (vector.left - 60).abs() <= 1 && (vector.width() - 40).abs() <= 2,
            "{vector:?}"
        );
        assert!(provider.set_libass_enabled(false, &file));
        assert!(!provider.using_libass());
        assert!(provider.get_rendered_bounds(0.5, 640, 360).has_pixels);
    }

    #[test]
    fn closed_drawing_spline_uses_cubic_spans_and_extension_points() {
        let path =
            parse_ass_drawing("m 0 0 s 120 0 120 120 0 120 p -60 60 c", 2, 1.0, 1.0).unwrap();
        let mut count = 0;
        let mut start = None;
        let mut end = None;
        for segment in path.segments() {
            match segment {
                tiny_skia::PathSegment::MoveTo(p) => start = Some(p),
                tiny_skia::PathSegment::CubicTo(_, _, p) => {
                    count += 1;
                    end = Some(p);
                }
                tiny_skia::PathSegment::Close => {}
                _ => panic!("spline contains a non-cubic edge"),
            }
        }
        assert_eq!(count, 5);
        assert_eq!(start, Some(Point::from_xy(50.0, 10.0)));
        assert_eq!(start, end);
    }

    #[test]
    fn outline_uses_independent_horizontal_and_vertical_radii() {
        let mut renderer = PureRustSubtitlesProvider::without_system_fonts();
        renderer.load_subtitles(
            &make_test_file(r"{\an7\pos(100,100)\xbord7\ybord1\shad0\p1}m 0 0 l 100 0 100 50 0 50"),
            None,
        );
        let b = renderer.get_rendered_bounds(1.0, 640, 360);
        assert!((b.width() - 114).abs() <= 2, "{b:?}");
        assert!((b.height() - 52).abs() <= 2, "{b:?}");
    }

    #[test]
    fn playback_cache_handles_seek_resize_flips_edits_and_animation() {
        let mut provider = PureRustSubtitlesProvider::without_system_fonts();
        let mut file = make_test_file("静止");
        provider.load_subtitles(&file, None);
        let render = |provider: &PureRustSubtitlesProvider, t, w, flipped| {
            let mut frame = VideoFrame::new_blank(w, 360, false);
            frame.flipped = flipped;
            provider.render(&mut frame, t);
            frame
        };
        assert!(provider.render_to_pixmap(6.0, 640, 360).is_none());
        let empty = render(&provider, 6.0, 640, false);
        assert!(empty == VideoFrame::new_blank(640, 360, false));
        let first = render(&provider, 1.0, 640, false);
        assert!(first != empty);
        let cache = provider.overlay.lock().clone().unwrap();
        assert!(first == render(&provider, 2.0, 640, false));
        assert!(Arc::ptr_eq(
            &cache,
            provider.overlay.lock().as_ref().unwrap()
        ));
        let flipped = render(&provider, 2.0, 640, true);
        assert!(first
            .data
            .chunks_exact(first.pitch)
            .eq(flipped.data.chunks_exact(flipped.pitch).rev()));
        let _ = render(&provider, 2.0, 800, false);
        assert!(!Arc::ptr_eq(
            &cache,
            provider.overlay.lock().as_ref().unwrap()
        ));
        assert!(render(&provider, 5.0, 640, false) == empty);
        assert!(render(&provider, 0.0, 640, false) == first);
        file.events[0].text = r"{\move(120,180,500,180)}动画".into();
        provider.load_subtitles(&file, None);
        assert!(provider.overlay.lock().is_none());
        assert!(render(&provider, 1.0, 640, false) != render(&provider, 3.0, 640, false));
    }

    #[test]
    fn simultaneous_dialogues_stack_only_on_the_same_layer() {
        let mut file = make_test_file("Same layer");
        let mut renderer = PureRustSubtitlesProvider::without_system_fonts();
        renderer.load_subtitles(&file, None);
        let one = renderer.get_rendered_bounds(1.0, 640, 360);
        file.events.push(file.events[0].clone());
        renderer.load_subtitles(&file, None);
        let stacked = renderer.get_rendered_bounds(1.0, 640, 360);
        assert!(stacked.height() > one.height());
        assert_eq!(stacked.bottom, one.bottom);
        file.events[1].layer = 1;
        renderer.load_subtitles(&file, None);
        assert_eq!(renderer.get_rendered_bounds(1.0, 640, 360), one);
    }

    #[test]
    fn perspective_projects_opposing_edges_at_different_scales() {
        let file = make_test_file(
            r"{\an5\org(320,180)\pos(320,180)\frx45\shad0\bord0\p1}m 0 0 l 140 0 140 100 0 100",
        );
        let mut provider = PureRustSubtitlesProvider::without_system_fonts();
        provider.load_subtitles(&file, None);
        let image = provider.render_to_pixmap(1.0, 640, 360).unwrap();
        let row = |y: usize| {
            image.pixels()[y * 640..(y + 1) * 640]
                .iter()
                .filter(|pixel| pixel.alpha() > 0)
                .count()
        };
        assert!(row(160) > 100);
        assert!(row(200) > row(160) + 8);
    }

    #[test]
    fn blur_softens_the_border_but_keeps_opaque_fills_sharp() {
        let file =
            make_test_file(r"{\an7\pos(40,40)\bord3\shad0\blur3\be1\p1}m 0 0 l 100 0 100 60 0 60");
        let mut provider = PureRustSubtitlesProvider::without_system_fonts();
        provider.load_subtitles(&file, None);
        let image = provider.render_to_pixmap(1.0, 640, 360).unwrap();
        let edge = image.pixels()[70 * 640 + 34].alpha();
        assert!(edge > 0 && edge < 255);
        assert_eq!(image.pixels()[70 * 640 + 41].red(), 255);
    }

    #[test]
    fn style_preview_renders_draft_without_mutating_the_document() {
        let file = make_test_file("Document");
        let mut provider = PureRustSubtitlesProvider::without_system_fonts();
        provider.load_subtitles(&file, None);
        let before = provider.get_rendered_bounds(1.0, 640, 360);
        let mut draft = file.styles[0].clone();
        draft.primary = Color::rgb(255, 0, 0);
        let sample = |style: &AssStyle| {
            provider
                .render_style_preview(style, "字幕", (320, 96), 1.0)
                .unwrap()
        };
        let red = sample(&draft);
        assert!(red
            .chunks_exact(4)
            .any(|p| p[0] > 200 && p[1] == 0 && p[2] == 0));
        draft.angle = 25.0;
        draft.italic = true;
        assert!(red != sample(&draft));
        assert_eq!(before, provider.get_rendered_bounds(1.0, 640, 360));
    }

    #[test]
    fn bundled_font_draws_distinct_cjk_outlines_without_any_system_fonts() {
        use ab_glyph::{Font, FontRef, GlyphId};

        let font = FontRef::try_from_slice(crate::BUNDLED_CJK_FONT).unwrap();
        let mut renderer = PureRustSubtitlesProvider::without_system_fonts();
        let mut previous = None;
        for ch in "简體漢字あア語A1".chars() {
            let glyph = font.glyph_id(ch);
            assert_ne!(glyph, GlyphId(0), "missing cmap entry for {ch}");
            assert!(font.outline(glyph).is_some(), "missing outline for {ch}");
            let text = format!(r"{{\fnMissing face\an5\pos(320,180)\fs92\bord0\shad0}}{ch}");
            renderer.load_subtitles(&make_test_file(&text), None);
            let image = renderer.render_to_pixmap(1.0, 640, 360).unwrap();
            let bounds = compute_pixmap_bounds(&image);
            assert!(bounds.has_pixels, "empty render for {ch}");
            let ink = image.pixels().iter().filter(|p| p.alpha() > 0).count();
            assert!(
                ink < (bounds.width() * bounds.height()) as usize,
                "rectangle for {ch}"
            );
            let pixels = image.data().to_vec();
            assert!(
                previous.as_ref() != Some(&pixels),
                "repeated glyph for {ch}"
            );
            previous = Some(pixels);
        }
    }

    #[test]
    fn progressive_karaoke_sweeps_through_glyphs_and_across_style_runs() {
        let file = make_test_file(r"{\an5\pos(320,180)\fs100\bord0\shad0\kf100}田{\fnMissing}田");
        let mut provider = PureRustSubtitlesProvider::without_system_fonts();
        provider.load_subtitles(&file, None);
        let at_half = provider.render_to_pixmap(0.5, 640, 360).unwrap();
        // Default primary is white, secondary is red. Uniform color blending
        // would have green=128 in both glyphs at this time.
        let mut white = 0;
        let mut red = 0;
        for (i, pixel) in at_half.pixels().iter().enumerate() {
            if pixel.alpha() < 250 {
                continue;
            }
            if i % 640 < 320 {
                assert!(pixel.green() > 245);
                white += 1;
            } else {
                assert!(pixel.green() < 5 && pixel.red() > 245);
                red += 1;
            }
        }
        assert!(white > 100 && red > 100);
        let at_quarter = provider.render_to_pixmap(0.25, 640, 360).unwrap();
        let mut first_glyph = at_quarter
            .pixels()
            .iter()
            .enumerate()
            .filter(|(i, pixel)| i % 640 < 320 && pixel.alpha() > 245);
        assert!(first_glyph.clone().any(|(_, p)| p.green() > 245));
        assert!(first_glyph.any(|(_, p)| p.green() < 5));
    }

    #[test]
    fn merge_vertical_bands_respects_3px_threshold() {
        // Gap of 3 px (10..20 and 23..30) -> merged into (10, 30)
        // Gap of 4 px (30 and 34..45) -> separate band (34, 45)
        let merged =
            RenderedBounds::merge_vertical_bands(vec![(34, 45), (10, 20), (23, 30), (15, 18)]);
        assert_eq!(merged, vec![(10, 30), (34, 45)]);
        assert_eq!(RenderedBounds::merge_vertical_bands(vec![]), vec![]);
    }

    #[test]
    fn renders_solid_text_and_computes_tight_bounds() {
        let file = make_test_file("Hello World");
        let mut provider = PureRustSubtitlesProvider::without_system_fonts();
        provider.load_subtitles(&file, None);

        let mut frame = VideoFrame::new_blank(640, 360, false);
        provider.render(&mut frame, 1.0);
        assert!(frame.data.iter().any(|&b| b > 0));

        let bounds = provider.get_rendered_bounds(1.0, 640, 360);
        assert!(bounds.has_pixels);
        assert!(bounds.left > 0 && bounds.right < 640);
        assert!(bounds.top > 0 && bounds.bottom < 360);
        assert_eq!(bounds.band_count(), 1);

        // Outside active time window produces no pixels
        let empty = provider.get_rendered_bounds(10.0, 640, 360);
        assert!(!empty.has_pixels);
        assert!(empty.bands.is_empty());
    }

    #[test]
    fn renders_vector_drawing_pos_clip_alpha_and_fad() {
        // Vector drawing 100x50 box at pos(100, 100) with top-left alignment (\an7)
        let file = make_test_file(r"{\an7\pos(100,100)\bord0\shad0\p1}m 0 0 l 100 0 100 50 0 50");
        let mut provider = PureRustSubtitlesProvider::without_system_fonts();
        provider.load_subtitles(&file, None);

        let b = provider.get_rendered_bounds(1.0, 640, 360);
        assert!(b.has_pixels);
        assert!((b.left - 100).abs() <= 1, "left={}", b.left);
        assert!((b.top - 100).abs() <= 1, "top={}", b.top);
        assert!((b.right - 200).abs() <= 1, "right={}", b.right);
        assert!((b.bottom - 150).abs() <= 1, "bottom={}", b.bottom);

        // \clip restricts rendered pixels to [120, 160) x [110, 140)
        let clipped = make_test_file(
            r"{\an7\pos(100,100)\bord0\shad0\clip(120,110,160,140)\p1}m 0 0 l 100 0 100 50 0 50",
        );
        provider.load_subtitles(&clipped, None);
        let bc = provider.get_rendered_bounds(1.0, 640, 360);
        assert!(bc.has_pixels);
        assert!(bc.left >= 119 && bc.right <= 161);
        assert!(bc.top >= 109 && bc.bottom <= 141);

        // \alpha&HFF& renders completely transparent (0 pixels)
        let hidden = make_test_file(r"{\an7\pos(100,100)\alpha&HFF&\p1}m 0 0 l 100 0 100 50 0 50");
        provider.load_subtitles(&hidden, None);
        assert!(!provider.get_rendered_bounds(1.0, 640, 360).has_pixels);

        // \fad(1000, 1000) is invisible at t=0.0, visible at t=2.5
        let faded = make_test_file(r"{\an7\pos(100,100)\fad(1000,1000)\p1}m 0 0 l 50 0 50 50 0 50");
        provider.load_subtitles(&faded, None);
        assert!(!provider.get_rendered_bounds(0.0, 640, 360).has_pixels);
        assert!(provider.get_rendered_bounds(2.5, 640, 360).has_pixels);
    }

    #[test]
    fn two_hard_lines_produce_two_vertical_bands() {
        let file = make_test_file(r"Line One\NLine Two");
        let mut provider = PureRustSubtitlesProvider::without_system_fonts();
        provider.load_subtitles(&file, None);

        let bounds = provider.get_rendered_bounds(1.0, 640, 360);
        assert!(bounds.has_pixels);
        assert_eq!(bounds.band_count(), 2, "bands={:?}", bounds.bands);
    }

    #[test]
    fn measure_text_extents_respects_style_scale_and_spacing() {
        let provider = PureRustSubtitlesProvider::without_system_fonts();
        let mut style = AssStyle::default();
        style.fontsize = 40.0;
        style.scalex = 100.0;
        style.scaley = 100.0;
        style.spacing = 0.0;

        let (w1, h1, d1, e1) = provider.measure_text_extents(&style, "ABCD");
        assert!(w1 > 0.0 && h1 > 0.0 && d1 > 0.0 && e1 >= 0.0);

        style.scalex = 200.0;
        let (w2, h2, _, _) = provider.measure_text_extents(&style, "ABCD");
        assert!((w2 - w1 * 2.0).abs() < 1e-6);
        assert!((h2 - h1).abs() < 1e-6);

        style.scalex = 100.0;
        style.spacing = 10.0;
        let (w3, _, _, _) = provider.measure_text_extents(&style, "ABCD");
        assert!((w3 - (w1 + 30.0)).abs() < 1e-6);
    }
}
