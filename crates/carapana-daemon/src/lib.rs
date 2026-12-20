//! Safe startup orchestration for the future local daemon.
//!
//! This crate provides local session inspection/attachment IPC, but no provider or tool runner.

#[cfg(unix)]
mod ipc;
#[cfg(unix)]
mod process;
pub mod process_output;

use std::{
    collections::HashMap,
    error::Error,
    fmt,
    path::Path,
    sync::atomic::{AtomicU64, Ordering},
};

#[cfg(unix)]
use std::sync::atomic::AtomicBool;

use std::time::{SystemTime, UNIX_EPOCH};

use carapana_protocol::{
    AttentionItem, AttentionReason, DaemonErrorCode, DaemonRequest, DaemonResponse,
    DaemonSessionEvent, Envelope, MAX_QUEUED_MESSAGE_BYTES, MAX_SELECTION_FIELD_BYTES,
    MAX_WORKSPACE_PATH_BYTES, MessageOrigin, QueuedMessage, Selection, SessionEventBatch,
    SessionEventRecord, SessionSnapshot, SessionStatus, SessionSummary, WorkspaceFileReview,
    WorkspaceFileReviewItem, WorkspaceFileReviewStatus,
};
use carapana_storage::{
    MigrationError, PersistedSession, SessionRegistry, SessionStoreError, StoredSessionEvent,
    StoredSessionStatus, UserDatabaseError, WorkspaceFileValidationStatus, WorkspaceMetadata,
};

// Leaves more than 4 KiB for the fixed response envelope within the 64 KiB IPC frame.
const IDENTITY_PAGE_JSON_BUDGET: usize = 60 * 1024;

struct BoundedJsonCounter {
    bytes: usize,
    limit: usize,
}

impl std::io::Write for BoundedJsonCounter {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let Some(total) = self.bytes.checked_add(bytes.len()) else {
            return Err(std::io::Error::other("identity page budget exceeded"));
        };
        if total > self.limit {
            return Err(std::io::Error::other("identity page budget exceeded"));
        }
        self.bytes = total;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[cfg(unix)]
pub use ipc::{
    IpcAttachment, IpcError, IpcServer, QueueIdentitiesRead, QueueIdentitiesReadError,
    QueueItemRead, QueueItemReadError, read_queue_identities_page, read_queue_item,
    request as ipc_request,
};
#[cfg(target_os = "linux")]
pub use process::{AdmittedSandboxError, AdmittedSandboxProposal, SandboxPreparationSpec};
#[cfg(unix)]
pub use process::{
    CapturedProcessEnd, OwnedProcessInfo, OwnedProcessOutput, ProcessCaptureSettings, ProcessError,
    ProcessShutdownPolicy, ProcessSpec, ProcessSupervisor, run_process_host,
};
#[cfg(target_os = "linux")]
pub use process::{
    SandboxExecutionError, SandboxExecutionLimits, SandboxExecutionProposal, SandboxExecutionScope,
};

static GENERATED_ID_SEQUENCE: AtomicU64 = AtomicU64::new(0);

#[derive(Debug)]
pub enum DaemonStartupError {
    Migration(MigrationError),
    SessionStore(SessionStoreError),
    UserDatabase(UserDatabaseError),
}

impl fmt::Display for DaemonStartupError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Migration(error) => write!(formatter, "daemon storage could not open: {error}"),
            Self::SessionStore(error) => {
                write!(formatter, "daemon session recovery failed: {error}")
            }
            Self::UserDatabase(error) => write!(formatter, "daemon user database failed: {error}"),
        }
    }
}

impl Error for DaemonStartupError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Migration(error) => Some(error),
            Self::SessionStore(error) => Some(error),
            Self::UserDatabase(error) => Some(error),
        }
    }
}

/// Session storage after startup recovery has completed.
///
/// The registry is not exposed until all previously active sessions have been
/// converted to paused recovery state. Uncertain work is preserved, not resumed.
pub struct DaemonRuntime {
    registry: SessionRegistry,
    startup_recovered: Vec<PersistedSession>,
    attached_clients: HashMap<String, u64>,
    /// Per-session share allowance. It is not stored, so a restart asks again.
    share_consent: HashMap<String, carapana_core::provider_turn::SessionShareConsent>,
    /// Model list used to resolve an assessment. It is not stored and never starts a request.
    provider_catalog: carapana_core::provider::ProviderCatalog,
}

impl DaemonRuntime {
    /// Open the secured per-user database, recover interrupted sessions, then return.
    pub fn open_user(now_ms: i64) -> Result<Self, DaemonStartupError> {
        let registry = SessionRegistry::open_user()?;
        Self::recover(registry, now_ms)
    }

    /// Open a caller-selected database; primarily useful for tests and explicit embedding.
    pub fn open(path: impl AsRef<Path>, now_ms: i64) -> Result<Self, DaemonStartupError> {
        let registry = SessionRegistry::open(path)?;
        Self::recover(registry, now_ms)
    }

    /// Sessions transitioned to paused state during this process's startup.
    pub fn startup_recovered(&self) -> &[PersistedSession] {
        &self.startup_recovered
    }

    /// List sessions after startup recovery has completed.
    pub fn sessions(&mut self) -> Result<Vec<PersistedSession>, SessionStoreError> {
        self.registry.list()
    }

