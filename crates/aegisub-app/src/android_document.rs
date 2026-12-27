//! Stage an immutable local snapshot. A successful serialization alone must not
//! mark a document saved: Android still needs to commit it to its URI provider.
use std::path::{Path, PathBuf};

use aegisub_commands::{AppContext, DialogRequest};

pub(crate) struct Write {
    pub path: PathBuf,
    pub commit: Option<i32>,
}

impl Write {
    pub fn acknowledge(self, ctx: &mut AppContext, path: &Path) {
        if self.path != path {
            ctx.set_status("Unexpected document response");
            return;
        }
        if let Some(commit) = self.commit {
            if commit != ctx.subs.commit_id() {
                ctx.set_status("Saved earlier revision. Current edits are unsaved.");
                return;
            }
            ctx.subs.set_filename(Some(self.path));
            ctx.subs.mark_saved();
            let _ = ctx.paths.set_token("?script", path);
            let _ = ctx.mru.add("Subtitle", path.to_string_lossy().into_owned());
        }
        ctx.set_status(crate::ui::tr("Document saved"));
    }
}

pub(crate) fn stage(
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

#[cfg(test)]
mod tests {
    use super::*;
    use aegisub_ass::CommitType;
    use std::fs;

    #[test]
    fn staging_and_acknowledgement_preserve_unsaved_revisions() {
        let mut ctx = AppContext::new_headless();
        ctx.subs.file_mut().events[0].text = "测试 繁體 かな".into();
        ctx.subs.commit("first", CommitType::DIAG_TEXT, None);
        let path =
            std::env::temp_dir().join(format!("aegisub-android-save-{}.ass", std::process::id()));
        let snapshot = path.with_extension("snapshot.ass");
        fs::write(&path, "Original").unwrap();
        let commit = stage(&mut ctx, &DialogRequest::SaveSubtitlesAs, &path, &snapshot).unwrap();
        assert!(commit.is_some());
        assert_eq!(fs::read_to_string(&path).unwrap(), "Original");
        assert!(fs::read_to_string(&snapshot)
            .unwrap()
            .contains("测试 繁體 かな"));
        assert!(ctx.subs.is_modified());
        assert!(ctx.subs.filename().is_none());
        ctx.subs.file_mut().events[0].text.push('!');
        ctx.subs
            .commit("edited while saving", CommitType::DIAG_TEXT, None);
        Write {
            path: path.clone(),
            commit,
        }
        .acknowledge(&mut ctx, &path);
        assert!(ctx.subs.is_modified());
        assert!(ctx.subs.filename().is_none());

        let copy = stage(&mut ctx, &DialogRequest::CollabSaveCopy, &path, &snapshot).unwrap();
        assert!(copy.is_none());
        Write {
            path: path.clone(),
            commit: copy,
        }
        .acknowledge(&mut ctx, &path);
        assert!(ctx.subs.is_modified());
        let commit = stage(&mut ctx, &DialogRequest::SaveSubtitlesAs, &path, &snapshot).unwrap();
        Write {
            path: path.clone(),
            commit,
        }
        .acknowledge(&mut ctx, &snapshot);
        assert!(ctx.subs.is_modified());
        Write {
            path: path.clone(),
            commit,
        }
        .acknowledge(&mut ctx, &path);
        assert!(!ctx.subs.is_modified());
        assert_eq!(ctx.subs.filename(), Some(path.as_path()));
        fs::remove_file(snapshot).unwrap();
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn missing_writer_cannot_mark_a_failed_save_complete() {
        let mut ctx = AppContext::new_headless();
        ctx.subs.file_mut().events[0].text = "unsaved".into();
        ctx.subs.commit("edit", CommitType::DIAG_TEXT, None);
        let invalid = Path::new("target.unknown");
        assert!(stage(&mut ctx, &DialogRequest::SaveSubtitlesAs, invalid, invalid).is_err());
        assert!(ctx.subs.is_modified());
        assert!(ctx.subs.filename().is_none());
    }
}
