//! Recoverable copies never replace or mark the project as saved.
use crate::ui::tr;
use aegisub_commands::AppContext;
use std::{
    fs::{self, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::mpsc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

pub(crate) fn directory(ctx: &AppContext) -> PathBuf {
    let path = ctx
        .options
        .get_string("Path/Auto/Save")
        .unwrap_or("?state/autosave");
    if path.is_empty() {
        if let Some(parent) = ctx.subs.filename().and_then(Path::parent) {
            return parent.to_owned();
        }
        return ctx.paths.decode("?state/autosave");
    }
    ctx.paths.decode(path)
}

fn write_copy(dir: &Path, name: &str, doc: &aegisub_ass::AssFile) -> io::Result<PathBuf> {
    fs::create_dir_all(dir)?;
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let path = dir.join(format!(
        "{name}.{stamp}.{}.AUTOSAVE.ass",
        std::process::id()
    ));
    let data = aegisub_formats::write_ass_string(doc, true, true);
    let mut writer = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)?;
    if let Err(e) = writer
        .write_all(data.as_bytes())
        .and_then(|_| writer.sync_all())
    {
        drop(writer);
        let _ = fs::remove_file(&path);
        return Err(e);
    }
    Ok(path)
}

#[derive(Default)]
pub(crate) struct Autosave {
    last_run: Option<Instant>,
    saved_revision: Option<i32>,
    pending: Option<(i32, mpsc::Receiver<io::Result<PathBuf>>)>,
}

impl Autosave {
    pub(crate) fn poll(&mut self, ui: &egui::Context, ctx: &mut AppContext) {
        if let Some((rev, rx)) = &self.pending {
            match rx.try_recv() {
                Ok(Ok(path)) => {
                    self.saved_revision = Some(*rev);
                    ctx.set_status(format!("{}  {}", tr("Autosave created"), path.display()));
                }
                Ok(Err(error)) => ctx.set_status(format!("{}  {error}", tr("Auto-save failed"))),
                Err(mpsc::TryRecvError::Disconnected) => ctx.set_status(tr("Auto-save failed")),
                Err(mpsc::TryRecvError::Empty) => return,
            }
            self.pending = None;
        }
        let secs = ctx
            .options
            .get_int("App/Auto/Save Every Seconds")
            .unwrap_or(60);
        if secs <= 0
            || !ctx.options.get_bool("App/Auto/Save").unwrap_or(true)
            || !ctx.subs.is_modified()
        {
            self.last_run = None;
            return;
        }
        let rev = ctx.subs.commit_id();
        if self.saved_revision == Some(rev) {
            return;
        }
        let period = Duration::from_secs(secs as u64);
        let elapsed = self.last_run.get_or_insert_with(Instant::now).elapsed();
        if elapsed < period {
            ui.request_repaint_after(period - elapsed);
            return;
        }
        self.last_run = Some(Instant::now());
        let name = ctx
            .subs
            .filename()
            .and_then(Path::file_name)
            .unwrap_or_else(|| std::ffi::OsStr::new("Untitled"))
            .to_string_lossy()
            .into_owned();
        let dir = directory(ctx);
        let mut doc = ctx.subs.file().clone();
        if let Some(i) = ctx.selection.active_line_idx {
            doc.properties.active_row = i as i32;
        }
        let (tx, rx) = mpsc::channel();
        self.pending = Some((rev, rx));
        let repaint = ui.clone();
        std::thread::spawn(move || {
            let _ = tx.send(write_copy(&dir, &name, &doc));
            repaint.request_repaint();
        });
    }
}

#[test]
fn autosave_keeps_open_file_dirty_and_recovery_picker_uses_configured_folder() {
    use crate::ui::dialogs_standard::StandardDialogsState;
    let dir = tempfile::tempdir().unwrap();
    let mut ctx = AppContext::new_headless();
    ctx.set_string_option("Path/Auto/Save", dir.path().to_string_lossy());
    ctx.subs.file_mut().events[0].text = "日本語 · 字幕".into();
    ctx.subs
        .commit("test", aegisub_ass::CommitType::DIAG_TEXT, None);
    let copy = write_copy(&directory(&ctx), "未命名", ctx.subs.file()).unwrap();
    assert!(ctx.subs.is_modified());
    assert!(ctx.subs.filename().is_none());
    let mut picker = StandardDialogsState::default();
    picker.open_autosave(&ctx);
    assert_eq!(picker.autosave_files, vec![copy.clone()]);
    let mut restored = AppContext::new_headless();
    restored.load_subtitles(&copy, None).unwrap();
    assert_eq!(restored.subs.file().events[0].text, "日本語 · 字幕");
}
