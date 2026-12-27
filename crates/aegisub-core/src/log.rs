//! Structured in-memory ring-buffer log sink, emitters, and JSON log writer.
//!
//! Faithful port of `libaegisub/common/log.cpp` with `tracing` integration.

use std::collections::VecDeque;
use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::Path;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use chrono::Local;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::Result;

/// Maximum messages retained in the in-memory ring buffer (matches upstream 250).
pub const LOG_RING_CAPACITY: usize = 250;

/// Log severity levels matching upstream `agi::log::Severity` (`EAWID`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum Severity {
    Exception = 0,
    Assert = 1,
    Warning = 2,
    Info = 3,
    Debug = 4,
}

impl Severity {
    /// Short single-letter severity code (`E`, `A`, `W`, `I`, `D`).
    pub const fn short_id(self) -> char {
        match self {
            Self::Exception => 'E',
            Self::Assert => 'A',
            Self::Warning => 'W',
            Self::Info => 'I',
            Self::Debug => 'D',
        }
    }
}

/// A single log entry captured by [`LogSink`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SinkMessage {
    pub section: String,
    pub severity: Severity,
    pub file: String,
    pub func: String,
    pub line: u32,
    /// Timestamp in nanoseconds since UNIX epoch.
    pub time_ns: u128,
    pub message: String,
}

impl SinkMessage {
    /// Construct a new `SinkMessage` timestamped with the current clock.
    pub fn new(
        section: impl Into<String>,
        severity: Severity,
        file: impl Into<String>,
        func: impl Into<String>,
        line: u32,
        message: impl Into<String>,
    ) -> Self {
        let time_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        Self {
            section: section.into(),
            severity,
            file: file.into(),
            func: func.into(),
            line,
            time_ns,
            message: message.into(),
        }
    }
}

/// Subscriber receiving log messages from [`LogSink`].
pub trait LogEmitter: Send + Sync {
    fn emit(&self, msg: &SinkMessage);
}

/// JSON-lines file emitter matching upstream `agi::log::JsonEmitter`.
pub struct JsonEmitter {
    writer: Mutex<BufWriter<File>>,
}

impl JsonEmitter {
    /// Create a timestamped JSON log file inside `directory`.
    pub fn new(directory: &Path) -> Result<Self> {
        fs::create_dir_all(directory)?;
        let filename = format!("{}.json", Local::now().format("%Y-%m-%d-%H-%M-%S"));
        let file = File::create(directory.join(filename))?;
        Ok(Self {
            writer: Mutex::new(BufWriter::new(file)),
        })
    }
}

impl LogEmitter for JsonEmitter {
    fn emit(&self, sm: &SinkMessage) {
        let entry = json!({
            "sec": (sm.time_ns / 1_000_000_000) as u64,
            "usec": (sm.time_ns % 1_000_000_000) as u64,
            "severity": sm.severity as u8,
            "section": sm.section,
            "file": sm.file,
            "func": sm.func,
            "line": sm.line,
            "message": sm.message,
        });
        let mut guard = self.writer.lock();
        if let Ok(line) = serde_json::to_string(&entry) {
            let _ = writeln!(guard, "{line}");
            let _ = guard.flush();
        }
    }
}

struct SinkState {
    messages: VecDeque<SinkMessage>,
    emitters: Vec<(u64, Arc<dyn LogEmitter>)>,
    next_emitter_id: u64,
}

/// Thread-safe log sink storing up to 250 recent messages and fanning out to subscribed emitters.
pub struct LogSink {
    state: Mutex<SinkState>,
}

impl Default for LogSink {
    fn default() -> Self {
        Self::new()
    }
}

impl LogSink {
    /// Create a new empty `LogSink`.
    pub fn new() -> Self {
        Self {
            state: Mutex::new(SinkState {
                messages: VecDeque::with_capacity(LOG_RING_CAPACITY),
                emitters: Vec::new(),
                next_emitter_id: 1,
            }),
        }
    }

    /// Record a message into the ring buffer, forward to `tracing`, and notify all emitters.
    pub fn log(&self, msg: SinkMessage) {
        match msg.severity {
            Severity::Exception | Severity::Assert => {
                tracing::error!(section = %msg.section, "{}", msg.message);
            }
            Severity::Warning => {
                tracing::warn!(section = %msg.section, "{}", msg.message);
            }
            Severity::Info => {
                tracing::info!(section = %msg.section, "{}", msg.message);
            }
            Severity::Debug => {
                tracing::debug!(section = %msg.section, "{}", msg.message);
            }
        }

        let emitters: Vec<Arc<dyn LogEmitter>> = {
            let mut st = self.state.lock();
            if st.messages.len() >= LOG_RING_CAPACITY {
                st.messages.pop_front();
            }
            st.messages.push_back(msg.clone());
            st.emitters.iter().map(|(_, e)| Arc::clone(e)).collect()
        };

        for em in emitters {
            em.emit(&msg);
        }
    }

    /// Subscribe an emitter and return its subscription handle ID.
    pub fn subscribe(&self, emitter: Arc<dyn LogEmitter>) -> u64 {
        let mut st = self.state.lock();
        let id = st.next_emitter_id;
        st.next_emitter_id += 1;
        st.emitters.push((id, emitter));
        id
    }

    /// Unsubscribe an emitter by ID.
    pub fn unsubscribe(&self, id: u64) {
        let mut st = self.state.lock();
        st.emitters.retain(|(eid, _)| *eid != id);
    }

    /// Return a chronological snapshot of all buffered log messages.
    pub fn get_messages(&self) -> Vec<SinkMessage> {
        let st = self.state.lock();
        st.messages.iter().cloned().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct CountEmitter(AtomicUsize);
    impl LogEmitter for CountEmitter {
        fn emit(&self, _msg: &SinkMessage) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    #[test]
    fn ring_buffer_and_emitters() {
        let sink = LogSink::new();
        let counter = Arc::new(CountEmitter(AtomicUsize::new(0)));
        let id = sink.subscribe(counter.clone());

        for i in 0..300 {
            sink.log(SinkMessage::new(
                "test",
                Severity::Info,
                file!(),
                "test_fn",
                line!(),
                format!("msg {i}"),
            ));
        }

        let msgs = sink.get_messages();
        assert_eq!(msgs.len(), LOG_RING_CAPACITY);
        assert_eq!(msgs.first().unwrap().message, "msg 50");
        assert_eq!(msgs.last().unwrap().message, "msg 299");
        assert_eq!(counter.0.load(Ordering::SeqCst), 300);

        sink.unsubscribe(id);
        sink.log(SinkMessage::new("test", Severity::Debug, "", "", 0, "after"));
        assert_eq!(counter.0.load(Ordering::SeqCst), 300);
    }
}
