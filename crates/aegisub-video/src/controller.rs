//! Asynchronous video decoding worker (`AsyncVideoProvider`) and playback/navigation
//! state machine (`VideoController`).

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc};
use std::thread::{self, JoinHandle};
use std::time::Instant;

use aegisub_core::{Framerate, HeaderColorspace, TimeMode};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

use crate::frame::VideoFrame;
use crate::provider::VideoProvider;
use crate::Result;

/// Callback invoked when an asynchronous frame decode completes.
pub type FrameCallback = Arc<dyn Fn(i32, Result<Arc<VideoFrame>>) + Send + Sync>;

/// Predefined and custom video display aspect ratio modes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum AspectRatioType {
    /// Native video aspect ratio (DAR if present, else `width / height`).
    #[default]
    Default = 0,
    /// Standard 4:3 fullscreen (`1.333...`).
    Full = 1,
    /// Widescreen 16:9 (`1.777...`).
    Wide = 2,
    /// Cinematic 2.35:1 (`2.35`).
    Cinematic = 3,
    /// User-specified custom aspect ratio (clamped to `[0.5, 5.0]`).
    Custom = 4,
}

enum AsyncRequest {
    RequestFrame {
        frame: i32,
        version: u64,
        playback: bool,
        callback: Option<FrameCallback>,
    },
    SetColorSpace {
        cs: HeaderColorspace,
    },
    Shutdown,
}

/// Threaded asynchronous video provider using a monotonic version counter to drop stale seeks.
///
/// Mirrors upstream `AsyncVideoProvider` (`src/async_video_provider.cpp`).
pub struct AsyncVideoProvider {
    source_id: u64,
    error: Arc<Mutex<Option<(i32, String)>>>,
    provider: Arc<dyn VideoProvider>,
    version: Arc<AtomicU64>,
    tx: mpsc::Sender<AsyncRequest>,
    worker: Option<JoinHandle<()>>,
    persistent_callback: Arc<Mutex<Option<FrameCallback>>>,
    latest_frame: Arc<Mutex<Option<(i32, Arc<VideoFrame>)>>>,
}

impl AsyncVideoProvider {
    /// Spawn a background decoder worker thread wrapping `provider`.
    pub fn new(provider: Arc<dyn VideoProvider>) -> Self {
        let (tx, rx) = mpsc::channel::<AsyncRequest>();
        let version = Arc::new(AtomicU64::new(0));
        let persistent_callback: Arc<Mutex<Option<FrameCallback>>> = Arc::new(Mutex::new(None));
        let latest_frame: Arc<Mutex<Option<(i32, Arc<VideoFrame>)>>> = Arc::new(Mutex::new(None));

        static NEXT_SOURCE: AtomicU64 = AtomicU64::new(1);
        let error = Arc::new(Mutex::new(None));
        let worker_error = Arc::clone(&error);
        let worker_provider = Arc::clone(&provider);
        let worker_version = Arc::clone(&version);
        let worker_cb = Arc::clone(&persistent_callback);
        let worker_latest = Arc::clone(&latest_frame);

        let worker = thread::Builder::new()
            .name("aegisub-video-worker".to_string())
            .spawn(move || {
                while let Ok(req) = rx.recv() {
                    match req {
                        AsyncRequest::Shutdown => break,
                        AsyncRequest::SetColorSpace { cs } => {
                            let _ = worker_provider.set_color_space(cs);
                        }
                        AsyncRequest::RequestFrame {
                            frame,
                            version: req_ver,
                            playback,
                            callback,
                        } => {
                            // Drop stale frame requests when a newer seek has arrived.
                            if req_ver < worker_version.load(Ordering::Acquire) {
                                continue;
                            }

                            let decoded = worker_provider.get_frame(frame).map(Arc::new);

                            // A busy decoder can finish every playback frame one tick late.
                            // Keep progress visible while playing. Paused seeks require an exact match.
                            let superseded = req_ver < worker_version.load(Ordering::Acquire);
                            if superseded && !playback {
                                continue;
                            }
                            *worker_error.lock() = decoded.as_ref().err().map(|e| (frame, e.to_string()));

                            if let Ok(ref vf) = decoded {
                                *worker_latest.lock() = Some((frame, Arc::clone(vf)));
                            }

                            if superseded { continue; }
                            if let Some(cb) = callback {
                                let res_copy = match &decoded {
                                    Ok(f) => Ok(Arc::clone(f)),
                                    Err(e) => Err(crate::VideoError::DecodeError(e.to_string())),
                                };
                                cb(frame, res_copy);
                            }

                            let global_cb = worker_cb.lock().clone();
                            if let Some(cb) = global_cb {
                                cb(frame, decoded);
                            }
                        }
                    }
                }
            })
            .ok();

        Self {
            source_id: NEXT_SOURCE.fetch_add(1, Ordering::Relaxed),
            error,
            provider,
            version,
            tx,
            worker,
            persistent_callback,
            latest_frame,
        }
    }

