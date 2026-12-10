//! SQLite schema and migration foundation for persisted local sessions.

use std::{error::Error, fmt, path::Path, time::Duration};

use rusqlite::{Connection, TransactionBehavior};

mod artifact_store;
mod preparation_admission;
mod sensitive_content;
pub use sensitive_content::{
    ContentRelease, PrivateKeyMarkerStream, SecretFormStream, classify_release,
    contains_private_key_pem_marker, release_is_restricted,
};
mod session_store;
mod user_database;
mod workspace;

pub use artifact_store::{
    ArtifactCleanupReport, ArtifactKind, ArtifactMetadata, ArtifactPolicy, ArtifactStore,
    ArtifactStoreError, ArtifactUsage, DEFAULT_ARTIFACT_RETENTION,
    DEFAULT_ARTIFACT_STORE_QUOTA_BYTES, DEFAULT_MAX_ARTIFACT_BYTES, DEFAULT_ORPHAN_GRACE,
    StagingReservation, VerifiedArtifactBytes,
};
pub use preparation_admission::queue::{PreparationQueuePolicy, PreparationQueueTicket};
pub use preparation_admission::{
    PreparationAdmissionError, PreparationAdmissionPolicy, PreparationAdmissionStore,
    PreparationAdmissionUsage, PreparationLease, PreparationRecoveryReport,
};
pub use session_store::{
    PauseContextEventRecord, PersistedSession, SessionStoreError, StoredSessionEvent,
    StoredSessionEventRecord, StoredSessionStatus,
};
pub use user_database::{
    UserDatabaseError, open_user_database, user_data_directory, user_database_path,
};
pub use workspace::{
    MAX_WORKSPACE_DIRECTORY_READ_ENTRIES, MAX_WORKSPACE_FILE_HASH_BYTES,
    MAX_WORKSPACE_FILE_READ_BYTES, MAX_WORKSPACE_FILE_WRITE_BYTES, WorkspaceDirectoryEntry,
    WorkspaceDirectoryEntryKind, WorkspaceDirectoryIdentity, WorkspaceDirectoryListing,
    WorkspaceDirectoryReadError, WorkspaceFileMetadata, WorkspaceFileMetadataError,
    WorkspaceFileReadError, WorkspaceFileSnapshot, WorkspaceFileValidation,
    WorkspaceFileValidationStatus, WorkspaceFileWriteError, WorkspaceMetadata,
    WorkspaceMetadataError, WorkspaceValidationReport,
};

/// Per-user index and lifecycle facade over the user's single SQLite database.
pub struct SessionRegistry {
    database: Database,
}

impl SessionRegistry {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, MigrationError> {
        Ok(Self {
            database: Database::open(path)?,
        })
    }

    /// Open the private per-user database selected for the current OS account.
    pub fn open_user() -> Result<Self, UserDatabaseError> {
        Ok(Self {
            database: open_user_database()?,
        })
    }

    pub fn create(
        &mut self,
        session_id: &str,
        now_ms: i64,
    ) -> Result<PersistedSession, SessionStoreError> {
        self.database.create_session(session_id, now_ms)
    }

    pub fn create_with_workspace(
        &mut self,
        session_id: &str,
        workspace: WorkspaceMetadata,
        now_ms: i64,
    ) -> Result<PersistedSession, SessionStoreError> {
        self.database
            .create_session_with_workspace(session_id, workspace, now_ms)
    }

    pub fn enqueue(
        &mut self,
        session_id: &str,
        message: carapana_protocol::QueuedMessage,
        now_ms: i64,
    ) -> Result<PersistedSession, SessionStoreError> {
        self.database.enqueue_message(session_id, message, now_ms)
    }

    pub fn remove_queued_message(
        &mut self,
        session_id: &str,
        message_id: &str,
        expected_sequence: i64,
        now_ms: i64,
    ) -> Result<PersistedSession, SessionStoreError> {
        self.database
            .remove_queued_message(session_id, message_id, expected_sequence, now_ms)
    }

    pub fn move_queued_message(
        &mut self,
        session_id: &str,
        message_id: &str,
        before_message_id: Option<&str>,
        expected_sequence: i64,
        now_ms: i64,
    ) -> Result<PersistedSession, SessionStoreError> {
        self.database.move_queued_message(
            session_id,
            message_id,
            before_message_id,
            expected_sequence,
            now_ms,
        )
    }

