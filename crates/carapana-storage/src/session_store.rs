use std::{collections::HashSet, error::Error, fmt};

use carapana_protocol::{Outcome, QueuedMessage, Selection};
use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};
use serde::{Deserialize, Serialize};

use crate::{
    Database, WorkspaceFileMetadata, WorkspaceFileMetadataError, WorkspaceFileValidation,
    WorkspaceFileValidationStatus, WorkspaceMetadata, WorkspaceMetadataError,
    WorkspaceValidationReport,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StoredSessionStatus {
    Active,
    Paused,
    Hibernated,
}

impl StoredSessionStatus {
    fn as_db_value(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Paused => "paused",
            Self::Hibernated => "hibernated",
        }
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PersistedSession {
    pub session_id: String,
    pub status: StoredSessionStatus,
    pub queued_messages: Vec<QueuedMessage>,
    #[serde(default)]
    pub active_message: Option<QueuedMessage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pause_reason: Option<Outcome>,
    #[serde(default)]
    pub recovery_needs_revalidation: bool,
    #[serde(default)]
    pub active_work_uncertain: bool,
    #[serde(default)]
    pub workspace: Option<WorkspaceMetadata>,
    #[serde(default)]
    pub workspace_files: Vec<WorkspaceFileMetadata>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) recovery_path_acknowledgments: Vec<RecoveryPathAcknowledgment>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub event_sequence: i64,
}

impl fmt::Debug for PersistedSession {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PersistedSession")
            .field("session_id", &"[redacted]")
            .field("status", &self.status)
            .field("queued_count", &self.queued_messages.len())
            .field("has_active_message", &self.active_message.is_some())
            .field(
                "recovery_needs_revalidation",
                &self.recovery_needs_revalidation,
            )
            .field("active_work_uncertain", &self.active_work_uncertain)
            .field("event_sequence", &self.event_sequence)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[doc(hidden)]
pub struct RecoveryPathAcknowledgment {
    relative_path_bytes: Vec<u8>,
    status: WorkspaceFileValidationStatus,
    current_state: Option<WorkspaceFileMetadata>,
}

impl fmt::Debug for RecoveryPathAcknowledgment {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RecoveryPathAcknowledgment")
            .field("relative_path", &"[redacted]")
            .field("status", &self.status)
            .field("current_state", &self.current_state)
            .finish()
    }
}

impl RecoveryPathAcknowledgment {
    pub fn relative_path(&self) -> std::path::PathBuf {
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStringExt;
            std::path::PathBuf::from(std::ffi::OsString::from_vec(
                self.relative_path_bytes.clone(),
            ))
        }
        #[cfg(not(unix))]
        {
            std::path::PathBuf::from(
                String::from_utf8_lossy(&self.relative_path_bytes).into_owned(),
            )
        }
    }

    pub fn status(&self) -> WorkspaceFileValidationStatus {
        self.status
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum StoredSessionEvent {
    Created {
        session_id: String,
        #[serde(default)]
        workspace: Option<WorkspaceMetadata>,
    },
    WorkspaceFileObserved {
        observation: WorkspaceFileMetadata,
    },
    MessageQueued {
        message: QueuedMessage,
    },
    MessageRemoved {
        message_id: String,
    },
    MessageMoved {
        message_id: String,
        before_message_id: Option<String>,
    },
    MessageEdited {
        message: QueuedMessage,
    },
    Hibernated,
    Woken,
    MessageStarted {
        message_id: String,
    },
    Paused,
    PausedForOutcome {
        outcome: Outcome,
    },
    Completed {
        message_id: String,
        outcome: Outcome,
    },
    RecoveredPaused {
        active_message_id: Option<String>,
    },
    RecoveryPathAcknowledged {
        acknowledgment: RecoveryPathAcknowledgment,
    },
    RecoveryResumed {
        active_message_id: Option<String>,
        reviewed_event_sequence: i64,
    },
}

impl fmt::Debug for StoredSessionEvent {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("StoredSessionEvent")
            .field("type", &self.event_type())
            .field("payload", &"[redacted]")
            .finish()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StoredSessionEventRecord {
    pub sequence: i64,
    pub occurred_at_ms: i64,
    pub event: StoredSessionEvent,
}

/// Historical pause association derived by replay, never from the current snapshot.
#[derive(Clone, PartialEq, Eq)]
pub struct PauseContextEventRecord {
    pub record: StoredSessionEventRecord,
    pub paused_message_id: Option<String>,
}

impl fmt::Debug for PauseContextEventRecord {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PauseContextEventRecord")
            .field("record", &self.record)
            .field("paused_message_id", &"[redacted]")
            .finish()
    }
}

impl StoredSessionEvent {
    pub fn event_type(&self) -> &'static str {
        match self {
            Self::Created { .. } => "created",
            Self::WorkspaceFileObserved { .. } => "workspace_file_observed",
            Self::MessageQueued { .. } => "message_queued",
            Self::MessageRemoved { .. } => "message_removed",
            Self::MessageMoved { .. } => "message_moved",
            Self::MessageEdited { .. } => "message_edited",
            Self::Hibernated => "hibernated",
            Self::Woken => "woken",
            Self::MessageStarted { .. } => "message_started",
            Self::Paused => "paused",
            Self::PausedForOutcome { .. } => "paused_for_outcome",
            Self::Completed { .. } => "completed",
            Self::RecoveredPaused { .. } => "recovered_paused",
            Self::RecoveryPathAcknowledged { .. } => "recovery_path_acknowledged",
            Self::RecoveryResumed { .. } => "recovery_resumed",
        }
    }
}

pub enum SessionStoreError {
    Sqlite(rusqlite::Error),
    InvalidJson,
    InvalidSessionId,
    InvalidTimestamp,
    SessionAlreadyExists,
    SessionNotFound,
    InvalidMessageId,
    InvalidMessageContent,
    SensitiveMessage,
    SensitiveSessionId,
    SensitiveWorkspacePath,
    DuplicateMessageId,
    QueueVersionConflict,
    QueuedMessageNotFound,
    InvalidEventHistory,
    InvalidEventCursor,
    InvalidTransition,
    RevalidationRequired,
    NoActiveMessage,
    WorkspaceMetadata(WorkspaceMetadataError),
    WorkspaceFileMetadata(WorkspaceFileMetadataError),
    WorkspaceNotConfigured,
    RecoveryNotPending,
    RecoveryPathNotAcknowledgable,
    RecoveryAcknowledgmentRequired,
    RecoveryAcknowledgmentStale,
    RecoveryBlocked,
}

impl fmt::Debug for SessionStoreError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Sqlite(_) => formatter
                .debug_tuple("Sqlite")
                .field(&"[redacted]")
                .finish(),
            _ => fmt::Display::fmt(self, formatter),
        }
    }
}

impl fmt::Display for SessionStoreError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Sqlite(_) => formatter.write_str("SQLite session operation failed"),
            Self::InvalidJson => formatter.write_str("session JSON is invalid"),
            Self::InvalidSessionId => formatter.write_str("session id must not be blank"),
            Self::InvalidTimestamp => {
                formatter.write_str("timestamp must be non-negative and monotonic")
            }
            Self::SessionAlreadyExists => formatter.write_str("session already exists"),
            Self::SessionNotFound => formatter.write_str("session does not exist"),
            Self::InvalidMessageId => formatter.write_str("message id must not be blank"),
            Self::InvalidMessageContent => {
                formatter.write_str("message text or selection is invalid")
            }
            Self::SensitiveMessage => {
                formatter.write_str("message contains protected private-key material")
            }
            Self::SensitiveSessionId => {
                formatter.write_str("session identifier contains protected private-key material")
            }
            Self::SensitiveWorkspacePath => {
                formatter.write_str("workspace path contains protected private-key material")
            }
            Self::DuplicateMessageId => {
                formatter.write_str("message id already exists in this session")
            }
            Self::QueueVersionConflict => {
                formatter.write_str("session changed; refresh before removing queued work")
            }
            Self::QueuedMessageNotFound => formatter.write_str("message is not queued"),
            Self::InvalidEventHistory => {
                formatter.write_str("session event history is inconsistent")
            }
            Self::InvalidEventCursor => {
                formatter.write_str("session event cursor is outside the event history")
            }
            Self::InvalidTransition => {
                formatter.write_str("session transition is not valid in the current state")
            }
            Self::RevalidationRequired => {
                formatter.write_str("session state must be revalidated before advancing")
            }
            Self::NoActiveMessage => formatter.write_str("session has no active message"),
            Self::WorkspaceMetadata(error) => {
                write!(formatter, "invalid session workspace: {error}")
            }
            Self::WorkspaceFileMetadata(error) => {
                write!(formatter, "invalid session workspace file: {error}")
            }
            Self::WorkspaceNotConfigured => {
                formatter.write_str("session has no configured workspace")
            }
            Self::RecoveryNotPending => {
                formatter.write_str("session has no pending recovery review")
            }
            Self::RecoveryPathNotAcknowledgable => {
                formatter.write_str("workspace path does not have an acknowledgeable status")
            }
            Self::RecoveryAcknowledgmentRequired => {
                formatter.write_str("workspace path requires explicit acknowledgment")
            }
            Self::RecoveryAcknowledgmentStale => {
                formatter.write_str("workspace changed after its recovery acknowledgment")
            }
            Self::RecoveryBlocked => {
                formatter.write_str("workspace review contains a blocking status")
            }
        }
    }
}

impl Error for SessionStoreError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::WorkspaceMetadata(error) => Some(error),
            Self::WorkspaceFileMetadata(error) => Some(error),
            _ => None,
        }
    }
}

impl From<rusqlite::Error> for SessionStoreError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Sqlite(error)
    }
}

impl From<serde_json::Error> for SessionStoreError {
    fn from(_: serde_json::Error) -> Self {
        Self::InvalidJson
    }
}

pub(super) fn create_session(
    database: &mut Database,
    session_id: &str,
    now_ms: i64,
) -> Result<PersistedSession, SessionStoreError> {
    create_session_with_optional_workspace(database, session_id, None, now_ms)
}

pub(super) fn create_session_with_workspace(
    database: &mut Database,
    session_id: &str,
    workspace: WorkspaceMetadata,
    now_ms: i64,
) -> Result<PersistedSession, SessionStoreError> {
    workspace
        .verify_current()
        .map_err(SessionStoreError::WorkspaceMetadata)?;
    create_session_with_optional_workspace(database, session_id, Some(workspace), now_ms)
}

fn create_session_with_optional_workspace(
    database: &mut Database,
    session_id: &str,
    workspace: Option<WorkspaceMetadata>,
    now_ms: i64,
) -> Result<PersistedSession, SessionStoreError> {
    validate_session_id(session_id)?;
    validate_timestamp(now_ms)?;
    if crate::sensitive_content::contains_private_key_pem_marker(session_id.as_bytes()) {
        return Err(SessionStoreError::SensitiveSessionId);
    }
    if workspace.as_ref().is_some_and(|metadata| {
        crate::sensitive_content::contains_private_key_pem_marker(
            metadata.path().as_os_str().as_encoded_bytes(),
        )
    }) {
        return Err(SessionStoreError::SensitiveWorkspacePath);
    }

    let transaction = database
        .connection
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    let exists: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM sessions WHERE session_id = ?1)",
        [session_id],
        |row| row.get(0),
    )?;
    if exists {
        return Err(SessionStoreError::SessionAlreadyExists);
    }

    let mut session = PersistedSession {
        session_id: session_id.to_owned(),
        status: StoredSessionStatus::Paused,
        queued_messages: Vec::new(),
        active_message: None,
        pause_reason: None,
        recovery_needs_revalidation: false,
        active_work_uncertain: false,
        workspace: workspace.clone(),
        workspace_files: Vec::new(),
        recovery_path_acknowledgments: Vec::new(),
        created_at_ms: now_ms,
        updated_at_ms: now_ms,
        event_sequence: 0,
    };
    transaction.execute(
        "INSERT INTO sessions (session_id, state, created_at_ms, updated_at_ms) VALUES (?1, ?2, ?3, ?3)",
        params![session_id, session.status.as_db_value(), now_ms],
    )?;
    append_event(
        &transaction,
        &mut session,
        StoredSessionEvent::Created {
            session_id: session_id.to_owned(),
            workspace,
        },
        now_ms,
    )?;
    write_snapshot(&transaction, &session)?;
    transaction.commit()?;
    Ok(session)
}

pub(super) fn enqueue_message(
    database: &mut Database,
    session_id: &str,
    message: QueuedMessage,
    now_ms: i64,
) -> Result<PersistedSession, SessionStoreError> {
    validate_session_id(session_id)?;
    validate_timestamp(now_ms)?;
    if message.id.trim().is_empty() {
        return Err(SessionStoreError::InvalidMessageId);
    }
    validate_edit_content(&message.text, &message.selection)?;
    let fields = [
        message.id.as_str(),
        message.text.as_str(),
        message.origin.as_str(),
        message.selection.profile.as_str(),
        message.selection.provider.as_str(),
        message.selection.model.as_str(),
        message.selection.variant.as_str(),
    ];
    if fields
        .iter()
        .any(|field| crate::sensitive_content::contains_private_key_pem_marker(field.as_bytes()))
    {
        return Err(SessionStoreError::SensitiveMessage);
    }

    let transaction = database
        .connection
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut session = load_session_tx(&transaction, session_id)?;
    if now_ms < session.updated_at_ms {
        return Err(SessionStoreError::InvalidTimestamp);
    }
    // Do not acknowledge another message on top of a snapshot that already lost or altered work.
    // Replay and the subsequent write share this transaction, so concurrent enqueues serialize.
    let replayed = replay_events(&transaction, session_id)?;
    if session != replayed {
        return Err(SessionStoreError::InvalidEventHistory);
    }
    let duplicate_id: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM session_events WHERE session_id = ?1 AND event_type = 'message_queued' AND json_extract(payload_json, '$.message.id') = ?2)",
        rusqlite::params![session_id, message.id],
        |row| row.get(0),
    )?;
    if duplicate_id {
        return Err(SessionStoreError::DuplicateMessageId);
    }
    session.queued_messages.push(message.clone());
    append_event(
        &transaction,
        &mut session,
        StoredSessionEvent::MessageQueued { message },
        now_ms,
    )?;
    transaction.execute(
        "UPDATE sessions SET updated_at_ms = ?2 WHERE session_id = ?1",
        params![session_id, now_ms],
    )?;
    write_snapshot(&transaction, &session)?;
    transaction.commit()?;
    Ok(session)
}

pub(super) fn remove_queued_message(
    database: &mut Database,
    session_id: &str,
    message_id: &str,
    expected_sequence: i64,
    now_ms: i64,
) -> Result<PersistedSession, SessionStoreError> {
    validate_session_id(session_id)?;
    validate_timestamp(now_ms)?;
    if message_id.trim().is_empty() {
        return Err(SessionStoreError::InvalidMessageId);
    }
    let transaction = database
        .connection
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut session = load_session_tx(&transaction, session_id)?;
    validate_transition_time(&session, now_ms)?;
    if session.event_sequence != expected_sequence {
        return Err(SessionStoreError::QueueVersionConflict);
    }
    if replay_events(&transaction, session_id)? != session {
        return Err(SessionStoreError::InvalidEventHistory);
    }
    if !session
        .queued_messages
        .iter()
        .any(|message| message.id == message_id)
    {
        return Err(SessionStoreError::QueuedMessageNotFound);
    }
    apply_and_persist(
        &transaction,
        &mut session,
        StoredSessionEvent::MessageRemoved {
            message_id: message_id.to_owned(),
        },
        now_ms,
    )?;
    transaction.commit()?;
    Ok(session)
}

pub(super) fn move_queued_message(
    database: &mut Database,
    session_id: &str,
    message_id: &str,
    before_message_id: Option<&str>,
    expected_sequence: i64,
    now_ms: i64,
) -> Result<PersistedSession, SessionStoreError> {
    validate_session_id(session_id)?;
    validate_timestamp(now_ms)?;
    if message_id.trim().is_empty() || before_message_id.is_some_and(|id| id.trim().is_empty()) {
        return Err(SessionStoreError::InvalidMessageId);
    }
    let transaction = database
        .connection
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut session = load_session_tx(&transaction, session_id)?;
    validate_transition_time(&session, now_ms)?;
    if session.event_sequence != expected_sequence {
        return Err(SessionStoreError::QueueVersionConflict);
    }
    if replay_events(&transaction, session_id)? != session {
        return Err(SessionStoreError::InvalidEventHistory);
    }
    let mut candidate = session.queued_messages.clone();
    move_queue_item(&mut candidate, message_id, before_message_id)?;
    apply_and_persist(
        &transaction,
        &mut session,
        StoredSessionEvent::MessageMoved {
            message_id: message_id.to_owned(),
            before_message_id: before_message_id.map(str::to_owned),
        },
        now_ms,
    )?;
    transaction.commit()?;
    Ok(session)
}

pub(super) fn edit_queued_message(
    database: &mut Database,
    session_id: &str,
    message_id: &str,
    text: &str,
    selection: &Selection,
    expected_sequence: i64,
    now_ms: i64,
) -> Result<PersistedSession, SessionStoreError> {
    validate_session_id(session_id)?;
    validate_timestamp(now_ms)?;
    if message_id.trim().is_empty() {
        return Err(SessionStoreError::InvalidMessageId);
    }
    validate_edit_content(text, selection)?;
    let transaction = database
        .connection
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut session = load_session_tx(&transaction, session_id)?;
    validate_transition_time(&session, now_ms)?;
    if session.event_sequence != expected_sequence {
        return Err(SessionStoreError::QueueVersionConflict);
    }
    if replay_events(&transaction, session_id)? != session {
        return Err(SessionStoreError::InvalidEventHistory);
    }
    let original = session
        .queued_messages
        .iter()
        .find(|message| message.id == message_id)
        .ok_or(SessionStoreError::QueuedMessageNotFound)?;
    if original.text == text && original.selection == *selection {
        return Err(SessionStoreError::InvalidTransition);
    }
    let mut edited = original.clone();
    edited.text = text.to_owned();
    edited.selection = selection.clone();
    apply_and_persist(
        &transaction,
        &mut session,
        StoredSessionEvent::MessageEdited { message: edited },
        now_ms,
    )?;
    transaction.commit()?;
    Ok(session)
}

fn validate_edit_content(text: &str, selection: &Selection) -> Result<(), SessionStoreError> {
    let fields = [
        &selection.profile,
        &selection.provider,
        &selection.model,
        &selection.variant,
    ];
    if text.trim().is_empty()
        || text.len() > carapana_protocol::MAX_QUEUED_MESSAGE_BYTES
        || fields.iter().any(|field| {
            field.trim().is_empty() || field.len() > carapana_protocol::MAX_SELECTION_FIELD_BYTES
        })
    {
        return Err(SessionStoreError::InvalidMessageContent);
    }
    if crate::sensitive_content::contains_private_key_pem_marker(text.as_bytes())
        || fields.iter().any(|field| {
            crate::sensitive_content::contains_private_key_pem_marker(field.as_bytes())
        })
    {
        return Err(SessionStoreError::SensitiveMessage);
    }
    Ok(())
}

fn move_queue_item(
    queue: &mut Vec<QueuedMessage>,
    message_id: &str,
    before: Option<&str>,
) -> Result<(), SessionStoreError> {
    let source = queue
        .iter()
        .position(|message| message.id == message_id)
        .ok_or(SessionStoreError::QueuedMessageNotFound)?;
    let target = match before {
        Some(id) => queue
            .iter()
            .position(|message| message.id == id)
            .ok_or(SessionStoreError::QueuedMessageNotFound)?,
        None => queue.len(),
    };
    if target == source || target == source + 1 {
        return Err(SessionStoreError::InvalidTransition);
    }
    let message = queue.remove(source);
    let insertion = if source < target { target - 1 } else { target };
    queue.insert(insertion, message);
    Ok(())
}

pub(super) fn observe_workspace_file(
    database: &mut Database,
    session_id: &str,
    relative_path: impl AsRef<std::path::Path>,
    now_ms: i64,
) -> Result<PersistedSession, SessionStoreError> {
    record_workspace_file(database, session_id, relative_path, now_ms, false)
}

pub(super) fn observe_workspace_file_with_hash(
    database: &mut Database,
    session_id: &str,
    relative_path: impl AsRef<std::path::Path>,
    now_ms: i64,
) -> Result<PersistedSession, SessionStoreError> {
    record_workspace_file(database, session_id, relative_path, now_ms, true)
}

fn record_workspace_file(
    database: &mut Database,
    session_id: &str,
    relative_path: impl AsRef<std::path::Path>,
    now_ms: i64,
    with_hash: bool,
) -> Result<PersistedSession, SessionStoreError> {
    validate_session_id(session_id)?;
    validate_timestamp(now_ms)?;
    let relative_path = relative_path.as_ref();
    if crate::sensitive_content::contains_private_key_pem_marker(
        relative_path.as_os_str().as_encoded_bytes(),
    ) {
        return Err(SessionStoreError::SensitiveWorkspacePath);
    }
    let transaction = database
        .connection
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut session = load_session_tx(&transaction, session_id)?;
    validate_transition_time(&session, now_ms)?;
    if replay_events(&transaction, session_id)? != session {
        return Err(SessionStoreError::InvalidEventHistory);
    }
    let workspace = session
        .workspace
        .as_ref()
        .ok_or(SessionStoreError::WorkspaceNotConfigured)?;
    let observation = if with_hash {
        workspace.observe_file_with_hash(relative_path)
    } else {
        workspace.observe_file(relative_path)
    }
    .map_err(SessionStoreError::WorkspaceFileMetadata)?;
    apply_and_persist(
        &transaction,
        &mut session,
        StoredSessionEvent::WorkspaceFileObserved { observation },
        now_ms,
    )?;
    transaction.commit()?;
    Ok(session)
}

pub(super) fn validate_workspace_files(
    database: &Database,
    session_id: &str,
) -> Result<(), SessionStoreError> {
    let session = load_replay_consistent(database, session_id)?;
    let workspace = session
        .workspace
        .as_ref()
        .ok_or(SessionStoreError::WorkspaceNotConfigured)?;
    workspace
        .verify_current()
        .map_err(SessionStoreError::WorkspaceMetadata)?;
    for observation in &session.workspace_files {
        observation
            .verify_current(workspace)
            .map_err(SessionStoreError::WorkspaceFileMetadata)?;
    }
    Ok(())
}

pub(super) fn review_workspace_files(
    database: &Database,
    session_id: &str,
) -> Result<WorkspaceValidationReport, SessionStoreError> {
    let session = load_replay_consistent(database, session_id)?;
    review_session_workspace_files(&session)
}

fn load_replay_consistent(
    database: &Database,
    session_id: &str,
) -> Result<PersistedSession, SessionStoreError> {
    validate_session_id(session_id)?;
    let transaction = database.connection.unchecked_transaction()?;
    let session = load_session_connection(&transaction, session_id)?;
    if replay_events(&transaction, session_id)? != session {
        return Err(SessionStoreError::InvalidEventHistory);
    }
    transaction.commit()?;
    Ok(session)
}

fn review_session_workspace_files(
    session: &PersistedSession,
) -> Result<WorkspaceValidationReport, SessionStoreError> {
    let workspace = session
        .workspace
        .as_ref()
        .ok_or(SessionStoreError::WorkspaceNotConfigured)?;
    workspace
        .verify_current()
        .map_err(SessionStoreError::WorkspaceMetadata)?;

    let mut files = Vec::with_capacity(session.workspace_files.len());
    for observation in &session.workspace_files {
        let status = match observation.verify_current(workspace) {
            Ok(()) => WorkspaceFileValidationStatus::Unchanged,
            Err(WorkspaceFileMetadataError::Workspace(error)) => {
                return Err(SessionStoreError::WorkspaceMetadata(error));
            }
            Err(error) => workspace_file_validation_status(&error),
        };
        files.push(WorkspaceFileValidation {
            relative_path: observation.relative_path(),
            status,
        });
    }
    Ok(WorkspaceValidationReport { files })
}

