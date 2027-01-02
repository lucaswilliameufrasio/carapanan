use crate::{CoordinatorError, agent::random_session, chat::Engine};
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs::OpenOptions,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    time::Duration,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskState {
    /// Waiting for the operator to accept the task itself.
    Proposed,
    Ready,
    Running,
    /// Verified; the push or pull request has started and its outcome may be uncertain.
    Publishing,
    /// Verified with evidence. Merge is the operator's decision.
    Verified,
    NeedsOperator,
    /// The operator closed the task as delivered.
    Delivered,
    Cancelled,
}

impl TaskState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Proposed => "proposed",
            Self::Ready => "ready",
            Self::Running => "running",
            Self::Publishing => "publishing",
            Self::Verified => "verified",
            Self::NeedsOperator => "needs_operator",
            Self::Delivered => "delivered",
            Self::Cancelled => "cancelled",
        }
    }

    fn parse(value: &str) -> Option<Self> {
        [
            Self::Proposed,
            Self::Ready,
            Self::Running,
            Self::Publishing,
            Self::Verified,
            Self::NeedsOperator,
            Self::Delivered,
            Self::Cancelled,
        ]
        .into_iter()
        .find(|state| state.as_str() == value)
    }
}

/// The issue a task came from, in a tracker that can receive a comment about the delivery.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Issue {
    /// Address of the tracker, so a comment never goes to another one.
    pub tracker: String,
    pub project: String,
    pub number: i64,
    /// What people call it, such as `APP-12`.
    pub key: String,
}

/// A comment the operator approved for the issue of a task. One for each task.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IssueComment {
    /// The tracker accepts the same key only once.
    pub key: String,
    pub body: String,
    /// None when it left and nobody knows if it arrived.
    pub sent_at_ms: Option<i64>,
}

/// What the operator agrees to before any agent runs.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct NewTask {
    /// Where the task came from, such as `local` or a tracker name.
    pub source: String,
    /// The key in that source. The coordinator keeps its own ID.
    pub external_key: String,
    pub title: String,
    pub request: String,
    pub repository: PathBuf,
    /// Branch, tag or commit the work starts from.
    pub base: String,
    /// Commands that prepare the worktree. They run isolated, with network.
    #[serde(default)]
    pub setup: Vec<String>,
    /// Commands that must succeed. They run isolated, without network.
    pub checks: Vec<String>,
    /// Extra paths the isolated commands may read.
    #[serde(default)]
    pub readable: Vec<PathBuf>,
    /// Open a pull request after verification.
    #[serde(default)]
    pub publish: bool,
    /// Commands that receive a file with everything about to be published and must succeed.
    #[serde(default)]
    pub publish_checks: Vec<String>,
    /// Never copied to another task.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issue: Option<Issue>,
}

#[derive(Clone, Debug)]
pub struct Task {
    pub id: i64,
    pub spec: NewTask,
    pub state: TaskState,
    pub attempts: u32,
    pub agent_session: Option<String>,
    pub branch: Option<String>,
    pub worktree: Option<PathBuf>,
    pub base_commit: Option<String>,
    pub head_commit: Option<String>,
    pub pull_request: Option<String>,
    /// Why the operator is needed, when they are.
    pub note: Option<String>,
    pub updated_at_ms: i64,
}

#[derive(Clone, Debug)]
pub struct TaskEvent {
    pub task_id: i64,
    pub at_ms: i64,
    pub kind: String,
    pub detail: String,
}

/// A conversation the operator can continue. The program that answers keeps what was said.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Chat {
    pub session: String,
    pub workspace: PathBuf,
    pub title: String,
    /// The agent's document name, when the conversation is with one.
    pub agent: Option<String>,
    pub engine: Engine,
    pub updated_at_ms: i64,
}

/// A browser the operator paired. Only the digest of its token is kept.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Device {
    pub id: i64,
    pub name: String,
    pub paired_at_ms: i64,
    pub seen_at_ms: i64,
}

