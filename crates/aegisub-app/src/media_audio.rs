//! Asynchronous media import. Decoders work off-thread, while device creation
//! and all AppContext mutations remain on the GUI thread.
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Weak};

use aegisub_audio::{
    create_convert_audio_provider, AudioError, AudioProvider, HdCacheAudioProvider,
    PcmAudioProvider,
};
use aegisub_commands::AppContext;
use aegisub_video::VideoProvider;

type AudioResult = Result<Arc<dyn AudioProvider>, AudioError>;

struct Job {
    path: PathBuf,
    follows_video: bool,
    cancelled: Arc<AtomicBool>,
    result: mpsc::Receiver<AudioResult>,
}

impl Drop for Job {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
    }
}

#[derive(Default)]
pub(crate) struct AudioLoader {
    video: Option<Weak<dyn VideoProvider>>,
    job: Option<Job>,
    attached_video_audio: bool,
}

fn decode(path: &Path, dir: &Path, cancelled: &AtomicBool) -> AudioResult {
    match PcmAudioProvider::open(path) {
        Ok(pcm) => create_convert_audio_provider(Arc::new(pcm)),
        Err(AudioError::FileNotFound(msg)) => Err(AudioError::FileNotFound(msg)),
        Err(_) => {
            let cached = HdCacheAudioProvider::decode_file(path, dir, cancelled)?;
            create_convert_audio_provider(Arc::new(cached))
        }
    }
}

impl AudioLoader {
    pub(crate) fn follows_video(&self) -> bool {
        self.job.as_ref().is_some_and(|job| job.follows_video)
    }

    pub(crate) fn take_attached_video_audio(&mut self) -> bool {
        std::mem::take(&mut self.attached_video_audio)
    }

    pub(crate) fn cancel(&mut self) {
        self.job = None;
    }

    pub(crate) fn start(&mut self, ctx: &mut AppContext, path: PathBuf, follows_video: bool) {
        self.cancel();
        let cancelled = Arc::new(AtomicBool::new(false));
        let cancel = cancelled.clone();
        let source = path.clone();
        let (tx, result) = mpsc::channel();
        #[cfg(all(feature = "android", target_os = "android"))]
        let Some(cache_dir) = crate::android::cache_directory() else {
            ctx.set_status("Android audio cache unavailable");
            return;
        };
        #[cfg(not(all(feature = "android", target_os = "android")))]
        let cache_dir = std::env::temp_dir();
        std::thread::spawn(move || {
            let _ = tx.send(decode(&source, &cache_dir, &cancel));
        });
        self.job = Some(Job {
            path,
            follows_video,
            cancelled,
            result,
        });
        ctx.set_status(crate::ui::tr("Loading audio…"));
    }

    pub(crate) fn poll(&mut self, ctx: &mut AppContext) -> bool {
        let attached = ctx.video.async_provider().map(|p| p.provider());
        let changed = match (&self.video, attached) {
            (None, None) => false,
            (Some(last), Some(provider)) => !last.ptr_eq(&Arc::downgrade(provider)),
            _ => true,
        };
        if changed {
            self.video = attached.map(Arc::downgrade);
            if self.follows_video() {
                self.cancel();
            }
            if self.job.is_none()
                && attached.is_some_and(|p| p.has_audio())
                && ctx.options.get_bool("Video/Open Audio").unwrap_or(true)
                && ctx.video_path != ctx.audio_path
            {
                if let Some(path) = ctx.video_path.clone() {
                    self.start(ctx, path, true);
                }
            }
        }
        let Some(job) = &self.job else { return false };
        let path = job.path.clone();
        match job.result.try_recv() {
            Ok(Ok(provider)) => {
                self.attached_video_audio = job.follows_video;
                ctx.attach_audio_provider(provider, Some(path.clone()));
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                ctx.set_status(format!("{} {name}", crate::ui::tr("Loaded audio")));
            }
            Ok(Err(e)) => ctx.set_status(format!("{} {e}", crate::ui::tr("Audio load failed"))),
            Err(mpsc::TryRecvError::Empty) => return true,
            Err(mpsc::TryRecvError::Disconnected) => {
                ctx.set_status(crate::ui::tr("Audio load failed"))
            }
        }
        self.job = None;
        false
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::process::Command;
    use std::time::{Duration, Instant};

    #[test]
    fn video_import_follows_audio_preference_and_rejects_stale_jobs() {
        if Command::new("ffmpeg").arg("-version").output().is_err()
            || Command::new("ffprobe").arg("-version").output().is_err()
        {
            assert!(
                std::env::var_os("GITHUB_ACTIONS").is_none(),
                "CI requires FFmpeg"
            );
            return;
        }
        let path = std::env::temp_dir().join(format!("aegisub-media-{}.mp4", std::process::id()));
        assert!(Command::new("ffmpeg")
            .args([
                "-loglevel",
                "error",
                "-nostdin",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=160x90:rate=24",
                "-f",
                "lavfi",
                "-i",
                "anullsrc=cl=stereo:r=48000",
                "-t",
                "0.5",
                "-c:v",
                "mpeg4",
                "-c:a",
                "aac"
            ])
            .arg(&path)
            .status()
            .unwrap()
            .success());
        let mut ctx = AppContext::new_headless();
        let mut loader = AudioLoader::default();
        ctx.set_bool_option("Video/Open Audio", false);
        ctx.load_video(&path.to_string_lossy()).unwrap();
        assert!(!loader.poll(&mut ctx));
        assert!(ctx.audio.provider().is_none());
        let mut index = crate::media_index::MediaIndex::default();
        let deadline = Instant::now() + Duration::from_secs(10);
        while index.poll(&mut ctx) {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(ctx.keyframes.first(), Some(&0));
        assert_eq!(ctx.video.keyframes(), ctx.keyframes.as_slice());
        ctx.set_bool_option("Video/Open Audio", true);
        ctx.load_video(&path.to_string_lossy()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while loader.poll(&mut ctx) {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(
            ctx.audio_path.as_deref(),
            Some(path.as_path()),
            "{}",
            ctx.status_message
        );
        assert!(ctx.audio.duration_ms() >= 400);
        ctx.close_audio();
        assert!(
            !loader.poll(&mut ctx),
            "closing audio should not re-open it"
        );
        loader.start(&mut ctx, path.clone(), true);
        ctx.close_video();
        assert!(!loader.poll(&mut ctx));
        assert!(ctx.audio.provider().is_none());
        std::fs::remove_file(path).unwrap();
    }
}