    /// Install a persistent callback notified whenever a newly decoded frame is ready.
    pub fn set_frame_callback(&self, cb: Option<FrameCallback>) {
        *self.persistent_callback.lock() = cb;
    }

    /// Enqueue an asynchronous frame decode request. Earlier queued requests are dropped.
    ///
    /// Returns the monotonic request version assigned to this request.
    pub fn request_frame(&self, frame: i32) -> u64 {
        self.enqueue(frame, false)
    }

    pub fn source_id(&self) -> u64 { self.source_id }

    pub fn frame_error(&self, frame: i32) -> Option<String> {
        self.error.lock().as_ref().filter(|(n,_)| *n == frame).map(|(_,e)| e.clone())
    }

    fn enqueue(&self, frame: i32, playback: bool) -> u64 {
        let ver = self.version.fetch_add(1, Ordering::AcqRel) + 1;
        let _ = self.tx.send(AsyncRequest::RequestFrame {
            frame,
            version: ver,
            playback,
            callback: None,
        });
        ver
    }

    /// Enqueue an asynchronous frame decode request with a one-shot completion callback.
    pub fn request_frame_with_callback(&self, frame: i32, callback: FrameCallback) -> u64 {
        let ver = self.version.fetch_add(1, Ordering::AcqRel) + 1;
        let _ = self.tx.send(AsyncRequest::RequestFrame {
            frame,
            version: ver,
            playback: false,
            callback: Some(callback),
        });
        ver
    }

    /// Queue a color space update on the worker thread.
    pub fn set_color_space(&self, cs: HeaderColorspace) {
        let _ = self.tx.send(AsyncRequest::SetColorSpace { cs });
    }

    /// Synchronously decode a frame directly on the calling thread.
    pub fn get_frame_sync(&self, frame: i32) -> Result<VideoFrame> {
        self.provider.get_frame(frame)
    }

    /// Returns the most recently decoded `(frame_number, frame)` pair, if any.
    pub fn latest_frame(&self) -> Option<(i32, Arc<VideoFrame>)> {
        self.latest_frame.lock().clone()
    }

    /// Current monotonic request version counter.
    pub fn current_version(&self) -> u64 {
        self.version.load(Ordering::Acquire)
    }

    /// Access the underlying [`VideoProvider`].
    pub fn provider(&self) -> &Arc<dyn VideoProvider> {
        &self.provider
    }

    /// Compute the effective display resolution honoring SAR/DAR scaling.
    ///
    /// Mirrors upstream `AsyncVideoProvider::GetDisplayResolution`.
    pub fn display_resolution(&self) -> (u32, u32) {
        let w = self.provider.width();
        let h = self.provider.height();
        if w == 0 || h == 0 {
            return (0, 0);
        }
        let sar = w as f64 / h as f64;
        let raw_dar = self.provider.dar();
        let dar = if raw_dar > 0.0 { raw_dar } else { sar };
        let disp_w = (w as f64 * (dar / sar).max(1.0)).round().max(1.0) as u32;
        let disp_h = (h as f64 * (sar / dar).max(1.0)).round().max(1.0) as u32;
        (disp_w, disp_h)
    }
}