    pub fn edit_queued_message(
        &mut self,
        session_id: &str,
        message_id: &str,
        text: &str,
        selection: &carapana_protocol::Selection,
        expected_sequence: i64,
        now_ms: i64,
    ) -> Result<PersistedSession, SessionStoreError> {
        self.database.edit_queued_message(
            session_id,
            message_id,
            text,
            selection,
            expected_sequence,
            now_ms,
        )
    }

    pub fn observe_workspace_file(
        &mut self,
        session_id: &str,
        relative_path: impl AsRef<Path>,
        now_ms: i64,
    ) -> Result<PersistedSession, SessionStoreError> {
        self.database
            .observe_workspace_file(session_id, relative_path, now_ms)
    }

    pub fn observe_workspace_file_with_hash(
        &mut self,
        session_id: &str,
        relative_path: impl AsRef<Path>,
        now_ms: i64,
    ) -> Result<PersistedSession, SessionStoreError> {
        self.database
            .observe_workspace_file_with_hash(session_id, relative_path, now_ms)
    }

    pub fn validate_workspace_files(&self, session_id: &str) -> Result<(), SessionStoreError> {
        self.database.validate_workspace_files(session_id)
    }

    pub fn review_workspace_files(
        &self,
        session_id: &str,
    ) -> Result<WorkspaceValidationReport, SessionStoreError> {
        self.database.review_workspace_files(session_id)
    }

    pub fn acknowledge_recovery_path(
        &mut self,
        session_id: &str,
        relative_path: impl AsRef<Path>,
        now_ms: i64,
    ) -> Result<WorkspaceFileValidation, SessionStoreError> {
        self.database
            .acknowledge_recovery_path(session_id, relative_path, now_ms)
    }

    pub fn resume_recovered_session(
        &mut self,
        session_id: &str,
        now_ms: i64,
    ) -> Result<PersistedSession, SessionStoreError> {
        self.database.resume_recovered_session(session_id, now_ms)
    }

    pub fn get(&self, session_id: &str) -> Result<PersistedSession, SessionStoreError> {
        self.database.load_session(session_id)
    }

    /// Read one queue item from a replay-verified session version.
    /// Subsequent pages must supply the sequence returned by the first page.
    pub fn queue_item_at(
        &self,
        session_id: &str,
        index: usize,
        expected_sequence: Option<i64>,
    ) -> Result<(i64, Option<carapana_protocol::QueuedMessage>, bool), SessionStoreError> {
        if expected_sequence.is_none() && index != 0 {
            return Err(SessionStoreError::InvalidEventCursor);
        }
        let session = self.get(session_id)?;
        if expected_sequence.is_some_and(|expected| expected != session.event_sequence) {
            return Err(SessionStoreError::QueueVersionConflict);
        }
        if index > session.queued_messages.len() {
            return Err(SessionStoreError::InvalidEventCursor);
        }
        let item = session.queued_messages.get(index).cloned();
        let has_more = index < session.queued_messages.len().saturating_sub(1);
        Ok((session.event_sequence, item, has_more))
    }

    /// Read a bounded page of identities from one replay-verified session version.
    /// The limit bounds the item count, not the serialized byte size or stored queue.
    pub fn queue_identities_at(
        &self,
        session_id: &str,
        index: usize,
        expected_sequence: Option<i64>,
        limit: usize,
    ) -> Result<(i64, Vec<String>, bool), SessionStoreError> {
        if limit == 0 || limit > 64 || (expected_sequence.is_none() && index != 0) {
            return Err(SessionStoreError::InvalidEventCursor);
        }
        let session = self.get(session_id)?;
        if expected_sequence.is_some_and(|expected| expected != session.event_sequence) {
            return Err(SessionStoreError::QueueVersionConflict);
        }
        let length = session.queued_messages.len();
        if index > length {
            return Err(SessionStoreError::InvalidEventCursor);
        }
        let end = index.saturating_add(limit).min(length);
        let mut ids = Vec::with_capacity(end - index);
        for item in session
            .queued_messages
            .into_iter()
            .skip(index)
            .take(end - index)
        {
            ids.push(item.id);
        }
        Ok((session.event_sequence, ids, end < length))
    }

    pub fn session_events_after(
        &mut self,
        session_id: &str,
        after_sequence: i64,
        limit: u16,
    ) -> Result<(Vec<StoredSessionEventRecord>, i64, bool), SessionStoreError> {
        self.database
            .session_events_after(session_id, after_sequence, limit)
    }

    pub fn session_events_after_with_pause_context(
        &mut self,
        session_id: &str,
        after_sequence: i64,
        limit: u16,
    ) -> Result<(Vec<PauseContextEventRecord>, i64, bool), SessionStoreError> {
        self.database
            .session_events_after_with_pause_context(session_id, after_sequence, limit)
    }

