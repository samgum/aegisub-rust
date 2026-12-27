//! Exercise actual user-visible textures on a 24 fps, six-second CI fixture.
use crate::AegisubApp;
use eframe::App;
use egui::{Context, ViewportCommand};
use std::{path::PathBuf, time::Instant};

pub(crate) struct Check {
    app: AegisubApp,
    out: PathBuf,
    started: Instant,
    first: Option<Instant>,
    prev: Option<Instant>,
    gaps: Vec<f64>,
    last: i32,
    seeks: Vec<(i32, f64)>,
    seeking: Option<Instant>,
    done: bool,
}

impl Check {
    pub(crate) fn new(cc: &eframe::CreationContext<'_>, input: PathBuf, out: PathBuf) -> Self {
        let mut app = AegisubApp::create(cc, None, false);
        let ctx = &mut app.state.ctx;
        ctx.set_bool_option("Video/Open Audio", false);
        ctx.subs.file_mut().events[0].text = "视频预览 · Frame timing · 再生".into();
        ctx.subs.file_mut().events[0].end = aegisub_core::Time::new(6000);
        ctx.sync_subtitles_provider();
        let started = Instant::now();
        app.state.handle_dropped_path(&input);
        assert!(app.state.ctx.video.is_loaded(), "Failed to open CI video");
        Self {
            app,
            out,
            started,
            first: None,
            prev: None,
            gaps: Vec::new(),
            last: -1,
            seeks: Vec::new(),
            seeking: None,
            done: false,
        }
    }
}

impl App for Check {
    fn update(&mut self, ui: &Context, frame: &mut eframe::Frame) {
        if self.done {
            ui.send_viewport_cmd(ViewportCommand::Close);
            return;
        }
        self.app.update(ui, frame);
        let state = &mut self.app.state;
        let drawn = state.video_state.last_frame_n;
        ui.request_repaint_after(std::time::Duration::from_millis(4));
        if drawn < 0 {
            return;
        }
        let now = Instant::now();
        let Some(start) = self.first else {
            self.first = Some(now);
            self.prev = Some(now);
            self.last = drawn;
            state.execute_command("video/play");
            return;
        };
        let targets = [120, 121, 120, 12, 100];
        if let Some(seek) = self.seeking {
            let wanted = targets[self.seeks.len()];
            if drawn != wanted {
                return;
            }
            self.seeks
                .push((drawn, seek.elapsed().as_secs_f64() * 1000.0));
            if self.seeks.len() == targets.len() {
                self.gaps.sort_by(f64::total_cmp);
                let report = serde_json::json!({
                    "video":"1920x1080 H.264 24 fps",
                    "first_texture_ms":(start-self.started).as_secs_f64()*1000.0,
                    "displayed_frame_changes":self.gaps.len(),
                    "sample_seconds": (self.prev.unwrap()-start).as_secs_f64(),
                    "frame_interval_median_ms":self.gaps[self.gaps.len()/2],
                    "frame_interval_p95_ms":self.gaps[self.gaps.len()*95/100],
                    "seek_frame_and_latency_ms":self.seeks,
                });
                println!("{report}");
                std::fs::write(&self.out, serde_json::to_vec_pretty(&report).unwrap())
                    .expect("write playback report");
                self.done = true;
                ui.send_viewport_cmd(ViewportCommand::Close);
                return;
            }
        } else {
            if drawn != self.last {
                self.gaps
                    .push((now - self.prev.unwrap()).as_secs_f64() * 1000.0);
                self.last = drawn;
                self.prev = Some(now);
            }
            if (now - start).as_secs_f32() < 3.5 {
                return;
            }
            state.execute_command("video/stop");
            assert!(self.gaps.len() >= 2, "video playback stalled");
        }
        self.seeking = Some(now);
        state.ctx.video.jump_to_frame(targets[self.seeks.len()]);
    }
}