    /// Handle a one-shot request. Attach/detach are handled by persistent IPC connections.
    /// Session mutations run only while the connection desk still holds its approval.
    /// A direct call skips that desk and changes nothing. That refusal is not a click,
    /// and a same-user peer still approves its own connection.
    pub fn handle(&mut self, request: Envelope<DaemonRequest>) -> Envelope<DaemonResponse> {
        #[cfg(unix)]
        if ipc::request_requires_local_control(&request.payload) && !ipc::local_control_is_active()
        {
            return Envelope::new(DaemonResponse::Error {
                code: DaemonErrorCode::UnauthenticatedOrigin,
            });
        }
        let response = match request.payload {
            DaemonRequest::QueueTimeline {
                session_id,
                after_sequence,
            } => {
                match self
                    .registry
                    .session_events_after(&session_id, after_sequence, 16)
                {
                    Ok((records, next_sequence, has_more)) => {
                        let events = records
                            .into_iter()
                            .map(|record| carapana_protocol::QueueTimelineEntry {
                                sequence: record.sequence,
                                occurred_at_ms: record.occurred_at_ms,
                                event_type: record.event.event_type().to_owned(),
                            })
                            .collect();
                        DaemonResponse::QueueTimeline {
                            batch: carapana_protocol::QueueTimelineBatch {
                                events,
                                next_sequence,
                                has_more,
                            },
                        }
                    }
                    Err(SessionStoreError::SessionNotFound) => DaemonResponse::Error {
                        code: DaemonErrorCode::SessionNotFound,
                    },
                    Err(SessionStoreError::InvalidEventCursor) => DaemonResponse::Error {
                        code: DaemonErrorCode::InvalidEventCursor,
                    },
                    Err(_) => DaemonResponse::Error {
                        code: DaemonErrorCode::StorageUnavailable,
                    },
                }
            }
            DaemonRequest::QueueIdentitiesPage {
                session_id,
                index,
                expected_sequence,
                limit,
            } => {
                use carapana_protocol::QueueIdentitiesPageResult as Page;
                let result = usize::try_from(index)
                    .map_err(|_| SessionStoreError::InvalidEventCursor)
                    .and_then(|start| {
                        self.registry.queue_identities_at(
                            &session_id,
                            start,
                            expected_sequence,
                            usize::from(limit),
                        )
                    });
                match result {
                    Ok((event_sequence, ids, mut has_more)) => {
                        let mut bounded = Vec::new();
                        let mut used = 0usize;
                        for id in ids {
                            let mut counter = BoundedJsonCounter {
                                bytes: 0,
                                limit: IDENTITY_PAGE_JSON_BUDGET
                                    .saturating_sub(used)
                                    .saturating_sub(1),
                            };
                            if serde_json::to_writer(&mut counter, &id).is_err() {
                                if bounded.is_empty() {
                                    return Envelope::new(DaemonResponse::QueueIdentitiesPage {
                                        result: Page::IdentityTooLarge,
                                    });
                                }
                                has_more = true;
                                break;
                            }
                            used += counter.bytes + 1;
                            bounded.push(id);
                        }
                        DaemonResponse::QueueIdentitiesPage {
                            result: Page::Page {
                                event_sequence,
                                index,
                                message_ids: bounded,
                                has_more,
                            },
                        }
                    }
                    Err(SessionStoreError::QueueVersionConflict) => {
                        DaemonResponse::QueueIdentitiesPage {
                            result: Page::Conflict,
                        }
                    }
                    Err(SessionStoreError::InvalidEventCursor) => {
                        DaemonResponse::QueueIdentitiesPage {
                            result: Page::InvalidCursor,
                        }
                    }
                    Err(SessionStoreError::SessionNotFound) => DaemonResponse::Error {
                        code: DaemonErrorCode::SessionNotFound,
                    },
                    Err(_) => DaemonResponse::Error {
                        code: DaemonErrorCode::StorageUnavailable,
                    },
                }
            }
            DaemonRequest::QueueHeadIdentity { session_id } => {
                use carapana_protocol::QueueItemIdentityResult as Identity;
                match self.registry.queue_item_at(&session_id, 0, None) {
                    Ok((event_sequence, Some(item), has_more)) => {
                        DaemonResponse::QueueItemIdentity {
                            result: Identity::Found {
                                event_sequence,
                                index: 0,
                                message_id: item.id,
                                has_more,
                            },
                        }
                    }
                    Ok((event_sequence, None, false)) => DaemonResponse::QueueItemIdentity {
                        result: Identity::Empty { event_sequence },
                    },
                    Ok(_) => DaemonResponse::Error {
                        code: DaemonErrorCode::StorageUnavailable,
                    },
                    Err(SessionStoreError::SessionNotFound) => DaemonResponse::Error {
                        code: DaemonErrorCode::SessionNotFound,
                    },
                    Err(_) => DaemonResponse::Error {
                        code: DaemonErrorCode::StorageUnavailable,
                    },
                }
            }
            DaemonRequest::QueueItemIdentity {
                session_id,
                index,
                expected_sequence,
            } => {
                use carapana_protocol::QueueItemIdentityResult as Identity;
                let result = usize::try_from(index)
                    .map_err(|_| SessionStoreError::InvalidEventCursor)
                    .and_then(|index| {
                        self.registry
                            .queue_item_at(&session_id, index, Some(expected_sequence))
                    });
                match result {
                    Ok((event_sequence, Some(item), has_more)) => {
                        DaemonResponse::QueueItemIdentity {
                            result: Identity::Found {
                                event_sequence,
                                index,
                                message_id: item.id,
                                has_more,
                            },
                        }
                    }
                    Ok(_) | Err(SessionStoreError::InvalidEventCursor) => {
                        DaemonResponse::QueueItemIdentity {
                            result: Identity::InvalidCursor,
                        }
                    }
                    Err(SessionStoreError::QueueVersionConflict) => {
                        DaemonResponse::QueueItemIdentity {
                            result: Identity::Conflict,
                        }
                    }
                    Err(SessionStoreError::SessionNotFound) => DaemonResponse::Error {
                        code: DaemonErrorCode::SessionNotFound,
                    },
                    Err(_) => DaemonResponse::Error {
                        code: DaemonErrorCode::StorageUnavailable,
                    },
                }
            }
            DaemonRequest::QueueItemFragment {
                session_id,
                index,
                offset,
                expected_sequence,
            } => {
                use carapana_protocol::QueueItemFragmentResult as Fragment;
                let result = if offset > 0 && expected_sequence.is_none() {
                    Err(SessionStoreError::InvalidEventCursor)
                } else {
                    usize::try_from(index)
                        .map_err(|_| SessionStoreError::InvalidEventCursor)
                        .and_then(|index| {
                            self.registry
                                .queue_item_at(&session_id, index, expected_sequence)
                        })
                };
                match result {
                    Ok((event_sequence, Some(item), has_more_items)) => {
                        match serde_json::to_vec(&item) {
                            Ok(encoded)
                                if carapana_storage::contains_private_key_pem_marker(&encoded) =>
                            {
                                DaemonResponse::QueueItemFragment {
                                    result: Fragment::ContentRejected,
                                }
                            }
                            Ok(encoded) => {
                                let start = usize::try_from(offset).ok();
                                match start.filter(|start| *start < encoded.len()) {
                                    Some(start) => {
                                        let end = start
                                            .saturating_add(
                                                carapana_protocol::MAX_QUEUE_ITEM_FRAGMENT_BYTES,
                                            )
                                            .min(encoded.len());
                                        DaemonResponse::QueueItemFragment {
                                            result: Fragment::Fragment {
                                                event_sequence,
                                                index,
                                                offset,
                                                total_bytes: encoded.len() as u64,
                                                bytes: encoded[start..end].to_vec(),
                                                has_more_items,
                                            },
                                        }
                                    }
                                    None => DaemonResponse::QueueItemFragment {
                                        result: Fragment::InvalidCursor,
                                    },
                                }
                            }
                            Err(_) => DaemonResponse::Error {
                                code: DaemonErrorCode::StorageUnavailable,
                            },
                        }
                    }
                    Ok((_, None, _)) if offset == 0 => DaemonResponse::QueueItemFragment {
                        result: Fragment::NotQueued,
                    },
                    Ok(_) | Err(SessionStoreError::InvalidEventCursor) => {
                        DaemonResponse::QueueItemFragment {
                            result: Fragment::InvalidCursor,
                        }
                    }
                    Err(SessionStoreError::QueueVersionConflict) => {
                        DaemonResponse::QueueItemFragment {
                            result: Fragment::Conflict,
                        }
                    }
                    Err(SessionStoreError::SessionNotFound) => DaemonResponse::Error {
                        code: DaemonErrorCode::SessionNotFound,
                    },
                    Err(_) => DaemonResponse::Error {
                        code: DaemonErrorCode::StorageUnavailable,
                    },
                }
            }
            DaemonRequest::QueueItemPage {
                session_id,
                index,
                expected_sequence,
            } => {
                use carapana_protocol::QueueItemPageResult;
                let result = usize::try_from(index)
                    .map_err(|_| SessionStoreError::InvalidEventCursor)
                    .and_then(|index| {
                        self.registry
                            .queue_item_at(&session_id, index, expected_sequence)
                    });
                match result {
                    Ok((event_sequence, item, has_more)) => DaemonResponse::QueueItemPage {
                        result: QueueItemPageResult::Page {
                            event_sequence,
                            index,
                            item,
                            has_more,
                        },
                    },
                    Err(SessionStoreError::QueueVersionConflict) => DaemonResponse::QueueItemPage {
                        result: QueueItemPageResult::Conflict,
                    },
                    Err(SessionStoreError::InvalidEventCursor) => DaemonResponse::QueueItemPage {
                        result: QueueItemPageResult::InvalidCursor,
                    },
                    Err(SessionStoreError::SessionNotFound) => DaemonResponse::Error {
                        code: DaemonErrorCode::SessionNotFound,
                    },
                    Err(_) => DaemonResponse::Error {
                        code: DaemonErrorCode::StorageUnavailable,
                    },
                }
            }
            DaemonRequest::ListSessions {} => match self.sessions() {
                Ok(sessions) => DaemonResponse::Sessions {
                    sessions: sessions
                        .into_iter()
                        .map(|session| self.session_summary(session))
                        .collect(),
                },
                Err(_) => DaemonResponse::Error {
                    code: DaemonErrorCode::StorageUnavailable,
                },
            },
            DaemonRequest::CreateSession { workspace_path } => {
                match self.create_session(&workspace_path) {
                    Ok(session_id) => DaemonResponse::SessionCreated { session_id },
                    Err(code) => DaemonResponse::Error { code },
                }
            }
            DaemonRequest::EnqueueMessage {
                session_id,
                text,
                selection,
                origin,
            } => match self.enqueue_message(&session_id, text, selection, origin) {
                Ok(message_id) => DaemonResponse::MessageQueued {
                    session_id,
                    message_id,
                },
                Err(code) => DaemonResponse::Error { code },
            },
            DaemonRequest::RemoveQueuedMessage {
                session_id,
                message_id,
                expected_sequence,
            } => {
                let result = current_time_ms()
                    .map_err(|_| SessionStoreError::InvalidTimestamp)
                    .and_then(|now| {
                        self.registry.remove_queued_message(
                            &session_id,
                            &message_id,
                            expected_sequence,
                            now,
                        )
                    });
                match result {
                    Ok(session) => DaemonResponse::QueueRemoval {
                        result: carapana_protocol::QueueRemovalResult::Removed {
                            event_sequence: session.event_sequence,
                        },
                    },
                    Err(SessionStoreError::QueueVersionConflict) => DaemonResponse::QueueRemoval {
                        result: carapana_protocol::QueueRemovalResult::Conflict,
                    },
                    Err(SessionStoreError::QueuedMessageNotFound) => DaemonResponse::QueueRemoval {
                        result: carapana_protocol::QueueRemovalResult::NotQueued,
                    },
                    Err(SessionStoreError::SessionNotFound) => DaemonResponse::Error {
                        code: DaemonErrorCode::SessionNotFound,
                    },
                    Err(_) => DaemonResponse::Error {
                        code: DaemonErrorCode::StorageUnavailable,
                    },
                }
            }
            DaemonRequest::EditQueuedMessage {
                session_id,
                message_id,
                text,
                selection,
                expected_sequence,
            } => {
                use carapana_protocol::QueueEditResult;
                let result = current_time_ms()
                    .map_err(|_| SessionStoreError::InvalidTimestamp)
                    .and_then(|now| {
                        self.registry.edit_queued_message(
                            &session_id,
                            &message_id,
                            &text,
                            &selection,
                            expected_sequence,
                            now,
                        )
                    });
                match result {
                    Ok(session) => DaemonResponse::QueueEdit {
                        result: QueueEditResult::Edited {
                            event_sequence: session.event_sequence,
                        },
                    },
                    Err(SessionStoreError::QueueVersionConflict) => DaemonResponse::QueueEdit {
                        result: QueueEditResult::Conflict,
                    },
                    Err(SessionStoreError::QueuedMessageNotFound) => DaemonResponse::QueueEdit {
                        result: QueueEditResult::NotQueued,
                    },
                    Err(SessionStoreError::InvalidTransition) => DaemonResponse::QueueEdit {
                        result: QueueEditResult::NoChange,
                    },
                    Err(
                        SessionStoreError::InvalidMessageId
                        | SessionStoreError::InvalidMessageContent
                        | SessionStoreError::SensitiveMessage,
                    ) => DaemonResponse::QueueEdit {
                        result: QueueEditResult::InvalidRequest,
                    },
                    Err(SessionStoreError::SessionNotFound) => DaemonResponse::Error {
                        code: DaemonErrorCode::SessionNotFound,
                    },
                    Err(_) => DaemonResponse::Error {
                        code: DaemonErrorCode::StorageUnavailable,
                    },
                }
            }
            DaemonRequest::MoveQueuedMessage {
                session_id,
                message_id,
                before_message_id,
                expected_sequence,
            } => {
                use carapana_protocol::QueueMoveResult;
                let result = current_time_ms()
                    .map_err(|_| SessionStoreError::InvalidTimestamp)
                    .and_then(|now| {
                        self.registry.move_queued_message(
                            &session_id,
                            &message_id,
                            before_message_id.as_deref(),
                            expected_sequence,
                            now,
                        )
                    });
                match result {
                    Ok(session) => DaemonResponse::QueueMove {
                        result: QueueMoveResult::Moved {
                            event_sequence: session.event_sequence,
                        },
                    },
                    Err(SessionStoreError::QueueVersionConflict) => DaemonResponse::QueueMove {
                        result: QueueMoveResult::Conflict,
                    },
                    Err(SessionStoreError::QueuedMessageNotFound) => DaemonResponse::QueueMove {
                        result: QueueMoveResult::NotQueued,
                    },
                    Err(SessionStoreError::InvalidTransition) => DaemonResponse::QueueMove {
                        result: QueueMoveResult::NoChange,
                    },
                    Err(SessionStoreError::InvalidMessageId) => DaemonResponse::QueueMove {
                        result: QueueMoveResult::InvalidRequest,
                    },
                    Err(SessionStoreError::SessionNotFound) => DaemonResponse::Error {
                        code: DaemonErrorCode::SessionNotFound,
                    },
                    Err(_) => DaemonResponse::Error {
                        code: DaemonErrorCode::StorageUnavailable,
                    },
                }
            }
            DaemonRequest::HibernateSession { session_id } => {
                match self.hibernate_session(&session_id) {
                    Ok(()) => DaemonResponse::SessionHibernated { session_id },
                    Err(code) => DaemonResponse::Error { code },
                }
            }
            DaemonRequest::WakeSession { session_id } => match self.wake_session(&session_id) {
                Ok(()) => DaemonResponse::SessionWoken { session_id },
                Err(code) => DaemonResponse::Error { code },
            },
            DaemonRequest::ListAttention {} => match self.attention_queue() {
                Ok(items) => DaemonResponse::Attention { items },
                Err(_) => DaemonResponse::Error {
                    code: DaemonErrorCode::StorageUnavailable,
                },
            },
            DaemonRequest::ListAttentionExtended {} => match self.extended_attention_queue() {
                Ok(items) => DaemonResponse::Attention { items },
                Err(_) => DaemonResponse::Error {
                    code: DaemonErrorCode::StorageUnavailable,
                },
            },
            DaemonRequest::ReviewWorkspace { session_id } => {
                match self.review_workspace(&session_id) {
                    Ok(review) => DaemonResponse::WorkspaceReview { review },
                    Err(SessionStoreError::SessionNotFound) => DaemonResponse::Error {
                        code: DaemonErrorCode::SessionNotFound,
                    },
                    Err(_) => DaemonResponse::Error {
                        code: DaemonErrorCode::WorkspaceReviewUnavailable,
                    },
                }
            }
            DaemonRequest::InspectPauseReason { session_id } => {
                match self.registry.get(&session_id) {
                    Ok(session) => DaemonResponse::PauseReason {
                        event_sequence: session.event_sequence,
                        reason: session.pause_reason,
                    },
                    Err(SessionStoreError::SessionNotFound) => DaemonResponse::Error {
                        code: DaemonErrorCode::SessionNotFound,
                    },
                    Err(_) => DaemonResponse::Error {
                        code: DaemonErrorCode::StorageUnavailable,
                    },
                }
            }
            DaemonRequest::AcknowledgeRecoveryPath { session_id, path } => {
                match self.acknowledge_recovery_path(&session_id, &path) {
                    Ok((path, status)) => DaemonResponse::RecoveryPathAcknowledged { path, status },
                    Err(code) => DaemonResponse::Error { code },
                }
            }
            DaemonRequest::ResumeRecovered { session_id } => {
                match self.resume_recovered_session(&session_id) {
                    Ok(()) => DaemonResponse::RecoveryResumed { session_id },
                    Err(code) => DaemonResponse::Error { code },
                }
            }
            DaemonRequest::ConfirmProviderShare {
                session_id,
                provider,
            } => match self.confirm_provider_share(&session_id, &provider) {
                Ok(()) => DaemonResponse::ProviderShareUpdated { session_id },
                Err(code) => DaemonResponse::Error { code },
            },
            DaemonRequest::RevokeProviderShare {
                session_id,
                provider,
            } => match self.revoke_provider_share(&session_id, &provider) {
                Ok(()) => DaemonResponse::ProviderShareUpdated { session_id },
                Err(code) => DaemonResponse::Error { code },
            },
            DaemonRequest::AssessQueuedTurn {
                session_id,
                message_id,
            } => match self.decide_queued_turn(
                &session_id,
                &message_id,
                Some(&self.provider_catalog),
            ) {
                Ok(status) => DaemonResponse::QueuedTurnAssessment { status },
                Err(code) => DaemonResponse::Error { code },
            },
            DaemonRequest::InstallChatGptCatalog { models } => {
                match self.install_chatgpt_catalog(&models) {
                    Ok(model_count) => DaemonResponse::ChatGptCatalogInstalled { model_count },
                    Err(code) => DaemonResponse::Error { code },
                }
            }
            DaemonRequest::Attach { .. } | DaemonRequest::Detach {} => DaemonResponse::Error {
                code: DaemonErrorCode::ConnectionRequired,
            },
            DaemonRequest::EventsAfter { .. }
            | DaemonRequest::EventsAfterWithQueueChanges { .. }
            | DaemonRequest::EventsAfterWithQueueMoves { .. }
            | DaemonRequest::EventsAfterWithQueueEdits { .. }
            | DaemonRequest::EventsAfterWithPauseOutcomes { .. } => DaemonResponse::Error {
                code: DaemonErrorCode::ConnectionRequired,
            },
        };
        Envelope::new(response)
    }

