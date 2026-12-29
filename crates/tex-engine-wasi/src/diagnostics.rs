//! Errors and warnings of a run, for a list next to the editor.

use serde::Serialize;
use tex_engine::messages::{self, Message};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    Error,
    Warning,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Diagnostic {
    pub level: Level,
    pub file: Option<String>,
    pub line: Option<u32>,
    pub message: String,
}

impl From<Message> for Diagnostic {
    fn from(message: Message) -> Self {
        Self {
            level: match message.level {
                messages::Level::Error => Level::Error,
                messages::Level::Warning => Level::Warning,
            },
            file: message.file,
            line: message.line,
            message: message.text,
        }
    }
}