    pub fn list(&mut self) -> Result<Vec<PersistedSession>, SessionStoreError> {
        self.database.list_sessions()
    }

    pub fn active(&mut self) -> Result<Vec<PersistedSession>, SessionStoreError> {
        self.database.active_sessions()
    }

    pub fn start_next(
        &mut self,
        session_id: &str,
        now_ms: i64,
    ) -> Result<Option<PersistedSession>, SessionStoreError> {
        self.database.start_next_message(session_id, now_ms)
    }

    pub fn pause(
        &mut self,
        session_id: &str,
        now_ms: i64,
    ) -> Result<PersistedSession, SessionStoreError> {
        self.database.pause_session(session_id, now_ms)
    }

    pub fn complete(
        &mut self,
        session_id: &str,
        outcome: carapana_protocol::Outcome,
        now_ms: i64,
    ) -> Result<PersistedSession, SessionStoreError> {
        self.database
            .complete_active_message(session_id, outcome, now_ms)
    }

    pub fn hibernate(
        &mut self,
        session_id: &str,
        now_ms: i64,
    ) -> Result<PersistedSession, SessionStoreError> {
        self.database.hibernate_session(session_id, now_ms)
    }

    pub fn wake_hibernated(
        &mut self,
        session_id: &str,
        now_ms: i64,
    ) -> Result<PersistedSession, SessionStoreError> {
        self.database.wake_hibernated_session(session_id, now_ms)
    }

    pub fn recover_after_restart(
        &mut self,
        now_ms: i64,
    ) -> Result<Vec<PersistedSession>, SessionStoreError> {
        self.database.recover_active_sessions(now_ms)
    }
}

// Version 8 adds shared preparation admission; older executors must refuse this catalog.
pub const SCHEMA_VERSION: i64 = 17;

const SESSION_QUEUE_INDEXES: &str = r#"
CREATE INDEX IF NOT EXISTS session_events_queued_sequence
    ON session_events(session_id, sequence) WHERE event_type = 'message_queued';
CREATE INDEX IF NOT EXISTS session_events_started_message
    ON session_events(session_id, json_extract(payload_json, '$.message_id'))
    WHERE event_type = 'message_started';
"#;

const INITIAL_SCHEMA: &str = r#"
CREATE TABLE sessions (
    session_id TEXT PRIMARY KEY NOT NULL CHECK (length(trim(session_id)) > 0),
    state TEXT NOT NULL CHECK (state IN ('active', 'paused', 'hibernated')),
    created_at_ms INTEGER NOT NULL CHECK (created_at_ms >= 0),
    updated_at_ms INTEGER NOT NULL CHECK (updated_at_ms >= created_at_ms)
) STRICT;

CREATE TABLE session_events (
    session_id TEXT NOT NULL,
    sequence INTEGER NOT NULL CHECK (sequence > 0),
    event_type TEXT NOT NULL CHECK (length(trim(event_type)) > 0),
    payload_json TEXT NOT NULL CHECK (json_valid(payload_json)),
    occurred_at_ms INTEGER NOT NULL CHECK (occurred_at_ms >= 0),
    PRIMARY KEY (session_id, sequence),
    FOREIGN KEY (session_id) REFERENCES sessions(session_id) ON DELETE CASCADE
) STRICT;

CREATE TABLE session_snapshots (
    session_id TEXT PRIMARY KEY NOT NULL,
    event_sequence INTEGER NOT NULL CHECK (event_sequence >= 0),
    state_json TEXT NOT NULL CHECK (json_valid(state_json)),
    updated_at_ms INTEGER NOT NULL CHECK (updated_at_ms >= 0),
    FOREIGN KEY (session_id) REFERENCES sessions(session_id) ON DELETE CASCADE
) STRICT;
"#;

const ARTIFACT_SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS artifact_records (
    artifact_id INTEGER PRIMARY KEY AUTOINCREMENT,
    kind TEXT NOT NULL CHECK (kind IN ('durable', 'temporary')),
    state TEXT NOT NULL CHECK (state IN ('pending', 'ready', 'deleting')),
    size_bytes INTEGER NOT NULL CHECK (size_bytes >= 0),
    reserved_bytes INTEGER NOT NULL CHECK (reserved_bytes >= 0),
    created_at_ms INTEGER NOT NULL CHECK (created_at_ms >= 0),
    expires_at_ms INTEGER,
    sha256 BLOB,
    CHECK (
        (kind = 'durable' AND expires_at_ms IS NULL)
        OR (kind = 'temporary' AND expires_at_ms IS NOT NULL AND expires_at_ms >= created_at_ms)
    ),
    CHECK (
        (state = 'pending' AND size_bytes = 0 AND reserved_bytes > 0 AND sha256 IS NULL)
        OR (state = 'ready' AND reserved_bytes = 0 AND sha256 IS NOT NULL AND length(sha256) = 32)
        OR (state = 'deleting' AND reserved_bytes = 0 AND sha256 IS NOT NULL AND length(sha256) = 32)
    )
) STRICT;