    fn create_session(&mut self, workspace_path: &str) -> Result<String, DaemonErrorCode> {
        if workspace_path.len() > MAX_WORKSPACE_PATH_BYTES {
            return Err(DaemonErrorCode::WorkspaceCreationRejected);
        }
        let workspace = WorkspaceMetadata::capture(workspace_path)
            .map_err(|_| DaemonErrorCode::WorkspaceCreationRejected)?;
        let session_id = generated_id("session")?;
        let now_ms = current_time_ms().map_err(|_| DaemonErrorCode::StorageUnavailable)?;
        self.registry
            .create_with_workspace(&session_id, workspace, now_ms)
            .map_err(|_| DaemonErrorCode::StorageUnavailable)?;
        Ok(session_id)
    }

    fn enqueue_message(
        &mut self,
        session_id: &str,
        text: String,
        selection: Selection,
        origin: MessageOrigin,
    ) -> Result<String, DaemonErrorCode> {
        if text.trim().is_empty()
            || text.len() > MAX_QUEUED_MESSAGE_BYTES
            || !valid_selection_field(&selection.profile)
            || !valid_selection_field(&selection.provider)
            || !valid_selection_field(&selection.model)
            || !valid_selection_field(&selection.variant)
        {
            return Err(DaemonErrorCode::InvalidQueuedMessage);
        }

        let message_id = generated_id("message")?;
        let now_ms = current_time_ms().map_err(|_| DaemonErrorCode::StorageUnavailable)?;
        let message = QueuedMessage {
            id: message_id.clone(),
            text,
            origin: origin.as_str().to_owned(),
            selection,
        };
        self.registry
            .enqueue(session_id, message, now_ms)
            .map_err(|error| match error {
                SessionStoreError::SessionNotFound => DaemonErrorCode::SessionNotFound,
                SessionStoreError::SensitiveMessage => DaemonErrorCode::InvalidQueuedMessage,
                _ => DaemonErrorCode::StorageUnavailable,
            })?;
        Ok(message_id)
    }

    fn hibernate_session(&mut self, session_id: &str) -> Result<(), DaemonErrorCode> {
        let now_ms = current_time_ms().map_err(|_| DaemonErrorCode::StorageUnavailable)?;
        self.registry
            .hibernate(session_id, now_ms)
            .map(|_| ())
            .map_err(|error| match error {
                SessionStoreError::SessionNotFound => DaemonErrorCode::SessionNotFound,
                SessionStoreError::InvalidTransition => DaemonErrorCode::HibernationBlocked,
                _ => DaemonErrorCode::StorageUnavailable,
            })
    }

    fn wake_session(&mut self, session_id: &str) -> Result<(), DaemonErrorCode> {
        let now_ms = current_time_ms().map_err(|_| DaemonErrorCode::StorageUnavailable)?;
        self.registry
            .wake_hibernated(session_id, now_ms)
            .map(|_| ())
            .map_err(|error| match error {
                SessionStoreError::SessionNotFound => DaemonErrorCode::SessionNotFound,
                SessionStoreError::InvalidTransition => DaemonErrorCode::SessionNotHibernated,
                _ => DaemonErrorCode::StorageUnavailable,
            })
    }

    /// Derive a stable attention list from durable recovery state; no separate
    /// acknowledgement or dismiss state can diverge from the session event log.
    pub fn attention_queue(&mut self) -> Result<Vec<AttentionItem>, SessionStoreError> {
        let mut items = self
            .registry
            .list()?
            .into_iter()
            .filter(|session| session.recovery_needs_revalidation || session.active_work_uncertain)
            .map(|session| AttentionItem {
                session_id: session.session_id,
                reason: AttentionReason::RecoveryReview,
                active_work_uncertain: session.active_work_uncertain,
                updated_at_ms: session.updated_at_ms,
                event_sequence: session.event_sequence,
            })
            .collect::<Vec<_>>();
        items.sort_by(|left, right| {
            left.updated_at_ms
                .cmp(&right.updated_at_ms)
                .then_with(|| left.session_id.cmp(&right.session_id))
        });
        Ok(items)
    }

    /// Opt-in extension. The legacy attention query remains recovery-only for v3 clients.
    pub fn extended_attention_queue(&mut self) -> Result<Vec<AttentionItem>, SessionStoreError> {
        let mut items = Vec::new();
        for session in self.registry.list()? {
            let reason = if session.recovery_needs_revalidation || session.active_work_uncertain {
                Some(AttentionReason::RecoveryReview)
            } else {
                match session.pause_reason {
                    Some(carapana_protocol::Outcome::Failure) => Some(AttentionReason::Failure),
                    Some(carapana_protocol::Outcome::ValidationIncomplete) => {
                        Some(AttentionReason::ValidationIncomplete)
                    }
                    Some(carapana_protocol::Outcome::ApprovalPending) => {
                        Some(AttentionReason::ApprovalPending)
                    }
                    Some(carapana_protocol::Outcome::Success) | None => None,
                }
            };
            if let Some(reason) = reason {
                items.push(AttentionItem {
                    session_id: session.session_id,
                    reason,
                    active_work_uncertain: session.active_work_uncertain,
                    updated_at_ms: session.updated_at_ms,
                    event_sequence: session.event_sequence,
                });
            }
        }
        items.sort_by(|left, right| {
            left.updated_at_ms
                .cmp(&right.updated_at_ms)
                .then_with(|| left.session_id.cmp(&right.session_id))
        });
        Ok(items)
    }

    fn review_workspace(&self, session_id: &str) -> Result<WorkspaceFileReview, SessionStoreError> {
        let report = self.registry.review_workspace_files(session_id)?;
        let files = report
            .files
            .into_iter()
            .map(|file| WorkspaceFileReviewItem {
                path: file.relative_path.to_string_lossy().into_owned(),
                status: workspace_review_status(file.status),
            })
            .collect();
        Ok(WorkspaceFileReview { files })
    }

    fn acknowledge_recovery_path(
        &mut self,
        session_id: &str,
        path: &str,
    ) -> Result<(String, WorkspaceFileReviewStatus), DaemonErrorCode> {
        let now_ms = current_time_ms().map_err(|_| DaemonErrorCode::StorageUnavailable)?;
        self.registry
            .acknowledge_recovery_path(session_id, path, now_ms)
            .map(|acknowledgment| {
                (
                    acknowledgment.relative_path.to_string_lossy().into_owned(),
                    workspace_review_status(acknowledgment.status),
                )
            })
            .map_err(map_recovery_error)
    }

    fn resume_recovered_session(&mut self, session_id: &str) -> Result<(), DaemonErrorCode> {
        let now_ms = current_time_ms().map_err(|_| DaemonErrorCode::StorageUnavailable)?;
        self.registry
            .resume_recovered_session(session_id, now_ms)
            .map(|_| ())
            .map_err(map_recovery_error)
    }

    fn events_after(
        &mut self,
        session_id: &str,
        after_sequence: i64,
    ) -> Result<SessionEventBatch, SessionStoreError> {
        const EVENT_PAGE_SIZE: u16 = 16;
        let (records, next_sequence, has_more) =
            self.registry
                .session_events_after(session_id, after_sequence, EVENT_PAGE_SIZE)?;
        // A v3 client cannot represent removal. Fail the page rather than silently omit it.
        if records.iter().any(|record| {
            matches!(
                record.event,
                StoredSessionEvent::MessageRemoved { .. }
                    | StoredSessionEvent::MessageMoved { .. }
                    | StoredSessionEvent::MessageEdited { .. }
            )
        }) {
            return Err(SessionStoreError::InvalidEventHistory);
        }
        let events = records
            .into_iter()
            .filter_map(|record| {
                let event = legacy_session_event(record.event)?;
                Some(SessionEventRecord {
                    sequence: record.sequence,
                    occurred_at_ms: record.occurred_at_ms,
                    event,
                })
            })
            .collect();
        Ok(SessionEventBatch {
            events,
            next_sequence,
            has_more,
        })
    }

    fn events_after_with_queue_changes(
        &mut self,
        session_id: &str,
        after_sequence: i64,
    ) -> Result<carapana_protocol::QueueAwareEventBatch, SessionStoreError> {
        use carapana_protocol::{QueueAwareEvent, QueueAwareEventBatch, QueueAwareEventRecord};
        let (records, next_sequence, has_more) =
            self.registry
                .session_events_after(session_id, after_sequence, 16)?;
        let mut events = Vec::new();
        for record in records {
            let event = match record.event {
                StoredSessionEvent::MessageMoved { .. }
                | StoredSessionEvent::MessageEdited { .. } => {
                    return Err(SessionStoreError::InvalidEventHistory);
                }
                StoredSessionEvent::MessageRemoved { message_id } => {
                    QueueAwareEvent::MessageRemoved { message_id }
                }
                event => match legacy_session_event(event) {
                    Some(event) => QueueAwareEvent::Existing { event },
                    None => continue,
                },
            };
            events.push(QueueAwareEventRecord {
                sequence: record.sequence,
                occurred_at_ms: record.occurred_at_ms,
                event,
            });
        }
        Ok(QueueAwareEventBatch {
            events,
            next_sequence,
            has_more,
        })
    }

    fn events_after_with_queue_moves(
        &mut self,
        session_id: &str,
        after_sequence: i64,
    ) -> Result<carapana_protocol::QueueMoveEventBatch, SessionStoreError> {
        use carapana_protocol::{
            QueueAwareEvent, QueueMoveEvent, QueueMoveEventBatch, QueueMoveEventRecord,
        };
        let (records, next_sequence, has_more) =
            self.registry
                .session_events_after(session_id, after_sequence, 16)?;
        let mut events = Vec::new();
        for record in records {
            let event = match record.event {
                StoredSessionEvent::MessageEdited { .. } => {
                    return Err(SessionStoreError::InvalidEventHistory);
                }
                StoredSessionEvent::MessageMoved {
                    message_id,
                    before_message_id,
                } => QueueMoveEvent::MessageMoved {
                    message_id,
                    before_message_id,
                },
                StoredSessionEvent::MessageRemoved { message_id } => QueueMoveEvent::Existing {
                    event: QueueAwareEvent::MessageRemoved { message_id },
                },
                event => match legacy_session_event(event) {
                    Some(event) => QueueMoveEvent::Existing {
                        event: QueueAwareEvent::Existing { event },
                    },
                    None => continue,
                },
            };
            events.push(QueueMoveEventRecord {
                sequence: record.sequence,
                occurred_at_ms: record.occurred_at_ms,
                event,
            });
        }
        Ok(QueueMoveEventBatch {
            events,
            next_sequence,
            has_more,
        })
    }

    fn events_after_with_queue_edits(
        &mut self,
        session_id: &str,
        after_sequence: i64,
    ) -> Result<carapana_protocol::QueueEditEventBatch, SessionStoreError> {
        use carapana_protocol::{QueueEditEventBatch, QueueEditEventRecord};
        let (records, next_sequence, has_more) =
            self.registry
                .session_events_after(session_id, after_sequence, 16)?;
        let mut events = Vec::new();
        for record in records {
            let Some(event) = queue_edit_event(record.event) else {
                continue;
            };
            events.push(QueueEditEventRecord {
                sequence: record.sequence,
                occurred_at_ms: record.occurred_at_ms,
                event,
            });
        }
        Ok(QueueEditEventBatch {
            events,
            next_sequence,
            has_more,
        })
    }