impl Drop for AsyncVideoProvider {
    fn drop(&mut self) {
        let _ = self.tx.send(AsyncRequest::Shutdown);
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}

/// High-level video playback, seeking, zoom, aspect-ratio, overscan, and pan controller.
///
/// Mirrors upstream `VideoController` (`src/video_controller.cpp`).
pub struct VideoController {
    provider: Option<AsyncVideoProvider>,
    frame_n: i32,
    is_playing: bool,
    playback_speed: f64,
    playback_start_instant: Option<Instant>,
    playback_start_ms: i32,
    playback_end_frame: i32,
    ar_type: AspectRatioType,
    ar_value: f64,
    zoom: f64,
    auto_fit: bool,
    overscan_mask: bool,
    pan_offset: (f32, f32),
    large_jump_frames: i32,
    timecodes: Framerate,
    keyframes: Vec<i32>,
}

impl Default for VideoController {
    fn default() -> Self {
        Self::new()
    }
}

impl VideoController {
    /// Construct a new detached video controller with default settings.
    pub fn new() -> Self {
        Self {
            provider: None,
            frame_n: 0,
            is_playing: false,
            playback_speed: 1.0,
            playback_start_instant: None,
            playback_start_ms: 0,
            playback_end_frame: 0,
            ar_type: AspectRatioType::Default,
            ar_value: 1.0,
            zoom: 1.0,
            auto_fit: true,
            overscan_mask: false,
            pan_offset: (0.0, 0.0),
            large_jump_frames: 50,
            timecodes: Framerate::default(),
            keyframes: Vec::new(),
        }
    }

    /// Attach a [`VideoProvider`], spawning an [`AsyncVideoProvider`] and resetting playback.
    pub fn attach_provider(&mut self, provider: Arc<dyn VideoProvider>) {
        self.stop();
        self.timecodes = provider.fps();
        let mut kfs = provider.keyframes();
        kfs.sort_unstable();
        kfs.dedup();
        self.keyframes = kfs;

        let async_prov = AsyncVideoProvider::new(provider);
        self.provider = Some(async_prov);
        self.frame_n = 0;
        self.auto_fit = true;
        self.reset_pan();
        self.ar_type = AspectRatioType::Default;
        self.ar_value = self.ar_from_type(AspectRatioType::Default);
        self.request_current_frame();
    }

    /// Detach any currently loaded video provider.
    pub fn detach_provider(&mut self) {
        self.stop();
        self.provider = None;
        self.frame_n = 0;
        self.timecodes = Framerate::default();
        self.keyframes.clear();
    }

    /// Returns `true` if a video provider is currently loaded.
    #[inline]
    pub fn is_loaded(&self) -> bool {
        self.provider.is_some()
    }

    /// Access the underlying [`AsyncVideoProvider`], if loaded.
    #[inline]
    pub fn async_provider(&self) -> Option<&AsyncVideoProvider> {
        self.provider.as_ref()
    }

    /// Current frame index (`0..frame_count`).
    #[inline]
    pub fn frame_n(&self) -> i32 {
        self.frame_n
    }

    /// Total frames of the loaded video (`0` if unloaded).
    #[inline]
    pub fn frame_count(&self) -> i32 {
        self.provider
            .as_ref()
            .map(|p| p.provider().frame_count())
            .unwrap_or(0)
    }

    /// Loaded framerate / timecodes (can also be overridden via [`Self::set_timecodes`]).
    #[inline]
    pub fn timecodes(&self) -> &Framerate {
        &self.timecodes
    }