pub(super) fn acknowledge_recovery_path(
    database: &mut Database,
    session_id: &str,
    relative_path: impl AsRef<std::path::Path>,
    now_ms: i64,
) -> Result<WorkspaceFileValidation, SessionStoreError> {
    validate_session_id(session_id)?;
    validate_timestamp(now_ms)?;
    let relative_path = relative_path.as_ref();
    let transaction = database
        .connection
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut session = load_session_tx(&transaction, session_id)?;
    validate_transition_time(&session, now_ms)?;
    if session.status != StoredSessionStatus::Paused || !session.recovery_needs_revalidation {
        return Err(SessionStoreError::RecoveryNotPending);
    }
    if replay_events(&transaction, session_id)? != session {
        return Err(SessionStoreError::InvalidEventHistory);
    }
    let workspace = session
        .workspace
        .as_ref()
        .ok_or(SessionStoreError::WorkspaceNotConfigured)?;
    workspace
        .verify_current()
        .map_err(SessionStoreError::WorkspaceMetadata)?;

    let report = review_session_workspace_files(&session)?;
    let current_status = report
        .files
        .iter()
        .find(|file| file.relative_path == relative_path)
        .map(|file| file.status)
        .ok_or(SessionStoreError::RecoveryPathNotAcknowledgable)?;
    if !matches!(
        current_status,
        WorkspaceFileValidationStatus::Changed
            | WorkspaceFileValidationStatus::Missing
            | WorkspaceFileValidationStatus::TooLarge
    ) {
        return Err(SessionStoreError::RecoveryPathNotAcknowledgable);
    }

    let current_state = match current_status {
        WorkspaceFileValidationStatus::Missing => None,
        WorkspaceFileValidationStatus::TooLarge => Some(
            workspace
                .observe_file(relative_path)
                .map_err(SessionStoreError::WorkspaceFileMetadata)?,
        ),
        WorkspaceFileValidationStatus::Changed => {
            let baseline = session
                .workspace_files
                .iter()
                .find(|file| file.relative_path() == relative_path)
                .ok_or(SessionStoreError::InvalidEventHistory)?;
            if baseline.content_sha256().is_some() {
                match workspace.observe_file_with_hash(relative_path) {
                    Ok(observation) => Some(observation),
                    Err(WorkspaceFileMetadataError::FileTooLarge(_)) => Some(
                        workspace
                            .observe_file(relative_path)
                            .map_err(SessionStoreError::WorkspaceFileMetadata)?,
                    ),
                    Err(error) => return Err(SessionStoreError::WorkspaceFileMetadata(error)),
                }
            } else {
                Some(
                    workspace
                        .observe_file(relative_path)
                        .map_err(SessionStoreError::WorkspaceFileMetadata)?,
                )
            }
        }
        _ => return Err(SessionStoreError::RecoveryPathNotAcknowledgable),
    };
    let acknowledgment = RecoveryPathAcknowledgment {
        relative_path_bytes: path_bytes(relative_path),
        status: current_status,
        current_state,
    };
    apply_and_persist(
        &transaction,
        &mut session,
        StoredSessionEvent::RecoveryPathAcknowledged { acknowledgment },
        now_ms,
    )?;
    transaction.commit()?;
    Ok(WorkspaceFileValidation {
        relative_path: relative_path.to_owned(),
        status: current_status,
    })
}

pub(super) fn resume_recovered_session(
    database: &mut Database,
    session_id: &str,
    now_ms: i64,
) -> Result<PersistedSession, SessionStoreError> {
    validate_session_id(session_id)?;
    validate_timestamp(now_ms)?;
    let transaction = database
        .connection
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut session = load_session_tx(&transaction, session_id)?;
    validate_transition_time(&session, now_ms)?;
    if session.status != StoredSessionStatus::Paused || !session.recovery_needs_revalidation {
        return Err(SessionStoreError::RecoveryNotPending);
    }
    if replay_events(&transaction, session_id)? != session {
        return Err(SessionStoreError::InvalidEventHistory);
    }
    let active_message_id = session
        .active_message
        .as_ref()
        .map(|message| message.id.clone())
        .ok_or(SessionStoreError::InvalidTransition)?;
    let workspace = session
        .workspace
        .as_ref()
        .ok_or(SessionStoreError::WorkspaceNotConfigured)?;
    workspace
        .verify_current()
        .map_err(SessionStoreError::WorkspaceMetadata)?;

    let report = review_session_workspace_files(&session)?;
    for file in &report.files {
        match file.status {
            WorkspaceFileValidationStatus::Unchanged => {}
            WorkspaceFileValidationStatus::Changed
            | WorkspaceFileValidationStatus::Missing
            | WorkspaceFileValidationStatus::TooLarge => {
                let acknowledgment = session
                    .recovery_path_acknowledgments
                    .iter()
                    .find(|acknowledgment| acknowledgment.relative_path() == file.relative_path)
                    .ok_or(SessionStoreError::RecoveryAcknowledgmentRequired)?;
                if acknowledgment.status != file.status {
                    return Err(SessionStoreError::RecoveryAcknowledgmentStale);
                }
                match (&file.status, &acknowledgment.current_state) {
                    (WorkspaceFileValidationStatus::Missing, None) => {
                        verify_path_remains_missing(workspace, &file.relative_path)?;
                    }
                    (
                        WorkspaceFileValidationStatus::Changed
                        | WorkspaceFileValidationStatus::TooLarge,
                        Some(current_state),
                    ) if current_state.relative_path() == file.relative_path => {
                        current_state
                            .verify_current(workspace)
                            .map_err(|_| SessionStoreError::RecoveryAcknowledgmentStale)?;
                    }
                    _ => return Err(SessionStoreError::RecoveryAcknowledgmentStale),
                }
            }
            WorkspaceFileValidationStatus::Unreadable
            | WorkspaceFileValidationStatus::Unsafe
            | WorkspaceFileValidationStatus::Unavailable => {
                return Err(SessionStoreError::RecoveryBlocked);
            }
        }
    }

    let reviewed_event_sequence = session.event_sequence;
    apply_and_persist(
        &transaction,
        &mut session,
        StoredSessionEvent::RecoveryResumed {
            active_message_id: Some(active_message_id),
            reviewed_event_sequence,
        },
        now_ms,
    )?;
    transaction.commit()?;
    Ok(session)
}

fn verify_path_remains_missing(
    workspace: &WorkspaceMetadata,
    relative_path: &std::path::Path,
) -> Result<(), SessionStoreError> {
    match workspace.observe_file(relative_path) {
        Err(WorkspaceFileMetadataError::Io(error))
            if error.kind() == std::io::ErrorKind::NotFound =>
        {
            Ok(())
        }
        Ok(_) | Err(_) => Err(SessionStoreError::RecoveryAcknowledgmentStale),
    }
}

fn path_bytes(path: &std::path::Path) -> Vec<u8> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        path.as_os_str().as_bytes().to_vec()
    }
    #[cfg(not(unix))]
    {
        path.to_string_lossy().as_bytes().to_vec()
    }
}

fn workspace_file_validation_status(
    error: &WorkspaceFileMetadataError,
) -> WorkspaceFileValidationStatus {
    match error {
        WorkspaceFileMetadataError::Workspace(_) => WorkspaceFileValidationStatus::Unavailable,
        WorkspaceFileMetadataError::Io(error) => io_validation_status(error),
        WorkspaceFileMetadataError::Changed(_) => WorkspaceFileValidationStatus::Changed,
        WorkspaceFileMetadataError::InvalidRelativePath(_)
        | WorkspaceFileMetadataError::UnsafePath(_)
        | WorkspaceFileMetadataError::NotRegularFile(_)
        | WorkspaceFileMetadataError::SensitivePath(_)
        | WorkspaceFileMetadataError::SensitiveContent => WorkspaceFileValidationStatus::Unsafe,
        WorkspaceFileMetadataError::FileTooLarge(_) => WorkspaceFileValidationStatus::TooLarge,
    }
}

fn io_validation_status(error: &std::io::Error) -> WorkspaceFileValidationStatus {
    match error.kind() {
        std::io::ErrorKind::NotFound => WorkspaceFileValidationStatus::Missing,
        std::io::ErrorKind::PermissionDenied => WorkspaceFileValidationStatus::Unreadable,
        _ => WorkspaceFileValidationStatus::Unavailable,
    }
}

pub(super) fn load_session(
    database: &Database,
    session_id: &str,
) -> Result<PersistedSession, SessionStoreError> {
    load_replay_consistent(database, session_id)
}

pub(super) fn list_sessions(
    database: &mut Database,
    active_only: bool,
) -> Result<Vec<PersistedSession>, SessionStoreError> {
    let transaction = database
        .connection
        .transaction_with_behavior(TransactionBehavior::Deferred)?;
    let session_ids = {
        let mut statement = transaction.prepare(
            "SELECT session_id FROM sessions WHERE (?1 = 0 OR state = 'active') ORDER BY updated_at_ms DESC, session_id ASC",
        )?;
        let rows = statement.query_map([active_only], |row| row.get::<_, String>(0))?;
        rows.collect::<Result<Vec<_>, _>>()?
    };
    let mut sessions = Vec::with_capacity(session_ids.len());
    for session_id in &session_ids {
        let session = load_session_connection(&transaction, session_id)?;
        if replay_events(&transaction, session_id)? != session {
            return Err(SessionStoreError::InvalidEventHistory);
        }
        sessions.push(session);
    }
    transaction.commit()?;
    Ok(sessions)
}

pub(super) fn session_events(
    database: &Database,
    session_id: &str,
) -> Result<Vec<StoredSessionEvent>, SessionStoreError> {
    validate_session_id(session_id)?;
    let exists: bool = database.connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM sessions WHERE session_id = ?1)",
        [session_id],
        |row| row.get(0),
    )?;
    if !exists {
        return Err(SessionStoreError::SessionNotFound);
    }
    read_events(&database.connection, session_id)
}

pub(super) fn session_events_after(
    database: &mut Database,
    session_id: &str,
    after_sequence: i64,
    limit: u16,
) -> Result<(Vec<StoredSessionEventRecord>, i64, bool), SessionStoreError> {
    validate_session_id(session_id)?;
    if after_sequence < 0 || limit == 0 {
        return Err(SessionStoreError::InvalidEventCursor);
    }

    let transaction = database
        .connection
        .transaction_with_behavior(TransactionBehavior::Deferred)?;
    let current_sequence = transaction
        .query_row(
            "SELECT event_sequence FROM session_snapshots WHERE session_id = ?1",
            [session_id],
            |row| row.get::<_, i64>(0),
        )
        .optional()?
        .ok_or(SessionStoreError::SessionNotFound)?;
    if after_sequence > current_sequence {
        return Err(SessionStoreError::InvalidEventCursor);
    }

    let (records, has_more) = {
        let fetch_limit = i64::from(limit) + 1;
        let mut statement = transaction.prepare(
            "SELECT sequence, occurred_at_ms, event_type, payload_json FROM session_events WHERE session_id = ?1 AND sequence > ?2 ORDER BY sequence LIMIT ?3",
        )?;
        let mut rows = statement.query(params![session_id, after_sequence, fetch_limit])?;
        let mut records = Vec::new();
        let mut expected_sequence = after_sequence
            .checked_add(1)
            .ok_or(SessionStoreError::InvalidEventCursor)?;
        while let Some(row) = rows.next()? {
            let sequence: i64 = row.get(0)?;
            let occurred_at_ms: i64 = row.get(1)?;
            let event_type: String = row.get(2)?;
            let payload: String = row.get(3)?;
            if sequence != expected_sequence || sequence > current_sequence {
                return Err(SessionStoreError::InvalidEventHistory);
            }
            let event: StoredSessionEvent = serde_json::from_str(&payload)?;
            if event.event_type() != event_type {
                return Err(SessionStoreError::InvalidEventHistory);
            }
            records.push(StoredSessionEventRecord {
                sequence,
                occurred_at_ms,
                event,
            });
            expected_sequence = expected_sequence
                .checked_add(1)
                .ok_or(SessionStoreError::InvalidEventHistory)?;
        }
        let has_more = records.len() > usize::from(limit);
        if !has_more
            && records
                .last()
                .map_or(after_sequence, |record| record.sequence)
                != current_sequence
        {
            return Err(SessionStoreError::InvalidEventHistory);
        }
        records.truncate(usize::from(limit));
        (records, has_more)
    };
    let next_sequence = records
        .last()
        .map_or(after_sequence, |record| record.sequence);
    transaction.commit()?;
    Ok((records, next_sequence, has_more))
}

pub(super) fn session_events_after_with_pause_context(
    database: &mut Database,
    session_id: &str,
    after_sequence: i64,
    limit: u16,
) -> Result<(Vec<PauseContextEventRecord>, i64, bool), SessionStoreError> {
    validate_session_id(session_id)?;
    if after_sequence < 0 || limit == 0 {
        return Err(SessionStoreError::InvalidEventCursor);
    }
    let transaction = database
        .connection
        .transaction_with_behavior(TransactionBehavior::Deferred)?;
    let current_sequence: i64 = transaction
        .query_row(
            "SELECT event_sequence FROM session_snapshots WHERE session_id = ?1",
            [session_id],
            |row| row.get(0),
        )
        .optional()?
        .ok_or(SessionStoreError::SessionNotFound)?;
    if after_sequence > current_sequence {
        return Err(SessionStoreError::InvalidEventCursor);
    }
    let (mut records, has_more) = {
        let mut statement = transaction.prepare("SELECT sequence, event_type, payload_json, occurred_at_ms FROM session_events WHERE session_id = ?1 ORDER BY sequence")?;
        let mut rows = statement.query([session_id])?;
        let mut session: Option<PersistedSession> = None;
        let mut seen_ids = HashSet::new();
        let mut expected = 1_i64;
        let mut records = Vec::new();
        let mut last_sequence = 0_i64;
        while let Some(row) = rows.next()? {
            let sequence: i64 = row.get(0)?;
            let event_type: String = row.get(1)?;
            let payload: String = row.get(2)?;
            let occurred_at_ms: i64 = row.get(3)?;
            if sequence != expected || sequence > current_sequence {
                return Err(SessionStoreError::InvalidEventHistory);
            }
            let event: StoredSessionEvent = serde_json::from_str(&payload)?;
            if event.event_type() != event_type {
                return Err(SessionStoreError::InvalidEventHistory);
            }
            let paused_message_id = if matches!(event, StoredSessionEvent::PausedForOutcome { .. })
            {
                Some(
                    session
                        .as_ref()
                        .and_then(|current| current.active_message.as_ref())
                        .ok_or(SessionStoreError::InvalidEventHistory)?
                        .id
                        .clone(),
                )
            } else {
                None
            };
            apply_event(
                &mut session,
                session_id,
                event.clone(),
                occurred_at_ms,
                sequence,
                &mut seen_ids,
            )?;
            last_sequence = sequence;
            if sequence > after_sequence {
                records.push(PauseContextEventRecord {
                    record: StoredSessionEventRecord {
                        sequence,
                        occurred_at_ms,
                        event,
                    },
                    paused_message_id,
                });
                if records.len() > usize::from(limit) {
                    break;
                }
            }
            expected = expected
                .checked_add(1)
                .ok_or(SessionStoreError::InvalidEventHistory)?;
        }
        let has_more = records.len() > usize::from(limit);
        if !has_more && last_sequence != current_sequence {
            return Err(SessionStoreError::InvalidEventHistory);
        }
        (records, has_more)
    };
    records.truncate(usize::from(limit));
    let next_sequence = records
        .last()
        .map_or(after_sequence, |item| item.record.sequence);
    transaction.commit()?;
    Ok((records, next_sequence, has_more))
}

pub(super) fn rebuild_snapshot(
    database: &mut Database,
    session_id: &str,
) -> Result<PersistedSession, SessionStoreError> {
    validate_session_id(session_id)?;
    let transaction = database
        .connection
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    let session = replay_events(&transaction, session_id)?;
    let updated = transaction.execute(
        "UPDATE sessions SET state = ?2, created_at_ms = ?3, updated_at_ms = ?4 WHERE session_id = ?1",
        params![
            session_id,
            session.status.as_db_value(),
            session.created_at_ms,
            session.updated_at_ms
        ],
    )?;
    if updated != 1 {
        return Err(SessionStoreError::SessionNotFound);
    }
    write_snapshot(&transaction, &session)?;
    transaction.commit()?;
    Ok(session)
}

pub(super) fn start_next_message(
    database: &mut Database,
    session_id: &str,
    now_ms: i64,
) -> Result<Option<PersistedSession>, SessionStoreError> {
    validate_session_id(session_id)?;
    validate_timestamp(now_ms)?;
    let transaction = database
        .connection
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut session = load_session_tx(&transaction, session_id)?;
    validate_transition_time(&session, now_ms)?;
    if session.recovery_needs_revalidation {
        return Err(SessionStoreError::RevalidationRequired);
    }
    if session.status != StoredSessionStatus::Paused || session.active_message.is_some() {
        return Err(SessionStoreError::InvalidTransition);
    }
    // Validate the complete state against the transition history in the same transaction.
    // This also works when future queue events are not limited to enqueue and start.
    let replayed = replay_events(&transaction, session_id)?;
    if replayed != session {
        return Err(SessionStoreError::InvalidEventHistory);
    }
    let Some(message) = session.queued_messages.first() else {
        return Ok(None);
    };
    let message_id = message.id.clone();
    apply_and_persist(
        &transaction,
        &mut session,
        StoredSessionEvent::MessageStarted { message_id },
        now_ms,
    )?;
    transaction.commit()?;
    Ok(Some(session))
}

pub(super) fn pause_session(
    database: &mut Database,
    session_id: &str,
    now_ms: i64,
) -> Result<PersistedSession, SessionStoreError> {
    validate_session_id(session_id)?;
    validate_timestamp(now_ms)?;
    let transaction = database
        .connection
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut session = load_session_tx(&transaction, session_id)?;
    validate_transition_time(&session, now_ms)?;
    if session.status != StoredSessionStatus::Active || session.active_message.is_none() {
        return Err(SessionStoreError::InvalidTransition);
    }
    if replay_events(&transaction, session_id)? != session {
        return Err(SessionStoreError::InvalidEventHistory);
    }
    apply_and_persist(
        &transaction,
        &mut session,
        StoredSessionEvent::Paused,
        now_ms,
    )?;
    transaction.commit()?;
    Ok(session)
}

pub(super) fn complete_active_message(
    database: &mut Database,
    session_id: &str,
    outcome: Outcome,
    now_ms: i64,
) -> Result<PersistedSession, SessionStoreError> {
    validate_session_id(session_id)?;
    validate_timestamp(now_ms)?;
    let transaction = database
        .connection
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut session = load_session_tx(&transaction, session_id)?;
    validate_transition_time(&session, now_ms)?;
    if session.status != StoredSessionStatus::Active {
        return Err(SessionStoreError::InvalidTransition);
    }
    if replay_events(&transaction, session_id)? != session {
        return Err(SessionStoreError::InvalidEventHistory);
    }
    if outcome != Outcome::Success {
        apply_and_persist(
            &transaction,
            &mut session,
            StoredSessionEvent::PausedForOutcome { outcome },
            now_ms,
        )?;
        transaction.commit()?;
        return Ok(session);
    }
    let message_id = session
        .active_message
        .as_ref()
        .ok_or(SessionStoreError::NoActiveMessage)?
        .id
        .clone();
    apply_and_persist(
        &transaction,
        &mut session,
        StoredSessionEvent::Completed {
            message_id,
            outcome,
        },
        now_ms,
    )?;
    transaction.commit()?;
    Ok(session)
}

pub(super) fn hibernate_session(
    database: &mut Database,
    session_id: &str,
    now_ms: i64,
) -> Result<PersistedSession, SessionStoreError> {
    validate_session_id(session_id)?;
    validate_timestamp(now_ms)?;
    let transaction = database
        .connection
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut session = load_session_tx(&transaction, session_id)?;
    validate_transition_time(&session, now_ms)?;
    if session.status != StoredSessionStatus::Paused
        || session.active_message.is_some()
        || session.recovery_needs_revalidation
        || session.active_work_uncertain
    {
        return Err(SessionStoreError::InvalidTransition);
    }
    if replay_events(&transaction, session_id)? != session {
        return Err(SessionStoreError::InvalidEventHistory);
    }
    apply_and_persist(
        &transaction,
        &mut session,
        StoredSessionEvent::Hibernated,
        now_ms,
    )?;
    transaction.commit()?;
    Ok(session)
}

pub(super) fn wake_hibernated_session(
    database: &mut Database,
    session_id: &str,
    now_ms: i64,
) -> Result<PersistedSession, SessionStoreError> {
    validate_session_id(session_id)?;
    validate_timestamp(now_ms)?;
    let transaction = database
        .connection
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut session = load_session_tx(&transaction, session_id)?;
    validate_transition_time(&session, now_ms)?;
    if session.status != StoredSessionStatus::Hibernated
        || session.active_message.is_some()
        || session.recovery_needs_revalidation
        || session.active_work_uncertain
    {
        return Err(SessionStoreError::InvalidTransition);
    }
    if replay_events(&transaction, session_id)? != session {
        return Err(SessionStoreError::InvalidEventHistory);
    }
    apply_and_persist(
        &transaction,
        &mut session,
        StoredSessionEvent::Woken,
        now_ms,
    )?;
    transaction.commit()?;
    Ok(session)
}

pub(super) fn recover_active_sessions(
    database: &mut Database,
    now_ms: i64,
) -> Result<Vec<PersistedSession>, SessionStoreError> {
    validate_timestamp(now_ms)?;
    let active_ids = {
        let mut statement = database.connection.prepare(
            "SELECT session_id FROM sessions WHERE state = 'active' ORDER BY session_id",
        )?;
        let rows = statement.query_map([], |row| row.get::<_, String>(0))?;
        rows.collect::<Result<Vec<_>, _>>()?
    };
    let mut recovered = Vec::with_capacity(active_ids.len());
    for session_id in active_ids {
        let transaction = database
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut session = load_session_tx(&transaction, &session_id)?;
        if session.status != StoredSessionStatus::Active {
            transaction.commit()?;
            continue;
        }
        validate_transition_time(&session, now_ms)?;
        if replay_events(&transaction, &session_id)? != session {
            return Err(SessionStoreError::InvalidEventHistory);
        }
        let active_message_id = session
            .active_message
            .as_ref()
            .map(|message| message.id.clone());
        apply_and_persist(
            &transaction,
            &mut session,
            StoredSessionEvent::RecoveredPaused { active_message_id },
            now_ms,
        )?;
        transaction.commit()?;
        recovered.push(session);
    }
    Ok(recovered)
}

