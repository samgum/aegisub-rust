//! Build embedded keyframe indices off the UI thread. A manually opened
//! keyframe list has priority, even when the scan finishes later.
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Weak};

use aegisub_commands::AppContext;
use aegisub_video::VideoProvider;

struct Pending {
    cancel: Arc<AtomicBool>,
    frames: mpsc::Receiver<Vec<i32>>,
}

impl Drop for Pending {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}

#[derive(Default)]
pub(crate) struct MediaIndex {
    source: Option<Weak<dyn VideoProvider>>,
    pending: Option<Pending>,
    embedded: Vec<i32>,
    overridden: bool,
}

impl MediaIndex {
    fn start(&mut self, ctx: &AppContext) {
        let Some(path) = ctx.video_path.clone() else {
            return;
        };
        let Some(video) = ctx.video.async_provider() else {
            return;
        };
        let (tx, frames) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let abort = cancel.clone();
        #[cfg(not(target_os = "android"))]
        {
            if video.provider().decoder_name() != "FFmpeg" {
                return;
            }
            std::thread::spawn(move || {
                if let Ok(keys) =
                    aegisub_video::FfmpegVideoProvider::scan_default_keyframes(&path, &abort)
                {
                    let _ = tx.send(keys);
                }
            });
        }
        #[cfg(all(feature = "android", target_os = "android"))]
        {
            if video.provider().decoder_name() != "Android MediaMetadataRetriever" {
                return;
            }
            let scan = crate::android::keyframe_scan(path);
            std::thread::spawn(move || {
                if !abort.load(Ordering::Acquire) {
                    let _ = tx.send(scan());
                }
            });
        }
        self.pending = Some(Pending { cancel, frames });
    }

    pub(crate) fn poll(&mut self, ctx: &mut AppContext) -> bool {
        let attached = ctx.video.async_provider().map(|p| p.provider());
        let changed = match (&self.source, attached) {
            (None, None) => false,
            (Some(last), Some(provider)) => !last.ptr_eq(&Arc::downgrade(provider)),
            _ => true,
        };
        if changed {
            self.pending = None;
            self.embedded.clear();
            self.source = attached.map(Arc::downgrade);
            self.start(ctx);
        }
        let mut refresh = self.overridden && !ctx.keyframes_from_file;
        self.overridden = ctx.keyframes_from_file;
        if let Some(pending) = &self.pending {
            match pending.frames.try_recv() {
                Ok(mut frames) => {
                    frames.retain(|&n| n >= 0 && n < ctx.video.frame_count());
                    frames.sort_unstable();
                    frames.dedup();
                    self.embedded = frames;
                    refresh = true;
                    self.pending = None;
                }
                Err(mpsc::TryRecvError::Empty) => return true,
                Err(mpsc::TryRecvError::Disconnected) => self.pending = None,
            }
        }
        if refresh && !self.overridden && !self.embedded.is_empty() {
            ctx.keyframes.clone_from(&self.embedded);
            ctx.video.set_keyframes(self.embedded.clone());
            ctx.sync_audio_keyframes_and_video_pos();
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manual_keyframes_take_precedence_until_closed() {
        let mut ctx = AppContext::new_headless();
        ctx.load_video("?dummy:25:100:320:180:0:0:0:c").unwrap();
        let mut index = MediaIndex::default();
        assert!(!index.poll(&mut ctx));
        ctx.keyframes_from_file = true;
        ctx.keyframes = vec![9, 19];
        ctx.video.set_keyframes(ctx.keyframes.clone());
        let (tx, frames) = mpsc::channel();
        tx.send(vec![24, 0, 24, -3, 300]).unwrap();
        index.pending = Some(Pending {
            cancel: Arc::new(AtomicBool::new(false)),
            frames,
        });
        assert!(!index.poll(&mut ctx));
        assert_eq!(ctx.keyframes, [9, 19]);
        ctx.close_keyframes();
        assert!(!index.poll(&mut ctx));
        assert_eq!(ctx.keyframes, [0, 24]);
        assert_eq!(ctx.video.keyframes(), [0, 24]);
        ctx.close_video();
        assert!(!index.poll(&mut ctx));
        assert!(index.embedded.is_empty());
    }
}