    /// Override the active framerate / VFR timecodes.
    pub fn set_timecodes(&mut self, timecodes: Framerate) {
        self.timecodes = timecodes;
    }

    /// Sorted keyframe indices (can also be overridden via [`Self::set_keyframes`]).
    #[inline]
    pub fn keyframes(&self) -> &[i32] {
        &self.keyframes
    }

    /// Override the active keyframe list (sorted and deduplicated).
    pub fn set_keyframes(&mut self, mut keyframes: Vec<i32>) {
        keyframes.sort_unstable();
        keyframes.dedup();
        self.keyframes = keyframes;
    }

    /// Returns `true` when playback is active.
    #[inline]
    pub fn is_playing(&self) -> bool {
        self.is_playing
    }

    /// Current playback speed multiplier (`0.25..=4.0`).
    #[inline]
    pub fn playback_speed(&self) -> f64 {
        self.playback_speed
    }

    /// Set playback speed multiplier (clamped to `[0.25, 4.0]`).
    pub fn set_playback_speed(&mut self, speed: f64) {
        let clamped = if speed.is_finite() {
            speed.clamp(0.25, 4.0)
        } else {
            1.0
        };
        if self.is_playing {
            // Re-anchor start timestamp smoothly so speed change does not jump.
            self.playback_start_ms = self.time_at_frame(self.frame_n, TimeMode::Exact);
            self.playback_start_instant = Some(Instant::now());
        }
        self.playback_speed = clamped;
    }

    /// Convert a frame index to milliseconds using the active [`Framerate`].
    #[inline]
    pub fn time_at_frame(&self, frame: i32, mode: TimeMode) -> i32 {
        self.timecodes.time_at_frame(frame, mode)
    }

    /// Convert milliseconds to a frame index using the active [`Framerate`].
    #[inline]
    pub fn frame_at_time(&self, ms: i32, mode: TimeMode) -> i32 {
        self.timecodes.frame_at_time(ms, mode)
    }

    fn request_current_frame(&self) {
        if let Some(ref prov) = self.provider {
            prov.enqueue(self.frame_n, self.is_playing);
        }
    }

    /// Jump directly to frame `n` (clamped to `[0, frame_count - 1]`).
    pub fn jump_to_frame(&mut self, n: i32) {
        let count = self.frame_count();
        if count <= 0 {
            return;
        }
        let was_playing = self.is_playing;
        if was_playing {
            self.stop();
        }

        self.frame_n = n.clamp(0, count - 1);
        self.request_current_frame();

        if was_playing {
            self.play();
        }
    }

    /// Jump to the frame corresponding to timestamp `ms` under `mode`.
    pub fn jump_to_time(&mut self, ms: i32, mode: TimeMode) {
        let frame = self.frame_at_time(ms, mode);
        self.jump_to_frame(frame);
    }

    /// Step forward by one frame (no-op while playing or at last frame).
    pub fn next_frame(&mut self) {
        let count = self.frame_count();
        if count <= 0 || self.is_playing || self.frame_n >= count - 1 {
            return;
        }
        self.jump_to_frame(self.frame_n + 1);
    }

    /// Step backward by one frame (no-op while playing or at frame 0).
    pub fn prev_frame(&mut self) {
        if !self.is_loaded() || self.is_playing || self.frame_n <= 0 {
            return;
        }
        self.jump_to_frame(self.frame_n - 1);
    }

    /// Jump to the next keyframe strictly after the current frame (or last frame if none).
    pub fn next_keyframe(&mut self) {
        let count = self.frame_count();
        if count <= 0 {
            return;
        }
        let idx = self.keyframes.partition_point(|&kf| kf <= self.frame_n);
        let target = self
            .keyframes
            .get(idx)
            .copied()
            .unwrap_or(count - 1);
        self.jump_to_frame(target);
    }

