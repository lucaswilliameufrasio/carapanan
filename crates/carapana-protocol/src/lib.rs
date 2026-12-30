//! Versioned contracts. No transport, authorization or task execution.
use serde::{Deserialize, Deserializer, Serialize, de::Error};
use std::fmt;

pub const PROTOCOL_VERSION: u16 = 3;
pub const MAX_QUEUED_MESSAGE_BYTES: usize = 8 * 1024;
pub const MAX_SELECTION_FIELD_BYTES: usize = 256;
pub const MAX_QUEUE_ITEM_FRAGMENT_BYTES: usize = 4096;
pub const MAX_WORKSPACE_PATH_BYTES: usize = 4 * 1024;

fn version<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u16, D::Error> {
    let value = u16::deserialize(deserializer)?;
    if value != PROTOCOL_VERSION {
        return Err(D::Error::custom("unsupported_protocol_version"));
    }
    Ok(value)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Envelope<T> {
    #[serde(deserialize_with = "version")]
    protocol: u16,
    pub payload: T,
}

impl<T> Envelope<T> {
    pub fn new(payload: T) -> Self {
        Self {
            protocol: PROTOCOL_VERSION,
            payload,
        }
    }

    pub fn protocol(&self) -> u16 {
        self.protocol
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkMode {
    Plan,
    Execute,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Autonomy {
    Ask,
    Auto,
    Yolo,
}

/// Stored profile defaults. A profile describes selections, never permissions.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    pub id: String,
    pub name: String,
    pub work: WorkMode,
    pub autonomy: Autonomy,
    pub provider: String,
    pub model: String,
    pub variant: String,
}

impl fmt::Debug for Profile {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("Profile { fields: [redacted] }")
    }
}

/// Captured selection is data, never a permission grant.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Selection {
    pub profile: String,
    pub work: WorkMode,
    pub autonomy: Autonomy,
    pub provider: String,
    pub model: String,
    pub variant: String,
}

impl fmt::Debug for Selection {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("Selection { fields: [redacted] }")
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QueuedMessage {
    pub id: String,
    pub text: String,
    pub origin: String,
    pub selection: Selection,
}

impl fmt::Debug for QueuedMessage {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("QueuedMessage { fields: [redacted] }")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MessageOrigin {
    Cli,
    Tui,
}

impl MessageOrigin {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Cli => "cli",
            Self::Tui => "tui",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Success,
    Failure,
    ValidationIncomplete,
    ApprovalPending,
}

impl Outcome {
    pub fn exit_code(self) -> u8 {
        match self {
            Self::Success => 0,
            Self::Failure => 2,
            Self::ValidationIncomplete => 3,
            Self::ApprovalPending => 4,
        }
    }
}

/// Legacy Delivery 0 JSON shape, preserved while versioned contracts are added.
#[derive(Debug, Serialize)]
pub struct HeadlessResult {
    pub prototype: bool,
    pub executed: bool,
    pub scenario: String,
    pub status: String,
    pub summary: String,
    pub exit_code: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    InvalidSelection,
    InvalidMessageId,
    DuplicateMessageId,
    AlreadyProcessing,
    NoActiveMessage,
    AlreadyPaused,
    NotPaused,
    AlreadyResolved,
    ApprovalInvalidated,
    ProviderUnavailable,
    ValidationIncomplete,
}

/// Context contains identifiers, not prompts, file contents or credentials.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContractError {
    pub code: ErrorCode,
    pub message_id: Option<String>,
}

/// Local daemon API for session creation, queueing, inspection, and attachment.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum DaemonRequest {
    ListSessions {},
    ListAttention {},
    ListAttentionExtended {},
    QueueTimeline {
        session_id: String,
        after_sequence: i64,
    },
    QueueIdentitiesPage {
        session_id: String,
        index: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expected_sequence: Option<i64>,
        limit: u8,
    },
    QueueHeadIdentity {
        session_id: String,
    },
    QueueItemIdentity {
        session_id: String,
        index: u64,
        expected_sequence: i64,
    },
    QueueItemPage {
        session_id: String,
        index: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expected_sequence: Option<i64>,
    },
    QueueItemFragment {
        session_id: String,
        index: u64,
        offset: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expected_sequence: Option<i64>,
    },
    CreateSession {
        workspace_path: String,
    },
    EnqueueMessage {
        session_id: String,
        text: String,
        selection: Selection,
        origin: MessageOrigin,
    },
    RemoveQueuedMessage {
        session_id: String,
        message_id: String,
        expected_sequence: i64,
    },
    MoveQueuedMessage {
        session_id: String,
        message_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        before_message_id: Option<String>,
        expected_sequence: i64,
    },
    EditQueuedMessage {
        session_id: String,
        message_id: String,
        text: String,
        selection: Selection,
        expected_sequence: i64,
    },
    HibernateSession {
        session_id: String,
    },
    WakeSession {
        session_id: String,
    },
    ReviewWorkspace {
        session_id: String,
    },
    InspectPauseReason {
        session_id: String,
    },
    AcknowledgeRecoveryPath {
        session_id: String,
        path: String,
    },
    ResumeRecovered {
        session_id: String,
    },
    /// Record that this session may later share context with one provider. This sends nothing.
    ConfirmProviderShare {
        session_id: String,
        provider: String,
    },
    /// Forget that allowance. This sends nothing.
    RevokeProviderShare {
        session_id: String,
        provider: String,
    },
    /// Decide whether one queued message could be sent. The response has no message text.
    AssessQueuedTurn {
        session_id: String,
        message_id: String,
    },
    /// Replace the in-memory ChatGPT model list used for assessment. This sends no session text.
    InstallChatGptCatalog {
        models: Vec<String>,
    },
    /// Record one operator step on this connection. This is not a click, carries no message
    /// text, and does not by itself mutate a session. A later mutation on the same connection
    /// may consume it. Another connection cannot.
    RecordOperatorStep {
        action: String,
        subject: String,
    },
    Attach {
        session_id: String,
    },
    EventsAfter {
        after_sequence: i64,
    },
    EventsAfterWithQueueChanges {
        after_sequence: i64,
    },
    EventsAfterWithQueueMoves {
        after_sequence: i64,
    },
    EventsAfterWithQueueEdits {
        after_sequence: i64,
    },
    EventsAfterWithPauseOutcomes {
        after_sequence: i64,
    },
    Detach {},
}

impl fmt::Debug for DaemonRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = match self {
            Self::ListSessions { .. } => "ListSessions",
            Self::ListAttention { .. } => "ListAttention",
            Self::ListAttentionExtended { .. } => "ListAttentionExtended",
            Self::QueueTimeline { .. } => "QueueTimeline",
            Self::QueueIdentitiesPage { .. } => "QueueIdentitiesPage",
            Self::QueueHeadIdentity { .. } => "QueueHeadIdentity",
            Self::QueueItemIdentity { .. } => "QueueItemIdentity",
            Self::QueueItemPage { .. } => "QueueItemPage",
            Self::QueueItemFragment { .. } => "QueueItemFragment",
            Self::CreateSession { .. } => "CreateSession",
            Self::EnqueueMessage { .. } => "EnqueueMessage",
            Self::RemoveQueuedMessage { .. } => "RemoveQueuedMessage",
            Self::MoveQueuedMessage { .. } => "MoveQueuedMessage",
            Self::EditQueuedMessage { .. } => "EditQueuedMessage",
            Self::HibernateSession { .. } => "HibernateSession",
            Self::WakeSession { .. } => "WakeSession",
            Self::ReviewWorkspace { .. } => "ReviewWorkspace",
            Self::InspectPauseReason { .. } => "InspectPauseReason",
            Self::AcknowledgeRecoveryPath { .. } => "AcknowledgeRecoveryPath",
            Self::ResumeRecovered { .. } => "ResumeRecovered",
            Self::ConfirmProviderShare { .. } => "ConfirmProviderShare",
            Self::RevokeProviderShare { .. } => "RevokeProviderShare",
            Self::AssessQueuedTurn { .. } => "AssessQueuedTurn",
            Self::InstallChatGptCatalog { .. } => "InstallChatGptCatalog",
            Self::RecordOperatorStep { .. } => "RecordOperatorStep",
            Self::Attach { .. } => "Attach",
            Self::EventsAfter { .. } => "EventsAfter",
            Self::EventsAfterWithQueueChanges { .. } => "EventsAfterWithQueueChanges",
            Self::EventsAfterWithQueueMoves { .. } => "EventsAfterWithQueueMoves",
            Self::EventsAfterWithQueueEdits { .. } => "EventsAfterWithQueueEdits",
            Self::EventsAfterWithPauseOutcomes { .. } => "EventsAfterWithPauseOutcomes",
            Self::Detach { .. } => "Detach",
        };
        formatter
            .debug_struct(name)
            .field("fields", &"[redacted]")
            .finish()
    }
}

