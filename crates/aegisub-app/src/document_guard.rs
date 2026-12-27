//! Keep destructive GUI actions pending while the user decides what to do with
//! unsaved edits. Headless command and test callers retain direct dispatch.
use std::path::{Path, PathBuf};

use aegisub_commands::AppContext;
use egui::{Align2, Color32, Context, Id, Order, Sense, ViewportCommand};

use super::AegisubAppState;
use crate::ui::tr;

#[derive(Debug, PartialEq)]
pub(super) enum Action {
    Command(String),
    File(PathBuf),
    Close,
}

#[derive(Default)]
pub(super) struct Guard {
    pub enabled: bool,
    pending: Option<Action>,
    saving: Option<i32>,
    failure: Option<String>,
    closing: bool,
}

enum Choice {
    Save,
    Discard,
    Cancel,
}

impl Guard {
    pub fn new(enabled: bool) -> Self {
        Self {
            enabled,
            ..Default::default()
        }
    }

    fn ask(&mut self, action: Action) -> bool {
        if self.pending.is_none() {
            self.pending = Some(action);
        }
        true
    }

    pub fn command(&mut self, ctx: &AppContext, command: &str) -> bool {
        if !self.enabled || !ctx.subs.is_modified() {
            return false;
        }
        let action = match command {
            "subtitle/close" | "app/exit" => Action::Close,
            "subtitle/new"
            | "subtitle/open"
            | "subtitle/open/charset"
            | "subtitle/open/video"
            | "subtitle/open/autosave" => Action::Command(command.to_owned()),
            _ => {
                // Snapshot the target, since saving first changes MRU ordering.
                let Some(index) = command
                    .strip_prefix("recent/subtitle/")
                    .and_then(|s| s.parse().ok())
                else {
                    return false;
                };
                let Ok(target) = ctx.mru.get_entry("Subtitle", index) else {
                    return false;
                };
                Action::File(target.into())
            }
        };
        self.ask(action)
    }

    pub fn file(&mut self, ctx: &AppContext, path: &Path) -> bool {
        if !self.enabled || !ctx.subs.is_modified() {
            return false;
        }
        let raw = path.to_string_lossy();
        if [
            "aegisub-sync://",
            "aegisub://",
            "ws://",
            "wss://",
            "https://",
            "http://",
        ]
        .iter()
        .any(|prefix| raw.starts_with(*prefix))
        {
            return false;
        }
        let ext = path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if matches!(
            ext.as_str(),
            "mkv"
                | "mka"
                | "mks"
                | "mp4"
                | "avi"
                | "webm"
                | "mov"
                | "y4m"
                | "ts"
                | "m2ts"
                | "flv"
                | "wav"
                | "flac"
                | "mp3"
                | "ogg"
                | "opus"
                | "m4a"
                | "aac"
                | "w64"
        ) {
            return false;
        }
        self.ask(Action::File(path.to_owned()))
    }

    pub fn intercept_close(&mut self, ctx: &AppContext, ui: &Context) {
        if self.enabled
            && !self.closing
            && ctx.subs.is_modified()
            && ui.input(|i| i.viewport().close_requested())
        {
            ui.send_viewport_cmd(ViewportCommand::CancelClose);
            self.ask(Action::Close);
        }
    }

    pub fn active(&self) -> bool {
        self.pending.is_some()
    }

    fn dismiss(&mut self) -> Option<Action> {
        self.failure = None;
        self.saving = None;
        self.pending.take()
    }

    fn after_save(&mut self, ctx: &AppContext, busy: bool) -> Option<Action> {
        let revision = self.saving?;
        if busy {
            return None;
        }
        if revision == ctx.subs.commit_id() && !ctx.subs.is_modified() {
            return self.dismiss();
        }
        self.saving = None;
        self.failure = Some(tr("The document is still unsaved."));
        None
    }

    fn prompt(&self, ui: &Context, ctx: &AppContext) -> Option<Choice> {
        let screen = ui.screen_rect();
        let mut choice = None;
        egui::Area::new(Id::new("unsaved_document_guard"))
            .order(Order::Foreground)
            .fixed_pos(screen.min)
            .movable(false)
            .show(ui, |overlay| {
                overlay.set_min_size(screen.size());
                overlay.interact(screen, Id::new("unsaved_shield"), Sense::click_and_drag());
                overlay
                    .painter()
                    .rect_filled(screen, 0.0, Color32::from_black_alpha(92));
                let size = egui::vec2((screen.width() - 20.0).clamp(140.0, 398.0), 178.0);
                let card = Align2::CENTER_CENTER.align_size_within_rect(size, screen);
                overlay.allocate_new_ui(egui::UiBuilder::new().max_rect(card), |panel| {
                    egui::Frame::window(panel.style()).show(panel, |panel| {
                        panel.set_width((size.x - 26.0).max(110.0));
                        panel.heading(tr("Save changes?"));
                        let name = ctx
                            .subs
                            .filename()
                            .and_then(Path::file_name)
                            .and_then(|s| s.to_str())
                            .map(String::from)
                            .unwrap_or_else(|| tr("Untitled"));
                        panel.add(egui::Label::new(name).truncate());
                        panel.label(tr("Discarding will lose the current edits."));
                        if let Some(error) = &self.failure {
                            panel.colored_label(panel.visuals().error_fg_color, error);
                        }
                        panel.separator();
                        panel.horizontal_wrapped(|buttons| {
                            buttons.spacing_mut().interact_size.y = 38.0;
                            if self.saving.is_some() {
                                buttons.spinner();
                                buttons.label(tr("Writing document…"));
                            } else {
                                if buttons.button(tr("Save")).clicked() {
                                    choice = Some(Choice::Save);
                                }
                                if buttons.button(tr("Discard")).clicked() {
                                    choice = Some(Choice::Discard);
                                }
                            }
                            if buttons.button(tr("Cancel")).clicked() {
                                choice = Some(Choice::Cancel);
                            }
                        });
                    });
                });
            });
        if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            return Some(Choice::Cancel);
        }
        choice
    }
}