    /// Jump to the previous keyframe strictly before the current frame (or frame 0 if none).
    pub fn prev_keyframe(&mut self) {
        if !self.is_loaded() {
            return;
        }
        let idx = self.keyframes.partition_point(|&kf| kf < self.frame_n);
        let target = if idx > 0 { self.keyframes[idx - 1] } else { 0 };
        self.jump_to_frame(target);
    }

    /// Jump forward (`forward == true`) or backward by `large_jump_frames`.
    pub fn jump_large(&mut self, forward: bool) {
        let delta = if forward {
            self.large_jump_frames
        } else {
            -self.large_jump_frames
        };
        self.jump_to_frame(self.frame_n.saturating_add(delta));
    }

    /// Configure the step size used by [`Self::jump_large`].
    pub fn set_large_jump_frames(&mut self, frames: i32) {
        self.large_jump_frames = frames.max(1);
    }

    /// Start playback from the current frame to the end of the video.
    pub fn play(&mut self) {
        let count = self.frame_count();
        if count <= 0 {
            return;
        }
        self.playback_start_ms = self.time_at_frame(self.frame_n, TimeMode::Exact);
        self.playback_end_frame = count - 1;
        self.playback_start_instant = Some(Instant::now());
        self.is_playing = true;
    }

    /// Start playback over a `[start_ms, end_ms]` subtitle line range.
    pub fn play_range(&mut self, start_ms: i32, end_ms: i32) {
        let count = self.frame_count();
        if count <= 0 {
            return;
        }
        self.stop();
        let start_frame = self
            .frame_at_time(start_ms, TimeMode::Start)
            .clamp(0, count - 1);
        let end_frame = (self.frame_at_time(end_ms, TimeMode::End) + 1).clamp(start_frame, count);
        self.frame_n = start_frame;
        self.request_current_frame();
        self.playback_start_ms = self.time_at_frame(start_frame, TimeMode::Exact);
        self.playback_end_frame = end_frame;
        self.playback_start_instant = Some(Instant::now());
        self.is_playing = true;
    }

    /// Stop playback.
    pub fn stop(&mut self) {
        self.is_playing = false;
        self.playback_start_instant = None;
    }

    /// Toggle playback state.
    pub fn toggle_play(&mut self) {
        if self.is_playing {
            self.stop();
        } else {
            self.play();
        }
    }

    /// Advance playback using wall-clock time scaled by `playback_speed`.
    ///
    /// Returns `Some(new_frame)` when the active frame advances.
    pub fn tick(&mut self) -> Option<i32> {
        if !self.is_playing {
            return None;
        }
        let started = self.playback_start_instant?;
        let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
        let playback_ms = self.playback_start_ms + (elapsed_ms * self.playback_speed) as i32;
        self.tick_at_ms(playback_ms)
    }

    /// Advance playback to an explicit playback timestamp (e.g. synced to audio clock or tests).
    pub fn tick_at_ms(&mut self, playback_ms: i32) -> Option<i32> {
        if !self.is_playing {
            return None;
        }
        let next_frame = self.frame_at_time(playback_ms, TimeMode::Exact);
        if next_frame == self.frame_n {
            return None;
        }
        if next_frame >= self.playback_end_frame {
            self.stop();
            return None;
        }
        let count = self.frame_count();
        if count <= 0 {
            self.stop();
            return None;
        }
        self.frame_n = next_frame.clamp(0, count - 1);
        self.request_current_frame();
        Some(self.frame_n)
    }

    /// Compute numeric aspect ratio corresponding to a predefined [`AspectRatioType`].
    pub fn ar_from_type(&self, ty: AspectRatioType) -> f64 {
        match ty {
            AspectRatioType::Default => {
                if let Some(ref prov) = self.provider {
                    let p = prov.provider();
                    let dar = p.dar();
                    if dar > 0.0 {
                        dar
                    } else if p.height() > 0 {
                        p.width() as f64 / p.height() as f64
                    } else {
                        1.0
                    }
                } else {
                    1.0
                }
            }
            AspectRatioType::Full => 4.0 / 3.0,
            AspectRatioType::Wide => 16.0 / 9.0,
            AspectRatioType::Cinematic => 2.35,
            AspectRatioType::Custom => self.ar_value,
        }
    }