CREATE INDEX IF NOT EXISTS artifact_records_state_expiry
    ON artifact_records(state, expires_at_ms, artifact_id);

CREATE TABLE IF NOT EXISTS artifact_staging (
    artifact_id INTEGER PRIMARY KEY NOT NULL,
    device BLOB NOT NULL CHECK (length(device) = 8),
    inode BLOB NOT NULL CHECK (length(inode) = 8),
    FOREIGN KEY (artifact_id) REFERENCES artifact_records(artifact_id) ON DELETE CASCADE
) STRICT;
"#;

pub enum MigrationError {
    Sqlite(rusqlite::Error),
    UnsupportedSchemaVersion(i64),
}

impl fmt::Debug for MigrationError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_tuple("MigrationError")
            .field(&self.to_string())
            .finish()
    }
}

#[cfg(test)]
#[test]
fn migration_error_diagnostics_hide_sqlite_details_but_preserve_structured_error() {
    use std::error::Error;
    let marker = "synthetic-private-path-\u{1b}-\u{202e}";
    let error = MigrationError::Sqlite(rusqlite::Error::InvalidParameterName(marker.into()));
    assert!(
        matches!(&error, MigrationError::Sqlite(rusqlite::Error::InvalidParameterName(value)) if value == marker)
    );
    let mut current: Option<&dyn Error> = Some(&error);
    while let Some(cause) = current {
        for text in [format!("{cause:?}"), format!("{cause}")] {
            assert!(!text.contains("synthetic-private-path"));
            assert!(!text.contains('\u{1b}') && !text.contains('\u{202e}'));
        }
        current = cause.source();
    }
    assert_eq!(
        MigrationError::UnsupportedSchemaVersion(99).to_string(),
        "unsupported SQLite schema version: 99"
    );
}

impl fmt::Display for MigrationError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Sqlite(_) => formatter.write_str("SQLite migration failed"),
            Self::UnsupportedSchemaVersion(version) => {
                write!(formatter, "unsupported SQLite schema version: {version}")
            }
        }
    }
}

impl Error for MigrationError {}

impl From<rusqlite::Error> for MigrationError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Sqlite(error)
    }
}

/// A local database connection after schema migrations have been applied.
/// The caller is responsible for choosing a private, OS-owned data directory.
pub struct Database {
    connection: Connection,
}

impl Database {
    /// Create a session with an initial paused snapshot and an auditable creation event.
    pub fn create_session(
        &mut self,
        session_id: &str,
        now_ms: i64,
    ) -> Result<PersistedSession, SessionStoreError> {
        session_store::create_session(self, session_id, now_ms)
    }

    pub fn create_session_with_workspace(
        &mut self,
        session_id: &str,
        workspace: WorkspaceMetadata,
        now_ms: i64,
    ) -> Result<PersistedSession, SessionStoreError> {
        session_store::create_session_with_workspace(self, session_id, workspace, now_ms)
    }

    /// Append one queued message and update the materialized snapshot atomically.
    pub fn enqueue_message(
        &mut self,
        session_id: &str,
        message: carapana_protocol::QueuedMessage,
        now_ms: i64,
    ) -> Result<PersistedSession, SessionStoreError> {
        session_store::enqueue_message(self, session_id, message, now_ms)
    }

    pub fn remove_queued_message(
        &mut self,
        session_id: &str,
        message_id: &str,
        expected_sequence: i64,
        now_ms: i64,
    ) -> Result<PersistedSession, SessionStoreError> {
        session_store::remove_queued_message(
            self,
            session_id,
            message_id,
            expected_sequence,
            now_ms,
        )
    }

    pub fn move_queued_message(
        &mut self,
        session_id: &str,
        message_id: &str,
        before_message_id: Option<&str>,
        expected_sequence: i64,
        now_ms: i64,
    ) -> Result<PersistedSession, SessionStoreError> {
        session_store::move_queued_message(
            self,
            session_id,
            message_id,
            before_message_id,
            expected_sequence,
            now_ms,
        )
    }

