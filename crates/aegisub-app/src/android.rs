//! Bind this android_main invocation to its GameActivity. Never reuse a
//! reference from an earlier activity or look up app classes on native threads.
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use aegisub_commands::{AppContext, DialogRequest};
use jni::errors::Result as JniResult;
use jni::objects::{GlobalRef, JObject, JString, JValue};
use jni::{JNIEnv, JavaVM};
use winit::platform::android::activity::AndroidApp;

use crate::{MkvTrackPickerState, MobileTab};

#[path = "android_audio.rs"]
mod audio;
#[cfg(feature = "android-smoke")]
#[path = "android_smoke.rs"]
pub(crate) mod smoke;
#[path = "android_video.rs"]
mod video;

#[derive(Clone)]
struct Bridge {
    vm: Arc<JavaVM>,
    activity: GlobalRef,
}

thread_local! {
    static ACTIVITY: RefCell<Option<Bridge>> = const { RefCell::new(None) };
}

pub(crate) fn init(app: &AndroidApp) {
    // SAFETY: android-activity supplies the live process VM and a borrowed
    // global reference valid for the duration of app. Create our own global
    // reference for the worker threads before releasing the borrow.
    let vm = unsafe { JavaVM::from_raw(app.vm_as_ptr().cast()) }.expect("Android VM");
    let borrowed = unsafe { JObject::from_raw(app.activity_as_ptr().cast()) };
    let activity = vm
        .attach_current_thread()
        .and_then(|env| env.new_global_ref(&borrowed))
        .expect("GameActivity reference");
    ACTIVITY.with(|current| {
        current.replace(Some(Bridge {
            vm: Arc::new(vm),
            activity,
        }))
    });
}

impl Bridge {
    fn current() -> Self {
        ACTIVITY.with(|current| {
            current
                .borrow()
                .clone()
                .expect("GameActivity not initialized")
        })
    }

    fn call<T>(
        &self,
        f: impl FnOnce(&mut JNIEnv<'_>, &JObject<'_>) -> JniResult<T>,
    ) -> JniResult<T> {
        let mut env = self.vm.attach_current_thread()?;
        let result = env.with_local_frame(16, |env| f(env, self.activity.as_obj()));
        if result.is_err() && env.exception_check()? {
            env.exception_clear()?;
        }
        result
    }

    fn take(&self, method: &str) -> JniResult<Option<String>> {
        self.call(|env, activity| {
            let obj = env
                .call_method(activity, method, "()Ljava/lang/String;", &[])?
                .l()?;
            if obj.is_null() {
                return Ok(None);
            }
            let text = JString::from(obj);
            let value: String = env.get_string(&text)?.into();
            Ok(Some(value))
        })
    }
}

struct Write {
    path: PathBuf,
    commit: Option<i32>,
}

#[derive(Default)]
pub(crate) struct Platform {
    picker: Option<DialogRequest>,
    writing: Option<Write>,
    charset: String,
    charset_file: Option<PathBuf>,
    input_focus: Option<egui::Id>,
    audio_failed: Arc<AtomicBool>,
}

impl Platform {
    pub(crate) fn attach_audio(&self, ctx: &mut AppContext) {
        if let Some(pull) = ctx.audio.player().and_then(|p| p.pull_handle()) {
            let provider = Arc::clone(pull.provider());
            let player = audio::Player::new(pull, Bridge::current(), self.audio_failed.clone());
            ctx.audio.set_audio(Some(provider), Some(Box::new(player)));
        }
    }

    pub(crate) fn input(&mut self, ctx: &egui::Context, input: &mut egui::RawInput) {
        let focused = ctx.memory(|m| m.focused());
        let bridge = Bridge::current();
        if focused != self.input_focus {
            self.input_focus = focused;
            let _ = bridge.call(|env, a| env.call_method(a, "resetInput", "()V", &[])?.v());
        }
        if focused.is_none() {
            return;
        }
        while let Ok(Some(change)) = bridge.take("consumeInput") {
            let Some((removed, text)) = change.split_once(':') else {
                continue;
            };
            for _ in 0..removed.parse::<usize>().unwrap_or(0) {
                for pressed in [true, false] {
                    input.events.push(egui::Event::Key {
                        key: egui::Key::Backspace,
                        physical_key: None,
                        pressed,
                        repeat: false,
                        modifiers: egui::Modifiers::NONE,
                    });
                }
            }
            if !text.is_empty() {
                input.events.push(egui::Event::Text(text.into()));
            }
        }
    }

    fn busy(&self) -> bool {
        self.picker.is_some() || self.writing.is_some() || self.charset_file.is_some()
    }

