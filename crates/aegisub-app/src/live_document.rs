//! Keep the editor and the collaboration engine on the same version of the document.
use crate::{ui::dialogs_sgmy::ass_file_to_shadow, AegisubAppState};
use aegisub_ass::{AssDialogue, AssExtradataEntry, AssFile, AssInfo, AssStyle, CommitType};
use aegisub_collab::{DocumentShadow, SyncUidGenerator};
use aegisub_commands::AppContext;
use aegisub_core::{Time, TimeMode};
use std::collections::{HashMap, HashSet};

#[derive(Default)]
pub(crate) struct LiveDocument {
    revision: Option<i32>,
    uids: Option<SyncUidGenerator>,
    peer: u32,
}

pub(crate) fn assign_ids(file: &mut AssFile, generator: &mut SyncUidGenerator) {
    let mut reserved: HashSet<u64> = file.events.iter().map(|line| line.sync_uid).collect();
    let mut seen = HashSet::new();
    for line in &mut file.events {
        if line.sync_uid == 0 || !seen.insert(line.sync_uid) {
            loop {
                let candidate = generator.next_uid();
                if reserved.insert(candidate) {
                    line.sync_uid = candidate;
                    seen.insert(candidate);
                    break;
                }
            }
        }
    }
}

fn import(ctx: &mut AppContext, shadow: &DocumentShadow, initial: bool) -> Result<(), String> {
    let styles = shadow
        .styles_raw
        .iter()
        .map(|s| AssStyle::parse_ass(s).map_err(|e| e.to_string()))
        .collect::<Result<Vec<_>, _>>()?;
    let previous = ctx.subs.file();
    let active_uid = ctx.active_line().map(|l| l.sync_uid);
    let selected: HashSet<_> = ctx
        .selection
        .selected_indices
        .iter()
        .filter_map(|&i| previous.events.get(i).map(|l| l.sync_uid))
        .collect();
    let old: HashMap<_, _> = previous.events.iter().map(|l| (l.sync_uid, l)).collect();
    let mut events = Vec::with_capacity(shadow.line_order.len());
    for &uid in &shadow.line_order {
        let d = shadow
            .lines
            .get(&uid)
            .ok_or("Missing dialogue in collaboration snapshot")?;
        let mut line = old
            .get(&uid)
            .copied()
            .cloned()
            .unwrap_or_else(AssDialogue::new);
        line.sync_uid = uid;
        line.comment = d.comment;
        line.layer = d.layer;
        line.margin = d.margin;
        line.start = Time::new(d.start_ms);
        line.end = Time::new(d.end_ms);
        line.style.clone_from(&d.style);
        line.actor.clone_from(&d.actor);
        line.effect.clone_from(&d.effect);
        line.text.clone_from(&d.text);
        line.extradata_ids.clone_from(&d.extradata_ids);
        events.push(line);
    }
    let mut next = if initial {
        AssFile::new()
    } else {
        previous.clone()
    };
    next.events = events;
    next.styles = styles;
    next.info = shadow
        .info
        .iter()
        .map(|(k, v)| AssInfo::new(k.as_str(), v.as_str()))
        .collect();
    next.extradata = shadow
        .extradata
        .iter()
        .map(|e| AssExtradataEntry {
            id: e.id,
            key: e.key.clone(),
            value: e.value.clone(),
        })
        .collect();
    next.next_extradata_id = shadow.next_extradata_id;
    if initial {
        // A room document must never inherit a local file's save target or undo stack.
        ctx.subs.reset(next, None);
    } else {
        *ctx.subs.file_mut() = next;
        ctx.subs.commit(
            "Collaboration update",
            CommitType::DIAG_ADDREM
                | CommitType::DIAG_FULL
                | CommitType::STYLES
                | CommitType::SCRIPTINFO,
            None,
        );
    }
    let rows = &ctx.subs.file().events;
    let mut indices: std::collections::BTreeSet<_> = rows
        .iter()
        .enumerate()
        .filter(|(_, l)| selected.contains(&l.sync_uid))
        .map(|(i, _)| i)
        .collect();
    let active = rows
        .iter()
        .position(|l| Some(l.sync_uid) == active_uid)
        .or_else(|| indices.first().copied())
        .or_else(|| (!rows.is_empty()).then_some(0));
    if let Some(i) = active {
        indices.insert(i);
    }
    ctx.selection.set_selection(indices, active);
    ctx.clamp_selection();
    ctx.refresh_original_text();
    ctx.sync_audio_timing_from_selection();
    ctx.sync_subtitles_provider();
    Ok(())
}

impl AegisubAppState {
    pub(crate) fn receive_shadow(&mut self, snapshot: bool) {
        if !self.collab.document_synced() {
            return;
        }
        let initial = snapshot && !self.collab.is_host() && self.live.revision.is_none();
        if initial && self.ctx.subs.is_modified() {
            self.collab.leave("Unsaved edits");
            self.collab_transport.stop();
            self.ctx
                .set_status(crate::ui::tr("Save your current project before joining."));
            return;
        }
        if !initial
            && self.live.revision == Some(self.ctx.subs.commit_id())
            && ass_file_to_shadow(self.ctx.subs.file()) == *self.collab.shadow()
        {
            return;
        }
        if let Err(e) = import(&mut self.ctx, self.collab.shadow(), initial) {
            self.collab.leave("Invalid snapshot");
            self.collab_transport.stop();
            self.ctx.set_status(e);
            return;
        }
        self.live.revision = Some(self.ctx.subs.commit_id());
        self.grid_state.scroll_to_active = true;
        self.video_state.invalidate();
    }