fn load_session_connection(
    connection: &rusqlite::Connection,
    session_id: &str,
) -> Result<PersistedSession, SessionStoreError> {
    let session_row: Option<(String, i64, i64)> = connection
        .query_row(
            "SELECT state, created_at_ms, updated_at_ms FROM sessions WHERE session_id = ?1",
            [session_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    let Some((state, created_at_ms, updated_at_ms)) = session_row else {
        return Err(SessionStoreError::SessionNotFound);
    };
    let expected_status = match state.as_str() {
        "active" => StoredSessionStatus::Active,
        "paused" => StoredSessionStatus::Paused,
        "hibernated" => StoredSessionStatus::Hibernated,
        _ => return Err(SessionStoreError::InvalidEventHistory),
    };
    let latest_sequence: i64 = connection.query_row(
        "SELECT COALESCE(MAX(sequence), 0) FROM session_events WHERE session_id = ?1",
        [session_id],
        |row| row.get(0),
    )?;
    let snapshot: Option<String> = connection
        .query_row(
            "SELECT state_json FROM session_snapshots WHERE session_id = ?1 AND event_sequence = ?2",
            params![session_id, latest_sequence],
            |row| row.get(0),
        )
        .optional()?;
    if let Some(snapshot) = snapshot
        && let Ok(session) = serde_json::from_str::<PersistedSession>(&snapshot)
        && session.session_id == session_id
        && session.created_at_ms == created_at_ms
        && session.updated_at_ms == updated_at_ms
        && session.status == expected_status
        && session.event_sequence == latest_sequence
        && match session.pause_reason {
            None => true,
            Some(reason) => {
                reason != Outcome::Success
                    && session.status == StoredSessionStatus::Paused
                    && session.active_message.is_some()
            }
        }
        && snapshot_pause_matches_last_transition(connection, &session)?
    {
        return Ok(session);
    }

    let replayed = replay_events(connection, session_id)?;
    if replayed.created_at_ms != created_at_ms
        || replayed.updated_at_ms != updated_at_ms
        || replayed.status != expected_status
        || replayed.event_sequence != latest_sequence
    {
        return Err(SessionStoreError::InvalidEventHistory);
    }
    Ok(replayed)
}

// Enqueue and observation events do not supersede a pause. Check the latest lifecycle event
// rather than just the last event so a damaged snapshot cannot silently clear a paused attempt.
fn snapshot_pause_matches_last_transition(
    connection: &rusqlite::Connection,
    session: &PersistedSession,
) -> Result<bool, SessionStoreError> {
    let last: Option<(i64, String, String)> = connection.query_row(
        "SELECT sequence, event_type, payload_json FROM session_events WHERE session_id = ?1 AND event_type IN ('created', 'message_started', 'paused', 'paused_for_outcome', 'completed', 'recovered_paused', 'recovery_resumed', 'hibernated', 'woken') ORDER BY sequence DESC LIMIT 1",
        [&session.session_id],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    ).optional()?;
    let Some((pause_sequence, event_type, payload)) = last else {
        return Ok(false);
    };
    let Ok(event) = serde_json::from_str::<StoredSessionEvent>(&payload) else {
        return Ok(false);
    };
    if event.event_type() != event_type {
        return Ok(false);
    }
    match event {
        StoredSessionEvent::PausedForOutcome { outcome } => {
            if outcome == Outcome::Success
                || session.status != StoredSessionStatus::Paused
                || session.pause_reason != Some(outcome)
            {
                return Ok(false);
            }
            let started: Option<(i64, String)> = connection.query_row(
                "SELECT sequence, payload_json FROM session_events WHERE session_id = ?1 AND event_type = 'message_started' AND sequence < ?2 ORDER BY sequence DESC LIMIT 1",
                params![session.session_id, pause_sequence],
                |row| Ok((row.get(0)?, row.get(1)?)),
            ).optional()?;
            let Some((started_sequence, payload)) = started else {
                return Ok(false);
            };
            let Ok(StoredSessionEvent::MessageStarted { message_id }) =
                serde_json::from_str(&payload)
            else {
                return Ok(false);
            };
            let queued: Option<String> = connection.query_row(
                "SELECT payload_json FROM session_events WHERE session_id = ?1 AND event_type = 'message_queued' AND sequence < ?2 AND json_extract(payload_json, '$.message.id') = ?3 ORDER BY sequence DESC LIMIT 1",
                params![session.session_id, started_sequence, message_id],
                |row| row.get(0),
            ).optional()?;
            let Some(payload) = queued else {
                return Ok(false);
            };
            let Ok(StoredSessionEvent::MessageQueued { message }) = serde_json::from_str(&payload)
            else {
                return Ok(false);
            };
            Ok(session.active_message.as_ref() == Some(&message))
        }
        _ => Ok(session.pause_reason.is_none()),
    }
}

fn load_session_tx(
    transaction: &Transaction<'_>,
    session_id: &str,
) -> Result<PersistedSession, SessionStoreError> {
    load_session_connection(transaction, session_id)
}

fn replay_events(
    connection: &rusqlite::Connection,
    session_id: &str,
) -> Result<PersistedSession, SessionStoreError> {
    let mut statement = connection.prepare(
        "SELECT sequence, event_type, payload_json, occurred_at_ms FROM session_events WHERE session_id = ?1 ORDER BY sequence",
    )?;
    let mut rows = statement.query([session_id])?;
    let mut session: Option<PersistedSession> = None;
    let mut seen_message_ids = HashSet::new();
    let mut expected_sequence = 1_i64;
    while let Some(row) = rows.next()? {
        let sequence: i64 = row.get(0)?;
        let event_type: String = row.get(1)?;
        let payload: String = row.get(2)?;
        let occurred_at_ms: i64 = row.get(3)?;
        if sequence != expected_sequence {
            return Err(SessionStoreError::InvalidEventHistory);
        }
        let event: StoredSessionEvent = serde_json::from_str(&payload)?;
        if event.event_type() != event_type {
            return Err(SessionStoreError::InvalidEventHistory);
        }
        apply_event(
            &mut session,
            session_id,
            event,
            occurred_at_ms,
            sequence,
            &mut seen_message_ids,
        )?;
        expected_sequence += 1;
    }
    session.ok_or(SessionStoreError::SessionNotFound)
}

fn read_events(
    connection: &rusqlite::Connection,
    session_id: &str,
) -> Result<Vec<StoredSessionEvent>, SessionStoreError> {
    let mut statement = connection.prepare(
        "SELECT sequence, event_type, payload_json FROM session_events WHERE session_id = ?1 ORDER BY sequence",
    )?;
    let mut rows = statement.query([session_id])?;
    let mut events = Vec::new();
    let mut expected_sequence = 1_i64;
    while let Some(row) = rows.next()? {
        let sequence: i64 = row.get(0)?;
        let event_type: String = row.get(1)?;
        let payload: String = row.get(2)?;
        if sequence != expected_sequence {
            return Err(SessionStoreError::InvalidEventHistory);
        }
        let event: StoredSessionEvent = serde_json::from_str(&payload)?;
        if event.event_type() != event_type {
            return Err(SessionStoreError::InvalidEventHistory);
        }
        events.push(event);
        expected_sequence += 1;
    }
    Ok(events)
}

fn append_event(
    transaction: &Transaction<'_>,
    session: &mut PersistedSession,
    event: StoredSessionEvent,
    occurred_at_ms: i64,
) -> Result<(), SessionStoreError> {
    let next_sequence = session
        .event_sequence
        .checked_add(1)
        .ok_or(SessionStoreError::InvalidEventHistory)?;
    let payload_json = serde_json::to_string(&event)?;
    transaction.execute(
        "INSERT INTO session_events (session_id, sequence, event_type, payload_json, occurred_at_ms) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            session.session_id,
            next_sequence,
            event.event_type(),
            payload_json,
            occurred_at_ms
        ],
    )?;
    session.event_sequence = next_sequence;
    session.updated_at_ms = occurred_at_ms;
    Ok(())
}

fn apply_event(
    session: &mut Option<PersistedSession>,
    session_id: &str,
    event: StoredSessionEvent,
    occurred_at_ms: i64,
    sequence: i64,
    seen_ids: &mut HashSet<String>,
) -> Result<(), SessionStoreError> {
    // Historical IDs are never reused, even after removal or completion. This check also implies
    // that a newly queued ID cannot already be active or queued in a valid replay prefix.
    if let StoredSessionEvent::MessageQueued { message } = &event
        && !seen_ids.insert(message.id.clone())
    {
        return Err(SessionStoreError::InvalidEventHistory);
    }
    match (session.as_mut(), event) {
        (
            None,
            StoredSessionEvent::Created {
                session_id: created_id,
                workspace,
            },
        ) if created_id == session_id && sequence == 1 => {
            *session = Some(PersistedSession {
                session_id: created_id,
                status: StoredSessionStatus::Paused,
                queued_messages: Vec::new(),
                active_message: None,
                pause_reason: None,
                recovery_needs_revalidation: false,
                active_work_uncertain: false,
                workspace,
                workspace_files: Vec::new(),
                recovery_path_acknowledgments: Vec::new(),
                created_at_ms: occurred_at_ms,
                updated_at_ms: occurred_at_ms,
                event_sequence: sequence,
            });
        }
        (Some(current), event) => {
            apply_to_session(current, &event, occurred_at_ms, sequence, true)?
        }
        _ => return Err(SessionStoreError::InvalidEventHistory),
    }
    Ok(())
}

fn apply_and_persist(
    transaction: &Transaction<'_>,
    session: &mut PersistedSession,
    event: StoredSessionEvent,
    occurred_at_ms: i64,
) -> Result<(), SessionStoreError> {
    let next_sequence = session
        .event_sequence
        .checked_add(1)
        .ok_or(SessionStoreError::InvalidEventHistory)?;
    let mut updated_session = session.clone();
    apply_to_session(
        &mut updated_session,
        &event,
        occurred_at_ms,
        next_sequence,
        false,
    )?;
    let payload_json = serde_json::to_string(&event)?;
    transaction.execute(
        "INSERT INTO session_events (session_id, sequence, event_type, payload_json, occurred_at_ms) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            updated_session.session_id,
            next_sequence,
            event.event_type(),
            payload_json,
            occurred_at_ms
        ],
    )?;
    transaction.execute(
        "UPDATE sessions SET state = ?2, updated_at_ms = ?3 WHERE session_id = ?1",
        params![
            updated_session.session_id,
            updated_session.status.as_db_value(),
            occurred_at_ms
        ],
    )?;
    write_snapshot(transaction, &updated_session)?;
    *session = updated_session;
    Ok(())
}

fn apply_to_session(
    session: &mut PersistedSession,
    event: &StoredSessionEvent,
    occurred_at_ms: i64,
    sequence: i64,
    historical_ids_checked: bool,
) -> Result<(), SessionStoreError> {
    if occurred_at_ms < session.updated_at_ms || sequence != session.event_sequence + 1 {
        return Err(SessionStoreError::InvalidEventHistory);
    }
    match event {
        StoredSessionEvent::WorkspaceFileObserved { observation } => {
            if session.workspace.is_none() {
                return Err(SessionStoreError::WorkspaceNotConfigured);
            }
            observation
                .validate_path()
                .map_err(SessionStoreError::WorkspaceFileMetadata)?;
            let path = observation.relative_path();
            session
                .workspace_files
                .retain(|current| current.relative_path() != path);
            session.workspace_files.push(observation.clone());
            session
                .recovery_path_acknowledgments
                .retain(|acknowledgment| acknowledgment.relative_path() != path);
        }
        StoredSessionEvent::MessageQueued { message }
            if !message.id.trim().is_empty()
                && (historical_ids_checked
                    || (session
                        .active_message
                        .as_ref()
                        .is_none_or(|active| active.id != message.id)
                        && !session
                            .queued_messages
                            .iter()
                            .any(|queued| queued.id == message.id))) =>
        {
            session.queued_messages.push(message.clone());
        }
        StoredSessionEvent::MessageRemoved { message_id } => {
            let Some(index) = session
                .queued_messages
                .iter()
                .position(|message| message.id == *message_id)
            else {
                return Err(SessionStoreError::InvalidEventHistory);
            };
            session.queued_messages.remove(index);
        }
        StoredSessionEvent::MessageMoved {
            message_id,
            before_message_id,
        } => {
            move_queue_item(
                &mut session.queued_messages,
                message_id,
                before_message_id.as_deref(),
            )
            .map_err(|_| SessionStoreError::InvalidEventHistory)?;
        }
        StoredSessionEvent::MessageEdited { message } => {
            validate_edit_content(&message.text, &message.selection)
                .map_err(|_| SessionStoreError::InvalidEventHistory)?;
            let Some(existing) = session
                .queued_messages
                .iter_mut()
                .find(|current| current.id == message.id)
            else {
                return Err(SessionStoreError::InvalidEventHistory);
            };
            if existing.origin != message.origin
                || (existing.text == message.text && existing.selection == message.selection)
            {
                return Err(SessionStoreError::InvalidEventHistory);
            }
            *existing = message.clone();
        }
        StoredSessionEvent::Hibernated
            if session.status == StoredSessionStatus::Paused
                && session.active_message.is_none()
                && !session.recovery_needs_revalidation
                && !session.active_work_uncertain =>
        {
            session.status = StoredSessionStatus::Hibernated;
        }
        StoredSessionEvent::Woken
            if session.status == StoredSessionStatus::Hibernated
                && session.active_message.is_none()
                && !session.recovery_needs_revalidation
                && !session.active_work_uncertain =>
        {
            session.status = StoredSessionStatus::Paused;
        }
        StoredSessionEvent::MessageStarted { message_id }
            if session.status == StoredSessionStatus::Paused
                && session.active_message.is_none()
                && session
                    .queued_messages
                    .first()
                    .is_some_and(|message| &message.id == message_id) =>
        {
            session.active_message = Some(session.queued_messages.remove(0));
            session.status = StoredSessionStatus::Active;
            session.pause_reason = None;
            session.recovery_needs_revalidation = false;
            session.active_work_uncertain = false;
        }
        StoredSessionEvent::Paused
            if session.status == StoredSessionStatus::Active
                && session.active_message.is_some() =>
        {
            session.status = StoredSessionStatus::Paused;
            session.pause_reason = None;
        }
        StoredSessionEvent::PausedForOutcome { outcome }
            if session.status == StoredSessionStatus::Active
                && session.active_message.is_some()
                && *outcome != Outcome::Success =>
        {
            session.status = StoredSessionStatus::Paused;
            session.pause_reason = Some(*outcome);
        }
        StoredSessionEvent::Completed { message_id, .. }
            if session.status == StoredSessionStatus::Active
                && session
                    .active_message
                    .as_ref()
                    .is_some_and(|message| &message.id == message_id) =>
        {
            session.active_message = None;
            session.status = StoredSessionStatus::Paused;
            session.pause_reason = None;
            session.recovery_needs_revalidation = false;
            session.active_work_uncertain = false;
        }
        StoredSessionEvent::RecoveredPaused { active_message_id }
            if session.status == StoredSessionStatus::Active
                && session.active_message.as_ref().map(|message| &message.id)
                    == active_message_id.as_ref() =>
        {
            session.status = StoredSessionStatus::Paused;
            session.pause_reason = None;
            session.recovery_needs_revalidation = true;
            session.active_work_uncertain = session.active_message.is_some();
            session.recovery_path_acknowledgments.clear();
        }
        StoredSessionEvent::RecoveryPathAcknowledged { acknowledgment }
            if session.status == StoredSessionStatus::Paused
                && session.recovery_needs_revalidation
                && matches!(
                    acknowledgment.status,
                    WorkspaceFileValidationStatus::Changed
                        | WorkspaceFileValidationStatus::Missing
                        | WorkspaceFileValidationStatus::TooLarge
                )
                && session.workspace_files.iter().any(|observation| {
                    observation.relative_path() == acknowledgment.relative_path()
                })
                && match (acknowledgment.status, &acknowledgment.current_state) {
                    (WorkspaceFileValidationStatus::Missing, None) => true,
                    (
                        WorkspaceFileValidationStatus::Changed
                        | WorkspaceFileValidationStatus::TooLarge,
                        Some(current_state),
                    ) => {
                        current_state.relative_path() == acknowledgment.relative_path()
                            && current_state.validate_path().is_ok()
                    }
                    _ => false,
                } =>
        {
            session
                .recovery_path_acknowledgments
                .retain(|current| current.relative_path() != acknowledgment.relative_path());
            session
                .recovery_path_acknowledgments
                .push(acknowledgment.clone());
        }
        StoredSessionEvent::RecoveryResumed {
            active_message_id,
            reviewed_event_sequence,
        } if session.status == StoredSessionStatus::Paused
            && session.recovery_needs_revalidation
            && session.active_message.as_ref().map(|message| &message.id)
                == active_message_id.as_ref()
            && sequence == reviewed_event_sequence.saturating_add(1)
            && active_message_id.is_some() =>
        {
            session.status = StoredSessionStatus::Active;
            session.pause_reason = None;
            session.recovery_needs_revalidation = false;
            session.active_work_uncertain = false;
            session.recovery_path_acknowledgments.clear();
        }
        _ => return Err(SessionStoreError::InvalidEventHistory),
    }
    session.updated_at_ms = occurred_at_ms;
    session.event_sequence = sequence;
    Ok(())
}

fn validate_transition_time(
    session: &PersistedSession,
    now_ms: i64,
) -> Result<(), SessionStoreError> {
    if now_ms < session.updated_at_ms {
        Err(SessionStoreError::InvalidTimestamp)
    } else {
        Ok(())
    }
}

fn write_snapshot(
    transaction: &Transaction<'_>,
    session: &PersistedSession,
) -> Result<(), SessionStoreError> {
    let state_json = serde_json::to_string(session)?;
    transaction.execute(
        "INSERT INTO session_snapshots (session_id, event_sequence, state_json, updated_at_ms) VALUES (?1, ?2, ?3, ?4) ON CONFLICT(session_id) DO UPDATE SET event_sequence = excluded.event_sequence, state_json = excluded.state_json, updated_at_ms = excluded.updated_at_ms",
        params![
            session.session_id,
            session.event_sequence,
            state_json,
            session.updated_at_ms
        ],
    )?;
    Ok(())
}

fn validate_session_id(session_id: &str) -> Result<(), SessionStoreError> {
    if session_id.trim().is_empty() {
        Err(SessionStoreError::InvalidSessionId)
    } else {
        Ok(())
    }
}

