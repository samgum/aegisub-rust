//! Bundled 16x16 bitmap icon cache (`IconCache`) decoded lazily from embedded upstream PNGs.
//!
//! Embeds key 16x16 toolbar & visual-tool icons from `assets/bitmaps/button/*_16.png` via
//! `include_bytes!`, decodes them via `png::Decoder`, and caches `egui::TextureHandle`s for
//! crisp rendering on the Main Toolbar, Audio Toolbar, Video Toolbar, Edit Box quick-format
//! strip, and Visual Tools Sidebar (with graceful text fallback for unmapped commands).

use std::collections::HashMap;
use std::io::Cursor;

use egui::load::SizedTexture;
use egui::{ColorImage, Context, Image, Response, TextureHandle, TextureOptions, Ui, Vec2};

/// Static registry mapping canonical Aegisub command names (and icon aliases) to embedded
/// 16x16 PNG bytes.
pub const EMBEDDED_ICONS: &[(&str, &[u8])] = &[
    // Main Toolbar
    ("subtitle/new", include_bytes!("../../../../assets/bitmaps/button/new_toolbutton_16.png")),
    ("subtitle/open", include_bytes!("../../../../assets/bitmaps/button/open_toolbutton_16.png")),
    ("subtitle/save", include_bytes!("../../../../assets/bitmaps/button/save_toolbutton_16.png")),
    ("subtitle/save/as", include_bytes!("../../../../assets/bitmaps/button/save_as_toolbutton_16.png")),
    ("edit/undo", include_bytes!("../../../../assets/bitmaps/button/undo_button_16.png")),
    ("edit/redo", include_bytes!("../../../../assets/bitmaps/button/redo_button_16.png")),
    ("edit/find_replace", include_bytes!("../../../../assets/bitmaps/button/find_button_16.png")),
    ("video/jump", include_bytes!("../../../../assets/bitmaps/button/jumpto_button_16.png")),
    ("video/zoom/in", include_bytes!("../../../../assets/bitmaps/button/zoom_in_button_16.png")),
    ("video/zoom/out", include_bytes!("../../../../assets/bitmaps/button/zoom_out_button_16.png")),
    ("video/jump/start", include_bytes!("../../../../assets/bitmaps/button/video_to_substart_16.png")),
    ("video/jump/end", include_bytes!("../../../../assets/bitmaps/button/video_to_subend_16.png")),
    ("time/snap/start_video", include_bytes!("../../../../assets/bitmaps/button/substart_to_video_16.png")),
    ("time/snap/end_video", include_bytes!("../../../../assets/bitmaps/button/subend_to_video_16.png")),
    ("subtitle/select/visible", include_bytes!("../../../../assets/bitmaps/button/select_visible_button_16.png")),
    ("time/snap/scene", include_bytes!("../../../../assets/bitmaps/button/snap_subs_to_scene_16.png")),
    ("time/frame/current", include_bytes!("../../../../assets/bitmaps/button/shift_to_frame_16.png")),
    ("tool/style/manager", include_bytes!("../../../../assets/bitmaps/button/style_toolbutton_16.png")),
    ("subtitle/properties", include_bytes!("../../../../assets/bitmaps/button/properties_toolbutton_16.png")),
    ("subtitle/attachment", include_bytes!("../../../../assets/bitmaps/button/attach_button_16.png")),
    ("tool/font_collector", include_bytes!("../../../../assets/bitmaps/button/font_collector_button_16.png")),
    ("am/meta", include_bytes!("../../../../assets/bitmaps/button/automation_toolbutton_16.png")),
    ("time/shift", include_bytes!("../../../../assets/bitmaps/button/shift_times_toolbutton_16.png")),
    ("tool/style/assistant", include_bytes!("../../../../assets/bitmaps/button/styling_toolbutton_16.png")),
    ("tool/translation_assistant", include_bytes!("../../../../assets/bitmaps/button/translation_toolbutton_16.png")),
    ("tool/resampleres", include_bytes!("../../../../assets/bitmaps/button/resample_toolbutton_16.png")),
    ("tool/time/postprocess", include_bytes!("../../../../assets/bitmaps/button/timing_processor_toolbutton_16.png")),
    ("tool/time/kanji", include_bytes!("../../../../assets/bitmaps/button/kara_timing_copier_16.png")),
    ("subtitle/spellcheck", include_bytes!("../../../../assets/bitmaps/button/spellcheck_toolbutton_16.png")),
    ("tool/export", include_bytes!("../../../../assets/bitmaps/button/export_menu_16.png")),
    ("app/options", include_bytes!("../../../../assets/bitmaps/button/options_button_16.png")),
    ("grid/tag/cycle_hiding", include_bytes!("../../../../assets/bitmaps/button/toggle_tag_hiding_16.png")),
    // Audio Toolbar
    ("time/prev", include_bytes!("../../../../assets/bitmaps/button/button_prev_16.png")),
    ("time/next", include_bytes!("../../../../assets/bitmaps/button/button_next_16.png")),
    ("audio/play/selection", include_bytes!("../../../../assets/bitmaps/button/button_playsel_16.png")),
    ("audio/play/line", include_bytes!("../../../../assets/bitmaps/button/button_playline_16.png")),
    ("audio/stop", include_bytes!("../../../../assets/bitmaps/button/button_stop_16.png")),
    ("audio/play/selection/before", include_bytes!("../../../../assets/bitmaps/button/button_playfivehbefore_16.png")),
    ("audio/play/selection/after", include_bytes!("../../../../assets/bitmaps/button/button_playfivehafter_16.png")),
    ("audio/play/selection/begin", include_bytes!("../../../../assets/bitmaps/button/button_playfirstfiveh_16.png")),
    ("audio/play/selection/end", include_bytes!("../../../../assets/bitmaps/button/button_playlastfiveh_16.png")),
    ("audio/play/to_end", include_bytes!("../../../../assets/bitmaps/button/button_playtoend_16.png")),
    ("time/lead/in", include_bytes!("../../../../assets/bitmaps/button/button_leadin_16.png")),
    ("time/lead/out", include_bytes!("../../../../assets/bitmaps/button/button_leadout_16.png")),
    ("audio/commit", include_bytes!("../../../../assets/bitmaps/button/button_audio_commit_16.png")),
    ("audio/go_to", include_bytes!("../../../../assets/bitmaps/button/button_audio_goto_16.png")),
    ("audio/opt/autocommit", include_bytes!("../../../../assets/bitmaps/button/toggle_audio_autocommit_16.png")),
    ("audio/opt/autonext", include_bytes!("../../../../assets/bitmaps/button/toggle_audio_nextcommit_16.png")),
    ("audio/opt/autoscroll", include_bytes!("../../../../assets/bitmaps/button/toggle_audio_autoscroll_16.png")),
    ("audio/opt/spectrum", include_bytes!("../../../../assets/bitmaps/button/toggle_audio_spectrum_16.png")),
    ("audio/opt/vertical_link", include_bytes!("../../../../assets/bitmaps/button/toggle_audio_link_16.png")),
    ("app/toggle/global_hotkeys", include_bytes!("../../../../assets/bitmaps/button/toggle_audio_medusa_16.png")),
    ("audio/karaoke", include_bytes!("../../../../assets/bitmaps/button/kara_mode_16.png")),
    // Video Toolbar
    ("video/play", include_bytes!("../../../../assets/bitmaps/button/button_play_16.png")),
    ("video/pause", include_bytes!("../../../../assets/bitmaps/button/button_pause_16.png")),
    ("video/play/line", include_bytes!("../../../../assets/bitmaps/button/button_playline_16.png")),
    ("video/stop", include_bytes!("../../../../assets/bitmaps/button/button_stop_16.png")),
    ("video/opt/autoscroll", include_bytes!("../../../../assets/bitmaps/button/toggle_video_autoscroll_16.png")),
    ("video/detach", include_bytes!("../../../../assets/bitmaps/button/detach_video_menu_16.png")),
    // Visual Typesetting Tools Sidebar (+ 8 Vector Clip Subtools)
    ("video/tool/cross", include_bytes!("../../../../assets/bitmaps/button/visual_standard_16.png")),
    ("video/tool/drag", include_bytes!("../../../../assets/bitmaps/button/visual_move_16.png")),
    ("video/tool/drag/toggle", include_bytes!("../../../../assets/bitmaps/button/visual_move_conv_move_16.png")),
    ("video/tool/rotate/z", include_bytes!("../../../../assets/bitmaps/button/visual_rotatez_16.png")),
    ("video/tool/rotate/xy", include_bytes!("../../../../assets/bitmaps/button/visual_rotatexy_16.png")),
    ("video/tool/scale", include_bytes!("../../../../assets/bitmaps/button/visual_scale_16.png")),
    ("video/tool/clip", include_bytes!("../../../../assets/bitmaps/button/visual_clip_16.png")),
    ("video/tool/vector_clip", include_bytes!("../../../../assets/bitmaps/button/visual_vector_clip_16.png")),
    ("video/tool/vclip/drag", include_bytes!("../../../../assets/bitmaps/button/visual_vector_clip_drag_16.png")),
    ("video/tool/vclip/line", include_bytes!("../../../../assets/bitmaps/button/visual_vector_clip_line_16.png")),
    ("video/tool/vclip/bicubic", include_bytes!("../../../../assets/bitmaps/button/visual_vector_clip_bicubic_16.png")),
    ("video/tool/vclip/convert", include_bytes!("../../../../assets/bitmaps/button/visual_vector_clip_convert_16.png")),
    ("video/tool/vclip/insert", include_bytes!("../../../../assets/bitmaps/button/visual_vector_clip_insert_16.png")),
    ("video/tool/vclip/remove", include_bytes!("../../../../assets/bitmaps/button/visual_vector_clip_remove_16.png")),
    ("video/tool/vclip/freehand", include_bytes!("../../../../assets/bitmaps/button/visual_vector_clip_freehand_16.png")),
    ("video/tool/vclip/freehand_smooth", include_bytes!("../../../../assets/bitmaps/button/visual_vector_clip_freehand_smooth_16.png")),
    // Edit Box Quick Formatting
    ("edit/style/bold", include_bytes!("../../../../assets/bitmaps/button/button_bold_16.png")),
    ("edit/style/italic", include_bytes!("../../../../assets/bitmaps/button/button_italics_16.png")),
    ("edit/style/underline", include_bytes!("../../../../assets/bitmaps/button/button_underline_16.png")),
    ("edit/style/strikeout", include_bytes!("../../../../assets/bitmaps/button/button_strikeout_16.png")),
    ("edit/font", include_bytes!("../../../../assets/bitmaps/button/button_fontname_16.png")),
    ("edit/color/primary", include_bytes!("../../../../assets/bitmaps/button/button_color_one_16.png")),
    ("edit/color/secondary", include_bytes!("../../../../assets/bitmaps/button/button_color_two_16.png")),
    ("edit/color/outline", include_bytes!("../../../../assets/bitmaps/button/button_color_three_16.png")),
    ("edit/color/shadow", include_bytes!("../../../../assets/bitmaps/button/button_color_four_16.png")),
];

