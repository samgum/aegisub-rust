//! Upstream command artwork, with native-resolution variants for high DPI displays.

use std::collections::HashMap;
use std::io::Cursor;

use egui::load::SizedTexture;
use egui::{ColorImage, Context, Image, Response, TextureHandle, TextureOptions, Ui, Vec2};

macro_rules! command_images {
    ($($command:literal => $file:literal,)*) => {
        pub const EMBEDDED_ICONS: &[(&str, &[u8])] = &[
            $(($command, include_bytes!(concat!("../../../../assets/bitmaps/button/", $file, "_16.png"))),)*
        ];
        fn high_resolution(key: &str, size: u8) -> Option<&'static [u8]> {
            match key {
                $($command => Some(match size {
                    20 => include_bytes!(concat!("../../../../assets/bitmaps/button/", $file, "_20.png")).as_slice(),
                    24 => include_bytes!(concat!("../../../../assets/bitmaps/button/", $file, "_24.png")).as_slice(),
                    _ => include_bytes!(concat!("../../../../assets/bitmaps/button/", $file, "_32.png")).as_slice(),
                }),)*
                _ => None,
            }
        }
    };
}

command_images! {
    "am/manager" => "automation_toolbutton",
    "am/meta" => "automation_toolbutton",
    "app/about" => "about_menu",
    "app/language" => "languages_menu",
    "app/log" => "about_menu",
    "app/new_window" => "new_window_menu",
    "app/options" => "options_button",
    "app/toggle/global_hotkeys" => "toggle_audio_medusa",
    "audio/close" => "close_audio_menu",
    "audio/commit" => "button_audio_commit",
    "audio/go_to" => "button_audio_goto",
    "audio/karaoke" => "kara_mode",
    "audio/open" => "open_audio_menu",
    "audio/open/video" => "open_audio_from_video_menu",
    "audio/opt/autocommit" => "toggle_audio_autocommit",
    "audio/opt/autonext" => "toggle_audio_nextcommit",
    "audio/opt/autoscroll" => "toggle_audio_autoscroll",
    "audio/opt/spectrum" => "toggle_audio_spectrum",
    "audio/opt/vertical_link" => "toggle_audio_link",
    "audio/play/line" => "button_playline",
    "audio/play/selection" => "button_playsel",
    "audio/play/selection/after" => "button_playfivehafter",
    "audio/play/selection/before" => "button_playfivehbefore",
    "audio/play/selection/begin" => "button_playfirstfiveh",
    "audio/play/selection/end" => "button_playlastfiveh",
    "audio/play/to_end" => "button_playtoend",
    "audio/stop" => "button_stop",
    "edit/color/outline" => "button_color_three",
    "edit/color/primary" => "button_color_one",
    "edit/color/secondary" => "button_color_two",
    "edit/color/shadow" => "button_color_four",
    "edit/find_replace" => "find_button",
    "edit/font" => "button_fontname",
    "edit/line/copy" => "copy_button",
    "edit/line/cut" => "cut_button",
    "edit/line/delete" => "delete_button",
    "edit/line/paste" => "paste_button",
    "edit/redo" => "redo_button",
    "edit/style/bold" => "button_bold",
    "edit/style/italic" => "button_italics",
    "edit/style/strikeout" => "button_strikeout",
    "edit/style/underline" => "button_underline",
    "edit/undo" => "undo_button",
    "grid/line/next/create" => "button_audio_commit",
    "grid/swap" => "arrow_sort",
    "grid/tag/cycle_hiding" => "toggle_tag_hiding",
    "help/bugs" => "bugtracker_button",
    "help/contents" => "contents_button",
    "help/irc" => "irc_button",
    "help/video" => "about_menu",
    "help/website" => "website_button",
    "keyframe/close" => "close_keyframes_menu",
    "keyframe/open" => "open_keyframes_menu",
    "keyframe/save" => "save_keyframes_menu",
    "subtitle/attachment" => "attach_button",
    "subtitle/close" => "new_toolbutton",
    "subtitle/find" => "find_button",
    "subtitle/find/next" => "find_next_menu",
    "subtitle/new" => "new_toolbutton",
    "subtitle/open" => "open_toolbutton",
    "subtitle/open/charset" => "open_with_toolbutton",
    "subtitle/properties" => "properties_toolbutton",
    "subtitle/save" => "save_toolbutton",
    "subtitle/save/as" => "save_as_toolbutton",
    "subtitle/select/visible" => "select_visible_button",
    "subtitle/spellcheck" => "spellcheck_toolbutton",
    "time/frame/current" => "shift_to_frame",
    "time/lead/in" => "button_leadin",
    "time/lead/out" => "button_leadout",
    "time/next" => "button_next",
    "time/prev" => "button_prev",
    "time/shift" => "shift_times_toolbutton",
    "time/snap/end_video" => "subend_to_video",
    "time/snap/scene" => "snap_subs_to_scene",
    "time/snap/start_video" => "substart_to_video",
    "timecode/close" => "close_timecodes_menu",
    "timecode/open" => "open_timecodes_menu",
    "timecode/save" => "save_timecodes_menu",
    "tool/export" => "export_menu",
    "tool/font_collector" => "font_collector_button",
    "tool/line/select" => "select_lines_button",
    "tool/lyrics_scroll" => "timing_processor_toolbutton",
    "tool/resampleres" => "resample_toolbutton",
    "tool/style/assistant" => "styling_toolbutton",
    "tool/style/manager" => "style_toolbutton",
    "tool/time/fix_common_errors" => "timing_processor_toolbutton",
    "tool/time/kanji" => "kara_timing_copier",
    "tool/time/postprocess" => "timing_processor_toolbutton",
    "tool/time/stitch" => "shift_times_toolbutton",
    "tool/translation_assistant" => "translation_toolbutton",
    "video/close" => "close_video_menu",
    "video/detach" => "detach_video_menu",
    "video/details" => "show_video_details_menu",
    "video/jump" => "jumpto_button",
    "video/jump/end" => "video_to_subend",
    "video/jump/start" => "video_to_substart",
    "video/open" => "open_video_menu",
    "video/open/dummy" => "use_dummy_video_menu",
    "video/opt/autoscroll" => "toggle_video_autoscroll",
    "video/pause" => "button_pause",
    "video/play" => "button_play",
    "video/play/line" => "button_playline",
    "video/stop" => "button_stop",
    "video/tool/clip" => "visual_clip",
    "video/tool/cross" => "visual_standard",
    "video/tool/drag" => "visual_move",
    "video/tool/drag/toggle" => "visual_move_conv_move",
    "video/tool/rotate/xy" => "visual_rotatexy",
    "video/tool/rotate/z" => "visual_rotatez",
    "video/tool/scale" => "visual_scale",
    "video/tool/vclip/bicubic" => "visual_vector_clip_bicubic",
    "video/tool/vclip/convert" => "visual_vector_clip_convert",
    "video/tool/vclip/drag" => "visual_vector_clip_drag",
    "video/tool/vclip/freehand" => "visual_vector_clip_freehand",
    "video/tool/vclip/freehand_smooth" => "visual_vector_clip_freehand_smooth",
    "video/tool/vclip/insert" => "visual_vector_clip_insert",
    "video/tool/vclip/line" => "visual_vector_clip_line",
    "video/tool/vclip/remove" => "visual_vector_clip_remove",
    "video/tool/vector_clip" => "visual_vector_clip",
    "video/zoom/in" => "zoom_in_button",
    "video/zoom/out" => "zoom_out_button",
}