fn validate_timestamp(timestamp_ms: i64) -> Result<(), SessionStoreError> {
    if timestamp_ms < 0 {
        Err(SessionStoreError::InvalidTimestamp)
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{
        SessionStoreError, StoredSessionEvent, StoredSessionStatus, io_validation_status,
        verify_path_remains_missing,
    };
    use crate::{
        Database, SessionRegistry, WorkspaceFileMetadataError, WorkspaceFileValidationStatus,
        WorkspaceMetadata, WorkspaceMetadataError,
    };
    use carapana_protocol::{Autonomy, Outcome, QueuedMessage, Selection, WorkMode};
    use rusqlite::params;
    use std::{
        fs,
        fs::OpenOptions,
        path::PathBuf,
        sync::{
            Arc, Barrier,
            atomic::{AtomicU64, Ordering},
        },
        thread,
        time::SystemTime,
    };

    struct TestDatabase(PathBuf);

    struct TestWorkspace(PathBuf);

    #[test]
    fn session_sqlite_error_diagnostics_hide_untrusted_details() {
        use std::error::Error;
        let marker = "synthetic-private-sqlite-parameter";
        let error = SessionStoreError::Sqlite(rusqlite::Error::InvalidParameterName(marker.into()));
        assert!(!format!("{error:?}").contains(marker));
        assert!(!error.to_string().contains(marker));
        assert!(error.source().is_none());
        assert!(matches!(error, SessionStoreError::Sqlite(_)));
    }

    #[test]
    fn persisted_session_debug_does_not_expose_arbitrary_identifiers() {
        let path = TestDatabase::new();
        let mut registry = SessionRegistry::open(&path.0).unwrap();
        let marker = "synthetic-private-id";
        registry.create(marker, 10).unwrap();
        registry.enqueue(marker, message(marker), 11).unwrap();
        let snapshot = registry.get(marker).unwrap();
        assert!(!format!("{snapshot:?}").contains(marker));
        let (events, _, _) = registry.session_events_after(marker, 0, 20).unwrap();
        assert!(!format!("{events:?}").contains(marker));
        let pause = super::PauseContextEventRecord {
            record: events[0].clone(),
            paused_message_id: Some(marker.into()),
        };
        assert!(!format!("{pause:?}").contains(marker));
        assert_eq!(snapshot.session_id, marker);
        assert_eq!(
            serde_json::from_str::<super::PersistedSession>(
                &serde_json::to_string(&snapshot).unwrap()
            )
            .unwrap(),
            snapshot
        );
    }

    #[test]
    fn recovery_acknowledgment_debug_hides_path_bytes() {
        let marker = b"synthetic-private-name";
        let acknowledgment = super::RecoveryPathAcknowledgment {
            relative_path_bytes: marker.to_vec(),
            status: WorkspaceFileValidationStatus::Missing,
            current_state: None,
        };
        let output = format!("{acknowledgment:?}");
        assert!(!output.contains(&format!("{marker:?}")));
        assert_eq!(
            acknowledgment.relative_path(),
            std::path::PathBuf::from("synthetic-private-name")
        );
    }

    impl TestDatabase {
        fn new() -> Self {
            let nonce = SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            Self::with_timestamp(nonce)
        }

        fn with_timestamp(nonce: u128) -> Self {
            Self(test_database_path(nonce))
        }
    }

    impl TestWorkspace {
        fn new() -> Self {
            static NEXT_WORKSPACE_ID: AtomicU64 = AtomicU64::new(0);
            let nonce = SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let id = NEXT_WORKSPACE_ID.fetch_add(1, Ordering::Relaxed);
            let path = fs::canonicalize(std::env::temp_dir())
                .unwrap()
                .join(format!(
                    "carapana-session-workspace-{}-{nonce}-{id}",
                    std::process::id()
                ));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }

    fn test_database_path(nonce: u128) -> PathBuf {
        static NEXT_TEST_DATABASE_ID: AtomicU64 = AtomicU64::new(0);
        loop {
            let id = NEXT_TEST_DATABASE_ID.fetch_add(1, Ordering::Relaxed);
            let path = fs::canonicalize(std::env::temp_dir())
                .unwrap()
                .join(format!(
                    "carapana-session-{}-{nonce}-{id}.sqlite3",
                    std::process::id()
                ));
            match OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(file) => {
                    drop(file);
                    return path;
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("could not allocate SQLite test fixture: {error}"),
            }
        }
    }

    impl Drop for TestDatabase {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.0);
            let _ = fs::remove_file(self.0.with_extension("sqlite3-wal"));
            let _ = fs::remove_file(self.0.with_extension("sqlite3-shm"));
        }
    }

    impl Drop for TestWorkspace {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn message(id: &str) -> QueuedMessage {
        QueuedMessage {
            id: id.into(),
            text: format!("message {id}"),
            origin: "test".into(),
            selection: Selection {
                profile: "careful".into(),
                work: WorkMode::Plan,
                autonomy: Autonomy::Ask,
                provider: "mock".into(),
                model: "mock-model".into(),
                variant: "default".into(),
            },
        }
    }

    #[test]
    fn should_map_workspace_review_io_errors_to_closed_statuses() {
        assert_eq!(
            super::workspace_file_validation_status(&WorkspaceFileMetadataError::SensitiveContent),
            WorkspaceFileValidationStatus::Unsafe
        );
        assert_eq!(
            io_validation_status(&std::io::Error::from(std::io::ErrorKind::NotFound)),
            WorkspaceFileValidationStatus::Missing
        );
        assert_eq!(
            io_validation_status(&std::io::Error::from(std::io::ErrorKind::PermissionDenied)),
            WorkspaceFileValidationStatus::Unreadable
        );
        assert_eq!(
            io_validation_status(&std::io::Error::from(std::io::ErrorKind::InvalidData)),
            WorkspaceFileValidationStatus::Unavailable
        );
    }

    #[test]
    fn should_allocate_distinct_database_files_when_clock_timestamps_collide() {
        let first = TestDatabase::with_timestamp(42);
        let second = TestDatabase::with_timestamp(42);
        assert_ne!(first.0, second.0);
    }

    #[test]
    fn should_not_reflect_invalid_event_payload_in_storage_error() {
        let path = TestDatabase::new();
        let mut database = Database::open(&path.0).unwrap();
        database.create_session("session-1", 10).unwrap();
        let marker = "synthetic-private-marker";
        let payload = format!(r#"{{"type":"{marker}"}}"#);
        database.connection.execute(
            "UPDATE session_events SET payload_json = ?1 WHERE session_id = ?2 AND sequence = 1",
            rusqlite::params![payload, "session-1"],
        ).unwrap();
        let error = database.session_events("session-1").unwrap_err();
        assert!(!format!("{error:?}").contains(marker));
        assert!(!error.to_string().contains(marker));
        assert!(std::error::Error::source(&error).is_none());
        let retained: String = database
            .connection
            .query_row(
                "SELECT payload_json FROM session_events WHERE session_id = ?1 AND sequence = 1",
                ["session-1"],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(retained, payload);
    }

    #[cfg(unix)]
    #[test]
    fn should_not_persist_workspace_paths_with_private_key_markers() {
        let fixture = TestWorkspace::new();
        let path = TestDatabase::new();
        let mut database = Database::open(&path.0).unwrap();
        for (index, kind) in ["", "ENCRYPTED ", "RSA ", "EC ", "OPENSSH "]
            .iter()
            .enumerate()
        {
            let root = fixture.0.join(format!("-----BEGIN {kind}PRIVATE KEY-----"));
            fs::create_dir(&root).unwrap();
            let metadata = WorkspaceMetadata::capture(&root).unwrap();
            let result =
                database.create_session_with_workspace(&format!("session-{index}"), metadata, 10);
            assert!(matches!(
                result,
                Err(SessionStoreError::SensitiveWorkspacePath)
            ));
        }
        let sessions: i64 = database
            .connection
            .query_row("SELECT COUNT(*) FROM sessions", [], |row| row.get(0))
            .unwrap();
        let events: i64 = database
            .connection
            .query_row("SELECT COUNT(*) FROM session_events", [], |row| row.get(0))
            .unwrap();
        assert_eq!((sessions, events), (0, 0));
        let benign = fixture.0.join("normal");
        fs::create_dir(&benign).unwrap();
        database
            .create_session_with_workspace(
                "benign",
                WorkspaceMetadata::capture(&benign).unwrap(),
                10,
            )
            .unwrap();
    }

    #[test]
    fn should_not_persist_session_ids_with_private_key_markers() {
        let path = TestDatabase::new();
        let mut database = Database::open(&path.0).unwrap();
        for kind in ["", "ENCRYPTED ", "RSA ", "EC ", "OPENSSH "] {
            let id = format!("-----BEGIN {kind}PRIVATE KEY-----synthetic");
            assert!(matches!(
                database.create_session(&id, 10),
                Err(SessionStoreError::SensitiveSessionId)
            ));
        }
        drop(database);
        let mut database = Database::open(&path.0).unwrap();
        let sessions: i64 = database
            .connection
            .query_row("SELECT COUNT(*) FROM sessions", [], |row| row.get(0))
            .unwrap();
        let events: i64 = database
            .connection
            .query_row("SELECT COUNT(*) FROM session_events", [], |row| row.get(0))
            .unwrap();
        assert_eq!((sessions, events), (0, 0));
        database.create_session("ordinary-session", 10).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn should_not_persist_observed_paths_with_private_key_markers() {
        let fixture = TestWorkspace::new();
        let path = TestDatabase::new();
        let mut database = Database::open(&path.0).unwrap();
        database
            .create_session_with_workspace(
                "session-1",
                WorkspaceMetadata::capture(&fixture.0).unwrap(),
                10,
            )
            .unwrap();
        for (index, kind) in ["", "ENCRYPTED ", "RSA ", "EC ", "OPENSSH "]
            .iter()
            .enumerate()
        {
            let name = format!("file-{index}-----BEGIN {kind}PRIVATE KEY-----");
            #[cfg(not(target_os = "macos"))]
            let name = {
                use std::os::unix::ffi::OsStringExt;
                let mut bytes = name.into_bytes();
                bytes.push(0xff);
                std::ffi::OsString::from_vec(bytes)
            };
            fs::write(fixture.0.join(&name), b"synthetic data").unwrap();
            assert!(matches!(
                database.observe_workspace_file("session-1", &name, 11),
                Err(SessionStoreError::SensitiveWorkspacePath)
            ));
            assert!(matches!(
                database.observe_workspace_file_with_hash("session-1", &name, 11),
                Err(SessionStoreError::SensitiveWorkspacePath)
            ));
        }
        drop(database);
        let mut database = Database::open(&path.0).unwrap();
        let session = database.load_session("session-1").unwrap();
        assert!(session.workspace_files.is_empty());
        assert_eq!(session.event_sequence, 1);
        assert_eq!(database.session_events("session-1").unwrap().len(), 1);
        fs::write(fixture.0.join("normal.txt"), b"synthetic data").unwrap();
        database
            .observe_workspace_file("session-1", "normal.txt", 11)
            .unwrap();
        assert_eq!(
            database
                .load_session("session-1")
                .unwrap()
                .workspace_files
                .len(),
            1
        );
    }

    #[cfg(unix)]
    #[test]
    fn should_not_persist_hash_of_private_key_marker_split_across_reads() {
        let fixture = TestWorkspace::new();
        let path = TestDatabase::new();
        let mut contents = vec![b'x'; 8192 - 10];
        contents.extend_from_slice(b"-----BEGIN PRIVATE KEY-----synthetic");
        fs::write(fixture.0.join("ordinary.txt"), &contents).unwrap();
        let workspace = WorkspaceMetadata::capture(&fixture.0).unwrap();
        assert!(workspace.observe_file("ordinary.txt").is_ok());
        assert!(matches!(
            workspace.observe_file_with_hash("ordinary.txt"),
            Err(WorkspaceFileMetadataError::SensitiveContent)
        ));
        let mut database = Database::open(&path.0).unwrap();
        database
            .create_session_with_workspace("session-1", workspace, 10)
            .unwrap();
        assert!(matches!(
            database.observe_workspace_file_with_hash("session-1", "ordinary.txt", 11),
            Err(SessionStoreError::WorkspaceFileMetadata(
                WorkspaceFileMetadataError::SensitiveContent
            ))
        ));
        drop(database);
        let mut database = Database::open(&path.0).unwrap();
        let session = database.load_session("session-1").unwrap();
        assert!(session.workspace_files.is_empty());
        assert_eq!(session.event_sequence, 1);
        assert_eq!(database.session_events("session-1").unwrap().len(), 1);
        fs::write(fixture.0.join("benign.txt"), b"ordinary").unwrap();
        database
            .observe_workspace_file_with_hash("session-1", "benign.txt", 11)
            .unwrap();
        assert_eq!(
            database
                .load_session("session-1")
                .unwrap()
                .workspace_files
                .len(),
            1
        );
    }

    #[test]
    fn should_persist_queue_selection_and_order_through_a_real_database_reopen() {
        let path = TestDatabase::new();
        {
            let mut database = Database::open(&path.0).unwrap();
            database.create_session("session-1", 10).unwrap();
            database
                .enqueue_message("session-1", message("m1"), 11)
                .unwrap();
            let session = database
                .enqueue_message("session-1", message("m2"), 12)
                .unwrap();
            assert_eq!(session.event_sequence, 3);
            assert_eq!(session.queued_messages.len(), 2);
            assert_eq!(session.status, StoredSessionStatus::Paused);
        }

        let database = Database::open(&path.0).unwrap();
        let session = database.load_session("session-1").unwrap();
        assert_eq!(session.queued_messages, vec![message("m1"), message("m2")]);
        assert_eq!(session.queued_messages[0].selection.profile, "careful");
        assert_eq!(session.event_sequence, 3);
        assert_eq!(
            database.session_events("session-1").unwrap(),
            vec![
                StoredSessionEvent::Created {
                    session_id: "session-1".into(),
                    workspace: None,
                },
                StoredSessionEvent::MessageQueued {
                    message: message("m1")
                },
                StoredSessionEvent::MessageQueued {
                    message: message("m2")
                }
            ]
        );
    }

    #[test]
    fn should_reject_private_key_markers_before_persisting_a_queue_event() {
        let path = TestDatabase::new();
        let mut database = Database::open(&path.0).unwrap();
        database.create_session("session-1", 10).unwrap();
        for kind in ["", "ENCRYPTED ", "RSA ", "EC ", "OPENSSH "] {
            let mut candidate = message("blocked");
            candidate.text = format!("synthetic fixture: -----BEGIN {kind}PRIVATE KEY-----");
            assert!(matches!(
                database.enqueue_message("session-1", candidate, 11),
                Err(SessionStoreError::SensitiveMessage)
            ));
        }
        drop(database);
        let database = Database::open(&path.0).unwrap();
        let session = database.load_session("session-1").unwrap();
        assert!(session.queued_messages.is_empty());
        assert_eq!(session.event_sequence, 1);
        assert_eq!(database.session_events("session-1").unwrap().len(), 1);
    }

    #[test]
    fn should_reject_private_key_marker_in_every_queued_message_field() {
        let path = TestDatabase::new();
        let mut database = Database::open(&path.0).unwrap();
        database.create_session("session-1", 10).unwrap();
        for field in 0..6 {
            let mut candidate = message("candidate");
            let marker = "-----BEGIN PRIVATE KEY-----".to_owned();
            match field {
                0 => candidate.id = marker,
                1 => candidate.origin = marker,
                2 => candidate.selection.profile = marker,
                3 => candidate.selection.provider = marker,
                4 => candidate.selection.model = marker,
                5 => candidate.selection.variant = marker,
                _ => unreachable!(),
            }
            assert!(matches!(
                database.enqueue_message("session-1", candidate, 11),
                Err(SessionStoreError::SensitiveMessage)
            ));
        }
        drop(database);
        let database = Database::open(&path.0).unwrap();
        assert!(
            database
                .load_session("session-1")
                .unwrap()
                .queued_messages
                .is_empty()
        );
        assert_eq!(database.session_events("session-1").unwrap().len(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn should_persist_workspace_identity_in_event_history_and_rebuilt_snapshot() {
        let path = TestDatabase::new();
        let workspace = TestWorkspace::new();
        let metadata = WorkspaceMetadata::capture(&workspace.0).unwrap();
        {
            let mut database = Database::open(&path.0).unwrap();
            let created = database
                .create_session_with_workspace("session-1", metadata.clone(), 10)
                .unwrap();
            assert_eq!(created.workspace, Some(metadata.clone()));
            assert!(matches!(
                database.session_events("session-1").unwrap().first(),
                Some(StoredSessionEvent::Created {
                    workspace: Some(saved),
                    ..
                }) if saved == &metadata
            ));
        }

        let mut database = Database::open(&path.0).unwrap();
        let loaded = database.load_session("session-1").unwrap();
        assert_eq!(loaded.workspace, Some(metadata.clone()));
        let rebuilt = database.rebuild_snapshot("session-1").unwrap();
        assert_eq!(rebuilt.workspace, Some(metadata));
    }

    #[cfg(unix)]
    #[test]
    fn should_persist_and_revalidate_explicit_workspace_file_observations_after_reopen() {
        let path = TestDatabase::new();
        let workspace = TestWorkspace::new();
        let file = workspace.0.join("src/main.rs");
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, b"stat-only observation").unwrap();
        let metadata = WorkspaceMetadata::capture(&workspace.0).unwrap();

        {
            let mut database = Database::open(&path.0).unwrap();
            database
                .create_session_with_workspace("session-1", metadata, 10)
                .unwrap();
            let session = database
                .observe_workspace_file("session-1", "src/main.rs", 11)
                .unwrap();
            assert_eq!(session.workspace_files.len(), 1);
            assert_eq!(
                session.workspace_files[0].relative_path(),
                PathBuf::from("src/main.rs")
            );
        }

        let mut database = Database::open(&path.0).unwrap();
        database.validate_workspace_files("session-1").unwrap();
        let loaded = database.load_session("session-1").unwrap();
        assert_eq!(loaded.workspace_files.len(), 1);
        assert!(matches!(
            database.session_events("session-1").unwrap().last(),
            Some(StoredSessionEvent::WorkspaceFileObserved { .. })
        ));
        let rebuilt = database.rebuild_snapshot("session-1").unwrap();
        assert_eq!(rebuilt.workspace_files, loaded.workspace_files);

        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(matches!(
            database.validate_workspace_files("session-1"),
            Err(SessionStoreError::WorkspaceFileMetadata(
                WorkspaceFileMetadataError::Changed(_)
            ))
        ));
    }

    #[cfg(unix)]
    #[test]
    fn should_not_record_file_observations_for_sessions_without_a_workspace() {
        let path = TestDatabase::new();
        let mut database = Database::open(&path.0).unwrap();
        database.create_session("session-1", 10).unwrap();

        assert!(matches!(
            database.observe_workspace_file("session-1", "src/main.rs", 11),
            Err(SessionStoreError::WorkspaceNotConfigured)
        ));
        assert!(matches!(
            database.validate_workspace_files("session-1"),
            Err(SessionStoreError::WorkspaceNotConfigured)
        ));
        assert_eq!(
            database.load_session("session-1").unwrap().event_sequence,
            1
        );
    }

    #[cfg(unix)]
    #[test]
    fn should_persist_only_the_hash_for_an_explicitly_hashed_workspace_file() {
        let path = TestDatabase::new();
        let workspace = TestWorkspace::new();
        fs::write(workspace.0.join("source.txt"), b"local bytes stay local").unwrap();
        let metadata = WorkspaceMetadata::capture(&workspace.0).unwrap();
        {
            let mut database = Database::open(&path.0).unwrap();
            database
                .create_session_with_workspace("session-1", metadata, 10)
                .unwrap();
            let session = database
                .observe_workspace_file_with_hash("session-1", "source.txt", 11)
                .unwrap();
            assert_eq!(
                session.workspace_files[0].content_sha256(),
                Some("bc7149276653552cf844e69f831e43200135b29dd7f9401c6d0910b65665b08c")
            );
        }

        let database = Database::open(&path.0).unwrap();
        database.validate_workspace_files("session-1").unwrap();
        let session = database.load_session("session-1").unwrap();
        assert_eq!(session.workspace_files.len(), 1);
        assert_eq!(
            session.workspace_files[0].content_sha256(),
            Some("bc7149276653552cf844e69f831e43200135b29dd7f9401c6d0910b65665b08c")
        );
        let serialized = serde_json::to_string(&session.workspace_files[0]).unwrap();
        assert!(!serialized.contains("local bytes stay local"));
    }

    #[cfg(unix)]
    #[test]
    fn should_reject_sensitive_hash_requests_before_persisting_observations() {
        let path = TestDatabase::new();
        let workspace = TestWorkspace::new();
        let sensitive_paths = [
            ".env",
            ".env.local",
            ".ENV.production",
            ".ssh/id_rsa",
            ".aws/credentials",
            ".SSH/known_hosts",
            ".AWS/config",
            "contains-secret.txt",
            "my-credential.json",
            "contains-SECRET.txt",
            "my-CREDENTIAL.json",
            "certificate.pem",
            "private.key",
            "certificate.PEM",
            "private.KEY",
        ];
        for sensitive_path in sensitive_paths.iter().copied() {
            let file = workspace.0.join(sensitive_path);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(&file, b"synthetic fixture data only").unwrap();
        }
        fs::write(workspace.0.join("safe.txt"), b"safe fixture data").unwrap();
        let metadata = WorkspaceMetadata::capture(&workspace.0).unwrap();
        let mut database = Database::open(&path.0).unwrap();
        database
            .create_session_with_workspace("session-1", metadata, 10)
            .unwrap();

        for sensitive_path in sensitive_paths {
            assert!(matches!(
                database.observe_workspace_file_with_hash(
                    "session-1",
                    sensitive_path,
                    11,
                ),
                Err(SessionStoreError::WorkspaceFileMetadata(
                    WorkspaceFileMetadataError::SensitivePath(path)
                )) if path.as_path() == std::path::Path::new(sensitive_path)
            ));
            let session = database.load_session("session-1").unwrap();
            assert_eq!(session.event_sequence, 1);
            assert!(session.workspace_files.is_empty());
            assert_eq!(database.session_events("session-1").unwrap().len(), 1);
        }

        let accepted = database
            .observe_workspace_file_with_hash("session-1", "safe.txt", 20)
            .unwrap();
        assert_eq!(accepted.event_sequence, 2);
        assert_eq!(accepted.workspace_files.len(), 1);
        assert_eq!(
            accepted.workspace_files[0].relative_path(),
            PathBuf::from("safe.txt")
        );
        let expected_hash = accepted.workspace_files[0]
            .content_sha256()
            .unwrap()
            .to_owned();
        assert!(matches!(
            database.session_events("session-1").unwrap().last(),
            Some(StoredSessionEvent::WorkspaceFileObserved { observation })
                if observation.relative_path().as_path() == std::path::Path::new("safe.txt")
        ));
        drop(database);

        let reopened = Database::open(&path.0).unwrap();
        let loaded = reopened.load_session("session-1").unwrap();
        assert_eq!(loaded.event_sequence, 2);
        assert_eq!(loaded.workspace_files.len(), 1);
        assert_eq!(
            loaded.workspace_files[0].relative_path(),
            PathBuf::from("safe.txt")
        );
        assert_eq!(
            loaded.workspace_files[0].content_sha256(),
            Some(expected_hash.as_str())
        );
        let events = reopened.session_events("session-1").unwrap();
        assert_eq!(events.len(), 2);
        assert!(matches!(
            events.last(),
            Some(StoredSessionEvent::WorkspaceFileObserved { observation })
                if observation.relative_path().as_path() == std::path::Path::new("safe.txt")
        ));
        reopened.validate_workspace_files("session-1").unwrap();
        assert_eq!(
            reopened.load_session("session-1").unwrap().event_sequence,
            2
        );
    }

    #[cfg(unix)]
    #[test]
    fn should_reject_hashes_when_workspace_root_contains_sensitive_components() {
        let database_path = TestDatabase::new();
        let fixture = TestWorkspace::new();
        let mut database = Database::open(&database_path.0).unwrap();

        for (index, sensitive_component) in [
            ".SSH",
            ".AWS",
            ".ENV.workspace",
            "workspace-SECRET",
            "workspace-CREDENTIAL",
        ]
        .into_iter()
        .enumerate()
        {
            let workspace_path = fixture.0.join(sensitive_component).join("project");
            fs::create_dir_all(&workspace_path).unwrap();
            fs::write(workspace_path.join("safe.txt"), b"synthetic safe fixture").unwrap();

            let session_id = format!("session-{index}");
            let metadata = WorkspaceMetadata::capture(&workspace_path).unwrap();
            database
                .create_session_with_workspace(&session_id, metadata, 10)
                .unwrap();

            let stat_only = database
                .observe_workspace_file(&session_id, "safe.txt", 11)
                .unwrap();
            assert_eq!(stat_only.event_sequence, 2);
            assert_eq!(stat_only.workspace_files.len(), 1);
            assert_eq!(stat_only.workspace_files[0].content_sha256(), None);

            assert!(matches!(
                database.observe_workspace_file_with_hash(&session_id, "safe.txt", 12),
                Err(SessionStoreError::WorkspaceFileMetadata(
                    WorkspaceFileMetadataError::SensitivePath(path)
                )) if path.as_path() == std::path::Path::new("safe.txt")
            ));
            let session = database.load_session(&session_id).unwrap();
            assert_eq!(session.event_sequence, 2);
            assert_eq!(session.workspace_files.len(), 1);
            assert_eq!(session.workspace_files[0].content_sha256(), None);
            let events = database.session_events(&session_id).unwrap();
            assert_eq!(events.len(), 2);
            assert!(matches!(
                events.first(),
                Some(StoredSessionEvent::Created { .. })
            ));
            assert!(matches!(
                events.last(),
                Some(StoredSessionEvent::WorkspaceFileObserved { observation })
                    if observation.content_sha256().is_none()
            ));

            drop(database);
            let mut reopened = Database::open(&database_path.0).unwrap();
            reopened.validate_workspace_files(&session_id).unwrap();
            assert!(matches!(
                reopened.observe_workspace_file_with_hash(&session_id, "safe.txt", 13),
                Err(SessionStoreError::WorkspaceFileMetadata(
                    WorkspaceFileMetadataError::SensitivePath(path)
                )) if path.as_path() == std::path::Path::new("safe.txt")
            ));
            let session = reopened.load_session(&session_id).unwrap();
            assert_eq!(session.event_sequence, 2);
            assert_eq!(session.workspace_files.len(), 1);
            assert_eq!(session.workspace_files[0].content_sha256(), None);
            let events = reopened.session_events(&session_id).unwrap();
            assert_eq!(events.len(), 2);
            assert!(matches!(
                events.last(),
                Some(StoredSessionEvent::WorkspaceFileObserved { observation })
                    if observation.content_sha256().is_none()
            ));
            database = reopened;
        }
    }

    #[cfg(unix)]
    #[test]
    fn should_keep_sensitive_file_observations_stat_only_and_reject_hashing() {
        let database_path = TestDatabase::new();
        let workspace = TestWorkspace::new();
        fs::write(
            workspace.0.join(".env.local"),
            b"synthetic sensitive-path fixture contents",
        )
        .unwrap();
        let metadata = WorkspaceMetadata::capture(&workspace.0).unwrap();
        let mut database = Database::open(&database_path.0).unwrap();
        database
            .create_session_with_workspace("session-1", metadata, 10)
            .unwrap();

        let observed = database
            .observe_workspace_file("session-1", ".env.local", 11)
            .unwrap();
        assert_eq!(observed.event_sequence, 2);
        assert_eq!(observed.workspace_files.len(), 1);
        assert_eq!(observed.workspace_files[0].content_sha256(), None);
        let serialized = serde_json::to_string(&observed.workspace_files[0]).unwrap();
        assert!(!serialized.contains("synthetic sensitive-path fixture contents"));

        assert!(matches!(
            database.observe_workspace_file_with_hash("session-1", ".env.local", 12),
            Err(SessionStoreError::WorkspaceFileMetadata(
                WorkspaceFileMetadataError::SensitivePath(path)
            )) if path.as_path() == std::path::Path::new(".env.local")
        ));
        let session = database.load_session("session-1").unwrap();
        assert_eq!(session.event_sequence, 2);
        assert_eq!(session.workspace_files.len(), 1);
        assert_eq!(session.workspace_files[0].content_sha256(), None);
        let events = database.session_events("session-1").unwrap();
        assert_eq!(events.len(), 2);
        assert!(matches!(
            events.last(),
            Some(StoredSessionEvent::WorkspaceFileObserved { observation })
                if observation.content_sha256().is_none()
        ));
        drop(database);

        let reopened = Database::open(&database_path.0).unwrap();
        reopened.validate_workspace_files("session-1").unwrap();
        let loaded = reopened.load_session("session-1").unwrap();
        assert_eq!(loaded.event_sequence, 2);
        assert_eq!(loaded.workspace_files.len(), 1);
        assert_eq!(loaded.workspace_files[0].content_sha256(), None);
    }

    #[cfg(unix)]
    #[test]
    fn should_reject_workspace_escape_paths_before_persisting_hash_observations() {
        use std::os::unix::fs::symlink;

        let path = TestDatabase::new();
        let fixture = TestWorkspace::new();
        let workspace_path = fixture.0.join("workspace");
        fs::create_dir(&workspace_path).unwrap();
        let outside_file = fixture.0.join("outside.txt");
        fs::write(&outside_file, b"synthetic outside fixture").unwrap();
        fs::write(workspace_path.join("safe.txt"), b"synthetic safe fixture").unwrap();
        symlink(&outside_file, workspace_path.join("linked.txt")).unwrap();

        let metadata = WorkspaceMetadata::capture(&workspace_path).unwrap();
        let mut database = Database::open(&path.0).unwrap();
        database
            .create_session_with_workspace("session-1", metadata, 10)
            .unwrap();

        for relative_path in ["../outside.txt", "linked.txt"] {
            assert!(matches!(
                database.observe_workspace_file_with_hash("session-1", relative_path, 11),
                Err(SessionStoreError::WorkspaceFileMetadata(
                    WorkspaceFileMetadataError::InvalidRelativePath(_)
                        | WorkspaceFileMetadataError::UnsafePath(_)
                ))
            ));
            let session = database.load_session("session-1").unwrap();
            assert_eq!(session.event_sequence, 1);
            assert!(session.workspace_files.is_empty());
            assert_eq!(database.session_events("session-1").unwrap().len(), 1);
        }
        assert!(matches!(
            database.observe_workspace_file_with_hash("session-1", &outside_file, 11),
            Err(SessionStoreError::WorkspaceFileMetadata(
                WorkspaceFileMetadataError::InvalidRelativePath(_)
            ))
        ));
        assert_eq!(
            database.load_session("session-1").unwrap().event_sequence,
            1
        );
        assert!(
            database
                .load_session("session-1")
                .unwrap()
                .workspace_files
                .is_empty()
        );
        assert_eq!(database.session_events("session-1").unwrap().len(), 1);

        let accepted = database
            .observe_workspace_file_with_hash("session-1", "safe.txt", 12)
            .unwrap();
        assert_eq!(accepted.event_sequence, 2);
        assert_eq!(accepted.workspace_files.len(), 1);
        assert_eq!(
            accepted.workspace_files[0].relative_path(),
            PathBuf::from("safe.txt")
        );
        drop(database);

        let reopened = Database::open(&path.0).unwrap();
        let loaded = reopened.load_session("session-1").unwrap();
        assert_eq!(loaded.event_sequence, 2);
        assert_eq!(loaded.workspace_files.len(), 1);
        assert_eq!(
            loaded.workspace_files[0].relative_path(),
            PathBuf::from("safe.txt")
        );
        assert_eq!(reopened.session_events("session-1").unwrap().len(), 2);
    }

    #[cfg(unix)]
    #[test]
    fn should_report_each_explicit_workspace_file_without_changing_recovery_state() {
        let path = TestDatabase::new();
        let workspace = TestWorkspace::new();
        for file_name in ["hashed.txt", "changed.txt", "stat.txt", "missing.txt"] {
            fs::write(workspace.0.join(file_name), format!("original {file_name}")).unwrap();
        }
        let metadata = WorkspaceMetadata::capture(&workspace.0).unwrap();
        let mut database = Database::open(&path.0).unwrap();
        database
            .create_session_with_workspace("session-1", metadata, 10)
            .unwrap();
        database
            .observe_workspace_file_with_hash("session-1", "hashed.txt", 11)
            .unwrap();
        database
            .observe_workspace_file_with_hash("session-1", "changed.txt", 13)
            .unwrap();
        database
            .observe_workspace_file("session-1", "stat.txt", 14)
            .unwrap();
        database
            .observe_workspace_file("session-1", "missing.txt", 15)
            .unwrap();
        database
            .enqueue_message("session-1", message("active"), 16)
            .unwrap();
        database.start_next_message("session-1", 17).unwrap();
        fs::write(workspace.0.join("changed.txt"), b"changed contents").unwrap();
        fs::remove_file(workspace.0.join("missing.txt")).unwrap();
        drop(database);

        let mut database = Database::open(&path.0).unwrap();
        database.recover_active_sessions(20).unwrap();
        let before_review = database.load_session("session-1").unwrap();
        let report = database.review_workspace_files("session-1").unwrap();

        assert_eq!(report.files.len(), 4);
        assert_eq!(
            report.files[0].status,
            WorkspaceFileValidationStatus::Unchanged
        );
        assert_eq!(
            report.files[1].status,
            WorkspaceFileValidationStatus::Changed
        );
        assert_eq!(
            report.files[2].status,
            WorkspaceFileValidationStatus::Unchanged
        );
        assert_eq!(
            report.files[3].status,
            WorkspaceFileValidationStatus::Missing
        );
        let after_review = database.load_session("session-1").unwrap();
        assert_eq!(after_review.status, StoredSessionStatus::Paused);
        assert!(after_review.recovery_needs_revalidation);
        assert_eq!(after_review.event_sequence, before_review.event_sequence);
    }

    #[cfg(unix)]
    #[test]
    fn should_require_fresh_path_acknowledgments_before_explicit_recovery_resume() {
        let path = TestDatabase::new();
        let workspace = TestWorkspace::new();
        fs::write(workspace.0.join("changed.txt"), b"baseline contents").unwrap();
        fs::write(workspace.0.join("missing.txt"), b"will be removed").unwrap();
        fs::write(workspace.0.join("large.txt"), b"small hash baseline").unwrap();

        let mut registry = SessionRegistry::open(&path.0).unwrap();
        registry
            .create_with_workspace(
                "recovery-resume",
                WorkspaceMetadata::capture(&workspace.0).unwrap(),
                10,
            )
            .unwrap();
        registry
            .observe_workspace_file_with_hash("recovery-resume", "changed.txt", 11)
            .unwrap();
        registry
            .observe_workspace_file("recovery-resume", "missing.txt", 12)
            .unwrap();
        registry
            .observe_workspace_file_with_hash("recovery-resume", "large.txt", 13)
            .unwrap();
        registry
            .enqueue("recovery-resume", message("active"), 14)
            .unwrap();
        registry
            .enqueue("recovery-resume", message("queued"), 15)
            .unwrap();
        registry.start_next("recovery-resume", 16).unwrap();
        drop(registry);

        let mut registry = SessionRegistry::open(&path.0).unwrap();
        registry.recover_after_restart(20).unwrap();
        fs::write(
            workspace.0.join("changed.txt"),
            b"operator's first resolved state",
        )
        .unwrap();
        fs::remove_file(workspace.0.join("missing.txt")).unwrap();
        fs::write(
            workspace.0.join("large.txt"),
            vec![b'x'; crate::MAX_WORKSPACE_FILE_HASH_BYTES + 1],
        )
        .unwrap();

        let before_review = registry.get("recovery-resume").unwrap();
        assert_eq!(before_review.status, StoredSessionStatus::Paused);
        assert!(before_review.recovery_needs_revalidation);
        assert!(before_review.active_work_uncertain);
        assert!(matches!(
            registry.resume_recovered_session("recovery-resume", 21),
            Err(SessionStoreError::RecoveryAcknowledgmentRequired)
        ));
        assert_eq!(registry.get("recovery-resume").unwrap(), before_review);

        let acknowledged_changed = registry
            .acknowledge_recovery_path("recovery-resume", "changed.txt", 22)
            .unwrap();
        assert_eq!(
            acknowledged_changed.status,
            WorkspaceFileValidationStatus::Changed
        );
        assert_eq!(
            registry
                .get("recovery-resume")
                .unwrap()
                .recovery_path_acknowledgments
                .len(),
            1
        );
        let acknowledged_missing = registry
            .acknowledge_recovery_path("recovery-resume", "missing.txt", 23)
            .unwrap();
        assert_eq!(
            acknowledged_missing.status,
            WorkspaceFileValidationStatus::Missing
        );
        let acknowledged_large = registry
            .acknowledge_recovery_path("recovery-resume", "large.txt", 24)
            .unwrap();
        assert_eq!(
            acknowledged_large.status,
            WorkspaceFileValidationStatus::TooLarge
        );
        let acknowledged_state = registry.get("recovery-resume").unwrap();
        assert_eq!(acknowledged_state.recovery_path_acknowledgments.len(), 3);

        let reopened = SessionRegistry::open(&path.0).unwrap();
        assert_eq!(reopened.get("recovery-resume").unwrap(), acknowledged_state);
        fs::write(
            workspace.0.join("changed.txt"),
            b"changed again after acknowledgment",
        )
        .unwrap();
        assert!(matches!(
            registry.resume_recovered_session("recovery-resume", 25),
            Err(SessionStoreError::RecoveryAcknowledgmentStale)
        ));
        let still_paused = registry.get("recovery-resume").unwrap();
        assert_eq!(still_paused.status, StoredSessionStatus::Paused);
        assert!(still_paused.recovery_needs_revalidation);
        assert!(still_paused.active_work_uncertain);

        registry
            .acknowledge_recovery_path("recovery-resume", "changed.txt", 26)
            .unwrap();
        let resumed = registry
            .resume_recovered_session("recovery-resume", 27)
            .unwrap();
        assert_eq!(resumed.status, StoredSessionStatus::Active);
        assert!(!resumed.recovery_needs_revalidation);
        assert!(!resumed.active_work_uncertain);
        assert_eq!(resumed.active_message, Some(message("active")));
        assert_eq!(resumed.queued_messages, vec![message("queued")]);
        assert!(resumed.recovery_path_acknowledgments.is_empty());
        assert!(matches!(
            registry
                .database
                .session_events("recovery-resume")
                .unwrap()
                .last(),
            Some(StoredSessionEvent::RecoveryResumed {
                active_message_id: Some(message_id),
                ..
            }) if message_id == "active"
        ));

        let mut reopened = Database::open(&path.0).unwrap();
        let replayed = reopened.rebuild_snapshot("recovery-resume").unwrap();
        assert_eq!(replayed, resumed);
    }

    #[cfg(unix)]
    #[test]
    fn should_require_explicit_resume_even_when_all_workspace_paths_are_unchanged() {
        let path = TestDatabase::new();
        let workspace = TestWorkspace::new();
        fs::write(workspace.0.join("unchanged.txt"), b"same contents").unwrap();
        let mut registry = SessionRegistry::open(&path.0).unwrap();
        registry
            .create_with_workspace(
                "unchanged-recovery",
                WorkspaceMetadata::capture(&workspace.0).unwrap(),
                10,
            )
            .unwrap();
        registry
            .observe_workspace_file("unchanged-recovery", "unchanged.txt", 11)
            .unwrap();
        registry
            .enqueue("unchanged-recovery", message("active"), 12)
            .unwrap();
        registry.start_next("unchanged-recovery", 13).unwrap();
        registry.recover_after_restart(14).unwrap();

        let before_resume = registry.get("unchanged-recovery").unwrap();
        let report = registry
            .review_workspace_files("unchanged-recovery")
            .unwrap();
        assert_eq!(report.files.len(), 1);
        assert_eq!(
            report.files[0].status,
            WorkspaceFileValidationStatus::Unchanged
        );
        assert_eq!(registry.get("unchanged-recovery").unwrap(), before_resume);

        let resumed = registry
            .resume_recovered_session("unchanged-recovery", 15)
            .unwrap();
        assert_eq!(resumed.status, StoredSessionStatus::Active);
        assert!(!resumed.recovery_needs_revalidation);
        assert_eq!(resumed.active_message, Some(message("active")));
    }

    #[cfg(unix)]
    #[test]
    fn should_only_accept_missing_acknowledgment_when_path_is_still_not_found() {
        use std::os::unix::fs::symlink;

        let workspace = TestWorkspace::new();
        let workspace_metadata = WorkspaceMetadata::capture(&workspace.0).unwrap();
        let relative_path = std::path::Path::new("selected.txt");
        assert!(verify_path_remains_missing(&workspace_metadata, relative_path).is_ok());

        fs::write(workspace.0.join(relative_path), b"reappeared").unwrap();
        assert!(matches!(
            verify_path_remains_missing(&workspace_metadata, relative_path),
            Err(SessionStoreError::RecoveryAcknowledgmentStale)
        ));
        fs::remove_file(workspace.0.join(relative_path)).unwrap();

        let outside = workspace.0.with_file_name("missing-ack-outside.txt");
        fs::write(&outside, b"outside target").unwrap();
        symlink(&outside, workspace.0.join(relative_path)).unwrap();
        assert!(matches!(
            verify_path_remains_missing(&workspace_metadata, relative_path),
            Err(SessionStoreError::RecoveryAcknowledgmentStale)
        ));
        fs::remove_file(workspace.0.join(relative_path)).unwrap();
        fs::remove_file(outside).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn should_block_resume_until_unsafe_workspace_paths_are_resolved() {
        use std::os::unix::fs::symlink;

        let path = TestDatabase::new();
        let workspace = TestWorkspace::new();
        fs::write(workspace.0.join("source.txt"), b"selected file").unwrap();
        let outside = workspace.0.with_file_name("outside-target.txt");
        fs::write(&outside, b"never inspect outside target").unwrap();
        let mut registry = SessionRegistry::open(&path.0).unwrap();
        registry
            .create_with_workspace(
                "blocked-recovery",
                WorkspaceMetadata::capture(&workspace.0).unwrap(),
                10,
            )
            .unwrap();
        registry
            .observe_workspace_file("blocked-recovery", "source.txt", 11)
            .unwrap();
        registry
            .enqueue("blocked-recovery", message("active"), 12)
            .unwrap();
        registry.start_next("blocked-recovery", 13).unwrap();
        registry.recover_after_restart(14).unwrap();
        fs::remove_file(workspace.0.join("source.txt")).unwrap();
        symlink(&outside, workspace.0.join("source.txt")).unwrap();

        let report = registry.review_workspace_files("blocked-recovery").unwrap();
        assert_eq!(
            report.files[0].status,
            WorkspaceFileValidationStatus::Unsafe
        );
        assert!(matches!(
            registry.acknowledge_recovery_path("blocked-recovery", "source.txt", 15),
            Err(SessionStoreError::RecoveryPathNotAcknowledgable)
        ));
        assert!(matches!(
            registry.resume_recovered_session("blocked-recovery", 15),
            Err(SessionStoreError::RecoveryBlocked)
        ));
        let still_paused = registry.get("blocked-recovery").unwrap();
        assert_eq!(still_paused.status, StoredSessionStatus::Paused);
        assert!(still_paused.recovery_needs_revalidation);

        fs::remove_file(workspace.0.join("source.txt")).unwrap();
        fs::write(
            workspace.0.join("source.txt"),
            b"operator reviewed replacement",
        )
        .unwrap();
        assert_eq!(
            registry
                .review_workspace_files("blocked-recovery")
                .unwrap()
                .files[0]
                .status,
            WorkspaceFileValidationStatus::Changed
        );
        registry
            .acknowledge_recovery_path("blocked-recovery", "source.txt", 16)
            .unwrap();
        let resumed = registry
            .resume_recovered_session("blocked-recovery", 17)
            .unwrap();
        assert_eq!(resumed.status, StoredSessionStatus::Active);
        assert!(!resumed.recovery_needs_revalidation);
        fs::remove_file(outside).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn should_fail_closed_when_workspace_root_identity_changes_before_recovery_resume() {
        let path = TestDatabase::new();
        let workspace = TestWorkspace::new();
        fs::write(workspace.0.join("source.txt"), b"selected file").unwrap();
        let mut registry = SessionRegistry::open(&path.0).unwrap();
        registry
            .create_with_workspace(
                "root-change-recovery",
                WorkspaceMetadata::capture(&workspace.0).unwrap(),
                10,
            )
            .unwrap();
        registry
            .observe_workspace_file("root-change-recovery", "source.txt", 11)
            .unwrap();
        registry
            .enqueue("root-change-recovery", message("active"), 12)
            .unwrap();
        registry.start_next("root-change-recovery", 13).unwrap();
        registry.recover_after_restart(14).unwrap();
        let before_resume = registry.get("root-change-recovery").unwrap();

        let moved_workspace = workspace.0.with_extension("moved");
        fs::rename(&workspace.0, &moved_workspace).unwrap();
        fs::create_dir(&workspace.0).unwrap();
        fs::write(workspace.0.join("source.txt"), b"replacement root contents").unwrap();

        assert!(matches!(
            registry.resume_recovered_session("root-change-recovery", 15),
            Err(SessionStoreError::WorkspaceMetadata(
                WorkspaceMetadataError::IdentityChanged(_)
            ))
        ));
        assert_eq!(registry.get("root-change-recovery").unwrap(), before_resume);
        fs::remove_dir_all(moved_workspace).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn should_review_only_explicit_paths_after_sensitive_root_changes_without_advancing_recovery() {
        let database_path = TestDatabase::new();
        let fixture = TestWorkspace::new();
        let workspace_path = fixture.0.join(".SSH").join("project");
        fs::create_dir_all(&workspace_path).unwrap();
        fs::write(workspace_path.join("safe.txt"), b"synthetic original").unwrap();
        fs::write(workspace_path.join("removed.txt"), b"synthetic to remove").unwrap();
        fs::write(workspace_path.join("linked.txt"), b"synthetic link source").unwrap();
        fs::create_dir(workspace_path.join("nested")).unwrap();
        fs::write(
            workspace_path.join("nested/file.txt"),
            b"synthetic nested source",
        )
        .unwrap();
        let outside_file = fixture.0.join("outside-target.txt");
        fs::write(&outside_file, b"synthetic target must not be read").unwrap();
        std::os::unix::fs::symlink(&outside_file, workspace_path.join("unobserved-link.txt"))
            .unwrap();

        let metadata = WorkspaceMetadata::capture(&workspace_path).unwrap();
        let mut database = Database::open(&database_path.0).unwrap();
        database
            .create_session_with_workspace("session-1", metadata, 10)
            .unwrap();
        database
            .observe_workspace_file("session-1", "safe.txt", 11)
            .unwrap();
        database
            .observe_workspace_file("session-1", "removed.txt", 12)
            .unwrap();
        database
            .observe_workspace_file("session-1", "linked.txt", 13)
            .unwrap();
        database
            .observe_workspace_file("session-1", "nested/file.txt", 14)
            .unwrap();
        database
            .enqueue_message("session-1", message("active"), 15)
            .unwrap();
        database.start_next_message("session-1", 16).unwrap();
        drop(database);

        let mut database = Database::open(&database_path.0).unwrap();
        database.recover_active_sessions(17).unwrap();
        let before_review = database.load_session("session-1").unwrap();
        assert_eq!(before_review.status, StoredSessionStatus::Paused);
        assert!(before_review.recovery_needs_revalidation);
        fs::write(
            workspace_path.join("safe.txt"),
            b"synthetic changed contents with a different size",
        )
        .unwrap();
        fs::remove_file(workspace_path.join("removed.txt")).unwrap();
        fs::remove_file(workspace_path.join("linked.txt")).unwrap();
        std::os::unix::fs::symlink(&outside_file, workspace_path.join("linked.txt")).unwrap();
        fs::remove_file(workspace_path.join("nested/file.txt")).unwrap();
        fs::remove_dir(workspace_path.join("nested")).unwrap();
        fs::write(workspace_path.join("nested"), b"synthetic replacement file").unwrap();

        let report = database.review_workspace_files("session-1").unwrap();
        assert_eq!(report.files.len(), 4);
        assert_eq!(report.files[0].relative_path, PathBuf::from("safe.txt"));
        assert_eq!(
            report.files[0].status,
            WorkspaceFileValidationStatus::Changed
        );
        assert_eq!(report.files[1].relative_path, PathBuf::from("removed.txt"));
        assert_eq!(
            report.files[1].status,
            WorkspaceFileValidationStatus::Missing
        );
        assert_eq!(report.files[2].relative_path, PathBuf::from("linked.txt"));
        assert_eq!(
            report.files[2].status,
            WorkspaceFileValidationStatus::Unsafe
        );
        assert_eq!(
            report.files[3].relative_path,
            PathBuf::from("nested/file.txt")
        );
        assert_eq!(
            report.files[3].status,
            WorkspaceFileValidationStatus::Unsafe
        );

        let after_review = database.load_session("session-1").unwrap();
        assert_eq!(after_review.status, StoredSessionStatus::Paused);
        assert!(after_review.recovery_needs_revalidation);
        assert_eq!(after_review.event_sequence, before_review.event_sequence);
        assert_eq!(
            database.session_events("session-1").unwrap().len(),
            before_review.event_sequence as usize
        );
    }

    #[cfg(unix)]
    #[test]
    fn should_fail_closed_when_workspace_identity_changes_before_review() {
        let path = TestDatabase::new();
        let workspace = TestWorkspace::new();
        fs::write(workspace.0.join("source.txt"), b"original").unwrap();
        let metadata = WorkspaceMetadata::capture(&workspace.0).unwrap();
        let mut database = Database::open(&path.0).unwrap();
        database
            .create_session_with_workspace("session-1", metadata, 10)
            .unwrap();
        database
            .observe_workspace_file("session-1", "source.txt", 11)
            .unwrap();

        let moved_workspace = workspace.0.with_extension("moved");
        fs::rename(&workspace.0, &moved_workspace).unwrap();
        fs::create_dir(&workspace.0).unwrap();

        assert!(matches!(
            database.review_workspace_files("session-1"),
            Err(SessionStoreError::WorkspaceMetadata(
                WorkspaceMetadataError::IdentityChanged(_)
            ))
        ));
        assert_eq!(
            database.load_session("session-1").unwrap().event_sequence,
            2
        );
        fs::remove_dir_all(moved_workspace).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn should_refuse_to_create_a_session_from_stale_workspace_identity() {
        let path = TestDatabase::new();
        let workspace = TestWorkspace::new();
        let moved_workspace = workspace.0.with_extension("moved");
        let metadata = WorkspaceMetadata::capture(&workspace.0).unwrap();
        fs::rename(&workspace.0, &moved_workspace).unwrap();
        fs::create_dir(&workspace.0).unwrap();

        let mut database = Database::open(&path.0).unwrap();
        assert!(matches!(
            database.create_session_with_workspace("session-1", metadata, 10),
            Err(SessionStoreError::WorkspaceMetadata(
                WorkspaceMetadataError::IdentityChanged(_)
            ))
        ));
        assert!(database.list_sessions().unwrap().is_empty());
        fs::remove_dir_all(moved_workspace).unwrap();
    }

    #[test]
    fn should_rollback_duplicate_or_non_monotonic_queue_mutations() {
        let path = TestDatabase::new();
        let mut database = Database::open(&path.0).unwrap();
        database.create_session("session-1", 10).unwrap();
        database
            .enqueue_message("session-1", message("m1"), 11)
            .unwrap();

        assert!(matches!(
            database.enqueue_message("session-1", message("m1"), 12),
            Err(SessionStoreError::DuplicateMessageId)
        ));
        assert!(matches!(
            database.enqueue_message("session-1", message("m2"), 9),
            Err(SessionStoreError::InvalidTimestamp)
        ));
        let session = database.load_session("session-1").unwrap();
        assert_eq!(session.event_sequence, 2);
        assert_eq!(session.queued_messages, vec![message("m1")]);
        assert_eq!(database.session_events("session-1").unwrap().len(), 2);
    }

    #[test]
    fn should_rollback_event_and_projection_when_snapshot_write_fails() {
        let path = TestDatabase::new();
        {
            let mut database = Database::open(&path.0).unwrap();
            database.create_session("session-1", 10).unwrap();
            database
                .connection
                .execute_batch(
                    "CREATE TRIGGER reject_snapshot_update BEFORE UPDATE ON session_snapshots
                     BEGIN SELECT RAISE(ABORT, 'injected snapshot failure'); END;",
                )
                .unwrap();

            assert!(matches!(
                database.enqueue_message("session-1", message("m1"), 11),
                Err(SessionStoreError::Sqlite(_))
            ));
        }

        let database = Database::open(&path.0).unwrap();
        let session = database.load_session("session-1").unwrap();
        assert_eq!(session.event_sequence, 1);
        assert!(session.queued_messages.is_empty());
        assert_eq!(session.updated_at_ms, 10);
        assert_eq!(
            database.session_events("session-1").unwrap(),
            vec![StoredSessionEvent::Created {
                session_id: "session-1".into(),
                workspace: None,
            }]
        );
    }

    #[test]
    fn should_rebuild_a_missing_or_corrupt_snapshot_from_contiguous_events() {
        let path = TestDatabase::new();
        let mut database = Database::open(&path.0).unwrap();
        database.create_session("session-1", 10).unwrap();
        database
            .enqueue_message("session-1", message("m1"), 11)
            .unwrap();
        database
            .connection
            .execute(
                "UPDATE session_snapshots SET state_json = ?1 WHERE session_id = ?2",
                params!["{\"corrupt\":true}", "session-1"],
            )
            .unwrap();
        database
            .connection
            .execute(
                "UPDATE sessions SET updated_at_ms = 99 WHERE session_id = 'session-1'",
                [],
            )
            .unwrap();

        assert!(matches!(
            database.load_session("session-1"),
            Err(SessionStoreError::InvalidEventHistory)
        ));
        let rebuilt = database.rebuild_snapshot("session-1").unwrap();
        assert_eq!(rebuilt.queued_messages, vec![message("m1")]);
        assert_eq!(rebuilt.updated_at_ms, 11);
        let snapshot_json: String = database
            .connection
            .query_row(
                "SELECT state_json FROM session_snapshots WHERE session_id = 'session-1'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(serde_json::from_str::<super::super::PersistedSession>(&snapshot_json).is_ok());
    }

    #[test]
    fn enqueue_rejects_a_snapshot_with_changed_or_missing_queued_work() {
        for mutation in [
            "json_remove(state_json, '$.queued_messages[0]')",
            "json_set(state_json, '$.queued_messages[0].text', 'changed')",
            "json_set(state_json, '$.queued_messages[0].selection.model', 'changed')",
        ] {
            let path = TestDatabase::new();
            let mut database = Database::open(&path.0).unwrap();
            database.create_session("session-1", 10).unwrap();
            database
                .enqueue_message("session-1", message("m1"), 11)
                .unwrap();
            database
                .enqueue_message("session-1", message("m2"), 12)
                .unwrap();
            let events = database.session_events("session-1").unwrap();
            database.connection.execute(&format!("UPDATE session_snapshots SET state_json = {mutation} WHERE session_id = 'session-1'"), []).unwrap();
            let before: String = database
                .connection
                .query_row(
                    "SELECT state_json FROM session_snapshots WHERE session_id = 'session-1'",
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            assert!(matches!(
                database.enqueue_message("session-1", message("m3"), 13),
                Err(SessionStoreError::InvalidEventHistory)
            ));
            drop(database);
            let reopened = Database::open(&path.0).unwrap();
            assert_eq!(reopened.session_events("session-1").unwrap(), events);
            let after: String = reopened
                .connection
                .query_row(
                    "SELECT state_json FROM session_snapshots WHERE session_id = 'session-1'",
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(after, before);
        }
    }

    #[test]
    fn inconsistent_pause_reason_snapshot_falls_back_to_event_history() {
        for update in [
            "json_set(state_json, '$.pause_reason', 'success')",
            "json_set(state_json, '$.active_message', null)",
        ] {
            let path = TestDatabase::new();
            let mut database = Database::open(&path.0).unwrap();
            database.create_session("session-1", 10).unwrap();
            database
                .enqueue_message("session-1", message("m1"), 11)
                .unwrap();
            database
                .enqueue_message("session-1", message("m2"), 12)
                .unwrap();
            database.start_next_message("session-1", 13).unwrap();
            let expected = database
                .complete_active_message("session-1", Outcome::ValidationIncomplete, 14)
                .unwrap();
            database.connection.execute(
                &format!("UPDATE session_snapshots SET state_json = {update} WHERE session_id = 'session-1'"), [],
            ).unwrap();
            assert_eq!(database.load_session("session-1").unwrap(), expected);
            assert!(matches!(
                database.start_next_message("session-1", 15),
                Err(SessionStoreError::InvalidTransition)
            ));
        }
    }

    #[test]
    fn removed_pause_reason_and_active_work_are_recovered_even_after_later_enqueue() {
        for mutation in [
            "json_remove(state_json, '$.pause_reason')",
            "json_set(state_json, '$.pause_reason', 'failure')",
            "json_set(json_remove(state_json, '$.pause_reason'), '$.active_message', null)",
        ] {
            let path = TestDatabase::new();
            let mut database = Database::open(&path.0).unwrap();
            database.create_session("session-1", 10).unwrap();
            database
                .enqueue_message("session-1", message("m1"), 11)
                .unwrap();
            database
                .enqueue_message("session-1", message("m2"), 12)
                .unwrap();
            database.start_next_message("session-1", 13).unwrap();
            database
                .complete_active_message("session-1", Outcome::ValidationIncomplete, 14)
                .unwrap();
            let expected = database
                .enqueue_message("session-1", message("m3"), 15)
                .unwrap();
            database.connection.execute(
            &format!("UPDATE session_snapshots SET state_json = {mutation} WHERE session_id = 'session-1'"), [],
        ).unwrap();
            drop(database);
            let mut reopened = Database::open(&path.0).unwrap();
            assert_eq!(reopened.load_session("session-1").unwrap(), expected);
            assert!(matches!(
                reopened.start_next_message("session-1", 16),
                Err(SessionStoreError::InvalidTransition)
            ));
        }
    }

    #[test]
    fn legacy_blank_queue_content_remains_replayable() {
        let path = TestDatabase::new();
        let mut database = Database::open(&path.0).unwrap();
        database.create_session("session-1", 10).unwrap();
        database
            .enqueue_message("session-1", message("legacy"), 11)
            .unwrap();
        database.connection.execute("UPDATE session_events SET payload_json = json_set(payload_json, '$.message.text', '') WHERE session_id = 'session-1' AND event_type = 'message_queued'", []).unwrap();
        database.connection.execute("UPDATE session_snapshots SET state_json = json_set(state_json, '$.queued_messages[0].text', '') WHERE session_id = 'session-1'", []).unwrap();
        assert_eq!(
            database.load_session("session-1").unwrap().queued_messages[0].text,
            ""
        );
    }

    #[test]
    fn enqueue_rejects_invalid_content_without_changing_session_or_history() {
        let path = TestDatabase::new();
        let mut database = Database::open(&path.0).unwrap();
        let original = database.create_session("session-1", 10).unwrap();
        let mut invalid = Vec::new();
        let mut item = message("blank");
        item.text = " \n".into();
        invalid.push(item);
        let mut item = message("oversized");
        item.text = "x".repeat(carapana_protocol::MAX_QUEUED_MESSAGE_BYTES + 1);
        invalid.push(item);
        for field in 0..4 {
            for empty in [true, false] {
                let mut item = message("invalid-selection");
                let value = if empty {
                    " ".to_owned()
                } else {
                    "x".repeat(carapana_protocol::MAX_SELECTION_FIELD_BYTES + 1)
                };
                match field {
                    0 => item.selection.profile = value,
                    1 => item.selection.provider = value,
                    2 => item.selection.model = value,
                    _ => item.selection.variant = value,
                }
                invalid.push(item);
            }
        }
        for item in invalid {
            assert!(matches!(
                database.enqueue_message("session-1", item, 11),
                Err(SessionStoreError::InvalidMessageContent)
            ));
            assert_eq!(database.load_session("session-1").unwrap(), original);
            assert_eq!(database.session_events("session-1").unwrap().len(), 1);
        }
        let mut boundary = message("valid-boundary");
        boundary.text = "x".repeat(carapana_protocol::MAX_QUEUED_MESSAGE_BYTES);
        boundary.selection.model = "x".repeat(carapana_protocol::MAX_SELECTION_FIELD_BYTES);
        assert_eq!(
            database
                .enqueue_message("session-1", boundary.clone(), 11)
                .unwrap()
                .queued_messages,
            vec![boundary]
        );
    }

    #[test]
    fn queue_item_pages_preserve_order_and_reject_concurrent_changes() {
        let path = TestDatabase::new();
        let mut writer = SessionRegistry::open(&path.0).unwrap();
        writer.create("session-1", 10).unwrap();
        let mut expected = Vec::new();
        for index in 0..9 {
            let mut item = message(&format!("message-{index}"));
            item.text = "x".repeat(carapana_protocol::MAX_QUEUED_MESSAGE_BYTES);
            item.selection.model = format!("model-{index}");
            writer.enqueue("session-1", item.clone(), 11).unwrap();
            expected.push(item);
        }
        let reader = SessionRegistry::open(&path.0).unwrap();
        let (sequence, first, more) = reader.queue_item_at("session-1", 0, None).unwrap();
        assert_eq!(first, Some(expected[0].clone()));
        assert!(more);
        for (index, item) in expected.iter().enumerate().skip(1) {
            let (version, result, more) = reader
                .queue_item_at("session-1", index, Some(sequence))
                .unwrap();
            assert_eq!(version, sequence);
            assert_eq!(result.as_ref(), Some(item));
            assert_eq!(more, index + 1 < expected.len());
        }
        assert!(matches!(
            reader.queue_item_at("session-1", 1, None),
            Err(SessionStoreError::InvalidEventCursor)
        ));
        assert!(matches!(
            reader.queue_item_at("session-1", 10, Some(sequence)),
            Err(SessionStoreError::InvalidEventCursor)
        ));
        writer.enqueue("session-1", message("later"), 12).unwrap();
        assert!(matches!(
            reader.queue_item_at("session-1", 1, Some(sequence)),
            Err(SessionStoreError::QueueVersionConflict)
        ));
        assert_eq!(writer.get("session-1").unwrap().queued_messages.len(), 10);
    }

    #[test]
    fn empty_queue_page_is_terminal() {
        let path = TestDatabase::new();
        let mut registry = SessionRegistry::open(&path.0).unwrap();
        registry.create("session-1", 10).unwrap();
        let (sequence, item, more) = registry.queue_item_at("session-1", 0, None).unwrap();
        assert_eq!(sequence, 1);
        assert!(item.is_none());
        assert!(!more);
    }

    #[test]
    fn queue_identity_pages_share_one_version_and_preserve_full_items() {
        let path = TestDatabase::new();
        let mut writer = SessionRegistry::open(&path.0).unwrap();
        writer.create("session-1", 10).unwrap();
        let mut original = Vec::new();
        for index in 0..9 {
            let mut item = message(&format!("item-{index}"));
            item.text = "x".repeat(carapana_protocol::MAX_QUEUED_MESSAGE_BYTES);
            item.selection.model = format!("model-{index}");
            writer.enqueue("session-1", item.clone(), 11).unwrap();
            original.push(item);
        }
        let reader = SessionRegistry::open(&path.0).unwrap();
        let (sequence, first, more) = reader.queue_identities_at("session-1", 0, None, 4).unwrap();
        assert_eq!(first, vec!["item-0", "item-1", "item-2", "item-3"]);
        assert!(more);
        let (_, second, more) = reader
            .queue_identities_at("session-1", 4, Some(sequence), 4)
            .unwrap();
        assert_eq!(second, vec!["item-4", "item-5", "item-6", "item-7"]);
        assert!(more);
        let (_, third, more) = reader
            .queue_identities_at("session-1", 8, Some(sequence), 4)
            .unwrap();
        assert_eq!(third, vec!["item-8"]);
        assert!(!more);
        let (_, terminal, more) = reader
            .queue_identities_at("session-1", 9, Some(sequence), 4)
            .unwrap();
        assert!(terminal.is_empty());
        assert!(!more);
        for (index, expected, limit) in [
            (1, None, 4),
            (10, Some(sequence), 4),
            (0, None, 0),
            (0, None, 65),
        ] {
            assert!(matches!(
                reader.queue_identities_at("session-1", index, expected, limit),
                Err(SessionStoreError::InvalidEventCursor)
            ));
        }
        assert_eq!(writer.get("session-1").unwrap().queued_messages, original);
        writer.enqueue("session-1", message("later"), 12).unwrap();
        assert!(matches!(
            reader.queue_identities_at("session-1", 4, Some(sequence), 4),
            Err(SessionStoreError::QueueVersionConflict)
        ));
        assert_eq!(writer.get("session-1").unwrap().queued_messages.len(), 10);
    }

    #[test]
    fn replay_rejects_reused_message_ids_after_queue_transitions() {
        for transition in ["queued", "removed", "started", "completed"] {
            let path = TestDatabase::new();
            let mut database = Database::open(&path.0).unwrap();
            database.create_session("session-1", 10).unwrap();
            let initial = database
                .enqueue_message("session-1", message("m1"), 11)
                .unwrap();
            match transition {
                "removed" => {
                    database
                        .remove_queued_message("session-1", "m1", initial.event_sequence, 12)
                        .unwrap();
                }
                "started" | "completed" => {
                    database.start_next_message("session-1", 12).unwrap();
                    if transition == "completed" {
                        database
                            .complete_active_message("session-1", Outcome::Success, 13)
                            .unwrap();
                    }
                }
                _ => {}
            }
            let sequence: i64 = database
                .connection
                .query_row(
                    "SELECT event_sequence FROM session_snapshots WHERE session_id = 'session-1'",
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            let payload = serde_json::to_string(&StoredSessionEvent::MessageQueued {
                message: message("m1"),
            })
            .unwrap();
            database.connection.execute("INSERT INTO session_events (session_id, sequence, event_type, payload_json, occurred_at_ms) VALUES ('session-1', ?1, 'message_queued', ?2, 14)", params![sequence + 1, payload]).unwrap();
            database.connection.execute("UPDATE session_snapshots SET event_sequence = ?1 WHERE session_id = 'session-1'", [sequence + 1]).unwrap();
            assert!(
                matches!(
                    super::replay_events(&database.connection, "session-1"),
                    Err(SessionStoreError::InvalidEventHistory)
                ),
                "{transition}"
            );
            assert!(
                matches!(
                    database.session_events_after_with_pause_context("session-1", 0, 32),
                    Err(SessionStoreError::InvalidEventHistory)
                ),
                "{transition}"
            );
        }
    }

    #[test]
    #[ignore = "bounded release-mode diagnosis; not part of the normal quality gate"]
    fn measure_replay_phases_for_queued_messages() {
        use std::time::{Duration, Instant};
        for run in 0..3 {
            let path = TestDatabase::new();
            let mut database = Database::open(&path.0).unwrap();
            database.create_session("synthetic", 1).unwrap();
            for id in 0..500 {
                database
                    .enqueue_message("synthetic", message(&format!("m{id}")), 2)
                    .unwrap();
            }
            let expected = super::replay_events(&database.connection, "synthetic").unwrap();
            let queue = &expected.queued_messages;
            let mut linear = Vec::new();
            let mut indexed = Vec::new();
            for _ in 0..5 {
                let started = Instant::now();
                for (index, message) in queue.iter().enumerate() {
                    assert!(
                        !queue[..index]
                            .iter()
                            .any(|previous| previous.id == message.id)
                    );
                }
                linear.push(started.elapsed().as_micros());
                let started = Instant::now();
                let mut ids = std::collections::HashSet::new();
                for message in queue {
                    assert!(ids.insert(message.id.as_str()));
                }
                indexed.push(started.elapsed().as_micros());
            }
            println!("run={run} ids=500 linear_us={linear:?} index_us={indexed:?}");
            let mut samples = Vec::new();
            for _ in 0..5 {
                let mut statement = database.connection.prepare("SELECT sequence, event_type, payload_json, occurred_at_ms FROM session_events WHERE session_id = ?1 ORDER BY sequence").unwrap();
                let mut rows = statement.query(["synthetic"]).unwrap();
                let mut session = None;
                let mut seen = std::collections::HashSet::new();
                let mut fetch = Duration::ZERO;
                let mut decode = Duration::ZERO;
                let mut apply = Duration::ZERO;
                let mut expected_sequence = 1_i64;
                loop {
                    let started = Instant::now();
                    let Some(row) = rows.next().unwrap() else {
                        break;
                    };
                    let sequence: i64 = row.get(0).unwrap();
                    let event_type: String = row.get(1).unwrap();
                    let payload: String = row.get(2).unwrap();
                    let occurred_at_ms: i64 = row.get(3).unwrap();
                    fetch += started.elapsed();
                    let started = Instant::now();
                    let event: StoredSessionEvent = serde_json::from_str(&payload).unwrap();
                    assert_eq!(sequence, expected_sequence);
                    assert_eq!(event.event_type(), event_type);
                    decode += started.elapsed();
                    let started = Instant::now();
                    super::apply_event(
                        &mut session,
                        "synthetic",
                        event,
                        occurred_at_ms,
                        sequence,
                        &mut seen,
                    )
                    .unwrap();
                    apply += started.elapsed();
                    expected_sequence += 1;
                }
                assert_eq!(session.unwrap(), expected);
                samples.push((fetch.as_micros(), decode.as_micros(), apply.as_micros()));
            }
            println!("run={run} events=501 fetch_decode_apply_us={samples:?}");
        }
    }

    #[test]
    #[ignore = "bounded release-mode comparison; not part of the normal quality gate"]
    fn compare_listing_replay_with_snapshot_only_path() {
        use std::time::Instant;
        for run in 0..3 {
            let path = TestDatabase::new();
            let mut database = Database::open(&path.0).unwrap();
            for index in 0..10 {
                let id = format!("synthetic-{index}");
                database.create_session(&id, 1).unwrap();
                for message_index in 0..100 {
                    database
                        .enqueue_message(&id, message(&format!("m{message_index}")), 2)
                        .unwrap();
                }
            }
            let snapshot_only = |database: &mut Database| {
                let transaction = database
                    .connection
                    .transaction_with_behavior(rusqlite::TransactionBehavior::Deferred)
                    .unwrap();
                let ids = {
                    let mut statement = transaction.prepare("SELECT session_id FROM sessions WHERE (?1 = 0 OR state = 'active') ORDER BY updated_at_ms DESC, session_id ASC").unwrap();
                    let rows = statement
                        .query_map([false], |row| row.get::<_, String>(0))
                        .unwrap();
                    rows.collect::<Result<Vec<_>, _>>().unwrap()
                };
                let sessions = ids
                    .iter()
                    .map(|id| super::load_session_connection(&transaction, id).unwrap())
                    .collect::<Vec<_>>();
                transaction.commit().unwrap();
                sessions
            };
            assert_eq!(
                snapshot_only(&mut database),
                database.list_sessions().unwrap()
            );
            let mut baseline = Vec::new();
            let mut checked = Vec::new();
            for _ in 0..5 {
                let start = Instant::now();
                assert_eq!(snapshot_only(&mut database).len(), 10);
                baseline.push(start.elapsed().as_micros());
                let start = Instant::now();
                assert_eq!(database.list_sessions().unwrap().len(), 10);
                checked.push(start.elapsed().as_micros());
            }
            println!(
                "run={run} sessions=10 messages_per_session=100 snapshot_only_us={baseline:?} checked_us={checked:?}"
            );
        }
    }

    #[test]
    fn session_listing_rejects_divergent_snapshot_instead_of_partial_results() {
        let path = TestDatabase::new();
        let mut database = Database::open(&path.0).unwrap();
        database.create_session("healthy", 10).unwrap();
        database.create_session("affected", 11).unwrap();
        database
            .enqueue_message("affected", message("active"), 12)
            .unwrap();
        database.start_next_message("affected", 13).unwrap();
        assert_eq!(database.list_sessions().unwrap().len(), 2);
        database.connection.execute("UPDATE session_snapshots SET state_json = json_set(state_json, '$.active_message.text', 'synthetic altered') WHERE session_id = 'affected'", []).unwrap();
        assert!(matches!(
            database.list_sessions(),
            Err(SessionStoreError::InvalidEventHistory)
        ));
        assert!(matches!(
            database.active_sessions(),
            Err(SessionStoreError::InvalidEventHistory)
        ));
        let healthy: i64 = database
            .connection
            .query_row(
                "SELECT COUNT(*) FROM session_events WHERE session_id = 'healthy'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(healthy, 1);
    }

    #[test]
    fn session_inspection_rejects_divergent_snapshot() {
        for mutation in [
            "json_set(state_json, '$.active_message.text', 'synthetic altered')",
            "json_set(state_json, '$.queued_messages[0].text', 'synthetic altered')",
        ] {
            let path = TestDatabase::new();
            let mut database = Database::open(&path.0).unwrap();
            database.create_session("session-1", 10).unwrap();
            database
                .enqueue_message("session-1", message("active"), 11)
                .unwrap();
            database
                .enqueue_message("session-1", message("queued"), 12)
                .unwrap();
            database.start_next_message("session-1", 13).unwrap();
            database.connection.execute(&format!("UPDATE session_snapshots SET state_json = {mutation} WHERE session_id = 'session-1'"), []).unwrap();
            assert!(matches!(
                database.load_session("session-1"),
                Err(SessionStoreError::InvalidEventHistory)
            ));
        }
    }

    #[test]
    fn exhausted_sequence_rejects_event_writes_without_panic_or_mutation() {
        let path = TestDatabase::new();
        let mut database = Database::open(&path.0).unwrap();
        let mut session = database.create_session("session-1", 10).unwrap();
        session.event_sequence = i64::MAX;
        let before = session.clone();
        let transaction = database.connection.transaction().unwrap();
        assert!(matches!(
            super::append_event(&transaction, &mut session, StoredSessionEvent::Paused, 11),
            Err(SessionStoreError::InvalidEventHistory)
        ));
        assert_eq!(session, before);
        assert!(matches!(
            super::apply_and_persist(&transaction, &mut session, StoredSessionEvent::Paused, 11),
            Err(SessionStoreError::InvalidEventHistory)
        ));
        assert_eq!(session, before);
        let count: i64 = transaction
            .query_row(
                "SELECT COUNT(*) FROM session_events WHERE session_id = 'session-1'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(count, 1);
        transaction.rollback().unwrap();
    }

    #[test]
    #[cfg(unix)]
    fn workspace_review_and_validation_reject_divergent_session() {
        let path = TestDatabase::new();
        let workspace = TestWorkspace::new();
        fs::write(workspace.0.join("source.txt"), b"synthetic content").unwrap();
        let mut database = Database::open(&path.0).unwrap();
        database
            .create_session_with_workspace(
                "session-1",
                WorkspaceMetadata::capture(&workspace.0).unwrap(),
                10,
            )
            .unwrap();
        database
            .observe_workspace_file_with_hash("session-1", "source.txt", 11)
            .unwrap();
        database
            .enqueue_message("session-1", message("queued"), 12)
            .unwrap();
        assert!(database.review_workspace_files("session-1").is_ok());
        assert!(database.validate_workspace_files("session-1").is_ok());
        database.connection.execute("UPDATE session_snapshots SET state_json = json_set(state_json, '$.queued_messages[0].text', 'synthetic altered') WHERE session_id = 'session-1'", []).unwrap();
        assert!(matches!(
            database.review_workspace_files("session-1"),
            Err(SessionStoreError::InvalidEventHistory)
        ));
        assert!(matches!(
            database.validate_workspace_files("session-1"),
            Err(SessionStoreError::InvalidEventHistory)
        ));
        assert_eq!(
            fs::read(workspace.0.join("source.txt")).unwrap(),
            b"synthetic content"
        );
    }

    #[test]
    #[cfg(unix)]
    fn workspace_observation_rejects_divergent_snapshot_without_writing() {
        for with_hash in [false, true] {
            for missing_file in [false, true] {
                let path = TestDatabase::new();
                let workspace = TestWorkspace::new();
                let file_path = workspace.0.join("source.txt");
                if !missing_file {
                    fs::write(&file_path, b"synthetic content").unwrap();
                }
                let mut database = Database::open(&path.0).unwrap();
                database
                    .create_session_with_workspace(
                        "session-1",
                        WorkspaceMetadata::capture(&workspace.0).unwrap(),
                        10,
                    )
                    .unwrap();
                database
                    .enqueue_message("session-1", message("active"), 11)
                    .unwrap();
                database
                    .enqueue_message("session-1", message("queued"), 12)
                    .unwrap();
                database.start_next_message("session-1", 13).unwrap();
                database.connection.execute("UPDATE session_snapshots SET state_json = json_set(state_json, '$.queued_messages[0].text', 'synthetic altered') WHERE session_id = 'session-1'", []).unwrap();
                let before: (String, i64) = database.connection.query_row("SELECT state_json, event_sequence FROM session_snapshots WHERE session_id = 'session-1'", [], |row| Ok((row.get(0)?, row.get(1)?))).unwrap();
                let result = if with_hash {
                    database.observe_workspace_file_with_hash("session-1", "source.txt", 14)
                } else {
                    database.observe_workspace_file("session-1", "source.txt", 14)
                };
                assert!(
                    matches!(result, Err(SessionStoreError::InvalidEventHistory)),
                    "with_hash={with_hash} missing_file={missing_file}"
                );
                let after: (String, i64) = database.connection.query_row("SELECT state_json, event_sequence FROM session_snapshots WHERE session_id = 'session-1'", [], |row| Ok((row.get(0)?, row.get(1)?))).unwrap();
                assert_eq!(before, after);
                let events: i64 = database
                    .connection
                    .query_row(
                        "SELECT COUNT(*) FROM session_events WHERE session_id = 'session-1'",
                        [],
                        |row| row.get(0),
                    )
                    .unwrap();
                assert_eq!(events, before.1);
                if !missing_file {
                    assert_eq!(fs::read(&file_path).unwrap(), b"synthetic content");
                }
            }
        }
    }

    #[test]
    fn automatic_recovery_rejects_divergent_active_snapshot_without_writing() {
        for mutation in [
            "json_set(state_json, '$.active_message.text', 'synthetic altered')",
            "json_set(state_json, '$.queued_messages[0].text', 'synthetic altered')",
        ] {
            let path = TestDatabase::new();
            let mut database = Database::open(&path.0).unwrap();
            database.create_session("session-1", 10).unwrap();
            database
                .enqueue_message("session-1", message("active"), 11)
                .unwrap();
            database
                .enqueue_message("session-1", message("queued"), 12)
                .unwrap();
            database.start_next_message("session-1", 13).unwrap();
            database.connection.execute(&format!("UPDATE session_snapshots SET state_json = {mutation} WHERE session_id = 'session-1'"), []).unwrap();
            let before: (String, i64) = database.connection.query_row("SELECT state_json, event_sequence FROM session_snapshots WHERE session_id = 'session-1'", [], |row| Ok((row.get(0)?, row.get(1)?))).unwrap();
            assert!(matches!(
                database.recover_active_sessions(14),
                Err(SessionStoreError::InvalidEventHistory)
            ));
            let after: (String, i64) = database.connection.query_row("SELECT state_json, event_sequence FROM session_snapshots WHERE session_id = 'session-1'", [], |row| Ok((row.get(0)?, row.get(1)?))).unwrap();
            assert_eq!(before, after);
            let (count, state): (i64, String) = database.connection.query_row("SELECT (SELECT COUNT(*) FROM session_events WHERE session_id = 'session-1'), state FROM sessions WHERE session_id = 'session-1'", [], |row| Ok((row.get(0)?, row.get(1)?))).unwrap();
            assert_eq!(count, before.1);
            assert_eq!(state, "active");
        }
    }

    #[test]
    #[cfg(unix)]
    fn recovery_transitions_reject_divergent_queue_without_writing() {
        for acknowledge in [false, true] {
            let path = TestDatabase::new();
            let workspace = TestWorkspace::new();
            fs::write(workspace.0.join("source.txt"), b"original content").unwrap();
            let mut database = Database::open(&path.0).unwrap();
            database
                .create_session_with_workspace(
                    "session-1",
                    WorkspaceMetadata::capture(&workspace.0).unwrap(),
                    10,
                )
                .unwrap();
            database
                .observe_workspace_file_with_hash("session-1", "source.txt", 11)
                .unwrap();
            database
                .enqueue_message("session-1", message("active"), 12)
                .unwrap();
            database
                .enqueue_message("session-1", message("queued"), 13)
                .unwrap();
            database.start_next_message("session-1", 14).unwrap();
            database.recover_active_sessions(15).unwrap();
            if acknowledge {
                fs::write(workspace.0.join("source.txt"), b"changed content").unwrap();
            }
            database.connection.execute("UPDATE session_snapshots SET state_json = json_set(state_json, '$.queued_messages[0].text', 'synthetic altered') WHERE session_id = 'session-1'", []).unwrap();
            let before: (String, i64) = database.connection.query_row("SELECT state_json, event_sequence FROM session_snapshots WHERE session_id = 'session-1'", [], |row| Ok((row.get(0)?, row.get(1)?))).unwrap();
            let rejected = if acknowledge {
                matches!(
                    database.acknowledge_recovery_path("session-1", "source.txt", 16),
                    Err(SessionStoreError::InvalidEventHistory)
                )
            } else {
                matches!(
                    database.resume_recovered_session("session-1", 16),
                    Err(SessionStoreError::InvalidEventHistory)
                )
            };
            assert!(rejected, "acknowledge={acknowledge}");
            let after: (String, i64) = database.connection.query_row("SELECT state_json, event_sequence FROM session_snapshots WHERE session_id = 'session-1'", [], |row| Ok((row.get(0)?, row.get(1)?))).unwrap();
            assert_eq!(after, before);
            let events: i64 = database
                .connection
                .query_row(
                    "SELECT COUNT(*) FROM session_events WHERE session_id = 'session-1'",
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(events, before.1);
        }
    }

    #[test]
    fn lifecycle_transitions_reject_divergent_snapshot_without_writing() {
        for wake in [false, true] {
            for mutation in [
                "json_set(state_json, '$.queued_messages[0].text', 'synthetic altered')",
                "json_set(state_json, '$.queued_messages[0].selection.model', 'synthetic other')",
                "json_set(state_json, '$.queued_messages', json('[]'))",
            ] {
                let path = TestDatabase::new();
                let mut database = Database::open(&path.0).unwrap();
                database.create_session("session-1", 10).unwrap();
                database
                    .enqueue_message("session-1", message("queued"), 11)
                    .unwrap();
                if wake {
                    database.hibernate_session("session-1", 12).unwrap();
                }
                database.connection.execute(&format!("UPDATE session_snapshots SET state_json = {mutation} WHERE session_id = 'session-1'"), []).unwrap();
                let before: (String, i64) = database.connection.query_row("SELECT state_json, event_sequence FROM session_snapshots WHERE session_id = 'session-1'", [], |row| Ok((row.get(0)?, row.get(1)?))).unwrap();
                let result = if wake {
                    database.wake_hibernated_session("session-1", 13)
                } else {
                    database.hibernate_session("session-1", 13)
                };
                assert!(
                    matches!(result, Err(SessionStoreError::InvalidEventHistory)),
                    "wake={wake}"
                );
                let after: (String, i64) = database.connection.query_row("SELECT state_json, event_sequence FROM session_snapshots WHERE session_id = 'session-1'", [], |row| Ok((row.get(0)?, row.get(1)?))).unwrap();
                assert_eq!(after, before);
                let events: i64 = database
                    .connection
                    .query_row(
                        "SELECT COUNT(*) FROM session_events WHERE session_id = 'session-1'",
                        [],
                        |row| row.get(0),
                    )
                    .unwrap();
                assert_eq!(events, before.1);
            }
        }
    }

    #[test]
    fn active_transitions_reject_divergent_snapshot_without_writing() {
        for transition in ["pause", "success", "failure"] {
            for mutation in [
                "json_set(state_json, '$.active_message.text', 'synthetic altered')",
                "json_set(state_json, '$.queued_messages[0].text', 'synthetic altered')",
            ] {
                let path = TestDatabase::new();
                let mut database = Database::open(&path.0).unwrap();
                database.create_session("session-1", 10).unwrap();
                database
                    .enqueue_message("session-1", message("active"), 11)
                    .unwrap();
                database
                    .enqueue_message("session-1", message("queued"), 12)
                    .unwrap();
                database.start_next_message("session-1", 13).unwrap();
                database.connection.execute(&format!("UPDATE session_snapshots SET state_json = {mutation} WHERE session_id = 'session-1'"), []).unwrap();
                let before: (String, i64) = database.connection.query_row("SELECT state_json, event_sequence FROM session_snapshots WHERE session_id = 'session-1'", [], |row| Ok((row.get(0)?, row.get(1)?))).unwrap();
                let result = match transition {
                    "pause" => database.pause_session("session-1", 14),
                    "success" => {
                        database.complete_active_message("session-1", Outcome::Success, 14)
                    }
                    _ => database.complete_active_message(
                        "session-1",
                        Outcome::ValidationIncomplete,
                        14,
                    ),
                };
                assert!(
                    matches!(result, Err(SessionStoreError::InvalidEventHistory)),
                    "{transition}"
                );
                let after: (String, i64) = database.connection.query_row("SELECT state_json, event_sequence FROM session_snapshots WHERE session_id = 'session-1'", [], |row| Ok((row.get(0)?, row.get(1)?))).unwrap();
                assert_eq!(after, before);
                let events: i64 = database
                    .connection
                    .query_row(
                        "SELECT COUNT(*) FROM session_events WHERE session_id = 'session-1'",
                        [],
                        |row| row.get(0),
                    )
                    .unwrap();
                assert_eq!(events, before.1);
            }
        }
    }

    #[test]
    fn enqueue_rejects_snapshot_with_altered_active_work_without_writing() {
        for mutation in [
            "json_set(state_json, '$.active_message.text', 'synthetic altered')",
            "json_set(state_json, '$.active_message.selection.model', 'synthetic other')",
            "json_set(state_json, '$.active_message', null)",
        ] {
            let path = TestDatabase::new();
            let mut database = Database::open(&path.0).unwrap();
            database.create_session("session-1", 10).unwrap();
            database
                .enqueue_message("session-1", message("active"), 11)
                .unwrap();
            database.start_next_message("session-1", 12).unwrap();
            database.connection.execute(&format!("UPDATE session_snapshots SET state_json = {mutation} WHERE session_id = 'session-1'"), []).unwrap();
            let before: (String, i64) = database.connection.query_row("SELECT state_json, event_sequence FROM session_snapshots WHERE session_id = 'session-1'", [], |row| Ok((row.get(0)?, row.get(1)?))).unwrap();
            let result = database.enqueue_message("session-1", message("new"), 13);
            assert!(matches!(
                result,
                Err(SessionStoreError::InvalidEventHistory)
            ));
            let after: (String, i64) = database.connection.query_row("SELECT state_json, event_sequence FROM session_snapshots WHERE session_id = 'session-1'", [], |row| Ok((row.get(0)?, row.get(1)?))).unwrap();
            assert_eq!(after, before);
            let events: i64 = database
                .connection
                .query_row(
                    "SELECT COUNT(*) FROM session_events WHERE session_id = 'session-1'",
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(events, before.1);
        }
    }

    #[test]
    fn paused_snapshot_cannot_substitute_active_message_or_its_selection() {
        for update in [
            "json_set(state_json, '$.active_message.id', 'm2')",
            "json_set(state_json, '$.active_message.text', 'changed')",
            "json_set(state_json, '$.active_message.selection.model', 'changed')",
        ] {
            let path = TestDatabase::new();
            let mut database = Database::open(&path.0).unwrap();
            database.create_session("session-1", 10).unwrap();
            database
                .enqueue_message("session-1", message("m1"), 11)
                .unwrap();
            database
                .enqueue_message("session-1", message("m2"), 12)
                .unwrap();
            database.start_next_message("session-1", 13).unwrap();
            let expected = database
                .complete_active_message("session-1", Outcome::ValidationIncomplete, 14)
                .unwrap();
            database.connection.execute(&format!("UPDATE session_snapshots SET state_json = {update} WHERE session_id = 'session-1'"), []).unwrap();
            assert_eq!(database.load_session("session-1").unwrap(), expected);
        }
    }

    #[test]
    fn should_recover_active_work_paused_without_requeueing_or_repeating_it() {
        let path = TestDatabase::new();
        {
            let mut database = Database::open(&path.0).unwrap();
            database.create_session("session-1", 10).unwrap();
            database
                .enqueue_message("session-1", message("m1"), 11)
                .unwrap();
            database
                .enqueue_message("session-1", message("m2"), 12)
                .unwrap();
            let started = database
                .start_next_message("session-1", 13)
                .unwrap()
                .unwrap();
            assert_eq!(started.status, StoredSessionStatus::Active);
            assert_eq!(started.active_message, Some(message("m1")));
            assert_eq!(started.queued_messages, vec![message("m2")]);
        }

        let mut database = Database::open(&path.0).unwrap();
        let before_recovery = database.load_session("session-1").unwrap();
        assert_eq!(before_recovery.status, StoredSessionStatus::Active);
        assert_eq!(before_recovery.active_message, Some(message("m1")));

        let recovered = database.recover_active_sessions(20).unwrap();
        assert_eq!(recovered.len(), 1);
        assert_eq!(recovered[0].status, StoredSessionStatus::Paused);
        assert_eq!(recovered[0].active_message, Some(message("m1")));
        assert_eq!(recovered[0].queued_messages, vec![message("m2")]);
        assert!(recovered[0].recovery_needs_revalidation);
        assert!(recovered[0].active_work_uncertain);

        assert!(database.recover_active_sessions(21).unwrap().is_empty());
        let after_second_recovery = database.load_session("session-1").unwrap();
        assert_eq!(
            after_second_recovery.event_sequence,
            recovered[0].event_sequence
        );
        assert_eq!(
            database.session_events("session-1").unwrap().last(),
            Some(&StoredSessionEvent::RecoveredPaused {
                active_message_id: Some("m1".into())
            })
        );
    }

    #[test]
    fn should_recover_once_when_two_connections_race_after_restart() {
        let path = TestDatabase::new();
        {
            let mut database = Database::open(&path.0).unwrap();
            database.create_session("session-1", 10).unwrap();
            database
                .enqueue_message("session-1", message("m1"), 11)
                .unwrap();
            database.start_next_message("session-1", 12).unwrap();
        }

        let barrier = Arc::new(Barrier::new(2));
        let first_path = path.0.clone();
        let first_barrier = Arc::clone(&barrier);
        let second_path = path.0.clone();
        let second_barrier = Arc::clone(&barrier);
        let (first, second) = thread::scope(|scope| {
            let first = scope.spawn(move || {
                let mut database = Database::open(first_path).unwrap();
                first_barrier.wait();
                database.recover_active_sessions(20).unwrap().len()
            });
            let second = scope.spawn(move || {
                let mut database = Database::open(second_path).unwrap();
                second_barrier.wait();
                database.recover_active_sessions(20).unwrap().len()
            });
            (first.join().unwrap(), second.join().unwrap())
        });

        assert_eq!(first + second, 1);
        let database = Database::open(&path.0).unwrap();
        let session = database.load_session("session-1").unwrap();
        assert_eq!(session.status, StoredSessionStatus::Paused);
        assert_eq!(session.active_message, Some(message("m1")));
        assert!(session.recovery_needs_revalidation);
        assert!(session.active_work_uncertain);
        assert_eq!(
            database
                .session_events("session-1")
                .unwrap()
                .iter()
                .filter(|event| matches!(event, StoredSessionEvent::RecoveredPaused { .. }))
                .count(),
            1
        );
    }

    #[test]
    fn should_not_advance_paused_or_active_sessions_implicitly() {
        let path = TestDatabase::new();
        let mut database = Database::open(&path.0).unwrap();
        database.create_session("session-1", 10).unwrap();
        assert!(
            database
                .start_next_message("session-1", 11)
                .unwrap()
                .is_none()
        );
        database
            .enqueue_message("session-1", message("m1"), 12)
            .unwrap();
        database
            .enqueue_message("session-1", message("m2"), 13)
            .unwrap();
        database.start_next_message("session-1", 14).unwrap();
        assert!(matches!(
            database.start_next_message("session-1", 15),
            Err(SessionStoreError::InvalidTransition)
        ));

        let completed = database
            .complete_active_message("session-1", Outcome::Success, 16)
            .unwrap();
        assert_eq!(completed.status, StoredSessionStatus::Paused);
        assert_eq!(completed.active_message, None);
        assert_eq!(completed.queued_messages, vec![message("m2")]);
        assert!(matches!(
            database.enqueue_message("session-1", message("m1"), 17),
            Err(SessionStoreError::DuplicateMessageId)
        ));
        assert_eq!(database.load_session("session-1").unwrap(), completed);
    }

    #[test]
    fn start_rejects_changed_or_already_processed_snapshot_head_without_effects() {
        for update in [
            "json_set(state_json, '$.queued_messages[0].text', 'changed')",
            "json_set(state_json, '$.queued_messages[0].selection.model', 'changed')",
            "json_set(state_json, '$.queued_messages[0].id', 'm1')",
            "json_set(state_json, '$.queued_messages[0]', json_extract((SELECT payload_json FROM session_events WHERE session_id = 'session-1' AND event_type = 'message_queued' AND json_extract(payload_json, '$.message.id') = 'm1'), '$.message'))",
        ] {
            let path = TestDatabase::new();
            let mut database = Database::open(&path.0).unwrap();
            database.create_session("session-1", 10).unwrap();
            database
                .enqueue_message("session-1", message("m1"), 11)
                .unwrap();
            database
                .enqueue_message("session-1", message("m2"), 12)
                .unwrap();
            database.start_next_message("session-1", 13).unwrap();
            database
                .complete_active_message("session-1", Outcome::Success, 14)
                .unwrap();
            let events = database.session_events("session-1").unwrap();
            database.connection.execute(&format!("UPDATE session_snapshots SET state_json = {update} WHERE session_id = 'session-1'"), []).unwrap();
            assert!(matches!(
                database.start_next_message("session-1", 15),
                Err(SessionStoreError::InvalidEventHistory)
            ));
            drop(database);
            let reopened = Database::open(&path.0).unwrap();
            assert_eq!(reopened.session_events("session-1").unwrap(), events);
            assert!(matches!(
                reopened.load_session("session-1"),
                Err(SessionStoreError::InvalidEventHistory)
            ));
            let state: String = reopened
                .connection
                .query_row(
                    "SELECT state FROM sessions WHERE session_id = 'session-1'",
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(state, "paused");
        }
    }

    #[test]
    fn start_rejects_missing_or_reordered_queue_head_without_effects() {
        for update in [
            "json_remove(state_json, '$.queued_messages[0]')",
            "json_set(state_json, '$.queued_messages', json('[]'))",
            "json_set(state_json, '$.queued_messages', json_array(json_extract(state_json, '$.queued_messages[1]'), json_extract(state_json, '$.queued_messages[0]')))",
        ] {
            let path = TestDatabase::new();
            let mut database = Database::open(&path.0).unwrap();
            database.create_session("session-1", 10).unwrap();
            database
                .enqueue_message("session-1", message("m1"), 11)
                .unwrap();
            database
                .enqueue_message("session-1", message("m2"), 12)
                .unwrap();
            let events = database.session_events("session-1").unwrap();
            database.connection.execute(&format!("UPDATE session_snapshots SET state_json = {update} WHERE session_id = 'session-1'"), []).unwrap();
            assert!(matches!(
                database.start_next_message("session-1", 13),
                Err(SessionStoreError::InvalidEventHistory)
            ));
            drop(database);
            let reopened = Database::open(&path.0).unwrap();
            assert_eq!(reopened.session_events("session-1").unwrap(), events);
        }
    }

    #[test]
    fn start_rejects_changed_or_missing_queue_tail_without_writing_events() {
        for mutation in [
            "json_remove(state_json, '$.queued_messages[1]')",
            "json_set(state_json, '$.queued_messages[1].text', 'changed')",
            "json_set(state_json, '$.queued_messages[1].selection.model', 'changed')",
        ] {
            let path = TestDatabase::new();
            let mut database = Database::open(&path.0).unwrap();
            database.create_session("session-1", 10).unwrap();
            database
                .enqueue_message("session-1", message("m1"), 11)
                .unwrap();
            database
                .enqueue_message("session-1", message("m2"), 12)
                .unwrap();
            let events = database.session_events("session-1").unwrap();
            database.connection.execute(&format!("UPDATE session_snapshots SET state_json = {mutation} WHERE session_id = 'session-1'"), []).unwrap();
            assert!(matches!(
                database.start_next_message("session-1", 13),
                Err(SessionStoreError::InvalidEventHistory)
            ));
            drop(database);
            let reopened = Database::open(&path.0).unwrap();
            assert_eq!(reopened.session_events("session-1").unwrap(), events);
        }
    }

    #[test]
    fn start_rejects_event_gap_even_if_snapshot_head_matches_remaining_history() {
        let path = TestDatabase::new();
        let mut database = Database::open(&path.0).unwrap();
        database.create_session("session-1", 10).unwrap();
        database
            .enqueue_message("session-1", message("m1"), 11)
            .unwrap();
        database
            .enqueue_message("session-1", message("m2"), 12)
            .unwrap();
        database
            .connection
            .execute(
                "DELETE FROM session_events WHERE session_id = 'session-1' AND sequence = 2",
                [],
            )
            .unwrap();
        database.connection.execute("UPDATE session_snapshots SET state_json = json_remove(state_json, '$.queued_messages[0]') WHERE session_id = 'session-1'", []).unwrap();
        assert!(matches!(
            database.start_next_message("session-1", 13),
            Err(SessionStoreError::InvalidEventHistory)
        ));
        let started: i64 = database.connection.query_row("SELECT COUNT(*) FROM session_events WHERE session_id = 'session-1' AND event_type = 'message_started'", [], |row| row.get(0)).unwrap();
        assert_eq!(started, 0);
    }

    #[test]
    fn concurrent_start_claims_the_first_message_only_once() {
        let path = TestDatabase::new();
        {
            let mut database = Database::open(&path.0).unwrap();
            database.create_session("session-1", 10).unwrap();
            database
                .enqueue_message("session-1", message("m1"), 11)
                .unwrap();
            database
                .enqueue_message("session-1", message("m2"), 12)
                .unwrap();
        }
        let barrier = Arc::new(Barrier::new(2));
        let (first, second) = thread::scope(|scope| {
            let start = || {
                let mut database = Database::open(&path.0).unwrap();
                barrier.wait();
                database.start_next_message("session-1", 13)
            };
            let first = scope.spawn(start);
            let second = scope.spawn(start);
            (first.join().unwrap(), second.join().unwrap())
        });
        assert_eq!(
            [&first, &second]
                .iter()
                .filter(|result| matches!(result, Ok(Some(_))))
                .count(),
            1
        );
        assert_eq!(
            [&first, &second]
                .iter()
                .filter(|result| matches!(result, Err(SessionStoreError::InvalidTransition)))
                .count(),
            1
        );
        let database = Database::open(&path.0).unwrap();
        let session = database.load_session("session-1").unwrap();
        assert_eq!(session.active_message, Some(message("m1")));
        assert_eq!(session.queued_messages, vec![message("m2")]);
        assert_eq!(
            database
                .session_events("session-1")
                .unwrap()
                .iter()
                .filter(|event| matches!(event, StoredSessionEvent::MessageStarted { .. }))
                .count(),
            1
        );
    }

    #[test]
    fn unsuccessful_completion_does_not_discard_active_work_or_advance_queue() {
        for outcome in [
            Outcome::Failure,
            Outcome::ValidationIncomplete,
            Outcome::ApprovalPending,
        ] {
            let path = TestDatabase::new();
            let mut database = Database::open(&path.0).unwrap();
            database.create_session("session-1", 10).unwrap();
            database
                .enqueue_message("session-1", message("m1"), 11)
                .unwrap();
            database
                .enqueue_message("session-1", message("m2"), 12)
                .unwrap();
            database.start_next_message("session-1", 13).unwrap();
            let paused = database
                .complete_active_message("session-1", outcome, 14)
                .unwrap();
            assert_eq!(paused.status, StoredSessionStatus::Paused);
            assert_eq!(paused.pause_reason, Some(outcome));
            assert_eq!(paused.active_message, Some(message("m1")));
            assert_eq!(paused.queued_messages, vec![message("m2")]);
            drop(database);
            let mut reopened = Database::open(&path.0).unwrap();
            assert_eq!(reopened.load_session("session-1").unwrap(), paused);
            assert!(
                matches!(reopened.session_events("session-1").unwrap().last(), Some(StoredSessionEvent::PausedForOutcome { outcome: actual }) if *actual == outcome)
            );
            assert_eq!(reopened.rebuild_snapshot("session-1").unwrap(), paused);
            assert!(matches!(
                reopened.start_next_message("session-1", 15),
                Err(SessionStoreError::InvalidTransition)
            ));
        }
    }

    #[test]
    fn should_hibernate_and_wake_idle_sessions_without_consuming_the_queue() {
        let path = TestDatabase::new();
        let mut database = Database::open(&path.0).unwrap();
        database.create_session("session-1", 10).unwrap();
        database
            .enqueue_message("session-1", message("m1"), 11)
            .unwrap();
        database
            .enqueue_message("session-1", message("m2"), 12)
            .unwrap();

        let hibernated = database.hibernate_session("session-1", 13).unwrap();
        assert_eq!(hibernated.status, StoredSessionStatus::Hibernated);
        assert!(hibernated.active_message.is_none());
        assert_eq!(
            hibernated.queued_messages,
            vec![message("m1"), message("m2")]
        );
        assert!(matches!(
            database.start_next_message("session-1", 14),
            Err(SessionStoreError::InvalidTransition)
        ));
        assert_eq!(database.load_session("session-1").unwrap(), hibernated);

        let rebuilt = database.rebuild_snapshot("session-1").unwrap();
        assert_eq!(rebuilt, hibernated);
        assert!(matches!(
            database.hibernate_session("session-1", 14),
            Err(SessionStoreError::InvalidTransition)
        ));

        let woken = database.wake_hibernated_session("session-1", 14).unwrap();
        assert_eq!(woken.status, StoredSessionStatus::Paused);
        assert!(woken.active_message.is_none());
        assert_eq!(woken.queued_messages, vec![message("m1"), message("m2")]);
        assert_eq!(
            &database.session_events("session-1").unwrap()[3..],
            &[StoredSessionEvent::Hibernated, StoredSessionEvent::Woken]
        );
        assert!(matches!(
            database.wake_hibernated_session("session-1", 15),
            Err(SessionStoreError::InvalidTransition)
        ));
        assert_eq!(database.load_session("session-1").unwrap(), woken);
    }

    #[test]
    fn should_refuse_to_hibernate_active_or_recovery_uncertain_work() {
        let path = TestDatabase::new();
        let mut database = Database::open(&path.0).unwrap();
        database.create_session("active-session", 10).unwrap();
        database
            .enqueue_message("active-session", message("active"), 11)
            .unwrap();
        database.start_next_message("active-session", 12).unwrap();
        database.pause_session("active-session", 13).unwrap();
        assert!(matches!(
            database.hibernate_session("active-session", 14),
            Err(SessionStoreError::InvalidTransition)
        ));

        database.create_session("recovery-session", 20).unwrap();
        database
            .enqueue_message("recovery-session", message("uncertain"), 21)
            .unwrap();
        database.start_next_message("recovery-session", 22).unwrap();
        let recovered = database.recover_active_sessions(23).unwrap();
        assert_eq!(recovered.len(), 1);
        assert!(matches!(
            database.hibernate_session("recovery-session", 24),
            Err(SessionStoreError::InvalidTransition)
        ));
        let unchanged = database.load_session("recovery-session").unwrap();
        assert!(unchanged.recovery_needs_revalidation);
        assert!(unchanged.active_work_uncertain);
        assert_eq!(unchanged.status, StoredSessionStatus::Paused);
    }

    #[test]
    fn should_keep_an_interrupted_message_paused_until_explicit_recovery_review() {
        let path = TestDatabase::new();
        let mut database = Database::open(&path.0).unwrap();
        database.create_session("session-1", 10).unwrap();
        database
            .enqueue_message("session-1", message("m1"), 11)
            .unwrap();
        database.start_next_message("session-1", 12).unwrap();
        let paused = database.pause_session("session-1", 13).unwrap();
        assert_eq!(paused.status, StoredSessionStatus::Paused);
        assert_eq!(paused.active_message, Some(message("m1")));
        assert!(!paused.active_work_uncertain);
        assert!(matches!(
            database.complete_active_message("session-1", Outcome::Success, 14),
            Err(SessionStoreError::InvalidTransition)
        ));
        assert_eq!(database.load_session("session-1").unwrap(), paused);
    }

    #[test]
    fn should_not_advance_a_recovered_session_before_revalidation() {
        let path = TestDatabase::new();
        let mut database = Database::open(&path.0).unwrap();
        database.create_session("session-1", 10).unwrap();
        database
            .enqueue_message("session-1", message("m1"), 11)
            .unwrap();
        database
            .enqueue_message("session-1", message("m2"), 12)
            .unwrap();
        database.start_next_message("session-1", 13).unwrap();
        let recovered = database.recover_active_sessions(14).unwrap();
        let sequence_before_attempt = recovered[0].event_sequence;

        assert!(matches!(
            database.start_next_message("session-1", 15),
            Err(SessionStoreError::RevalidationRequired)
        ));

        let session = database.load_session("session-1").unwrap();
        assert_eq!(session.status, StoredSessionStatus::Paused);
        assert_eq!(session.active_message, Some(message("m1")));
        assert_eq!(session.queued_messages, vec![message("m2")]);
        assert!(session.recovery_needs_revalidation);
        assert!(session.active_work_uncertain);
        assert_eq!(session.event_sequence, sequence_before_attempt);
    }

    #[test]
    fn should_list_sessions_consistently_and_detect_active_sessions() {
        let path = TestDatabase::new();
        let mut registry = SessionRegistry::open(&path.0).unwrap();
        registry.create("older", 10).unwrap();
        registry.enqueue("older", message("m1"), 11).unwrap();
        registry.create("newer", 12).unwrap();
        registry.start_next("older", 13).unwrap();

        let listed = registry.list().unwrap();
        assert_eq!(
            listed
                .iter()
                .map(|session| session.session_id.as_str())
                .collect::<Vec<_>>(),
            vec!["older", "newer"]
        );
        let active = registry.active().unwrap();
        assert_eq!(active.len(), 1);
        assert_eq!(active[0].session_id, "older");
        assert_eq!(active[0].active_message, Some(message("m1")));
    }

    #[test]
    fn event_pages_reject_missing_tail_and_events_beyond_snapshot() {
        for missing_tail in [true, false] {
            let path = TestDatabase::new();
            let mut registry = SessionRegistry::open(&path.0).unwrap();
            registry.create("session-1", 10).unwrap();
            registry.enqueue("session-1", message("m1"), 11).unwrap();
            let connection = rusqlite::Connection::open(&path.0).unwrap();
            if missing_tail {
                connection
                    .execute(
                        "DELETE FROM session_events WHERE session_id = ?1 AND sequence = 2",
                        ["session-1"],
                    )
                    .unwrap();
            } else {
                connection
                    .execute(
                        "UPDATE session_snapshots SET event_sequence = 1 WHERE session_id = ?1",
                        ["session-1"],
                    )
                    .unwrap();
            }
            assert!(matches!(
                registry.session_events_after("session-1", 0, 10),
                Err(SessionStoreError::InvalidEventHistory)
            ));
            if missing_tail {
                assert!(matches!(
                    registry.session_events_after("session-1", 1, 10),
                    Err(SessionStoreError::InvalidEventHistory)
                ));
            }
        }
    }

    #[test]
    fn should_read_bounded_contiguous_event_pages_after_a_valid_sequence_cursor() {
        let path = TestDatabase::new();
        let mut registry = SessionRegistry::open(&path.0).unwrap();
        registry.create("session-1", 10).unwrap();
        registry.enqueue("session-1", message("m1"), 11).unwrap();
        registry.enqueue("session-1", message("m2"), 12).unwrap();
        registry.enqueue("session-1", message("m3"), 13).unwrap();

        let (first_page, first_cursor, first_has_more) =
            registry.session_events_after("session-1", 0, 2).unwrap();
        assert_eq!(
            first_page
                .iter()
                .map(|record| record.sequence)
                .collect::<Vec<_>>(),
            vec![1, 2]
        );
        assert_eq!(first_page[0].occurred_at_ms, 10);
        assert!(matches!(
            first_page[1].event,
            StoredSessionEvent::MessageQueued { .. }
        ));
        assert_eq!(first_cursor, 2);
        assert!(first_has_more);

        let (second_page, second_cursor, second_has_more) = registry
            .session_events_after("session-1", first_cursor, 2)
            .unwrap();
        assert_eq!(
            second_page
                .iter()
                .map(|record| record.sequence)
                .collect::<Vec<_>>(),
            vec![3, 4]
        );
        assert_eq!(second_cursor, 4);
        assert!(!second_has_more);
        assert!(registry.session_events_after("session-1", 5, 1).is_err());
        assert!(registry.session_events_after("session-1", 0, 0).is_err());
    }

    #[test]
    fn should_serialize_concurrent_duplicate_enqueues_across_real_connections() {
        let path = TestDatabase::new();
        let mut database = Database::open(&path.0).unwrap();
        database.create_session("session-1", 10).unwrap();
        drop(database);

        let barrier = Arc::new(Barrier::new(2));
        let first_path = path.0.clone();
        let first_barrier = Arc::clone(&barrier);
        let second_path = path.0.clone();
        let second_barrier = Arc::clone(&barrier);
        let (first, second) = thread::scope(|scope| {
            let first = scope.spawn(move || {
                let mut database = Database::open(first_path).unwrap();
                first_barrier.wait();
                match database.enqueue_message("session-1", message("same"), 20) {
                    Ok(_) => "inserted",
                    Err(SessionStoreError::DuplicateMessageId) => "duplicate",
                    Err(error) => panic!("unexpected concurrent enqueue error: {error}"),
                }
            });
            let second = scope.spawn(move || {
                let mut database = Database::open(second_path).unwrap();
                second_barrier.wait();
                match database.enqueue_message("session-1", message("same"), 20) {
                    Ok(_) => "inserted",
                    Err(SessionStoreError::DuplicateMessageId) => "duplicate",
                    Err(error) => panic!("unexpected concurrent enqueue error: {error}"),
                }
            });
            (first.join().unwrap(), second.join().unwrap())
        });

        assert_ne!(first, second);
        assert_eq!(
            [first, second]
                .into_iter()
                .filter(|result| *result == "inserted")
                .count(),
            1
        );
        let database = Database::open(&path.0).unwrap();
        let session = database.load_session("session-1").unwrap();
        assert_eq!(session.queued_messages, vec![message("same")]);
        assert_eq!(session.event_sequence, 2);
    }

    #[test]
    fn pause_context_replays_before_cursor_and_rejects_corrupt_prefix() {
        let path = TestDatabase::new();
        let mut db = Database::open(&path.0).unwrap();
        db.create_session("session-1", 10).unwrap();
        db.enqueue_message("session-1", message("active"), 11)
            .unwrap();
        db.start_next_message("session-1", 12).unwrap();
        let paused = db
            .complete_active_message("session-1", Outcome::ValidationIncomplete, 13)
            .unwrap();
        db.enqueue_message("session-1", message("later"), 14)
            .unwrap();
        let (records, next, has_more) = db
            .session_events_after_with_pause_context("session-1", paused.event_sequence - 1, 1)
            .unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].paused_message_id.as_deref(), Some("active"));
        assert!(matches!(
            records[0].record.event,
            StoredSessionEvent::PausedForOutcome {
                outcome: Outcome::ValidationIncomplete
            }
        ));
        assert_eq!(next, paused.event_sequence);
        assert!(has_more);
        let (next_page, cursor, has_more) = db
            .session_events_after_with_pause_context("session-1", next, 1)
            .unwrap();
        assert_eq!(next_page.len(), 1);
        assert!(next_page[0].paused_message_id.is_none());
        assert_eq!(cursor, paused.event_sequence + 1);
        assert!(!has_more);
        db.connection
            .execute(
                "DELETE FROM session_events WHERE session_id = 'session-1' AND sequence = 2",
                [],
            )
            .unwrap();
        assert!(matches!(
            db.session_events_after_with_pause_context("session-1", paused.event_sequence - 1, 1),
            Err(SessionStoreError::InvalidEventHistory)
        ));
    }

    #[test]
    fn ordinary_pause_has_no_invented_outcome_association() {
        let path = TestDatabase::new();
        let mut db = Database::open(&path.0).unwrap();
        db.create_session("session-1", 10).unwrap();
        db.enqueue_message("session-1", message("active"), 11)
            .unwrap();
        let started = db.start_next_message("session-1", 12).unwrap().unwrap();
        db.pause_session("session-1", 13).unwrap();
        let (records, _, _) = db
            .session_events_after_with_pause_context("session-1", started.event_sequence, 1)
            .unwrap();
        assert_eq!(records.len(), 1);
        assert!(matches!(
            records[0].record.event,
            StoredSessionEvent::Paused
        ));
        assert!(records[0].paused_message_id.is_none());
    }

    #[cfg(unix)]
    #[test]
    fn pause_context_survives_recovery_and_resume() {
        let path = TestDatabase::new();
        let workspace = TestWorkspace::new();
        let mut db = Database::open(&path.0).unwrap();
        db.create_session_with_workspace(
            "session-1",
            WorkspaceMetadata::capture(&workspace.0).unwrap(),
            10,
        )
        .unwrap();
        db.enqueue_message("session-1", message("active"), 11)
            .unwrap();
        db.start_next_message("session-1", 12).unwrap();
        db.recover_active_sessions(13).unwrap();
        let resumed = db.resume_recovered_session("session-1", 14).unwrap();
        let paused = db
            .complete_active_message("session-1", Outcome::Failure, 15)
            .unwrap();
        let (records, cursor, _) = db
            .session_events_after_with_pause_context("session-1", resumed.event_sequence, 1)
            .unwrap();
        assert_eq!(cursor, paused.event_sequence);
        assert_eq!(records[0].paused_message_id.as_deref(), Some("active"));
        assert!(matches!(
            records[0].record.event,
            StoredSessionEvent::PausedForOutcome {
                outcome: Outcome::Failure
            }
        ));
    }

    #[test]
    fn concurrent_distinct_enqueues_preserve_both_messages_and_replay_order() {
        let path = TestDatabase::new();
        let mut database = Database::open(&path.0).unwrap();
        database.create_session("session-1", 10).unwrap();
        drop(database);
        let barrier = Arc::new(Barrier::new(2));
        thread::scope(|scope| {
            let handles: Vec<_> = ["first", "second"]
                .into_iter()
                .map(|id| {
                    let barrier = Arc::clone(&barrier);
                    let path = path.0.clone();
                    scope.spawn(move || {
                        let mut database = Database::open(path).unwrap();
                        barrier.wait();
                        database
                            .enqueue_message("session-1", message(id), 20)
                            .unwrap();
                    })
                })
                .collect();
            for handle in handles {
                handle.join().unwrap();
            }
        });
        let mut database = Database::open(&path.0).unwrap();
        let session = database.load_session("session-1").unwrap();
        assert_eq!(session.queued_messages.len(), 2);
        assert!(session.queued_messages.contains(&message("first")));
        assert!(session.queued_messages.contains(&message("second")));
        assert_eq!(database.rebuild_snapshot("session-1").unwrap(), session);
    }

    #[test]
    fn remove_queued_message_is_versioned_and_survives_replay() {
        let path = TestDatabase::new();
        let mut db = Database::open(&path.0).unwrap();
        db.create_session("session-1", 10).unwrap();
        db.enqueue_message("session-1", message("m1"), 11).unwrap();
        let before = db.enqueue_message("session-1", message("m2"), 12).unwrap();
        assert!(matches!(
            db.remove_queued_message("session-1", "m1", before.event_sequence - 1, 13),
            Err(SessionStoreError::QueueVersionConflict)
        ));
        let removed = db
            .remove_queued_message("session-1", "m1", before.event_sequence, 13)
            .unwrap();
        assert_eq!(removed.queued_messages, vec![message("m2")]);
        assert_eq!(removed.status, StoredSessionStatus::Paused);
        assert!(matches!(
            db.enqueue_message("session-1", message("m1"), 14),
            Err(SessionStoreError::DuplicateMessageId)
        ));
        assert!(matches!(
            db.remove_queued_message("session-1", "m1", removed.event_sequence, 14),
            Err(SessionStoreError::QueuedMessageNotFound)
        ));
        drop(db);
        let mut db = Database::open(&path.0).unwrap();
        assert_eq!(db.load_session("session-1").unwrap(), removed);
        assert_eq!(db.rebuild_snapshot("session-1").unwrap(), removed);
        assert_eq!(
            db.start_next_message("session-1", 15)
                .unwrap()
                .unwrap()
                .active_message,
            Some(message("m2"))
        );
        assert!(matches!(
            db.remove_queued_message("session-1", "m2", removed.event_sequence + 1, 16),
            Err(SessionStoreError::QueuedMessageNotFound)
        ));
        let with_queued = db.enqueue_message("session-1", message("m3"), 17).unwrap();
        let after = db
            .remove_queued_message("session-1", "m3", with_queued.event_sequence, 18)
            .unwrap();
        assert_eq!(after.active_message, Some(message("m2")));
        assert!(after.queued_messages.is_empty());
        assert_eq!(after.status, StoredSessionStatus::Active);
    }

    #[test]
    fn remove_and_start_compete_without_losing_active_work() {
        let path = TestDatabase::new();
        let mut db = Database::open(&path.0).unwrap();
        db.create_session("session-1", 10).unwrap();
        let session = db.enqueue_message("session-1", message("m1"), 11).unwrap();
        drop(db);
        let barrier = Arc::new(Barrier::new(2));
        let (removed, started) = thread::scope(|scope| {
            let first = Arc::clone(&barrier);
            let first_path = path.0.clone();
            let remove = scope.spawn(move || {
                let mut db = Database::open(first_path).unwrap();
                first.wait();
                db.remove_queued_message("session-1", "m1", session.event_sequence, 12)
            });
            let second = Arc::clone(&barrier);
            let second_path = path.0.clone();
            let start = scope.spawn(move || {
                let mut db = Database::open(second_path).unwrap();
                second.wait();
                db.start_next_message("session-1", 12)
            });
            (remove.join().unwrap(), start.join().unwrap())
        });
        match (removed, started) {
            (Ok(_), Ok(None)) => {}
            (Err(SessionStoreError::QueueVersionConflict), Ok(Some(session))) => {
                assert_eq!(session.active_message, Some(message("m1")))
            }
            other => panic!("unexpected outcome: {other:?}"),
        }
        let mut db = Database::open(&path.0).unwrap();
        let session = db.load_session("session-1").unwrap();
        assert_eq!(db.rebuild_snapshot("session-1").unwrap(), session);
    }

    #[test]
    fn move_queue_items_replays_and_rejects_stale_or_invalid_changes() {
        let path = TestDatabase::new();
        let mut db = Database::open(&path.0).unwrap();
        db.create_session("session-1", 10).unwrap();
        db.enqueue_message("session-1", message("m1"), 11).unwrap();
        db.enqueue_message("session-1", message("m2"), 12).unwrap();
        let initial = db.enqueue_message("session-1", message("m3"), 13).unwrap();
        assert!(matches!(
            db.move_queued_message(
                "session-1",
                "m3",
                Some("m1"),
                initial.event_sequence - 1,
                14
            ),
            Err(SessionStoreError::QueueVersionConflict)
        ));
        assert!(matches!(
            db.move_queued_message(
                "session-1",
                "m3",
                Some("missing"),
                initial.event_sequence,
                14
            ),
            Err(SessionStoreError::QueuedMessageNotFound)
        ));
        assert!(matches!(
            db.move_queued_message("session-1", "m1", Some("m2"), initial.event_sequence, 14),
            Err(SessionStoreError::InvalidTransition)
        ));
        let moved = db
            .move_queued_message("session-1", "m3", Some("m1"), initial.event_sequence, 14)
            .unwrap();
        assert_eq!(
            moved.queued_messages,
            vec![message("m3"), message("m1"), message("m2")]
        );
        let moved = db
            .move_queued_message("session-1", "m3", None, moved.event_sequence, 15)
            .unwrap();
        assert_eq!(
            moved.queued_messages,
            vec![message("m1"), message("m2"), message("m3")]
        );
        drop(db);
        let mut db = Database::open(&path.0).unwrap();
        assert_eq!(db.load_session("session-1").unwrap(), moved);
        assert_eq!(db.rebuild_snapshot("session-1").unwrap(), moved);
        let started = db.start_next_message("session-1", 16).unwrap().unwrap();
        assert_eq!(started.active_message, Some(message("m1")));
        assert!(matches!(
            db.move_queued_message("session-1", "m1", None, started.event_sequence, 17),
            Err(SessionStoreError::QueuedMessageNotFound)
        ));
        let reordered = db
            .move_queued_message("session-1", "m3", Some("m2"), started.event_sequence, 17)
            .unwrap();
        assert_eq!(reordered.active_message, Some(message("m1")));
        assert_eq!(
            reordered.queued_messages,
            vec![message("m3"), message("m2")]
        );
    }

    #[test]
    fn edit_queued_message_preserves_identity_order_and_replays() {
        let path = TestDatabase::new();
        let mut db = Database::open(&path.0).unwrap();
        db.create_session("session-1", 10).unwrap();
        db.enqueue_message("session-1", message("m1"), 11).unwrap();
        let initial = db.enqueue_message("session-1", message("m2"), 12).unwrap();
        let text = String::from("edited draft");
        let mut selection = message("m2").selection;
        selection.model = "edited-model".into();
        assert!(matches!(
            db.edit_queued_message(
                "session-1",
                "m2",
                &text,
                &selection,
                initial.event_sequence - 1,
                13
            ),
            Err(SessionStoreError::QueueVersionConflict)
        ));
        assert_eq!(text, "edited draft");
        assert_eq!(selection.model, "edited-model");
        assert!(matches!(
            db.edit_queued_message(
                "session-1",
                "m2",
                "-----BEGIN PRIVATE KEY-----",
                &selection,
                initial.event_sequence,
                13
            ),
            Err(SessionStoreError::SensitiveMessage)
        ));
        assert!(matches!(
            db.edit_queued_message(
                "session-1",
                "m2",
                " ",
                &selection,
                initial.event_sequence,
                13
            ),
            Err(SessionStoreError::InvalidMessageContent)
        ));
        let updated = db
            .edit_queued_message(
                "session-1",
                "m2",
                &text,
                &selection,
                initial.event_sequence,
                13,
            )
            .unwrap();
        assert_eq!(updated.queued_messages[0], message("m1"));
        assert_eq!(updated.queued_messages[1].id, "m2");
        assert_eq!(updated.queued_messages[1].origin, message("m2").origin);
        assert_eq!(updated.queued_messages[1].text, text);
        assert_eq!(updated.queued_messages[1].selection, selection);
        assert!(matches!(
            db.edit_queued_message(
                "session-1",
                "m2",
                &text,
                &selection,
                updated.event_sequence,
                14
            ),
            Err(SessionStoreError::InvalidTransition)
        ));
        drop(db);
        let mut db = Database::open(&path.0).unwrap();
        assert_eq!(db.load_session("session-1").unwrap(), updated);
        assert_eq!(db.rebuild_snapshot("session-1").unwrap(), updated);
        let started = db.start_next_message("session-1", 15).unwrap().unwrap();
        assert!(matches!(
            db.edit_queued_message(
                "session-1",
                "m1",
                &text,
                &selection,
                started.event_sequence,
                16
            ),
            Err(SessionStoreError::QueuedMessageNotFound)
        ));
        assert_eq!(
            db.load_session("session-1").unwrap().active_message,
            Some(message("m1"))
        );
        db.complete_active_message("session-1", Outcome::Success, 17)
            .unwrap();
        let started = db.start_next_message("session-1", 18).unwrap().unwrap();
        assert_eq!(started.active_message.as_ref().unwrap().text, text);
        let paused = db
            .complete_active_message("session-1", Outcome::ValidationIncomplete, 19)
            .unwrap();
        assert_eq!(db.load_session("session-1").unwrap(), paused);
        assert_eq!(db.rebuild_snapshot("session-1").unwrap(), paused);
    }

    #[test]
    fn concurrent_edit_and_start_never_mutate_active_message() {
        let path = TestDatabase::new();
        let mut db = Database::open(&path.0).unwrap();
        db.create_session("session-1", 10).unwrap();
        let initial = db.enqueue_message("session-1", message("m1"), 11).unwrap();
        drop(db);
        let barrier = Arc::new(Barrier::new(2));
        let (edited, started) = thread::scope(|scope| {
            let path1 = path.0.clone();
            let first = Arc::clone(&barrier);
            let edit = scope.spawn(move || {
                let mut db = Database::open(path1).unwrap();
                let selection = message("m1").selection;
                first.wait();
                db.edit_queued_message(
                    "session-1",
                    "m1",
                    "new text",
                    &selection,
                    initial.event_sequence,
                    12,
                )
            });
            let path2 = path.0.clone();
            let second = Arc::clone(&barrier);
            let start = scope.spawn(move || {
                let mut db = Database::open(path2).unwrap();
                second.wait();
                db.start_next_message("session-1", 12)
            });
            (edit.join().unwrap(), start.join().unwrap())
        });
        match (edited, started) {
            (Ok(_), Ok(Some(session))) => {
                assert_eq!(session.active_message.unwrap().text, "new text")
            }
            (Err(SessionStoreError::QueueVersionConflict), Ok(Some(session))) => {
                assert_eq!(session.active_message.unwrap().text, message("m1").text)
            }
            other => panic!("unexpected outcome: {other:?}"),
        }
        let mut db = Database::open(&path.0).unwrap();
        let session = db.load_session("session-1").unwrap();
        assert_eq!(db.rebuild_snapshot("session-1").unwrap(), session);
    }

    #[test]
    fn concurrent_move_and_start_preserve_the_winning_order() {
        let path = TestDatabase::new();
        let mut db = Database::open(&path.0).unwrap();
        db.create_session("session-1", 10).unwrap();
        db.enqueue_message("session-1", message("m1"), 11).unwrap();
        let state = db.enqueue_message("session-1", message("m2"), 12).unwrap();
        drop(db);
        let barrier = Arc::new(Barrier::new(2));
        let (moved, started) = thread::scope(|scope| {
            let first = Arc::clone(&barrier);
            let path1 = path.0.clone();
            let move_thread = scope.spawn(move || {
                let mut db = Database::open(path1).unwrap();
                first.wait();
                db.move_queued_message("session-1", "m2", Some("m1"), state.event_sequence, 13)
            });
            let second = Arc::clone(&barrier);
            let path2 = path.0.clone();
            let start_thread = scope.spawn(move || {
                let mut db = Database::open(path2).unwrap();
                second.wait();
                db.start_next_message("session-1", 13)
            });
            (move_thread.join().unwrap(), start_thread.join().unwrap())
        });
        match (moved, started) {
            (Ok(_), Ok(Some(session))) => assert_eq!(session.active_message, Some(message("m2"))),
            (Err(SessionStoreError::QueueVersionConflict), Ok(Some(session))) => {
                assert_eq!(session.active_message, Some(message("m1")))
            }
            other => panic!("unexpected outcome: {other:?}"),
        }
        let mut db = Database::open(&path.0).unwrap();
        let session = db.load_session("session-1").unwrap();
        assert_eq!(db.rebuild_snapshot("session-1").unwrap(), session);
    }
}
