//! Run the actual Lua VM off the GUI thread. Synchronous Lua dialog calls wait
//! on a reply channel while egui keeps processing input and drawing the form.
use super::{automation::show_config, tr, AppContext, CommandRegistry, StandardDialogsState};
use aegisub_ass::{AssFile, AssStyle, ProjectProperties};
use aegisub_automation::{
    AutomationHost, ConfigDialogSpec, DialogResponse, MacroRunResult, ProgressEvent, ScriptManager,
    TextExtents, VideoSize,
};
use aegisub_commands::LuaMacroCommand;
use parking_lot::Mutex;
use std::sync::{mpsc, Arc};
use std::time::Duration;

#[derive(Default)]
struct Progress {
    title: String,
    task: String,
    percent: f64,
    cancelled: bool,
}

struct Form {
    spec: ConfigDialogSpec,
    reply: mpsc::Sender<DialogResponse>,
}

enum Request {
    Form(Form),
    #[cfg(feature = "desktop")]
    File(Picker),
}

#[cfg(feature = "desktop")]
struct Picker {
    title: String,
    dir: String,
    filename: String,
    wildcard: String,
    save: bool,
    multiple: bool,
    reply: mpsc::Sender<Option<Vec<String>>>,
}

#[cfg(feature = "desktop")]
impl Picker {
    fn show(self) {
        let mut picker = rfd::FileDialog::new().set_title(&self.title);
        if !self.dir.is_empty() {
            picker = picker.set_directory(&self.dir);
        }
        if !self.filename.is_empty() {
            picker = picker.set_file_name(&self.filename);
        }
        let parts: Vec<_> = self.wildcard.split('|').collect();
        for pair in parts.chunks_exact(2) {
            let extensions: Vec<_> = pair[1]
                .split(';')
                .filter_map(|pat| pat.trim().strip_prefix("*."))
                .collect();
            if !extensions.is_empty() {
                picker = picker.add_filter(pair[0], &extensions);
            }
        }
        let paths = if self.save {
            picker.save_file().map(|p| vec![p])
        } else if self.multiple {
            picker.pick_files()
        } else {
            picker.pick_file().map(|p| vec![p])
        };
        let _ = self.reply.send(paths.map(|files| {
            files
                .into_iter()
                .map(|p| p.to_string_lossy().into_owned())
                .collect()
        }));
    }
}

struct GuiHost {
    inner: Arc<dyn AutomationHost>,
    requests: mpsc::Sender<Request>,
    progress: Arc<Mutex<Progress>>,
}

#[cfg(feature = "desktop")]
impl GuiHost {
    fn pick(
        &self,
        title: &str,
        dir: &str,
        filename: &str,
        wildcard: &str,
        save: bool,
        multiple: bool,
    ) -> Option<Vec<String>> {
        if self.is_progress_cancelled() {
            return None;
        }
        let (reply, rx) = mpsc::channel();
        self.requests
            .send(Request::File(Picker {
                title: title.into(),
                dir: dir.into(),
                filename: filename.into(),
                wildcard: wildcard.into(),
                save,
                multiple,
                reply,
            }))
            .ok()?;
        rx.recv().ok().flatten()
    }
}

impl AutomationHost for GuiHost {
    fn display_dialog(&self, spec: &ConfigDialogSpec) -> DialogResponse {
        let (reply, rx) = mpsc::channel();
        if self.is_progress_cancelled()
            || self
                .requests
                .send(Request::Form(Form {
                    spec: spec.clone(),
                    reply,
                }))
                .is_err()
        {
            return DialogResponse::default();
        }
        rx.recv().unwrap_or_default()
    }

    #[cfg(feature = "desktop")]
    fn open_dialog(
        &self,
        message: &str,
        dir: &str,
        file: &str,
        wildcard: &str,
        multiple: bool,
        _must_exist: bool,
    ) -> Option<Vec<String>> {
        self.pick(message, dir, file, wildcard, false, multiple)
    }

    #[cfg(feature = "desktop")]
    fn save_dialog(
        &self,
        message: &str,
        dir: &str,
        file: &str,
        wildcard: &str,
        _prompt_overwrite: bool,
    ) -> Option<String> {
        self.pick(message, dir, file, wildcard, true, false)?.pop()
    }

