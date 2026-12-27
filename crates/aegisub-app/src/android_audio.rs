//! A single writer drives the pull player on demand. Never wait for AudioTrack
//! capacity on the UI thread, or advance the playback cursor using repaint time.
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use aegisub_audio::{AudioPlayer, PullAudioPlayer};
use jni::objects::JValue;

use super::Bridge;

pub(super) struct Player {
    pull: PullAudioPlayer,
    bridge: Bridge,
    worker: Option<JoinHandle<()>>,
    stop: Arc<AtomicBool>,
    failed: Arc<AtomicBool>,
    cursor: Arc<AtomicI64>,
}

impl Player {
    pub(super) fn new(pull: PullAudioPlayer, bridge: Bridge, failed: Arc<AtomicBool>) -> Self {
        Self {
            pull,
            bridge,
            worker: None,
            stop: Arc::new(AtomicBool::new(false)),
            failed,
            cursor: Arc::new(AtomicI64::new(0)),
        }
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.stop();
    }
}

impl AudioPlayer for Player {
    fn play(&mut self, start: i64, count: i64) {
        self.stop();
        if count <= 0 {
            return;
        }
        self.pull.play(start, count);
        self.cursor.store(start, Ordering::Release);
        self.stop.store(false, Ordering::Release);
        let (stop, failed, cursor) = (self.stop.clone(), self.failed.clone(), self.cursor.clone());
        let (bridge, pull) = (self.bridge.clone(), self.pull.clone());
        self.worker = Some(thread::spawn(move || {
            let ok = stream(&bridge, &pull, &stop, &cursor);
            let _ = bridge.call(|env, a| env.call_method(a, "audioStop", "()V", &[])?.v());
            if !ok && !stop.load(Ordering::Acquire) {
                failed.store(true, Ordering::Release);
            }
        }));
    }

    fn stop(&mut self) {
        self.stop.store(true, Ordering::Release);
        self.pull.stop();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }

    fn is_playing(&self) -> bool {
        self.worker.as_ref().is_some_and(|w| !w.is_finished())
    }

    fn get_current_position(&self) -> i64 {
        self.cursor.load(Ordering::Acquire)
    }

    fn get_end_position(&self) -> i64 {
        self.pull.get_end_position()
    }
    fn set_end_position(&mut self, pos: i64) {
        self.pull.set_end_position(pos);
    }
    fn set_volume(&mut self, volume: f64) {
        self.pull.set_volume(volume);
    }
    fn set_playback_speed(&mut self, speed: f64) {
        self.pull.set_playback_speed(speed);
    }
}

fn stream(bridge: &Bridge, pull: &PullAudioPlayer, stop: &AtomicBool, cursor: &AtomicI64) -> bool {
    const FRAMES: usize = 512;
    let channels = pull.channels() as usize;
    let out_channels = channels.min(2);
    let mut pcm = vec![0_i16; FRAMES * channels];
    bridge
        .call(|env, a| {
            let started = env
                .call_method(
                    a,
                    "audioStart",
                    "(II)Z",
                    &[
                        JValue::Int(pull.sample_rate()),
                        JValue::Int(out_channels as i32),
                    ],
                )?
                .z()?;
            if !started {
                return Ok(false);
            }
            let buffer = env.new_short_array((FRAMES * out_channels) as i32)?;
            let mut offset = 0;
            let mut count = 0;
            let mut submitted = 0_i64;
            let mut marks = VecDeque::from([(0_i64, pull.get_current_position())]);
            let mut last_head = 0_i64;
            let mut progress = Instant::now();
            while !stop.load(Ordering::Acquire) {
                let head = env
                    .call_method(a, "audioGetPlaybackHeadPosition", "()J", &[])?
                    .j()?;
                if head != last_head {
                    progress = Instant::now();
                    last_head = head;
                } else if progress.elapsed() > Duration::from_secs(2) {
                    return Ok(false);
                }

                // Associate rendered PCM block boundaries with source frames. Hardware
                // playback lags writes, and the speed can change mid-buffer.
                while marks.len() >= 2 && marks[1].0 <= head {
                    marks.pop_front();
                }
                let (frame, source) = marks[0];
                let pos = if let Some(&(next, end)) = marks.get(1) {
                    source + (head - frame).max(0) * (end - source) / (next - frame).max(1)
                } else {
                    source
                };
                cursor.store(pos, Ordering::Release);

                if offset == count {
                    if !pull.is_playing() && head >= submitted {
                        break;
                    }
                    let filled = pull.render_frames(&mut pcm);
                    if channels > out_channels {
                        for i in 0..filled {
                            pcm.copy_within(
                                i * channels..i * channels + out_channels,
                                i * out_channels,
                            );
                        }
                    }
                    if filled > 0 {
                        submitted += filled as i64;
                        marks.push_back((submitted, pull.get_current_position()));
                    }
                    // Zero padding primes the mixer for ranges shorter than its
                    // startup threshold. Completion depends only on real samples.
                    count = (FRAMES * out_channels) as i32;
                    offset = 0;
                    pcm[filled * out_channels..count as usize].fill(0);
                    env.set_short_array_region(&buffer, 0, &pcm[..count as usize])?;
                }
                let written = env
                    .call_method(
                        a,
                        "audioWritePcm16",
                        "([SII)I",
                        &[
                            JValue::Object(&buffer),
                            JValue::Int(offset),
                            JValue::Int(count - offset),
                        ],
                    )?
                    .i()?;
                if written < 0 {
                    return Ok(false);
                }
                offset += written;
                if written == 0 {
                    thread::sleep(Duration::from_millis(2));
                }
            }
            Ok(true)
        })
        .unwrap_or(false)
}