/// Look up the static key and embedded PNG byte slice for a command or icon key.
pub fn lookup_embedded_icon(key: &str) -> Option<(&'static str, &'static [u8])> {
    EMBEDDED_ICONS
        .iter()
        .find(|&&(k, _)| k == key)
        .copied()
}

/// Decode a PNG byte slice into an `egui::ColorImage` (handles RGBA, RGB, Palette/Indexed,
/// Grayscale, and GrayscaleAlpha via `png::Decoder`).
pub fn decode_png_to_color_image(bytes: &[u8]) -> Result<ColorImage, String> {
    let mut decoder = png::Decoder::new(Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder
        .read_info()
        .map_err(|e| format!("PNG header error: {e}"))?;
    let mut buf = vec![0u8; reader.output_buffer_size()];
    let info = reader
        .next_frame(&mut buf)
        .map_err(|e| format!("PNG decode error: {e}"))?;
    let raw = &buf[..info.buffer_size()];
    let w = info.width as usize;
    let h = info.height as usize;

    let rgba: Vec<u8> = match info.color_type {
        png::ColorType::Rgba => raw.to_vec(),
        png::ColorType::Rgb => {
            let mut out = Vec::with_capacity(w * h * 4);
            for px in raw.chunks_exact(3) {
                out.extend_from_slice(&[px[0], px[1], px[2], 255]);
            }
            out
        }
        png::ColorType::GrayscaleAlpha => {
            let mut out = Vec::with_capacity(w * h * 4);
            for px in raw.chunks_exact(2) {
                out.extend_from_slice(&[px[0], px[0], px[0], px[1]]);
            }
            out
        }
        png::ColorType::Grayscale => {
            let mut out = Vec::with_capacity(w * h * 4);
            for &g in raw {
                out.extend_from_slice(&[g, g, g, 255]);
            }
            out
        }
        other => {
            return Err(format!("Unsupported PNG color type after EXPAND: {other:?}"));
        }
    };

    Ok(ColorImage::from_rgba_unmultiplied([w, h], &rgba))
}

/// Lazy GPU texture cache for embedded 16x16 bitmap icons.
#[derive(Default)]
pub struct IconCache {
    textures: HashMap<&'static str, TextureHandle>,
}

impl IconCache {
    pub fn new() -> Self {
        Self {
            textures: HashMap::new(),
        }
    }

    /// Number of icons currently decoded and uploaded into GPU textures.
    pub fn cached_count(&self) -> usize {
        self.textures.len()
    }

    /// Total number of embedded PNG icons available.
    pub fn embedded_count() -> usize {
        EMBEDDED_ICONS.len()
    }

    /// Decode an embedded icon directly to a [`ColorImage`] without requiring an `egui::Context`
    /// (useful for headless verification & tests).
    pub fn decode_icon(key: &str) -> Result<ColorImage, String> {
        let (_, bytes) = lookup_embedded_icon(key)
            .ok_or_else(|| format!("No embedded icon registered for '{key}'"))?;
        decode_png_to_color_image(bytes)
    }

    /// Retrieve or lazily decode & upload the `TextureHandle` for `key`.
    pub fn get_texture(&mut self, egui_ctx: &Context, key: &str) -> Option<TextureHandle> {
        if let Some(handle) = self.textures.get(key) {
            return Some(handle.clone());
        }
        let (static_key, bytes) = lookup_embedded_icon(key)?;
        let img = decode_png_to_color_image(bytes).ok()?;
        let handle = egui_ctx.load_texture(
            format!("aegisub_icon:{static_key}"),
            img,
            TextureOptions::LINEAR,
        );
        self.textures.insert(static_key, handle.clone());
        Some(handle)
    }

    /// Render a compact icon button (falling back cleanly to a text button when no PNG is
    /// embedded for `key`), respecting `enabled`, `active` (selected highlight), and `tooltip`.
    pub fn icon_button(
        &mut self,
        ui: &mut Ui,
        key: &str,
        fallback_label: &str,
        tooltip: &str,
        enabled: bool,
        active: bool,
        min_size: Vec2,
    ) -> Response {
        let resp = if let Some(tex) = self.get_texture(ui.ctx(), key) {
            let img = Image::new(SizedTexture::new(tex.id(), Vec2::new(16.0_f32, 16.0_f32)));
            ui.add_enabled(
                enabled,
                egui::Button::image(img)
                    .selected(active)
                    .min_size(min_size),
            )
        } else if active {
            ui.add_enabled(
                enabled,
                egui::Button::new(fallback_label)
                    .selected(true)
                    .small()
                    .min_size(min_size),
            )
        } else {
            ui.add_enabled(
                enabled,
                egui::Button::new(fallback_label)
                    .small()
                    .min_size(min_size),
            )
        };
        if tooltip.is_empty() {
            resp
        } else {
            resp.on_hover_text(tooltip)
        }
    }
}
