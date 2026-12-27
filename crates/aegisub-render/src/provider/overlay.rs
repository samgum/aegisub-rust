//! Keep a single caption interval. A seek outside it or a change in video
//! size, subtitle data or font data invalidates the cache.
use std::sync::Arc;

use aegisub_video::VideoFrame;
use tiny_skia::Pixmap;

use super::PureRustSubtitlesProvider;

pub(super) struct Window {
    start: i32,
    end: i32,
    width: u32,
    height: u32,
    content: Content,
}

enum Content {
    Empty,
    Static(Vec<Row>),
    Animated(Vec<usize>),
}

/// Capture only the span of ink in each affected row. The stored data is
/// premultiplied RGBA, independent of the destination pitch and orientation.
struct Row {
    y: usize,
    byte_offset: usize,
    rgba: Vec<u8>,
}

impl PureRustSubtitlesProvider {
    pub(super) fn blend_at(&self, frame: &mut VideoFrame, time_ms: i32) {
        let (w, h) = (frame.width, frame.height);
        let hit = self
            .overlay
            .lock()
            .as_ref()
            .filter(|entry| {
                entry.width == w && entry.height == h && (entry.start..entry.end).contains(&time_ms)
            })
            .cloned();
        let window = hit.unwrap_or_else(|| {
            let (start, end, active) = self.event_window(time_ms);
            let content = if active.is_empty() {
                Content::Empty
            } else if active.iter().any(|&index| {
                let event = &self.script.events[index];
                !event.effect.is_empty()
                    || [r"\move", r"\t", r"\fad", r"\k", r"\K"]
                        .iter()
                        .any(|tag| event.text.contains(*tag))
            }) {
                Content::Animated(active)
            } else if let Some(image) = self.render_active(time_ms, w, h, &active) {
                let mut rows = Vec::new();
                for_each_ink_row(&image, |y, byte_offset, rgba| {
                    rows.push(Row {
                        y,
                        byte_offset,
                        rgba: rgba.to_vec(),
                    });
                });
                Content::Static(rows)
            } else {
                Content::Empty
            };
            let window = Arc::new(Window {
                start,
                end,
                width: w,
                height: h,
                content,
            });
            *self.overlay.lock() = Some(window.clone());
            window
        });
        match &window.content {
            Content::Empty => {}
            Content::Static(rows) => {
                for row in rows {
                    blend_row(frame, row.y, row.byte_offset, &row.rgba);
                }
            }
            Content::Animated(events) => {
                if let Some(image) = self.render_active(time_ms, w, h, events) {
                    for_each_ink_row(&image, |y, offset, bytes| {
                        blend_row(frame, y, offset, bytes)
                    });
                }
            }
        }
    }

    /// Find the maximal half-open interval containing this instant over which
    /// the list of active events is unchanged, in either playback direction.
    pub(super) fn event_window(&self, time_ms: i32) -> (i32, i32, Vec<usize>) {
        let mut start = i32::MIN;
        let mut end = i32::MAX;
        let mut active = Vec::new();
        for (index, event) in self.script.events.iter().enumerate() {
            let (a, b) = (event.start.ms(), event.end.ms());
            if event.comment || a >= b || event.text.is_empty() {
                continue;
            }
            if a > time_ms {
                end = end.min(a);
            } else if b <= time_ms {
                start = start.max(b);
            } else {
                start = start.max(a);
                end = end.min(b);
                active.push(index);
            }
        }
        active.sort_by_key(|&index| self.script.events[index].layer);
        (start, end, active)
    }
}

/// Fully transparent premultiplied pixels are four zero bytes. Skip them in
/// blocks before looking at the boundary pixels individually.
pub(super) fn ink_span(mut bytes: &[u8]) -> Option<(usize, usize)> {
    let mut left = 0;
    while let Some(tail) = bytes.strip_prefix(&[0; 64]) {
        bytes = tail;
        left += 16;
    }
    while let Some(head) = bytes.strip_suffix(&[0; 64]) {
        bytes = head;
    }
    let first = bytes.chunks_exact(4).position(|p| p[3] != 0)?;
    let last = bytes.chunks_exact(4).rposition(|p| p[3] != 0)?;
    Some((left + first, left + last + 1))
}

fn for_each_ink_row(image: &Pixmap, mut apply: impl FnMut(usize, usize, &[u8])) {
    for (y, row) in image
        .data()
        .chunks_exact(image.width() as usize * 4)
        .enumerate()
    {
        if let Some((left, right)) = ink_span(row) {
            apply(y, left * 4, &row[left * 4..right * 4]);
        }
    }
}

fn blend_row(frame: &mut VideoFrame, y: usize, byte_offset: usize, src: &[u8]) {
    let y = if frame.flipped {
        frame.height as usize - 1 - y
    } else {
        y
    };
    let begin = y * frame.pitch + byte_offset;
    let Some(dst) = frame.data.get_mut(begin..begin + src.len()) else {
        return;
    };
    for (rgba, bgra) in src.chunks_exact(4).zip(dst.chunks_exact_mut(4)) {
        let a = rgba[3];
        if a == 0 {
            continue;
        }
        if a == 255 {
            bgra.copy_from_slice(&[rgba[2], rgba[1], rgba[0], 255]);
            continue;
        }
        let inv = u32::from(255 - a);
        let over = |s: u8, d: u8| s.saturating_add(((u32::from(d) * inv + 127) / 255) as u8);
        bgra[0] = over(rgba[2], bgra[0]);
        bgra[1] = over(rgba[1], bgra[1]);
        bgra[2] = over(rgba[0], bgra[2]);
        bgra[3] = over(a, bgra[3]);
    }
}