/// Content-free result of listing sessions; it intentionally excludes prompts and secrets.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionSummary {
    pub session_id: String,
    pub status: SessionStatus,
    pub queued_count: u64,
    pub has_active_message: bool,
    pub recovery_needs_revalidation: bool,
    pub active_work_uncertain: bool,
    pub attached_clients: u64,
    pub updated_at_ms: i64,
}

/// Full state delivered before a client is considered attached after connect/reconnect.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionSnapshot {
    pub session_id: String,
    pub status: SessionStatus,
    pub queued_messages: Vec<QueuedMessage>,
    pub active_message: Option<QueuedMessage>,
    pub recovery_needs_revalidation: bool,
    pub active_work_uncertain: bool,
    pub attached_clients: u64,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub event_sequence: i64,
}

/// Current attention state derived from durable session recovery state.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AttentionItem {
    pub session_id: String,
    pub reason: AttentionReason,
    pub active_work_uncertain: bool,
    pub updated_at_ms: i64,
    pub event_sequence: i64,
}

/// One explicitly observed relative path and its current recovery-review status.
/// This contract deliberately excludes file content, hashes, and raw stat metadata.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceFileReviewItem {
    pub path: String,
    pub status: WorkspaceFileReviewStatus,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceFileReviewStatus {
    Unchanged,
    Changed,
    Missing,
    Unreadable,
    Unsafe,
    TooLarge,
    Unavailable,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceFileReview {
    pub files: Vec<WorkspaceFileReviewItem>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AttentionReason {
    RecoveryReview,
    Failure,
    ValidationIncomplete,
    ApprovalPending,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionEventRecord {
    pub sequence: i64,
    pub occurred_at_ms: i64,
    pub event: DaemonSessionEvent,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum DaemonSessionEvent {
    Created,
    MessageQueued {
        message: QueuedMessage,
    },
    Hibernated,
    Woken,
    MessageStarted {
        message_id: String,
    },
    Paused,
    Completed {
        message_id: String,
        outcome: Outcome,
    },
    RecoveredPaused {
        active_message_id: Option<String>,
    },
    RecoveryPathAcknowledged {
        path: String,
        status: WorkspaceFileReviewStatus,
    },
    RecoveryResumed {
        active_message_id: Option<String>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionEventBatch {
    pub events: Vec<SessionEventRecord>,
    pub next_sequence: i64,
    pub has_more: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QueueAwareEventBatch {
    pub events: Vec<QueueAwareEventRecord>,
    pub next_sequence: i64,
    pub has_more: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QueueAwareEventRecord {
    pub sequence: i64,
    pub occurred_at_ms: i64,
    pub event: QueueAwareEvent,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum QueueAwareEvent {
    Existing { event: DaemonSessionEvent },
    MessageRemoved { message_id: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QueueMoveEventBatch {
    pub events: Vec<QueueMoveEventRecord>,
    pub next_sequence: i64,
    pub has_more: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QueueMoveEventRecord {
    pub sequence: i64,
    pub occurred_at_ms: i64,
    pub event: QueueMoveEvent,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum QueueMoveEvent {
    Existing {
        event: QueueAwareEvent,
    },
    MessageMoved {
        message_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        before_message_id: Option<String>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QueueEditEventBatch {
    pub events: Vec<QueueEditEventRecord>,
    pub next_sequence: i64,
    pub has_more: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QueueEditEventRecord {
    pub sequence: i64,
    pub occurred_at_ms: i64,
    pub event: QueueEditEvent,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum QueueEditEvent {
    Existing { event: QueueMoveEvent },
    MessageEdited { message: QueuedMessage },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PauseOutcomeEventBatch {
    pub events: Vec<PauseOutcomeEventRecord>,
    pub next_sequence: i64,
    pub has_more: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PauseOutcomeEventRecord {
    pub sequence: i64,
    pub occurred_at_ms: i64,
    pub event: PauseOutcomeEvent,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum PauseOutcomeEvent {
    Existing {
        event: QueueEditEvent,
    },
    PausedForOutcome {
        message_id: String,
        outcome: Outcome,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionStatus {
    Active,
    Paused,
    Hibernated,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DaemonErrorCode {
    StorageUnavailable,
    SessionNotFound,
    NotAttached,
    AlreadyAttached,
    ConnectionRequired,
    InvalidEventCursor,
    WorkspaceReviewUnavailable,
    RecoveryNotPending,
    RecoveryPathNotAcknowledgable,
    RecoveryAcknowledgmentRequired,
    RecoveryAcknowledgmentStale,
    RecoveryBlocked,
    WorkspaceCreationRejected,
    InvalidQueuedMessage,
    HibernationBlocked,
    SessionNotHibernated,
    ProviderShareRejected,
    CatalogRejected,
    /// A session mutation was applied without the desk that owns the local request.
    /// This is not proof that a person clicked, and it does not stop another same-user peer.
    UnauthenticatedOrigin,
}

/// Content-free result of deciding whether a queued message could leave the machine.
/// `Ready` is retained for older callers. The current decision does not return it:
/// unclassified bytes are not permission to build a request, and nothing is sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QueuedTurnStatus {
    NeedsConfirmation,
    SensitiveMarker,
    MessageNotQueued,
    ProviderUnavailable,
    ModelUnavailable,
    VariantUnsupported,
    /// The catalog resolved and the message is still unclassified. No request was built.
    Unclassified,
    Ready,
}

/// Response envelope payload. Attachment returns the full session snapshot; IPC errors
/// are closed codes without SQLite details.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum DaemonResponse {
    QueueTimeline {
        batch: QueueTimelineBatch,
    },
    QueueIdentitiesPage {
        result: QueueIdentitiesPageResult,
    },
    QueueItemIdentity {
        result: QueueItemIdentityResult,
    },
    QueueItemFragment {
        result: QueueItemFragmentResult,
    },
    QueueItemPage {
        result: QueueItemPageResult,
    },
    QueueEdit {
        result: QueueEditResult,
    },
    QueueMove {
        result: QueueMoveResult,
    },
    QueueRemoval {
        result: QueueRemovalResult,
    },
    PauseReason {
        event_sequence: i64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<Outcome>,
    },
    Sessions {
        sessions: Vec<SessionSummary>,
    },
    SessionCreated {
        session_id: String,
    },
    MessageQueued {
        session_id: String,
        message_id: String,
    },
    SessionHibernated {
        session_id: String,
    },
    SessionWoken {
        session_id: String,
    },
    Attention {
        items: Vec<AttentionItem>,
    },
    WorkspaceReview {
        review: WorkspaceFileReview,
    },
    RecoveryPathAcknowledged {
        path: String,
        status: WorkspaceFileReviewStatus,
    },
    RecoveryResumed {
        session_id: String,
    },
    ProviderShareUpdated {
        session_id: String,
    },
    QueuedTurnAssessment {
        status: QueuedTurnStatus,
    },
    ChatGptCatalogInstalled {
        model_count: u64,
    },
    /// The connection recorded an operator step. Nothing was mutated.
    OperatorStepRecorded,
    Events {
        batch: Box<SessionEventBatch>,
    },
    QueueAwareEvents {
        batch: Box<QueueAwareEventBatch>,
    },
    QueueMoveEvents {
        batch: Box<QueueMoveEventBatch>,
    },
    QueueEditEvents {
        batch: Box<QueueEditEventBatch>,
    },
    PauseOutcomeEvents {
        batch: Box<PauseOutcomeEventBatch>,
    },
    Attached {
        snapshot: Box<SessionSnapshot>,
    },
    Detached {
        remaining_attached_clients: u64,
    },
    Error {
        code: DaemonErrorCode,
    },
}

/// Event envelope metadata only; it contains no event payload or message identity.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QueueTimelineBatch {
    pub events: Vec<QueueTimelineEntry>,
    pub next_sequence: i64,
    pub has_more: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QueueTimelineEntry {
    pub sequence: i64,
    pub occurred_at_ms: i64,
    pub event_type: String,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case", deny_unknown_fields)]
pub enum QueueIdentitiesPageResult {
    Page {
        event_sequence: i64,
        index: u64,
        message_ids: Vec<String>,
        has_more: bool,
    },
    Conflict,
    InvalidCursor,
    IdentityTooLarge,
}

impl fmt::Debug for QueueIdentitiesPageResult {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("QueueIdentitiesPageResult([redacted])")
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case", deny_unknown_fields)]
pub enum QueueItemIdentityResult {
    Empty {
        event_sequence: i64,
    },
    Found {
        event_sequence: i64,
        index: u64,
        message_id: String,
        has_more: bool,
    },
    Conflict,
    InvalidCursor,
    IdentityTooLarge,
}

impl fmt::Debug for QueueItemIdentityResult {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("QueueItemIdentityResult([redacted])")
    }
}

/// One item at a session version; a conflict requires restarting from index zero.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case", deny_unknown_fields)]
pub enum QueueItemPageResult {
    Page {
        event_sequence: i64,
        index: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        item: Option<QueuedMessage>,
        has_more: bool,
    },
    Conflict,
    InvalidCursor,
    ItemTooLarge,
}

/// Fragments contain consecutive bytes of the JSON-serialized queued message.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case", deny_unknown_fields)]
pub enum QueueItemFragmentResult {
    Fragment {
        event_sequence: i64,
        index: u64,
        offset: u64,
        total_bytes: u64,
        bytes: Vec<u8>,
        has_more_items: bool,
    },
    NotQueued,
    Conflict,
    InvalidCursor,
    ContentRejected,
}

impl fmt::Debug for QueueItemFragmentResult {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("QueueItemFragmentResult([redacted])")
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case", deny_unknown_fields)]
pub enum QueueRemovalResult {
    Removed { event_sequence: i64 },
    Conflict,
    NotQueued,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case", deny_unknown_fields)]
pub enum QueueMoveResult {
    Moved { event_sequence: i64 },
    Conflict,
    NotQueued,
    NoChange,
    InvalidRequest,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case", deny_unknown_fields)]
pub enum QueueEditResult {
    Edited { event_sequence: i64 },
    Conflict,
    NotQueued,
    NoChange,
    InvalidRequest,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum SessionEvent {
    Queued {
        message_id: String,
    },
    Started {
        message_id: String,
    },
    Resumed {
        message_id: String,
    },
    Paused {
        reason: Outcome,
    },
    ApprovalInvalidated {
        approval_id: String,
    },
    InterventionApplied {
        message_id: String,
    },
    Completed {
        message_id: String,
        outcome: Outcome,
    },
}
