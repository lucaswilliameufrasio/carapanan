//! Hands approved tasks to external coding agents, verifies the result and keeps evidence.
//!
//! The coordinator never edits code, merges, or deploys. Text that comes from a task, an agent
//! or a diff is data: only the operator's approval and the configured checks move a task on.

mod agent;
mod chat;
mod conversation;
mod git;
mod intake;
mod news;
mod opencode;
mod process;
mod report;
mod research;
mod role;
mod runner;
mod store;

pub use agent::{
    Agents, ClaudeExecutor, ExecutorOutcome, ExternalAgents, OpenCodeReviewer, Verdict,
};
pub use chat::{
    ChatEvent, ChatMode, ChatOptions, ClaudeChat, Engine, Model, Permission, SlashCommand,
    session_history, workspace_changes,
};
pub use conversation::{
    Action, Conversation, Entry, EntryKind, Home, LiveChat, Opening, Queued, Quota, Talk,
    ToolState, propose_cards,
};
pub use intake::{Intake, ask, import_issue};
pub use news::{Audience, News, comment_draft, news_cards, saved_news, write_news};
pub use opencode::OpenCodeChat;
pub use report::summary_markdown;
pub use research::research;
pub use role::{
    Role, Stage, load_roles, remove_role, restore_default_roles, role_document, save_role,
};
pub use runner::{Coordinator, Limits, Step};
pub use store::{Chat, Device, Issue, IssueComment, NewTask, Store, Task, TaskEvent, TaskState};

use std::{fmt, io};

#[derive(Debug)]
pub enum CoordinatorError {
    Io(io::Error),
    Database(rusqlite::Error),
    Json(serde_json::Error),
    /// A refusal the operator can act on.
    Refused(String),
}

impl CoordinatorError {
    pub(crate) fn refused(message: impl Into<String>) -> Self {
        Self::Refused(message.into())
    }
}

impl fmt::Display for CoordinatorError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(formatter, "I/O failure: {error}"),
            Self::Database(error) => write!(formatter, "coordinator database failure: {error}"),
            Self::Json(error) => write!(formatter, "invalid JSON: {error}"),
            Self::Refused(message) => formatter.write_str(message),
        }
    }
}

impl std::error::Error for CoordinatorError {}

impl From<io::Error> for CoordinatorError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<rusqlite::Error> for CoordinatorError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Database(error)
    }
}

impl From<serde_json::Error> for CoordinatorError {
    fn from(error: serde_json::Error) -> Self {
        Self::Json(error)
    }
}
