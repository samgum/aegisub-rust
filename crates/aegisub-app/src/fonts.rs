//! Select a face, not just a file. Several platforms ship all locales in one TTC.
use ab_glyph::{Font, FontRef};
use aegisub_render::{FontFileLister, FontInfo, BUNDLED_CJK_FONT};
use egui::{FontData, FontDefinitions, FontFamily, FontId, TextStyle};

fn system_face(lang: &str, faces: &[FontInfo]) -> Option<FontData> {
    let regional = match lang {
        "zh_TW" | "zh_HK" => [
            "Microsoft JhengHei UI",
            "Microsoft JhengHei",
            "PingFang TC",
            "Noto Sans CJK TC",
        ],
        "ja" | "ja_JP" => [
            "Meiryo UI",
            "Hiragino Sans",
            "Noto Sans CJK JP",
            "Yu Gothic UI",
        ],
        "ko" | "ko_KR" => [
            "Malgun Gothic",
            "Apple SD Gothic Neo",
            "Noto Sans CJK KR",
            "Noto Sans KR",
        ],
        _ => [
            "Microsoft YaHei UI",
            "Microsoft YaHei",
            "PingFang SC",
            "Noto Sans CJK SC",
        ],
    };
    let alternatives = [
        "Noto Sans SC",
        "Source Han Sans SC",
        "Source Han Sans CN",
        "Source Han Sans",
        "WenQuanYi Micro Hei",
        "Droid Sans Fallback",
        "Noto Sans CJK JP",
        "Meiryo",
    ];
    for name in regional.into_iter().chain(alternatives) {
        for face in faces
            .iter()
            .filter(|f| !f.bold && !f.italic && f.family.eq_ignore_ascii_case(name))
        {
            let Ok(bytes) = std::fs::read(&face.path) else {
                continue;
            };
            let Ok(font) = FontRef::try_from_slice_and_index(&bytes, face.index) else {
                continue;
            };
            if font.glyph_id('中').0 == 0 {
                continue;
            }
            let em = font.units_per_em().unwrap_or(1000.0);
            let scale = (0.90 * font.height_unscaled() / em).clamp(1.0, 1.32);
            let mut data = FontData::from_owned(bytes);
            data.index = face.index;
            data.tweak.scale = scale;
            return Some(data);
        }
    }
    None
}

fn definitions(system: Option<FontData>) -> FontDefinitions {
    let mut fonts = FontDefinitions::default();
    let mut fallback = Vec::new();
    if let Some(data) = system {
        fonts.font_data.insert("platform-cjk".into(), data);
        fallback.push("platform-cjk".to_owned());
    }
    let mut noto = FontData::from_static(BUNDLED_CJK_FONT);
    noto.tweak.scale = 1.29;
    fonts.font_data.insert("noto-cjk".into(), noto);
    fallback.push("noto-cjk".to_owned());
    for family in [FontFamily::Proportional, FontFamily::Monospace] {
        // Keep the native Latin face and fixed-width digits, ahead of emoji fallback.
        let chain = fonts.families.entry(family).or_default();
        chain.splice(chain.len().min(1)..chain.len().min(1), fallback.clone());
    }
    fonts
}

pub fn install_cjk_fallback_fonts(ctx: &egui::Context) {
    let mut lister = FontFileLister::new();
    #[cfg(target_os = "android")]
    for dir in ["/system/fonts", "/product/fonts", "/system_ext/fonts"] {
        lister.load_fonts_dir(dir);
    }
    #[cfg(target_os = "macos")]
    lister.load_fonts_dir("/System/Library/AssetsV2/com_apple_MobileAsset_Font7");
    #[cfg(not(any(target_os = "android", target_os = "macos")))]
    let _ = &mut lister;
    let system = system_face(&aegisub_i18n::current_language(), &lister.list_fonts());
    ctx.set_fonts(definitions(system));
    ctx.style_mut(|style| {
        for (kind, font) in [
            (TextStyle::Small, FontId::proportional(13.5)),
            (TextStyle::Body, FontId::proportional(15.5)),
            (TextStyle::Button, FontId::proportional(15.5)),
            (TextStyle::Monospace, FontId::monospace(14.5)),
            (TextStyle::Heading, FontId::proportional(20.0)),
        ] {
            style.text_styles.insert(kind, font);
        }
        style.spacing.item_spacing = egui::vec2(5.0, 4.0);
        style.spacing.interact_size.y = 23.0;
    });
}

#[test]
fn bundled_cjk_covers_both_families_without_a_font_directory() {
    let ctx = egui::Context::default();
    ctx.set_fonts(definitions(None));
    let _ = ctx.run(Default::default(), |ctx| {
        ctx.fonts(|f| {
            for id in [FontId::monospace(15.0), FontId::proportional(15.0)] {
                assert!(f.has_glyphs(
                    &id,
                    "简体字幕編輯器繁體臺灣時間軸日本語ふりがなカタカナ한글"
                ));
            }
            let mono = FontId::monospace(15.0);
            assert_eq!(f.glyph_width(&mono, '0'), f.glyph_width(&mono, '1'));
        });
    });
}