pub struct Store {
    connection: Connection,
}

const COLUMNS: &str = "id, spec, state, attempts, agent_session, branch, worktree, base_commit, \
                       head_commit, pull_request, note, updated_at_ms";

impl Store {
    pub fn open(path: &Path) -> Result<Self, CoordinatorError> {
        // Create the file first so SQLite never creates it with broader permissions.
        OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            .open(path)?;
        let connection = Connection::open(path)?;
        connection.busy_timeout(Duration::from_secs(5))?;
        connection.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA foreign_keys = ON;
             CREATE TABLE IF NOT EXISTS tasks (
                 id INTEGER PRIMARY KEY AUTOINCREMENT,
                 source TEXT NOT NULL,
                 external_key TEXT NOT NULL,
                 spec TEXT NOT NULL,
                 state TEXT NOT NULL,
                 attempts INTEGER NOT NULL DEFAULT 0,
                 agent_session TEXT,
                 branch TEXT,
                 worktree TEXT,
                 base_commit TEXT,
                 head_commit TEXT,
                 pull_request TEXT,
                 note TEXT,
                 updated_at_ms INTEGER NOT NULL,
                 UNIQUE (source, external_key)
             ) STRICT;
             CREATE TABLE IF NOT EXISTS events (
                 id INTEGER PRIMARY KEY AUTOINCREMENT,
                 task_id INTEGER NOT NULL REFERENCES tasks (id),
                 at_ms INTEGER NOT NULL,
                 kind TEXT NOT NULL,
                 detail TEXT NOT NULL
             ) STRICT;
             CREATE TABLE IF NOT EXISTS chats (
                 session TEXT PRIMARY KEY,
                 workspace TEXT NOT NULL,
                 title TEXT NOT NULL,
                 agent TEXT,
                 updated_at_ms INTEGER NOT NULL,
                 engine TEXT NOT NULL DEFAULT 'claude'
             ) STRICT;
             CREATE TABLE IF NOT EXISTS pairing_codes (
                 digest TEXT PRIMARY KEY,
                 expires_at_ms INTEGER NOT NULL
             ) STRICT;
             CREATE TABLE IF NOT EXISTS devices (
                 id INTEGER PRIMARY KEY AUTOINCREMENT,
                 name TEXT NOT NULL,
                 digest TEXT NOT NULL UNIQUE,
                 paired_at_ms INTEGER NOT NULL,
                 seen_at_ms INTEGER NOT NULL
             ) STRICT;
             CREATE TABLE IF NOT EXISTS trusted_workspaces (path TEXT PRIMARY KEY) STRICT;
             CREATE TABLE IF NOT EXISTS issue_comments (
                 task_id INTEGER PRIMARY KEY REFERENCES tasks (id),
                 key TEXT NOT NULL,
                 body TEXT NOT NULL,
                 sent_at_ms INTEGER
             ) STRICT;
             CREATE INDEX IF NOT EXISTS events_by_time ON events (at_ms);",
        )?;
        let known: bool = connection.query_row(
            "SELECT EXISTS (SELECT 1 FROM pragma_table_info('chats') WHERE name = 'engine')",
            [],
            |row| row.get(0),
        )?;
        if !known {
            let added = connection.execute_batch(
                "ALTER TABLE chats ADD COLUMN engine TEXT NOT NULL DEFAULT 'claude'",
            );
            // Another process can add it between the question and the change.
            if let Err(error) = added
                && !error.to_string().contains("duplicate column")
            {
                return Err(error.into());
            }
        }
        Ok(Self { connection })
    }

    pub fn add(&mut self, spec: &NewTask, now_ms: i64) -> Result<i64, CoordinatorError> {
        for (name, value) in [
            ("source", &spec.source),
            ("key", &spec.external_key),
            ("title", &spec.title),
            ("request", &spec.request),
            ("base", &spec.base),
        ] {
            if value.trim().is_empty() {
                return Err(CoordinatorError::refused(format!("{name} cannot be empty")));
            }
        }
        if spec.checks.is_empty() || spec.checks.iter().any(|check| check.trim().is_empty()) {
            return Err(CoordinatorError::refused(
                "a task needs at least one check; without it there is no evidence",
            ));
        }
        let transaction = self.connection.transaction()?;
        let inserted = transaction.execute(
            "INSERT INTO tasks (source, external_key, spec, state, updated_at_ms)
             VALUES (?1, ?2, ?3, 'proposed', ?4) ON CONFLICT DO NOTHING",
            params![
                spec.source,
                spec.external_key,
                serde_json::to_string(spec)?,
                now_ms
            ],
        )?;
        if inserted == 0 {
            return Err(CoordinatorError::refused(format!(
                "task {} from {} already exists",
                spec.external_key, spec.source
            )));
        }
        let id = transaction.last_insert_rowid();
        insert_event(&transaction, id, now_ms, "proposed", &spec.title)?;
        transaction.commit()?;
        Ok(id)
    }

    pub fn get(&self, id: i64) -> Result<Task, CoordinatorError> {
        self.connection
            .query_row(
                &format!("SELECT {COLUMNS} FROM tasks WHERE id = ?1"),
                [id],
                read_task,
            )
            .optional()?
            .ok_or_else(|| CoordinatorError::refused(format!("task {id} does not exist")))
    }

    pub fn list(&self) -> Result<Vec<Task>, CoordinatorError> {
        let mut statement = self
            .connection
            .prepare(&format!("SELECT {COLUMNS} FROM tasks ORDER BY id"))?;
        let tasks = statement
            .query_map([], read_task)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(tasks)
    }

    pub fn events_since(&self, since_ms: i64) -> Result<Vec<TaskEvent>, CoordinatorError> {
        self.events("WHERE at_ms >= ?1 ORDER BY id", since_ms)
    }

    pub fn events_of(&self, task: i64) -> Result<Vec<TaskEvent>, CoordinatorError> {
        self.events("WHERE task_id = ?1 ORDER BY id", task)
    }

    /// The newest first, without each check.
    pub fn latest_events(&self, limit: i64) -> Result<Vec<TaskEvent>, CoordinatorError> {
        self.events("WHERE kind <> 'check' ORDER BY id DESC LIMIT ?1", limit)
    }

    fn events(&self, which: &str, value: i64) -> Result<Vec<TaskEvent>, CoordinatorError> {
        let mut statement = self.connection.prepare(&format!(
            "SELECT task_id, at_ms, kind, detail FROM events {which}"
        ))?;
        let events = statement
            .query_map([value], |row| {
                Ok(TaskEvent {
                    task_id: row.get(0)?,
                    at_ms: row.get(1)?,
                    kind: row.get(2)?,
                    detail: row.get(3)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(events)
    }

    /// Move a task only if it is still in one of `from`, so two callers cannot both win.
    pub fn transition(
        &mut self,
        id: i64,
        from: &[TaskState],
        to: TaskState,
        detail: &str,
        now_ms: i64,
    ) -> Result<(), CoordinatorError> {
        let transaction = self.connection.transaction()?;
        let current: Option<String> = transaction
            .query_row("SELECT state FROM tasks WHERE id = ?1", [id], |row| {
                row.get(0)
            })
            .optional()?;
        let Some(current) = current else {
            return Err(CoordinatorError::refused(format!(
                "task {id} does not exist"
            )));
        };
        if !from.iter().any(|state| state.as_str() == current) {
            return Err(CoordinatorError::refused(format!(
                "task {id} is {current}; it cannot become {}",
                to.as_str()
            )));
        }
        let note = (to == TaskState::NeedsOperator).then_some(detail);
        transaction.execute(
            "UPDATE tasks SET state = ?2, note = ?3, updated_at_ms = ?4 WHERE id = ?1",
            params![id, to.as_str(), note, now_ms],
        )?;
        insert_event(&transaction, id, now_ms, to.as_str(), detail)?;
        transaction.commit()?;
        Ok(())
    }

    /// Persist the progress fields. The state changes only through `transition`.
    pub fn save_progress(&mut self, task: &Task, now_ms: i64) -> Result<(), CoordinatorError> {
        self.connection.execute(
            "UPDATE tasks SET attempts = ?2, agent_session = ?3, branch = ?4, worktree = ?5,
                 base_commit = ?6, head_commit = ?7, pull_request = ?8, updated_at_ms = ?9
             WHERE id = ?1",
            params![
                task.id,
                task.attempts,
                task.agent_session,
                task.branch,
                task.worktree
                    .as_ref()
                    .map(|path| path.to_string_lossy().into_owned()),
                task.base_commit,
                task.head_commit,
                task.pull_request,
                now_ms
            ],
        )?;
        Ok(())
    }

    /// Remember a conversation, or that it was used again. The first title stays.
    pub fn save_chat(&self, chat: &Chat) -> Result<(), CoordinatorError> {
        self.connection.execute(
            "INSERT INTO chats (session, workspace, title, agent, updated_at_ms, engine)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT (session) DO UPDATE SET updated_at_ms = excluded.updated_at_ms",
            params![
                chat.session,
                path_text(&chat.workspace)?,
                chat.title,
                chat.agent,
                chat.updated_at_ms,
                chat.engine.as_str()
            ],
        )?;
        Ok(())
    }

    /// Conversations of a workspace, the latest first.
    pub fn chats(&self, workspace: &Path) -> Result<Vec<Chat>, CoordinatorError> {
        let mut statement = self.connection.prepare(
            "SELECT session, workspace, title, agent, updated_at_ms, engine FROM chats
             WHERE workspace = ?1 ORDER BY updated_at_ms DESC LIMIT 50",
        )?;
        let chats = statement
            .query_map([path_text(workspace)?], read_chat)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(chats)
    }

    /// Conversations of every folder, the latest first.
    pub fn all_chats(&self) -> Result<Vec<Chat>, CoordinatorError> {
        let mut statement = self.connection.prepare(
            "SELECT session, workspace, title, agent, updated_at_ms, engine FROM chats
             ORDER BY updated_at_ms DESC LIMIT 100",
        )?;
        let chats = statement
            .query_map([], read_chat)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(chats)
    }

    /// Accept a pairing code once, until it expires.
    pub fn save_pairing_code(
        &self,
        digest: &str,
        expires_at_ms: i64,
    ) -> Result<(), CoordinatorError> {
        self.connection.execute(
            "INSERT INTO pairing_codes (digest, expires_at_ms) VALUES (?1, ?2)",
            params![digest, expires_at_ms],
        )?;
        Ok(())
    }

    /// Trade a pairing code for a device. None when the code is unknown, used or expired.
    pub fn pair_device(
        &mut self,
        code_digest: &str,
        name: &str,
        token_digest: &str,
        now_ms: i64,
    ) -> Result<Option<Device>, CoordinatorError> {
        let transaction = self.connection.transaction()?;
        transaction.execute(
            "DELETE FROM pairing_codes WHERE expires_at_ms <= ?1",
            [now_ms],
        )?;
        let used =
            transaction.execute("DELETE FROM pairing_codes WHERE digest = ?1", [code_digest])?;
        let device = if used == 1 {
            transaction.execute(
                "INSERT INTO devices (name, digest, paired_at_ms, seen_at_ms)
                 VALUES (?1, ?2, ?3, ?3)",
                params![name, token_digest, now_ms],
            )?;
            Some(Device {
                id: transaction.last_insert_rowid(),
                name: name.to_owned(),
                paired_at_ms: now_ms,
                seen_at_ms: now_ms,
            })
        } else {
            None
        };
        transaction.commit()?;
        Ok(device)
    }

    pub fn device(&self, token_digest: &str) -> Result<Option<Device>, CoordinatorError> {
        Ok(self
            .connection
            .query_row(
                "SELECT id, name, paired_at_ms, seen_at_ms FROM devices WHERE digest = ?1",
                [token_digest],
                read_device,
            )
            .optional()?)
    }

    pub fn devices(&self) -> Result<Vec<Device>, CoordinatorError> {
        let mut statement = self.connection.prepare(
            "SELECT id, name, paired_at_ms, seen_at_ms FROM devices ORDER BY seen_at_ms DESC",
        )?;
        let devices = statement
            .query_map([], read_device)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(devices)
    }

    pub fn see_device(&self, id: i64, now_ms: i64) -> Result<(), CoordinatorError> {
        self.connection.execute(
            "UPDATE devices SET seen_at_ms = ?2 WHERE id = ?1",
            params![id, now_ms],
        )?;
        Ok(())
    }

    /// False when there was no such device.
    pub fn revoke_device(&self, id: i64) -> Result<bool, CoordinatorError> {
        let removed = self
            .connection
            .execute("DELETE FROM devices WHERE id = ?1", [id])?;
        Ok(removed == 1)
    }

    pub fn trust_workspace(&self, workspace: &Path) -> Result<(), CoordinatorError> {
        self.connection.execute(
            "INSERT INTO trusted_workspaces (path) VALUES (?1) ON CONFLICT DO NOTHING",
            [path_text(workspace)?],
        )?;
        Ok(())
    }

    pub fn trusts_workspace(&self, workspace: &Path) -> Result<bool, CoordinatorError> {
        Ok(self.connection.query_row(
            "SELECT EXISTS (SELECT 1 FROM trusted_workspaces WHERE path = ?1)",
            [path_text(workspace)?],
            |row| row.get(0),
        )?)
    }

    /// When each task was delivered for the last time.
    pub fn delivered(&self) -> Result<BTreeMap<i64, i64>, CoordinatorError> {
        let mut statement = self.connection.prepare(
            "SELECT task_id, MAX(at_ms) FROM events WHERE kind = 'delivered' GROUP BY task_id",
        )?;
        let tasks = statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<_, _>>()?;
        Ok(tasks)
    }

    /// The tasks the operator said are in production, and since when.
    pub fn live(&self) -> Result<BTreeMap<i64, i64>, CoordinatorError> {
        let mut statement = self.connection.prepare(
            "SELECT task_id, at_ms FROM events
             WHERE kind = 'live' AND id IN (
                 SELECT MAX(id) FROM events WHERE kind IN ('live', 'not_live') GROUP BY task_id
             )",
        )?;
        let tasks = statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<_, _>>()?;
        Ok(tasks)
    }

    /// Record that a delivered task is in production, or that it is not. False when nothing
    /// changed: it was already so, or it was not delivered.
    pub fn set_live(&mut self, id: i64, live: bool, now_ms: i64) -> Result<bool, CoordinatorError> {
        let changes =
            self.get(id)?.state == TaskState::Delivered && self.live()?.contains_key(&id) != live;
        if changes {
            let kind = if live { "live" } else { "not_live" };
            self.record(id, kind, "said by the operator", now_ms)?;
        }
        Ok(changes)
    }

    pub fn issue_comment(&self, id: i64) -> Result<Option<IssueComment>, CoordinatorError> {
        Ok(self
            .connection
            .query_row(
                "SELECT key, body, sent_at_ms FROM issue_comments WHERE task_id = ?1",
                [id],
                |row| {
                    Ok(IssueComment {
                        key: row.get(0)?,
                        body: row.get(1)?,
                        sent_at_ms: row.get(2)?,
                    })
                },
            )
            .optional()?)
    }

    /// Keep the comment before it leaves, so an uncertain answer is repeated with the same key and
    /// text.
    pub fn begin_comment(&mut self, id: i64, body: &str) -> Result<IssueComment, CoordinatorError> {
        let task = self.get(id)?;
        if task.state != TaskState::Delivered || task.spec.issue.is_none() {
            return Err(CoordinatorError::refused(
                "only a delivered task that came from a tracker can have a comment",
            ));
        }
        self.connection.execute(
            "INSERT INTO issue_comments (task_id, key, body) VALUES (?1, ?2, ?3)
             ON CONFLICT DO NOTHING",
            params![id, random_session()?, body],
        )?;
        let comment = self
            .issue_comment(id)?
            .ok_or_else(|| CoordinatorError::refused("the comment was not kept"))?;
        if comment.sent_at_ms.is_some() || comment.body != body {
            return Err(CoordinatorError::refused(
                "this task already has a comment with another text or already sent",
            ));
        }
        Ok(comment)
    }

    pub fn comment_sent(
        &mut self,
        id: i64,
        issue: &str,
        now_ms: i64,
    ) -> Result<(), CoordinatorError> {
        let transaction = self.connection.transaction()?;
        transaction.execute(
            "UPDATE issue_comments SET sent_at_ms = ?2 WHERE task_id = ?1",
            params![id, now_ms],
        )?;
        insert_event(&transaction, id, now_ms, "commented", issue)?;
        transaction.commit()?;
        Ok(())
    }

    /// Nothing was written in the tracker, so the operator can change the text.
    pub fn comment_refused(&mut self, id: i64) -> Result<(), CoordinatorError> {
        self.connection.execute(
            "DELETE FROM issue_comments WHERE task_id = ?1 AND sent_at_ms IS NULL",
            [id],
        )?;
        Ok(())
    }

    pub fn record(
        &mut self,
        id: i64,
        kind: &str,
        detail: &str,
        now_ms: i64,
    ) -> Result<(), CoordinatorError> {
        insert_event(&self.connection, id, now_ms, kind, detail)
    }
}

fn path_text(path: &Path) -> Result<&str, CoordinatorError> {
    path.to_str()
        .ok_or_else(|| CoordinatorError::refused("the folder name is not UTF-8"))
}

fn insert_event(
    connection: &Connection,
    id: i64,
    now_ms: i64,
    kind: &str,
    detail: &str,
) -> Result<(), CoordinatorError> {
    connection.execute(
        "INSERT INTO events (task_id, at_ms, kind, detail) VALUES (?1, ?2, ?3, ?4)",
        params![id, now_ms, kind, detail],
    )?;
    Ok(())
}

fn read_chat(row: &Row<'_>) -> rusqlite::Result<Chat> {
    Ok(Chat {
        session: row.get(0)?,
        workspace: PathBuf::from(row.get::<_, String>(1)?),
        title: row.get(2)?,
        agent: row.get(3)?,
        updated_at_ms: row.get(4)?,
        engine: Engine::parse(&row.get::<_, String>(5)?).unwrap_or_default(),
    })
}

fn read_device(row: &Row<'_>) -> rusqlite::Result<Device> {
    Ok(Device {
        id: row.get(0)?,
        name: row.get(1)?,
        paired_at_ms: row.get(2)?,
        seen_at_ms: row.get(3)?,
    })
}

fn read_task(row: &Row<'_>) -> rusqlite::Result<Task> {
    let invalid = |index, message: String| {
        rusqlite::Error::FromSqlConversionFailure(
            index,
            rusqlite::types::Type::Text,
            message.into(),
        )
    };
    let spec: String = row.get(1)?;
    let state: String = row.get(2)?;
    Ok(Task {
        id: row.get(0)?,
        spec: serde_json::from_str(&spec).map_err(|error| invalid(1, error.to_string()))?,
        state: TaskState::parse(&state).ok_or_else(|| invalid(2, "unknown state".into()))?,
        attempts: row.get(3)?,
        agent_session: row.get(4)?,
        branch: row.get(5)?,
        worktree: row.get::<_, Option<String>>(6)?.map(PathBuf::from),
        base_commit: row.get(7)?,
        head_commit: row.get(8)?,
        pull_request: row.get(9)?,
        note: row.get(10)?,
        updated_at_ms: row.get(11)?,
    })
}