    pub fn edit_queued_message(
        &mut self,
        session_id: &str,
        message_id: &str,
        text: &str,
        selection: &carapana_protocol::Selection,
        expected_sequence: i64,
        now_ms: i64,
    ) -> Result<PersistedSession, SessionStoreError> {
        session_store::edit_queued_message(
            self,
            session_id,
            message_id,
            text,
            selection,
            expected_sequence,
            now_ms,
        )
    }

    pub fn observe_workspace_file(
        &mut self,
        session_id: &str,
        relative_path: impl AsRef<Path>,
        now_ms: i64,
    ) -> Result<PersistedSession, SessionStoreError> {
        session_store::observe_workspace_file(self, session_id, relative_path, now_ms)
    }

    pub fn observe_workspace_file_with_hash(
        &mut self,
        session_id: &str,
        relative_path: impl AsRef<Path>,
        now_ms: i64,
    ) -> Result<PersistedSession, SessionStoreError> {
        session_store::observe_workspace_file_with_hash(self, session_id, relative_path, now_ms)
    }

    pub fn validate_workspace_files(&self, session_id: &str) -> Result<(), SessionStoreError> {
        session_store::validate_workspace_files(self, session_id)
    }

    pub fn review_workspace_files(
        &self,
        session_id: &str,
    ) -> Result<WorkspaceValidationReport, SessionStoreError> {
        session_store::review_workspace_files(self, session_id)
    }

    pub fn acknowledge_recovery_path(
        &mut self,
        session_id: &str,
        relative_path: impl AsRef<Path>,
        now_ms: i64,
    ) -> Result<WorkspaceFileValidation, SessionStoreError> {
        session_store::acknowledge_recovery_path(self, session_id, relative_path, now_ms)
    }

    pub fn resume_recovered_session(
        &mut self,
        session_id: &str,
        now_ms: i64,
    ) -> Result<PersistedSession, SessionStoreError> {
        session_store::resume_recovered_session(self, session_id, now_ms)
    }

    /// Load from the snapshot, falling back to replaying the event log if needed.
    pub fn load_session(&self, session_id: &str) -> Result<PersistedSession, SessionStoreError> {
        session_store::load_session(self, session_id)
    }

    /// Return the durable event history in sequence order.
    pub fn session_events(
        &self,
        session_id: &str,
    ) -> Result<Vec<StoredSessionEvent>, SessionStoreError> {
        session_store::session_events(self, session_id)
    }

    /// Return a bounded contiguous event page after the caller's inclusive cursor.
    pub fn session_events_after(
        &mut self,
        session_id: &str,
        after_sequence: i64,
        limit: u16,
    ) -> Result<(Vec<StoredSessionEventRecord>, i64, bool), SessionStoreError> {
        session_store::session_events_after(self, session_id, after_sequence, limit)
    }

    /// Replay the historical prefix to bind outcome pauses to the active message at that point.
    pub fn session_events_after_with_pause_context(
        &mut self,
        session_id: &str,
        after_sequence: i64,
        limit: u16,
    ) -> Result<(Vec<PauseContextEventRecord>, i64, bool), SessionStoreError> {
        session_store::session_events_after_with_pause_context(
            self,
            session_id,
            after_sequence,
            limit,
        )
    }

    pub fn list_sessions(&mut self) -> Result<Vec<PersistedSession>, SessionStoreError> {
        session_store::list_sessions(self, false)
    }

    pub fn active_sessions(&mut self) -> Result<Vec<PersistedSession>, SessionStoreError> {
        session_store::list_sessions(self, true)
    }

    /// Rebuild a session snapshot from its immutable event history.
    pub fn rebuild_snapshot(
        &mut self,
        session_id: &str,
    ) -> Result<PersistedSession, SessionStoreError> {
        session_store::rebuild_snapshot(self, session_id)
    }

    /// Explicitly move the oldest queued message into active state without executing it.
    pub fn start_next_message(
        &mut self,
        session_id: &str,
        now_ms: i64,
    ) -> Result<Option<PersistedSession>, SessionStoreError> {
        session_store::start_next_message(self, session_id, now_ms)
    }

    /// Pause the active session while preserving its active message and remaining queue.
    pub fn pause_session(
        &mut self,
        session_id: &str,
        now_ms: i64,
    ) -> Result<PersistedSession, SessionStoreError> {
        session_store::pause_session(self, session_id, now_ms)
    }

    /// Record explicit completion of the active message; this does not start the next one.
    pub fn complete_active_message(
        &mut self,
        session_id: &str,
        outcome: carapana_protocol::Outcome,
        now_ms: i64,
    ) -> Result<PersistedSession, SessionStoreError> {
        session_store::complete_active_message(self, session_id, outcome, now_ms)
    }

