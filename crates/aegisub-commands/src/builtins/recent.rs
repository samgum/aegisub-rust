//! Category `recent` — 5 command groups + 5×16 = 80 MRU entry commands (85 total).

use std::path::Path;

use crate::builtins::reg_static;
use crate::command::{Command, CommandFlags, CommandRegistry};
use crate::context::AppContext;
use crate::Result;

#[derive(Debug, Clone, Copy)]
enum RecentKind {
    Audio,
    Keyframes,
    Subtitle,
    Timecodes,
    Video,
}

impl RecentKind {
    const fn prefix(self) -> &'static str {
        match self {
            Self::Audio => "recent/audio/",
            Self::Keyframes => "recent/keyframes/",
            Self::Subtitle => "recent/subtitle/",
            Self::Timecodes => "recent/timecodes/",
            Self::Video => "recent/video/",
        }
    }

    const fn mru_key(self) -> &'static str {
        match self {
            Self::Audio => "Audio",
            Self::Keyframes => "Keyframes",
            Self::Subtitle => "Subtitle",
            Self::Timecodes => "Timecodes",
            Self::Video => "Video",
        }
    }

    const fn help(self) -> &'static str {
        match self {
            Self::Audio => "Open recent audio",
            Self::Keyframes => "Open recent keyframes",
            Self::Subtitle => "Open recent subtitles",
            Self::Timecodes => "Open recent timecodes",
            Self::Video => "Open recent videos",
        }
    }
}

struct RecentEntryCommand {
    kind: RecentKind,
    index: usize,
    full_name: String,
}

impl RecentEntryCommand {
    fn new(kind: RecentKind, index: usize) -> Self {
        Self {
            kind,
            index,
            full_name: format!("{}{}", kind.prefix(), index),
        }
    }
}

impl Command for RecentEntryCommand {
    fn name(&self) -> &str {
        &self.full_name
    }

    fn menu_name(&self, ctx: &AppContext) -> String {
        ctx.mru
            .get_entry(self.kind.mru_key(), self.index)
            .map(String::from)
            .unwrap_or_else(|_| "Recent".to_string())
    }

    fn display_name(&self, _ctx: &AppContext) -> String {
        "Recent".to_string()
    }

    fn help(&self, _ctx: &AppContext) -> String {
        self.kind.help().to_string()
    }

    fn flags(&self) -> CommandFlags {
        CommandFlags::NORMAL
    }

    fn execute(&self, ctx: &mut AppContext) -> Result<()> {
        let entry = match ctx.mru.get_entry(self.kind.mru_key(), self.index) {
            Ok(s) => s.to_string(),
            Err(_) => return Ok(()),
        };
        match self.kind {
            RecentKind::Audio => ctx.load_audio(&entry),
            RecentKind::Keyframes => ctx.load_keyframes(Path::new(&entry)),
            RecentKind::Subtitle => ctx.load_subtitles(Path::new(&entry), None),
            RecentKind::Timecodes => ctx.load_timecodes(Path::new(&entry)),
            RecentKind::Video => ctx.load_video(&entry),
        }
    }
}

pub fn register(reg: &mut CommandRegistry) {
    // 5 command groups (exact upstream names — note singular `recent/keyframe`!)
    reg_static(
        reg,
        "recent/audio",
        "Recent",
        "Recent",
        "Open recent audio",
        None,
        CommandFlags::NORMAL,
        None,
        None,
        |_| Ok(()),
    );
    reg_static(
        reg,
        "recent/keyframe",
        "Recent",
        "Recent",
        "Open recent keyframes",
        None,
        CommandFlags::NORMAL,
        None,
        None,
        |_| Ok(()),
    );
    reg_static(
        reg,
        "recent/subtitle",
        "Recent",
        "Recent",
        "Open recent subtitles",
        None,
        CommandFlags::NORMAL,
        None,
        None,
        |_| Ok(()),
    );
    reg_static(
        reg,
        "recent/timecodes",
        "Recent",
        "Recent",
        "Open recent timecodes",
        None,
        CommandFlags::NORMAL,
        None,
        None,
        |_| Ok(()),
    );
    reg_static(
        reg,
        "recent/video",
        "Recent",
        "Recent",
        "Open recent video",
        None,
        CommandFlags::NORMAL,
        None,
        None,
        |_| Ok(()),
    );

    // 5 × 16 = 80 MRU entry commands
    for i in 0..16 {
        reg.register(Box::new(RecentEntryCommand::new(RecentKind::Audio, i)));
        reg.register(Box::new(RecentEntryCommand::new(RecentKind::Keyframes, i)));
        reg.register(Box::new(RecentEntryCommand::new(RecentKind::Subtitle, i)));
        reg.register(Box::new(RecentEntryCommand::new(RecentKind::Timecodes, i)));
        reg.register(Box::new(RecentEntryCommand::new(RecentKind::Video, i)));
    }
}