    fn events_after_with_pause_outcomes(
        &mut self,
        session_id: &str,
        after_sequence: i64,
    ) -> Result<carapana_protocol::PauseOutcomeEventBatch, SessionStoreError> {
        use carapana_protocol::{
            PauseOutcomeEvent, PauseOutcomeEventBatch, PauseOutcomeEventRecord,
        };
        let (records, next_sequence, has_more) = self
            .registry
            .session_events_after_with_pause_context(session_id, after_sequence, 16)?;
        let mut events = Vec::new();
        for item in records {
            let event = match item.record.event {
                StoredSessionEvent::PausedForOutcome { outcome } => {
                    PauseOutcomeEvent::PausedForOutcome {
                        message_id: item
                            .paused_message_id
                            .ok_or(SessionStoreError::InvalidEventHistory)?,
                        outcome,
                    }
                }
                event => match queue_edit_event(event) {
                    Some(event) => PauseOutcomeEvent::Existing { event },
                    None => continue,
                },
            };
            events.push(PauseOutcomeEventRecord {
                sequence: item.record.sequence,
                occurred_at_ms: item.record.occurred_at_ms,
                event,
            });
        }
        Ok(PauseOutcomeEventBatch {
            events,
            next_sequence,
            has_more,
        })
    }

    fn attach(&mut self, session_id: &str) -> Envelope<DaemonResponse> {
        let session = match self.registry.get(session_id) {
            Ok(session) => session,
            Err(SessionStoreError::SessionNotFound) => {
                return Envelope::new(DaemonResponse::Error {
                    code: DaemonErrorCode::SessionNotFound,
                });
            }
            Err(_) => {
                return Envelope::new(DaemonResponse::Error {
                    code: DaemonErrorCode::StorageUnavailable,
                });
            }
        };
        let attached_clients = self
            .attached_clients
            .entry(session_id.to_owned())
            .or_default();
        *attached_clients = attached_clients.saturating_add(1);
        let snapshot = Self::session_snapshot(session, *attached_clients);
        Envelope::new(DaemonResponse::Attached {
            snapshot: Box::new(snapshot),
        })
    }

    fn detach(&mut self, session_id: &str) -> u64 {
        let Some(attached_clients) = self.attached_clients.get_mut(session_id) else {
            return 0;
        };
        *attached_clients = attached_clients.saturating_sub(1);
        if *attached_clients == 0 {
            self.attached_clients.remove(session_id);
            0
        } else {
            *attached_clients
        }
    }

    fn session_summary(&self, session: PersistedSession) -> SessionSummary {
        SessionSummary {
            session_id: session.session_id.clone(),
            status: Self::session_status(session.status),
            queued_count: u64::try_from(session.queued_messages.len()).unwrap_or(u64::MAX),
            has_active_message: session.active_message.is_some(),
            recovery_needs_revalidation: session.recovery_needs_revalidation,
            active_work_uncertain: session.active_work_uncertain,
            attached_clients: self
                .attached_clients
                .get(&session.session_id)
                .copied()
                .unwrap_or(0),
            updated_at_ms: session.updated_at_ms,
        }
    }

    fn session_snapshot(session: PersistedSession, attached_clients: u64) -> SessionSnapshot {
        SessionSnapshot {
            session_id: session.session_id,
            status: Self::session_status(session.status),
            queued_messages: session.queued_messages,
            active_message: session.active_message,
            recovery_needs_revalidation: session.recovery_needs_revalidation,
            active_work_uncertain: session.active_work_uncertain,
            attached_clients,
            created_at_ms: session.created_at_ms,
            updated_at_ms: session.updated_at_ms,
            event_sequence: session.event_sequence,
        }
    }

    fn session_status(status: StoredSessionStatus) -> SessionStatus {
        match status {
            StoredSessionStatus::Active => SessionStatus::Active,
            StoredSessionStatus::Paused => SessionStatus::Paused,
            StoredSessionStatus::Hibernated => SessionStatus::Hibernated,
        }
    }

    fn recover(mut registry: SessionRegistry, now_ms: i64) -> Result<Self, DaemonStartupError> {
        let startup_recovered = registry.recover_after_restart(now_ms)?;
        Ok(Self {
            registry,
            startup_recovered,
            attached_clients: HashMap::new(),
            share_consent: HashMap::new(),
            provider_catalog: carapana_core::provider::ProviderCatalog::default(),
        })
    }

    fn install_chatgpt_catalog(&mut self, models: &[String]) -> Result<u64, DaemonErrorCode> {
        use carapana_core::provider::{
            ModelCapabilities, ModelDescriptor, ProviderCatalog, ProviderDescriptor,
            VariantDescriptor,
        };
        const MAX_MODELS: usize = 128;
        if models.is_empty() || models.len() > MAX_MODELS {
            return Err(DaemonErrorCode::CatalogRejected);
        }
        let mut seen = std::collections::BTreeSet::new();
        let mut descriptors = Vec::with_capacity(models.len());
        for model in models {
            if model.trim().is_empty()
                || model.len() > MAX_SELECTION_FIELD_BYTES
                || !seen.insert(model.as_str())
                || carapana_storage::contains_private_key_pem_marker(model.as_bytes())
            {
                return Err(DaemonErrorCode::CatalogRejected);
            }
            descriptors.push(ModelDescriptor {
                id: model.clone(),
                variants: vec![VariantDescriptor {
                    id: "default".into(),
                    capabilities: ModelCapabilities {
                        streaming: true,
                        cancellation: true,
                        tool_calling: false,
                    },
                }],
            });
        }
        self.provider_catalog = ProviderCatalog::new([ProviderDescriptor {
            id: "chatgpt".into(),
            models: descriptors,
        }])
        .map_err(|_| DaemonErrorCode::CatalogRejected)?;
        u64::try_from(models.len()).map_err(|_| DaemonErrorCode::CatalogRejected)
    }

    fn confirm_provider_share(
        &mut self,
        session_id: &str,
        provider: &str,
    ) -> Result<(), DaemonErrorCode> {
        self.registry.get(session_id).map_err(|error| match error {
            SessionStoreError::SessionNotFound => DaemonErrorCode::SessionNotFound,
            _ => DaemonErrorCode::StorageUnavailable,
        })?;
        let consent = self.share_consent.entry(session_id.to_owned()).or_default();
        if !consent.confirm(provider) {
            return Err(DaemonErrorCode::ProviderShareRejected);
        }
        Ok(())
    }

    fn revoke_provider_share(
        &mut self,
        session_id: &str,
        provider: &str,
    ) -> Result<(), DaemonErrorCode> {
        self.registry.get(session_id).map_err(|error| match error {
            SessionStoreError::SessionNotFound => DaemonErrorCode::SessionNotFound,
            _ => DaemonErrorCode::StorageUnavailable,
        })?;
        if let Some(consent) = self.share_consent.get_mut(session_id) {
            consent.revoke(provider);
        }
        Ok(())
    }

    /// Scan the stored message and workspace path, require this process's share allowance,
    /// then build a request only when a catalog resolves the selection. The request is dropped
    /// here. Nothing is sent. A missing marker does not make the content safe.
    pub(crate) fn decide_queued_turn(
        &self,
        session_id: &str,
        message_id: &str,
        catalog: Option<&carapana_core::provider::ProviderCatalog>,
    ) -> Result<carapana_protocol::QueuedTurnStatus, DaemonErrorCode> {
        use carapana_core::provider::{
            ProviderMessage, ProviderMessageRole, SelectionResolutionError,
        };
        use carapana_core::provider_turn::{PrepareError, prepare_remote_turn};
        use carapana_protocol::QueuedTurnStatus;

        let session = self.registry.get(session_id).map_err(|error| match error {
            SessionStoreError::SessionNotFound => DaemonErrorCode::SessionNotFound,
            _ => DaemonErrorCode::StorageUnavailable,
        })?;
        let message = queued_message(&session, message_id);
        let Some(message) = message else {
            return Ok(QueuedTurnStatus::MessageNotQueued);
        };
        if stored_turn_has_private_key_marker(&session, message) {
            return Ok(QueuedTurnStatus::SensitiveMarker);
        }
        let Some(consent) = self.share_consent.get(session_id) else {
            return Ok(QueuedTurnStatus::NeedsConfirmation);
        };
        if !consent.allows(&message.selection.provider) {
            return Ok(QueuedTurnStatus::NeedsConfirmation);
        }
        let Some(catalog) = catalog else {
            return Ok(QueuedTurnStatus::ProviderUnavailable);
        };
        let selection = match catalog.resolve(&message.selection) {
            Ok(selection) => selection,
            Err(SelectionResolutionError::ProviderUnavailable) => {
                return Ok(QueuedTurnStatus::ProviderUnavailable);
            }
            Err(SelectionResolutionError::ModelUnavailable) => {
                return Ok(QueuedTurnStatus::ModelUnavailable);
            }
            Err(SelectionResolutionError::VariantUnsupported) => {
                return Ok(QueuedTurnStatus::VariantUnsupported);
            }
        };
        let request = prepare_remote_turn(
            consent,
            &message.selection.provider,
            selection,
            vec![ProviderMessage {
                role: ProviderMessageRole::User,
                content: message.text.clone(),
            }],
            false,
        );
        match request {
            Ok(request) => {
                drop(request);
                Ok(QueuedTurnStatus::Ready)
            }
            Err(PrepareError::NeedsConfirmation) => Ok(QueuedTurnStatus::NeedsConfirmation),
            Err(PrepareError::SensitiveMarker) => Ok(QueuedTurnStatus::SensitiveMarker),
            Err(
                PrepareError::EmptyProvider
                | PrepareError::ProviderMismatch
                | PrepareError::EmptyMessages,
            ) => Ok(QueuedTurnStatus::ProviderUnavailable),
        }
    }
}

fn stored_turn_has_private_key_marker(
    session: &PersistedSession,
    message: &carapana_protocol::QueuedMessage,
) -> bool {
    let fields = [
        session.session_id.as_str(),
        message.id.as_str(),
        message.text.as_str(),
        message.origin.as_str(),
        message.selection.profile.as_str(),
        message.selection.provider.as_str(),
        message.selection.model.as_str(),
        message.selection.variant.as_str(),
    ];
    for field in fields {
        if carapana_storage::contains_private_key_pem_marker(field.as_bytes()) {
            return true;
        }
    }
    if let Some(workspace) = &session.workspace {
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            if carapana_storage::contains_private_key_pem_marker(
                workspace.path().as_os_str().as_bytes(),
            ) {
                return true;
            }
        }
        #[cfg(not(unix))]
        {
            let _ = workspace;
        }
    }
    false
}

fn queued_message<'a>(
    session: &'a PersistedSession,
    message_id: &str,
) -> Option<&'a carapana_protocol::QueuedMessage> {
    if let Some(message) = session.active_message.as_ref()
        && message.id == message_id
    {
        return Some(message);
    }
    session
        .queued_messages
        .iter()
        .find(|message| message.id == message_id)
}

fn queue_edit_event(event: StoredSessionEvent) -> Option<carapana_protocol::QueueEditEvent> {
    use carapana_protocol::{QueueAwareEvent, QueueEditEvent, QueueMoveEvent};
    Some(match event {
        StoredSessionEvent::MessageEdited { message } => QueueEditEvent::MessageEdited { message },
        StoredSessionEvent::MessageMoved {
            message_id,
            before_message_id,
        } => QueueEditEvent::Existing {
            event: QueueMoveEvent::MessageMoved {
                message_id,
                before_message_id,
            },
        },
        StoredSessionEvent::MessageRemoved { message_id } => QueueEditEvent::Existing {
            event: QueueMoveEvent::Existing {
                event: QueueAwareEvent::MessageRemoved { message_id },
            },
        },
        event => QueueEditEvent::Existing {
            event: QueueMoveEvent::Existing {
                event: QueueAwareEvent::Existing {
                    event: legacy_session_event(event)?,
                },
            },
        },
    })
}