    pub(crate) fn request(&mut self, req: &DialogRequest, ctx: &mut AppContext) -> bool {
        use DialogRequest::*;
        let default_name = match req {
            OpenSubtitles | OpenSubtitlesCharset | OpenVideo | OpenAudio | OpenKeyframes
            | OpenTimecodes => None,
            SaveSubtitlesAs => Some("subtitles.ass"),
            CollabSaveCopy => Some("collab_copy.ass"),
            SaveAudioClip => Some("clip.wav"),
            SaveKeyframes => Some("keyframes.txt"),
            SaveTimecodes => Some("timecodes.txt"),
            SaveFrameSnapshot { .. } => Some("snapshot.png"),
            _ => return false,
        };
        if self.busy() {
            ctx.set_status("A document operation is still in progress");
            return true;
        }
        let result = Bridge::current().call(|env, a| {
            if let Some(name) = default_name {
                let name = env.new_string(name)?;
                env.call_method(
                    a,
                    "createDocument",
                    "(Ljava/lang/String;)V",
                    &[JValue::Object(&name)],
                )?
                .v()
            } else {
                let media = matches!(req, OpenVideo | OpenAudio);
                env.call_method(a, "openDocument", "(Z)V", &[JValue::Bool(media.into())])?
                    .v()
            }
        });
        match result {
            Ok(()) => self.picker = Some(req.clone()),
            Err(e) => ctx.set_status(format!("Android document picker failed: {e}")),
        }
        true
    }

    pub(crate) fn save(&mut self, ctx: &mut AppContext) {
        if self.busy() {
            ctx.set_status("A document operation is still in progress");
            return;
        }
        if let Some(path) = ctx.subs.filename().map(Path::to_owned) {
            let mapped = Bridge::current()
                .call(|env, a| {
                    let name = env.new_string(path.to_string_lossy().as_ref())?;
                    env.call_method(
                        a,
                        "hasDestination",
                        "(Ljava/lang/String;)Z",
                        &[JValue::Object(&name)],
                    )?
                    .z()
                })
                .unwrap_or(false);
            let lossless = ctx
                .format_registry
                .get_writer(&path)
                .is_ok_and(|writer| writer.can_save(ctx.subs.file()));
            if mapped && lossless {
                self.write(ctx, &DialogRequest::SaveSubtitlesAs, path);
                return;
            }
        }
        self.request(&DialogRequest::SaveSubtitlesAs, ctx);
    }

    fn write(&mut self, ctx: &mut AppContext, req: &DialogRequest, path: PathBuf) {
        let Some(name) = path.file_name() else {
            ctx.set_status("Invalid document name");
            return;
        };
        let snapshot = path.with_file_name(format!(".pending-{}", name.to_string_lossy()));
        let result = stage(ctx, req, &path, &snapshot).and_then(|commit| {
            Bridge::current()
                .call(|env, a| {
                    let name = env.new_string(path.to_string_lossy().as_ref())?;
                    let source = env.new_string(snapshot.to_string_lossy().as_ref())?;
                    env.call_method(
                        a,
                        "writeDocument",
                        "(Ljava/lang/String;Ljava/lang/String;)V",
                        &[JValue::Object(&name), JValue::Object(&source)],
                    )?
                    .v()
                })
                .map_err(|e| e.to_string())?;
            Ok(Write { path, commit })
        });
        match result {
            Ok(pending) => {
                self.writing = Some(pending);
                ctx.set_status("Writing document…");
            }
            Err(e) => ctx.set_status(format!("Save failed: {e}")),
        }
    }