    pub fn hibernate_session(
        &mut self,
        session_id: &str,
        now_ms: i64,
    ) -> Result<PersistedSession, SessionStoreError> {
        session_store::hibernate_session(self, session_id, now_ms)
    }

    pub fn wake_hibernated_session(
        &mut self,
        session_id: &str,
        now_ms: i64,
    ) -> Result<PersistedSession, SessionStoreError> {
        session_store::wake_hibernated_session(self, session_id, now_ms)
    }

    /// Recover all active sessions into a paused state. No work is resumed or repeated.
    pub fn recover_active_sessions(
        &mut self,
        now_ms: i64,
    ) -> Result<Vec<PersistedSession>, SessionStoreError> {
        session_store::recover_active_sessions(self, now_ms)
    }
}

impl Database {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, MigrationError> {
        let connection = Connection::open(path)?;
        connection.busy_timeout(Duration::from_secs(5))?;
        connection.pragma_update(None, "foreign_keys", "ON")?;
        let version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
        if version != 0 && !(1..=SCHEMA_VERSION).contains(&version) {
            return Err(MigrationError::UnsupportedSchemaVersion(version));
        }
        connection.pragma_update(None, "journal_mode", "WAL")?;
        connection.pragma_update(None, "synchronous", "FULL")?;

        let mut database = Self { connection };
        database.migrate()?;
        Ok(database)
    }

    pub fn schema_version(&self) -> Result<i64, MigrationError> {
        self.connection
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .map_err(MigrationError::from)
    }

    fn migrate(&mut self) -> Result<(), MigrationError> {
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let version: i64 =
            transaction.pragma_query_value(None, "user_version", |row| row.get(0))?;

        match version {
            0 => {
                transaction.execute_batch(INITIAL_SCHEMA)?;
                transaction.execute_batch(ARTIFACT_SCHEMA)?;
                transaction.execute_batch(preparation_admission::SCHEMA)?;
                transaction.execute_batch(preparation_admission::RECOVERY_SCHEMA)?;
                transaction.execute_batch(preparation_admission::queue::SCHEMA)?;
                transaction.pragma_update(None, "user_version", SCHEMA_VERSION)?;
            }
            1..=7 => {
                transaction.execute_batch(ARTIFACT_SCHEMA)?;
                transaction.execute_batch(preparation_admission::SCHEMA)?;
                transaction.execute_batch(preparation_admission::RECOVERY_SCHEMA)?;
                transaction.execute_batch(preparation_admission::queue::SCHEMA)?;
                transaction.pragma_update(None, "user_version", SCHEMA_VERSION)?;
            }
            8 => {
                transaction.execute_batch(preparation_admission::MIGRATE_V8)?;
                transaction.execute_batch(preparation_admission::MIGRATE_INTENT)?;
                transaction.execute_batch(preparation_admission::RECOVERY_SCHEMA)?;
                transaction.execute_batch(preparation_admission::queue::SCHEMA)?;
                transaction.pragma_update(None, "user_version", SCHEMA_VERSION)?;
            }
            9 => {
                transaction.execute_batch(preparation_admission::MIGRATE_INTENT)?;
                transaction.execute_batch(preparation_admission::RECOVERY_SCHEMA)?;
                transaction.execute_batch(preparation_admission::queue::SCHEMA)?;
                transaction.pragma_update(None, "user_version", SCHEMA_VERSION)?;
            }
            10 => {
                transaction.execute_batch(preparation_admission::MIGRATE_INTENT)?;
                transaction.execute_batch(preparation_admission::queue::SCHEMA)?;
                transaction.pragma_update(None, "user_version", SCHEMA_VERSION)?;
            }
            11 => {
                transaction.execute_batch(preparation_admission::MIGRATE_INTENT)?;
                transaction.pragma_update(None, "user_version", SCHEMA_VERSION)?;
            }
            12..=16 => {
                transaction.pragma_update(None, "user_version", SCHEMA_VERSION)?;
            }
            SCHEMA_VERSION => {}
            other => return Err(MigrationError::UnsupportedSchemaVersion(other)),
        }

        transaction.execute_batch(SESSION_QUEUE_INDEXES)?;

        transaction.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Database, MigrationError, SCHEMA_VERSION, StoredSessionEvent, StoredSessionStatus,
    };
    use rusqlite::Connection;
    use std::{fs, path::PathBuf, time::SystemTime};