fn legacy_session_event(event: StoredSessionEvent) -> Option<DaemonSessionEvent> {
    Some(match event {
        StoredSessionEvent::Created { .. } => DaemonSessionEvent::Created,
        StoredSessionEvent::WorkspaceFileObserved { .. }
        | StoredSessionEvent::MessageRemoved { .. }
        | StoredSessionEvent::MessageMoved { .. }
        | StoredSessionEvent::MessageEdited { .. } => return None,
        StoredSessionEvent::MessageQueued { message } => {
            DaemonSessionEvent::MessageQueued { message }
        }
        StoredSessionEvent::Hibernated => DaemonSessionEvent::Hibernated,
        StoredSessionEvent::Woken => DaemonSessionEvent::Woken,
        StoredSessionEvent::MessageStarted { message_id } => {
            DaemonSessionEvent::MessageStarted { message_id }
        }
        StoredSessionEvent::Paused | StoredSessionEvent::PausedForOutcome { .. } => {
            DaemonSessionEvent::Paused
        }
        StoredSessionEvent::Completed {
            message_id,
            outcome,
        } => DaemonSessionEvent::Completed {
            message_id,
            outcome,
        },
        StoredSessionEvent::RecoveredPaused { active_message_id } => {
            DaemonSessionEvent::RecoveredPaused { active_message_id }
        }
        StoredSessionEvent::RecoveryPathAcknowledged { acknowledgment } => {
            DaemonSessionEvent::RecoveryPathAcknowledged {
                path: acknowledgment
                    .relative_path()
                    .to_string_lossy()
                    .into_owned(),
                status: workspace_review_status(acknowledgment.status()),
            }
        }
        StoredSessionEvent::RecoveryResumed {
            active_message_id, ..
        } => DaemonSessionEvent::RecoveryResumed { active_message_id },
    })
}

fn workspace_review_status(status: WorkspaceFileValidationStatus) -> WorkspaceFileReviewStatus {
    match status {
        WorkspaceFileValidationStatus::Unchanged => WorkspaceFileReviewStatus::Unchanged,
        WorkspaceFileValidationStatus::Changed => WorkspaceFileReviewStatus::Changed,
        WorkspaceFileValidationStatus::Missing => WorkspaceFileReviewStatus::Missing,
        WorkspaceFileValidationStatus::Unreadable => WorkspaceFileReviewStatus::Unreadable,
        WorkspaceFileValidationStatus::Unsafe => WorkspaceFileReviewStatus::Unsafe,
        WorkspaceFileValidationStatus::TooLarge => WorkspaceFileReviewStatus::TooLarge,
        WorkspaceFileValidationStatus::Unavailable => WorkspaceFileReviewStatus::Unavailable,
    }
}

fn current_time_ms() -> Result<i64, ()> {
    let duration = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| ())?;
    i64::try_from(duration.as_millis()).map_err(|_| ())
}

fn generated_id(prefix: &str) -> Result<String, DaemonErrorCode> {
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| DaemonErrorCode::StorageUnavailable)?
        .as_nanos();
    let sequence = GENERATED_ID_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    Ok(format!(
        "{prefix}-{timestamp:x}-{:x}-{sequence:x}",
        std::process::id()
    ))
}

fn valid_selection_field(value: &str) -> bool {
    !value.trim().is_empty() && value.len() <= MAX_SELECTION_FIELD_BYTES
}

fn map_recovery_error(error: SessionStoreError) -> DaemonErrorCode {
    match error {
        SessionStoreError::SessionNotFound => DaemonErrorCode::SessionNotFound,
        SessionStoreError::WorkspaceNotConfigured
        | SessionStoreError::WorkspaceMetadata(_)
        | SessionStoreError::WorkspaceFileMetadata(_) => {
            DaemonErrorCode::WorkspaceReviewUnavailable
        }
        SessionStoreError::RecoveryNotPending => DaemonErrorCode::RecoveryNotPending,
        SessionStoreError::RecoveryPathNotAcknowledgable => {
            DaemonErrorCode::RecoveryPathNotAcknowledgable
        }
        SessionStoreError::RecoveryAcknowledgmentRequired => {
            DaemonErrorCode::RecoveryAcknowledgmentRequired
        }
        SessionStoreError::RecoveryAcknowledgmentStale => {
            DaemonErrorCode::RecoveryAcknowledgmentStale
        }
        SessionStoreError::RecoveryBlocked => DaemonErrorCode::RecoveryBlocked,
        _ => DaemonErrorCode::StorageUnavailable,
    }
}

/// Recovered daemon runtime bound to its local IPC listener.
///
/// Construction reserves the socket before paused crash recovery, preventing a second
/// daemon from recovering the same sessions. It accepts no requests until recovery has
/// completed and the host starts serving with its supplied shutdown signal.
#[cfg(unix)]
pub struct DaemonService {
    runtime: DaemonRuntime,
    server: IpcServer,
    process_supervisor: ProcessSupervisor,
}

#[cfg(unix)]
#[derive(Debug)]
pub enum DaemonServiceError {
    Startup(DaemonStartupError),
    Ipc(IpcError),
    Process(ProcessError),
}

#[cfg(unix)]
impl fmt::Display for DaemonServiceError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Startup(error) => write!(formatter, "daemon service startup failed: {error}"),
            Self::Ipc(error) => write!(formatter, "daemon service IPC failed: {error}"),
            Self::Process(error) => write!(formatter, "daemon process supervision failed: {error}"),
        }
    }
}

#[cfg(unix)]
impl Error for DaemonServiceError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Startup(error) => Some(error),
            Self::Ipc(error) => Some(error),
            Self::Process(error) => Some(error),
        }
    }
}

#[cfg(unix)]
impl DaemonService {
    /// Reserve the current user's private socket, then recover before serving requests.
    pub fn open_user(now_ms: i64) -> Result<Self, DaemonServiceError> {
        let registry = SessionRegistry::open_user().map_err(DaemonStartupError::from)?;
        let server = IpcServer::bind_user()?;
        let runtime = DaemonRuntime::recover(registry, now_ms)?;
        let process_supervisor = ProcessSupervisor::for_current_executable()?;
        Ok(Self {
            runtime,
            server,
            process_supervisor,
        })
    }

    /// Open an explicit database/socket pair, primarily for tests and embedding.
    ///
    /// The socket is reserved before crash recovery, but no connection is accepted until
    /// recovery succeeds and the caller invokes `serve_until`.
    pub fn open(
        database_path: impl AsRef<Path>,
        socket_path: impl AsRef<Path>,
        now_ms: i64,
    ) -> Result<Self, DaemonServiceError> {
        let registry = SessionRegistry::open(database_path).map_err(DaemonStartupError::from)?;
        let server = IpcServer::bind(socket_path)?;
        let runtime = DaemonRuntime::recover(registry, now_ms)?;
        let process_supervisor = ProcessSupervisor::for_current_executable()?;
        Ok(Self {
            runtime,
            server,
            process_supervisor,
        })
    }

    /// Open an explicit database/socket pair and use the supplied executable as the
    /// private process-host entrypoint. Intended for integration tests and embedding.
    pub fn open_with_process_host(
        database_path: impl AsRef<Path>,
        socket_path: impl AsRef<Path>,
        process_host_executable: impl AsRef<Path>,
        now_ms: i64,
    ) -> Result<Self, DaemonServiceError> {
        let registry = SessionRegistry::open(database_path).map_err(DaemonStartupError::from)?;
        let server = IpcServer::bind(socket_path)?;
        let runtime = DaemonRuntime::recover(registry, now_ms)?;
        let process_supervisor = ProcessSupervisor::new(process_host_executable)?;
        Ok(Self {
            runtime,
            server,
            process_supervisor,
        })
    }

    pub fn startup_recovered(&self) -> &[PersistedSession] {
        self.runtime.startup_recovered()
    }

    pub fn socket_path(&self) -> &Path {
        self.server.path()
    }

    /// Start an owned process only for a session persisted by this daemon.
    pub fn spawn_owned_process(
        &mut self,
        session_id: &str,
        spec: ProcessSpec,
    ) -> Result<OwnedProcessInfo, ProcessError> {
        self.verify_process_owner_session(session_id)?;
        self.process_supervisor
            .spawn_owned_process(session_id, spec)
    }

    pub fn owned_processes(&mut self) -> Result<Vec<OwnedProcessInfo>, ProcessError> {
        self.process_supervisor.owned_processes()
    }

    pub fn stop_owned_process(
        &mut self,
        session_id: &str,
        process_id: &str,
    ) -> Result<(), ProcessError> {
        self.verify_process_owner_session(session_id)?;
        self.process_supervisor
            .stop_owned_process(session_id, process_id)
    }

    pub fn restart_owned_process(
        &mut self,
        session_id: &str,
        process_id: &str,
        spec: ProcessSpec,
    ) -> Result<OwnedProcessInfo, ProcessError> {
        self.verify_process_owner_session(session_id)?;
        self.process_supervisor
            .restart_owned_process(session_id, process_id, spec)
    }

    pub fn stop_session_processes(&mut self, session_id: &str) -> Result<(), ProcessError> {
        self.verify_process_owner_session(session_id)?;
        self.process_supervisor.stop_session_processes(session_id)
    }

    pub fn serve_until(&mut self, shutdown: &AtomicBool) -> Result<(), DaemonServiceError> {
        let server_result = self.server.serve_until(&mut self.runtime, shutdown);
        let supervisor_result = self.process_supervisor.shutdown();
        match (server_result, supervisor_result) {
            (Err(error), _) => Err(DaemonServiceError::Ipc(error)),
            (Ok(()), Err(error)) => Err(DaemonServiceError::Process(error)),
            (Ok(()), Ok(())) => Ok(()),
        }
    }

    fn verify_process_owner_session(&self, session_id: &str) -> Result<(), ProcessError> {
        if session_id.trim().is_empty()
            || session_id.len() > 256
            || session_id.chars().any(char::is_control)
        {
            return Err(ProcessError::InvalidSessionId);
        }
        match self.runtime.registry.get(session_id) {
            Ok(_) => Ok(()),
            Err(SessionStoreError::SessionNotFound) => Err(ProcessError::OwnerSessionMissing),
            Err(_) => Err(ProcessError::SessionStorageUnavailable),
        }
    }
}

#[cfg(unix)]
impl Drop for DaemonService {
    fn drop(&mut self) {
        let _ = self.process_supervisor.shutdown();
    }
}

impl From<MigrationError> for DaemonStartupError {
    fn from(error: MigrationError) -> Self {
        Self::Migration(error)
    }
}

impl From<SessionStoreError> for DaemonStartupError {
    fn from(error: SessionStoreError) -> Self {
        Self::SessionStore(error)
    }
}

impl From<UserDatabaseError> for DaemonStartupError {
    fn from(error: UserDatabaseError) -> Self {
        Self::UserDatabase(error)
    }
}

#[cfg(unix)]
impl From<DaemonStartupError> for DaemonServiceError {
    fn from(error: DaemonStartupError) -> Self {
        Self::Startup(error)
    }
}

#[cfg(unix)]
impl From<IpcError> for DaemonServiceError {
    fn from(error: IpcError) -> Self {
        Self::Ipc(error)
    }
}

#[cfg(unix)]
impl From<ProcessError> for DaemonServiceError {
    fn from(error: ProcessError) -> Self {
        Self::Process(error)
    }
}

#[cfg(test)]
mod tests {
    use super::DaemonRuntime;
    #[cfg(unix)]
    use super::{DaemonService, DaemonServiceError, IpcError, IpcServer};
    use carapana_protocol::{
        Autonomy, DaemonErrorCode, DaemonRequest, DaemonResponse, Envelope,
        MAX_WORKSPACE_PATH_BYTES, MessageOrigin, QueuedMessage, Selection, SessionStatus, WorkMode,
        WorkspaceFileReviewStatus,
    };
    use carapana_storage::{SessionRegistry, StoredSessionStatus, WorkspaceMetadata};
    use std::{
        fs,
        path::PathBuf,
        sync::atomic::{AtomicU64, Ordering},
        time::SystemTime,
    };

    struct TestDatabase(PathBuf);

    #[cfg(unix)]
    struct TestDirectory(PathBuf);

    #[cfg(unix)]
    impl TestDirectory {
        fn new() -> Self {
            use std::os::unix::fs::PermissionsExt;

            static NEXT_ID: AtomicU64 = AtomicU64::new(0);
            let nonce = SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
            let temporary_root = if cfg!(target_os = "macos") {
                PathBuf::from("/tmp")
            } else {
                std::env::temp_dir()
            };
            let path = std::fs::canonicalize(temporary_root).unwrap().join(format!(
                "carapana-daemon-service-{}-{nonce}-{id}",
                std::process::id()
            ));
            fs::create_dir(&path).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
            Self(path)
        }
    }

