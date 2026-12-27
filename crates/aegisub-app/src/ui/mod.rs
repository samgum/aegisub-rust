//! Modular `egui` UI widgets, panels, and dialogs for `aegisub-app`.

pub mod audio_box;
pub mod dialogs_sgmy;
pub mod dialogs_standard;
pub mod edit_box;
pub mod grid;
pub mod icons;
pub mod preferences;
mod timing_result;
pub mod video_box;

use std::path::PathBuf;

use aegisub_core::Color;

/// Strip `&` mnemonic markers from Aegisub menu/command labels (preserving literal `&&`).
pub fn strip_mnemonic(label: &str) -> String {
    let mut out = String::with_capacity(label.len());
    let mut chars = label.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '&' {
            if chars.peek() == Some(&'&') {
                out.push('&');
                chars.next();
            }
        } else {
            out.push(ch);
        }
    }
    out
}

/// Convert an Aegisub [`Color`] (where `a = 0` is opaque in ASS) to an opaque/alpha `egui::Color32`.
///
/// For UI configuration colors (`Color/Subtitle Grid/...`, etc.), `a` is ignored when `0`
/// and treated as fully opaque.
#[inline]
pub fn color_to_egui_opaque(c: Color) -> egui::Color32 {
    egui::Color32::from_rgb(c.r, c.g, c.b)
}

/// Convert an ASS [`Color`] (where `a = 0` is opaque, `a = 255` is fully transparent) to `egui::Color32`.
#[inline]
pub fn ass_color_to_egui(c: Color) -> egui::Color32 {
    egui::Color32::from_rgba_unmultiplied(c.r, c.g, c.b, 255u8.saturating_sub(c.a))
}

/// Convert an `egui::Color32` back into an ASS [`Color`] (`a = 0` opaque, `255` transparent).
#[inline]
pub fn egui_to_ass_color(c: egui::Color32) -> Color {
    Color::new(c.r(), c.g(), c.b(), 255u8.saturating_sub(c.a()))
}

/// Convert a desktop native file picker request (or return `None` when native dialogs are unavailable).
pub fn native_open_file(title: &str, filter_name: &str, extensions: &[&str]) -> Option<PathBuf> {
    #[cfg(feature = "desktop")]
    {
        let mut dlg = rfd::FileDialog::new().set_title(title);
        if !extensions.is_empty() {
            dlg = dlg.add_filter(filter_name, extensions);
        }
        dlg.pick_file()
    }
    #[cfg(not(feature = "desktop"))]
    {
        let _ = (title, filter_name, extensions);
        None
    }
}

/// Native save file picker on desktop, or `None` on Android/non-desktop builds.
pub fn native_save_file(
    title: &str,
    default_name: &str,
    filter_name: &str,
    extensions: &[&str],
) -> Option<PathBuf> {
    #[cfg(feature = "desktop")]
    {
        let mut dlg = rfd::FileDialog::new()
            .set_title(title)
            .set_file_name(default_name);
        if !extensions.is_empty() {
            dlg = dlg.add_filter(filter_name, extensions);
        }
        dlg.save_file()
    }
    #[cfg(not(feature = "desktop"))]
    {
        let _ = (title, default_name, filter_name, extensions);
        None
    }
}

/// Native folder picker on desktop, or `None` on Android/non-desktop builds.
pub fn native_pick_folder(title: &str) -> Option<PathBuf> {
    #[cfg(feature = "desktop")]
    {
        rfd::FileDialog::new().set_title(title).pick_folder()
    }
    #[cfg(not(feature = "desktop"))]
    {
        let _ = title;
        None
    }
}

/// Supplemental strings for egui controls without an upstream gettext entry.
pub(crate) fn tr(key: &str) -> String {
    use std::{collections::HashMap, sync::OnceLock};
    type Labels = HashMap<&'static str, [&'static str; 2]>;
    static ZH: OnceLock<Labels> = OnceLock::new();
    let language = aegisub_i18n::current_language();
    if matches!(language.as_str(), "zh_CN" | "zh_TW") {
        let labels = ZH.get_or_init(|| {
            include_str!("../../../../assets/po/gui-zh.tsv")
                .lines()
                .filter_map(|line| {
                    let mut fields = line.split('\t');
                    Some((fields.next()?, [fields.next()?, fields.next()?]))
                })
                .collect()
        });
        if let Some(pair) = labels.get(key) {
            return pair[usize::from(language == "zh_TW")].to_string();
        }
    }
    let text = aegisub_i18n::tr(key);
    if text == key && key.contains('&') {
        aegisub_i18n::tr_ctx("Menu bar", key)
    } else {
        text
    }
}

pub(crate) fn menu_title(raw: &str) -> String {
    let label = strip_mnemonic(&tr(raw));
    if matches!(aegisub_i18n::current_language().as_str(), "zh_CN" | "zh_TW") {
        if let Some(key) = raw.split_once('&').and_then(|(_,s)| s.chars().next()) {
            return format!("{label}({})",key.to_ascii_uppercase());
        }
    }
    label
}