    fn progress_callback(&self, event: ProgressEvent) {
        let mut state = self.progress.lock();
        match event {
            ProgressEvent::Title(title) => state.title = title,
            ProgressEvent::Task(task) => state.task = task,
            ProgressEvent::Progress(value) => state.percent = value,
            ProgressEvent::Log(_) => {} // MacroRunResult retains logs in order.
        }
    }
    fn is_progress_cancelled(&self) -> bool {
        self.progress.lock().cancelled
    }
    fn status_text(&self, text: &str) {
        self.progress.lock().task = text.to_owned();
    }
    fn text_extents(
        &self,
        style: &AssStyle,
        text: &str,
    ) -> aegisub_automation::Result<TextExtents> {
        self.inner.text_extents(style, text)
    }
    fn trace_level(&self) -> i32 {
        self.inner.trace_level()
    }
    fn video_size(&self) -> Option<VideoSize> {
        self.inner.video_size()
    }
    fn keyframes(&self) -> Option<Vec<i32>> {
        self.inner.keyframes()
    }
    fn frame_from_ms(&self, ms: i32) -> Option<i32> {
        self.inner.frame_from_ms(ms)
    }
    fn ms_from_frame(&self, frame: i32) -> Option<i32> {
        self.inner.ms_from_frame(frame)
    }
    fn file_name(&self) -> Option<String> {
        self.inner.file_name()
    }
    fn decode_path(&self, path: &str) -> String {
        self.inner.decode_path(path)
    }
    fn make_absolute_path(&self, path: &str, base: &str) -> String {
        self.inner.make_absolute_path(path, base)
    }
    fn project_properties(&self) -> Option<ProjectProperties> {
        self.inner.project_properties()
    }
    fn audio_selection(&self) -> Option<(i32, i32)> {
        self.inner.audio_selection()
    }
    fn clipboard_get(&self) -> Option<String> {
        self.inner.clipboard_get()
    }
    fn clipboard_set(&self, text: &str) -> bool {
        self.inner.clipboard_set(text)
    }
}

struct Outcome {
    scripts: ScriptManager,
    file: AssFile,
    result: Result<MacroRunResult, String>,
}

pub(super) struct ScriptTask {
    display: String,
    commit: i32,
    worker: std::thread::JoinHandle<Outcome>,
    requests: mpsc::Receiver<Request>,
    progress: Arc<Mutex<Progress>>,
    form: Option<Form>,
}