    pub(crate) fn submit_editor_changes(&mut self) {
        if !self.collab.is_active() {
            self.live = LiveDocument::default();
            self.ctx.collab_locked_lines.clear();
            self.ctx.collab_voice_url = None;
            return;
        }
        if !self.collab.document_synced() {
            return;
        }
        if self.live.revision.is_none() && !self.collab.is_host() {
            return;
        }
        let peer = self.collab.self_peer_id().max(1);
        if self.live.peer != peer {
            self.live.peer = peer;
            self.live.uids = Some(SyncUidGenerator::new(peer));
        }
        let revision = self.ctx.subs.commit_id();
        if self.live.revision != Some(revision) {
            assign_ids(self.ctx.subs.file_mut(), self.live.uids.as_mut().unwrap());
            let shadow = ass_file_to_shadow(self.ctx.subs.file());
            let description = self
                .ctx
                .subs
                .undo_description()
                .unwrap_or("Edit subtitles")
                .to_string();
            match self
                .collab
                .submit_local_document_change(description, shadow)
            {
                Ok(_) => self.live.revision = Some(revision),
                Err(reason) => {
                    self.receive_shadow(false);
                    self.ctx.set_status(reason);
                }
            }
        }
    }

    pub(crate) fn sync_presence_and_locks(&mut self, now_ms: i64) {
        if !self.collab.is_active() || !self.collab.document_synced() {
            return;
        }
        let current = self.ctx.active_line().map_or(0, |l| l.sync_uid);
        let ms = if self.ctx.video.is_loaded() {
            self.ctx
                .video
                .time_at_frame(self.ctx.video.frame_n(), TimeMode::Exact)
        } else {
            -1
        };
        self.collab.update_local_presence(now_ms, current, ms);
        self.ctx.collab_voice_url = self.collab.voice_room_url();
        self.ctx.collab_locked_lines.clear();
        if !self.collab.engine().line_locks.is_empty() {
            for (i, line) in self.ctx.subs.file().events.iter().enumerate() {
                if self.collab.line_lock_owner(line.sync_uid).is_some() {
                    self.ctx.collab_locked_lines.insert(i);
                }
            }
        }
    }

    pub(crate) fn room_command(&mut self, name: &str) -> bool {
        if !self.collab.is_active() {
            return false;
        }
        match name {
            "collab/leave" => {
                self.collab.leave("Left by user");
                self.collab_transport.stop();
                self.ctx.collab_active = false;
                self.submit_editor_changes();
            }
            "edit/undo" | "edit/redo" if self.collab.document_synced() => {
                if name == "edit/undo" {
                    self.collab.undo();
                } else {
                    self.collab.redo();
                }
                self.receive_shadow(false);
            }
            "collab/lock_selected" | "collab/unlock_selected" => {
                let uids: Vec<_> = self
                    .ctx
                    .selection
                    .selected_indices
                    .iter()
                    .filter_map(|&i| self.ctx.subs.file().events.get(i).map(|l| l.sync_uid))
                    .collect();
                if let Err(reason) = self
                    .collab
                    .set_line_locks(&uids, name == "collab/lock_selected")
                {
                    self.ctx.set_status(reason);
                }
            }
            _ => return false,
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn host_edits_reach_controller_and_roundtrip_without_echo() {
        let mut gui = AegisubAppState::new_headless();
        assign_ids(gui.ctx.subs.file_mut(), &mut SyncUidGenerator::new(1));
        let shadow = ass_file_to_shadow(gui.ctx.subs.file());
        gui.collab
            .start_lan_host("CI", "127.0.0.1", 36921, Default::default(), shadow);
        gui.pump_collab_events();
        let first = gui.ctx.subs.file().events[0].sync_uid;
        let mut line = AssDialogue::new();
        line.text = "新行".into();
        gui.ctx.subs.file_mut().events.insert(0, line);
        gui.ctx.subs.commit("insert", CommitType::DIAG_ADDREM, None);
        gui.pump_collab_events();
        let next = gui.collab.shadow().line_order[0];
        assert_ne!(first, next);
        assert_eq!(gui.collab.shadow().lines[&next].text, "新行");
        gui.execute_command("edit/undo");
        assert_eq!(gui.ctx.subs.file().events.len(), 1);
        gui.execute_command("edit/redo");
        assert_eq!(gui.ctx.subs.file().events[0].sync_uid, next);
        let rev = gui.collab.revision();
        gui.pump_collab_events();
        assert_eq!(gui.collab.revision(), rev);
        gui.execute_command("collab/leave");
        assert!(!gui.collab.is_active());
    }
}