impl AegisubAppState {
    fn continue_after_prompt(&mut self, ui: &Context, action: Action) {
        match action {
            Action::Command(command) => self.execute_confirmed_command(&command),
            Action::File(path) => self.open_confirmed_path(&path),
            Action::Close => {
                self.guard.closing = true;
                ui.send_viewport_cmd(ViewportCommand::Close);
            }
        }
    }

    pub(super) fn show_unsaved_prompt(&mut self, ui: &Context) {
        if !self.guard.active() {
            return;
        }
        #[cfg(all(feature = "android", target_os = "android"))]
        let busy = self.android.busy();
        #[cfg(not(all(feature = "android", target_os = "android")))]
        let busy = false;
        if let Some(action) = self.guard.after_save(&self.ctx, busy) {
            self.continue_after_prompt(ui, action);
            ui.request_repaint();
            return;
        }
        match self.guard.prompt(ui, &self.ctx) {
            Some(Choice::Save) => {
                self.guard.failure = None;
                self.guard.saving = Some(self.ctx.subs.commit_id());
                #[cfg(all(feature = "android", target_os = "android"))]
                self.android.save(&mut self.ctx);
                #[cfg(feature = "desktop")]
                {
                    let can_save = |p: &Path| {
                        self.ctx
                            .format_registry
                            .get_writer(p)
                            .is_ok_and(|w| w.can_save(self.ctx.subs.file()))
                    };
                    let target = self
                        .ctx
                        .subs
                        .filename()
                        .filter(|p| can_save(p))
                        .map(Path::to_owned)
                        .or_else(|| {
                            crate::ui::native_save_file(
                                &tr("Save Subtitles As"),
                                "subtitles.ass",
                                "ASS",
                                &["ass"],
                            )
                        });
                    if let Some(mut path) = target {
                        if path.extension().is_none() {
                            path.set_extension("ass");
                        }
                        if can_save(&path) {
                            if let Err(e) = self.ctx.save_subtitles(Some(&path)) {
                                self.guard.saving = None;
                                self.guard.failure = Some(e.to_string());
                            }
                        } else {
                            self.guard.saving = None;
                            self.guard.failure = Some(tr("Choose ASS to preserve all edits."));
                        }
                    } else {
                        self.guard.saving = None;
                    }
                }
                ui.request_repaint();
            }
            Some(Choice::Discard) => {
                if let Some(action) = self.guard.dismiss() {
                    self.continue_after_prompt(ui, action);
                }
                ui.request_repaint();
            }
            Some(Choice::Cancel) => {
                self.guard.dismiss();
                ui.request_repaint();
            }
            None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aegisub_ass::CommitType;

    #[test]
    fn pending_actions_require_an_explicit_discard_or_confirmed_save() {
        let mut ctx = AppContext::new_headless();
        let mut guard = Guard {
            enabled: true,
            ..Default::default()
        };
        assert!(!guard.command(&ctx, "subtitle/new"));
        ctx.subs.file_mut().events[0].text = "keep".into();
        ctx.subs.commit("edit", CommitType::DIAG_TEXT, None);
        assert!(!guard.file(&ctx, Path::new("preview.mp4")));
        assert!(guard.file(&ctx, Path::new("other.ass")));
        assert!(guard.command(&ctx, "app/exit"));
        assert_eq!(guard.dismiss(), Some(Action::File("other.ass".into())));
        assert!(ctx.subs.is_modified());
        assert!(guard.command(&ctx, "subtitle/new"));
        guard.saving = Some(ctx.subs.commit_id());
        assert_eq!(guard.after_save(&ctx, true), None);
        assert_eq!(guard.after_save(&ctx, false), None);
        assert!(guard.active());
        guard.saving = Some(ctx.subs.commit_id());
        ctx.subs.mark_saved();
        assert_eq!(
            guard.after_save(&ctx, false),
            Some(Action::Command("subtitle/new".into()))
        );
        assert!(!guard.active());
    }
}