    /// Set a predefined aspect ratio override.
    pub fn set_aspect_ratio_type(&mut self, ty: AspectRatioType) {
        self.ar_value = self.ar_from_type(ty).clamp(0.5, 5.0);
        self.ar_type = ty;
    }

    /// Set a custom aspect ratio override (clamped to `[0.5, 5.0]`).
    pub fn set_custom_aspect_ratio(&mut self, value: f64) {
        self.ar_type = AspectRatioType::Custom;
        self.ar_value = if value.is_finite() {
            value.clamp(0.5, 5.0)
        } else {
            1.0
        };
    }

    /// Active aspect ratio mode.
    #[inline]
    pub fn aspect_ratio_type(&self) -> AspectRatioType {
        self.ar_type
    }

    /// Active numeric aspect ratio value.
    #[inline]
    pub fn aspect_ratio_value(&self) -> f64 {
        self.ar_value
    }

    /// Effective display resolution honoring the current aspect ratio override.
    pub fn display_resolution(&self) -> (u32, u32) {
        let Some(ref prov) = self.provider else {
            return (0, 0);
        };
        let w = prov.provider().width();
        let h = prov.provider().height();
        if w == 0 || h == 0 {
            return (0, 0);
        }
        let sar = w as f64 / h as f64;
        let dar = if self.ar_type == AspectRatioType::Default {
            let raw = prov.provider().dar();
            if raw > 0.0 { raw } else { sar }
        } else {
            self.ar_value
        };
        let disp_w = (w as f64 * (dar / sar).max(1.0)).round().max(1.0) as u32;
        let disp_h = (h as f64 * (sar / dar).max(1.0)).round().max(1.0) as u32;
        (disp_w, disp_h)
    }

    /// Follow panel and DPI changes until an explicit zoom is selected.
    pub fn fit_window(&mut self) {
        self.auto_fit = true;
        self.reset_pan();
    }

    pub fn is_fitting(&self) -> bool { self.auto_fit }

    pub fn update_fit_zoom(&mut self, fit: f64) {
        if self.auto_fit && fit.is_finite() && fit > 0.0 {
            self.zoom = fit;
        }
    }

    /// Current viewport zoom factor (default `1.0`).
    #[inline]
    pub fn zoom(&self) -> f64 {
        self.zoom
    }

    /// Set viewport zoom factor (clamped to `[0.03125, 8.0]`).
    pub fn set_zoom(&mut self, zoom: f64) {
        if zoom.is_finite() {
            self.auto_fit = false;
            self.zoom = zoom.clamp(0.03125, 8.0);
        }
    }

    /// Whether the broadcast overscan mask overlay is enabled.
    #[inline]
    pub fn overscan_mask(&self) -> bool {
        self.overscan_mask
    }

    /// Set overscan mask visibility.
    pub fn set_overscan_mask(&mut self, enabled: bool) {
        self.overscan_mask = enabled;
    }

    /// Toggle overscan mask visibility and return the new state.
    pub fn toggle_overscan_mask(&mut self) -> bool {
        self.overscan_mask = !self.overscan_mask;
        self.overscan_mask
    }

    /// Current viewport pan offset `(x, y)` in logical pixels.
    #[inline]
    pub fn pan_offset(&self) -> (f32, f32) {
        self.pan_offset
    }

    /// Set viewport pan offset `(x, y)`.
    pub fn set_pan_offset(&mut self, x: f32, y: f32) {
        if x.is_finite() && y.is_finite() {
            self.pan_offset = (x, y);
        }
    }

    /// Reset viewport pan offset to `(0.0, 0.0)`.
    pub fn reset_pan(&mut self) {
        self.pan_offset = (0.0, 0.0);
    }
}