impl StandardDialogsState {
    pub(crate) fn start_script(
        &mut self,
        ctx: &mut AppContext,
        registry: &CommandRegistry,
        name: &str,
    ) {
        if self.script_task.is_some() || !registry.validate(name, ctx) {
            return;
        }
        let Some(reference) = ctx.automation.find_macro_by_command(name) else {
            return;
        };
        let display = reference.feature.name.replace('&', "");
        let commit = ctx.subs.commit_id();
        let mut file = ctx.subs.file().clone();
        let selected = ctx.selection.sorted_selection();
        let active = ctx.selection.active_line_idx;
        let (tx, requests) = mpsc::channel();
        let progress = Arc::new(Mutex::new(Progress {
            title: display.clone(),
            ..Progress::default()
        }));
        let host = Arc::new(GuiHost {
            inner: ctx.make_automation_host(),
            requests: tx,
            progress: progress.clone(),
        });
        // Preserve the loaded Lua states and their local variables between runs.
        let scripts = std::mem::take(&mut ctx.automation);
        let worker = std::thread::spawn(move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                scripts
                    .run_macro(&reference, &mut file, &selected, active, host)
                    .map_err(|error| error.to_string())
            }))
            .unwrap_or_else(|_| Err(tr("Script execution failed.")));
            Outcome {
                scripts,
                file,
                result,
            }
        });
        self.script_task = Some(ScriptTask {
            display,
            commit,
            worker,
            requests,
            progress,
            form: None,
        });
    }

    /// The script owns the manager and an isolated document while this modal is active.
    pub(crate) fn poll_script(&mut self, egui: &egui::Context, ctx: &mut AppContext) -> bool {
        let Some(mut task) = self.script_task.take() else {
            return false;
        };
        if task.worker.is_finished() {
            self.finish_script(ctx, task);
            return false;
        }
        if let Ok(request) = task.requests.try_recv() {
            match request {
                Request::Form(form) => task.form = Some(form),
                #[cfg(feature = "desktop")]
                Request::File(picker) => picker.show(),
            }
        }
        egui::CentralPanel::default().show(egui, |ui| {
            ui.vertical_centered(|ui| {
                ui.set_max_width(680.0);
                ui.add_space(24.0);
                {
                    let progress = task.progress.lock();
                    ui.heading(&progress.title);
                    if !progress.task.is_empty() {
                        ui.label(&progress.task);
                    }
                    ui.add(
                        egui::ProgressBar::new((progress.percent / 100.0) as f32).show_percentage(),
                    );
                }
                if ui.button(tr("Stop Script")).clicked() {
                    task.progress.lock().cancelled = true;
                    task.form = None;
                }
            });
        });
        if let Some(form) = task.form.as_mut() {
            let mut open = true;
            let mut button = None;
            egui::Window::new(&task.display)
                .id(egui::Id::new("automation-dialog"))
                .open(&mut open)
                .collapsible(false)
                .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
                .default_width(490.0)
                .vscroll(true)
                .show(egui, |ui| {
                    show_config(ui, &mut form.spec);
                    ui.separator();
                    ui.horizontal_wrapped(|ui| {
                        if form.spec.buttons.is_empty() {
                            if ui.button(tr("OK")).clicked() {
                                button = Some(Some(String::new()));
                            }
                            if ui.button(tr("Cancel")).clicked() {
                                button = Some(None);
                            }
                        } else {
                            for b in &form.spec.buttons {
                                if ui.button(&b.label).clicked() {
                                    button = Some(
                                        (b.id.as_deref() != Some("cancel"))
                                            .then(|| b.label.clone()),
                                    );
                                }
                            }
                        }
                    });
                });
            if !open || egui.input(|input| input.key_pressed(egui::Key::Escape)) {
                button = Some(None);
            }
            if let Some(choice) = button {
                let mut response = form.spec.default_response();
                response.button = choice;
                let _ = form.reply.send(response);
                task.form = None;
            }
        }
        self.script_task = Some(task);
        egui.request_repaint_after(Duration::from_millis(33));
        true
    }

    fn finish_script(&mut self, ctx: &mut AppContext, task: ScriptTask) {
        match task.worker.join() {
            Ok(Outcome {
                scripts,
                file,
                result,
            }) => {
                ctx.automation = scripts;
                match result {
                    Ok(mut result) => {
                        for log in result.logs.drain(..) {
                            self.push_log(log);
                        }
                        result.cancelled |= task.progress.lock().cancelled;
                        if ctx.subs.commit_id() != task.commit {
                            ctx.set_status(tr("Document changed. Script result discarded."));
                        } else {
                            if !result.cancelled && result.commit_bits != 0 {
                                *ctx.subs.file_mut() = file;
                            }
                            LuaMacroCommand::apply_result(ctx, &task.display, result);
                        }
                    }
                    Err(error) => ctx.set_status(error),
                }
            }
            Err(_) => ctx.set_status(tr("Script execution failed.")),
        }
        self.automation_status = ctx.status_message.clone();
        self.push_log(self.automation_status.clone());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn form_waits_for_user_and_only_applies_confirmed_text() {
        let mut ctx = AppContext::new_headless();
        ctx.automation.add_local_script_source("interactive.lua", r#"
            aegisub.register_macro("Form", "Wait for a real reply", function(subs, sel)
                local pressed, result = aegisub.dialog.display(
                    {{class="edit", name="word", value="default"}}, {"Apply", "Close"}, {cancel="Close"})
                if not pressed then aegisub.cancel() end
                local line = subs[sel[1]]
                line.text = result.word
                subs[sel[1]] = line
                aegisub.set_undo_point("Dialog edit")
            end)
        "#);
        let mut registry = CommandRegistry::new();
        registry.register_lua_macros(&ctx.automation);
        let mut state = StandardDialogsState::default();
        for confirm in [false, true] {
            let before = ctx.subs.commit_id();
            state.start_script(&mut ctx, &registry, "automation/lua/interactive/Form");
            let task = state.script_task.take().unwrap();
            let request = task.requests.recv_timeout(Duration::from_secs(5)).unwrap();
            let form = match request {
                Request::Form(form) => form,
                #[cfg(feature = "desktop")]
                Request::File(_) => panic!("expected a configuration form"),
            };
            assert!(!task.worker.is_finished());
            assert_eq!(ctx.subs.file().events[0].text, "");
            let mut response = form.spec.default_response();
            response.button = confirm.then(|| "Apply".to_string());
            response.values.insert(
                "word".into(),
                aegisub_automation::ConfigValue::String("字幕".into()),
            );
            form.reply.send(response).unwrap();
            state.finish_script(&mut ctx, task);
            assert_eq!(
                ctx.subs.file().events[0].text,
                if confirm { "字幕" } else { "" }
            );
            assert_eq!(ctx.subs.commit_id() != before, confirm);
            assert!(ctx
                .automation
                .find_macro_by_command("automation/lua/interactive/Form")
                .is_some());
        }
        assert!(ctx.subs.undo());
        assert_eq!(ctx.subs.file().events[0].text, "");
    }
}