    #[cfg(unix)]
    impl Drop for TestDirectory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    impl TestDatabase {
        fn new() -> Self {
            static NEXT_ID: AtomicU64 = AtomicU64::new(0);
            let nonce = SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
            let temporary_root = if cfg!(target_os = "macos") {
                PathBuf::from("/tmp")
            } else {
                std::env::temp_dir()
            };
            let path = std::fs::canonicalize(temporary_root).unwrap().join(format!(
                "carapana-daemon-{}-{nonce}-{id}.sqlite3",
                std::process::id()
            ));
            Self(path)
        }
    }

    impl Drop for TestDatabase {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.0);
            let _ = fs::remove_file(self.0.with_extension("sqlite3-wal"));
            let _ = fs::remove_file(self.0.with_extension("sqlite3-shm"));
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

    #[cfg(unix)]
    #[test]
    fn direct_handle_does_not_mutate_without_the_connection_desk() {
        let directory = TestDirectory::new();
        let workspace = directory.0.join("workspace");
        fs::create_dir(&workspace).unwrap();
        let mut runtime = DaemonRuntime::open(directory.0.join("sessions.sqlite3"), 10).unwrap();
        let refused = runtime.handle(Envelope::new(DaemonRequest::CreateSession {
            workspace_path: workspace.to_string_lossy().into_owned(),
        }));
        assert_eq!(
            refused.payload,
            DaemonResponse::Error {
                code: DaemonErrorCode::UnauthenticatedOrigin,
            }
        );
        assert!(runtime.sessions().unwrap().is_empty());
        let created = crate::ipc::handle_under_local_desk(
            &mut runtime,
            Envelope::new(DaemonRequest::CreateSession {
                workspace_path: workspace.to_string_lossy().into_owned(),
            }),
        );
        assert!(matches!(
            created.payload,
            DaemonResponse::SessionCreated { .. }
        ));
        assert_eq!(runtime.sessions().unwrap().len(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn queued_turn_requires_share_consent_and_drops_a_resolved_request() {
        use carapana_core::provider::{
            ModelCapabilities, ModelDescriptor, ProviderCatalog, ProviderDescriptor,
            VariantDescriptor,
        };
        use carapana_protocol::QueuedTurnStatus;

        let directory = TestDirectory::new();
        let workspace = directory.0.join("workspace");
        fs::create_dir(&workspace).unwrap();
        let mut runtime = DaemonRuntime::open(directory.0.join("sessions.sqlite3"), 10).unwrap();
        let created = crate::ipc::handle_under_local_desk(
            &mut runtime,
            Envelope::new(DaemonRequest::CreateSession {
                workspace_path: workspace.to_str().unwrap().to_owned(),
            }),
        );
        let DaemonResponse::SessionCreated { session_id } = created.payload else {
            panic!("session was not created");
        };
        let prompt = "fix the failing test";
        let queued = crate::ipc::handle_under_local_desk(
            &mut runtime,
            Envelope::new(DaemonRequest::EnqueueMessage {
                session_id: session_id.clone(),
                text: prompt.into(),
                selection: Selection {
                    profile: "ask".into(),
                    work: WorkMode::Execute,
                    autonomy: Autonomy::Ask,
                    provider: "mock".into(),
                    model: "mock-model".into(),
                    variant: "default".into(),
                },
                origin: MessageOrigin::Cli,
            }),
        );
        let DaemonResponse::MessageQueued { message_id, .. } = queued.payload else {
            panic!("message was not queued");
        };
        let catalog = ProviderCatalog::new([ProviderDescriptor {
            id: "mock".into(),
            models: vec![ModelDescriptor {
                id: "mock-model".into(),
                variants: vec![VariantDescriptor {
                    id: "default".into(),
                    capabilities: ModelCapabilities {
                        streaming: true,
                        cancellation: true,
                        tool_calling: false,
                    },
                }],
            }],
        }])
        .unwrap();

        let blocked = runtime
            .decide_queued_turn(&session_id, &message_id, Some(&catalog))
            .unwrap();
        assert_eq!(blocked, QueuedTurnStatus::NeedsConfirmation);

        crate::ipc::handle_under_local_desk(
            &mut runtime,
            Envelope::new(DaemonRequest::ConfirmProviderShare {
                session_id: session_id.clone(),
                provider: "mock".into(),
            }),
        );
        let without_catalog = runtime
            .decide_queued_turn(&session_id, &message_id, None)
            .unwrap();
        assert_eq!(without_catalog, QueuedTurnStatus::ProviderUnavailable);
        let ready = runtime
            .decide_queued_turn(&session_id, &message_id, Some(&catalog))
            .unwrap();
        assert_eq!(ready, QueuedTurnStatus::Ready);
        let assessment = runtime.handle(Envelope::new(DaemonRequest::AssessQueuedTurn {
            session_id: session_id.clone(),
            message_id: message_id.clone(),
        }));
        let encoded = serde_json::to_string(&assessment).unwrap();
        assert!(!encoded.contains(prompt));
        assert!(matches!(
            assessment.payload,
            DaemonResponse::QueuedTurnAssessment {
                status: QueuedTurnStatus::ProviderUnavailable,
            }
        ));

        let marked = crate::ipc::handle_under_local_desk(
            &mut runtime,
            Envelope::new(DaemonRequest::EnqueueMessage {
                session_id: session_id.clone(),
                text: "-----BEGIN PGP PRIVATE KEY BLOCK-----".into(),
                selection: Selection {
                    profile: "ask".into(),
                    work: WorkMode::Execute,
                    autonomy: Autonomy::Ask,
                    provider: "mock".into(),
                    model: "mock-model".into(),
                    variant: "default".into(),
                },
                origin: MessageOrigin::Cli,
            }),
        );
        assert!(matches!(
            marked.payload,
            DaemonResponse::Error {
                code: DaemonErrorCode::InvalidQueuedMessage,
            }
        ));

        let reopened = DaemonRuntime::open(directory.0.join("sessions.sqlite3"), 11).unwrap();
        assert_eq!(
            reopened
                .decide_queued_turn(&session_id, &message_id, Some(&catalog))
                .unwrap(),
            QueuedTurnStatus::NeedsConfirmation
        );
    }

    #[cfg(unix)]
    #[test]
    fn installed_chatgpt_catalog_resolves_a_turn_and_discards_it() {
        use carapana_protocol::QueuedTurnStatus;

        let directory = TestDirectory::new();
        let workspace = directory.0.join("workspace");
        fs::create_dir(&workspace).unwrap();
        let mut runtime = DaemonRuntime::open(directory.0.join("sessions.sqlite3"), 10).unwrap();
        let created = crate::ipc::handle_under_local_desk(
            &mut runtime,
            Envelope::new(DaemonRequest::CreateSession {
                workspace_path: workspace.to_str().unwrap().to_owned(),
            }),
        );
        let DaemonResponse::SessionCreated { session_id } = created.payload else {
            panic!("session was not created");
        };
        let prompt = "workspace context that must stay local";
        let queued = crate::ipc::handle_under_local_desk(
            &mut runtime,
            Envelope::new(DaemonRequest::EnqueueMessage {
                session_id: session_id.clone(),
                text: prompt.into(),
                selection: Selection {
                    profile: "ask".into(),
                    work: WorkMode::Execute,
                    autonomy: Autonomy::Ask,
                    provider: "chatgpt".into(),
                    model: "gpt-test".into(),
                    variant: "default".into(),
                },
                origin: MessageOrigin::Cli,
            }),
        );
        let DaemonResponse::MessageQueued { message_id, .. } = queued.payload else {
            panic!("message was not queued");
        };
        crate::ipc::handle_under_local_desk(
            &mut runtime,
            Envelope::new(DaemonRequest::ConfirmProviderShare {
                session_id: session_id.clone(),
                provider: "chatgpt".into(),
            }),
        );
        let before = runtime.handle(Envelope::new(DaemonRequest::AssessQueuedTurn {
            session_id: session_id.clone(),
            message_id: message_id.clone(),
        }));
        assert!(matches!(
            before.payload,
            DaemonResponse::QueuedTurnAssessment {
                status: QueuedTurnStatus::ProviderUnavailable,
            }
        ));

        let installed = crate::ipc::handle_under_local_desk(
            &mut runtime,
            Envelope::new(DaemonRequest::InstallChatGptCatalog {
                models: vec!["gpt-test".into()],
            }),
        );
        assert!(matches!(
            installed.payload,
            DaemonResponse::ChatGptCatalogInstalled { model_count: 1 }
        ));
        let duplicate = crate::ipc::handle_under_local_desk(
            &mut runtime,
            Envelope::new(DaemonRequest::InstallChatGptCatalog {
                models: vec!["gpt-test".into(), "gpt-test".into()],
            }),
        );
        assert!(matches!(
            duplicate.payload,
            DaemonResponse::Error {
                code: DaemonErrorCode::CatalogRejected,
            }
        ));
        let marked = crate::ipc::handle_under_local_desk(
            &mut runtime,
            Envelope::new(DaemonRequest::InstallChatGptCatalog {
                models: vec!["-----BEGIN PGP PRIVATE KEY BLOCK-----".into()],
            }),
        );
        assert!(matches!(
            marked.payload,
            DaemonResponse::Error {
                code: DaemonErrorCode::CatalogRejected,
            }
        ));

        let assessment = runtime.handle(Envelope::new(DaemonRequest::AssessQueuedTurn {
            session_id: session_id.clone(),
            message_id: message_id.clone(),
        }));
        let encoded = serde_json::to_string(&assessment).unwrap();
        assert!(!encoded.contains(prompt));
        assert!(!encoded.contains("tool_calling"));
        assert!(matches!(
            assessment.payload,
            DaemonResponse::QueuedTurnAssessment {
                status: QueuedTurnStatus::Ready,
            }
        ));

        let mut reopened = DaemonRuntime::open(directory.0.join("sessions.sqlite3"), 11).unwrap();
        crate::ipc::handle_under_local_desk(
            &mut reopened,
            Envelope::new(DaemonRequest::ConfirmProviderShare {
                session_id: session_id.clone(),
                provider: "chatgpt".into(),
            }),
        );
        let forgotten = reopened.handle(Envelope::new(DaemonRequest::AssessQueuedTurn {
            session_id,
            message_id,
        }));
        assert!(matches!(
            forgotten.payload,
            DaemonResponse::QueuedTurnAssessment {
                status: QueuedTurnStatus::ProviderUnavailable,
            }
        ));
    }

    #[cfg(unix)]
    #[test]
    fn stored_marker_outside_the_message_text_blocks_a_ready_turn() {
        use carapana_protocol::QueuedTurnStatus;

        let directory = TestDirectory::new();
        let workspace = directory.0.join("workspace");
        fs::create_dir(&workspace).unwrap();
        let database = directory.0.join("sessions.sqlite3");
        let mut runtime = DaemonRuntime::open(&database, 10).unwrap();
        let created = crate::ipc::handle_under_local_desk(
            &mut runtime,
            Envelope::new(DaemonRequest::CreateSession {
                workspace_path: workspace.to_str().unwrap().to_owned(),
            }),
        );
        let DaemonResponse::SessionCreated { session_id } = created.payload else {
            panic!("session was not created");
        };
        let prompt = "local note that must stay local";
        let queued = crate::ipc::handle_under_local_desk(
            &mut runtime,
            Envelope::new(DaemonRequest::EnqueueMessage {
                session_id: session_id.clone(),
                text: prompt.into(),
                selection: Selection {
                    profile: "ask".into(),
                    work: WorkMode::Execute,
                    autonomy: Autonomy::Ask,
                    provider: "chatgpt".into(),
                    model: "gpt-test".into(),
                    variant: "default".into(),
                },
                origin: MessageOrigin::Cli,
            }),
        );
        let DaemonResponse::MessageQueued { message_id, .. } = queued.payload else {
            panic!("message was not queued");
        };
        drop(runtime);
        let marker = "cli-----BEGIN OPENSSH PRIVATE KEY-----";
        let status = std::process::Command::new("python3")
            .arg("-c")
            .arg(
                "import sqlite3,sys\n\
                 connection=sqlite3.connect(sys.argv[1])\n\
                 origin, session = sys.argv[3], sys.argv[2]\n\
                 connection.execute(\"UPDATE session_snapshots SET state_json=json_set(state_json, '$.queued_messages[0].origin', ?) WHERE session_id=?\", (origin, session))\n\
                 connection.execute(\"UPDATE session_events SET payload_json=json_set(payload_json, '$.message.origin', ?) WHERE session_id=? AND event_type='message_queued'\", (origin, session))\n\
                 connection.commit()",
            )
            .arg(&database)
            .arg(&session_id)
            .arg(marker)
            .status()
            .unwrap();
        assert!(status.success());

        let mut reopened = DaemonRuntime::open(&database, 11).unwrap();
        crate::ipc::handle_under_local_desk(
            &mut reopened,
            Envelope::new(DaemonRequest::ConfirmProviderShare {
                session_id: session_id.clone(),
                provider: "chatgpt".into(),
            }),
        );
        crate::ipc::handle_under_local_desk(
            &mut reopened,
            Envelope::new(DaemonRequest::InstallChatGptCatalog {
                models: vec!["gpt-test".into()],
            }),
        );
        let assessment = reopened.handle(Envelope::new(DaemonRequest::AssessQueuedTurn {
            session_id,
            message_id,
        }));
        let encoded = serde_json::to_string(&assessment).unwrap();
        assert!(!encoded.contains(prompt));
        assert!(!encoded.contains("OPENSSH"));
        assert!(matches!(
            assessment.payload,
            DaemonResponse::QueuedTurnAssessment {
                status: QueuedTurnStatus::SensitiveMarker,
            }
        ));
    }

    #[cfg(unix)]
    #[test]
    fn should_create_paused_sessions_and_persist_messages_without_starting_them() {
        let directory = TestDirectory::new();
        let workspace = directory.0.join("workspace");
        fs::create_dir(&workspace).unwrap();
        let database_path = directory.0.join("sessions.sqlite3");
        let mut runtime = DaemonRuntime::open(&database_path, 10).unwrap();
        let workspace_path = workspace.to_str().unwrap().to_owned();

        let created = crate::ipc::handle_under_local_desk(
            &mut runtime,
            Envelope::new(DaemonRequest::CreateSession {
                workspace_path: workspace_path.clone(),
            }),
        );
        let session_id = match &created.payload {
            DaemonResponse::SessionCreated { session_id } => session_id.clone(),
            _ => panic!("session creation did not return a session id"),
        };
        let created_json = serde_json::to_string(&created).unwrap();
        assert!(!created_json.contains(&workspace_path));

        let prompt = "private queued prompt";
        let queued = crate::ipc::handle_under_local_desk(
            &mut runtime,
            Envelope::new(DaemonRequest::EnqueueMessage {
                session_id: session_id.clone(),
                text: prompt.into(),
                selection: Selection {
                    profile: "operator-choice".into(),
                    work: WorkMode::Plan,
                    autonomy: Autonomy::Ask,
                    provider: "operator-choice".into(),
                    model: "operator-choice".into(),
                    variant: "default".into(),
                },
                origin: MessageOrigin::Cli,
            }),
        );
        assert!(matches!(
            queued.payload,
            DaemonResponse::MessageQueued {
                session_id: ref queued_session,
                ..
            }
                if queued_session == &session_id
        ));
        let queued_json = serde_json::to_string(&queued).unwrap();
        assert!(!queued_json.contains(prompt));
        assert!(!queued_json.contains(&workspace_path));

        let sessions = runtime.sessions().unwrap();
        let session = sessions
            .into_iter()
            .find(|session| session.session_id == session_id)
            .expect("created session should be persisted");
        assert_eq!(session.status, StoredSessionStatus::Paused);
        assert!(session.active_message.is_none());
        assert_eq!(session.queued_messages.len(), 1);
        assert_eq!(session.queued_messages[0].text, prompt);
        assert_eq!(session.event_sequence, 2);
    }

    #[cfg(unix)]
    #[test]
    fn should_reject_invalid_workspace_and_message_input_without_echoing_it() {
        let directory = TestDirectory::new();
        let database_path = directory.0.join("sessions.sqlite3");
        let mut runtime = DaemonRuntime::open(&database_path, 10).unwrap();
        let invalid_workspace = directory.0.join("missing-secret-workspace");
        let rejected_workspace = crate::ipc::handle_under_local_desk(
            &mut runtime,
            Envelope::new(DaemonRequest::CreateSession {
                workspace_path: invalid_workspace.to_string_lossy().into_owned(),
            }),
        );
        assert_eq!(
            rejected_workspace.payload,
            DaemonResponse::Error {
                code: DaemonErrorCode::WorkspaceCreationRejected,
            }
        );
        assert!(
            !serde_json::to_string(&rejected_workspace)
                .unwrap()
                .contains("missing-secret-workspace")
        );

        let oversized_workspace = "x".repeat(MAX_WORKSPACE_PATH_BYTES + 1);
        let rejected_oversized_workspace = crate::ipc::handle_under_local_desk(
            &mut runtime,
            Envelope::new(DaemonRequest::CreateSession {
                workspace_path: oversized_workspace.clone(),
            }),
        );
        assert_eq!(
            rejected_oversized_workspace.payload,
            DaemonResponse::Error {
                code: DaemonErrorCode::WorkspaceCreationRejected,
            }
        );
        assert!(
            !serde_json::to_string(&rejected_oversized_workspace)
                .unwrap()
                .contains(&oversized_workspace)
        );

        let rejected_message = crate::ipc::handle_under_local_desk(
            &mut runtime,
            Envelope::new(DaemonRequest::EnqueueMessage {
                session_id: "not-a-real-session".into(),
                text: "   ".into(),
                selection: Selection {
                    profile: "operator-choice".into(),
                    work: WorkMode::Plan,
                    autonomy: Autonomy::Ask,
                    provider: "operator-choice".into(),
                    model: "operator-choice".into(),
                    variant: "default".into(),
                },
                origin: MessageOrigin::Cli,
            }),
        );
        assert_eq!(
            rejected_message.payload,
            DaemonResponse::Error {
                code: DaemonErrorCode::InvalidQueuedMessage,
            }
        );
    }

    #[test]
    fn should_reject_private_key_marker_from_queue_without_echo_or_persistence() {
        let path = TestDatabase::new();
        let mut runtime = DaemonRuntime::open(&path.0, 10).unwrap();
        runtime.registry.create("session-1", 10).unwrap();
        let marker = "-----BEGIN OPENSSH PRIVATE KEY-----";
        let result = crate::ipc::handle_under_local_desk(
            &mut runtime,
            Envelope::new(DaemonRequest::EnqueueMessage {
                session_id: "session-1".into(),
                text: marker.into(),
                selection: Selection {
                    profile: "ask".into(),
                    work: WorkMode::Plan,
                    autonomy: Autonomy::Ask,
                    provider: "mock".into(),
                    model: "model".into(),
                    variant: "default".into(),
                },
                origin: MessageOrigin::Cli,
            }),
        );
        assert_eq!(
            result.payload,
            DaemonResponse::Error {
                code: DaemonErrorCode::InvalidQueuedMessage
            }
        );
        assert!(!serde_json::to_string(&result).unwrap().contains(marker));
        let session = runtime.sessions().unwrap().remove(0);
        assert!(session.queued_messages.is_empty());
        assert_eq!(session.event_sequence, 1);
    }

    #[test]
    fn should_block_hibernation_for_active_work_and_wake_only_hibernated_sessions() {
        let path = TestDatabase::new();
        {
            let mut registry = SessionRegistry::open(&path.0).unwrap();
            registry.create("active-session", 10).unwrap();
            registry
                .enqueue("active-session", message("active-message"), 11)
                .unwrap();
            registry.start_next("active-session", 12).unwrap();
            registry.pause("active-session", 13).unwrap();
            registry.create("paused-session", 20).unwrap();
        }

        let mut runtime = DaemonRuntime::open(&path.0, 21).unwrap();
        let blocked = crate::ipc::handle_under_local_desk(
            &mut runtime,
            Envelope::new(DaemonRequest::HibernateSession {
                session_id: "active-session".into(),
            }),
        );
        assert_eq!(
            blocked.payload,
            DaemonResponse::Error {
                code: DaemonErrorCode::HibernationBlocked,
            }
        );

        let not_hibernated = crate::ipc::handle_under_local_desk(
            &mut runtime,
            Envelope::new(DaemonRequest::WakeSession {
                session_id: "paused-session".into(),
            }),
        );
        assert_eq!(
            not_hibernated.payload,
            DaemonResponse::Error {
                code: DaemonErrorCode::SessionNotHibernated,
            }
        );

        let sessions = runtime.sessions().unwrap();
        let active = sessions
            .iter()
            .find(|session| session.session_id == "active-session")
            .unwrap();
        assert_eq!(active.status, StoredSessionStatus::Paused);
        assert_eq!(active.active_message, Some(message("active-message")));
        let paused = sessions
            .iter()
            .find(|session| session.session_id == "paused-session")
            .unwrap();
        assert_eq!(paused.status, StoredSessionStatus::Paused);
        assert!(paused.active_message.is_none());
    }

    #[test]
    fn should_recover_before_exposing_registry_sessions_and_never_resume_work() {
        let path = TestDatabase::new();
        {
            let mut registry = SessionRegistry::open(&path.0).unwrap();
            registry.create("session-1", 10).unwrap();
            registry
                .enqueue("session-1", message("active"), 11)
                .unwrap();
            registry
                .enqueue("session-1", message("queued"), 12)
                .unwrap();
            registry.start_next("session-1", 13).unwrap();
        }

        let mut runtime = DaemonRuntime::open(&path.0, 20).unwrap();
        assert_eq!(runtime.startup_recovered().len(), 1);
        let recovered = &runtime.startup_recovered()[0];
        assert_eq!(recovered.status, StoredSessionStatus::Paused);
        assert_eq!(recovered.active_message, Some(message("active")));
        assert_eq!(recovered.queued_messages, vec![message("queued")]);
        assert!(recovered.recovery_needs_revalidation);
        assert!(recovered.active_work_uncertain);

        let listed = runtime.sessions().unwrap();
        assert_eq!(listed, runtime.startup_recovered());

        let response = runtime.handle(Envelope::new(DaemonRequest::ListSessions {}));
        let DaemonResponse::Sessions { sessions } = response.payload else {
            panic!("session listing should return a session response");
        };
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].status, SessionStatus::Paused);
        assert_eq!(sessions[0].queued_count, 1);
        assert!(sessions[0].has_active_message);
        assert!(sessions[0].recovery_needs_revalidation);
        assert!(sessions[0].active_work_uncertain);
    }

    #[cfg(unix)]
    #[test]
    fn should_not_expose_workspace_file_metadata_in_ipc_event_pages() {
        let database = TestDatabase::new();
        let directory = TestDirectory::new();
        let workspace_path = directory.0.join("workspace");
        fs::create_dir(&workspace_path).unwrap();
        fs::write(workspace_path.join("private-name.txt"), b"private contents").unwrap();
        {
            let mut registry = SessionRegistry::open(&database.0).unwrap();
            registry
                .create_with_workspace(
                    "session-1",
                    WorkspaceMetadata::capture(&workspace_path).unwrap(),
                    10,
                )
                .unwrap();
            registry
                .observe_workspace_file_with_hash("session-1", "private-name.txt", 11)
                .unwrap();
        }

        let mut runtime = DaemonRuntime::open(&database.0, 20).unwrap();
        let batch = runtime.events_after("session-1", 0).unwrap();
        assert_eq!(batch.events.len(), 1);
        assert_eq!(batch.events[0].sequence, 1);
        assert_eq!(batch.next_sequence, 2);
        let serialized = serde_json::to_string(&batch).unwrap();
        assert!(!serialized.contains("private-name.txt"));
        assert!(!serialized.contains("private contents"));
        assert!(!serialized.contains("content_sha256"));
    }

    #[cfg(unix)]
    #[test]
    fn should_return_only_explicit_workspace_path_and_review_status_over_ipc_contract() {
        let database = TestDatabase::new();
        let directory = TestDirectory::new();
        let workspace_path = directory.0.join("workspace");
        fs::create_dir(&workspace_path).unwrap();
        fs::write(workspace_path.join("review.txt"), b"private contents").unwrap();
        let workspace = WorkspaceMetadata::capture(&workspace_path).unwrap();
        {
            let mut registry = SessionRegistry::open(&database.0).unwrap();
            registry
                .create_with_workspace("session-1", workspace, 10)
                .unwrap();
            registry
                .observe_workspace_file_with_hash("session-1", "review.txt", 11)
                .unwrap();
            registry.create("without-workspace", 12).unwrap();
        }
        fs::write(
            workspace_path.join("review.txt"),
            b"changed private contents",
        )
        .unwrap();

        let mut runtime = DaemonRuntime::open(&database.0, 20).unwrap();
        let response = runtime.handle(Envelope::new(DaemonRequest::ReviewWorkspace {
            session_id: "session-1".into(),
        }));
        let DaemonResponse::WorkspaceReview { review } = response.payload else {
            panic!("workspace review should return a report");
        };
        assert_eq!(review.files.len(), 1);
        assert_eq!(review.files[0].path, "review.txt");
        assert_eq!(review.files[0].status, WorkspaceFileReviewStatus::Changed);
        let serialized = serde_json::to_string(&review).unwrap();
        assert!(!serialized.contains("private contents"));
        assert!(!serialized.contains("content_sha256"));
        assert!(!serialized.contains("mtime"));
        assert!(!serialized.contains(workspace_path.to_string_lossy().as_ref()));

        assert_eq!(
            runtime
                .handle(Envelope::new(DaemonRequest::ReviewWorkspace {
                    session_id: "missing-session".into(),
                }))
                .payload,
            DaemonResponse::Error {
                code: carapana_protocol::DaemonErrorCode::SessionNotFound,
            }
        );
        assert_eq!(
            runtime
                .handle(Envelope::new(DaemonRequest::ReviewWorkspace {
                    session_id: "without-workspace".into(),
                }))
                .payload,
            DaemonResponse::Error {
                code: carapana_protocol::DaemonErrorCode::WorkspaceReviewUnavailable,
            }
        );
    }

    #[cfg(unix)]
    #[test]
    fn should_require_path_acknowledgment_and_explicit_resume_confirmation() {
        let database = TestDatabase::new();
        let directory = TestDirectory::new();
        let workspace_path = directory.0.join("workspace");
        fs::create_dir(&workspace_path).unwrap();
        fs::write(
            workspace_path.join("source.txt"),
            b"initial selected contents",
        )
        .unwrap();
        {
            let mut registry = SessionRegistry::open(&database.0).unwrap();
            registry
                .create_with_workspace(
                    "recovery-resume",
                    WorkspaceMetadata::capture(&workspace_path).unwrap(),
                    10,
                )
                .unwrap();
            registry
                .observe_workspace_file_with_hash("recovery-resume", "source.txt", 11)
                .unwrap();
            registry
                .enqueue("recovery-resume", message("active"), 12)
                .unwrap();
            registry
                .enqueue("recovery-resume", message("queued"), 13)
                .unwrap();
            registry.start_next("recovery-resume", 14).unwrap();
        }
        fs::write(
            workspace_path.join("source.txt"),
            b"operator reviewed changed contents",
        )
        .unwrap();
        let mut runtime = DaemonRuntime::open(&database.0, 20).unwrap();

        assert_eq!(
            crate::ipc::handle_under_local_desk(
                &mut runtime,
                Envelope::new(DaemonRequest::ResumeRecovered {
                    session_id: "recovery-resume".into(),
                })
            )
            .payload,
            DaemonResponse::Error {
                code: carapana_protocol::DaemonErrorCode::RecoveryAcknowledgmentRequired,
            }
        );

        let acknowledgment = crate::ipc::handle_under_local_desk(
            &mut runtime,
            Envelope::new(DaemonRequest::AcknowledgeRecoveryPath {
                session_id: "recovery-resume".into(),
                path: "source.txt".into(),
            }),
        );
        assert_eq!(
            acknowledgment.payload,
            DaemonResponse::RecoveryPathAcknowledged {
                path: "source.txt".into(),
                status: WorkspaceFileReviewStatus::Changed,
            }
        );

        assert_eq!(
            crate::ipc::handle_under_local_desk(
                &mut runtime,
                Envelope::new(DaemonRequest::ResumeRecovered {
                    session_id: "recovery-resume".into(),
                })
            )
            .payload,
            DaemonResponse::RecoveryResumed {
                session_id: "recovery-resume".into(),
            }
        );
        let session = runtime
            .sessions()
            .unwrap()
            .into_iter()
            .find(|session| session.session_id == "recovery-resume")
            .unwrap();
        assert_eq!(session.status, StoredSessionStatus::Active);
        assert!(!session.recovery_needs_revalidation);
        assert!(!session.active_work_uncertain);
        assert_eq!(session.active_message, Some(message("active")));
        assert_eq!(session.queued_messages, vec![message("queued")]);
    }

    #[test]
    fn should_derive_attention_from_recovery_state_in_a_stable_order() {
        let path = TestDatabase::new();
        {
            let mut registry = SessionRegistry::open(&path.0).unwrap();
            registry.create("z-normal", 1).unwrap();
            registry.create("b-recovered", 2).unwrap();
            registry
                .enqueue("b-recovered", message("uncertain"), 3)
                .unwrap();
            registry.start_next("b-recovered", 4).unwrap();
            registry.create("a-recovered", 5).unwrap();
            registry
                .enqueue("a-recovered", message("queued"), 6)
                .unwrap();
            registry.start_next("a-recovered", 7).unwrap();
        }

        let mut runtime = DaemonRuntime::open(&path.0, 10).unwrap();
        let response = runtime.handle(Envelope::new(DaemonRequest::ListAttention {}));
        let DaemonResponse::Attention { items } = response.payload else {
            panic!("attention request should return a derived queue");
        };
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].session_id, "a-recovered");
        assert_eq!(items[1].session_id, "b-recovered");
        assert!(items.iter().all(|item| {
            item.reason == carapana_protocol::AttentionReason::RecoveryReview
                && item.active_work_uncertain
                && item.event_sequence == 4
        }));