    pub(crate) fn poll(
        &mut self,
        egui: &egui::Context,
        ctx: &mut AppContext,
        picker: &mut MkvTrackPickerState,
        tab: &mut MobileTab,
    ) -> Option<PathBuf> {
        // JNI callbacks can arrive after onResume and after the last touch event.
        egui.request_repaint_after(Duration::from_millis(if self.input_focus.is_some() {
            30
        } else {
            150
        }));
        if self.audio_failed.swap(false, Ordering::AcqRel) {
            ctx.set_status("Android audio output failed");
        }
        if let Some(path) = self.charset_file.clone() {
            let mut open = true;
            let mut load = false;
            egui::Window::new("Character encoding")
                .open(&mut open)
                .show(egui, |ui| {
                    ui.text_edit_singleline(&mut self.charset);
                    load = ui.button("Open").clicked();
                });
            if load {
                let charset = self.charset.trim();
                let encoding = (!charset.is_empty()).then_some(charset);
                if let Err(e) = ctx.load_subtitles(&path, encoding) {
                    ctx.set_status(format!("Open failed: {e}"));
                } else {
                    *tab = MobileTab::Grid;
                }
            }
            if load || !open {
                self.charset_file = None;
            }
        }
        let bridge = Bridge::current();
        while let Ok(Some(event)) = bridge.take("consumeEvent") {
            let (kind, data) = event.split_once(':').unwrap_or((&event, ""));
            let path = PathBuf::from(data);
            match kind {
                "PAUSE" => {
                    ctx.audio.stop();
                    ctx.video.stop();
                }
                "INTENT" => return Some(path),
                "INTENT_ERROR" => ctx.set_status("Cannot read the shared document"),
                "CANCEL" => {
                    self.picker = None;
                }
                "ERROR" => {
                    self.picker = None;
                    self.writing = None;
                    ctx.set_status("Document provider failed. Check permissions or use Save As.");
                }
                "OPEN" => {
                    let Some(req) = self.picker.take() else {
                        continue;
                    };
                    let result = match req {
                        DialogRequest::OpenVideo => {
                            let result = video::open(ctx, &path, bridge.clone());
                            picker.probe_video_path(&path, ctx);
                            result.map(|_| MobileTab::Video)
                        }
                        DialogRequest::OpenAudio => ctx
                            .load_audio(data)
                            .map(|_| MobileTab::Audio)
                            .map_err(|e| e.to_string()),
                        DialogRequest::OpenSubtitles => ctx
                            .load_subtitles(&path, None)
                            .map(|_| MobileTab::Grid)
                            .map_err(|e| e.to_string()),
                        DialogRequest::OpenSubtitlesCharset => {
                            self.charset = "UTF-8".into();
                            self.charset_file = Some(path);
                            continue;
                        }
                        DialogRequest::OpenKeyframes => ctx
                            .load_keyframes(&path)
                            .map(|_| *tab)
                            .map_err(|e| e.to_string()),
                        DialogRequest::OpenTimecodes => ctx
                            .load_timecodes(&path)
                            .map(|_| *tab)
                            .map_err(|e| e.to_string()),
                        _ => continue,
                    };
                    match result {
                        Ok(next) => *tab = next,
                        Err(e) => ctx.set_status(format!("Open failed: {e}")),
                    }
                }
                "READY" => {
                    if let Some(req) = self.picker.take() {
                        self.write(ctx, &req, path);
                    }
                }
                "SAVED" => {
                    let Some(write) = self.writing.take() else {
                        continue;
                    };
                    if write.path != path {
                        ctx.set_status("Unexpected document response");
                        continue;
                    }
                    // Never mark subsequent edits (or a newly opened document) saved.
                    if let Some(commit) = write.commit {
                        if commit != ctx.subs.commit_id() {
                            ctx.set_status("Saved earlier revision. Current edits are unsaved.");
                            continue;
                        }
                        ctx.subs.set_filename(Some(path.clone()));
                        ctx.subs.mark_saved();
                        let _ = ctx.paths.set_token("?script", &path);
                        let _ = ctx.mru.add("Subtitle", data.to_owned());
                    }
                    ctx.set_status("Document saved");
                }
                _ => {}
            }
        }
        None
    }
}

fn stage(
    ctx: &mut AppContext,
    req: &DialogRequest,
    path: &Path,
    snapshot: &Path,
) -> Result<Option<i32>, String> {
    use DialogRequest::*;
    match req {
        SaveSubtitlesAs | CollabSaveCopy => {
            let writer = ctx
                .format_registry
                .get_writer(path)
                .map_err(|e| e.to_string())?;
            let fps = ctx.active_framerate();
            let charset = ctx
                .options
                .get_string("App/Save Charset")
                .unwrap_or("UTF-8");
            let mut file = ctx.subs.file().clone();
            if let Some(active) = ctx.selection.active_line_idx {
                file.properties.active_row = active as i32;
            }
            writer
                .write_file(&file, snapshot, &fps, Some(charset))
                .map_err(|e| e.to_string())?;
            let update = matches!(req, SaveSubtitlesAs) && writer.can_save(&file);
            return Ok(update.then(|| ctx.subs.commit_id()));
        }
        SaveAudioClip => {
            let provider = ctx.audio.provider().ok_or("No audio loaded")?;
            let range = ctx.active_audio_primary_range();
            aegisub_audio::save_audio_clip(provider.as_ref(), snapshot, range.begin(), range.end())
                .map_err(|e| e.to_string())?;
        }
        SaveKeyframes => aegisub_core::keyframe::save_keyframes(snapshot, &ctx.keyframes)
            .map_err(|e| e.to_string())?,
        SaveTimecodes => ctx
            .active_framerate()
            .save(snapshot, ctx.video.frame_count().max(0) as usize)
            .map_err(|e| e.to_string())?,
        SaveFrameSnapshot { raw, subs_only } => {
            crate::app::write_video_snapshot(ctx, snapshot, *raw, *subs_only)
                .map_err(|e| e.to_string())?
        }
        _ => return Err("Unsupported save action".into()),
    }
    Ok(None)
}