/// Look up the static key and embedded PNG byte slice for a command or icon key.
pub fn lookup_embedded_icon(key: &str) -> Option<(&'static str, &'static [u8])> {
    EMBEDDED_ICONS.iter().find(|&&(k, _)| k == key).copied()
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
            return Err(format!(
                "Unsupported PNG color type after EXPAND: {other:?}"
            ));
        }
    };

    Ok(ColorImage::from_rgba_unmultiplied([w, h], &rgba))
}

/// Lazy GPU texture cache for embedded 16x16 bitmap icons.
#[derive(Default)]
pub struct IconCache {
    textures: HashMap<(&'static str, u8), TextureHandle>,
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
        let (static_key, bytes) = lookup_embedded_icon(key)?;
        let scale = egui_ctx.pixels_per_point();
        let size = if scale <= 1.0 {
            16
        } else if scale <= 1.25 {
            20
        } else if scale <= 1.5 {
            24
        } else {
            32
        };
        if let Some(handle) = self.textures.get(&(static_key, size)) {
            return Some(handle.clone());
        }
        let bytes = if size == 16 {
            bytes
        } else {
            high_resolution(key, size)?
        };
        let img = decode_png_to_color_image(bytes).ok()?;
        let handle = egui_ctx.load_texture(
            format!("aegisub_icon:{static_key}"),
            img,
            TextureOptions::LINEAR,
        );
        self.textures.insert((static_key, size), handle.clone());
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
                    .frame(active)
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
                egui::Button::new(fallback_label).small().min_size(min_size),
            )
        };
        if tooltip.is_empty() {
            resp
        } else {
            resp.on_hover_text(super::tr(tooltip))
        }
    }
}

#[test]
fn all_toolbar_commands_have_artwork() {
    let bars = aegisub_commands::ToolbarConfig::load_default().unwrap();
    for key in bars.all_command_names() {
        assert!(lookup_embedded_icon(key).is_some(), "{key}");
        for size in [20, 24, 32] {
            let img = decode_png_to_color_image(high_resolution(key, size).unwrap()).unwrap();
            assert_eq!(img.size, [size as usize; 2]);
        }
    }
}

pub(crate) fn menu_image(ui: &Ui, key: &str) -> Option<Image<'static>> {
    let (key, bytes) = lookup_embedded_icon(key)?;
    let id = egui::Id::new(("menu-icon", key, ui.ctx().pixels_per_point().to_bits()));
    let texture = if let Some(t) = ui.ctx().data(|d| d.get_temp::<TextureHandle>(id)) {
        t
    } else {
        let data = if ui.ctx().pixels_per_point() > 1.0 {
            high_resolution(key, 32)?
        } else {
            bytes
        };
        let t = ui.ctx().load_texture(
            key,
            decode_png_to_color_image(data).ok()?,
            TextureOptions::LINEAR,
        );
        ui.ctx().data_mut(|d| d.insert_temp(id, t.clone()));
        t
    };
    Some(Image::new(SizedTexture::new(
        texture.id(),
        Vec2::splat(16.0),
    )))
}
