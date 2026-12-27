//! Exercise the same commands as the GUI on a disposable Android emulator.
//! Neither this module nor the companion test IME is part of shipped APKs.
use std::cell::{Cell, RefCell};
use std::time::{Duration, Instant};

use jni::objects::JValue;

use super::Bridge;
use crate::{AegisubAppState, MobileTab};

#[derive(Default)]
enum Phase {
    #[default]
    Start,
    Picking,
    Editing,
    Saving,
    Saved(Instant),
    Playing,
    Played(Instant),
    Video,
    Done,
}

thread_local! {
    static PHASE: RefCell<Phase> = RefCell::new(Phase::Start);
    static REPORTED_EDITOR: Cell<bool> = const { Cell::new(false) };
    static REPORTED_FOCUS: Cell<bool> = const { Cell::new(false) };
}

fn report(text: &str) {
    Bridge::current()
        .call(|env, _| {
            let tag = env.new_string("AegisubSmoke")?;
            let message = env.new_string(text)?;
            env.call_static_method(
                "android/util/Log",
                "i",
                "(Ljava/lang/String;Ljava/lang/String;)I",
                &[JValue::Object(&tag), JValue::Object(&message)],
            )?
            .i()
        })
        .expect("Android smoke log");
}

pub(crate) fn editor(response: &egui::Response) {
    if response.has_focus() && !REPORTED_FOCUS.with(|seen| seen.replace(true)) {
        report("FOCUSED");
    }
    if REPORTED_EDITOR.with(|seen| seen.replace(true)) {
        return;
    }
    let xy = Bridge::current()
        .call(|env, activity| {
            let surface = env
                .get_field(
                    activity,
                    "mSurfaceView",
                    "Lcom/google/androidgamesdk/GameActivity$InputEnabledSurfaceView;",
                )?
                .l()?;
            let location = env.new_int_array(2)?;
            env.call_method(
                surface,
                "getLocationOnScreen",
                "([I)V",
                &[JValue::Object(&location)],
            )?;
            let mut xy = [0, 0];
            env.get_int_array_region(&location, 0, &mut xy)?;
            Ok(xy)
        })
        .unwrap_or([0, 0]);
    let center = response.rect.center();
    let scale = response.ctx.pixels_per_point();
    report(&format!(
        "EDITOR {} {}",
        xy[0] + (center.x * scale) as i32,
        xy[1] + (center.y * scale) as i32
    ));
}

pub(crate) fn update(app: &mut AegisubAppState) {
    PHASE.with(|phase| {
        let mut phase = phase.borrow_mut();
        match *phase {
            Phase::Start => {
                let _ = aegisub_i18n::set_language("zh_CN");
                report("START");
                app.execute_command("subtitle/open");
                *phase = Phase::Picking;
            }
            Phase::Picking
                if app
                    .ctx
                    .active_line()
                    .is_some_and(|line| line.text.contains("字幕验证")) =>
            {
                report("SAF_OPEN");
                app.mobile_tab = MobileTab::Edit;
                *phase = Phase::Editing;
            }
            Phase::Editing
                if app
                    .ctx
                    .active_line()
                    .is_some_and(|line| line.text.contains("输入成功")) =>
            {
                report("IME_COMMIT");
                app.execute_command("subtitle/save");
                *phase = Phase::Saving;
            }
            Phase::Saving if !app.ctx.subs.is_modified() => {
                report("SAF_SAVE");
                app.mobile_tab = MobileTab::Grid;
                *phase = Phase::Saved(Instant::now());
            }
            Phase::Saved(t) if t.elapsed() > Duration::from_secs(4) => {
                app.mobile_tab = MobileTab::Audio;
                app.execute_command("audio/open/noise");
                app.execute_command("audio/play/line");
                *phase = Phase::Playing;
            }
            Phase::Playing if app.ctx.audio.playback_position_ms() > 150 => {
                report("AUDIO_HEAD");
                *phase = Phase::Played(Instant::now());
            }
            Phase::Played(t) if t.elapsed() > Duration::from_secs(4) => {
                app.execute_command("audio/stop");
                app.execute_command("video/open");
                *phase = Phase::Video;
            }
            Phase::Video
                if app.ctx.keyframes.first() == Some(&0)
                    && app
                        .ctx
                        .video
                        .async_provider()
                        .and_then(|p| p.latest_frame())
                        .is_some_and(|(_, frame)| {
                            frame.width == 640
                                && frame.height == 360
                                && frame.data.chunks_exact(4).any(|p| p[0] != p[2])
                        }) =>
            {
                report("KEYFRAME_INDEX");
                report("VIDEO_FRAME");
                *phase = Phase::Done;
            }
            _ => {}
        }
    });
}
