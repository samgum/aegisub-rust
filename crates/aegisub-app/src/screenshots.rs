//! Capture the actual eframe framebuffer. Only install sample data for an explicit QA launch.
use crate::{ui::preferences::PrefPage, AegisubApp, MobileTab};
use aegisub_formats::{AssSubtitleFormat, SubtitleFormat};
use eframe::App;
use egui::{Context, ViewportCommand};
use std::{path::PathBuf, sync::Arc};

const SCENES: &[&str] = &[
    "01-zh-CN",
    "02-zh-TW",
    "03-en",
    "04-style",
    "05-translate",
    "06-analysis",
    "07-lrc-ttml",
    "08-furigana",
    "09-lyrics",
    "10-collaboration",
    "11-color",
    "12-general",
    "13-styles",
    "14-audio",
    "15-video",
    "16-interface",
    "17-colors",
    "18-hotkeys",
    "19-backup",
    "20-automation",
    "21-advanced-audio",
    "22-advanced-video",
    "23-zoom",
    "24-mobile-grid",
    "25-mobile-edit",
    "26-mobile-video",
    "27-mobile-audio",
    "28-mobile-tools",
    "29-laptop",
    "30-timing",
];

pub(crate) struct Suite {
    app: AegisubApp,
    out: PathBuf,
    scene: usize,
    settled: usize,
    waiting: bool,
}

impl Suite {
    pub(crate) fn new(cc: &eframe::CreationContext<'_>, out: PathBuf) -> Self {
        std::fs::create_dir_all(&out).expect("create screenshot directory");
        let mut app = AegisubApp::create(cc, None, false);
        let state = &mut app.state;
        let mut file = aegisub_ass::AssFile::new();
        AssSubtitleFormat::default()
            .read_str(
                &mut file,
                include_str!("../../../assets/samples/harbour.ass"),
                &Default::default(),
            )
            .expect("sample ASS");
        assert_eq!(file.events.len(), 15);
        state.ctx.subs.reset(file, None);
        state.ctx.sync_subtitles_provider();
        state.ctx.refresh_original_text();
        state
            .ctx
            .load_video("?dummy:25:1200:1280:720:42:86:112:c")
            .expect("sample video");
        state.ctx.video.jump_to_frame(38);
        state
            .ctx
            .load_audio("dummy-audio:noise?sr=44100&bd=16&ch=1&ln=2116800")
            .expect("sample audio");
        state.ctx.sync_audio_timing_from_selection();
        state.execute_command("audio/karaoke");
        state.execute_command("video/tool/drag");
        state.ctx.video_overscan = true;
        state.ctx.set_bool_option("App/Call Tips", true);
        state.ctx.edit_cursor_pos = 8;
        state.ctx.set_status("");
        state.dialogs.sgmy.lrc_text =
            "[00:00.00]天亮了，渡船就要靠岸了。\n[00:04.12]港の灯りが見える？".into();
        Self {
            app,
            out,
            scene: 0,
            settled: 0,
            waiting: false,
        }
    }

    fn setup(&mut self, ctx: &Context) {
        let state = &mut self.app.state;
        state.dialogs.close_all();
        aegisub_i18n::set_language(match self.scene {
            1 => "zh_TW",
            2 => "en_US",
            _ => "zh_CN",
        })
        .expect("localization catalog");
        state.ctx.audio_spectrum_mode = self.scene != 2 && self.scene != 26;
        match self.scene {
            3 => state
                .dialogs
                .standard
                .open_style_editor(&state.ctx, "Default"),
            4 => state.dialogs.sgmy.ai_translate_open = true,
            5 => state.dialogs.sgmy.ai_analysis_open = true,
            6 => state.dialogs.sgmy.lrc_editor_open = true,
            7 => state.dialogs.sgmy.furigana_open = true,
            8 => state.dialogs.sgmy.lyric_scroll_open = true,
            9 => state.dialogs.sgmy.collab_panel_open = true,
            10 => state.dialogs.standard.color_picker_open = true,
            i @ 11..=21 => {
                state.dialogs.preferences.open_from(&state.ctx);
                state.dialogs.preferences.page = PrefPage::ALL[i - 11];
            }
            22 => {
                state.execute_command("video/zoom/200");
                state.ctx.video.set_pan_offset(0.0, -445.0);
            }
            i @ 23..=27 => {
                state.ctx.video.fit_window();
                state.mobile_tab = MobileTab::ALL[i - 23];
                ctx.send_viewport_cmd(ViewportCommand::InnerSize(egui::vec2(412.0, 880.0)));
            }
            28 | 29 => {
                ctx.send_viewport_cmd(ViewportCommand::InnerSize(egui::vec2(1366.0, 768.0)));
                if self.scene == 29 {
                    state.dialogs.sgmy.ai_timing_open = true;
                }
            }
            _ => {}
        }
    }
}

impl App for Suite {
    fn update(&mut self, ctx: &Context, frame: &mut eframe::Frame) {
        if self.scene == SCENES.len() {
            ctx.send_viewport_cmd(ViewportCommand::Close);
            return;
        }
        if self.waiting {
            let result = ctx.input(|i| {
                i.events.iter().find_map(|event| match event {
                    egui::Event::Screenshot { image, .. } => Some(Arc::clone(image)),
                    _ => None,
                })
            });
            if let Some(img) = result {
                let name = SCENES[self.scene];
                let [w, h] = img.size;
                assert!(
                    match self.scene {
                        0..=22 => w >= 1500,
                        23..=27 => w < 860,
                        _ => w >= 1200,
                    },
                    "unexpected dimensions {w}x{h} for {name}"
                );
                let path = self.out.join(format!("{name}.png"));
                let output =
                    std::io::BufWriter::new(std::fs::File::create(&path).expect("open screenshot"));
                let mut encoder = png::Encoder::new(output, w as u32, h as u32);
                encoder.set_color(png::ColorType::Rgba);
                let bytes: Vec<u8> = img.pixels.iter().flat_map(|c| c.to_array()).collect();
                let mut png = encoder.write_header().expect("write header");
                png.write_image_data(&bytes).expect("write pixels");
                png.finish().expect("flush PNG");
                println!("Captured {} ({w}x{h})", path.display());
                self.scene += 1;
                self.settled = 0;
                self.waiting = false;
                if self.scene == SCENES.len() {
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                    return;
                }
            }
        }
        if self.settled == 0 {
            self.setup(ctx);
        }
        self.app.update(ctx, frame);
        if self.app.state.video_state.texture.is_some() {
            self.settled += 1;
        }
        if self.settled >= 6 && !self.waiting {
            ctx.send_viewport_cmd(ViewportCommand::Screenshot);
            self.waiting = true;
        }
        ctx.request_repaint();
    }
}