    struct TestDatabase(PathBuf);

    impl TestDatabase {
        fn new() -> Self {
            let nonce = SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            Self(
                std::fs::canonicalize(std::env::temp_dir())
                    .unwrap()
                    .join(format!("carapana-storage-{nonce}.sqlite3")),
            )
        }
    }

    impl Drop for TestDatabase {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.0);
            let _ = fs::remove_file(self.0.with_extension("sqlite3-wal"));
            let _ = fs::remove_file(self.0.with_extension("sqlite3-shm"));
        }
    }

    #[test]
    fn should_migrate_and_reopen_a_real_sqlite_file_idempotently() {
        let path = TestDatabase::new();
        {
            let database = Database::open(&path.0).unwrap();
            assert_eq!(database.schema_version().unwrap(), SCHEMA_VERSION);
        }

        let database = Database::open(&path.0).unwrap();
        assert_eq!(database.schema_version().unwrap(), SCHEMA_VERSION);
        let tables: i64 = database
            .connection
            .query_row(
                "SELECT count(*) FROM sqlite_master WHERE type = 'table' AND name IN ('sessions', 'session_events', 'session_snapshots')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(tables, 3);

        database
            .connection
            .execute(
                "INSERT INTO sessions (session_id, state, created_at_ms, updated_at_ms) VALUES ('session-test', 'paused', 1, 1)",
                [],
            )
            .unwrap();
        assert!(database
            .connection
            .execute(
                "INSERT INTO session_events (session_id, sequence, event_type, payload_json, occurred_at_ms) VALUES ('session-test', 1, 'queued', '{not-json}', 2)",
                [],
            )
            .is_err());

        let journal_mode: String = database
            .connection
            .pragma_query_value(None, "journal_mode", |row| row.get(0))
            .unwrap();
        assert_eq!(journal_mode, "wal");
    }

    #[test]
    fn version_twelve_session_history_is_preserved_when_upgrading_for_pause_reason() {
        let path = TestDatabase::new();
        let original;
        {
            let mut database = Database::open(&path.0).unwrap();
            original = database.create_session("legacy-session", 10).unwrap();
            database
                .connection
                .pragma_update(None, "user_version", 12)
                .unwrap();
        }
        let mut database = Database::open(&path.0).unwrap();
        assert_eq!(database.schema_version().unwrap(), SCHEMA_VERSION);
        assert_eq!(database.load_session("legacy-session").unwrap(), original);
        assert_eq!(
            database.rebuild_snapshot("legacy-session").unwrap(),
            original
        );
        assert_eq!(
            database
                .load_session("legacy-session")
                .unwrap()
                .pause_reason,
            None
        );
    }

    #[test]
    fn version_thirteen_upgrade_builds_queue_indexes_without_changing_history() {
        let path = TestDatabase::new();
        let original;
        {
            let mut database = Database::open(&path.0).unwrap();
            original = database.create_session("legacy-session", 10).unwrap();
            database.connection.execute_batch("DROP INDEX session_events_queued_sequence; DROP INDEX session_events_started_message;").unwrap();
            database
                .connection
                .pragma_update(None, "user_version", 13)
                .unwrap();
        }
        let mut database = Database::open(&path.0).unwrap();
        assert_eq!(database.schema_version().unwrap(), SCHEMA_VERSION);
        assert_eq!(database.load_session("legacy-session").unwrap(), original);
        assert_eq!(
            database.rebuild_snapshot("legacy-session").unwrap(),
            original
        );
        let indexes: i64 = database.connection.query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' AND name IN ('session_events_queued_sequence', 'session_events_started_message')",
            [], |row| row.get(0),
        ).unwrap();
        assert_eq!(indexes, 2);
    }

    #[test]
    fn version_fourteen_catalog_upgrades_without_changing_session() {
        let path = TestDatabase::new();
        let expected;
        {
            let mut database = Database::open(&path.0).unwrap();
            expected = database.create_session("legacy-session", 10).unwrap();
            database
                .connection
                .pragma_update(None, "user_version", 14)
                .unwrap();
        }
        let mut database = Database::open(&path.0).unwrap();
        assert_eq!(database.schema_version().unwrap(), SCHEMA_VERSION);
        assert_eq!(database.load_session("legacy-session").unwrap(), expected);
        assert_eq!(
            database.rebuild_snapshot("legacy-session").unwrap(),
            expected
        );
    }

    #[test]
    fn version_fifteen_catalog_upgrades_without_changing_session() {
        let path = TestDatabase::new();
        let expected;
        {
            let mut db = Database::open(&path.0).unwrap();
            expected = db.create_session("legacy-session", 10).unwrap();
            db.connection
                .pragma_update(None, "user_version", 15)
                .unwrap();
        }
        let mut db = Database::open(&path.0).unwrap();
        assert_eq!(db.schema_version().unwrap(), SCHEMA_VERSION);
        assert_eq!(db.load_session("legacy-session").unwrap(), expected);
        assert_eq!(db.rebuild_snapshot("legacy-session").unwrap(), expected);
    }

    #[test]
    fn version_sixteen_catalog_upgrades_without_changing_session() {
        let path = TestDatabase::new();
        let expected;
        {
            let mut db = Database::open(&path.0).unwrap();
            expected = db.create_session("legacy-session", 10).unwrap();
            db.connection
                .pragma_update(None, "user_version", 16)
                .unwrap();
        }
        let mut db = Database::open(&path.0).unwrap();
        assert_eq!(db.schema_version().unwrap(), 17);
        assert_eq!(db.load_session("legacy-session").unwrap(), expected);
        assert_eq!(db.rebuild_snapshot("legacy-session").unwrap(), expected);
    }

    #[test]
    fn should_migrate_version_one_sessions_without_losing_their_event_history() {
        let path = TestDatabase::new();
        {
            let mut database = Database::open(&path.0).unwrap();
            database.create_session("legacy-session", 10).unwrap();
            database
                .connection
                .execute(
                    "UPDATE session_snapshots SET state_json = json_remove(state_json, '$.workspace') WHERE session_id = ?1",
                    ["legacy-session"],
                )
                .unwrap();
            database
                .connection
                .execute(
                    "UPDATE session_events SET payload_json = json_remove(payload_json, '$.workspace') WHERE session_id = ?1 AND event_type = 'created'",
                    ["legacy-session"],
                )
                .unwrap();
            database
                .connection
                .pragma_update(None, "user_version", 1)
                .unwrap();
        }

        let mut database = Database::open(&path.0).unwrap();
        assert_eq!(database.schema_version().unwrap(), SCHEMA_VERSION);
        let session = database.load_session("legacy-session").unwrap();
        assert!(session.workspace.is_none());
        assert_eq!(session.event_sequence, 1);
        assert_eq!(
            database.session_events("legacy-session").unwrap(),
            vec![StoredSessionEvent::Created {
                session_id: "legacy-session".into(),
                workspace: None,
            }]
        );
        let rebuilt = database.rebuild_snapshot("legacy-session").unwrap();
        assert!(rebuilt.workspace.is_none());
    }

    #[test]
    fn should_migrate_version_three_sessions_before_hash_metadata_is_read() {
        let path = TestDatabase::new();
        {
            let mut database = Database::open(&path.0).unwrap();
            database.create_session("legacy-session", 10).unwrap();
            database
                .connection
                .pragma_update(None, "user_version", 3)
                .unwrap();
        }

        let database = Database::open(&path.0).unwrap();
        assert_eq!(database.schema_version().unwrap(), SCHEMA_VERSION);
        assert_eq!(
            database
                .load_session("legacy-session")
                .unwrap()
                .event_sequence,
            1
        );
    }

    #[test]
    fn should_migrate_version_four_before_hibernation_events_are_written() {
        let path = TestDatabase::new();
        {
            let mut database = Database::open(&path.0).unwrap();
            database.create_session("legacy-session", 10).unwrap();
            database
                .connection
                .pragma_update(None, "user_version", 4)
                .unwrap();
        }

        let database = Database::open(&path.0).unwrap();
        assert_eq!(database.schema_version().unwrap(), SCHEMA_VERSION);
        let session = database.load_session("legacy-session").unwrap();
        assert_eq!(session.status, StoredSessionStatus::Paused);
        assert_eq!(session.event_sequence, 1);
    }

    #[test]
    fn should_refuse_a_newer_schema_without_mutating_it() {
        let path = TestDatabase::new();
        Connection::open(&path.0)
            .unwrap()
            .pragma_update(None, "user_version", SCHEMA_VERSION + 1)
            .unwrap();

        assert!(matches!(
            Database::open(&path.0),
            Err(MigrationError::UnsupportedSchemaVersion(version)) if version == SCHEMA_VERSION + 1
        ));
        let version: i64 = Connection::open(&path.0)
            .unwrap()
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION + 1);
        let journal_mode: String = Connection::open(&path.0)
            .unwrap()
            .pragma_query_value(None, "journal_mode", |row| row.get(0))
            .unwrap();
        assert_eq!(journal_mode, "delete");
    }
}