        let empty_response = runtime.handle(Envelope::new(DaemonRequest::ListSessions {}));
        assert!(matches!(
            empty_response.payload,
            DaemonResponse::Sessions { .. }
        ));
    }

    #[test]
    fn extended_attention_includes_blocked_outcomes_without_changing_legacy_query() {
        use carapana_protocol::{AttentionReason, Outcome};
        let path = TestDatabase::new();
        {
            let mut registry = SessionRegistry::open(&path.0).unwrap();
            for (index, outcome) in [
                Outcome::Failure,
                Outcome::ValidationIncomplete,
                Outcome::ApprovalPending,
            ]
            .into_iter()
            .enumerate()
            {
                let id = format!("session-{index}");
                registry.create(&id, 10).unwrap();
                registry.enqueue(&id, message("m1"), 11).unwrap();
                registry.start_next(&id, 12).unwrap();
                registry.complete(&id, outcome, 13).unwrap();
            }
        }
        let mut runtime = DaemonRuntime::open(&path.0, 20).unwrap();
        let legacy = runtime.handle(Envelope::new(DaemonRequest::ListAttention {}));
        assert!(matches!(legacy.payload, DaemonResponse::Attention { items } if items.is_empty()));
        let extended = runtime.handle(Envelope::new(DaemonRequest::ListAttentionExtended {}));
        let DaemonResponse::Attention { items } = extended.payload else {
            panic!("missing attention")
        };
        assert_eq!(
            items.iter().map(|item| item.reason).collect::<Vec<_>>(),
            [
                AttentionReason::Failure,
                AttentionReason::ValidationIncomplete,
                AttentionReason::ApprovalPending
            ]
        );
        assert!(
            runtime
                .sessions()
                .unwrap()
                .iter()
                .all(|session| session.active_message.is_some())
        );
    }

    #[test]
    fn should_not_append_another_recovery_event_when_runtime_restarts_again() {
        let path = TestDatabase::new();
        {
            let mut registry = SessionRegistry::open(&path.0).unwrap();
            registry.create("session-1", 10).unwrap();
            registry
                .enqueue("session-1", message("active"), 11)
                .unwrap();
            registry.start_next("session-1", 12).unwrap();
        }

        let first = DaemonRuntime::open(&path.0, 20).unwrap();
        assert_eq!(first.startup_recovered().len(), 1);
        drop(first);
        let mut second = DaemonRuntime::open(&path.0, 30).unwrap();
        assert!(second.startup_recovered().is_empty());
        assert_eq!(second.sessions().unwrap()[0].event_sequence, 4);
    }

    #[cfg(unix)]
    #[test]
    fn should_recover_before_serving_from_a_composed_daemon_service() {
        use carapana_protocol::{DaemonRequest, DaemonResponse, Envelope};
        use std::{
            os::unix::fs::PermissionsExt,
            sync::{
                Arc,
                atomic::{AtomicBool, Ordering},
            },
            thread,
        };

        let directory = TestDirectory::new();
        let database_path = directory.0.join("sessions.sqlite3");
        {
            let mut registry = SessionRegistry::open(&database_path).unwrap();
            registry.create("session-1", 10).unwrap();
            registry
                .enqueue("session-1", message("active"), 11)
                .unwrap();
            registry
                .enqueue("session-1", message("queued"), 12)
                .unwrap();
            registry.start_next("session-1", 13).unwrap();
        }

        let socket_path = directory.0.join("daemon.sock");
        let mut service = DaemonService::open(&database_path, &socket_path, 20).unwrap();
        assert_eq!(service.startup_recovered().len(), 1);
        assert_eq!(
            service.startup_recovered()[0].status,
            StoredSessionStatus::Paused
        );
        assert!(service.startup_recovered()[0].active_work_uncertain);
        assert_eq!(
            fs::metadata(&socket_path).unwrap().permissions().mode() & 0o777,
            0o600
        );

        let shutdown = Arc::new(AtomicBool::new(false));
        let server_shutdown = Arc::clone(&shutdown);
        let server_thread = thread::spawn(move || {
            service.serve_until(server_shutdown.as_ref()).unwrap();
        });
        let response =
            super::ipc_request(&socket_path, Envelope::new(DaemonRequest::ListSessions {}))
                .unwrap();
        let DaemonResponse::Sessions { sessions } = response.payload else {
            panic!("the service should list sessions");
        };
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].status, SessionStatus::Paused);
        assert!(sessions[0].active_work_uncertain);

        let response =
            super::ipc_request(&socket_path, Envelope::new(DaemonRequest::ListAttention {}))
                .unwrap();
        let DaemonResponse::Attention { items } = response.payload else {
            panic!("the service should expose derived recovery attention");
        };
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].session_id, "session-1");
        assert!(items[0].active_work_uncertain);

        shutdown.store(true, Ordering::Release);
        server_thread.join().unwrap();
        assert!(!socket_path.exists());
    }

    #[cfg(unix)]
    #[test]
    fn should_not_recover_sessions_when_another_service_owns_the_socket() {
        let directory = TestDirectory::new();
        let database_path = directory.0.join("sessions.sqlite3");
        {
            let mut registry = SessionRegistry::open(&database_path).unwrap();
            registry.create("session-1", 10).unwrap();
            registry
                .enqueue("session-1", message("active"), 11)
                .unwrap();
            registry.start_next("session-1", 12).unwrap();
        }

        let socket_path = directory.0.join("daemon.sock");
        let existing_server = IpcServer::bind(&socket_path).unwrap();
        assert!(matches!(
            DaemonService::open(&database_path, &socket_path, 20),
            Err(DaemonServiceError::Ipc(IpcError::UnsafeSocketPath(_)))
        ));

        let mut registry = SessionRegistry::open(&database_path).unwrap();
        let session = registry.list().unwrap().remove(0);
        assert_eq!(session.status, StoredSessionStatus::Active);
        assert!(!session.recovery_needs_revalidation);
        assert!(!session.active_work_uncertain);
        drop(existing_server);
    }
}
