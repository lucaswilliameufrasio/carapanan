use std::{
    collections::{HashMap, HashSet},
    error::Error,
    io,
    path::{Path, PathBuf},
};

use carapana_daemon::{IpcAttachment, ipc_request, read_queue_item};
use carapana_protocol::{
    AttentionItem, Autonomy, DaemonRequest, DaemonResponse, DaemonSessionEvent, Envelope,
    MAX_QUEUED_MESSAGE_BYTES, MAX_SELECTION_FIELD_BYTES, MAX_WORKSPACE_PATH_BYTES, MessageOrigin,
    Outcome, PauseOutcomeEvent, PauseOutcomeEventRecord, QueueAwareEvent, QueueEditEvent,
    QueueEditEventRecord, QueueMoveEvent, QueuedTurnStatus, Selection, SessionEventRecord,
    SessionSnapshot, SessionSummary, WorkMode, WorkspaceFileReview, WorkspaceFileReviewStatus,
};
use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyModifiers};
use ratatui::{
    Frame, Terminal,
    backend::CrosstermBackend,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Text},
    widgets::{Block, Borders, Clear, Paragraph, Wrap},
};

struct App {
    socket_path: PathBuf,
    sessions: Vec<SessionSummary>,
    attention: Vec<AttentionItem>,
    attention_state: AttentionState,
    selected: Option<usize>,
    detail: Option<SessionSnapshot>,
    queue_browse: QueueBrowse,
    queue_mutation_requires_refresh: bool,
    queue_refresh_floor: HashMap<String, i64>,
    lifecycle_requires_refresh: HashMap<String, i64>,
    pause_reason: PauseReasonView,
    workspace_review: Option<WorkspaceFileReview>,
    selected_review_file: usize,
    dialog: DialogState,
    notice: Option<String>,
    detail_scroll: usize,
    event_mode: bool,
    events: Vec<TuiEventRecord>,
    event_feed: EventFeed,
    event_cursor: i64,
    event_has_more: bool,
    error: Option<String>,
    /// Minted for this TUI process. It is not written into IPC requests.
    operator: carapana_core::command_approval::LocalOperatorDesk,
}

const QUEUE_BROWSE_ITEM_BUDGET: usize = 1024 * 1024;

enum QueueBrowse {
    Closed,
    Timeline {
        session_id: String,
        after: i64,
        previous_cursors: Vec<i64>,
        filter_index: usize,
        max_scroll: std::cell::Cell<usize>,
        batch: carapana_protocol::QueueTimelineBatch,
    },
    Empty {
        session_id: String,
        sequence: i64,
    },
    Oversized {
        session_id: String,
        index: u64,
        sequence: i64,
        message_id: String,
        has_more: bool,
        stale: bool,
    },
    Viewing {
        session_id: String,
        index: u64,
        sequence: i64,
        item: carapana_protocol::QueuedMessage,
        has_more: bool,
        stale: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EventFeed {
    Unknown,
    PauseOutcomes,
    Full,
    Legacy,
}

type EventPage = (Vec<TuiEventRecord>, i64, bool);

fn fetch_event_page_with_fallback(
    selected: EventFeed,
    mut fetch: impl FnMut(EventFeed) -> Result<EventPage, Box<dyn Error>>,
) -> Result<(EventFeed, EventPage), Box<dyn Error>> {
    if selected != EventFeed::Unknown {
        return fetch(selected).map(|page| (selected, page));
    }
    match fetch(EventFeed::PauseOutcomes) {
        Ok(page) => Ok((EventFeed::PauseOutcomes, page)),
        Err(_) => match fetch(EventFeed::Full) {
            Ok(page) => Ok((EventFeed::Full, page)),
            Err(_) => fetch(EventFeed::Legacy).map(|page| (EventFeed::Legacy, page)),
        },
    }
}

#[derive(Debug)]
struct TuiEventRecord {
    sequence: i64,
    occurred_at_ms: i64,
    event: TuiEvent,
}

#[derive(Debug)]
enum TuiEvent {
    Existing(DaemonSessionEvent),
    Queued {
        message_id: String,
    },
    Removed {
        message_id: String,
    },
    Moved {
        message_id: String,
        before_message_id: Option<String>,
    },
    Edited {
        message_id: String,
    },
    PausedForOutcome {
        message_id: String,
        outcome: Outcome,
    },
}

impl From<DaemonSessionEvent> for TuiEvent {
    fn from(event: DaemonSessionEvent) -> Self {
        match event {
            DaemonSessionEvent::MessageQueued { message } => Self::Queued {
                message_id: message.id,
            },
            event => Self::Existing(event),
        }
    }
}

impl From<SessionEventRecord> for TuiEventRecord {
    fn from(record: SessionEventRecord) -> Self {
        Self {
            sequence: record.sequence,
            occurred_at_ms: record.occurred_at_ms,
            event: TuiEvent::from(record.event),
        }
    }
}

impl From<QueueEditEventRecord> for TuiEventRecord {
    fn from(record: QueueEditEventRecord) -> Self {
        let event = match record.event {
            QueueEditEvent::MessageEdited { message } => TuiEvent::Edited {
                message_id: message.id,
            },
            QueueEditEvent::Existing {
                event:
                    QueueMoveEvent::MessageMoved {
                        message_id,
                        before_message_id,
                    },
            } => TuiEvent::Moved {
                message_id,
                before_message_id,
            },
            QueueEditEvent::Existing {
                event:
                    QueueMoveEvent::Existing {
                        event: QueueAwareEvent::MessageRemoved { message_id },
                    },
            } => TuiEvent::Removed { message_id },
            QueueEditEvent::Existing {
                event:
                    QueueMoveEvent::Existing {
                        event: QueueAwareEvent::Existing { event },
                    },
            } => TuiEvent::from(event),
        };
        Self {
            sequence: record.sequence,
            occurred_at_ms: record.occurred_at_ms,
            event,
        }
    }
}

impl From<PauseOutcomeEventRecord> for TuiEventRecord {
    fn from(record: PauseOutcomeEventRecord) -> Self {
        match record.event {
            PauseOutcomeEvent::Existing { event } => Self::from(QueueEditEventRecord {
                sequence: record.sequence,
                occurred_at_ms: record.occurred_at_ms,
                event,
            }),
            PauseOutcomeEvent::PausedForOutcome {
                message_id,
                outcome,
            } => Self {
                sequence: record.sequence,
                occurred_at_ms: record.occurred_at_ms,
                event: TuiEvent::PausedForOutcome {
                    message_id,
                    outcome,
                },
            },
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AttentionState {
    Unavailable,
    Current,
    RecoveryOnly,
    Stale,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PauseReasonView {
    Unavailable,
    Stale,
    Current(Option<Outcome>),
}

pub(super) fn pause_reason_view(
    sequence: i64,
    response: Result<Envelope<DaemonResponse>, carapana_daemon::IpcError>,
) -> PauseReasonView {
    match response {
        Ok(response) => match response.payload {
            DaemonResponse::PauseReason {
                event_sequence,
                reason,
            } if event_sequence <= 0 || reason == Some(Outcome::Success) => {
                PauseReasonView::Unavailable
            }
            DaemonResponse::PauseReason {
                event_sequence,
                reason,
            } if event_sequence == sequence => PauseReasonView::Current(reason),
            DaemonResponse::PauseReason { .. } => PauseReasonView::Stale,
            _ => PauseReasonView::Unavailable,
        },
        Err(_) => PauseReasonView::Unavailable,
    }
}

impl PauseReasonView {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Current(Some(Outcome::Failure)) => "failure",
            Self::Current(Some(Outcome::ValidationIncomplete)) => "validation incomplete",
            Self::Current(Some(Outcome::ApprovalPending)) => "approval pending",
            Self::Current(Some(Outcome::Success)) => "invalid response",
            Self::Current(None) => "not recorded",
            Self::Stale => "state changed; refresh",
            Self::Unavailable => "unavailable",
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
enum DialogState {
    None,
    AcknowledgePath {
        session_id: String,
        path: String,
        status: WorkspaceFileReviewStatus,
    },
    ConfirmResume {
        session_id: String,
    },
    SelectQueueRemoval {
        session_id: String,
        expected_sequence: i64,
        message_ids: Vec<String>,
        selected: usize,
    },
    ConfirmQueueRemoval {
        session_id: String,
        message_id: String,
        expected_sequence: i64,
        id_page: usize,
        id_scroll: u16,
    },
    SelectQueueMove {
        session_id: String,
        expected_sequence: i64,
        message_ids: Vec<String>,
        selected: usize,
    },
    SelectPagedMove {
        session_id: String,
        expected_sequence: i64,
        message_id: String,
        candidate_id: String,
        index: u64,
        has_more: bool,
    },
    ConfirmQueueMove {
        session_id: String,
        expected_sequence: i64,
        message_id: String,
        targets: Vec<String>,
        destination: usize,
    },
    SelectQueueEdit {
        session_id: String,
        expected_sequence: i64,
        message_ids: Vec<String>,
        selected: usize,
    },
    QueueEdit {
        draft: QueueEditDraft,
        phase: QueueEditPhase,
    },
    CreateWorkspace {
        input: String,
    },
    CreateUncertain {
        input: String,
        phase: CreateUncertainPhase,
    },
    QueueMessage {
        session_id: String,
        stage: QueueStage,
        input: String,
        draft: QueueDraft,
    },
    ConfirmQueueDraftDiscard {
        session_id: String,
        stage: QueueStage,
        input: String,
        draft: QueueDraft,
    },
    ConfirmProviderShare {
        session_id: String,
        provider: String,
        revoke: bool,
    },
}

impl std::fmt::Debug for DialogState {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let name = match self {
            Self::None => "None",
            Self::AcknowledgePath { .. } => "AcknowledgePath",
            Self::ConfirmResume { .. } => "ConfirmResume",
            Self::SelectQueueRemoval { .. } => "SelectQueueRemoval",
            Self::ConfirmQueueRemoval { .. } => "ConfirmQueueRemoval",
            Self::SelectQueueMove { .. } => "SelectQueueMove",
            Self::SelectPagedMove { .. } => "SelectPagedMove",
            Self::ConfirmQueueMove { .. } => "ConfirmQueueMove",
            Self::SelectQueueEdit { .. } => "SelectQueueEdit",
            Self::QueueEdit { .. } => "QueueEdit",
            Self::CreateWorkspace { .. } => "CreateWorkspace",
            Self::CreateUncertain { .. } => "CreateUncertain",
            Self::QueueMessage { .. } => "QueueMessage",
            Self::ConfirmQueueDraftDiscard { .. } => "ConfirmQueueDraftDiscard",
            Self::ConfirmProviderShare { .. } => "ConfirmProviderShare",
        };
        write!(formatter, "{name} {{ fields: [redacted] }}")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CreateUncertainPhase {
    Refresh,
    Inspect,
    ConfirmRetry,
    ConfirmDiscard,
}

#[derive(Clone, PartialEq, Eq)]
struct QueueEditDraft {
    session_id: String,
    message_id: String,
    expected_sequence: i64,
    text: String,
    selection: Selection,
    preview_scroll: u16,
    cursor_byte: usize,
    follow_cursor: bool,
    last_rendered_scroll: std::cell::Cell<u16>,
}

impl std::fmt::Debug for QueueEditDraft {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("QueueEditDraft { fields: [redacted] }")
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum QueueEditPhase {
    Editing,
    Selection {
        field: QueueSelectionField,
        input: SelectionEditInput,
        original: SelectionEditOriginal,
    },
    Confirm,
    Recovery {
        refreshed: bool,
    },
    Inspect,
    ConfirmRequeue,
    ConfirmDiscard {
        previous: Box<QueueEditPhase>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum QueueSelectionField {
    Profile,
    Work,
    Autonomy,
    Provider,
    Model,
    Variant,
}

#[derive(Clone, PartialEq, Eq)]
struct SelectionEditInput(String);

#[derive(Clone, PartialEq, Eq)]
struct SelectionEditOriginal(Selection);

impl std::fmt::Debug for SelectionEditOriginal {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("SelectionEditOriginal([redacted])")
    }
}

impl std::fmt::Debug for SelectionEditInput {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("SelectionEditInput([redacted])")
    }
}

impl QueueSelectionField {
    fn value(self, selection: &Selection) -> String {
        match self {
            Self::Profile => selection.profile.clone(),
            Self::Work => match selection.work {
                WorkMode::Plan => "plan",
                WorkMode::Execute => "execute",
            }
            .into(),
            Self::Autonomy => match selection.autonomy {
                Autonomy::Ask => "ask",
                Autonomy::Auto => "auto",
                Autonomy::Yolo => "yolo",
            }
            .into(),
            Self::Provider => selection.provider.clone(),
            Self::Model => selection.model.clone(),
            Self::Variant => selection.variant.clone(),
        }
    }

    fn apply(self, selection: &mut Selection, input: &str) -> Result<Option<Self>, &'static str> {
        match self {
            Self::Work => {
                selection.work = match input.trim() {
                    "plan" => WorkMode::Plan,
                    "execute" => WorkMode::Execute,
                    _ => return Err("work must be `plan` or `execute`"),
                };
                Ok(Some(Self::Autonomy))
            }
            Self::Autonomy => {
                selection.autonomy = match input.trim() {
                    "ask" => Autonomy::Ask,
                    "auto" => Autonomy::Auto,
                    "yolo" => Autonomy::Yolo,
                    _ => return Err("autonomy must be `ask`, `auto`, or `yolo`"),
                };
                Ok(Some(Self::Provider))
            }
            field => {
                if !valid_selection_value(input) {
                    return Err("selection field must not be blank and must fit 256 bytes");
                }
                match field {
                    Self::Profile => {
                        selection.profile = input.into();
                        Ok(Some(Self::Work))
                    }
                    Self::Provider => {
                        selection.provider = input.into();
                        Ok(Some(Self::Model))
                    }
                    Self::Model => {
                        selection.model = input.into();
                        Ok(Some(Self::Variant))
                    }
                    Self::Variant => {
                        selection.variant = input.into();
                        Ok(None)
                    }
                    Self::Work | Self::Autonomy => unreachable!(),
                }
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum QueueStage {
    Text,
    Profile,
    Work,
    Autonomy,
    Provider,
    Model,
    Variant,
    Confirm,
    Uncertain,
    Inspect,
    ConfirmRetry,
    ConfirmUncertainDiscard,
}

#[derive(Clone, Default, PartialEq, Eq)]
struct QueueDraft {
    text: String,
    profile: String,
    work: Option<WorkMode>,
    autonomy: Option<Autonomy>,
    provider: String,
    model: String,
    variant: String,
}

impl std::fmt::Debug for QueueDraft {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("QueueDraft { fields: [redacted] }")
    }
}

impl App {
    fn new(socket_path: &Path) -> Self {
        Self {
            socket_path: socket_path.to_owned(),
            sessions: Vec::new(),
            attention: Vec::new(),
            attention_state: AttentionState::Unavailable,
            selected: Some(0),
            detail: None,
            queue_browse: QueueBrowse::Closed,
            queue_mutation_requires_refresh: false,
            queue_refresh_floor: HashMap::new(),
            lifecycle_requires_refresh: HashMap::new(),
            pause_reason: PauseReasonView::Unavailable,
            workspace_review: None,
            selected_review_file: 0,
            dialog: DialogState::None,
            notice: None,
            detail_scroll: 0,
            event_mode: false,
            events: Vec::new(),
            event_feed: EventFeed::Unknown,
            event_cursor: 0,
            event_has_more: false,
            error: None,
            operator: carapana_core::command_approval::LocalOperatorDesk::mint(),
        }
    }

    /// Record an operator step, then run `effect` while that approval is alive.
    /// Empty scope still runs the effect. The recorded step is not a click.
    /// Nothing is serialized.
    fn with_operator<T>(
        &mut self,
        workspace: &str,
        task: &str,
        action: &'static str,
        subject: &str,
        effect: impl FnOnce(&mut Self) -> T,
    ) -> Result<T, carapana_core::command_approval::LocalControlError> {
        let operator = self.operator.clone();
        match operator.confirm_operator(action, subject) {
            Ok(grant) => carapana_core::command_approval::with_operator_grant(
                &operator,
                grant,
                workspace,
                task,
                action,
                subject,
                || effect(self),
            ),
            Err(_) => carapana_core::command_approval::with_local_control(
                &operator,
                workspace,
                task,
                action,
                subject,
                || effect(self),
            ),
        }
    }

    fn refresh(&mut self) {
        let result = (|| {
            let sessions = match ipc_request(
                &self.socket_path,
                Envelope::new(DaemonRequest::ListSessions {}),
            )?
            .payload
            {
                DaemonResponse::Sessions { sessions } => sessions,
                _ => return Err("unexpected sessions response".into()),
            };
            let extended = ipc_request(
                &self.socket_path,
                Envelope::new(DaemonRequest::ListAttentionExtended {}),
            );
            let (attention, degraded) = match extended {
                Ok(Envelope {
                    payload: DaemonResponse::Attention { items },
                    ..
                }) => (items, false),
                _ => match ipc_request(
                    &self.socket_path,
                    Envelope::new(DaemonRequest::ListAttention {}),
                )?
                .payload
                {
                    DaemonResponse::Attention { items } => (items, true),
                    _ => return Err("unexpected attention response".into()),
                },
            };
            Ok::<_, Box<dyn Error>>((sessions, attention, degraded))
        })();

        match result {
            Ok((sessions, attention, degraded)) => {
                let selected_id = self
                    .selected
                    .and_then(|index| self.sessions.get(index))
                    .map(|item| item.session_id.as_str());
                let selected = match selected_id {
                    Some(id) => sessions.iter().position(|item| item.session_id == id),
                    None if self.selected.is_some() && self.sessions.is_empty() => Some(0),
                    None => None,
                };
                self.sessions = sessions;
                self.attention = attention;
                self.selected = selected;
                self.attention_state = if degraded {
                    AttentionState::RecoveryOnly
                } else {
                    AttentionState::Current
                };
                self.error = None;
            }
            Err(error) => {
                if self.attention_state != AttentionState::Unavailable {
                    self.attention_state = AttentionState::Stale;
                }
                self.error = Some(error.to_string());
            }
        }
    }

    fn open_selected(&mut self) {
        let Some(session_id) = self
            .sessions
            .get(self.selected.unwrap_or(usize::MAX))
            .map(|session| session.session_id.clone())
        else {
            return;
        };
        match IpcAttachment::attach(&self.socket_path, session_id.clone()) {
            Ok(attachment) => {
                let snapshot = attachment.snapshot().clone();
                match attachment.detach() {
                    Ok(_) => {
                        if snapshot.session_id != session_id {
                            self.error = Some("daemon returned an invalid session snapshot".into());
                            return;
                        }
                        if self
                            .lifecycle_requires_refresh
                            .get(&snapshot.session_id)
                            .is_some_and(|sequence| snapshot.event_sequence < *sequence)
                        {
                            self.error = Some("session snapshot is older than the uncertain operation; refresh and inspect".into());
                            return;
                        }
                        if self
                            .queue_refresh_floor
                            .get(&snapshot.session_id)
                            .is_some_and(|floor| snapshot.event_sequence < *floor)
                        {
                            self.error = Some("session snapshot is older than the uncertain queue operation; refresh and inspect".into());
                            return;
                        }
                        self.pause_reason = pause_reason_view(
                            snapshot.event_sequence,
                            ipc_request(
                                &self.socket_path,
                                Envelope::new(DaemonRequest::InspectPauseReason {
                                    session_id: snapshot.session_id.clone(),
                                }),
                            ),
                        );
                        self.lifecycle_requires_refresh.remove(&snapshot.session_id);
                        self.queue_refresh_floor.remove(&snapshot.session_id);
                        self.detail = Some(snapshot);
                        self.queue_mutation_requires_refresh = false;
                        self.workspace_review = None;
                        self.detail_scroll = 0;
                        self.event_mode = false;
                        self.events.clear();
                        self.event_feed = EventFeed::Unknown;
                        self.event_cursor = 0;
                        self.event_has_more = false;
                        self.error = None;
                    }
                    Err(error) => self.error = Some(error.to_string()),
                }
            }
            Err(error) => self.error = Some(error.to_string()),
        }
    }

    fn load_event_page(&mut self) {
        let Some(session_id) = self
            .detail
            .as_ref()
            .map(|snapshot| snapshot.session_id.clone())
        else {
            return;
        };
        let fetch = |feed| -> Result<(Vec<TuiEventRecord>, i64, bool), Box<dyn Error>> {
            let mut attachment = IpcAttachment::attach(&self.socket_path, &session_id)?;
            let result = match feed {
                EventFeed::PauseOutcomes => attachment
                    .events_after_with_pause_outcomes(self.event_cursor)
                    .map(|batch| {
                        (
                            batch.events.into_iter().map(TuiEventRecord::from).collect(),
                            batch.next_sequence,
                            batch.has_more,
                        )
                    }),
                EventFeed::Full => attachment
                    .events_after_with_queue_edits(self.event_cursor)
                    .map(|batch| {
                        (
                            batch.events.into_iter().map(TuiEventRecord::from).collect(),
                            batch.next_sequence,
                            batch.has_more,
                        )
                    }),
                EventFeed::Legacy => attachment.events_after(self.event_cursor).map(|batch| {
                    (
                        batch.events.into_iter().map(TuiEventRecord::from).collect(),
                        batch.next_sequence,
                        batch.has_more,
                    )
                }),
                EventFeed::Unknown => unreachable!("feed must be selected before request"),
            };
            let detached = attachment.detach();
            let page = result?;
            detached?;
            Ok(page)
        };
        let result = fetch_event_page_with_fallback(self.event_feed, fetch);
        match result {
            Ok((feed, (events, cursor, has_more))) => {
                self.event_feed = feed;
                self.events.extend(events);
                self.event_cursor = cursor;
                self.event_has_more = has_more;
                self.detail_scroll = 0;
                self.error = None;
            }
            Err(error) => self.error = Some(error.to_string()),
        }
    }

    fn review_workspace(&mut self) {
        let Some(session_id) = self
            .detail
            .as_ref()
            .map(|snapshot| snapshot.session_id.clone())
        else {
            return;
        };
        self.workspace_review = None;
        match ipc_request(
            &self.socket_path,
            Envelope::new(DaemonRequest::ReviewWorkspace { session_id }),
        )
        .map(|response| response.payload)
        {
            Ok(DaemonResponse::WorkspaceReview { review }) => {
                self.selected_review_file = self
                    .selected_review_file
                    .min(review.files.len().saturating_sub(1));
                self.workspace_review = Some(review);
                self.detail_scroll = 0;
                self.error = None;
            }
            Ok(_) => self.error = Some("unexpected workspace review response".into()),
            Err(error) => self.error = Some(error.to_string()),
        }
    }

    fn refresh_detail(&mut self) {
        let Some(session_id) = self
            .detail
            .as_ref()
            .map(|snapshot| snapshot.session_id.clone())
        else {
            return;
        };
        match IpcAttachment::attach(&self.socket_path, session_id.clone()) {
            Ok(attachment) => {
                let snapshot = attachment.snapshot().clone();
                match attachment.detach() {
                    Ok(_) => {
                        if snapshot.session_id != session_id {
                            self.error = Some("daemon returned an invalid session snapshot".into());
                            return;
                        }
                        if self.queue_mutation_requires_refresh
                            && self.detail.as_ref().is_some_and(|current| {
                                snapshot.event_sequence < current.event_sequence
                            })
                        {
                            self.error = Some("session snapshot is older than the uncertain queue operation; refresh and inspect".into());
                            return;
                        }
                        if self
                            .queue_refresh_floor
                            .get(&snapshot.session_id)
                            .is_some_and(|floor| snapshot.event_sequence < *floor)
                        {
                            self.error = Some("session snapshot is older than the uncertain queue operation; refresh and inspect".into());
                            return;
                        }
                        if self
                            .lifecycle_requires_refresh
                            .get(&snapshot.session_id)
                            .is_some_and(|sequence| snapshot.event_sequence < *sequence)
                        {
                            self.error = Some("session snapshot is older than the uncertain operation; refresh and inspect".into());
                            return;
                        }
                        self.pause_reason = pause_reason_view(
                            snapshot.event_sequence,
                            ipc_request(
                                &self.socket_path,
                                Envelope::new(DaemonRequest::InspectPauseReason {
                                    session_id: snapshot.session_id.clone(),
                                }),
                            ),
                        );
                        self.lifecycle_requires_refresh.remove(&snapshot.session_id);
                        self.queue_refresh_floor.remove(&snapshot.session_id);
                        self.detail = Some(snapshot);
                        self.workspace_review = None;
                        self.queue_mutation_requires_refresh = false;
                        self.error = None;
                    }
                    Err(error) => {
                        self.pause_reason = PauseReasonView::Stale;
                        self.error = Some(error.to_string());
                    }
                }
            }
            Err(error) => {
                self.pause_reason = PauseReasonView::Stale;
                self.error = Some(error.to_string());
            }
        }
    }

    fn begin_provider_share(&mut self, revoke: bool) {
        let Some(snapshot) = self.detail.as_ref() else {
            return;
        };
        let provider = snapshot
            .active_message
            .as_ref()
            .or(snapshot.queued_messages.first())
            .map(|message| message.selection.provider.clone());
        let Some(provider) = provider else {
            self.error =
                Some("queue a message before choosing a provider; nothing was sent".into());
            return;
        };
        if carapana_storage::release_is_restricted(provider.as_bytes()) {
            self.error = Some("provider id contains protected content; nothing was sent".into());
            return;
        }
        let session_id = snapshot.session_id.clone();
        self.error = None;
        self.dialog = DialogState::ConfirmProviderShare {
            session_id,
            provider,
            revoke,
        };
    }

    fn submit_provider_share(&mut self, session_id: String, provider: String, revoke: bool) {
        let (task, action) = if revoke {
            ("share-revoke", "revoke-provider-share")
        } else {
            ("share-confirm", "confirm-provider-share")
        };
        let response = match self.with_operator(&session_id, task, action, &provider, |app| {
            let request = if revoke {
                DaemonRequest::RevokeProviderShare {
                    session_id: session_id.clone(),
                    provider: provider.clone(),
                }
            } else {
                DaemonRequest::ConfirmProviderShare {
                    session_id: session_id.clone(),
                    provider: provider.clone(),
                }
            };
            ipc_request(&app.socket_path, Envelope::new(request))
        }) {
            Ok(response) => response,
            Err(_) => {
                self.dialog = DialogState::ConfirmProviderShare {
                    session_id,
                    provider,
                    revoke,
                };
                self.error =
                    Some("local control rejected this confirmation; nothing was sent".into());
                return;
            }
        };
        match response.map(|response| response.payload) {
            Ok(DaemonResponse::ProviderShareUpdated {
                session_id: returned_id,
            }) if returned_id == session_id => {
                self.error = None;
                self.notice = Some(self.provider_share_assessment(&session_id, &provider, revoke));
            }
            Ok(DaemonResponse::Error { code }) => {
                self.error = Some(format!(
                    "provider share was not recorded: {code:?}; nothing was sent"
                ));
            }
            Ok(_) | Err(_) => {
                self.error = Some(
                    "provider share outcome may be uncertain; nothing further was sent".into(),
                );
            }
        }
    }

    fn provider_share_assessment(&self, session_id: &str, provider: &str, revoke: bool) -> String {
        let Some(message_id) = self.share_message_id(session_id, provider) else {
            return if revoke {
                "The allowance was forgotten, but the queued message could not be assessed. Nothing was sent.".into()
            } else {
                "The allowance was recorded, but the queued message could not be assessed. Nothing was sent.".into()
            };
        };
        let response = ipc_request(
            &self.socket_path,
            Envelope::new(DaemonRequest::AssessQueuedTurn {
                session_id: session_id.to_owned(),
                message_id,
            }),
        );
        match response {
            Ok(response) => match response.payload {
                DaemonResponse::QueuedTurnAssessment { status } => {
                    queued_turn_assessment_sentence(status).to_owned()
                }
                DaemonResponse::Error { code } => format!(
                    "provider share was updated, but assessment failed: {code:?}; nothing was sent"
                ),
                _ => "provider share was updated, but assessment was uncertain; nothing was sent"
                    .into(),
            },
            Err(_) => "provider share was updated, but assessment failed; nothing was sent".into(),
        }
    }

    fn share_message_id(&self, session_id: &str, provider: &str) -> Option<String> {
        let snapshot = self.detail.as_ref()?;
        if snapshot.session_id != session_id {
            return None;
        }
        let message = snapshot
            .active_message
            .as_ref()
            .or(snapshot.queued_messages.first())?;
        if message.selection.provider != provider {
            return None;
        }
        Some(message.id.clone())
    }

    fn hibernate_selected(&mut self) {
        let Some(snapshot) = self.detail.as_ref() else {
            return;
        };
        if self
            .lifecycle_requires_refresh
            .contains_key(&snapshot.session_id)
        {
            self.error = Some("refresh and inspect this session before retry".into());
            return;
        }
        if snapshot.status != carapana_protocol::SessionStatus::Paused
            || snapshot.active_message.is_some()
            || snapshot.recovery_needs_revalidation
            || snapshot.active_work_uncertain
        {
            self.error = Some("only an idle paused session can be hibernated".into());
            return;
        }
        let session_id = snapshot.session_id.clone();
        let event_sequence = snapshot.event_sequence;
        let response =
            match self.with_operator(&session_id, "hibernate", "hibernate", &session_id, |app| {
                ipc_request(
                    &app.socket_path,
                    Envelope::new(DaemonRequest::HibernateSession {
                        session_id: session_id.clone(),
                    }),
                )
            }) {
                Ok(response) => response,
                Err(_) => {
                    self.error =
                        Some("local control rejected this confirmation; nothing was sent".into());
                    return;
                }
            };
        match response.map(|response| response.payload) {
            Ok(DaemonResponse::SessionHibernated {
                session_id: returned_id,
            }) if returned_id == session_id => {
                self.refresh();
                self.refresh_detail();
                self.notice = Some(
                    "Session hibernated; queue is preserved and no resources or processes were changed."
                        .into(),
                );
            }
            Ok(DaemonResponse::Error { code }) => {
                self.lifecycle_requires_refresh
                    .insert(session_id, event_sequence);
                self.error = Some(format!(
                    "session hibernation failed: {code:?}; outcome may be uncertain; refresh and inspect before retry"
                ));
            }
            Ok(_) | Err(_) => {
                self.lifecycle_requires_refresh
                    .insert(session_id, event_sequence);
                self.error = Some(
                    "hibernation outcome may be uncertain; refresh and inspect before retry".into(),
                )
            }
        }
    }

    fn wake_selected(&mut self) {
        let Some(snapshot) = self.detail.as_ref() else {
            return;
        };
        if self
            .lifecycle_requires_refresh
            .contains_key(&snapshot.session_id)
        {
            self.error = Some("refresh and inspect this session before retry".into());
            return;
        }
        if snapshot.status != carapana_protocol::SessionStatus::Hibernated {
            self.error = Some("only a hibernated session can be woken".into());
            return;
        }
        let session_id = snapshot.session_id.clone();
        let event_sequence = snapshot.event_sequence;
        let response = match self.with_operator(&session_id, "wake", "wake", &session_id, |app| {
            ipc_request(
                &app.socket_path,
                Envelope::new(DaemonRequest::WakeSession {
                    session_id: session_id.clone(),
                }),
            )
        }) {
            Ok(response) => response,
            Err(_) => {
                self.error =
                    Some("local control rejected this confirmation; nothing was sent".into());
                return;
            }
        };
        match response.map(|response| response.payload) {
            Ok(DaemonResponse::SessionWoken {
                session_id: returned_id,
            }) if returned_id == session_id => {
                self.refresh();
                self.refresh_detail();
                self.notice = Some(
                    "Session is paused again; queue is preserved and no work was started.".into(),
                );
            }
            Ok(DaemonResponse::Error { code }) => {
                self.lifecycle_requires_refresh
                    .insert(session_id, event_sequence);
                self.error = Some(format!(
                    "session wake failed: {code:?}; outcome may be uncertain; refresh and inspect before retry"
                ));
            }
            Ok(_) | Err(_) => {
                self.lifecycle_requires_refresh
                    .insert(session_id, event_sequence);
                self.error =
                    Some("wake outcome may be uncertain; refresh and inspect before retry".into())
            }
        }
    }

    fn acknowledge_selected_path(&mut self) {
        let Some(snapshot) = self.detail.as_ref() else {
            return;
        };
        if self
            .lifecycle_requires_refresh
            .contains_key(&snapshot.session_id)
        {
            self.error = Some("refresh and inspect this session before retry".into());
            return;
        }
        if !snapshot.recovery_needs_revalidation {
            self.error = Some("session has no pending recovery review".into());
            return;
        }
        let Some(file) = self
            .workspace_review
            .as_ref()
            .and_then(|review| review.files.get(self.selected_review_file))
        else {
            self.error = Some("review a workspace path before acknowledging it".into());
            return;
        };
        if !matches!(
            file.status,
            WorkspaceFileReviewStatus::Changed
                | WorkspaceFileReviewStatus::Missing
                | WorkspaceFileReviewStatus::TooLarge
        ) {
            self.error =
                Some("only changed, missing, or too-large paths need acknowledgment".into());
            return;
        }
        self.dialog = DialogState::AcknowledgePath {
            session_id: snapshot.session_id.clone(),
            path: file.path.clone(),
            status: file.status,
        };
        self.error = None;
    }

    fn begin_recovery_resume(&mut self) {
        let Some(snapshot) = self.detail.as_ref() else {
            return;
        };
        if self
            .lifecycle_requires_refresh
            .contains_key(&snapshot.session_id)
        {
            self.error = Some("refresh and inspect this session before retry".into());
            return;
        }
        if !snapshot.recovery_needs_revalidation {
            self.error = Some("session has no pending recovery review".into());
            return;
        }
        let session_id = snapshot.session_id.clone();
        self.review_workspace();
        if self.workspace_review.is_some() && self.error.is_none() {
            self.dialog = DialogState::ConfirmResume { session_id };
        }
    }

    fn confirm_recovery_dialog(&mut self) {
        let dialog = std::mem::replace(&mut self.dialog, DialogState::None);
        match dialog {
            DialogState::None => {}
            DialogState::AcknowledgePath {
                session_id,
                path,
                status,
            } => {
                let response = match self.with_operator(
                    &session_id,
                    "recovery-ack",
                    "acknowledge-recovery",
                    &path,
                    |app| {
                        ipc_request(
                            &app.socket_path,
                            Envelope::new(DaemonRequest::AcknowledgeRecoveryPath {
                                session_id: session_id.clone(),
                                path: path.clone(),
                            }),
                        )
                    },
                ) {
                    Ok(response) => response,
                    Err(_) => {
                        self.error = Some(
                            "local control rejected this confirmation; nothing was sent".into(),
                        );
                        self.dialog = DialogState::AcknowledgePath {
                            session_id,
                            path,
                            status,
                        };
                        return;
                    }
                };
                let recovery_sequence = self
                    .detail
                    .as_ref()
                    .filter(|snapshot| snapshot.session_id == session_id)
                    .map(|snapshot| snapshot.event_sequence);
                match response.map(|response| response.payload) {
                    Ok(DaemonResponse::RecoveryPathAcknowledged {
                        path: returned_path,
                        ..
                    }) if Path::new(&returned_path) == Path::new(&path) => {
                        self.lifecycle_requires_refresh
                            .insert(session_id, recovery_sequence.unwrap_or(0));
                        self.workspace_review = None;
                        self.error = Some(
                            "recovery acknowledged; refresh and inspect before continuing".into(),
                        );
                        self.refresh_detail();
                        if self.error.is_none() {
                            self.review_workspace();
                        } else {
                            self.error = Some(
                                "recovery acknowledged; refresh and inspect before continuing"
                                    .into(),
                            );
                        }
                    }
                    Ok(_) | Err(_) => {
                        self.lifecycle_requires_refresh
                            .insert(session_id, recovery_sequence.unwrap_or(0));
                        self.error = Some("recovery path acknowledgment failed; outcome may be uncertain; refresh and inspect before retry".into());
                    }
                }
            }
            DialogState::ConfirmResume { session_id } => {
                let response = match self.with_operator(
                    &session_id,
                    "recovery-resume",
                    "resume-recovered",
                    &session_id,
                    |app| {
                        ipc_request(
                            &app.socket_path,
                            Envelope::new(DaemonRequest::ResumeRecovered {
                                session_id: session_id.clone(),
                            }),
                        )
                    },
                ) {
                    Ok(response) => response,
                    Err(_) => {
                        self.error = Some(
                            "local control rejected this confirmation; nothing was sent".into(),
                        );
                        self.dialog = DialogState::ConfirmResume { session_id };
                        return;
                    }
                };
                let recovery_sequence = self
                    .detail
                    .as_ref()
                    .filter(|snapshot| snapshot.session_id == session_id)
                    .map(|snapshot| snapshot.event_sequence);
                match response.map(|response| response.payload) {
                    Ok(DaemonResponse::RecoveryResumed {
                        session_id: returned_id,
                    }) if returned_id == session_id => {
                        self.lifecycle_requires_refresh
                            .insert(session_id, recovery_sequence.unwrap_or(0));
                        self.workspace_review = None;
                        self.refresh();
                        if self.error.is_none() {
                            self.refresh_detail();
                        }
                        if self.error.is_some() {
                            self.error = Some(
                                "recovery resumed; refresh and inspect before continuing".into(),
                            );
                        }
                    }
                    Ok(_) | Err(_) => {
                        self.lifecycle_requires_refresh
                            .insert(session_id, recovery_sequence.unwrap_or(0));
                        self.error = Some("recovery resume failed; outcome may be uncertain; refresh and inspect before retry".into());
                    }
                }
            }
            other => self.dialog = other,
        }
    }

    fn begin_create_workspace(&mut self) {
        self.dialog = DialogState::CreateWorkspace {
            input: String::new(),
        };
        self.error = None;
        self.notice = None;
    }

    fn begin_queue_message(&mut self) {
        let Some(session_id) = self
            .detail
            .as_ref()
            .map(|snapshot| snapshot.session_id.clone())
        else {
            return;
        };
        self.dialog = DialogState::QueueMessage {
            session_id,
            stage: QueueStage::Text,
            input: String::new(),
            draft: QueueDraft::default(),
        };
        self.error = None;
        self.notice = None;
    }

    fn begin_queue_removal(&mut self) {
        if self.queue_mutation_requires_refresh {
            self.error = Some("Refresh the session before another removal.".into());
            return;
        }
        let Some(snapshot) = self.detail.as_ref() else {
            return;
        };
        if snapshot.queued_messages.is_empty() {
            self.error = Some("no queued messages to remove".into());
            return;
        }
        self.dialog = DialogState::SelectQueueRemoval {
            session_id: snapshot.session_id.clone(),
            expected_sequence: snapshot.event_sequence,
            message_ids: snapshot
                .queued_messages
                .iter()
                .map(|message| message.id.clone())
                .collect(),
            selected: 0,
        };
        self.error = None;
        self.notice = None;
    }

    fn begin_queue_edit(&mut self) {
        if self.queue_mutation_requires_refresh {
            self.error = Some("Refresh the session before changing the queue.".into());
            return;
        }
        let Some(snapshot) = self.detail.as_ref() else {
            return;
        };
        if snapshot.queued_messages.is_empty() {
            self.error = Some("no queued messages to edit".into());
            return;
        }
        self.dialog = DialogState::SelectQueueEdit {
            session_id: snapshot.session_id.clone(),
            expected_sequence: snapshot.event_sequence,
            message_ids: snapshot
                .queued_messages
                .iter()
                .map(|message| message.id.clone())
                .collect(),
            selected: 0,
        };
        self.error = None;
        self.notice = None;
    }

    fn mark_queue_refresh(&mut self, session_id: &str, sequence: i64) {
        let observed = self
            .detail
            .as_ref()
            .filter(|snapshot| snapshot.session_id == session_id)
            .map_or(sequence, |snapshot| sequence.max(snapshot.event_sequence));
        self.queue_refresh_floor
            .entry(session_id.to_owned())
            .and_modify(|floor| *floor = (*floor).max(observed))
            .or_insert(observed);
        self.queue_mutation_requires_refresh = true;
    }

    fn submit_queue_edit(&mut self, draft: QueueEditDraft) {
        use carapana_protocol::QueueEditResult;
        let session_id = draft.session_id.clone();
        let message_id = draft.message_id.clone();
        let response =
            match self.with_operator(&session_id, "queue-edit", "edit", &message_id, |app| {
                ipc_request(
                    &app.socket_path,
                    Envelope::new(DaemonRequest::EditQueuedMessage {
                        session_id: draft.session_id.clone(),
                        message_id: draft.message_id.clone(),
                        text: draft.text.clone(),
                        selection: draft.selection.clone(),
                        expected_sequence: draft.expected_sequence,
                    }),
                )
            }) {
                Ok(response) => response,
                Err(_) => {
                    self.error =
                        Some("local control rejected this confirmation; nothing was sent".into());
                    return;
                }
            };
        let from_pages = matches!(&self.queue_browse, QueueBrowse::Viewing { session_id, .. } if session_id == &draft.session_id);
        self.mark_queue_refresh(&draft.session_id, draft.expected_sequence);
        self.pause_reason = PauseReasonView::Stale;
        if from_pages {
            if let QueueBrowse::Viewing { stale, .. } = &mut self.queue_browse {
                *stale = true;
            }
            match response.map(|response| response.payload) {
                Ok(DaemonResponse::QueueEdit {
                    result: QueueEditResult::Edited { event_sequence },
                }) if draft.expected_sequence.checked_add(1) == Some(event_sequence) => {
                    self.mark_queue_refresh(&draft.session_id, event_sequence);
                    self.error = Some(
                        "Edit confirmed; restart queue inspection before another action.".into(),
                    );
                }
                Ok(DaemonResponse::QueueEdit {
                    result: QueueEditResult::NoChange,
                }) => {
                    self.error = Some("No change confirmed; restart queue inspection.".into());
                }
                other => {
                    self.error = Some(match other {
                        Ok(DaemonResponse::QueueEdit { result: QueueEditResult::Conflict | QueueEditResult::NotQueued | QueueEditResult::InvalidRequest }) => "Edit rejected or queue changed; draft retained. Refresh and inspect.",
                        _ => "Edit outcome may be uncertain; draft retained. Refresh and inspect.",
                    }.into());
                    self.dialog = DialogState::QueueEdit {
                        draft,
                        phase: QueueEditPhase::Recovery { refreshed: false },
                    };
                }
            }
            return;
        }
        match response.map(|response| response.payload) {
            Ok(DaemonResponse::QueueEdit {
                result: QueueEditResult::Edited { event_sequence },
            }) if draft.expected_sequence.checked_add(1) == Some(event_sequence) => {
                self.mark_queue_refresh(&draft.session_id, event_sequence);
                self.refresh_detail();
                if self.error.is_none() {
                    self.notice = Some("Queued message edited; no work was started.".into());
                } else {
                    self.error = Some("Edit confirmed but refresh failed; draft retained. Refresh before another action.".into());
                    self.dialog = DialogState::QueueEdit {
                        draft,
                        phase: QueueEditPhase::Recovery { refreshed: false },
                    };
                }
            }
            Ok(DaemonResponse::QueueEdit {
                result: QueueEditResult::NoChange,
            }) => {
                self.refresh_detail();
                if self.error.is_none() {
                    self.notice = Some("Queued message unchanged.".into());
                } else {
                    self.error =
                        Some("No change confirmed but refresh failed; draft retained.".into());
                    self.dialog = DialogState::QueueEdit {
                        draft,
                        phase: QueueEditPhase::Recovery { refreshed: false },
                    };
                }
            }
            Ok(DaemonResponse::QueueEdit {
                result: QueueEditResult::InvalidRequest,
            }) => {
                self.error = Some(
                    "Edit rejected; draft retained. Correct the text or cancel explicitly.".into(),
                );
                self.dialog = DialogState::QueueEdit {
                    draft,
                    phase: QueueEditPhase::Recovery { refreshed: false },
                };
            }
            Ok(DaemonResponse::QueueEdit {
                result: QueueEditResult::Conflict | QueueEditResult::NotQueued,
            }) => {
                self.error = Some("Session changed or edit was rejected; draft retained. Refresh before deciding.".into());
                self.dialog = DialogState::QueueEdit {
                    draft,
                    phase: QueueEditPhase::Recovery { refreshed: false },
                };
            }
            Ok(_) | Err(_) => {
                self.error = Some(
                    "Edit outcome may be uncertain; draft retained. Refresh before deciding."
                        .into(),
                );
                self.dialog = DialogState::QueueEdit {
                    draft,
                    phase: QueueEditPhase::Recovery { refreshed: false },
                };
            }
        }
    }

    fn requeue_edited_draft(&mut self, draft: QueueEditDraft) {
        let session_id = draft.session_id.clone();
        let response =
            match self.with_operator(&session_id, "enqueue", "enqueue", &session_id, |app| {
                ipc_request(
                    &app.socket_path,
                    Envelope::new(DaemonRequest::EnqueueMessage {
                        session_id: draft.session_id.clone(),
                        text: draft.text.clone(),
                        selection: draft.selection.clone(),
                        origin: MessageOrigin::Tui,
                    }),
                )
            }) {
                Ok(response) => response,
                Err(_) => {
                    self.error =
                        Some("local control rejected this confirmation; nothing was sent".into());
                    return;
                }
            };
        self.mark_queue_refresh(&draft.session_id, draft.expected_sequence);
        self.pause_reason = PauseReasonView::Stale;
        match response.map(|response| response.payload) {
            Ok(DaemonResponse::MessageQueued { session_id, .. })
                if session_id == draft.session_id =>
            {
                self.refresh_detail();
                if self.error.is_none() {
                    self.notice = Some("Draft queued as new work; no work was started.".into());
                } else {
                    self.error = Some(
                        "Draft queued, but refresh failed; draft retained. Inspect before retry."
                            .into(),
                    );
                    self.dialog = DialogState::QueueEdit {
                        draft,
                        phase: QueueEditPhase::Recovery { refreshed: false },
                    };
                }
            }
            Ok(_) | Err(_) => {
                self.error = Some(
                    "Requeue outcome may be uncertain; draft retained. Refresh before retrying."
                        .into(),
                );
                self.dialog = DialogState::QueueEdit {
                    draft,
                    phase: QueueEditPhase::Recovery { refreshed: false },
                };
            }
        }
    }

    fn begin_queue_move(&mut self) {
        if self.queue_mutation_requires_refresh {
            self.error = Some("Refresh the session before changing the queue.".into());
            return;
        }
        let Some(snapshot) = self.detail.as_ref() else {
            return;
        };
        if snapshot.queued_messages.len() < 2 {
            self.error = Some("at least two queued messages are needed to reorder".into());
            return;
        }
        self.dialog = DialogState::SelectQueueMove {
            session_id: snapshot.session_id.clone(),
            expected_sequence: snapshot.event_sequence,
            message_ids: snapshot
                .queued_messages
                .iter()
                .map(|message| message.id.clone())
                .collect(),
            selected: 0,
        };
        self.error = None;
        self.notice = None;
    }

    fn confirm_queue_move(
        &mut self,
        session_id: String,
        message_id: String,
        before_message_id: Option<String>,
        expected_sequence: i64,
    ) {
        use carapana_protocol::QueueMoveResult;
        let moved_message_id = message_id.clone();
        let response = match self.with_operator(
            &session_id,
            "queue-move",
            "move",
            &moved_message_id,
            |app| {
                ipc_request(
                    &app.socket_path,
                    Envelope::new(DaemonRequest::MoveQueuedMessage {
                        session_id: session_id.clone(),
                        message_id,
                        before_message_id,
                        expected_sequence,
                    }),
                )
            },
        ) {
            Ok(response) => response,
            Err(_) => {
                self.error =
                    Some("local control rejected this confirmation; nothing was sent".into());
                return;
            }
        };
        let from_pages = matches!(&self.queue_browse, QueueBrowse::Viewing { session_id: current, .. } | QueueBrowse::Oversized { session_id: current, .. } if current == &session_id);
        let previous_pause_reason = self.pause_reason;
        self.mark_queue_refresh(&session_id, expected_sequence);
        self.pause_reason = PauseReasonView::Stale;
        if from_pages {
            if let QueueBrowse::Viewing { stale, .. } | QueueBrowse::Oversized { stale, .. } =
                &mut self.queue_browse
            {
                *stale = true;
            }
            match response.map(|response| response.payload) {
                Ok(DaemonResponse::QueueMove {
                    result: QueueMoveResult::Moved { event_sequence },
                }) if expected_sequence.checked_add(1) == Some(event_sequence) => {
                    self.mark_queue_refresh(&session_id, event_sequence);
                    self.error = Some(
                        "Move confirmed; restart queue inspection before another action.".into(),
                    );
                }
                Ok(DaemonResponse::QueueMove {
                    result:
                        QueueMoveResult::NoChange
                        | QueueMoveResult::Conflict
                        | QueueMoveResult::NotQueued
                        | QueueMoveResult::InvalidRequest,
                }) => {
                    self.error =
                        Some("Move not applied or queue changed; restart inspection.".into());
                }
                Ok(_) | Err(_) => {
                    self.error = Some(
                        "Move outcome may be uncertain; restart and inspect before retry.".into(),
                    );
                }
            }
            return;
        }
        match response.map(|response| response.payload) {
            Ok(DaemonResponse::QueueMove {
                result: QueueMoveResult::Moved { event_sequence },
            }) if expected_sequence.checked_add(1) == Some(event_sequence) => {
                self.mark_queue_refresh(&session_id, event_sequence);
                self.refresh_detail();
                if self.error.is_none() {
                    self.notice = Some("Queue reordered; no work was started.".into());
                } else {
                    self.error = Some("Move confirmed, but refresh failed; inspect the session before another action.".into());
                }
            }
            Ok(DaemonResponse::QueueMove {
                result: QueueMoveResult::NoChange,
            }) => {
                self.queue_mutation_requires_refresh = false;
                self.queue_refresh_floor.remove(&session_id);
                self.pause_reason = previous_pause_reason;
                self.notice = Some("Queue order unchanged.".into());
            }
            Ok(DaemonResponse::QueueMove {
                result:
                    QueueMoveResult::Conflict
                    | QueueMoveResult::NotQueued
                    | QueueMoveResult::InvalidRequest,
            }) => {
                self.error =
                    Some("Move rejected; refresh the session before another action.".into());
            }
            Ok(_) | Err(_) => {
                self.error = Some("Move outcome may be uncertain; refresh before retrying.".into())
            }
        }
    }

    fn confirm_queue_removal(
        &mut self,
        session_id: String,
        message_id: String,
        expected_sequence: i64,
    ) {
        use carapana_protocol::QueueRemovalResult;
        let removed_message_id = message_id.clone();
        let response = match self.with_operator(
            &session_id,
            "queue-remove",
            "remove",
            &removed_message_id,
            |app| {
                ipc_request(
                    &app.socket_path,
                    Envelope::new(DaemonRequest::RemoveQueuedMessage {
                        session_id: session_id.clone(),
                        message_id,
                        expected_sequence,
                    }),
                )
            },
        ) {
            Ok(response) => response,
            Err(_) => {
                self.error =
                    Some("local control rejected this confirmation; nothing was sent".into());
                return;
            }
        };
        let from_pages = matches!(&self.queue_browse, QueueBrowse::Viewing { session_id: current, .. } | QueueBrowse::Oversized { session_id: current, .. } if current == &session_id);
        self.mark_queue_refresh(&session_id, expected_sequence);
        self.pause_reason = PauseReasonView::Stale;
        if from_pages {
            if let QueueBrowse::Viewing { stale, .. } | QueueBrowse::Oversized { stale, .. } =
                &mut self.queue_browse
            {
                *stale = true;
            }
            match response.map(|response| response.payload) {
                Ok(DaemonResponse::QueueRemoval {
                    result: QueueRemovalResult::Removed { event_sequence },
                }) if expected_sequence.checked_add(1) == Some(event_sequence) => {
                    self.mark_queue_refresh(&session_id, event_sequence);
                    self.error = Some(
                        "Removal confirmed; restart queue inspection before another action.".into(),
                    );
                }
                Ok(DaemonResponse::QueueRemoval {
                    result: QueueRemovalResult::Conflict | QueueRemovalResult::NotQueued,
                }) => {
                    self.error =
                        Some("Queue changed or item no longer queued; restart inspection.".into());
                }
                Ok(_) | Err(_) => {
                    self.error = Some(
                        "Removal outcome may be uncertain; restart and inspect before retry."
                            .into(),
                    );
                }
            }
            return;
        }
        match response.map(|response| response.payload) {
            Ok(DaemonResponse::QueueRemoval {
                result: QueueRemovalResult::Removed { event_sequence },
            }) if expected_sequence.checked_add(1) == Some(event_sequence) => {
                self.mark_queue_refresh(&session_id, event_sequence);
                self.refresh_detail();
                if self.error.is_none() {
                    self.notice = Some("Queued message removed; no work was started.".into());
                } else {
                    self.error = Some("Removal confirmed, but refresh failed; inspect the session before another action.".into());
                }
            }
            Ok(DaemonResponse::QueueRemoval {
                result: QueueRemovalResult::Conflict | QueueRemovalResult::NotQueued,
            }) => {
                self.error = Some("Session changed or message is no longer queued; refresh before another action.".into());
            }
            Ok(_) | Err(_) => {
                self.error =
                    Some("Removal outcome may be uncertain; refresh before retrying.".into())
            }
        }
    }

    fn submit_create_workspace(&mut self, input: String) {
        if input.trim().is_empty() {
            self.error = Some("enter a workspace root".into());
            self.dialog = DialogState::CreateWorkspace { input };
            return;
        }
        let retry_input = input.clone();
        let selected_path = PathBuf::from(input);
        let selected_path = if selected_path.is_absolute() {
            selected_path
        } else {
            match std::env::current_dir() {
                Ok(current_dir) => current_dir.join(selected_path),
                Err(_) => {
                    self.error = Some("could not resolve the selected workspace root".into());
                    self.dialog = DialogState::CreateWorkspace { input: retry_input };
                    return;
                }
            }
        };
        let Some(workspace_path) = selected_path.to_str() else {
            self.error = Some("workspace root must be valid UTF-8".into());
            self.dialog = DialogState::CreateWorkspace { input: retry_input };
            return;
        };
        let workspace = workspace_path.to_owned();
        let sent_workspace = workspace.clone();
        let response = match self.with_operator(
            &workspace,
            "create-session",
            "create-session",
            &workspace,
            |app| {
                ipc_request(
                    &app.socket_path,
                    Envelope::new(DaemonRequest::CreateSession {
                        workspace_path: sent_workspace,
                    }),
                )
            },
        ) {
            Ok(response) => response,
            Err(_) => {
                self.error =
                    Some("local control rejected this confirmation; nothing was sent".into());
                self.dialog = DialogState::CreateWorkspace { input: retry_input };
                return;
            }
        };

        match response.map(|response| response.payload) {
            Ok(DaemonResponse::SessionCreated { session_id }) if !session_id.trim().is_empty() => {
                self.refresh();
                if let Some(index) = self
                    .sessions
                    .iter()
                    .position(|session| session.session_id == session_id)
                {
                    self.selected = Some(index);
                    self.open_selected();
                } else {
                    self.error =
                        Some("created session was not present in the refreshed list".into());
                }
                self.notice = Some(format!(
                    "Created paused session {session_id}; no provider or tools were started."
                ));
            }
            Ok(DaemonResponse::Error { code }) => {
                self.error = Some(format!(
                    "session creation error: {code:?}; outcome uncertain"
                ));
                self.dialog = DialogState::CreateUncertain {
                    input: retry_input,
                    phase: CreateUncertainPhase::Refresh,
                };
            }
            Ok(_) => {
                self.error = Some("Invalid session-creation response; outcome uncertain".into());
                self.dialog = DialogState::CreateUncertain {
                    input: retry_input,
                    phase: CreateUncertainPhase::Refresh,
                };
            }
            Err(_) => {
                self.error = Some("Session creation failed; outcome uncertain".into());
                self.dialog = DialogState::CreateUncertain {
                    input: retry_input,
                    phase: CreateUncertainPhase::Refresh,
                };
            }
        }
    }

    fn handle_dialog_key(&mut self, key: KeyEvent) {
        if matches!(
            &self.dialog,
            DialogState::AcknowledgePath { .. } | DialogState::ConfirmResume { .. }
        ) {
            match key.code {
                KeyCode::Char('y') => self.confirm_recovery_dialog(),
                KeyCode::Char('n') | KeyCode::Esc => {
                    self.dialog = DialogState::None;
                    self.error = None;
                }
                _ => {}
            }
            return;
        }

        let dialog = std::mem::replace(&mut self.dialog, DialogState::None);
        match dialog {
            DialogState::ConfirmProviderShare {
                session_id,
                provider,
                revoke,
            } => match key.code {
                KeyCode::Char('y') => self.submit_provider_share(session_id, provider, revoke),
                KeyCode::Char('n') | KeyCode::Esc => self.error = None,
                _ => {
                    self.dialog = DialogState::ConfirmProviderShare {
                        session_id,
                        provider,
                        revoke,
                    };
                }
            },
            DialogState::SelectQueueEdit {
                session_id,
                expected_sequence,
                message_ids,
                mut selected,
            } => {
                match key.code {
                    KeyCode::Esc => return,
                    KeyCode::Up => selected = selected.saturating_sub(1),
                    KeyCode::Down => {
                        selected = (selected + 1).min(message_ids.len().saturating_sub(1))
                    }
                    KeyCode::Enter => {
                        if let Some(message) = self
                            .detail
                            .as_ref()
                            .filter(|s| {
                                s.session_id == session_id && s.event_sequence == expected_sequence
                            })
                            .and_then(|s| {
                                s.queued_messages
                                    .iter()
                                    .find(|m| Some(&m.id) == message_ids.get(selected))
                            })
                        {
                            self.dialog = DialogState::QueueEdit {
                                draft: QueueEditDraft {
                                    session_id,
                                    message_id: message.id.clone(),
                                    expected_sequence,
                                    text: message.text.clone(),
                                    selection: message.selection.clone(),
                                    preview_scroll: 0,
                                    cursor_byte: message.text.len(),
                                    follow_cursor: true,
                                    last_rendered_scroll: std::cell::Cell::new(0),
                                },
                                phase: QueueEditPhase::Editing,
                            };
                        }
                        return;
                    }
                    _ => {}
                }
                self.dialog = DialogState::SelectQueueEdit {
                    session_id,
                    expected_sequence,
                    message_ids,
                    selected,
                };
            }
            DialogState::QueueEdit {
                mut draft,
                mut phase,
            } => {
                if !matches!(phase, QueueEditPhase::Inspect) {
                    match key.code {
                        KeyCode::PageUp => {
                            draft.preview_scroll =
                                draft.last_rendered_scroll.get().saturating_sub(3);
                            draft.follow_cursor = false;
                            draft.last_rendered_scroll.set(draft.preview_scroll);
                            self.dialog = DialogState::QueueEdit { draft, phase };
                            return;
                        }
                        KeyCode::PageDown => {
                            draft.preview_scroll =
                                draft.last_rendered_scroll.get().saturating_add(3);
                            draft.follow_cursor = false;
                            draft.last_rendered_scroll.set(draft.preview_scroll);
                            self.dialog = DialogState::QueueEdit { draft, phase };
                            return;
                        }
                        _ => {}
                    }
                }
                match &phase {
                    QueueEditPhase::ConfirmDiscard { previous } => match key.code {
                        KeyCode::Char('y') => {
                            self.error = None;
                            return;
                        }
                        KeyCode::Char('n') | KeyCode::Esc => phase = *previous.clone(),
                        _ => {}
                    },
                    _ if key.code == KeyCode::Esc => {
                        phase = QueueEditPhase::ConfirmDiscard {
                            previous: Box::new(phase.clone()),
                        }
                    }
                    QueueEditPhase::Editing => {
                        if matches!(
                            key.code,
                            KeyCode::Left
                                | KeyCode::Right
                                | KeyCode::Home
                                | KeyCode::End
                                | KeyCode::Backspace
                                | KeyCode::Delete
                                | KeyCode::Char(_)
                        ) {
                            draft.follow_cursor = true;
                        }
                        match key.code {
                            KeyCode::Char('s') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                                let field = QueueSelectionField::Profile;
                                phase = QueueEditPhase::Selection {
                                    field,
                                    input: SelectionEditInput(field.value(&draft.selection)),
                                    original: SelectionEditOriginal(draft.selection.clone()),
                                };
                            }
                            KeyCode::Backspace => {
                                if let Some((offset, _)) =
                                    draft.text[..draft.cursor_byte].char_indices().next_back()
                                {
                                    draft.text.drain(offset..draft.cursor_byte);
                                    draft.cursor_byte = offset;
                                }
                            }
                            KeyCode::Delete => {
                                if let Some(c) = draft.text[draft.cursor_byte..].chars().next() {
                                    draft
                                        .text
                                        .drain(draft.cursor_byte..draft.cursor_byte + c.len_utf8());
                                }
                            }
                            KeyCode::Left => {
                                if let Some((offset, _)) =
                                    draft.text[..draft.cursor_byte].char_indices().next_back()
                                {
                                    draft.cursor_byte = offset;
                                }
                            }
                            KeyCode::Right => {
                                if let Some(c) = draft.text[draft.cursor_byte..].chars().next() {
                                    draft.cursor_byte += c.len_utf8();
                                }
                            }
                            KeyCode::Home => draft.cursor_byte = 0,
                            KeyCode::End => draft.cursor_byte = draft.text.len(),
                            KeyCode::Char('j') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                                if draft.text.len() < MAX_QUEUED_MESSAGE_BYTES {
                                    draft.text.insert(draft.cursor_byte, '\n');
                                    draft.cursor_byte += 1;
                                }
                            }
                            KeyCode::Char(c)
                                if key.modifiers.is_empty()
                                    || key.modifiers == KeyModifiers::SHIFT =>
                            {
                                if draft.text.len() + c.len_utf8() <= MAX_QUEUED_MESSAGE_BYTES {
                                    draft.text.insert(draft.cursor_byte, c);
                                    draft.cursor_byte += c.len_utf8();
                                    if !draft.text.trim().is_empty()
                                        && self.error.as_deref()
                                            == Some("message text cannot be empty")
                                    {
                                        self.error = None;
                                    }
                                }
                            }
                            KeyCode::Enter if !draft.text.trim().is_empty() => {
                                if self.error.as_deref() == Some("message text cannot be empty") {
                                    self.error = None;
                                }
                                draft.preview_scroll = 0;
                                phase = QueueEditPhase::Confirm
                            }
                            KeyCode::Enter => {
                                self.error = Some("message text cannot be empty".into());
                            }
                            _ => {}
                        }
                    }
                    QueueEditPhase::Selection {
                        field,
                        input,
                        original,
                    } => {
                        let field = *field;
                        let mut input = input.clone();
                        let original = original.clone();
                        match key.code {
                            KeyCode::Char('x') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                                draft.selection = original.0.clone();
                                self.error = None;
                                phase = QueueEditPhase::Editing;
                            }
                            KeyCode::Backspace => {
                                input.0.pop();
                                self.error = None;
                            }
                            KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                                input.0.clear();
                                self.error = None;
                            }
                            KeyCode::Char(c)
                                if !key
                                    .modifiers
                                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
                                    && !c.is_control() =>
                            {
                                if input.0.len().saturating_add(c.len_utf8())
                                    <= MAX_SELECTION_FIELD_BYTES
                                {
                                    input.0.push(c);
                                    self.error = None;
                                } else {
                                    self.error =
                                        Some("selection field reached its maximum size".into());
                                }
                            }
                            KeyCode::Enter => match field.apply(&mut draft.selection, &input.0) {
                                Ok(Some(next)) => {
                                    self.error = None;
                                    phase = QueueEditPhase::Selection {
                                        field: next,
                                        input: SelectionEditInput(next.value(&draft.selection)),
                                        original: original.clone(),
                                    };
                                }
                                Ok(None) => {
                                    self.error = None;
                                    phase = QueueEditPhase::Editing;
                                }
                                Err(error) => self.error = Some(error.into()),
                            },
                            _ => {}
                        }
                        if matches!(&phase, QueueEditPhase::Selection { field: current, .. } if *current == field)
                        {
                            phase = QueueEditPhase::Selection {
                                field,
                                input,
                                original,
                            };
                        }
                    }
                    QueueEditPhase::Confirm => match key.code {
                        KeyCode::Char('y') => {
                            self.submit_queue_edit(draft);
                            return;
                        }
                        KeyCode::Char('n') => phase = QueueEditPhase::Editing,
                        _ => {}
                    },
                    QueueEditPhase::Recovery { refreshed } => match key.code {
                        KeyCode::Char('r') => {
                            if let QueueBrowse::Viewing { session_id, .. }
                            | QueueBrowse::Empty { session_id, .. }
                            | QueueBrowse::Oversized { session_id, .. } = &self.queue_browse
                            {
                                self.browse_queue_item(session_id.clone(), 0, None);
                            } else {
                                self.refresh_detail();
                            }
                            if self.error.is_none() {
                                self.detail_scroll = 0;
                                phase = QueueEditPhase::Inspect;
                            } else {
                                phase = QueueEditPhase::Recovery { refreshed: false };
                            }
                        }
                        KeyCode::Char('e') if *refreshed => {
                            if let QueueBrowse::Viewing {
                                session_id,
                                sequence,
                                item,
                                stale: false,
                                ..
                            } = &self.queue_browse
                            {
                                if session_id == &draft.session_id && item.id == draft.message_id {
                                    draft.expected_sequence = *sequence;
                                    phase = QueueEditPhase::Editing;
                                } else {
                                    self.error = Some(
                                        "Original message is not on this page; draft retained."
                                            .into(),
                                    );
                                }
                            } else if matches!(self.queue_browse, QueueBrowse::Closed)
                                && let Some(snapshot) = self.detail.as_ref().filter(|s| {
                                    s.session_id == draft.session_id
                                        && s.queued_messages
                                            .iter()
                                            .any(|m| m.id == draft.message_id)
                                })
                            {
                                draft.expected_sequence = snapshot.event_sequence;
                                phase = QueueEditPhase::Editing;
                            } else {
                                self.error = Some("Original message is no longer queued; inspect before requeueing.".into());
                            }
                        }
                        KeyCode::Char('q')
                            if *refreshed && matches!(self.queue_browse, QueueBrowse::Closed) =>
                        {
                            draft.preview_scroll = 0;
                            phase = QueueEditPhase::ConfirmRequeue;
                        }
                        _ => {}
                    },
                    QueueEditPhase::Inspect => match key.code {
                        KeyCode::Up => self.detail_scroll = self.detail_scroll.saturating_sub(1),
                        KeyCode::Down => self.detail_scroll = self.detail_scroll.saturating_add(1),
                        KeyCode::Char('r') => {
                            if let QueueBrowse::Viewing { session_id, .. }
                            | QueueBrowse::Empty { session_id, .. }
                            | QueueBrowse::Oversized { session_id, .. } = &self.queue_browse
                            {
                                self.browse_queue_item(session_id.clone(), 0, None);
                            }
                        }
                        KeyCode::Char('n') => {
                            if let QueueBrowse::Viewing {
                                session_id,
                                index,
                                sequence,
                                has_more: true,
                                stale: false,
                                ..
                            }
                            | QueueBrowse::Oversized {
                                session_id,
                                index,
                                sequence,
                                has_more: true,
                                stale: false,
                                ..
                            } = &self.queue_browse
                                && let Some(next) = index.checked_add(1)
                            {
                                self.browse_queue_item(session_id.clone(), next, Some(*sequence));
                            }
                        }
                        KeyCode::Char('p') => {
                            if let QueueBrowse::Viewing {
                                session_id,
                                index,
                                sequence,
                                stale: false,
                                ..
                            }
                            | QueueBrowse::Oversized {
                                session_id,
                                index,
                                sequence,
                                stale: false,
                                ..
                            } = &self.queue_browse
                                && let Some(previous) = index.checked_sub(1)
                            {
                                self.browse_queue_item(
                                    session_id.clone(),
                                    previous,
                                    Some(*sequence),
                                );
                            }
                        }
                        KeyCode::Enter
                            if !matches!(
                                self.queue_browse,
                                QueueBrowse::Viewing { stale: true, .. }
                                    | QueueBrowse::Oversized { stale: true, .. }
                            ) =>
                        {
                            phase = QueueEditPhase::Recovery { refreshed: true }
                        }
                        _ => {}
                    },
                    QueueEditPhase::ConfirmRequeue => match key.code {
                        KeyCode::Char('y') => {
                            self.requeue_edited_draft(draft);
                            return;
                        }
                        KeyCode::Char('n') => phase = QueueEditPhase::Recovery { refreshed: true },
                        _ => {}
                    },
                }
                self.dialog = DialogState::QueueEdit { draft, phase };
            }
            DialogState::SelectPagedMove {
                session_id,
                expected_sequence,
                message_id,
                mut candidate_id,
                mut index,
                mut has_more,
            } => {
                let destination = match key.code {
                    KeyCode::Esc => return,
                    KeyCode::Char('n') if has_more => index.checked_add(1),
                    KeyCode::Char('p') => index.checked_sub(1),
                    KeyCode::Enter if candidate_id != message_id => {
                        self.dialog = DialogState::ConfirmQueueMove {
                            session_id,
                            expected_sequence,
                            message_id,
                            targets: vec![candidate_id],
                            destination: 0,
                        };
                        return;
                    }
                    KeyCode::Enter => {
                        self.error = Some("Choose another item as destination.".into());
                        None
                    }
                    _ => None,
                };
                if let Some(next) = destination {
                    match ipc_request(
                        &self.socket_path,
                        Envelope::new(DaemonRequest::QueueItemIdentity {
                            session_id: session_id.clone(),
                            index: next,
                            expected_sequence,
                        }),
                    )
                    .map(|response| response.payload)
                    {
                        Ok(DaemonResponse::QueueItemIdentity {
                            result:
                                carapana_protocol::QueueItemIdentityResult::Found {
                                    event_sequence,
                                    index: returned_index,
                                    message_id: returned_id,
                                    has_more: returned_more,
                                },
                        }) if event_sequence == expected_sequence
                            && returned_index == next
                            && !returned_id.trim().is_empty() =>
                        {
                            candidate_id = returned_id;
                            index = next;
                            has_more = returned_more;
                            self.error = None;
                        }
                        _ => {
                            if let QueueBrowse::Viewing { stale, .. }
                            | QueueBrowse::Oversized { stale, .. } = &mut self.queue_browse
                            {
                                *stale = true;
                            }
                            self.error = Some(
                                "Destination unavailable or queue changed; restart inspection."
                                    .into(),
                            );
                            return;
                        }
                    }
                }
                self.dialog = DialogState::SelectPagedMove {
                    session_id,
                    expected_sequence,
                    message_id,
                    candidate_id,
                    index,
                    has_more,
                };
            }
            DialogState::SelectQueueMove {
                session_id,
                expected_sequence,
                mut message_ids,
                mut selected,
            } => {
                match key.code {
                    KeyCode::Esc => return,
                    KeyCode::Up => selected = selected.saturating_sub(1),
                    KeyCode::Down => {
                        selected = (selected + 1).min(message_ids.len().saturating_sub(1))
                    }
                    KeyCode::Enter => {
                        let message_id = message_ids.remove(selected);
                        self.dialog = DialogState::ConfirmQueueMove {
                            session_id,
                            expected_sequence,
                            message_id,
                            targets: message_ids,
                            destination: selected,
                        };
                        return;
                    }
                    _ => {}
                }
                self.dialog = DialogState::SelectQueueMove {
                    session_id,
                    expected_sequence,
                    message_ids,
                    selected,
                };
            }
            DialogState::ConfirmQueueMove {
                session_id,
                expected_sequence,
                message_id,
                targets,
                mut destination,
            } => {
                match key.code {
                    KeyCode::Esc | KeyCode::Char('n') => return,
                    KeyCode::Up => destination = destination.saturating_sub(1),
                    KeyCode::Down => destination = (destination + 1).min(targets.len()),
                    KeyCode::Char('y') => {
                        self.confirm_queue_move(
                            session_id,
                            message_id,
                            targets.get(destination).cloned(),
                            expected_sequence,
                        );
                        return;
                    }
                    _ => {}
                }
                self.dialog = DialogState::ConfirmQueueMove {
                    session_id,
                    expected_sequence,
                    message_id,
                    targets,
                    destination,
                };
            }
            DialogState::SelectQueueRemoval {
                session_id,
                expected_sequence,
                message_ids,
                mut selected,
            } => {
                match key.code {
                    KeyCode::Esc => return,
                    KeyCode::Up => selected = selected.saturating_sub(1),
                    KeyCode::Down => {
                        selected = (selected + 1).min(message_ids.len().saturating_sub(1))
                    }
                    KeyCode::Enter => {
                        if let Some(message_id) = message_ids.get(selected) {
                            self.dialog = DialogState::ConfirmQueueRemoval {
                                session_id,
                                message_id: message_id.clone(),
                                expected_sequence,
                                id_page: 0,
                                id_scroll: 0,
                            };
                        }
                        return;
                    }
                    _ => {}
                }
                self.dialog = DialogState::SelectQueueRemoval {
                    session_id,
                    expected_sequence,
                    message_ids,
                    selected,
                };
            }
            DialogState::ConfirmQueueRemoval {
                session_id,
                message_id,
                expected_sequence,
                mut id_page,
                mut id_scroll,
            } => match key.code {
                KeyCode::Char('y') => {
                    self.confirm_queue_removal(session_id, message_id, expected_sequence)
                }
                KeyCode::Char('n') | KeyCode::Esc => {}
                _ => {
                    let pages = removal_id_pages(&message_id).len();
                    match key.code {
                        KeyCode::Left => {
                            id_page = id_page.saturating_sub(1);
                            id_scroll = 0;
                        }
                        KeyCode::Right => {
                            id_page = id_page.saturating_add(1).min(pages - 1);
                            id_scroll = 0;
                        }
                        KeyCode::Up => id_scroll = id_scroll.saturating_sub(1),
                        KeyCode::Down => id_scroll = id_scroll.saturating_add(1).min(119),
                        _ => {}
                    }
                    self.dialog = DialogState::ConfirmQueueRemoval {
                        session_id,
                        message_id,
                        expected_sequence,
                        id_page,
                        id_scroll,
                    }
                }
            },
            DialogState::CreateWorkspace { mut input } => match key.code {
                KeyCode::Esc => {
                    self.error = None;
                }
                KeyCode::Backspace => {
                    input.pop();
                    self.dialog = DialogState::CreateWorkspace { input };
                    self.error = None;
                }
                KeyCode::Enter => self.submit_create_workspace(input),
                KeyCode::Char(character)
                    if !key
                        .modifiers
                        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
                {
                    if character.is_control() {
                        self.error =
                            Some("control characters are not accepted in a workspace path".into());
                    } else if input.len().saturating_add(character.len_utf8())
                        > MAX_WORKSPACE_PATH_BYTES
                    {
                        self.error = Some("workspace path reached its maximum size".into());
                    } else {
                        input.push(character);
                        self.error = None;
                    }
                    self.dialog = DialogState::CreateWorkspace { input };
                }
                _ => self.dialog = DialogState::CreateWorkspace { input },
            },
            DialogState::CreateUncertain { input, mut phase } => {
                match (phase, key.code) {
                    (CreateUncertainPhase::Refresh, KeyCode::Char('r')) => {
                        self.refresh();
                        if self.error.is_none() {
                            self.detail = None;
                            phase = CreateUncertainPhase::Inspect;
                        }
                    }
                    (CreateUncertainPhase::Inspect, KeyCode::Enter) => {
                        phase = CreateUncertainPhase::ConfirmRetry
                    }
                    (CreateUncertainPhase::Inspect, KeyCode::Up) if !self.sessions.is_empty() => {
                        self.selected =
                            Some(self.selected.map_or(0, |index| index.saturating_sub(1)));
                    }
                    (CreateUncertainPhase::Inspect, KeyCode::Down) if !self.sessions.is_empty() => {
                        self.selected = Some(
                            self.selected
                                .map_or(0, |index| (index + 1).min(self.sessions.len() - 1)),
                        );
                    }
                    (CreateUncertainPhase::ConfirmRetry, KeyCode::Char('y')) => {
                        self.submit_create_workspace(input);
                        return;
                    }
                    (CreateUncertainPhase::ConfirmRetry, KeyCode::Char('n')) => {
                        phase = CreateUncertainPhase::Refresh
                    }
                    (CreateUncertainPhase::ConfirmDiscard, KeyCode::Char('y')) => {
                        self.error = None;
                        return;
                    }
                    (CreateUncertainPhase::ConfirmDiscard, KeyCode::Char('n') | KeyCode::Esc) => {
                        phase = CreateUncertainPhase::Refresh
                    }
                    (_, KeyCode::Esc) => phase = CreateUncertainPhase::ConfirmDiscard,
                    _ => {}
                }
                self.dialog = DialogState::CreateUncertain { input, phase };
            }
            DialogState::ConfirmQueueDraftDiscard {
                session_id,
                stage,
                input,
                draft,
            } => match key.code {
                KeyCode::Char('y') => self.error = None,
                KeyCode::Char('n') | KeyCode::Esc => {
                    self.dialog = DialogState::QueueMessage {
                        session_id,
                        stage,
                        input,
                        draft,
                    };
                }
                _ => {
                    self.dialog = DialogState::ConfirmQueueDraftDiscard {
                        session_id,
                        stage,
                        input,
                        draft,
                    };
                }
            },
            DialogState::QueueMessage {
                session_id,
                stage,
                mut input,
                draft,
            } => self.handle_queue_dialog_key(session_id, stage, &mut input, draft, key),
            other => self.dialog = other,
        }
    }

    fn handle_queue_dialog_key(
        &mut self,
        session_id: String,
        stage: QueueStage,
        input: &mut String,
        draft: QueueDraft,
        key: KeyEvent,
    ) {
        if matches!(
            stage,
            QueueStage::Uncertain
                | QueueStage::Inspect
                | QueueStage::ConfirmRetry
                | QueueStage::ConfirmUncertainDiscard
        ) {
            let mut next = stage;
            match (stage, key.code) {
                (QueueStage::Uncertain, KeyCode::Char('r')) => {
                    if self
                        .detail
                        .as_ref()
                        .is_some_and(|snapshot| snapshot.session_id == session_id)
                    {
                        self.error = None;
                        self.refresh_detail();
                        if self.error.is_none() {
                            self.detail_scroll = 0;
                            next = QueueStage::Inspect;
                        }
                    } else {
                        self.error =
                            Some("Cannot refresh the original session; draft retained.".into());
                    }
                }
                (QueueStage::Inspect, KeyCode::Up) => {
                    self.detail_scroll = self.detail_scroll.saturating_sub(1)
                }
                (QueueStage::Inspect, KeyCode::Down) => {
                    self.detail_scroll = self.detail_scroll.saturating_add(1)
                }
                (QueueStage::Inspect, KeyCode::Enter) => next = QueueStage::ConfirmRetry,
                (
                    QueueStage::Uncertain | QueueStage::Inspect | QueueStage::ConfirmRetry,
                    KeyCode::Esc,
                ) => {
                    next = QueueStage::ConfirmUncertainDiscard;
                }
                (QueueStage::ConfirmUncertainDiscard, KeyCode::Char('n') | KeyCode::Esc) => {
                    next = QueueStage::Uncertain;
                }
                (QueueStage::ConfirmUncertainDiscard, KeyCode::Char('y')) => {
                    self.error = None;
                    return;
                }
                (QueueStage::ConfirmRetry, KeyCode::Char('y')) => {
                    self.submit_queue_message(session_id, draft);
                    return;
                }
                (QueueStage::ConfirmRetry, KeyCode::Char('n')) => next = QueueStage::Uncertain,
                _ => {}
            }
            self.dialog = DialogState::QueueMessage {
                session_id,
                stage: next,
                input: input.clone(),
                draft,
            };
            return;
        }
        if stage == QueueStage::Confirm {
            match key.code {
                KeyCode::Char('y') => self.submit_queue_message(session_id, draft),
                KeyCode::Char('n') | KeyCode::Esc => {
                    self.dialog = DialogState::ConfirmQueueDraftDiscard {
                        session_id,
                        stage,
                        input: input.clone(),
                        draft,
                    };
                }
                _ => {
                    self.dialog = DialogState::QueueMessage {
                        session_id,
                        stage,
                        input: input.clone(),
                        draft,
                    };
                }
            }
            return;
        }

        match key.code {
            KeyCode::Esc => {
                self.dialog = DialogState::ConfirmQueueDraftDiscard {
                    session_id,
                    stage,
                    input: input.clone(),
                    draft,
                };
            }
            KeyCode::Backspace => {
                input.pop();
                self.error = None;
                self.dialog = DialogState::QueueMessage {
                    session_id,
                    stage,
                    input: input.clone(),
                    draft,
                };
            }
            KeyCode::Enter => self.advance_queue_stage(session_id, stage, input.clone(), draft),
            KeyCode::Char('j')
                if stage == QueueStage::Text && key.modifiers.contains(KeyModifiers::CONTROL) =>
            {
                self.append_queue_input(session_id, stage, input, draft, '\n');
            }
            KeyCode::Char(character)
                if !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                self.append_queue_input(session_id, stage, input, draft, character);
            }
            _ => {
                self.dialog = DialogState::QueueMessage {
                    session_id,
                    stage,
                    input: input.clone(),
                    draft,
                };
            }
        }
    }

    fn append_queue_input(
        &mut self,
        session_id: String,
        stage: QueueStage,
        input: &mut String,
        draft: QueueDraft,
        character: char,
    ) {
        let maximum = if stage == QueueStage::Text {
            MAX_QUEUED_MESSAGE_BYTES
        } else {
            MAX_SELECTION_FIELD_BYTES
        };
        if input.len().saturating_add(character.len_utf8()) > maximum {
            self.error = Some("input reached its maximum size".into());
        } else if character.is_control() && character != '\n' {
            self.error = Some("control characters are not accepted in this field".into());
        } else {
            input.push(character);
            self.error = None;
        }
        self.dialog = DialogState::QueueMessage {
            session_id,
            stage,
            input: input.clone(),
            draft,
        };
    }

    fn advance_queue_stage(
        &mut self,
        session_id: String,
        stage: QueueStage,
        input: String,
        mut draft: QueueDraft,
    ) {
        let next_stage = match stage {
            QueueStage::Text => {
                if input.trim().is_empty() {
                    self.error = Some("message text cannot be empty".into());
                    self.dialog = DialogState::QueueMessage {
                        session_id,
                        stage,
                        input,
                        draft,
                    };
                    return;
                }
                draft.text = input;
                QueueStage::Profile
            }
            QueueStage::Profile => {
                if !valid_selection_value(&input) {
                    self.error = Some("profile id must not be blank and must fit 256 bytes".into());
                    self.dialog = DialogState::QueueMessage {
                        session_id,
                        stage,
                        input,
                        draft,
                    };
                    return;
                }
                draft.profile = input;
                QueueStage::Work
            }
            QueueStage::Work => {
                draft.work = match input.trim() {
                    "plan" => Some(WorkMode::Plan),
                    "execute" => Some(WorkMode::Execute),
                    _ => None,
                };
                if draft.work.is_none() {
                    self.error = Some("work must be `plan` or `execute`".into());
                    self.dialog = DialogState::QueueMessage {
                        session_id,
                        stage,
                        input,
                        draft,
                    };
                    return;
                }
                QueueStage::Autonomy
            }
            QueueStage::Autonomy => {
                draft.autonomy = match input.trim() {
                    "ask" => Some(Autonomy::Ask),
                    "auto" => Some(Autonomy::Auto),
                    "yolo" => Some(Autonomy::Yolo),
                    _ => None,
                };
                if draft.autonomy.is_none() {
                    self.error = Some("autonomy must be `ask`, `auto`, or `yolo`".into());
                    self.dialog = DialogState::QueueMessage {
                        session_id,
                        stage,
                        input,
                        draft,
                    };
                    return;
                }
                QueueStage::Provider
            }
            QueueStage::Provider => {
                if !valid_selection_value(&input) {
                    self.error =
                        Some("provider id must not be blank and must fit 256 bytes".into());
                    self.dialog = DialogState::QueueMessage {
                        session_id,
                        stage,
                        input,
                        draft,
                    };
                    return;
                }
                draft.provider = input;
                QueueStage::Model
            }
            QueueStage::Model => {
                if !valid_selection_value(&input) {
                    self.error = Some("model id must not be blank and must fit 256 bytes".into());
                    self.dialog = DialogState::QueueMessage {
                        session_id,
                        stage,
                        input,
                        draft,
                    };
                    return;
                }
                draft.model = input;
                QueueStage::Variant
            }
            QueueStage::Variant => {
                if !valid_selection_value(&input) {
                    self.error = Some("variant id must not be blank and must fit 256 bytes".into());
                    self.dialog = DialogState::QueueMessage {
                        session_id,
                        stage,
                        input,
                        draft,
                    };
                    return;
                }
                draft.variant = input;
                QueueStage::Confirm
            }
            QueueStage::Confirm
            | QueueStage::Uncertain
            | QueueStage::Inspect
            | QueueStage::ConfirmRetry
            | QueueStage::ConfirmUncertainDiscard => return,
        };
        self.dialog = DialogState::QueueMessage {
            session_id,
            stage: next_stage,
            input: String::new(),
            draft,
        };
        self.error = None;
    }

    fn submit_queue_message(&mut self, session_id: String, draft: QueueDraft) {
        let (Some(work), Some(autonomy)) = (draft.work, draft.autonomy) else {
            self.error = Some("message selection is incomplete".into());
            return;
        };
        let retry_draft = draft.clone();
        let text_length = draft.text.len();
        let scope_session = session_id.clone();
        let selection = Selection {
            profile: draft.profile.clone(),
            work,
            autonomy,
            provider: draft.provider.clone(),
            model: draft.model.clone(),
            variant: draft.variant.clone(),
        };
        let response = match self.with_operator(
            &scope_session,
            "enqueue",
            "enqueue",
            &scope_session,
            |app| {
                ipc_request(
                    &app.socket_path,
                    Envelope::new(DaemonRequest::EnqueueMessage {
                        session_id: session_id.clone(),
                        text: draft.text.clone(),
                        selection,
                        origin: MessageOrigin::Tui,
                    }),
                )
            },
        ) {
            Ok(response) => response,
            Err(_) => {
                self.error =
                    Some("local control rejected this confirmation; nothing was sent".into());
                self.dialog = DialogState::QueueMessage {
                    session_id,
                    stage: QueueStage::Confirm,
                    input: String::new(),
                    draft: retry_draft,
                };
                return;
            }
        };
        match response.map(|response| response.payload) {
            Ok(DaemonResponse::MessageQueued {
                session_id: returned_id,
                message_id,
            }) if returned_id == session_id && !message_id.trim().is_empty() => {
                self.refresh();
                self.refresh_detail();
                self.notice = Some(format!(
                    "Queued {text_length} bytes; no provider or tools were started by this request."
                ));
            }
            Ok(DaemonResponse::Error { code }) => {
                self.error = Some(format!(
                    "enqueue error: {code:?}; outcome uncertain. Refresh and inspect before retry."
                ));
                self.dialog = DialogState::QueueMessage {
                    session_id,
                    stage: QueueStage::Uncertain,
                    input: String::new(),
                    draft: retry_draft,
                };
            }
            Ok(_) => {
                self.error = Some("Invalid enqueue response; outcome uncertain. Refresh and inspect before retry.".into());
                self.dialog = DialogState::QueueMessage {
                    session_id,
                    stage: QueueStage::Uncertain,
                    input: String::new(),
                    draft: retry_draft,
                };
            }
            Err(_) => {
                self.error = Some(
                    "Enqueue failed; outcome uncertain. Refresh and inspect before retry.".into(),
                );
                self.dialog = DialogState::QueueMessage {
                    session_id,
                    stage: QueueStage::Uncertain,
                    input: String::new(),
                    draft: retry_draft,
                };
            }
        }
    }

    fn browse_timeline(
        &mut self,
        session_id: String,
        after: i64,
        previous_cursors: Vec<i64>,
        filter_index: usize,
    ) {
        match super::read_queue_timeline(&self.socket_path, &session_id, after) {
            Ok(batch) => {
                self.queue_browse = QueueBrowse::Timeline {
                    session_id,
                    after,
                    previous_cursors,
                    filter_index,
                    max_scroll: std::cell::Cell::new(0),
                    batch,
                };
                self.detail_scroll = 0;
                self.error = None;
            }
            Err(_) => {
                self.error = Some("Timeline unavailable or incompatible; press r to retry.".into());
            }
        }
    }

    fn browse_queue_item(&mut self, session_id: String, index: u64, expected: Option<i64>) {
        match read_queue_item(
            &self.socket_path,
            &session_id,
            index,
            expected,
            QUEUE_BROWSE_ITEM_BUDGET,
        ) {
            Ok(page) => {
                if self
                    .queue_refresh_floor
                    .get(&session_id)
                    .is_some_and(|floor| page.event_sequence < *floor)
                {
                    if let QueueBrowse::Viewing { stale, .. }
                    | QueueBrowse::Oversized { stale, .. } = &mut self.queue_browse
                    {
                        *stale = true;
                    }
                    self.error = Some(
                        "Queue page is older than the pending mutation; restart and inspect."
                            .into(),
                    );
                    return;
                }
                self.queue_refresh_floor.remove(&session_id);
                self.queue_mutation_requires_refresh = false;
                self.queue_browse = QueueBrowse::Viewing {
                    session_id,
                    index,
                    sequence: page.event_sequence,
                    item: page.item,
                    has_more: page.has_more_items,
                    stale: false,
                };
                self.error = None;
                self.detail_scroll = 0;
            }
            Err(carapana_daemon::QueueItemReadError::ItemExceedsBudget) => {
                let metadata = ipc_request(
                    &self.socket_path,
                    Envelope::new(DaemonRequest::QueueItemFragment {
                        session_id: session_id.clone(),
                        index,
                        offset: 0,
                        expected_sequence: expected,
                    }),
                );
                let fragment = match metadata.map(|response| response.payload) {
                    Ok(DaemonResponse::QueueItemFragment {
                        result:
                            carapana_protocol::QueueItemFragmentResult::Fragment {
                                event_sequence,
                                index: returned_index,
                                offset: 0,
                                total_bytes,
                                bytes,
                                has_more_items,
                            },
                    }) if event_sequence > 0
                        && expected.is_none_or(|value| value == event_sequence)
                        && returned_index == index
                        && total_bytes > QUEUE_BROWSE_ITEM_BUDGET as u64
                        && !bytes.is_empty()
                        && bytes.len() <= carapana_protocol::MAX_QUEUE_ITEM_FRAGMENT_BYTES
                        && self
                            .queue_refresh_floor
                            .get(&session_id)
                            .is_none_or(|floor| event_sequence >= *floor) =>
                    {
                        Some((event_sequence, has_more_items))
                    }
                    _ => None,
                };
                if let Some((sequence, fragment_more)) = fragment {
                    let identity = ipc_request(
                        &self.socket_path,
                        Envelope::new(DaemonRequest::QueueItemIdentity {
                            session_id: session_id.clone(),
                            index,
                            expected_sequence: sequence,
                        }),
                    );
                    if let Ok(DaemonResponse::QueueItemIdentity {
                        result:
                            carapana_protocol::QueueItemIdentityResult::Found {
                                event_sequence,
                                index: returned_index,
                                message_id,
                                has_more,
                            },
                    }) = identity.map(|response| response.payload)
                        && event_sequence == sequence
                        && returned_index == index
                        && has_more == fragment_more
                        && !message_id.trim().is_empty()
                    {
                        self.queue_refresh_floor.remove(&session_id);
                        self.queue_mutation_requires_refresh = false;
                        self.queue_browse = QueueBrowse::Oversized {
                            session_id,
                            index,
                            sequence,
                            message_id,
                            has_more,
                            stale: false,
                        };
                        self.error = None;
                        return;
                    }
                }
                if let QueueBrowse::Viewing { stale, .. } | QueueBrowse::Oversized { stale, .. } =
                    &mut self.queue_browse
                {
                    *stale = true;
                }
                self.error =
                    Some("Oversized queue item could not be verified; restart inspection.".into());
            }
            Err(carapana_daemon::QueueItemReadError::ContentRejected) => {
                let request = match expected {
                    Some(sequence) => Some(DaemonRequest::QueueItemIdentity {
                        session_id: session_id.clone(),
                        index,
                        expected_sequence: sequence,
                    }),
                    None if index == 0 => Some(DaemonRequest::QueueHeadIdentity {
                        session_id: session_id.clone(),
                    }),
                    None => None,
                };
                let response = request.and_then(|request| {
                    ipc_request(&self.socket_path, Envelope::new(request)).ok()
                });
                if let Some(Envelope {
                    payload:
                        DaemonResponse::QueueItemIdentity {
                            result:
                                carapana_protocol::QueueItemIdentityResult::Found {
                                    event_sequence,
                                    index: returned_index,
                                    message_id,
                                    has_more,
                                },
                        },
                    ..
                }) = response
                    && event_sequence > 0
                    && expected.is_none_or(|sequence| sequence == event_sequence)
                    && returned_index == index
                    && !message_id.trim().is_empty()
                    && self
                        .queue_refresh_floor
                        .get(&session_id)
                        .is_none_or(|floor| event_sequence >= *floor)
                {
                    self.queue_refresh_floor.remove(&session_id);
                    self.queue_mutation_requires_refresh = false;
                    self.queue_browse = QueueBrowse::Oversized {
                        session_id,
                        index,
                        sequence: event_sequence,
                        message_id,
                        has_more,
                        stale: false,
                    };
                    self.error = None;
                    return;
                }
                if let QueueBrowse::Viewing { stale, .. } | QueueBrowse::Oversized { stale, .. } =
                    &mut self.queue_browse
                {
                    *stale = true;
                }
                self.error = Some("Queue item metadata unavailable; restart inspection.".into());
            }
            Err(carapana_daemon::QueueItemReadError::NotQueued) if index == 0 => {
                let response = ipc_request(
                    &self.socket_path,
                    Envelope::new(DaemonRequest::QueueItemPage {
                        session_id: session_id.clone(),
                        index: 0,
                        expected_sequence: expected,
                    }),
                );
                if let Ok(Envelope {
                    payload:
                        DaemonResponse::QueueItemPage {
                            result:
                                carapana_protocol::QueueItemPageResult::Page {
                                    event_sequence,
                                    index: 0,
                                    item: None,
                                    has_more: false,
                                },
                        },
                    ..
                }) = response
                    && event_sequence > 0
                    && expected.is_none_or(|sequence| sequence == event_sequence)
                    && self
                        .queue_refresh_floor
                        .get(&session_id)
                        .is_none_or(|floor| event_sequence >= *floor)
                {
                    self.queue_refresh_floor.remove(&session_id);
                    self.queue_mutation_requires_refresh = false;
                    self.queue_browse = QueueBrowse::Empty {
                        session_id,
                        sequence: event_sequence,
                    };
                    self.error = None;
                    return;
                }
                if let QueueBrowse::Viewing { stale, .. } | QueueBrowse::Oversized { stale, .. } =
                    &mut self.queue_browse
                {
                    *stale = true;
                }
                self.error =
                    Some("Empty queue could not be reconciled; restart and inspect.".into());
            }
            Err(error) => {
                if let QueueBrowse::Viewing { stale, .. } | QueueBrowse::Oversized { stale, .. } =
                    &mut self.queue_browse
                {
                    *stale = true;
                }
                self.error = Some(format!(
                    "Queue page unavailable: {error:?}; press r to restart. Stored work is unchanged."
                ));
            }
        }
    }

    fn handle_key(&mut self, key: KeyEvent) -> bool {
        if self.dialog != DialogState::None {
            self.handle_dialog_key(key);
            return false;
        }
        if let QueueBrowse::Timeline {
            session_id,
            after,
            previous_cursors,
            filter_index,
            max_scroll,
            batch,
        } = &self.queue_browse
        {
            let session_id = session_id.clone();
            let after = *after;
            let filter_index = *filter_index;
            let mut previous_cursors = previous_cursors.clone();
            let next = batch.next_sequence;
            let has_more = batch.has_more;
            let max_scroll = max_scroll.get();
            match key.code {
                KeyCode::Esc => {
                    self.queue_browse = QueueBrowse::Closed;
                    self.error = None;
                }
                KeyCode::Char('r') => self.browse_timeline(session_id, 0, Vec::new(), filter_index),
                KeyCode::Char('n') if has_more => {
                    previous_cursors.push(after);
                    self.browse_timeline(session_id, next, previous_cursors, filter_index);
                }
                KeyCode::Char('p') => {
                    if let Some(previous) = previous_cursors.pop() {
                        self.browse_timeline(session_id, previous, previous_cursors, filter_index);
                    }
                }
                KeyCode::Char('f') | KeyCode::Char('F') | KeyCode::Char('a') => {
                    let count = super::TIMELINE_EVENT_TYPES.len() + 1;
                    let new_index = match key.code {
                        KeyCode::Char('f') => (filter_index + 1) % count,
                        KeyCode::Char('F') => (filter_index + count - 1) % count,
                        _ => 0,
                    };
                    if let QueueBrowse::Timeline { filter_index, .. } = &mut self.queue_browse {
                        *filter_index = new_index;
                    }
                    self.detail_scroll = 0;
                }
                KeyCode::Down => {
                    self.detail_scroll = self
                        .detail_scroll
                        .min(max_scroll)
                        .saturating_add(1)
                        .min(max_scroll);
                }
                KeyCode::Up => {
                    self.detail_scroll = self.detail_scroll.min(max_scroll).saturating_sub(1);
                }
                _ => {}
            }
            return false;
        }
        if let QueueBrowse::Empty { session_id, .. } = &self.queue_browse {
            let session_id = session_id.clone();
            match key.code {
                KeyCode::Esc => {
                    self.queue_browse = QueueBrowse::Closed;
                    self.error = None;
                }
                KeyCode::Char('r') => self.browse_queue_item(session_id, 0, None),
                _ => {}
            }
            return false;
        }
        if let QueueBrowse::Oversized {
            session_id,
            index,
            sequence,
            message_id,
            has_more,
            stale,
            ..
        } = &self.queue_browse
        {
            let (session_id, index, sequence, has_more, stale) =
                (session_id.clone(), *index, *sequence, *has_more, *stale);
            let message_id = message_id.clone();
            match key.code {
                KeyCode::Esc => {
                    self.queue_browse = QueueBrowse::Closed;
                    self.error = None;
                }
                KeyCode::Char('r') => self.browse_queue_item(session_id, 0, None),
                KeyCode::Char('n') if has_more && !stale => {
                    if let Some(next) = index.checked_add(1) {
                        self.browse_queue_item(session_id, next, Some(sequence));
                    }
                }
                KeyCode::Char('p') if index > 0 && !stale => {
                    self.browse_queue_item(session_id, index - 1, Some(sequence))
                }
                KeyCode::Char('d') if !stale && !self.queue_mutation_requires_refresh => {
                    self.dialog = DialogState::ConfirmQueueRemoval {
                        session_id,
                        message_id,
                        expected_sequence: sequence,
                        id_page: 0,
                        id_scroll: 0,
                    };
                }
                KeyCode::Char('o')
                    if has_more && !stale && !self.queue_mutation_requires_refresh =>
                {
                    self.dialog = DialogState::ConfirmQueueMove {
                        session_id,
                        expected_sequence: sequence,
                        message_id,
                        targets: Vec::new(),
                        destination: 0,
                    };
                }
                KeyCode::Char('t') if !stale && !self.queue_mutation_requires_refresh => {
                    self.dialog = DialogState::SelectPagedMove {
                        session_id,
                        expected_sequence: sequence,
                        message_id: message_id.clone(),
                        candidate_id: message_id,
                        index,
                        has_more,
                    };
                    self.error = None;
                }
                _ => {}
            }
            return false;
        }
        if let QueueBrowse::Viewing {
            session_id,
            index,
            sequence,
            has_more,
            stale,
            item,
            ..
        } = &self.queue_browse
        {
            let session_id = session_id.clone();
            let index = *index;
            let sequence = *sequence;
            let has_more = *has_more;
            let stale = *stale;
            let message_id = item.id.clone();
            let item = item.clone();
            match key.code {
                KeyCode::Esc => {
                    self.queue_browse = QueueBrowse::Closed;
                    self.error = None;
                }
                KeyCode::Char('r') => self.browse_queue_item(session_id, 0, None),
                KeyCode::Char('n') if has_more && !stale => {
                    if let Some(next) = index.checked_add(1) {
                        self.browse_queue_item(session_id, next, Some(sequence));
                    }
                }
                KeyCode::Char('p') if index > 0 && !stale => {
                    self.browse_queue_item(session_id, index - 1, Some(sequence))
                }
                KeyCode::Char('d') if !stale && !self.queue_mutation_requires_refresh => {
                    self.dialog = DialogState::ConfirmQueueRemoval {
                        session_id,
                        message_id,
                        expected_sequence: sequence,
                        id_page: 0,
                        id_scroll: 0,
                    };
                }
                KeyCode::Char('o')
                    if has_more && !stale && !self.queue_mutation_requires_refresh =>
                {
                    self.dialog = DialogState::ConfirmQueueMove {
                        session_id,
                        expected_sequence: sequence,
                        message_id,
                        targets: Vec::new(),
                        destination: 0,
                    };
                }
                KeyCode::Char('t') if !stale && !self.queue_mutation_requires_refresh => {
                    self.dialog = DialogState::SelectPagedMove {
                        session_id,
                        expected_sequence: sequence,
                        message_id: message_id.clone(),
                        candidate_id: message_id,
                        index,
                        has_more,
                    };
                    self.error = None;
                }
                KeyCode::Char('i') if !stale && !self.queue_mutation_requires_refresh => {
                    let cursor_byte = item.text.len();
                    self.dialog = DialogState::QueueEdit {
                        draft: QueueEditDraft {
                            session_id,
                            message_id,
                            expected_sequence: sequence,
                            text: item.text,
                            selection: item.selection,
                            preview_scroll: 0,
                            cursor_byte,
                            follow_cursor: true,
                            last_rendered_scroll: std::cell::Cell::new(0),
                        },
                        phase: QueueEditPhase::Editing,
                    };
                    self.error = None;
                }
                KeyCode::Down => self.detail_scroll = self.detail_scroll.saturating_add(1),
                KeyCode::Up => self.detail_scroll = self.detail_scroll.saturating_sub(1),
                _ => {}
            }
            return false;
        }
        match key.code {
            KeyCode::Char('q') => true,
            KeyCode::Char('r') => {
                if self.event_mode {
                    self.events.clear();
                    self.event_feed = EventFeed::Unknown;
                    self.event_cursor = 0;
                    self.event_has_more = false;
                    self.detail_scroll = 0;
                    self.load_event_page();
                } else if self.detail.is_some() {
                    self.workspace_review = None;
                    self.refresh_detail();
                    if self.error.is_none() {
                        self.detail_scroll = 0;
                    }
                } else {
                    self.refresh();
                }
                false
            }
            KeyCode::Esc if self.detail.is_some() => {
                if self.event_mode {
                    self.event_mode = false;
                    self.detail_scroll = 0;
                    self.error = None;
                    return false;
                }
                self.detail = None;
                self.workspace_review = None;
                self.error = None;
                false
            }
            KeyCode::Up if self.detail.is_some() => {
                self.detail_scroll = self.detail_scroll.saturating_sub(1);
                false
            }
            KeyCode::Down if self.detail.is_some() => {
                self.detail_scroll = self.detail_scroll.saturating_add(1);
                false
            }
            KeyCode::Up => {
                if !self.sessions.is_empty() {
                    self.selected = Some(self.selected.map_or(0, |index| index.saturating_sub(1)));
                }
                false
            }
            KeyCode::Down => {
                if !self.sessions.is_empty() {
                    self.selected = Some(
                        self.selected
                            .map_or(0, |index| (index + 1).min(self.sessions.len() - 1)),
                    );
                }
                false
            }
            KeyCode::Enter if self.detail.is_none() => {
                self.open_selected();
                false
            }
            KeyCode::Char('p') if self.detail.is_none() => {
                if let Some(session) = self.sessions.get(self.selected.unwrap_or(usize::MAX)) {
                    self.browse_queue_item(session.session_id.clone(), 0, None);
                }
                false
            }
            KeyCode::Char('e') if self.detail.is_none() => {
                if let Some(session) = self.sessions.get(self.selected.unwrap_or(usize::MAX)) {
                    self.browse_timeline(session.session_id.clone(), 0, Vec::new(), 0);
                }
                false
            }
            KeyCode::Char('c') if self.detail.is_none() => {
                self.begin_create_workspace();
                false
            }
            KeyCode::Char('m') if self.detail.is_some() && !self.event_mode => {
                self.begin_queue_message();
                false
            }
            KeyCode::Char('d')
                if self.detail.is_some() && !self.event_mode && self.workspace_review.is_none() =>
            {
                self.begin_queue_removal();
                false
            }
            KeyCode::Char('o')
                if self.detail.is_some() && !self.event_mode && self.workspace_review.is_none() =>
            {
                self.begin_queue_move();
                false
            }
            KeyCode::Char('i')
                if self.detail.is_some() && !self.event_mode && self.workspace_review.is_none() =>
            {
                self.begin_queue_edit();
                false
            }
            KeyCode::Char('e') if self.detail.is_some() => {
                self.event_mode = true;
                self.detail_scroll = 0;
                if self.events.is_empty() {
                    self.load_event_page();
                } else {
                    self.error = None;
                }
                false
            }
            KeyCode::Char('v') if self.detail.is_some() && !self.event_mode => {
                self.review_workspace();
                false
            }
            KeyCode::Char('h') if self.detail.is_some() && !self.event_mode => {
                self.hibernate_selected();
                false
            }
            KeyCode::Char('s')
                if self.detail.is_some() && !self.event_mode && self.workspace_review.is_none() =>
            {
                self.begin_provider_share(false);
                false
            }
            KeyCode::Char('S')
                if self.detail.is_some() && !self.event_mode && self.workspace_review.is_none() =>
            {
                self.begin_provider_share(true);
                false
            }
            KeyCode::Char('w') if self.detail.is_some() && !self.event_mode => {
                self.wake_selected();
                false
            }
            KeyCode::Char('[') if self.detail.is_some() && !self.event_mode => {
                self.selected_review_file = self.selected_review_file.saturating_sub(1);
                false
            }
            KeyCode::Char(']') if self.detail.is_some() && !self.event_mode => {
                if let Some(review) = &self.workspace_review {
                    self.selected_review_file =
                        (self.selected_review_file + 1).min(review.files.len().saturating_sub(1));
                }
                false
            }
            KeyCode::Char('a') if self.detail.is_some() && !self.event_mode => {
                self.acknowledge_selected_path();
                false
            }
            KeyCode::Char('R') if self.detail.is_some() && !self.event_mode => {
                self.begin_recovery_resume();
                false
            }
            KeyCode::Char('n') if self.event_mode && self.event_has_more => {
                self.load_event_page();
                false
            }
            KeyCode::Esc => {
                self.error = None;
                false
            }
            _ => false,
        }
    }
}

fn valid_selection_value(value: &str) -> bool {
    !value.trim().is_empty() && value.len() <= MAX_SELECTION_FIELD_BYTES
}

const PROTECTED_TUI_CONTENT: &str = "[protected content hidden]";

fn safe_tui_text(value: &str) -> String {
    if carapana_storage::release_is_restricted(value.as_bytes()) {
        return PROTECTED_TUI_CONTENT.to_owned();
    }
    super::terminal_field(value)
}

fn removal_id_pages(id: &str) -> Vec<String> {
    use unicode_segmentation::UnicodeSegmentation;
    let safe = safe_tui_text(id);
    let graphemes: Vec<&str> = safe.graphemes(true).collect();
    if graphemes.is_empty() {
        return vec![String::new()];
    }
    graphemes.chunks(120).map(|chunk| chunk.concat()).collect()
}

// Use the same Ratatui wrapper as the preview. Only the logical line containing the cursor is
// rendered to a temporary buffer; preceding lines contribute counts without a full-screen buffer.
fn cursor_preview_scroll(draft: &QueueEditDraft, width: u16, height: u16) -> Option<u16> {
    use ratatui::{buffer::Buffer, text::Span, widgets::Widget};

    if width == 0 || height == 0 || carapana_storage::release_is_restricted(draft.text.as_bytes()) {
        return None;
    }
    let before_cursor = draft.text.get(..draft.cursor_byte)?;
    let line_start = before_cursor.rfind('\n').map_or(0, |offset| offset + 1);
    let line_end = draft.text[draft.cursor_byte..]
        .find('\n')
        .map_or(draft.text.len(), |offset| draft.cursor_byte + offset);
    let previous = &draft.text[..line_start];
    let previous_count = if previous.is_empty() {
        0
    } else {
        let lines: Vec<Line<'static>> = previous
            .split_terminator('\n')
            .map(|line| Line::from(super::terminal_field(line)))
            .collect();
        Paragraph::new(Text::from(lines))
            .wrap(Wrap { trim: false })
            .line_count(width)
    };
    let caret_style = Style::default()
        .fg(Color::Indexed(231))
        .bg(Color::Indexed(17));
    let line = Line::from(vec![
        Span::raw(super::terminal_field(
            &draft.text[line_start..draft.cursor_byte],
        )),
        Span::styled("│", caret_style),
        Span::raw(super::terminal_field(
            &draft.text[draft.cursor_byte..line_end],
        )),
    ]);
    let paragraph = Paragraph::new(line).wrap(Wrap { trim: false });
    let rows = u16::try_from(paragraph.line_count(width)).ok()?;
    if rows == 0 {
        return None;
    }
    let area = Rect::new(0, 0, width, rows);
    let mut buffer = Buffer::empty(area);
    paragraph.render(area, &mut buffer);
    let caret_index = buffer
        .content()
        .iter()
        .position(|cell| cell.symbol() == "│" && cell.bg == Color::Indexed(17))?;
    let caret_row = previous_count.checked_add(caret_index / usize::from(width))?;
    u16::try_from(caret_row.saturating_sub(usize::from(height.saturating_sub(1)))).ok()
}

// Render-only handling: stored values and IPC payloads remain unchanged. A non-match does not
// establish that a line is free of secrets.
fn sanitize_tui_lines(lines: &mut [Line<'static>]) {
    for line in lines {
        let combined: String = line
            .spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect();
        if carapana_storage::release_is_restricted(combined.as_bytes()) {
            line.spans = vec![PROTECTED_TUI_CONTENT.into()];
            continue;
        }
        for span in &mut line.spans {
            span.content = super::terminal_field(&span.content).into();
        }
    }
}

fn draw(frame: &mut Frame<'_>, app: &App) {
    let [header, content, footer] = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3),
            Constraint::Min(1),
            Constraint::Length(4),
        ])
        .areas(frame.area());

    let title = if let QueueBrowse::Timeline { session_id, .. } = &app.queue_browse {
        format!(
            "Carapanã · {} · Timeline metadata",
            safe_tui_text(session_id)
        )
    } else if let QueueBrowse::Viewing { session_id, .. }
    | QueueBrowse::Empty { session_id, .. }
    | QueueBrowse::Oversized { session_id, .. } = &app.queue_browse
    {
        format!("Carapanã · {} · Queue pages", safe_tui_text(session_id))
    } else if let Some(snapshot) = &app.detail {
        if app.event_mode {
            format!(
                "Carapanã · {} · Events",
                safe_tui_text(&snapshot.session_id)
            )
        } else {
            format!("Carapanã · {}", safe_tui_text(&snapshot.session_id))
        }
    } else {
        "Carapanã · Sessions · e timeline".to_owned()
    };
    frame.render_widget(
        Paragraph::new("Local control · no provider or tool runner")
            .block(Block::default().borders(Borders::ALL).title(title)),
        header,
    );

    let content_block = Block::default().borders(Borders::ALL);
    let inner = content_block.inner(content);
    frame.render_widget(content_block, content);
    let (lines, scroll) = if let QueueBrowse::Timeline {
        batch,
        max_scroll,
        filter_index,
        ..
    } = &app.queue_browse
    {
        let mut lines = vec![Line::from(
            "Event types and timestamps only; no message payloads.",
        )];
        let filter = filter_index
            .checked_sub(1)
            .and_then(|index| super::TIMELINE_EVENT_TYPES.get(index))
            .copied();
        lines.push(Line::from(format!("Filter: {}", filter.unwrap_or("all"))));
        let mut displayed = 0usize;
        for event in &batch.events {
            if filter.is_some_and(|kind| kind != event.event_type) {
                continue;
            }
            displayed += 1;
            lines.push(Line::from(format!(
                "{} · {} · {}",
                event.sequence, event.occurred_at_ms, event.event_type
            )));
        }
        if displayed == 0 {
            lines.push(Line::from("No matching events on this page."));
        }
        lines.push(Line::from(format!(
            "Next sequence: {} · More: {}",
            batch.next_sequence, batch.has_more
        )));
        if let Some(error) = &app.error {
            lines.push(Line::from(error.clone()));
        }
        sanitize_tui_lines(&mut lines);
        let width = usize::from(inner.width.max(1));
        let visual_height = lines
            .iter()
            .map(|line| line.width().max(1).div_ceil(width))
            .sum::<usize>();
        let limit = visual_height
            .saturating_sub(inner.height as usize)
            .min(u16::MAX as usize);
        max_scroll.set(limit);
        (lines, app.detail_scroll.min(limit) as u16)
    } else if let QueueBrowse::Oversized {
        index,
        sequence,
        message_id,
        has_more,
        stale,
        ..
    } = &app.queue_browse
    {
        let mut lines = vec![
            Line::from(format!(
                "Queue item {index} · sequence {sequence}{}",
                if *stale { " · STALE" } else { "" }
            )),
            Line::from(format!("ID: {message_id}")),
            Line::from(
                "Content unavailable under TUI safety or size rules; item remains stored. Metadata only.",
            ),
            Line::from(format!("More items: {has_more}")),
        ];
        if let Some(error) = &app.error {
            lines.push(Line::from(error.clone()));
        }
        sanitize_tui_lines(&mut lines);
        (lines, 0)
    } else if let QueueBrowse::Empty { sequence, .. } = &app.queue_browse {
        let mut lines = vec![Line::from(format!("Queue empty · sequence {sequence}"))];
        if let Some(error) = &app.error {
            lines.push(Line::from(error.clone()));
        }
        sanitize_tui_lines(&mut lines);
        (lines, 0)
    } else if let QueueBrowse::Viewing {
        index,
        sequence,
        item,
        has_more,
        stale,
        ..
    } = &app.queue_browse
    {
        let mut lines = vec![
            Line::from(format!(
                "Queue item {} · sequence {}{}",
                index,
                sequence,
                if *stale {
                    " · STALE: restart before navigation"
                } else {
                    ""
                }
            )),
            Line::from(format!("ID: {}", item.id)),
            Line::from(format!("Text: {}", item.text)),
            Line::from(format!(
                "Selection: {} / {:?} / {:?} / {} / {} / {}",
                item.selection.profile,
                item.selection.work,
                item.selection.autonomy,
                item.selection.provider,
                item.selection.model,
                item.selection.variant
            )),
            Line::from(format!("More items: {has_more}")),
        ];
        if let Some(error) = &app.error {
            lines.push(Line::from(error.clone()));
        }
        sanitize_tui_lines(&mut lines);
        let width = usize::from(inner.width.max(1));
        let visual_height = lines
            .iter()
            .map(|line| line.width().max(1).div_ceil(width))
            .sum::<usize>();
        (
            lines,
            app.detail_scroll
                .min(visual_height.saturating_sub(inner.height as usize)) as u16,
        )
    } else if let Some(snapshot) = &app.detail {
        let mut lines = if app.event_mode {
            event_lines(
                &app.events,
                app.event_cursor,
                app.event_has_more,
                app.event_feed,
                app.error.as_deref(),
            )
        } else {
            detail_lines(
                snapshot,
                app.workspace_review.as_ref(),
                app.selected_review_file,
                &app.dialog,
                app.notice.as_deref(),
                app.error.as_deref(),
            )
        };
        if !app.event_mode {
            let reason = app.pause_reason.label();
            lines.insert(1, Line::from(format!("Pause reason: {reason}")));
        }
        sanitize_tui_lines(&mut lines);
        let width = usize::from(inner.width.max(1));
        let visual_height = lines
            .iter()
            .map(|line| line.width().max(1).div_ceil(width))
            .sum::<usize>();
        let max_scroll = visual_height.saturating_sub(inner.height as usize);
        (lines, app.detail_scroll.min(max_scroll) as u16)
    } else {
        let (mut lines, selected_line) = overview_lines(app);
        sanitize_tui_lines(&mut lines);
        let scroll = selected_line
            .map(|line| overview_scroll(line, inner.height))
            .unwrap_or_default();
        (lines, scroll)
    };
    frame.render_widget(
        Paragraph::new(Text::from(lines))
            .wrap(Wrap { trim: false })
            .scroll((scroll, 0)),
        inner,
    );

    let footer_text = if matches!(app.queue_browse, QueueBrowse::Timeline { .. })
        && app.dialog == DialogState::None
    {
        "n/p pages · f/F filter · a all · r restart · ↑/↓ scroll · Esc back"
    } else if matches!(app.queue_browse, QueueBrowse::Oversized { .. })
        && app.dialog == DialogState::None
    {
        "n/p pages · d remove · t destination · o end · r restart · Esc back (metadata only)"
    } else if matches!(app.queue_browse, QueueBrowse::Empty { .. })
        && app.dialog == DialogState::None
    {
        "r refresh · Esc back (queue empty)"
    } else if matches!(app.queue_browse, QueueBrowse::Viewing { .. })
        && app.dialog == DialogState::None
    {
        "n/p pages · i edit · d remove · t destination · o end · r restart · Esc back"
    } else if matches!(
        &app.dialog,
        DialogState::CreateUncertain {
            phase: CreateUncertainPhase::Inspect,
            ..
        }
    ) {
        "↑/↓ inspect sessions · Enter review retry · Esc discard"
    } else if matches!(
        &app.dialog,
        DialogState::CreateUncertain {
            phase: CreateUncertainPhase::Refresh,
            ..
        }
    ) {
        "r refresh and inspect · Esc discard"
    } else if matches!(
        &app.dialog,
        DialogState::CreateUncertain {
            phase: CreateUncertainPhase::ConfirmRetry,
            ..
        }
    ) {
        "y retry (may duplicate) · n refresh again · Esc discard"
    } else if matches!(
        &app.dialog,
        DialogState::CreateUncertain {
            phase: CreateUncertainPhase::ConfirmDiscard,
            ..
        }
    ) {
        "y discard · n/Esc keep"
    } else if matches!(
        &app.dialog,
        DialogState::QueueMessage {
            stage: QueueStage::Inspect,
            ..
        }
    ) {
        "↑/↓ inspect refreshed snapshot · Enter review retry · Esc discard"
    } else if matches!(
        &app.dialog,
        DialogState::QueueEdit {
            phase: QueueEditPhase::Inspect,
            ..
        }
    ) {
        "n/p pages · r restart · ↑/↓ scroll · Enter return to draft · Esc discard"
    } else if matches!(
        &app.dialog,
        DialogState::AcknowledgePath { .. } | DialogState::ConfirmResume { .. }
    ) {
        "y confirm · n/Esc cancel"
    } else if matches!(&app.dialog, DialogState::ConfirmQueueDraftDiscard { .. }) {
        "y discard draft · n/Esc keep editing"
    } else if matches!(&app.dialog, DialogState::CreateWorkspace { .. }) {
        "Type workspace root · Enter create paused session · Esc cancel"
    } else if let DialogState::QueueMessage { stage, .. } = &app.dialog {
        if *stage == QueueStage::Confirm {
            "y queue · n/Esc cancel"
        } else if *stage == QueueStage::Uncertain {
            "r refresh and inspect · Esc discard draft"
        } else if *stage == QueueStage::ConfirmRetry {
            "y retry (may duplicate) · n refresh again · Esc discard"
        } else if *stage == QueueStage::ConfirmUncertainDiscard {
            "y discard draft · n/Esc keep draft"
        } else {
            "Enter next field · Ctrl+J newline in text · Backspace · Esc cancel"
        }
    } else if app.event_mode {
        "↑/↓ scroll · n next page · r reload · Esc details · q quit"
    } else if app.detail.is_some() {
        "↑/↓ · m queue · d remove · o reorder · r refresh · h sleep · w wake · v review · a ack · R resume · e events · i edit · Esc back · q quit · s/S share"
    } else {
        "↑/↓ select · Enter inspect · p queue pages · c create · r refresh · q quit"
    };
    frame.render_widget(
        Paragraph::new(footer_text)
            .wrap(Wrap { trim: true })
            .block(Block::default().borders(Borders::ALL)),
        footer,
    );
    if !matches!(
        &app.dialog,
        DialogState::CreateUncertain {
            phase: CreateUncertainPhase::Inspect,
            ..
        }
    ) && !matches!(
        &app.dialog,
        DialogState::QueueMessage {
            stage: QueueStage::Inspect,
            ..
        }
    ) && !matches!(
        app.dialog,
        DialogState::QueueEdit {
            phase: QueueEditPhase::Inspect,
            ..
        }
    ) {
        draw_dialog(frame, &app.dialog, app.error.as_deref());
    }
}

fn draw_dialog(frame: &mut Frame<'_>, dialog: &DialogState, error: Option<&str>) {
    let (title, mut lines) = match dialog {
        DialogState::ConfirmQueueDraftDiscard { .. } => (
            "Discard draft?",
            vec![Line::from("y discard · n/Esc keep editing")],
        ),
        DialogState::ConfirmProviderShare {
            provider, revoke, ..
        } => {
            let verb = if *revoke {
                "Forget the allowance to share later context with"
            } else {
                "Allow later context to be shared with"
            };
            (
                "Provider share",
                vec![
                    Line::from(format!("{verb} {}?", safe_tui_text(provider))),
                    Line::from("This session only. Nothing is sent."),
                    Line::from("y confirm · n/Esc cancel"),
                ],
            )
        }
        DialogState::CreateUncertain { phase, .. } => (
            "Session creation uncertain",
            vec![Line::from(match phase {
                CreateUncertainPhase::Refresh => {
                    "Press r to refresh and inspect sessions before retrying."
                }
                CreateUncertainPhase::Inspect => "Inspect sessions.",
                CreateUncertainPhase::ConfirmRetry => {
                    "Session list does not identify workspace. Retry may create a duplicate. Press y to retry."
                }
                CreateUncertainPhase::ConfirmDiscard => {
                    "Discard input? The session may already exist."
                }
            })],
        ),
        DialogState::SelectQueueEdit {
            message_ids,
            selected,
            ..
        } => (
            "Select message to edit",
            vec![
                Line::from(format!(
                    "{} / {} · {}",
                    selected + 1,
                    message_ids.len(),
                    message_ids.get(*selected).map_or("", String::as_str)
                )),
                Line::from("↑/↓ select · Enter edit · Esc cancel"),
            ],
        ),
        DialogState::QueueEdit { draft, phase } => {
            let instructions = match phase {
                QueueEditPhase::Editing => {
                    "←/→ cursor · Ctrl+S selection · Ctrl+J newline · Enter review · Esc discard"
                }
                QueueEditPhase::Selection { .. } => {
                    "Edit selection · Ctrl+U clear · Enter next · Ctrl+X cancel selection · Esc discard"
                }
                QueueEditPhase::Confirm => "y save · n continue editing · Esc discard",
                QueueEditPhase::Recovery { refreshed: false } => {
                    "r refresh before deciding · Esc discard"
                }
                QueueEditPhase::Recovery { refreshed: true } => {
                    "Inspect session: e edit original · q requeue · r refresh · Esc discard"
                }
                QueueEditPhase::Inspect => "↑/↓ inspect snapshot · Enter return to draft",
                QueueEditPhase::ConfirmRequeue => {
                    "May duplicate existing work! y requeue · n cancel"
                }
                QueueEditPhase::ConfirmDiscard { .. } => "Discard draft? y discard · n/Esc keep",
            };
            let mut lines = vec![Line::from(instructions)];
            if let Some(error) = error {
                lines.push(Line::styled(
                    error.to_owned(),
                    Style::default().fg(Color::Red),
                ));
            }
            lines.push(Line::from(format!(
                "Message {} · selection is metadata",
                draft.message_id
            )));
            lines.push(Line::from("PgUp/PgDn scroll draft preview"));
            ("Edit queued message (memory only)", lines)
        }
        DialogState::SelectPagedMove {
            message_id,
            candidate_id,
            index,
            has_more,
            ..
        } => (
            "Choose paged destination",
            vec![
                Line::from(format!(
                    "Move {message_id} before {candidate_id}? Page {index}; more: {has_more}"
                )),
                Line::from("n/p browse · Enter review · Esc cancel"),
            ],
        ),
        DialogState::SelectQueueMove {
            message_ids,
            selected,
            ..
        } => (
            "Select message to move",
            vec![
                Line::from(format!(
                    "{} / {} · {}",
                    selected + 1,
                    message_ids.len(),
                    message_ids.get(*selected).map_or("", String::as_str)
                )),
                Line::from("↑/↓ select · Enter choose destination · Esc cancel"),
            ],
        ),
        DialogState::ConfirmQueueMove {
            message_id,
            targets,
            destination,
            ..
        } => {
            let target = match targets.get(*destination) {
                Some(id) => format!("before {id}"),
                None => "to end".into(),
            };
            (
                "Choose destination",
                vec![
                    Line::from(format!("Move {message_id} {target}?")),
                    Line::from("Review the ID; item content may be hidden."),
                    Line::from("↑/↓ destination · y confirm · n/Esc cancel"),
                ],
            )
        }
        DialogState::SelectQueueRemoval {
            message_ids,
            selected,
            ..
        } => {
            let id = message_ids.get(*selected).map_or("", String::as_str);
            (
                "Select queued message",
                vec![
                    Line::from(format!("{} / {} · {id}", selected + 1, message_ids.len())),
                    Line::from("↑/↓ select · Enter review · Esc cancel"),
                ],
            )
        }
        DialogState::ConfirmQueueRemoval {
            message_id,
            id_page,
            ..
        } => {
            let pages = removal_id_pages(message_id);
            let page = (*id_page).min(pages.len() - 1);
            (
                "Remove",
                vec![
                    Line::from(format!(
                        "Remove queued message · ID part {}/{} · ←/→ change part",
                        page + 1,
                        pages.len()
                    )),
                    Line::from(pages[page].clone()),
                    Line::from("Content may be hidden; inspect the ID before confirming."),
                    Line::from("y confirm · n/Esc cancel; active work is not cancelled."),
                ],
            )
        }
        DialogState::CreateWorkspace { input } => (
            "Create paused session",
            vec![
                Line::from("Workspace root (input hidden; relative paths use current directory):"),
                Line::from(if input.is_empty() {
                    "[type path]".to_owned()
                } else {
                    "•".repeat(input.chars().count().min(64))
                }),
                Line::from("The path is sent only as input; no provider or tools will start."),
            ],
        ),
        DialogState::QueueMessage {
            stage,
            input,
            draft,
            ..
        } => {
            let prompt = match stage {
                QueueStage::Text => "Message text (Ctrl+J inserts a newline):",
                QueueStage::Profile => "Profile id:",
                QueueStage::Work => "Work mode (`plan` or `execute`; stored as data only):",
                QueueStage::Autonomy => "Autonomy (`ask`, `auto`, or `yolo`; stored as data only):",
                QueueStage::Provider => "Provider id (metadata only; no provider will start):",
                QueueStage::Model => "Model id (metadata only; no provider will start):",
                QueueStage::Variant => "Variant id:",
                QueueStage::Confirm => "Queue this message without starting work?",
                QueueStage::Uncertain => {
                    "Outcome uncertain; press r to refresh and inspect the session."
                }
                QueueStage::Inspect => "Inspect refreshed session.",
                QueueStage::ConfirmRetry => {
                    "Retry may duplicate work. Press y to retry or n to refresh again."
                }
                QueueStage::ConfirmUncertainDiscard => {
                    "Discard draft? The original enqueue may have succeeded."
                }
            };
            let mut lines = vec![Line::from(prompt)];
            if *stage == QueueStage::Confirm {
                lines.push(Line::from(format!("Text size: {} bytes", draft.text.len())));
                lines.push(Line::from(format!(
                    "Selection: {} · {:?} · {:?} · {} · {} · {}",
                    draft.profile,
                    draft.work,
                    draft.autonomy,
                    draft.provider,
                    draft.model,
                    draft.variant
                )));
                lines.push(Line::from(
                    "The selection is not permission or provider availability.",
                ));
            } else {
                lines.push(Line::from(input.clone()));
            }
            ("Queue explicit intent", lines)
        }
        _ => return,
    };
    if let Some(error) = error
        && !matches!(dialog, DialogState::QueueEdit { .. })
    {
        lines.push(Line::from(""));
        lines.push(Line::styled(
            error.to_owned(),
            Style::default().fg(Color::Red),
        ));
    }
    sanitize_tui_lines(&mut lines);

    let area = frame.area();
    let width = area.width.saturating_sub(4).min(80);
    let height = area.height.saturating_sub(2).min(14);
    if width == 0 || height == 0 {
        return;
    }
    let popup = Rect::new(
        area.x + (area.width - width) / 2,
        area.y + (area.height - height) / 2,
        width,
        height,
    );
    frame.render_widget(Clear, popup);
    if let DialogState::ConfirmQueueRemoval {
        message_id,
        id_page,
        id_scroll,
        ..
    } = dialog
    {
        frame.render_widget(Block::default().borders(Borders::ALL).title(title), popup);
        let inner = popup.inner(ratatui::layout::Margin::new(1, 1));
        if inner.width < 14 || inner.height < 4 {
            frame.render_widget(Paragraph::new("Enlarge terminal"), inner);
            return;
        }
        let [header, body, warning, footer] = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(1),
                Constraint::Min(1),
                Constraint::Length(1),
                Constraint::Length(1),
            ])
            .areas(inner);
        let pages = removal_id_pages(message_id);
        let page = (*id_page).min(pages.len() - 1);
        frame.render_widget(
            Paragraph::new(format!("ID part {}/{} <> ^v", page + 1, pages.len())),
            header,
        );
        let paragraph = Paragraph::new(pages[page].clone()).wrap(Wrap { trim: false });
        let max_scroll = paragraph
            .line_count(body.width)
            .saturating_sub(usize::from(body.height));
        let scroll = usize::from(*id_scroll)
            .min(max_scroll)
            .min(usize::from(u16::MAX)) as u16;
        frame.render_widget(paragraph.scroll((scroll, 0)), body);
        frame.render_widget(Paragraph::new("Content hidden?"), warning);
        frame.render_widget(Paragraph::new("y yes n/Esc no"), footer);
        return;
    }
    if let DialogState::QueueEdit { draft, phase } = dialog {
        frame.render_widget(Block::default().borders(Borders::ALL).title(title), popup);
        let inner = popup.inner(ratatui::layout::Margin::new(1, 1));
        let [heading, body] = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Length(4), Constraint::Min(0)])
            .areas(inner);
        frame.render_widget(
            Paragraph::new(Text::from(lines)).wrap(Wrap { trim: false }),
            heading,
        );
        let mut content: Vec<Line<'static>> =
            if let QueueEditPhase::Selection { field, input, .. } = phase {
                vec![Line::from(format!(
                    "{field:?}: {}",
                    safe_tui_text(&input.0)
                ))]
            } else if carapana_storage::release_is_restricted(draft.text.as_bytes()) {
                vec![Line::from(PROTECTED_TUI_CONTENT)]
            } else {
                let mut preview = draft.text.clone();
                if matches!(phase, QueueEditPhase::Editing) {
                    preview.insert(draft.cursor_byte, '│');
                }
                preview
                    .split('\n')
                    .map(|line| Line::from(super::terminal_field(line)))
                    .collect()
            };
        if matches!(
            phase,
            QueueEditPhase::Confirm | QueueEditPhase::ConfirmRequeue
        ) {
            let mut summary = vec![Line::from(
                "Selection (stored data; does not authorize execution):",
            )];
            for field in [
                QueueSelectionField::Profile,
                QueueSelectionField::Work,
                QueueSelectionField::Autonomy,
                QueueSelectionField::Provider,
                QueueSelectionField::Model,
                QueueSelectionField::Variant,
            ] {
                summary.push(Line::from(format!(
                    "{field:?}: {}",
                    safe_tui_text(&field.value(&draft.selection))
                )));
            }
            summary.push(Line::from("Message text:"));
            summary.append(&mut content);
            content = summary;
        }
        let paragraph = Paragraph::new(Text::from(content)).wrap(Wrap { trim: false });
        let max_scroll = if body.width == 0 || body.height == 0 {
            0
        } else {
            u16::try_from(
                paragraph
                    .line_count(body.width)
                    .saturating_sub(usize::from(body.height)),
            )
            .unwrap_or(u16::MAX)
        };
        let scroll = if matches!(phase, QueueEditPhase::Editing) && draft.follow_cursor {
            cursor_preview_scroll(draft, body.width, body.height).unwrap_or(0)
        } else {
            draft.preview_scroll
        }
        .min(max_scroll);
        draft.last_rendered_scroll.set(scroll);
        frame.render_widget(paragraph.scroll((scroll, 0)), body);
    } else {
        frame.render_widget(
            Paragraph::new(Text::from(std::mem::take(&mut lines)))
                .wrap(Wrap { trim: false })
                .block(Block::default().borders(Borders::ALL).title(title)),
            popup,
        );
    }
}

fn overview_lines(app: &App) -> (Vec<Line<'static>>, Option<usize>) {
    const MAX_VISIBLE_ATTENTION: usize = 3;
    let attention_ids = app
        .attention
        .iter()
        .map(|item| item.session_id.as_str())
        .collect::<HashSet<_>>();
    let mut lines = vec![Line::styled(
        format!("Needs attention ({})", app.attention.len()),
        Style::default()
            .fg(Color::Yellow)
            .add_modifier(Modifier::BOLD),
    )];
    match app.attention_state {
        AttentionState::Unavailable => {
            lines.push(Line::from("  Attention unavailable; refresh required."))
        }
        AttentionState::RecoveryOnly => lines.push(Line::from(
            "  Extended attention unavailable; showing recovery only.",
        )),
        AttentionState::Stale => lines.push(Line::from(
            "  Attention data may be outdated; refresh required.",
        )),
        AttentionState::Current => {}
    }
    if app.attention.is_empty() {
        match app.attention_state {
            AttentionState::RecoveryOnly => lines.push(Line::from("  No recovery items.")),
            AttentionState::Current => lines.push(Line::from("  Nothing needs attention.")),
            AttentionState::Unavailable | AttentionState::Stale => {}
        }
    } else {
        for item in app.attention.iter().take(MAX_VISIBLE_ATTENTION) {
            lines.push(Line::from(format!(
                "  ! {} · {:?}{}",
                item.session_id,
                item.reason,
                if item.active_work_uncertain {
                    " · work uncertain"
                } else {
                    ""
                }
            )));
        }
        if app.attention.len() > MAX_VISIBLE_ATTENTION {
            lines.push(Line::from(format!(
                "  … and {} more; inspect sessions below",
                app.attention.len() - MAX_VISIBLE_ATTENTION
            )));
        }
    }

    lines.push(Line::from(""));
    lines.push(Line::styled(
        format!("Sessions ({})", app.sessions.len()),
        Style::default().add_modifier(Modifier::BOLD),
    ));
    if app.selected.is_none() && !app.sessions.is_empty() {
        lines.push(Line::from(
            "  Selection unavailable; use arrow keys to select a session.",
        ));
    }
    let mut selected_line = None;
    if app.sessions.is_empty() {
        lines.push(Line::from("  No sessions."));
    } else {
        for (index, session) in app.sessions.iter().enumerate() {
            let selected = Some(index) == app.selected;
            let attention = attention_ids.contains(session.session_id.as_str());
            let marker = if selected { ">" } else { " " };
            let attention_marker = if attention { "!" } else { " " };
            let line = format!(
                "{marker}{attention_marker} {} · {:?} · queued {} · active {}",
                session.session_id,
                session.status,
                session.queued_count,
                session.has_active_message,
            );
            if selected {
                selected_line = Some(lines.len());
            }
            lines.push(if selected {
                Line::styled(line, Style::default().add_modifier(Modifier::REVERSED))
            } else {
                Line::from(line)
            });
        }
    }
    if let Some(error) = &app.error {
        lines.push(Line::from(""));
        lines.push(Line::styled(
            format!("Connection/error: {error} · press r to retry"),
            Style::default().fg(Color::Red),
        ));
    }
    if let Some(notice) = &app.notice {
        lines.push(Line::from(""));
        lines.push(Line::styled(
            notice.clone(),
            Style::default().fg(Color::Green),
        ));
    }
    (lines, selected_line)
}

fn overview_scroll(selected_line: usize, viewport_height: u16) -> u16 {
    let height = viewport_height as usize;
    selected_line
        .saturating_add(1)
        .saturating_sub(height)
        .min(u16::MAX as usize) as u16
}

fn detail_lines(
    snapshot: &SessionSnapshot,
    workspace_review: Option<&WorkspaceFileReview>,
    selected_review_file: usize,
    dialog: &DialogState,
    notice: Option<&str>,
    error: Option<&str>,
) -> Vec<Line<'static>> {
    let mut lines = vec![
        Line::from(format!("Status: {:?}", snapshot.status)),
        Line::from(format!("Event sequence: {}", snapshot.event_sequence)),
        Line::from(format!(
            "Active work uncertain: {}",
            snapshot.active_work_uncertain
        )),
        Line::from(format!(
            "Recovery needs revalidation: {}",
            snapshot.recovery_needs_revalidation
        )),
        Line::from(format!("Attached clients: {}", snapshot.attached_clients)),
        Line::from(""),
    ];
    if let Some(active) = &snapshot.active_message {
        lines.push(Line::styled(
            format!("Active: {} · {}", active.id, active.text),
            Style::default().fg(Color::Cyan),
        ));
    }
    lines.push(Line::styled(
        format!("Queued messages ({})", snapshot.queued_messages.len()),
        Style::default().add_modifier(Modifier::BOLD),
    ));
    if snapshot.queued_messages.is_empty() {
        lines.push(Line::from("  No queued messages."));
    } else {
        for message in &snapshot.queued_messages {
            lines.push(Line::from(format!("  {} · {}", message.id, message.text)));
        }
    }
    if let Some(review) = workspace_review {
        lines.push(Line::from(""));
        lines.push(Line::styled(
            format!("Workspace review ({})", review.files.len()),
            Style::default().add_modifier(Modifier::BOLD),
        ));
        lines.push(Line::from(
            "  Read-only report; this does not authorize resuming.",
        ));
        if review.files.is_empty() {
            lines.push(Line::from("  No explicitly observed files."));
        } else {
            for (index, file) in review.files.iter().enumerate() {
                let line = format!(
                    "{} {:?} · {}",
                    if index == selected_review_file {
                        ">"
                    } else {
                        " "
                    },
                    file.path,
                    workspace_review_status_label(file.status)
                );
                lines.push(if index == selected_review_file {
                    Line::styled(line, Style::default().add_modifier(Modifier::REVERSED))
                } else {
                    Line::from(line)
                });
            }
        }
    }
    match dialog {
        DialogState::None
        | DialogState::CreateWorkspace { .. }
        | DialogState::CreateUncertain { .. }
        | DialogState::SelectQueueRemoval { .. }
        | DialogState::ConfirmQueueRemoval { .. }
        | DialogState::SelectQueueMove { .. }
        | DialogState::SelectPagedMove { .. }
        | DialogState::ConfirmQueueMove { .. }
        | DialogState::SelectQueueEdit { .. }
        | DialogState::QueueEdit { .. }
        | DialogState::ConfirmQueueDraftDiscard { .. }
        | DialogState::QueueMessage { .. }
        | DialogState::ConfirmProviderShare { .. } => {}
        DialogState::AcknowledgePath { path, status, .. } => {
            lines.push(Line::from(""));
            lines.push(Line::styled(
                format!(
                    "Confirm acknowledgment: {:?} · {}?",
                    path,
                    workspace_review_status_label(*status)
                ),
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD),
            ));
            lines.push(Line::from(
                "This records your review of this path; it does not resume the session.",
            ));
        }
        DialogState::ConfirmResume { .. } => {
            lines.push(Line::from(""));
            lines.push(Line::styled(
                "Confirm recovery resume? The daemon will revalidate paths again.",
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD),
            ));
            lines.push(Line::from(
                "This clears recovery pause only; no provider or tools are started.",
            ));
        }
    }
    if let Some(notice) = notice {
        lines.push(Line::from(""));
        lines.push(Line::styled(
            notice.to_owned(),
            Style::default().fg(Color::Green),
        ));
    }
    if let Some(error) = error {
        lines.push(Line::from(""));
        lines.push(Line::styled(
            format!("Action/error: {error} · press r to refresh"),
            Style::default().fg(Color::Red),
        ));
    }
    lines
}

fn workspace_review_status_label(status: WorkspaceFileReviewStatus) -> &'static str {
    match status {
        WorkspaceFileReviewStatus::Unchanged => "unchanged",
        WorkspaceFileReviewStatus::Changed => "changed",
        WorkspaceFileReviewStatus::Missing => "missing",
        WorkspaceFileReviewStatus::Unreadable => "unreadable",
        WorkspaceFileReviewStatus::Unsafe => "unsafe",
        WorkspaceFileReviewStatus::TooLarge => "too_large",
        WorkspaceFileReviewStatus::Unavailable => "unavailable",
    }
}

fn event_lines(
    events: &[TuiEventRecord],
    cursor: i64,
    has_more: bool,
    feed: EventFeed,
    error: Option<&str>,
) -> Vec<Line<'static>> {
    let mut lines = vec![Line::styled(
        format!("Event history · {} loaded · cursor {cursor}", events.len()),
        Style::default().add_modifier(Modifier::BOLD),
    )];
    if feed == EventFeed::Legacy {
        lines.push(Line::styled(
            "Legacy event feed; queue edits and other newer events may be unavailable.",
            Style::default().fg(Color::Yellow),
        ));
    } else if feed == EventFeed::Full {
        lines.push(Line::styled(
            "Historical pause outcomes unavailable; showing earlier event feed.",
            Style::default().fg(Color::Yellow),
        ));
    }
    if events.is_empty() {
        if error.is_none() && feed != EventFeed::Unknown {
            lines.push(Line::from("  No events available."));
        }
    } else {
        for event in events {
            let description = match &event.event {
                TuiEvent::Queued { message_id } => format!("Queue message added: {message_id}"),
                TuiEvent::Existing(event) => format!("{event:?}"),
                TuiEvent::Removed { message_id } => format!("Queue message removed: {message_id}"),
                TuiEvent::Moved {
                    message_id,
                    before_message_id,
                } => match before_message_id {
                    Some(before) => format!("Queue message moved: {message_id} before {before}"),
                    None => format!("Queue message moved: {message_id} to end"),
                },
                TuiEvent::Edited { message_id } => format!("Queue message edited: {message_id}"),
                TuiEvent::PausedForOutcome {
                    message_id,
                    outcome,
                } => format!(
                    "Message {message_id} paused: {}",
                    PauseReasonView::Current(Some(*outcome)).label()
                ),
            };
            lines.push(Line::from(format!(
                "{} · {} · {description}",
                event.sequence, event.occurred_at_ms
            )));
        }
    }
    if has_more {
        lines.push(Line::styled(
            format!("More events available after cursor {cursor}; press n."),
            Style::default().fg(Color::Yellow),
        ));
    }
    if let Some(error) = error {
        lines.push(Line::styled(
            format!("Event read failed: {error} · press r to reload"),
            Style::default().fg(Color::Red),
        ));
    }
    lines
}

pub(super) fn queued_turn_assessment_sentence(status: QueuedTurnStatus) -> &'static str {
    match status {
        QueuedTurnStatus::NeedsConfirmation => {
            "This provider is not allowed for this session yet. Nothing was sent."
        }
        QueuedTurnStatus::SensitiveMarker => {
            "The queued message contains a blocked marker. Nothing was sent."
        }
        QueuedTurnStatus::MessageNotQueued => "That message is not queued. Nothing was sent.",
        QueuedTurnStatus::ProviderUnavailable => {
            "No resolved provider catalog is available. Nothing was sent."
        }
        QueuedTurnStatus::ModelUnavailable => "The saved model is unavailable. Nothing was sent.",
        QueuedTurnStatus::VariantUnsupported => {
            "The saved variant is unsupported. Nothing was sent."
        }
        QueuedTurnStatus::Unclassified => {
            "The queued message is unclassified, so no request was built. Nothing was sent."
        }
        QueuedTurnStatus::Ready => "A request was allowed and discarded. Nothing was sent.",
    }
}

pub(super) fn run(socket_path: &Path) -> Result<(), Box<dyn Error>> {
    let mut app = App::new(socket_path);
    app.refresh();
    let mut terminal: Terminal<CrosstermBackend<io::Stdout>> = ratatui::init();
    let result = (|| {
        loop {
            terminal.draw(|frame| draw(frame, &app))?;
            if let Event::Key(key) = event::read()? {
                let size = terminal.size()?;
                if handle_key_with_terminal_size(&mut app, key, size.width, size.height) {
                    break;
                }
            }
        }
        Ok::<_, Box<dyn Error>>(())
    })();
    ratatui::restore();
    result
}

fn handle_key_with_terminal_size(app: &mut App, key: KeyEvent, width: u16, height: u16) -> bool {
    clamp_removal_scroll(&mut app.dialog, width, height);
    if matches!(app.dialog, DialogState::ConfirmQueueRemoval { .. })
        && key.code == KeyCode::Char('y')
        && (width.saturating_sub(6).min(78) < 14 || height.saturating_sub(4).min(12) < 4)
    {
        app.error = Some("Enlarge terminal before confirming removal.".into());
        return false;
    }
    let quit = app.handle_key(key);
    clamp_removal_scroll(&mut app.dialog, width, height);
    quit
}

fn clamp_removal_scroll(dialog: &mut DialogState, width: u16, height: u16) {
    let inner_width = width.saturating_sub(6).min(78);
    let inner_height = height.saturating_sub(4).min(12);
    if inner_width < 14 || inner_height < 4 {
        return;
    }
    if let DialogState::ConfirmQueueRemoval {
        message_id,
        id_page,
        id_scroll,
        ..
    } = dialog
    {
        let pages = removal_id_pages(message_id);
        let page = (*id_page).min(pages.len() - 1);
        let paragraph = Paragraph::new(pages[page].clone()).wrap(Wrap { trim: false });
        let max = paragraph
            .line_count(inner_width)
            .saturating_sub(usize::from(inner_height - 3));
        *id_scroll = usize::from(*id_scroll).min(max).min(usize::from(u16::MAX)) as u16;
    }
}

#[cfg(test)]
mod tests {
    use super::{App, workspace_review_status_label};
    use carapana_daemon::{DaemonRuntime, IpcServer};
    use carapana_protocol::{
        AttentionItem, AttentionReason, Autonomy, DaemonSessionEvent, Outcome, QueuedMessage,
        Selection, SessionStatus, SessionSummary, WorkMode, WorkspaceFileReviewStatus,
    };
    use carapana_storage::{SessionRegistry, WorkspaceMetadata};
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use ratatui::{Terminal, backend::TestBackend};
    use std::{
        fs,
        os::unix::fs::PermissionsExt,
        path::PathBuf,
        sync::{
            Arc,
            atomic::{AtomicBool, AtomicU64, Ordering},
        },
        thread,
        time::SystemTime,
    };

    #[cfg(not(target_os = "macos"))]
    use std::os::unix::ffi::OsStringExt;

    struct PrivateDir(PathBuf);

    #[test]
    fn tui_desk_is_not_approved_by_a_foreign_mint() {
        use carapana_core::command_approval::{
            ApprovalSubject, CommandApprovalError, CommandApprovalState, LocalControlProposal,
            LocalOperatorDesk,
        };
        use std::path::Path;

        let mut app = App::new(Path::new("synthetic.sock"));
        let proposal =
            LocalControlProposal::new("session-1", "queue-remove", "remove", "message-1").unwrap();
        let mut request = app.operator.open(&proposal, 2, 1).unwrap();
        let id = request.id();
        let stranger = LocalOperatorDesk::mint();
        assert!(matches!(
            stranger.approve(&mut request, &id, proposal.workspace(), proposal.task(), 1),
            Err(CommandApprovalError::UnauthenticatedOrigin)
        ));
        assert_eq!(request.state(), CommandApprovalState::Pending);
        assert!(
            app.with_operator("session-1", "queue-remove", "remove", "message-1", |_| ())
                .is_ok()
        );
        assert!(
            app.with_operator(" ", "queue-remove", "remove", " ", |_| ())
                .is_ok()
        );
    }

    #[test]
    fn removal_id_pagination_preserves_combined_graphemes_and_repetition() {
        let id = format!("{}e\u{301}{}", "界".repeat(119), "e\u{301}界".repeat(130));
        let pages = super::removal_id_pages(&id);
        assert!(pages.len() > 1);
        assert_eq!(pages.concat(), id);
        assert!(pages.iter().all(|page| !page.starts_with('\u{301}')));
    }

    #[test]
    fn removal_wide_identifier_reconstructs_after_terminal_resize() {
        let directory = PrivateDir::new();
        let mut app = App::new(&directory.0.join("unused.sock"));
        let id: String = (0..60)
            .map(|n| char::from_u32(0x4e00 + n).unwrap())
            .collect();
        app.dialog = super::DialogState::ConfirmQueueRemoval {
            session_id: "session".into(),
            message_id: id.clone(),
            expected_sequence: 42,
            id_page: 0,
            id_scroll: 0,
        };
        let mut terminal = Terminal::new(TestBackend::new(24, 8)).unwrap();
        for (width, height) in [(24, 8), (30, 9), (24, 8)] {
            terminal.backend_mut().resize(width, height);
            for _ in 0..120 {
                super::handle_key_with_terminal_size(
                    &mut app,
                    KeyEvent::new(KeyCode::Up, KeyModifiers::NONE),
                    width,
                    height,
                );
            }
            let mut collected = String::new();
            let mut seen = std::collections::HashSet::new();
            for _ in 0..120 {
                terminal.draw(|frame| super::draw(frame, &app)).unwrap();
                let buffer = terminal.backend().buffer();
                let popup_width = width.saturating_sub(4).min(80);
                let popup_height = height.saturating_sub(2).min(14);
                let x = (width - popup_width) / 2 + 1;
                let y = (height - popup_height) / 2 + 2;
                for row in y..y + popup_height - 5 {
                    for column in x..x + popup_width - 2 {
                        let symbol = buffer[(column, row)].symbol();
                        if let Some(character) = symbol.chars().next()
                            && id.contains(character)
                            && seen.insert(character)
                        {
                            collected.push(character);
                        }
                    }
                }
                super::handle_key_with_terminal_size(
                    &mut app,
                    KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
                    width,
                    height,
                );
            }
            assert_eq!(collected, id, "rendered ID differs at {width}x{height}");
            assert!(
                matches!(&app.dialog, super::DialogState::ConfirmQueueRemoval { message_id, expected_sequence: 42, .. } if message_id == &id)
            );
        }
    }

    #[test]
    fn removal_confirmation_rejects_small_terminal_after_resize() {
        let directory = PrivateDir::new();
        let mut app = App::new(&directory.0.join("unused.sock"));
        let id = format!("start{}end", "界".repeat(120));
        app.dialog = super::DialogState::ConfirmQueueRemoval {
            session_id: "session".into(),
            message_id: id.clone(),
            expected_sequence: 42,
            id_page: 0,
            id_scroll: 0,
        };
        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
        super::handle_key_with_terminal_size(&mut app, key(KeyCode::Right), 24, 8);
        assert!(matches!(
            &app.dialog,
            super::DialogState::ConfirmQueueRemoval { id_page: 1, .. }
        ));
        super::handle_key_with_terminal_size(&mut app, key(KeyCode::Char('y')), 19, 8);
        assert!(
            matches!(&app.dialog, super::DialogState::ConfirmQueueRemoval { message_id, expected_sequence: 42, id_page: 1, .. } if message_id == &id)
        );
        assert!(app.error.as_deref().unwrap().contains("Enlarge"));
        super::handle_key_with_terminal_size(&mut app, key(KeyCode::Left), 24, 8);
        assert!(matches!(
            &app.dialog,
            super::DialogState::ConfirmQueueRemoval { id_page: 0, .. }
        ));
        for _ in 0..150 {
            super::handle_key_with_terminal_size(&mut app, key(KeyCode::Down), 24, 8);
        }
        let at_end = match &app.dialog {
            super::DialogState::ConfirmQueueRemoval { id_scroll, .. } => *id_scroll,
            _ => panic!("confirmation dialog closed"),
        };
        assert!(at_end > 0);
        super::handle_key_with_terminal_size(&mut app, key(KeyCode::Up), 24, 8);
        assert!(
            matches!(&app.dialog, super::DialogState::ConfirmQueueRemoval { id_scroll, .. } if *id_scroll == at_end - 1)
        );
        super::handle_key_with_terminal_size(&mut app, key(KeyCode::Char('y')), 24, 6);
        assert!(matches!(
            app.dialog,
            super::DialogState::ConfirmQueueRemoval { .. }
        ));
        super::handle_key_with_terminal_size(&mut app, key(KeyCode::Char('n')), 19, 6);
        assert!(matches!(app.dialog, super::DialogState::None));
    }

    #[test]
    fn removal_confirmation_scrolls_wide_id_in_small_terminal() {
        let directory = PrivateDir::new();
        let mut app = App::new(&directory.0.join("unused.sock"));
        let id = format!("START{}END", "界".repeat(50));
        app.dialog = super::DialogState::ConfirmQueueRemoval {
            session_id: "session".into(),
            message_id: id.clone(),
            expected_sequence: 1,
            id_page: 0,
            id_scroll: 0,
        };
        let mut terminal = Terminal::new(TestBackend::new(24, 8)).unwrap();
        let screen = |terminal: &Terminal<TestBackend>| {
            terminal
                .backend()
                .buffer()
                .content()
                .iter()
                .map(|cell| cell.symbol())
                .collect::<String>()
        };
        terminal.draw(|frame| super::draw(frame, &app)).unwrap();
        assert!(screen(&terminal).contains("START"));
        assert!(screen(&terminal).contains("Content hidden"));
        assert!(screen(&terminal).contains("y yes n/Esc no"));
        for _ in 0..20 {
            super::handle_key_with_terminal_size(
                &mut app,
                KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
                24,
                8,
            );
        }
        terminal.draw(|frame| super::draw(frame, &app)).unwrap();
        assert!(screen(&terminal).contains("D "));
        assert!(screen(&terminal).contains("y yes n/Esc no"));
        super::handle_key_with_terminal_size(
            &mut app,
            KeyEvent::new(KeyCode::Up, KeyModifiers::NONE),
            24,
            8,
        );
        terminal.draw(|frame| super::draw(frame, &app)).unwrap();
        assert!(screen(&terminal).contains("EN"));
        assert!(
            matches!(&app.dialog, super::DialogState::ConfirmQueueRemoval { message_id, .. } if message_id == &id)
        );
    }

    #[test]
    fn removal_confirmation_pages_long_identifier_without_changing_it() {
        let directory = PrivateDir::new();
        let mut app = App::new(&directory.0.join("unused.sock"));
        let message_id = format!("BEGIN-{}END-MARKER", "x".repeat(270));
        app.queue_browse = super::QueueBrowse::Oversized {
            session_id: "session-1".into(),
            index: 0,
            sequence: 1,
            message_id: message_id.clone(),
            has_more: false,
            stale: false,
        };
        app.handle_key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE));
        let mut terminal = Terminal::new(TestBackend::new(100, 24)).unwrap();
        let screen = |terminal: &Terminal<TestBackend>| {
            terminal
                .backend()
                .buffer()
                .content()
                .iter()
                .map(|cell| cell.symbol())
                .collect::<String>()
        };
        terminal.draw(|frame| super::draw(frame, &app)).unwrap();
        assert!(screen(&terminal).contains("ID part 1/3"));
        app.handle_key(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE));
        terminal.draw(|frame| super::draw(frame, &app)).unwrap();
        assert!(screen(&terminal).contains("ID part 2/3"));
        app.handle_key(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE));
        terminal.draw(|frame| super::draw(frame, &app)).unwrap();
        assert!(screen(&terminal).contains("END-MARKER"));
        app.handle_key(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE));
        terminal.draw(|frame| super::draw(frame, &app)).unwrap();
        assert!(screen(&terminal).contains("ID part 2/3"));
        app.handle_key(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE));
        assert!(matches!(app.dialog, super::DialogState::None));
        assert!(
            matches!(&app.queue_browse, super::QueueBrowse::Oversized { message_id: current, stale: false, .. } if current == &message_id)
        );
    }

    #[test]
    fn paged_move_selects_arbitrary_destination_and_rejects_stale_selection() {
        let directory = PrivateDir::new();
        let database = directory.0.join("sessions.sqlite3");
        let mut registry = SessionRegistry::open(&database).unwrap();
        registry.create("session-1", 10).unwrap();
        let mut items = Vec::new();
        for index in 0..9 {
            let mut item = message_with_id(format!("item-{index}"));
            item.text = "x".repeat(8192);
            item.selection.model = format!("model-{index}");
            registry.enqueue("session-1", item.clone(), 11).unwrap();
            items.push(item);
        }
        let oversized = "z".repeat(1024 * 1024 + 1);
        let status = std::process::Command::new("python3")
            .arg("-c")
            .arg("import sqlite3,sys\nc=sqlite3.connect(sys.argv[1])\nt='z'*(1024*1024+1)\nc.execute(\"UPDATE session_events SET payload_json=json_set(payload_json, '$.message.text', ?) WHERE session_id='session-1' AND event_type='message_queued' AND json_extract(payload_json, '$.message.id')='item-2'\", (t,))\nc.execute(\"UPDATE session_snapshots SET state_json=json_set(state_json, '$.queued_messages[2].text', ?) WHERE session_id='session-1'\", (t,))\nc.commit()")
            .arg(&database)
            .status()
            .unwrap();
        assert!(status.success());
        items[2].text = oversized;
        let socket = directory.0.join("daemon.sock");
        let mut runtime = DaemonRuntime::open(&database, 20).unwrap();
        let server = IpcServer::bind(&socket).unwrap();
        let shutdown = Arc::new(AtomicBool::new(false));
        let signal = Arc::clone(&shutdown);
        let worker = thread::spawn(move || server.serve_until(&mut runtime, &signal).unwrap());
        let mut app = App::new(&socket);
        app.refresh();
        app.selected = Some(0);
        for key in ['p', 'n', 'n'] {
            app.handle_key(KeyEvent::new(KeyCode::Char(key), KeyModifiers::NONE));
        }
        assert!(
            matches!(&app.queue_browse, super::QueueBrowse::Oversized { index: 2, message_id, stale: false, .. } if message_id == "item-2")
        );
        app.handle_key(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE));
        assert!(
            matches!(&app.queue_browse, super::QueueBrowse::Viewing { index: 3, item, .. } if item.id == "item-3")
        );
        app.handle_key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE));
        for key in ['t', 'n', 'n'] {
            app.handle_key(KeyEvent::new(KeyCode::Char(key), KeyModifiers::NONE));
        }
        assert!(
            matches!(&app.dialog, super::DialogState::SelectPagedMove { candidate_id, index: 2, .. } if candidate_id == "item-2")
        );
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(
            matches!(&app.dialog, super::DialogState::ConfirmQueueMove { targets, destination: 0, .. } if targets == &["item-2"])
        );
        app.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));
        items.swap(0, 1);
        assert_eq!(registry.get("session-1").unwrap().queued_messages, items);
        app.handle_key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Char('t'), KeyModifiers::NONE));
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64;
        let concurrent = message_with_id("concurrent");
        registry
            .enqueue("session-1", concurrent.clone(), now)
            .unwrap();
        app.handle_key(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE));
        assert!(matches!(app.dialog, super::DialogState::None));
        assert!(matches!(
            app.queue_browse,
            super::QueueBrowse::Viewing { stale: true, .. }
        ));
        items.push(concurrent);
        assert_eq!(registry.get("session-1").unwrap().queued_messages, items);
        app.handle_key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE));
        for key in ['t', 'n'] {
            app.handle_key(KeyEvent::new(KeyCode::Char(key), KeyModifiers::NONE));
        }
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        let later = message_with_id("concurrent-2");
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64;
        registry.enqueue("session-1", later.clone(), now).unwrap();
        app.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));
        assert!(matches!(
            app.queue_browse,
            super::QueueBrowse::Viewing { stale: true, .. }
        ));
        items.push(later);
        assert_eq!(registry.get("session-1").unwrap().queued_messages, items);
        for key in ['r', 'n', 'n'] {
            app.handle_key(KeyEvent::new(KeyCode::Char(key), KeyModifiers::NONE));
        }
        assert!(matches!(
            &app.queue_browse,
            super::QueueBrowse::Oversized {
                index: 2,
                stale: false,
                ..
            }
        ));
        let last = message_with_id("concurrent-3");
        registry.enqueue("session-1", last.clone(), now).unwrap();
        app.handle_key(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE));
        assert!(matches!(
            &app.queue_browse,
            super::QueueBrowse::Oversized {
                index: 2,
                stale: true,
                ..
            }
        ));
        app.handle_key(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE));
        assert!(matches!(
            &app.queue_browse,
            super::QueueBrowse::Oversized {
                index: 2,
                stale: true,
                ..
            }
        ));
        items.push(last);
        assert_eq!(registry.get("session-1").unwrap().queued_messages, items);
        for key in ['r', 'n', 'n', 'o', 'y'] {
            app.handle_key(KeyEvent::new(KeyCode::Char(key), KeyModifiers::NONE));
        }
        let oversized = items.remove(2);
        items.push(oversized);
        assert_eq!(registry.get("session-1").unwrap().queued_messages, items);
        assert!(matches!(
            app.queue_browse,
            super::QueueBrowse::Oversized { stale: true, .. }
        ));
        app.handle_key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE));
        for _ in 1..items.len() {
            app.handle_key(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE));
        }
        assert!(
            matches!(&app.queue_browse, super::QueueBrowse::Oversized { message_id, stale: false, .. } if message_id == "item-2")
        );
        app.handle_key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE));
        assert!(
            matches!(&app.dialog, super::DialogState::ConfirmQueueRemoval { message_id, .. } if message_id == "item-2")
        );
        app.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));
        items.pop();
        assert_eq!(registry.get("session-1").unwrap().queued_messages, items);
        assert!(matches!(
            app.queue_browse,
            super::QueueBrowse::Oversized { stale: true, .. }
        ));
        shutdown.store(true, Ordering::Release);
        worker.join().unwrap();
    }

    #[test]
    fn paged_navigation_skips_content_rejected_item_without_exposing_it() {
        let directory = PrivateDir::new();
        let database = directory.0.join("sessions.sqlite3");
        let mut registry = SessionRegistry::open(&database).unwrap();
        registry.create("session-1", 10).unwrap();
        registry
            .enqueue("session-1", message_with_id("blocked"), 11)
            .unwrap();
        let next = message_with_id("next");
        registry.enqueue("session-1", next.clone(), 12).unwrap();
        let status = std::process::Command::new("python3").arg("-c").arg("import sqlite3,sys\nc=sqlite3.connect(sys.argv[1])\nt='-----BEGIN '+'PRIVATE KEY-----'\nc.execute(\"UPDATE session_events SET payload_json=json_set(payload_json, '$.message.text', ?) WHERE session_id='session-1' AND event_type='message_queued' AND json_extract(payload_json, '$.message.id')='blocked'\", (t,))\nc.execute(\"UPDATE session_snapshots SET state_json=json_set(state_json, '$.queued_messages[0].text', ?) WHERE session_id='session-1'\", (t,))\nc.commit()").arg(&database).status().unwrap();
        assert!(status.success());
        let socket = directory.0.join("daemon.sock");
        let mut runtime = DaemonRuntime::open(&database, 20).unwrap();
        let server = IpcServer::bind(&socket).unwrap();
        let shutdown = Arc::new(AtomicBool::new(false));
        let signal = Arc::clone(&shutdown);
        let worker = thread::spawn(move || server.serve_until(&mut runtime, &signal).unwrap());
        let mut app = App::new(&socket);
        app.refresh();
        app.selected = Some(0);
        app.handle_key(KeyEvent::new(KeyCode::Char('p'), KeyModifiers::NONE));
        assert!(
            matches!(&app.queue_browse, super::QueueBrowse::Oversized { index: 0, message_id, stale: false, .. } if message_id == "blocked")
        );
        let mut terminal = Terminal::new(TestBackend::new(100, 24)).unwrap();
        terminal.draw(|frame| super::draw(frame, &app)).unwrap();
        let screen = format!("{:?}", terminal.backend().buffer());
        assert!(!screen.contains("PRIVATE KEY"));
        app.handle_key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE));
        assert!(
            matches!(&app.dialog, super::DialogState::ConfirmQueueRemoval { message_id, .. } if message_id == "blocked")
        );
        app.handle_key(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE));
        assert_eq!(registry.get("session-1").unwrap().event_sequence, 3);
        app.handle_key(KeyEvent::new(KeyCode::Char('o'), KeyModifiers::NONE));
        assert!(
            matches!(&app.dialog, super::DialogState::ConfirmQueueMove { message_id, .. } if message_id == "blocked")
        );
        app.handle_key(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE));
        assert_eq!(registry.get("session-1").unwrap().event_sequence, 3);
        app.handle_key(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE));
        assert!(
            matches!(&app.queue_browse, super::QueueBrowse::Viewing { index: 1, item, .. } if item == &next)
        );
        registry
            .enqueue("session-1", message_with_id("concurrent"), 13)
            .unwrap();
        app.handle_key(KeyEvent::new(KeyCode::Char('p'), KeyModifiers::NONE));
        assert!(
            matches!(&app.queue_browse, super::QueueBrowse::Viewing { index: 1, item, stale: true, .. } if item == &next)
        );
        let after = registry.get("session-1").unwrap();
        assert_eq!(after.event_sequence, 4);
        assert_eq!(after.queued_messages.len(), 3);
        assert_eq!(after.queued_messages[0].text.len(), 27);
        app.handle_key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Char('o'), KeyModifiers::NONE));
        registry
            .enqueue("session-1", message_with_id("later"), 14)
            .unwrap();
        app.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));
        assert!(matches!(
            &app.queue_browse,
            super::QueueBrowse::Oversized { stale: true, .. }
        ));
        assert_eq!(
            registry.get("session-1").unwrap().queued_messages[0].id,
            "blocked"
        );
        app.handle_key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Char('o'), KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));
        assert!(matches!(
            &app.queue_browse,
            super::QueueBrowse::Oversized { stale: true, .. }
        ));
        let moved = registry.get("session-1").unwrap();
        assert_eq!(moved.queued_messages.last().unwrap().id, "blocked");
        assert_eq!(moved.queued_messages.last().unwrap().text.len(), 27);
        for key in ['r', 'n', 'n', 'n', 't', 'p', 'p'] {
            app.handle_key(KeyEvent::new(KeyCode::Char(key), KeyModifiers::NONE));
        }
        assert!(
            matches!(&app.dialog, super::DialogState::SelectPagedMove { message_id, candidate_id, .. } if message_id == "blocked" && candidate_id == "concurrent")
        );
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));
        let reordered = registry.get("session-1").unwrap();
        assert_eq!(
            reordered
                .queued_messages
                .iter()
                .map(|item| item.id.as_str())
                .collect::<Vec<_>>(),
            vec!["next", "blocked", "concurrent", "later"]
        );
        assert_eq!(reordered.queued_messages[1].text.len(), 27);
        for key in ['r', 'n', 't', 'n'] {
            app.handle_key(KeyEvent::new(KeyCode::Char(key), KeyModifiers::NONE));
        }
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64;
        registry
            .enqueue("session-1", message_with_id("final"), now)
            .unwrap();
        app.handle_key(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE));
        assert!(matches!(
            &app.queue_browse,
            super::QueueBrowse::Oversized {
                index: 1,
                stale: true,
                ..
            }
        ));
        assert!(matches!(app.dialog, super::DialogState::None));
        assert_eq!(
            registry.get("session-1").unwrap().queued_messages[1].id,
            "blocked"
        );
        for key in ['r', 'n', 'd'] {
            app.handle_key(KeyEvent::new(KeyCode::Char(key), KeyModifiers::NONE));
        }
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64;
        registry
            .enqueue("session-1", message_with_id("concurrent-removal"), now)
            .unwrap();
        app.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));
        assert!(matches!(
            &app.queue_browse,
            super::QueueBrowse::Oversized { stale: true, .. }
        ));
        assert_eq!(
            registry.get("session-1").unwrap().queued_messages[1].id,
            "blocked"
        );
        for key in ['r', 'n', 'd', 'y'] {
            app.handle_key(KeyEvent::new(KeyCode::Char(key), KeyModifiers::NONE));
        }
        assert!(matches!(
            &app.queue_browse,
            super::QueueBrowse::Oversized { stale: true, .. }
        ));
        let after_removal = registry.get("session-1").unwrap();
        assert_eq!(
            after_removal
                .queued_messages
                .iter()
                .map(|item| item.id.as_str())
                .collect::<Vec<_>>(),
            vec!["next", "concurrent", "later", "final", "concurrent-removal"]
        );
        shutdown.store(true, Ordering::Release);
        worker.join().unwrap();
    }

    #[test]
    fn paged_destination_rejects_incompatible_or_lost_identity_responses() {
        use carapana_protocol::{DaemonRequest, DaemonResponse, Envelope, QueueItemIdentityResult};
        use std::io::{Read, Write};
        use std::os::unix::net::UnixListener;

        for case in 0..6 {
            let directory = PrivateDir::new();
            let socket = directory.0.join("daemon.sock");
            let listener = UnixListener::bind(&socket).unwrap();
            let worker = thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                let mut header = [0; 4];
                stream.read_exact(&mut header).unwrap();
                let mut data = vec![0; u32::from_be_bytes(header) as usize];
                stream.read_exact(&mut data).unwrap();
                let request: Envelope<DaemonRequest> = serde_json::from_slice(&data).unwrap();
                assert!(matches!(
                    request.payload,
                    DaemonRequest::QueueItemIdentity {
                        index: 1,
                        expected_sequence: 10,
                        ..
                    }
                ));
                if case == 5 {
                    return;
                }
                let payload = match case {
                    0 => DaemonResponse::QueueItemIdentity {
                        result: QueueItemIdentityResult::Found {
                            event_sequence: 11,
                            index: 1,
                            message_id: "target".into(),
                            has_more: false,
                        },
                    },
                    1 => DaemonResponse::QueueItemIdentity {
                        result: QueueItemIdentityResult::Found {
                            event_sequence: 10,
                            index: 2,
                            message_id: "target".into(),
                            has_more: false,
                        },
                    },
                    2 => DaemonResponse::QueueItemIdentity {
                        result: QueueItemIdentityResult::Found {
                            event_sequence: 10,
                            index: 1,
                            message_id: " ".into(),
                            has_more: false,
                        },
                    },
                    3 => DaemonResponse::QueueItemIdentity {
                        result: QueueItemIdentityResult::IdentityTooLarge,
                    },
                    _ => DaemonResponse::QueueItemIdentity {
                        result: QueueItemIdentityResult::Conflict,
                    },
                };
                let encoded = serde_json::to_vec(&Envelope::new(payload)).unwrap();
                stream
                    .write_all(&(encoded.len() as u32).to_be_bytes())
                    .unwrap();
                stream.write_all(&encoded).unwrap();
            });
            let original = message_with_id("source");
            let mut app = App::new(&socket);
            app.queue_browse = super::QueueBrowse::Viewing {
                session_id: "session-1".into(),
                index: 0,
                sequence: 10,
                item: original.clone(),
                has_more: true,
                stale: false,
            };
            app.dialog = super::DialogState::SelectPagedMove {
                session_id: "session-1".into(),
                expected_sequence: 10,
                message_id: original.id.clone(),
                candidate_id: original.id.clone(),
                index: 0,
                has_more: true,
            };
            app.handle_key(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE));
            worker.join().unwrap();
            assert!(matches!(app.dialog, super::DialogState::None));
            assert!(
                matches!(&app.queue_browse, super::QueueBrowse::Viewing { item, stale: true, sequence: 10, .. } if item == &original)
            );
            assert!(app.error.as_deref().unwrap().contains("restart"));
            app.handle_key(KeyEvent::new(KeyCode::Char('t'), KeyModifiers::NONE));
            assert!(matches!(app.dialog, super::DialogState::None));
        }
    }

    fn read_raw_frame(stream: &mut std::os::unix::net::UnixStream) -> Vec<u8> {
        use std::io::Read;
        let mut header = [0; 4];
        stream.read_exact(&mut header).unwrap();
        let mut body = vec![0; u32::from_be_bytes(header) as usize];
        stream.read_exact(&mut body).unwrap();
        body
    }

    fn write_raw_frame(stream: &mut std::os::unix::net::UnixStream, body: &[u8]) {
        use std::io::Write;
        stream
            .write_all(&(body.len() as u32).to_be_bytes())
            .unwrap();
        stream.write_all(body).unwrap();
    }

    fn assert_operator_step(body: &[u8]) {
        let step: carapana_protocol::Envelope<carapana_protocol::DaemonRequest> =
            serde_json::from_slice(body).unwrap();
        assert!(matches!(
            step.payload,
            carapana_protocol::DaemonRequest::RecordOperatorStep { .. }
        ));
    }

    /// Fake daemon side of the step that must precede every mutation on a connection.
    fn answer_operator_step(stream: &mut std::os::unix::net::UnixStream) {
        assert_operator_step(&read_raw_frame(stream));
        let recorded = carapana_protocol::Envelope::new(
            carapana_protocol::DaemonResponse::OperatorStepRecorded,
        );
        write_raw_frame(stream, &serde_json::to_vec(&recorded).unwrap());
    }

    /// Pass the step through to a real daemon and require it to be recorded there.
    fn forward_operator_step(
        client: &mut std::os::unix::net::UnixStream,
        upstream: &mut std::os::unix::net::UnixStream,
    ) {
        let step = read_raw_frame(client);
        assert_operator_step(&step);
        write_raw_frame(upstream, &step);
        let response = read_raw_frame(upstream);
        let recorded: carapana_protocol::Envelope<carapana_protocol::DaemonResponse> =
            serde_json::from_slice(&response).unwrap();
        assert!(matches!(
            recorded.payload,
            carapana_protocol::DaemonResponse::OperatorStepRecorded
        ));
        write_raw_frame(client, &response);
    }

    #[test]
    fn paged_move_lost_response_preserves_inspection_and_blocks_retry() {
        use std::io::Read;
        use std::os::unix::net::UnixListener;
        let directory = PrivateDir::new();
        let socket = directory.0.join("daemon.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let worker = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            answer_operator_step(&mut stream);
            let mut header = [0; 4];
            stream.read_exact(&mut header).unwrap();
            let mut data = vec![0; u32::from_be_bytes(header) as usize];
            stream.read_exact(&mut data).unwrap();
            let request: carapana_protocol::Envelope<carapana_protocol::DaemonRequest> =
                serde_json::from_slice(&data).unwrap();
            assert!(
                matches!(request.payload, carapana_protocol::DaemonRequest::MoveQueuedMessage { ref message_id, before_message_id: Some(ref target), expected_sequence: 10, .. } if message_id == "source" && target == "target")
            );
        });
        let original = message_with_id("source");
        let mut app = App::new(&socket);
        app.queue_browse = super::QueueBrowse::Viewing {
            session_id: "session-1".into(),
            index: 0,
            sequence: 10,
            item: original.clone(),
            has_more: true,
            stale: false,
        };
        app.dialog = super::DialogState::ConfirmQueueMove {
            session_id: "session-1".into(),
            expected_sequence: 10,
            message_id: "source".into(),
            targets: vec!["target".into()],
            destination: 0,
        };
        app.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));
        worker.join().unwrap();
        assert!(
            matches!(&app.queue_browse, super::QueueBrowse::Viewing { item, stale: true, .. } if item == &original)
        );
        assert_eq!(app.queue_refresh_floor.get("session-1"), Some(&10));
        assert!(app.queue_mutation_requires_refresh);
        assert!(app.error.as_deref().unwrap().contains("uncertain"));
        app.handle_key(KeyEvent::new(KeyCode::Char('t'), KeyModifiers::NONE));
        assert!(matches!(app.dialog, super::DialogState::None));
    }

    #[test]
    fn paged_move_reconciles_after_committed_response_is_lost() {
        use std::io::Read;
        use std::os::unix::net::UnixListener;

        let directory = PrivateDir::new();
        let database = directory.0.join("sessions.sqlite3");
        let mut registry = SessionRegistry::open(&database).unwrap();
        registry.create("session-1", 10).unwrap();
        let source = message_with_id("source");
        let target = message_with_id("target");
        registry.enqueue("session-1", source.clone(), 11).unwrap();
        let initial = registry.enqueue("session-1", target.clone(), 12).unwrap();
        let daemon_socket = directory.0.join("daemon.sock");
        let mut runtime = DaemonRuntime::open(&database, 20).unwrap();
        let server = IpcServer::bind(&daemon_socket).unwrap();
        let shutdown = Arc::new(AtomicBool::new(false));
        let signal = Arc::clone(&shutdown);
        let daemon = thread::spawn(move || server.serve_until(&mut runtime, &signal).unwrap());

        let proxy_socket = directory.0.join("proxy.sock");
        let listener = UnixListener::bind(&proxy_socket).unwrap();
        let upstream = daemon_socket.clone();
        let proxy = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            answer_operator_step(&mut stream);
            let mut header = [0; 4];
            stream.read_exact(&mut header).unwrap();
            let mut data = vec![0; u32::from_be_bytes(header) as usize];
            stream.read_exact(&mut data).unwrap();
            let request: carapana_protocol::Envelope<carapana_protocol::DaemonRequest> =
                serde_json::from_slice(&data).unwrap();
            assert!(
                matches!(&request.payload, carapana_protocol::DaemonRequest::MoveQueuedMessage { message_id, before_message_id: None, .. } if message_id == "source")
            );
            let response = carapana_daemon::ipc_request(&upstream, request).unwrap();
            assert!(matches!(
                response.payload,
                carapana_protocol::DaemonResponse::QueueMove {
                    result: carapana_protocol::QueueMoveResult::Moved { .. }
                }
            ));
            // Drop the committed response instead of forwarding it to the TUI.
        });

        let mut app = App::new(&proxy_socket);
        app.queue_browse = super::QueueBrowse::Viewing {
            session_id: "session-1".into(),
            index: 0,
            sequence: initial.event_sequence,
            item: source.clone(),
            has_more: true,
            stale: false,
        };
        app.dialog = super::DialogState::ConfirmQueueMove {
            session_id: "session-1".into(),
            expected_sequence: initial.event_sequence,
            message_id: "source".into(),
            targets: vec![],
            destination: 0,
        };
        app.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));
        proxy.join().unwrap();
        let committed = registry.get("session-1").unwrap();
        assert_eq!(committed.event_sequence, initial.event_sequence + 1);
        assert_eq!(
            committed.queued_messages,
            vec![target.clone(), source.clone()]
        );
        assert!(
            matches!(&app.queue_browse, super::QueueBrowse::Viewing { item, stale: true, .. } if item == &source)
        );
        assert!(app.queue_mutation_requires_refresh);
        assert!(app.error.as_deref().unwrap().contains("uncertain"));
        app.handle_key(KeyEvent::new(KeyCode::Char('o'), KeyModifiers::NONE));
        assert!(matches!(app.dialog, super::DialogState::None));

        app.socket_path = daemon_socket;
        app.handle_key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE));
        assert!(
            matches!(&app.queue_browse, super::QueueBrowse::Viewing { item, sequence, stale: false, .. } if item == &target && *sequence == committed.event_sequence)
        );
        assert!(!app.queue_mutation_requires_refresh);
        let reconciled = registry.get("session-1").unwrap();
        assert_eq!(reconciled.event_sequence, committed.event_sequence);
        assert_eq!(reconciled.queued_messages, committed.queued_messages);
        shutdown.store(true, Ordering::Release);
        daemon.join().unwrap();
    }

    #[test]
    fn paged_removal_reconciles_empty_queue_after_committed_response_is_lost() {
        use std::io::Read;
        use std::os::unix::net::UnixListener;

        let directory = PrivateDir::new();
        let database = directory.0.join("sessions.sqlite3");
        let mut registry = SessionRegistry::open(&database).unwrap();
        registry.create("session-1", 10).unwrap();
        let original = message_with_id("source");
        let initial = registry.enqueue("session-1", original.clone(), 11).unwrap();
        let daemon_socket = directory.0.join("daemon.sock");
        let mut runtime = DaemonRuntime::open(&database, 20).unwrap();
        let server = IpcServer::bind(&daemon_socket).unwrap();
        let shutdown = Arc::new(AtomicBool::new(false));
        let signal = Arc::clone(&shutdown);
        let daemon = thread::spawn(move || server.serve_until(&mut runtime, &signal).unwrap());
        let proxy_socket = directory.0.join("proxy.sock");
        let listener = UnixListener::bind(&proxy_socket).unwrap();
        let upstream = daemon_socket.clone();
        let proxy = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            answer_operator_step(&mut stream);
            let mut header = [0; 4];
            stream.read_exact(&mut header).unwrap();
            let mut data = vec![0; u32::from_be_bytes(header) as usize];
            stream.read_exact(&mut data).unwrap();
            let request: carapana_protocol::Envelope<carapana_protocol::DaemonRequest> =
                serde_json::from_slice(&data).unwrap();
            assert!(
                matches!(&request.payload, carapana_protocol::DaemonRequest::RemoveQueuedMessage { message_id, .. } if message_id == "source")
            );
            let response = carapana_daemon::ipc_request(&upstream, request).unwrap();
            assert!(matches!(
                response.payload,
                carapana_protocol::DaemonResponse::QueueRemoval {
                    result: carapana_protocol::QueueRemovalResult::Removed { .. }
                }
            ));
        });
        let mut app = App::new(&proxy_socket);
        app.queue_browse = super::QueueBrowse::Viewing {
            session_id: "session-1".into(),
            index: 0,
            sequence: initial.event_sequence,
            item: original.clone(),
            has_more: false,
            stale: false,
        };
        app.dialog = super::DialogState::ConfirmQueueRemoval {
            session_id: "session-1".into(),
            message_id: original.id.clone(),
            expected_sequence: initial.event_sequence,
            id_page: 0,
            id_scroll: 0,
        };
        app.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));
        proxy.join().unwrap();
        let committed = registry.get("session-1").unwrap();
        assert_eq!(committed.event_sequence, initial.event_sequence + 1);
        assert!(committed.queued_messages.is_empty());
        assert!(
            matches!(&app.queue_browse, super::QueueBrowse::Viewing { item, stale: true, .. } if item == &original)
        );
        assert!(app.queue_mutation_requires_refresh);
        assert!(app.error.as_deref().unwrap().contains("uncertain"));
        app.handle_key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE));
        assert!(matches!(app.dialog, super::DialogState::None));
        app.socket_path = daemon_socket;
        app.handle_key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE));
        assert!(
            matches!(&app.queue_browse, super::QueueBrowse::Empty { sequence, .. } if *sequence == committed.event_sequence)
        );
        assert!(!app.queue_mutation_requires_refresh);
        let inspected = registry.get("session-1").unwrap();
        assert_eq!(inspected.event_sequence, committed.event_sequence);
        assert!(inspected.queued_messages.is_empty());
        shutdown.store(true, Ordering::Release);
        daemon.join().unwrap();
    }

    #[test]
    fn metadata_removal_reconciles_after_committed_response_is_lost() {
        use std::io::Read;
        use std::os::unix::net::UnixListener;

        let directory = PrivateDir::new();
        let database = directory.0.join("sessions.sqlite3");
        let mut registry = SessionRegistry::open(&database).unwrap();
        registry.create("session-1", 10).unwrap();
        let initial = registry
            .enqueue("session-1", message_with_id("source"), 11)
            .unwrap();
        let status = std::process::Command::new("python3")
            .arg("-c")
            .arg("import sqlite3,sys\nc=sqlite3.connect(sys.argv[1])\nt='z'*(1024*1024+1)\nc.execute(\"UPDATE session_events SET payload_json=json_set(payload_json, '$.message.text', ?) WHERE session_id='session-1' AND event_type='message_queued'\", (t,))\nc.execute(\"UPDATE session_snapshots SET state_json=json_set(state_json, '$.queued_messages[0].text', ?) WHERE session_id='session-1'\", (t,))\nc.commit()")
            .arg(&database)
            .status()
            .unwrap();
        assert!(status.success());
        let daemon_socket = directory.0.join("daemon.sock");
        let mut runtime = DaemonRuntime::open(&database, 20).unwrap();
        let server = IpcServer::bind(&daemon_socket).unwrap();
        let shutdown = Arc::new(AtomicBool::new(false));
        let signal = Arc::clone(&shutdown);
        let daemon = thread::spawn(move || server.serve_until(&mut runtime, &signal).unwrap());
        let mut app = App::new(&daemon_socket);
        app.refresh();
        app.selected = Some(0);
        app.handle_key(KeyEvent::new(KeyCode::Char('p'), KeyModifiers::NONE));
        assert!(
            matches!(&app.queue_browse, super::QueueBrowse::Oversized { message_id, stale: false, .. } if message_id == "source")
        );
        app.handle_key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE));
        assert!(
            matches!(&app.dialog, super::DialogState::ConfirmQueueRemoval { message_id, .. } if message_id == "source")
        );

        let proxy_socket = directory.0.join("proxy.sock");
        let listener = UnixListener::bind(&proxy_socket).unwrap();
        let upstream = daemon_socket.clone();
        let proxy = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            answer_operator_step(&mut stream);
            let mut header = [0; 4];
            stream.read_exact(&mut header).unwrap();
            let mut data = vec![0; u32::from_be_bytes(header) as usize];
            stream.read_exact(&mut data).unwrap();
            let request: carapana_protocol::Envelope<carapana_protocol::DaemonRequest> =
                serde_json::from_slice(&data).unwrap();
            assert!(
                matches!(&request.payload, carapana_protocol::DaemonRequest::RemoveQueuedMessage { message_id, .. } if message_id == "source")
            );
            let response = carapana_daemon::ipc_request(&upstream, request).unwrap();
            assert!(matches!(
                response.payload,
                carapana_protocol::DaemonResponse::QueueRemoval {
                    result: carapana_protocol::QueueRemovalResult::Removed { .. }
                }
            ));
            drop(stream);
            listener
        });
        app.socket_path = proxy_socket;
        app.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));
        let listener = proxy.join().unwrap();
        let committed = registry.get("session-1").unwrap();
        assert_eq!(committed.event_sequence, initial.event_sequence + 1);
        assert!(committed.queued_messages.is_empty());
        assert!(
            matches!(&app.queue_browse, super::QueueBrowse::Oversized { message_id, stale: true, .. } if message_id == "source")
        );
        assert!(app.queue_mutation_requires_refresh);
        assert!(app.error.as_deref().unwrap().contains("uncertain"));
        app.handle_key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE));
        assert!(matches!(app.dialog, super::DialogState::None));
        listener.set_nonblocking(true).unwrap();
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
        app.socket_path = daemon_socket;
        app.handle_key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE));
        assert!(
            matches!(&app.queue_browse, super::QueueBrowse::Empty { sequence, .. } if *sequence == committed.event_sequence)
        );
        assert!(!app.queue_mutation_requires_refresh);
        let after = registry.get("session-1").unwrap();
        assert_eq!(after.event_sequence, committed.event_sequence);
        assert!(after.queued_messages.is_empty());
        shutdown.store(true, Ordering::Release);
        daemon.join().unwrap();
    }

    #[test]
    fn paged_reconciliation_is_isolated_between_sessions() {
        let directory = PrivateDir::new();
        let database = directory.0.join("sessions.sqlite3");
        let mut registry = SessionRegistry::open(&database).unwrap();
        registry.create("session-a", 10).unwrap();
        registry.create("session-b", 10).unwrap();
        registry.create("session-empty", 10).unwrap();
        registry
            .enqueue("session-a", message_with_id("a"), 11)
            .unwrap();
        registry
            .enqueue("session-b", message_with_id("b"), 11)
            .unwrap();
        let socket = directory.0.join("daemon.sock");
        let mut runtime = DaemonRuntime::open(&database, 20).unwrap();
        let server = IpcServer::bind(&socket).unwrap();
        let shutdown = Arc::new(AtomicBool::new(false));
        let signal = Arc::clone(&shutdown);
        let daemon = thread::spawn(move || server.serve_until(&mut runtime, &signal).unwrap());
        let mut app = App::new(&socket);
        app.queue_mutation_requires_refresh = true;
        app.queue_refresh_floor.insert("session-a".into(), 100);
        app.browse_queue_item("session-b".into(), 0, None);
        assert!(
            matches!(&app.queue_browse, super::QueueBrowse::Viewing { session_id, stale: false, .. } if session_id == "session-b")
        );
        assert!(!app.queue_mutation_requires_refresh);
        assert_eq!(app.queue_refresh_floor.get("session-a"), Some(&100));
        app.handle_key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE));
        assert!(
            matches!(&app.dialog, super::DialogState::ConfirmQueueRemoval { session_id, .. } if session_id == "session-b")
        );
        app.handle_key(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE));
        app.queue_mutation_requires_refresh = true;
        app.browse_queue_item("session-empty".into(), 0, None);
        assert!(
            matches!(&app.queue_browse, super::QueueBrowse::Empty { session_id, .. } if session_id == "session-empty")
        );
        assert!(!app.queue_mutation_requires_refresh);
        assert_eq!(app.queue_refresh_floor.get("session-a"), Some(&100));
        app.browse_queue_item("session-a".into(), 0, None);
        assert_eq!(app.queue_refresh_floor.get("session-a"), Some(&100));
        assert!(app.error.as_deref().unwrap().contains("older"));
        assert!(
            matches!(&app.queue_browse, super::QueueBrowse::Empty { session_id, .. } if session_id == "session-empty")
        );
        shutdown.store(true, Ordering::Release);
        daemon.join().unwrap();
    }

    #[test]
    fn timeline_from_session_list_paginates_without_attachment_or_content() {
        let directory = PrivateDir::new();
        let database = directory.0.join("sessions.sqlite3");
        let mut registry = SessionRegistry::open(&database).unwrap();
        registry.create("session-1", 10).unwrap();
        for index in 0..20 {
            let mut item = message_with_id(format!("private-{index}"));
            item.text = "x".repeat(8192);
            registry.enqueue("session-1", item, 11).unwrap();
        }
        let socket = directory.0.join("daemon.sock");
        let mut runtime = DaemonRuntime::open(&database, 20).unwrap();
        let server = IpcServer::bind(&socket).unwrap();
        let shutdown = Arc::new(AtomicBool::new(false));
        let signal = Arc::clone(&shutdown);
        let worker = thread::spawn(move || server.serve_until(&mut runtime, &signal).unwrap());
        let mut app = App::new(&socket);
        app.refresh();
        app.selected = Some(0);
        app.handle_key(KeyEvent::new(KeyCode::Char('e'), KeyModifiers::NONE));
        assert!(
            matches!(&app.queue_browse, super::QueueBrowse::Timeline { batch, .. } if batch.events.len() == 16 && batch.next_sequence == 16 && batch.has_more)
        );
        let mut terminal = Terminal::new(TestBackend::new(100, 24)).unwrap();
        terminal.draw(|frame| super::draw(frame, &app)).unwrap();
        let screen = format!("{:?}", terminal.backend().buffer());
        assert!(!screen.contains("private-"));
        assert!(!screen.contains(&"x".repeat(100)));
        app.handle_key(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE));
        terminal.draw(|frame| super::draw(frame, &app)).unwrap();
        let filtered = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<Vec<_>>()
            .join("");
        assert!(filtered.contains("Filter: created"));
        assert!(!filtered.contains("message_queued"));
        app.handle_key(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE));
        assert!(
            matches!(&app.queue_browse, super::QueueBrowse::Timeline { filter_index: 1, batch, .. } if batch.next_sequence == 21 && !batch.has_more)
        );
        terminal.draw(|frame| super::draw(frame, &app)).unwrap();
        let empty = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<Vec<_>>()
            .join("");
        assert!(empty.contains("No matching events on this page."));
        app.handle_key(KeyEvent::new(KeyCode::Char('p'), KeyModifiers::NONE));
        assert!(
            matches!(&app.queue_browse, super::QueueBrowse::Timeline { filter_index: 1, batch, .. } if batch.next_sequence == 16 && batch.has_more)
        );
        app.handle_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE));
        assert!(matches!(
            &app.queue_browse,
            super::QueueBrowse::Timeline {
                filter_index: 0,
                ..
            }
        ));
        app.handle_key(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE));
        assert!(
            matches!(&app.queue_browse, super::QueueBrowse::Timeline { batch, .. } if batch.events.len() == 5 && batch.next_sequence == 21 && !batch.has_more)
        );
        app.handle_key(KeyEvent::new(KeyCode::Char('p'), KeyModifiers::NONE));
        assert!(
            matches!(&app.queue_browse, super::QueueBrowse::Timeline { after: 0, batch, .. } if batch.next_sequence == 16 && batch.has_more)
        );
        app.handle_key(KeyEvent::new(KeyCode::Char('p'), KeyModifiers::NONE));
        assert!(
            matches!(&app.queue_browse, super::QueueBrowse::Timeline { after: 0, batch, .. } if batch.next_sequence == 16)
        );
        app.handle_key(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE));
        assert!(
            matches!(&app.queue_browse, super::QueueBrowse::Timeline { after: 0, previous_cursors, .. } if previous_cursors.is_empty())
        );
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(matches!(app.queue_browse, super::QueueBrowse::Closed));
        assert!(app.detail.is_none());
        shutdown.store(true, Ordering::Release);
        worker.join().unwrap();
    }

    #[test]
    fn timeline_scrolling_past_end_keeps_last_line_visible() {
        let directory = PrivateDir::new();
        let mut app = App::new(&directory.0.join("unused.sock"));
        let events = (1..=16)
            .map(|sequence| carapana_protocol::QueueTimelineEntry {
                sequence,
                occurred_at_ms: 10,
                event_type: "message_queued".into(),
            })
            .collect();
        app.queue_browse = super::QueueBrowse::Timeline {
            session_id: "session-1".into(),
            after: 0,
            previous_cursors: Vec::new(),
            filter_index: 0,
            max_scroll: std::cell::Cell::new(0),
            batch: carapana_protocol::QueueTimelineBatch {
                events,
                next_sequence: 16,
                has_more: true,
            },
        };
        let mut terminal = Terminal::new(TestBackend::new(100, 12)).unwrap();
        terminal.draw(|frame| super::draw(frame, &app)).unwrap();
        for _ in 0..100 {
            app.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
            terminal.draw(|frame| super::draw(frame, &app)).unwrap();
        }
        let rendered = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<Vec<_>>()
            .join("");
        assert!(rendered.contains("Next sequence: 16"));
        app.handle_key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
        terminal.draw(|frame| super::draw(frame, &app)).unwrap();
        let after_up = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<Vec<_>>()
            .join("");
        assert_ne!(
            rendered, after_up,
            "one Up must immediately change the visible page"
        );
        for _ in 0..100 {
            app.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
            terminal.draw(|frame| super::draw(frame, &app)).unwrap();
        }
        let mut resized = Terminal::new(TestBackend::new(100, 18)).unwrap();
        resized.draw(|frame| super::draw(frame, &app)).unwrap();
        let max_after_resize = match &app.queue_browse {
            super::QueueBrowse::Timeline { max_scroll, .. } => max_scroll.get(),
            _ => panic!("expected timeline"),
        };
        assert!(max_after_resize > 0);
        app.handle_key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
        assert_eq!(app.detail_scroll, max_after_resize - 1);
    }

    #[test]
    fn paged_edit_retains_draft_after_committed_response_is_lost() {
        use std::io::Read;
        use std::os::unix::net::UnixListener;

        let directory = PrivateDir::new();
        let database = directory.0.join("sessions.sqlite3");
        let mut registry = SessionRegistry::open(&database).unwrap();
        registry.create("session-1", 10).unwrap();
        let original = message_with_id("source");
        let initial = registry.enqueue("session-1", original.clone(), 11).unwrap();
        let daemon_socket = directory.0.join("daemon.sock");
        let mut runtime = DaemonRuntime::open(&database, 20).unwrap();
        let server = IpcServer::bind(&daemon_socket).unwrap();
        let shutdown = Arc::new(AtomicBool::new(false));
        let signal = Arc::clone(&shutdown);
        let daemon = thread::spawn(move || server.serve_until(&mut runtime, &signal).unwrap());
        let proxy_socket = directory.0.join("proxy.sock");
        let listener = UnixListener::bind(&proxy_socket).unwrap();
        let upstream = daemon_socket.clone();
        let proxy = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            answer_operator_step(&mut stream);
            let mut header = [0; 4];
            stream.read_exact(&mut header).unwrap();
            let mut data = vec![0; u32::from_be_bytes(header) as usize];
            stream.read_exact(&mut data).unwrap();
            let request: carapana_protocol::Envelope<carapana_protocol::DaemonRequest> =
                serde_json::from_slice(&data).unwrap();
            assert!(
                matches!(&request.payload, carapana_protocol::DaemonRequest::EditQueuedMessage { message_id, text, .. } if message_id == "source" && text == "saved draft")
            );
            let response = carapana_daemon::ipc_request(&upstream, request).unwrap();
            assert!(matches!(
                response.payload,
                carapana_protocol::DaemonResponse::QueueEdit {
                    result: carapana_protocol::QueueEditResult::Edited { .. }
                }
            ));
        });
        let mut app = App::new(&proxy_socket);
        app.queue_browse = super::QueueBrowse::Viewing {
            session_id: "session-1".into(),
            index: 0,
            sequence: initial.event_sequence,
            item: original.clone(),
            has_more: false,
            stale: false,
        };
        app.dialog = super::DialogState::QueueEdit {
            draft: super::QueueEditDraft {
                session_id: "session-1".into(),
                message_id: original.id.clone(),
                expected_sequence: initial.event_sequence,
                text: "saved draft".into(),
                selection: original.selection.clone(),
                preview_scroll: 0,
                cursor_byte: 11,
                follow_cursor: true,
                last_rendered_scroll: std::cell::Cell::new(0),
            },
            phase: super::QueueEditPhase::Confirm,
        };
        app.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));
        proxy.join().unwrap();
        let committed = registry.get("session-1").unwrap();
        assert_eq!(committed.event_sequence, initial.event_sequence + 1);
        assert_eq!(committed.queued_messages[0].text, "saved draft");
        assert_eq!(committed.queued_messages[0].selection, original.selection);
        assert!(
            matches!(&app.dialog, super::DialogState::QueueEdit { draft, phase: super::QueueEditPhase::Recovery { refreshed: false } } if draft.text == "saved draft" && draft.selection == original.selection)
        );
        assert!(app.queue_mutation_requires_refresh);
        app.socket_path = daemon_socket;
        app.handle_key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE));
        assert!(
            matches!(&app.dialog, super::DialogState::QueueEdit { draft, phase: super::QueueEditPhase::Inspect } if draft.text == "saved draft" && draft.selection == original.selection)
        );
        assert!(
            matches!(&app.queue_browse, super::QueueBrowse::Viewing { item, sequence, stale: false, .. } if item.text == "saved draft" && *sequence == committed.event_sequence)
        );
        let after_inspection = registry.get("session-1").unwrap();
        assert_eq!(after_inspection.event_sequence, committed.event_sequence);
        assert_eq!(after_inspection.queued_messages, committed.queued_messages);
        shutdown.store(true, Ordering::Release);
        daemon.join().unwrap();
    }

    #[test]
    fn paged_draft_recovery_navigates_to_reordered_item() {
        let directory = PrivateDir::new();
        let database = directory.0.join("sessions.sqlite3");
        let mut registry = SessionRegistry::open(&database).unwrap();
        registry.create("session-1", 10).unwrap();
        let original = message_with_id("first");
        registry.enqueue("session-1", original.clone(), 11).unwrap();
        registry
            .enqueue("session-1", message_with_id("second"), 11)
            .unwrap();
        let state = registry
            .enqueue("session-1", message_with_id("third"), 11)
            .unwrap();
        let socket = directory.0.join("daemon.sock");
        let mut runtime = DaemonRuntime::open(&database, 20).unwrap();
        let server = IpcServer::bind(&socket).unwrap();
        let shutdown = Arc::new(AtomicBool::new(false));
        let signal = Arc::clone(&shutdown);
        let worker = thread::spawn(move || server.serve_until(&mut runtime, &signal).unwrap());
        let mut app = App::new(&socket);
        app.refresh();
        app.selected = Some(0);
        for key in ['p', 'i', '!'] {
            app.handle_key(KeyEvent::new(KeyCode::Char(key), KeyModifiers::NONE));
        }
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        registry
            .move_queued_message("session-1", "first", None, state.event_sequence, 12)
            .unwrap();
        app.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE));
        assert!(
            matches!(&app.queue_browse, super::QueueBrowse::Viewing { index: 0, item, .. } if item.id == "second")
        );
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Char('e'), KeyModifiers::NONE));
        assert!(
            matches!(&app.dialog, super::DialogState::QueueEdit { draft, phase: super::QueueEditPhase::Recovery { refreshed: true } } if draft.text == format!("{}!", original.text) && draft.selection == original.selection)
        );
        app.handle_key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE));
        registry
            .enqueue("session-1", message_with_id("fourth"), 13)
            .unwrap();
        app.handle_key(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE));
        assert!(matches!(
            app.queue_browse,
            super::QueueBrowse::Viewing { stale: true, .. }
        ));
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(
            matches!(&app.dialog, super::DialogState::QueueEdit { draft, phase: super::QueueEditPhase::Inspect } if draft.text == format!("{}!", original.text))
        );
        app.handle_key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE));
        assert!(
            matches!(&app.queue_browse, super::QueueBrowse::Viewing { index: 2, item, .. } if item.id == "first")
        );
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Char('e'), KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));
        let stored = registry.get("session-1").unwrap();
        assert_eq!(
            stored.queued_messages[2].text,
            format!("{}!", original.text)
        );
        assert_eq!(stored.queued_messages[2].selection, original.selection);
        shutdown.store(true, Ordering::Release);
        worker.join().unwrap();
    }

    #[test]
    fn paged_move_to_end_requires_confirmation_and_reconciles_conflict() {
        let directory = PrivateDir::new();
        let database = directory.0.join("sessions.sqlite3");
        let mut registry = SessionRegistry::open(&database).unwrap();
        registry.create("session-1", 10).unwrap();
        let mut original = Vec::new();
        for index in 0..9 {
            let mut item = message_with_id(format!("item-{index}"));
            item.text = "x".repeat(8192);
            item.selection.model = format!("model-{index}");
            registry.enqueue("session-1", item.clone(), 11).unwrap();
            original.push(item);
        }
        let socket = directory.0.join("daemon.sock");
        let mut runtime = DaemonRuntime::open(&database, 20).unwrap();
        let server = IpcServer::bind(&socket).unwrap();
        let shutdown = Arc::new(AtomicBool::new(false));
        let signal = Arc::clone(&shutdown);
        let worker = thread::spawn(move || server.serve_until(&mut runtime, &signal).unwrap());
        let mut app = App::new(&socket);
        app.refresh();
        app.selected = Some(0);
        app.handle_key(KeyEvent::new(KeyCode::Char('p'), KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Char('o'), KeyModifiers::NONE));
        assert!(
            matches!(&app.dialog, super::DialogState::ConfirmQueueMove { targets, .. } if targets.is_empty())
        );
        app.handle_key(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE));
        assert_eq!(registry.get("session-1").unwrap().queued_messages, original);
        app.handle_key(KeyEvent::new(KeyCode::Char('o'), KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));
        let mut reordered = original.clone();
        reordered.rotate_left(1);
        assert_eq!(
            registry.get("session-1").unwrap().queued_messages,
            reordered
        );
        assert!(matches!(
            app.queue_browse,
            super::QueueBrowse::Viewing { stale: true, .. }
        ));
        app.handle_key(KeyEvent::new(KeyCode::Char('o'), KeyModifiers::NONE));
        assert!(matches!(app.dialog, super::DialogState::None));
        app.handle_key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Char('o'), KeyModifiers::NONE));
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64;
        let concurrent = message_with_id("concurrent");
        registry
            .enqueue("session-1", concurrent.clone(), now)
            .unwrap();
        app.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));
        assert!(matches!(
            app.queue_browse,
            super::QueueBrowse::Viewing { stale: true, .. }
        ));
        reordered.push(concurrent);
        assert_eq!(
            registry.get("session-1").unwrap().queued_messages,
            reordered
        );
        shutdown.store(true, Ordering::Release);
        worker.join().unwrap();
    }

    #[test]
    fn paged_edit_preserves_draft_on_conflict_and_requires_inspection() {
        let directory = PrivateDir::new();
        let database = directory.0.join("sessions.sqlite3");
        let mut registry = SessionRegistry::open(&database).unwrap();
        registry.create("session-1", 10).unwrap();
        let original = message_with_id("first");
        registry.enqueue("session-1", original.clone(), 11).unwrap();
        for index in 0..8 {
            let mut item = message_with_id(format!("large-{index}"));
            item.text = "x".repeat(8192);
            registry.enqueue("session-1", item, 11).unwrap();
        }
        let socket = directory.0.join("daemon.sock");
        let mut runtime = DaemonRuntime::open(&database, 20).unwrap();
        let server = IpcServer::bind(&socket).unwrap();
        let shutdown = Arc::new(AtomicBool::new(false));
        let signal = Arc::clone(&shutdown);
        let worker = thread::spawn(move || server.serve_until(&mut runtime, &signal).unwrap());
        let mut app = App::new(&socket);
        app.refresh();
        app.selected = Some(0);
        for key in ['p', 'i', '!'] {
            app.handle_key(KeyEvent::new(KeyCode::Char(key), KeyModifiers::NONE));
        }
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        registry
            .enqueue("session-1", message_with_id("concurrent"), 21)
            .unwrap();
        app.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));
        assert!(
            matches!(&app.dialog, super::DialogState::QueueEdit { draft, phase: super::QueueEditPhase::Recovery { refreshed: false } } if draft.text == format!("{}!", original.text) && draft.selection == original.selection)
        );
        assert_eq!(
            registry.get("session-1").unwrap().queued_messages[0],
            original
        );
        app.handle_key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE));
        assert!(matches!(
            app.dialog,
            super::DialogState::QueueEdit {
                phase: super::QueueEditPhase::Inspect,
                ..
            }
        ));
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Char('e'), KeyModifiers::NONE));
        assert!(matches!(
            app.dialog,
            super::DialogState::QueueEdit {
                phase: super::QueueEditPhase::Editing,
                ..
            }
        ));
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));
        let state = registry.get("session-1").unwrap();
        assert_eq!(state.queued_messages[0].text, format!("{}!", original.text));
        assert_eq!(state.queued_messages[0].selection, original.selection);
        assert!(matches!(
            app.queue_browse,
            super::QueueBrowse::Viewing { stale: true, .. }
        ));
        shutdown.store(true, Ordering::Release);
        worker.join().unwrap();
    }

    #[test]
    fn stale_empty_queue_response_does_not_clear_pending_removal() {
        use std::io::{Read, Write};
        use std::os::unix::net::UnixListener;
        let directory = PrivateDir::new();
        let socket = directory.0.join("daemon.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let worker = thread::spawn(move || {
            for payload in [
                carapana_protocol::DaemonResponse::QueueItemFragment {
                    result: carapana_protocol::QueueItemFragmentResult::NotQueued,
                },
                carapana_protocol::DaemonResponse::QueueItemPage {
                    result: carapana_protocol::QueueItemPageResult::Page {
                        event_sequence: 2,
                        index: 0,
                        item: None,
                        has_more: false,
                    },
                },
            ] {
                let (mut stream, _) = listener.accept().unwrap();
                let mut header = [0; 4];
                stream.read_exact(&mut header).unwrap();
                let mut request = vec![0; u32::from_be_bytes(header) as usize];
                stream.read_exact(&mut request).unwrap();
                let encoded =
                    serde_json::to_vec(&carapana_protocol::Envelope::new(payload)).unwrap();
                stream
                    .write_all(&(encoded.len() as u32).to_be_bytes())
                    .unwrap();
                stream.write_all(&encoded).unwrap();
            }
        });
        let mut app = App::new(&socket);
        app.queue_browse = super::QueueBrowse::Viewing {
            session_id: "session-1".into(),
            index: 0,
            sequence: 2,
            item: message_with_id("last"),
            has_more: false,
            stale: true,
        };
        app.queue_mutation_requires_refresh = true;
        app.queue_refresh_floor.insert("session-1".into(), 3);
        app.handle_key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE));
        worker.join().unwrap();
        assert!(app.queue_mutation_requires_refresh);
        assert_eq!(app.queue_refresh_floor.get("session-1"), Some(&3));
        assert!(matches!(
            app.queue_browse,
            super::QueueBrowse::Viewing { stale: true, .. }
        ));
        assert!(app.error.is_some());
    }

    #[test]
    fn paged_queue_reconciles_after_removing_last_item() {
        let directory = PrivateDir::new();
        let database = directory.0.join("sessions.sqlite3");
        let mut registry = SessionRegistry::open(&database).unwrap();
        registry.create("session-1", 10).unwrap();
        registry
            .enqueue("session-1", message_with_id("last"), 11)
            .unwrap();
        let socket = directory.0.join("daemon.sock");
        let mut runtime = DaemonRuntime::open(&database, 20).unwrap();
        let server = IpcServer::bind(&socket).unwrap();
        let shutdown = Arc::new(AtomicBool::new(false));
        let signal = Arc::clone(&shutdown);
        let worker = thread::spawn(move || server.serve_until(&mut runtime, &signal).unwrap());
        let mut app = App::new(&socket);
        app.refresh();
        app.selected = Some(0);
        app.handle_key(KeyEvent::new(KeyCode::Char('p'), KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));
        assert!(app.queue_mutation_requires_refresh);
        let persisted = registry.get("session-1").unwrap();
        assert!(persisted.queued_messages.is_empty());
        app.handle_key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE));
        assert!(
            matches!(app.queue_browse, super::QueueBrowse::Empty { sequence, .. } if sequence == persisted.event_sequence)
        );
        assert!(!app.queue_mutation_requires_refresh);
        assert!(!app.queue_refresh_floor.contains_key("session-1"));
        shutdown.store(true, Ordering::Release);
        worker.join().unwrap();
    }

    #[test]
    fn paged_queue_removal_requires_confirmation_and_fresh_version() {
        let directory = PrivateDir::new();
        let database = directory.0.join("sessions.sqlite3");
        let mut registry = SessionRegistry::open(&database).unwrap();
        registry.create("session-1", 10).unwrap();
        for index in 0..9 {
            let mut item = message_with_id(format!("item-{index}"));
            item.text = "x".repeat(8192);
            registry.enqueue("session-1", item, 11).unwrap();
        }
        let socket = directory.0.join("daemon.sock");
        let mut runtime = DaemonRuntime::open(&database, 20).unwrap();
        let server = IpcServer::bind(&socket).unwrap();
        let shutdown = Arc::new(AtomicBool::new(false));
        let signal = Arc::clone(&shutdown);
        let worker = thread::spawn(move || server.serve_until(&mut runtime, &signal).unwrap());
        let mut app = App::new(&socket);
        app.refresh();
        app.selected = Some(0);
        app.handle_key(KeyEvent::new(KeyCode::Char('p'), KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE));
        assert!(matches!(
            app.dialog,
            super::DialogState::ConfirmQueueRemoval { .. }
        ));
        app.handle_key(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE));
        assert_eq!(registry.get("session-1").unwrap().queued_messages.len(), 9);
        app.handle_key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));
        assert_eq!(registry.get("session-1").unwrap().queued_messages.len(), 8);
        assert!(matches!(
            app.queue_browse,
            super::QueueBrowse::Viewing { stale: true, .. }
        ));
        app.handle_key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE));
        assert!(matches!(app.dialog, super::DialogState::None));
        app.handle_key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE));
        assert!(
            matches!(&app.queue_browse, super::QueueBrowse::Viewing { stale: false, item, .. } if item.id == "item-1")
        );
        app.handle_key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE));
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64;
        registry
            .enqueue("session-1", message_with_id("concurrent"), now)
            .unwrap();
        app.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));
        assert!(matches!(
            app.queue_browse,
            super::QueueBrowse::Viewing { stale: true, .. }
        ));
        let state = registry.get("session-1").unwrap();
        assert_eq!(state.queued_messages.len(), 9);
        assert_eq!(state.queued_messages[0].id, "item-1");
        shutdown.store(true, Ordering::Release);
        worker.join().unwrap();
    }

    #[test]
    fn paged_queue_browse_detects_conflict_and_keeps_edit_dialog() {
        let directory = PrivateDir::new();
        let database = directory.0.join("sessions.sqlite3");
        let mut registry = SessionRegistry::open(&database).unwrap();
        registry.create("session-1", 10).unwrap();
        for index in 0..9 {
            let mut message = message_with_id(format!("item-{index}"));
            message.text = "x".repeat(8192);
            registry.enqueue("session-1", message, 11).unwrap();
        }
        let socket = directory.0.join("daemon.sock");
        let mut runtime = DaemonRuntime::open(&database, 20).unwrap();
        let server = IpcServer::bind(&socket).unwrap();
        let shutdown = Arc::new(AtomicBool::new(false));
        let signal = Arc::clone(&shutdown);
        let worker = thread::spawn(move || server.serve_until(&mut runtime, &signal).unwrap());
        let mut app = App::new(&socket);
        app.refresh();
        app.selected = Some(0);
        app.handle_key(KeyEvent::new(KeyCode::Char('p'), KeyModifiers::NONE));
        assert!(
            matches!(&app.queue_browse, super::QueueBrowse::Viewing { index: 0, item, stale: false, .. } if item.id == "item-0")
        );
        app.handle_key(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE));
        assert!(
            matches!(&app.queue_browse, super::QueueBrowse::Viewing { index: 1, item, stale: false, .. } if item.id == "item-1")
        );
        registry
            .enqueue("session-1", message_with_id("later"), 21)
            .unwrap();
        app.handle_key(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE));
        assert!(
            matches!(&app.queue_browse, super::QueueBrowse::Viewing { index: 1, item, stale: true, .. } if item.id == "item-1")
        );
        assert!(app.error.as_deref().unwrap().contains("Conflict"));
        app.handle_key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE));
        assert!(matches!(
            &app.queue_browse,
            super::QueueBrowse::Viewing {
                index: 0,
                stale: false,
                ..
            }
        ));
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        let selection = message_with_id("draft").selection;
        app.dialog = super::DialogState::QueueEdit {
            draft: super::QueueEditDraft {
                session_id: "session-1".into(),
                message_id: "item-0".into(),
                expected_sequence: 10,
                text: "draft".into(),
                selection: selection.clone(),
                preview_scroll: 0,
                cursor_byte: 5,
                follow_cursor: true,
                last_rendered_scroll: std::cell::Cell::new(0),
            },
            phase: super::QueueEditPhase::Editing,
        };
        app.handle_key(KeyEvent::new(KeyCode::Char('p'), KeyModifiers::NONE));
        assert!(
            matches!(&app.dialog, super::DialogState::QueueEdit { draft, .. } if draft.text == "draftp" && draft.selection == selection)
        );
        assert!(matches!(app.queue_browse, super::QueueBrowse::Closed));
        shutdown.store(true, Ordering::Release);
        worker.join().unwrap();
        assert_eq!(registry.get("session-1").unwrap().queued_messages.len(), 10);
    }

    #[test]
    fn should_keep_workspace_review_status_labels_stable() {
        use WorkspaceFileReviewStatus as Status;

        for (status, expected) in [
            (Status::Unchanged, "unchanged"),
            (Status::Changed, "changed"),
            (Status::Missing, "missing"),
            (Status::Unreadable, "unreadable"),
            (Status::Unsafe, "unsafe"),
            (Status::TooLarge, "too_large"),
            (Status::Unavailable, "unavailable"),
        ] {
            assert_eq!(workspace_review_status_label(status), expected);
        }
    }

    impl PrivateDir {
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
            let path = fs::canonicalize(temporary_root).unwrap().join(format!(
                "carapanan-cli-tui-{}-{nonce}-{id}",
                std::process::id()
            ));
            fs::create_dir(&path).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
            Self(path)
        }
    }

    impl Drop for PrivateDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn message_with_id(id: impl Into<String>) -> QueuedMessage {
        QueuedMessage {
            id: id.into(),
            text: "preserve this queued item".into(),
            origin: "tui-test".into(),
            selection: Selection {
                profile: "ask".into(),
                work: WorkMode::Plan,
                autonomy: Autonomy::Ask,
                provider: "mock".into(),
                model: "mock-model".into(),
                variant: "default".into(),
            },
        }
    }

    fn type_dialog_input(app: &mut App, value: &str) {
        for character in value.chars() {
            app.handle_key(KeyEvent::new(KeyCode::Char(character), KeyModifiers::NONE));
        }
    }

    fn press_enter(app: &mut App) {
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    }

    #[test]
    fn should_render_a_narrow_read_only_overview_and_empty_connection_state() {
        let directory = PrivateDir::new();
        let mut app = App::new(&directory.0.join("missing.sock"));
        app.error = Some("daemon unavailable".into());
        let backend = TestBackend::new(50, 16);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|frame| super::draw(frame, &app)).unwrap();

        app.error = None;
        app.handle_key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE));
        assert!(app.error.is_some());
        assert!(app.sessions.is_empty());
        assert!(app.attention.is_empty());
    }

    #[test]
    fn degraded_attention_does_not_claim_nothing_needs_attention() {
        let directory = PrivateDir::new();
        let mut app = App::new(&directory.0.join("missing.sock"));
        app.attention_state = super::AttentionState::RecoveryOnly;
        let (lines, _) = super::overview_lines(&app);
        let text = lines
            .iter()
            .flat_map(|line| line.spans.iter())
            .map(|span| span.content.as_ref())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(text.contains("Extended attention unavailable"));
        assert!(text.contains("No recovery items"));
        assert!(!text.contains("Nothing needs attention"));
    }

    #[test]
    fn failed_refresh_does_not_claim_empty_attention_is_current() {
        let directory = PrivateDir::new();
        let mut app = App::new(&directory.0.join("missing.sock"));
        app.refresh();
        let (lines, _) = super::overview_lines(&app);
        let text = lines
            .iter()
            .flat_map(|line| line.spans.iter())
            .map(|span| span.content.as_ref())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(text.contains("Attention unavailable"));
        assert!(!text.contains("Nothing needs attention"));
    }

    #[test]
    fn legacy_v3_peer_causes_visible_attention_fallback_and_extended_cli_failure() {
        use std::io::{Read, Write};
        use std::os::unix::net::UnixListener;
        use std::time::Duration;

        let directory = PrivateDir::new();
        let socket = directory.0.join("legacy.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let worker = thread::spawn(move || {
            for (expected, response) in [
                (
                    "list_sessions",
                    Some(r#"{"protocol":3,"payload":{"type":"sessions","sessions":[]}}"#),
                ),
                ("list_attention_extended", None),
                (
                    "list_attention",
                    Some(r#"{"protocol":3,"payload":{"type":"attention","items":[]}}"#),
                ),
                ("list_attention_extended", None),
            ] {
                let (mut stream, _) = listener.accept().unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut header = [0; 4];
                stream.read_exact(&mut header).unwrap();
                let length = u32::from_be_bytes(header) as usize;
                assert!(length <= 64 * 1024);
                let mut body = vec![0; length];
                stream.read_exact(&mut body).unwrap();
                let request: serde_json::Value = serde_json::from_slice(&body).unwrap();
                assert_eq!(request["protocol"], 3);
                assert_eq!(request["payload"]["type"], expected);
                if let Some(response) = response {
                    stream
                        .write_all(&(response.len() as u32).to_be_bytes())
                        .unwrap();
                    stream.write_all(response.as_bytes()).unwrap();
                }
            }
        });
        let mut app = App::new(&socket);
        app.refresh();
        let mut output = Vec::new();
        let result = super::super::run_client(
            super::super::Commands::Attention {
                json: false,
                extended: true,
            },
            &socket,
            &mut output,
        );
        worker.join().unwrap();
        assert!(result.is_err());
        assert!(output.is_empty());
        assert_eq!(app.attention_state, super::AttentionState::RecoveryOnly);
        assert!(app.error.is_none());
        let (lines, _) = super::overview_lines(&app);
        let text = lines
            .iter()
            .flat_map(|line| line.spans.iter())
            .map(|span| span.content.as_ref())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(text.contains("Extended attention unavailable"));
        assert!(!text.contains("Nothing needs attention"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "requires CARAPANA_LEGACY_DAEMON_BIN pointing to an independently built v3 daemon"]
    fn actual_legacy_daemon_supports_visible_attention_fallback() {
        use std::process::{Child, Command, Stdio};
        use std::time::{Duration, Instant};

        struct ChildGuard(Child);
        impl Drop for ChildGuard {
            fn drop(&mut self) {
                if matches!(self.0.try_wait(), Ok(None)) {
                    let _ = self.0.kill();
                }
                let _ = self.0.wait();
            }
        }

        let binary =
            std::env::var_os("CARAPANA_LEGACY_DAEMON_BIN").expect("legacy binary path required");
        let directory = PrivateDir::new();
        let home = directory.0.join("home");
        let data = directory.0.join("data");
        fs::create_dir(&home).unwrap();
        fs::create_dir(&data).unwrap();
        fs::set_permissions(&home, fs::Permissions::from_mode(0o700)).unwrap();
        fs::set_permissions(&data, fs::Permissions::from_mode(0o700)).unwrap();
        let mut daemon = ChildGuard(
            Command::new(binary)
                .arg("daemon")
                .env_clear()
                .env("HOME", &home)
                .env("XDG_DATA_HOME", &data)
                .env("PATH", "/usr/bin:/bin")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap(),
        );
        let socket = data.join("carapana/daemon.sock");
        let deadline = Instant::now() + Duration::from_secs(10);
        while !socket.exists() && Instant::now() < deadline {
            assert!(
                daemon.0.try_wait().unwrap().is_none(),
                "legacy daemon exited before binding"
            );
            thread::sleep(Duration::from_millis(10));
        }
        assert!(socket.exists(), "legacy daemon socket was not created");
        let mut app = App::new(&socket);
        app.refresh();
        assert!(app.error.is_none());
        assert_eq!(app.attention_state, super::AttentionState::RecoveryOnly);
        let workspace = directory.0.join("workspace");
        fs::create_dir(&workspace).unwrap();
        let created = carapana_daemon::ipc_request(
            &socket,
            carapana_protocol::Envelope::new(carapana_protocol::DaemonRequest::CreateSession {
                workspace_path: workspace.to_str().unwrap().into(),
            }),
        )
        .unwrap();
        assert!(matches!(
            created.payload,
            carapana_protocol::DaemonResponse::SessionCreated { .. }
        ));
        app.refresh();
        app.open_selected();
        app.load_event_page();
        assert!(app.error.is_none());
        assert_eq!(app.event_feed, super::EventFeed::Legacy);
        assert!(!app.events.is_empty());
        let lines = super::event_lines(
            &app.events,
            app.event_cursor,
            app.event_has_more,
            app.event_feed,
            None,
        );
        let text = lines
            .iter()
            .flat_map(|line| line.spans.iter())
            .map(|span| span.content.as_ref())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(text.contains("Legacy event feed"));
        let mut history_output = Vec::new();
        assert!(
            super::super::run_client(
                super::super::Commands::QueueHistory {
                    session_id: app.detail.as_ref().unwrap().session_id.clone(),
                    after: 0,
                    pause_outcomes: false,
                    text: false,
                    message_id: None,
                },
                &socket,
                &mut history_output,
            )
            .is_err()
        );
        assert!(history_output.is_empty());
        assert!(
            super::super::run_client(
                super::super::Commands::QueueHistory {
                    session_id: app.detail.as_ref().unwrap().session_id.clone(),
                    after: 0,
                    pause_outcomes: true,
                    text: false,
                    message_id: None,
                },
                &socket,
                &mut history_output,
            )
            .is_err()
        );
        assert!(history_output.is_empty());
        let session_id = app.detail.as_ref().unwrap().session_id.clone();
        let mut attachment = carapana_daemon::IpcAttachment::attach(&socket, &session_id).unwrap();
        assert!(attachment.events_after_with_pause_outcomes(0).is_err());
        drop(attachment);
        let (lines, _) = super::overview_lines(&app);
        let text = lines
            .iter()
            .flat_map(|line| line.spans.iter())
            .map(|span| span.content.as_ref())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(text.contains("Extended attention unavailable"));
        assert!(!text.contains("Nothing needs attention"));
        let mut output = Vec::new();
        assert!(
            super::super::run_client(
                super::super::Commands::Attention {
                    json: false,
                    extended: true
                },
                &socket,
                &mut output,
            )
            .is_err()
        );
        assert!(output.is_empty());
        let mut pause_output = Vec::new();
        assert!(
            super::super::run_client(
                super::super::Commands::PauseReason {
                    session_id: "synthetic-session".into(),
                    expected_sequence: None,
                },
                &socket,
                &mut pause_output,
            )
            .is_err()
        );
        assert!(pause_output.is_empty());
        app.refresh();
        assert!(app.error.is_none());
        assert_eq!(app.attention_state, super::AttentionState::RecoveryOnly);
    }

    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "requires CARAPANA_LEGACY_DAEMON_BIN pointing to an independently built v3 daemon"]
    fn actual_legacy_daemon_rejects_new_catalog_without_modifying_it() {
        use std::io::Read;
        use std::process::{Child, Command, Stdio};
        use std::time::{Duration, Instant};

        struct ChildGuard(Child);
        impl Drop for ChildGuard {
            fn drop(&mut self) {
                if matches!(self.0.try_wait(), Ok(None)) {
                    let _ = self.0.kill();
                }
                let _ = self.0.wait();
            }
        }

        let binary =
            std::env::var_os("CARAPANA_LEGACY_DAEMON_BIN").expect("legacy binary path required");
        let directory = PrivateDir::new();
        let home = directory.0.join("home");
        let data = directory.0.join("data");
        let catalog_dir = data.join("carapana");
        fs::create_dir(&home).unwrap();
        fs::create_dir(&data).unwrap();
        fs::create_dir(&catalog_dir).unwrap();
        for path in [&home, &data, &catalog_dir] {
            fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
        }
        let database = catalog_dir.join("sessions.sqlite3");
        let expected = {
            let mut registry = SessionRegistry::open(&database).unwrap();
            registry.create("synthetic-session", 10).unwrap()
        };
        fs::set_permissions(&database, fs::Permissions::from_mode(0o600)).unwrap();
        let mut daemon = ChildGuard(
            Command::new(binary)
                .arg("daemon")
                .env_clear()
                .env("HOME", &home)
                .env("XDG_DATA_HOME", &data)
                .env("PATH", "/usr/bin:/bin")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap(),
        );
        let deadline = Instant::now() + Duration::from_secs(10);
        let status = loop {
            if let Some(status) = daemon.0.try_wait().unwrap() {
                break status;
            }
            assert!(
                Instant::now() < deadline,
                "legacy daemon did not reject new catalog"
            );
            thread::sleep(Duration::from_millis(10));
        };
        let mut stderr = String::new();
        daemon
            .0
            .stderr
            .take()
            .unwrap()
            .read_to_string(&mut stderr)
            .unwrap();
        assert!(!status.success());
        assert!(stderr.contains(&format!(
            "unsupported SQLite schema version: {}",
            carapana_storage::SCHEMA_VERSION
        )));
        assert!(!catalog_dir.join("daemon.sock").exists());
        assert_eq!(
            SessionRegistry::open(&database)
                .unwrap()
                .get("synthetic-session")
                .unwrap(),
            expected
        );
    }

    #[test]
    fn displays_persisted_pause_reason_through_real_ipc() {
        let directory = PrivateDir::new();
        let database = directory.0.join("sessions.sqlite3");
        let mut registry = SessionRegistry::open(&database).unwrap();
        registry.create("session-1", 10).unwrap();
        registry
            .enqueue("session-1", message_with_id("m1"), 11)
            .unwrap();
        registry.start_next("session-1", 12).unwrap();
        registry
            .complete(
                "session-1",
                carapana_protocol::Outcome::ValidationIncomplete,
                13,
            )
            .unwrap();
        drop(registry);
        let mut runtime = DaemonRuntime::open(&database, 20).unwrap();
        let socket = directory.0.join("daemon.sock");
        let server = IpcServer::bind(&socket).unwrap();
        let shutdown = Arc::new(AtomicBool::new(false));
        let server_shutdown = Arc::clone(&shutdown);
        let worker =
            thread::spawn(move || server.serve_until(&mut runtime, &server_shutdown).unwrap());
        let mut app = App::new(&socket);
        app.refresh();
        assert!(
            app.attention
                .iter()
                .any(|item| item.reason == AttentionReason::ValidationIncomplete)
        );
        app.open_selected();
        let mut terminal = Terminal::new(TestBackend::new(100, 30)).unwrap();
        terminal.draw(|frame| super::draw(frame, &app)).unwrap();
        let rendered = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<Vec<_>>()
            .join("");
        assert!(rendered.contains("Pause reason: validation incomplete"));
        assert_eq!(
            app.pause_reason,
            super::PauseReasonView::Current(Some(carapana_protocol::Outcome::ValidationIncomplete))
        );
        shutdown.store(true, Ordering::Release);
        worker.join().unwrap();
        app.refresh();
        assert_eq!(app.attention_state, super::AttentionState::Stale);
        assert!(
            app.attention
                .iter()
                .any(|item| item.reason == AttentionReason::ValidationIncomplete)
        );
        let (lines, _) = super::overview_lines(&app);
        let text = lines
            .iter()
            .flat_map(|line| line.spans.iter())
            .map(|span| span.content.as_ref())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(text.contains("Attention data may be outdated"));
        let mut runtime = DaemonRuntime::open(&database, 21).unwrap();
        let server = IpcServer::bind(&socket).unwrap();
        let shutdown = Arc::new(AtomicBool::new(false));
        let server_shutdown = Arc::clone(&shutdown);
        let worker =
            thread::spawn(move || server.serve_until(&mut runtime, &server_shutdown).unwrap());
        app.refresh();
        assert_eq!(app.attention_state, super::AttentionState::Current);
        assert!(app.error.is_none());
        shutdown.store(true, Ordering::Release);
        worker.join().unwrap();
    }

    #[test]
    fn refreshing_detail_updates_pause_reason_for_new_snapshot() {
        let directory = PrivateDir::new();
        let database = directory.0.join("sessions.sqlite3");
        let mut registry = SessionRegistry::open(&database).unwrap();
        registry.create("session-1", 10).unwrap();
        registry
            .enqueue("session-1", message_with_id("m1"), 11)
            .unwrap();
        drop(registry);
        let mut runtime = DaemonRuntime::open(&database, 20).unwrap();
        let socket = directory.0.join("daemon.sock");
        let server = IpcServer::bind(&socket).unwrap();
        let shutdown = Arc::new(AtomicBool::new(false));
        let signal = Arc::clone(&shutdown);
        let worker = thread::spawn(move || server.serve_until(&mut runtime, &signal).unwrap());
        let mut app = App::new(&socket);
        app.refresh();
        app.open_selected();
        assert_eq!(app.pause_reason, super::PauseReasonView::Current(None));
        let mut registry = SessionRegistry::open(&database).unwrap();
        registry.start_next("session-1", 21).unwrap();
        registry
            .complete(
                "session-1",
                carapana_protocol::Outcome::ValidationIncomplete,
                22,
            )
            .unwrap();
        app.refresh_detail();
        assert_eq!(
            app.pause_reason,
            super::PauseReasonView::Current(Some(carapana_protocol::Outcome::ValidationIncomplete))
        );
        app.pause_reason = super::PauseReasonView::Current(None);
        app.handle_key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE));
        assert_eq!(
            app.pause_reason,
            super::PauseReasonView::Current(Some(carapana_protocol::Outcome::ValidationIncomplete))
        );
        shutdown.store(true, Ordering::Release);
        worker.join().unwrap();
        app.refresh_detail();
        assert_eq!(app.pause_reason, super::PauseReasonView::Stale);
        assert!(app.error.is_some());
    }

    #[test]
    fn event_view_reads_queue_changes_without_rendering_edited_content() {
        let directory = PrivateDir::new();
        let database = directory.0.join("sessions.sqlite3");
        let mut registry = SessionRegistry::open(&database).unwrap();
        registry.create("session-1", 10).unwrap();
        let mut original = message_with_id("m1");
        original.text = "synthetic private enqueue marker".into();
        original.selection.model = "synthetic private selection marker".into();
        registry.enqueue("session-1", original, 11).unwrap();
        let queued = registry
            .enqueue("session-1", message_with_id("m2"), 12)
            .unwrap();
        let moved = registry
            .move_queued_message("session-1", "m2", Some("m1"), queued.event_sequence, 13)
            .unwrap();
        let selection = moved.queued_messages[0].selection.clone();
        let edited = registry
            .edit_queued_message(
                "session-1",
                "m2",
                "synthetic private edit marker",
                &selection,
                moved.event_sequence,
                14,
            )
            .unwrap();
        registry
            .remove_queued_message("session-1", "m1", edited.event_sequence, 15)
            .unwrap();
        drop(registry);
        let mut runtime = DaemonRuntime::open(&database, 20).unwrap();
        let socket = directory.0.join("daemon.sock");
        let server = IpcServer::bind(&socket).unwrap();
        let shutdown = Arc::new(AtomicBool::new(false));
        let signal = Arc::clone(&shutdown);
        let worker = thread::spawn(move || server.serve_until(&mut runtime, &signal).unwrap());
        let mut app = App::new(&socket);
        app.refresh();
        app.open_selected();
        app.load_event_page();
        assert!(app.error.is_none());
        assert_eq!(app.event_feed, super::EventFeed::PauseOutcomes);
        assert!(!app.events.iter().any(|record| matches!(
            record.event,
            super::TuiEvent::Existing(DaemonSessionEvent::MessageQueued { .. })
        )));
        let lines = super::event_lines(
            &app.events,
            app.event_cursor,
            app.event_has_more,
            app.event_feed,
            None,
        );
        let text = lines
            .iter()
            .flat_map(|line| line.spans.iter())
            .map(|span| span.content.as_ref())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(text.contains("Queue message moved: m2 before m1"));
        assert!(text.contains("Queue message added: m1"));
        assert!(text.contains("Queue message edited: m2"));
        assert!(text.contains("Queue message removed: m1"));
        assert!(!text.contains("synthetic private edit marker"));
        assert!(!text.contains("synthetic private enqueue marker"));
        assert!(!text.contains("synthetic private selection marker"));
        let legacy_record = carapana_protocol::SessionEventRecord {
            sequence: 1,
            occurred_at_ms: 10,
            event: DaemonSessionEvent::MessageQueued {
                message: {
                    let mut message = message_with_id("legacy-id");
                    message.text = "synthetic legacy private marker".into();
                    message
                },
            },
        };
        let legacy = vec![super::TuiEventRecord::from(legacy_record)];
        assert!(!matches!(
            legacy[0].event,
            super::TuiEvent::Existing(DaemonSessionEvent::MessageQueued { .. })
        ));
        let legacy_lines = super::event_lines(&legacy, 1, false, super::EventFeed::Legacy, None);
        let legacy_text = legacy_lines
            .iter()
            .flat_map(|line| line.spans.iter())
            .map(|span| span.content.as_ref())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(legacy_text.contains("Queue message added: legacy-id"));
        assert!(!legacy_text.contains("synthetic legacy private marker"));
        shutdown.store(true, Ordering::Release);
        worker.join().unwrap();
    }

    #[test]
    fn historical_pause_outcome_is_bound_to_message_across_pages() {
        let directory = PrivateDir::new();
        let database = directory.0.join("sessions.sqlite3");
        let mut registry = SessionRegistry::open(&database).unwrap();
        registry.create("session-1", 10).unwrap();
        for index in 0..16 {
            let mut message = message_with_id(format!("m{index}"));
            message.text = "synthetic private historical text".into();
            registry.enqueue("session-1", message, 11).unwrap();
        }
        registry.start_next("session-1", 12).unwrap();
        registry
            .complete("session-1", Outcome::ValidationIncomplete, 13)
            .unwrap();
        registry
            .enqueue("session-1", message_with_id("later"), 14)
            .unwrap();
        drop(registry);
        let mut runtime = DaemonRuntime::open(&database, 20).unwrap();
        let socket = directory.0.join("daemon.sock");
        let server = IpcServer::bind(&socket).unwrap();
        let shutdown = Arc::new(AtomicBool::new(false));
        let signal = Arc::clone(&shutdown);
        let worker = thread::spawn(move || server.serve_until(&mut runtime, &signal).unwrap());
        let mut app = App::new(&socket);
        app.refresh();
        app.open_selected();
        app.load_event_page();
        assert_eq!(app.event_feed, super::EventFeed::PauseOutcomes);
        assert_eq!(app.event_cursor, 16);
        assert!(app.event_has_more);
        app.load_event_page();
        assert_eq!(app.event_feed, super::EventFeed::PauseOutcomes);
        assert!(!app.event_has_more);
        assert!(app.events.iter().any(|record| matches!(&record.event, super::TuiEvent::PausedForOutcome { message_id, outcome: Outcome::ValidationIncomplete } if message_id == "m0")));
        let lines = super::event_lines(
            &app.events,
            app.event_cursor,
            app.event_has_more,
            app.event_feed,
            app.error.as_deref(),
        );
        let text = lines
            .iter()
            .flat_map(|line| line.spans.iter())
            .map(|span| span.content.as_ref())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(text.contains("Message m0 paused: validation incomplete"));
        assert!(!text.contains("synthetic private historical text"));
        shutdown.store(true, Ordering::Release);
        worker.join().unwrap();
    }

    #[test]
    fn event_feed_fallback_is_visible_and_never_switches_mid_pagination() {
        let mut calls = Vec::new();
        let result = super::fetch_event_page_with_fallback(super::EventFeed::Unknown, |feed| {
            calls.push(feed);
            if feed == super::EventFeed::Full {
                Ok((Vec::new(), 8, true))
            } else {
                Err(std::io::Error::other("unavailable").into())
            }
        })
        .unwrap();
        assert_eq!(result.0, super::EventFeed::Full);
        assert_eq!(
            calls,
            [super::EventFeed::PauseOutcomes, super::EventFeed::Full]
        );
        let lines = super::event_lines(&[], 8, true, result.0, None);
        let text = lines
            .iter()
            .flat_map(|line| line.spans.iter())
            .map(|span| span.content.as_ref())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(text.contains("Historical pause outcomes unavailable"));
        calls.clear();
        let later = super::fetch_event_page_with_fallback(result.0, |feed| {
            calls.push(feed);
            Err(std::io::Error::other("later failure").into())
        });
        assert!(later.is_err());
        assert_eq!(calls, [super::EventFeed::Full]);
    }

    #[test]
    fn queue_removal_requires_confirmation_and_refresh_after_conflict() {
        let directory = PrivateDir::new();
        let database = directory.0.join("sessions.sqlite3");
        let mut registry = SessionRegistry::open(&database).unwrap();
        registry.create("session-1", 10).unwrap();
        registry
            .enqueue("session-1", message_with_id("active"), 11)
            .unwrap();
        registry.start_next("session-1", 12).unwrap();
        registry
            .enqueue("session-1", message_with_id("queued"), 13)
            .unwrap();
        drop(registry);
        let mut runtime = DaemonRuntime::open(&database, 20).unwrap();
        let socket = directory.0.join("daemon.sock");
        let server = IpcServer::bind(&socket).unwrap();
        let shutdown = Arc::new(AtomicBool::new(false));
        let signal = Arc::clone(&shutdown);
        let worker = thread::spawn(move || server.serve_until(&mut runtime, &signal).unwrap());
        let mut app = App::new(&socket);
        app.refresh();
        app.open_selected();
        app.begin_queue_removal();
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE));
        let mut registry = SessionRegistry::open(&database).unwrap();
        assert_eq!(registry.get("session-1").unwrap().queued_messages.len(), 1);
        app.begin_queue_removal();
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        let current = registry.get("session-1").unwrap();
        registry
            .enqueue("session-1", message_with_id("later"), current.updated_at_ms)
            .unwrap();
        app.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));
        assert!(app.queue_mutation_requires_refresh);
        assert_eq!(app.pause_reason, super::PauseReasonView::Stale);
        app.begin_queue_removal();
        assert_eq!(app.dialog, super::DialogState::None);
        app.refresh_detail();
        app.begin_queue_removal();
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));
        let state = registry.get("session-1").unwrap();
        assert_eq!(state.active_message.unwrap().id, "active");
        assert_eq!(state.queued_messages.len(), 1);
        assert_eq!(state.queued_messages[0].id, "later");
        shutdown.store(true, Ordering::Release);
        worker.join().unwrap();
    }

    #[test]
    fn edit_conflict_retains_draft_until_snapshot_inspection() {
        let directory = PrivateDir::new();
        let database = directory.0.join("sessions.sqlite3");
        let mut registry = SessionRegistry::open(&database).unwrap();
        registry.create("session-1", 10).unwrap();
        registry
            .enqueue("session-1", message_with_id("queued"), 11)
            .unwrap();
        let mut runtime = DaemonRuntime::open(&database, 20).unwrap();
        let socket = directory.0.join("daemon.sock");
        let server = IpcServer::bind(&socket).unwrap();
        let shutdown = Arc::new(AtomicBool::new(false));
        let signal = Arc::clone(&shutdown);
        let worker = thread::spawn(move || server.serve_until(&mut runtime, &signal).unwrap());
        let mut app = App::new(&socket);
        app.refresh();
        app.open_selected();
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        terminal.draw(|frame| super::draw(frame, &app)).unwrap();
        let rendered = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<Vec<_>>()
            .join("");
        assert!(rendered.contains("i edit"));
        assert!(rendered.contains("R resume"));
        app.begin_queue_edit();
        press_enter(&mut app);
        app.handle_key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL));
        app.handle_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
        type_dialog_input(&mut app, "changed-profile");
        for _ in 0..6 {
            press_enter(&mut app);
        }
        app.handle_key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL));
        app.handle_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
        type_dialog_input(&mut app, "discard-profile");
        press_enter(&mut app);
        app.handle_key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL));
        type_dialog_input(&mut app, " updated");
        app.handle_key(KeyEvent::new(KeyCode::Home, KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Char('X'), KeyModifiers::NONE));
        press_enter(&mut app);
        registry
            .enqueue("session-1", message_with_id("later"), 21)
            .unwrap();
        app.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));
        assert!(
            matches!(&app.dialog, super::DialogState::QueueEdit { draft, phase: super::QueueEditPhase::Recovery { refreshed: false } } if draft.text.ends_with(" updated") && draft.selection.profile == "changed-profile")
        );
        app.handle_key(KeyEvent::new(KeyCode::Char('e'), KeyModifiers::NONE));
        assert!(matches!(
            &app.dialog,
            super::DialogState::QueueEdit {
                phase: super::QueueEditPhase::Recovery { refreshed: false },
                ..
            }
        ));
        app.handle_key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE));
        assert!(matches!(
            &app.dialog,
            super::DialogState::QueueEdit {
                phase: super::QueueEditPhase::Inspect,
                ..
            }
        ));
        assert_eq!(app.detail.as_ref().unwrap().queued_messages.len(), 2);
        press_enter(&mut app);
        app.handle_key(KeyEvent::new(KeyCode::Char('e'), KeyModifiers::NONE));
        press_enter(&mut app);
        app.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));
        let state = registry.get("session-1").unwrap();
        assert!(state.queued_messages[0].text.starts_with('X'));
        assert!(state.queued_messages[0].text.ends_with(" updated"));
        let mut expected_selection = message_with_id("queued").selection;
        expected_selection.profile = "changed-profile".into();
        assert_eq!(state.queued_messages[0].selection, expected_selection);
        assert_eq!(state.queued_messages[1].id, "later");
        shutdown.store(true, Ordering::Release);
        worker.join().unwrap();
    }

    #[test]
    fn edit_requeue_warning_and_error_remain_visible_with_long_draft() {
        let draft = super::QueueEditDraft {
            session_id: "session-1".into(),
            message_id: "message-1".into(),
            expected_sequence: 1,
            text: "synthetic long text ".repeat(300),
            selection: message_with_id("message-1").selection,
            preview_scroll: 0,
            cursor_byte: 0,
            follow_cursor: true,
            last_rendered_scroll: std::cell::Cell::new(0),
        };
        let dialog = super::DialogState::QueueEdit {
            draft,
            phase: super::QueueEditPhase::ConfirmRequeue,
        };
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        terminal
            .draw(|frame| super::draw_dialog(frame, &dialog, Some("synthetic recovery error")))
            .unwrap();
        let rendered = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<Vec<_>>()
            .join("");
        assert!(rendered.contains("May duplicate existing work!"));
        assert!(rendered.contains("synthetic recovery error"));
    }

    #[test]
    fn edit_preview_scrolls_without_changing_draft_or_hiding_warning() {
        let directory = PrivateDir::new();
        let mut app = App::new(&directory.0.join("unused.sock"));
        let text = (0..20)
            .map(|index| format!("synthetic-line-{index:02}"))
            .collect::<Vec<_>>()
            .join("\n");
        app.dialog = super::DialogState::QueueEdit {
            draft: super::QueueEditDraft {
                session_id: "session".into(),
                message_id: "message".into(),
                expected_sequence: 1,
                text: text.clone(),
                selection: message_with_id("message").selection,
                preview_scroll: 0,
                cursor_byte: 0,
                follow_cursor: true,
                last_rendered_scroll: std::cell::Cell::new(0),
            },
            phase: super::QueueEditPhase::ConfirmRequeue,
        };
        app.handle_key(KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE));
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        terminal
            .draw(|frame| super::draw_dialog(frame, &app.dialog, None))
            .unwrap();
        let rendered = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<Vec<_>>()
            .join("");
        assert!(rendered.contains("May duplicate existing work!"));
        assert!(rendered.contains("synthetic-line-04"));
        assert!(!rendered.contains("synthetic-line-00"));
        assert!(
            matches!(&app.dialog, super::DialogState::QueueEdit { draft, phase: super::QueueEditPhase::ConfirmRequeue } if draft.text == text && draft.preview_scroll == 12)
        );
        app.handle_key(KeyEvent::new(KeyCode::PageUp, KeyModifiers::NONE));
        assert!(
            matches!(&app.dialog, super::DialogState::QueueEdit { draft, .. } if draft.text == text && draft.preview_scroll == 9)
        );
    }

    #[test]
    fn empty_edit_explains_rejection_and_keeps_draft() {
        let directory = PrivateDir::new();
        let mut app = App::new(&directory.0.join("unused.sock"));
        let selection = message_with_id("message").selection;
        app.dialog = super::DialogState::QueueEdit {
            draft: super::QueueEditDraft {
                session_id: "session".into(),
                message_id: "message".into(),
                expected_sequence: 1,
                text: " ".into(),
                selection: selection.clone(),
                preview_scroll: 0,
                cursor_byte: 1,
                follow_cursor: true,
                last_rendered_scroll: std::cell::Cell::new(0),
            },
            phase: super::QueueEditPhase::Editing,
        };
        press_enter(&mut app);
        assert_eq!(app.error.as_deref(), Some("message text cannot be empty"));
        assert!(
            matches!(&app.dialog, super::DialogState::QueueEdit { draft, phase: super::QueueEditPhase::Editing } if draft.text == " " && draft.selection == selection)
        );
        app.handle_key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE));
        assert!(app.error.is_none());
        press_enter(&mut app);
        assert!(
            matches!(&app.dialog, super::DialogState::QueueEdit { draft, phase: super::QueueEditPhase::Confirm } if draft.text == " x" && draft.selection == selection)
        );
    }

    #[test]
    fn edit_preview_clamps_scroll_to_the_last_page() {
        let directory = PrivateDir::new();
        let mut app = App::new(&directory.0.join("unused.sock"));
        let text = (0..20)
            .map(|index| format!("synthetic-line-{index:02}"))
            .collect::<Vec<_>>()
            .join("\n");
        app.dialog = super::DialogState::QueueEdit {
            draft: super::QueueEditDraft {
                session_id: "session".into(),
                message_id: "message".into(),
                expected_sequence: 1,
                text: text.clone(),
                selection: message_with_id("message").selection,
                preview_scroll: u16::MAX,
                cursor_byte: 0,
                follow_cursor: false,
                last_rendered_scroll: std::cell::Cell::new(u16::MAX),
            },
            phase: super::QueueEditPhase::ConfirmRequeue,
        };
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        terminal
            .draw(|frame| super::draw_dialog(frame, &app.dialog, None))
            .unwrap();
        let rendered = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<Vec<_>>()
            .join("");
        assert!(rendered.contains("synthetic-line-19"));
        assert!(rendered.contains("May duplicate existing work!"));
        assert!(
            matches!(&app.dialog, super::DialogState::QueueEdit { draft, .. } if draft.text == text && draft.last_rendered_scroll.get() < u16::MAX)
        );
    }

    #[test]
    fn edit_cursor_handles_multibyte_scalars_without_corrupting_draft() {
        let directory = PrivateDir::new();
        let mut app = App::new(&directory.0.join("unused.sock"));
        let text = "aé🙂z".to_owned();
        app.dialog = super::DialogState::QueueEdit {
            draft: super::QueueEditDraft {
                session_id: "session".into(),
                message_id: "message".into(),
                expected_sequence: 1,
                cursor_byte: text.len(),
                follow_cursor: true,
                last_rendered_scroll: std::cell::Cell::new(0),
                text,
                selection: message_with_id("message").selection,
                preview_scroll: 0,
            },
            phase: super::QueueEditPhase::Editing,
        };
        for key in [
            KeyCode::Left,
            KeyCode::Backspace,
            KeyCode::Char('界'),
            KeyCode::Delete,
        ] {
            app.handle_key(KeyEvent::new(key, KeyModifiers::NONE));
        }
        assert!(
            matches!(&app.dialog, super::DialogState::QueueEdit { draft, .. } if draft.text == "aé界" && draft.cursor_byte == draft.text.len())
        );
        app.handle_key(KeyEvent::new(KeyCode::Home, KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::CONTROL));
        assert!(
            matches!(&app.dialog, super::DialogState::QueueEdit { draft, .. } if draft.text == "a\né界" && draft.cursor_byte == 2)
        );
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        terminal
            .draw(|frame| super::draw_dialog(frame, &app.dialog, None))
            .unwrap();
        let rendered = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<Vec<_>>()
            .join("");
        assert!(rendered.contains("│é界"));
    }

    #[test]
    fn long_draft_keeps_cursor_visible_after_open_and_resize() {
        let directory = PrivateDir::new();
        let mut app = App::new(&directory.0.join("unused.sock"));
        let text = (0..30)
            .map(|index| format!("linha-{index:02} texto português 世界"))
            .collect::<Vec<_>>()
            .join("\n");
        app.dialog = super::DialogState::QueueEdit {
            draft: super::QueueEditDraft {
                session_id: "session".into(),
                message_id: "message".into(),
                expected_sequence: 1,
                cursor_byte: text.len(),
                text: text.clone(),
                selection: message_with_id("message").selection,
                preview_scroll: 0,
                follow_cursor: true,
                last_rendered_scroll: std::cell::Cell::new(0),
            },
            phase: super::QueueEditPhase::Editing,
        };
        for width in [80, 45] {
            let mut terminal = Terminal::new(TestBackend::new(width, 24)).unwrap();
            terminal
                .draw(|frame| super::draw_dialog(frame, &app.dialog, None))
                .unwrap();
            let rendered = terminal
                .backend()
                .buffer()
                .content()
                .iter()
                .map(|cell| cell.symbol())
                .collect::<Vec<_>>()
                .join("");
            assert!(rendered.contains("linha-29"));
            assert!(rendered.contains("│"));
        }
        app.handle_key(KeyEvent::new(KeyCode::Home, KeyModifiers::NONE));
        let mut terminal = Terminal::new(TestBackend::new(45, 24)).unwrap();
        terminal
            .draw(|frame| super::draw_dialog(frame, &app.dialog, None))
            .unwrap();
        let rendered = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<Vec<_>>()
            .join("");
        assert!(rendered.contains("│linha-00"));
        assert!(
            matches!(&app.dialog, super::DialogState::QueueEdit { draft, .. } if draft.text == text)
        );
    }

    #[test]
    fn cursor_follow_uses_wrapped_unicode_and_resumes_after_manual_scroll() {
        let directory = PrivateDir::new();
        let mut app = App::new(&directory.0.join("unused.sock"));
        let text = format!("{}pivot tail", "á世界 ".repeat(200));
        let cursor = text.find("pivot").unwrap();
        app.dialog = super::DialogState::QueueEdit {
            draft: super::QueueEditDraft {
                session_id: "session".into(),
                message_id: "message".into(),
                expected_sequence: 1,
                cursor_byte: cursor,
                text: text.clone(),
                selection: message_with_id("message").selection,
                preview_scroll: 0,
                follow_cursor: true,
                last_rendered_scroll: std::cell::Cell::new(0),
            },
            phase: super::QueueEditPhase::Editing,
        };
        for width in [80, 45] {
            let mut terminal = Terminal::new(TestBackend::new(width, 24)).unwrap();
            terminal
                .draw(|frame| super::draw_dialog(frame, &app.dialog, None))
                .unwrap();
            let rendered = terminal
                .backend()
                .buffer()
                .content()
                .iter()
                .map(|cell| cell.symbol())
                .collect::<Vec<_>>()
                .join("");
            assert!(rendered.contains("│pivot"));
        }
        app.handle_key(KeyEvent::new(KeyCode::PageUp, KeyModifiers::NONE));
        assert!(
            matches!(&app.dialog, super::DialogState::QueueEdit { draft, .. } if !draft.follow_cursor && draft.preview_scroll > 0)
        );
        app.handle_key(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE));
        let mut terminal = Terminal::new(TestBackend::new(45, 24)).unwrap();
        terminal
            .draw(|frame| super::draw_dialog(frame, &app.dialog, None))
            .unwrap();
        let rendered = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<Vec<_>>()
            .join("");
        assert!(rendered.contains("p│ivot"));
        assert!(
            matches!(&app.dialog, super::DialogState::QueueEdit { draft, .. } if draft.follow_cursor && draft.text == text)
        );
    }

    #[test]
    fn cursor_follow_does_not_reveal_protected_preview() {
        let directory = PrivateDir::new();
        let mut app = App::new(&directory.0.join("unused.sock"));
        let text = "synthetic -----BEGIN PRIVATE KEY----- hidden".to_owned();
        app.dialog = super::DialogState::QueueEdit {
            draft: super::QueueEditDraft {
                session_id: "session".into(),
                message_id: "message".into(),
                expected_sequence: 1,
                cursor_byte: text.len(),
                text,
                selection: message_with_id("message").selection,
                preview_scroll: 100,
                follow_cursor: true,
                last_rendered_scroll: std::cell::Cell::new(0),
            },
            phase: super::QueueEditPhase::Editing,
        };
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        terminal
            .draw(|frame| super::draw_dialog(frame, &app.dialog, None))
            .unwrap();
        let rendered = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<Vec<_>>()
            .join("");
        assert!(rendered.contains("[protected content hidden]"));
        assert!(!rendered.contains("-----BEGIN PRIVATE KEY-----"));
    }

    #[test]
    fn cancel_selection_changes_preserves_text_and_previous_selection() {
        let directory = PrivateDir::new();
        let mut app = App::new(&directory.0.join("unused.sock"));
        let message = message_with_id("message");
        let original = message.selection.clone();
        let text = "synthetic draft".to_owned();
        app.dialog = super::DialogState::QueueEdit {
            draft: super::QueueEditDraft {
                session_id: "session".into(),
                message_id: message.id,
                expected_sequence: 1,
                cursor_byte: text.len(),
                text: text.clone(),
                selection: original.clone(),
                preview_scroll: 0,
                follow_cursor: true,
                last_rendered_scroll: std::cell::Cell::new(0),
            },
            phase: super::QueueEditPhase::Editing,
        };
        app.handle_key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL));
        if let super::DialogState::QueueEdit { phase, .. } = &app.dialog {
            assert!(!format!("{phase:?}").contains(&original.model));
        } else {
            panic!("expected selection editor");
        }
        app.handle_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
        type_dialog_input(&mut app, "new-profile");
        press_enter(&mut app);
        app.handle_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
        type_dialog_input(&mut app, "invalid-mode");
        press_enter(&mut app);
        assert!(app.error.is_some());
        app.handle_key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL));
        assert!(app.error.is_none());
        assert!(
            matches!(&app.dialog, super::DialogState::QueueEdit { draft, phase: super::QueueEditPhase::Editing } if draft.text == text && draft.cursor_byte == text.len() && draft.selection == original)
        );
    }

    #[test]
    fn selection_editor_validates_and_preserves_all_draft_fields() {
        let directory = PrivateDir::new();
        let mut app = App::new(&directory.0.join("unused.sock"));
        let message = message_with_id("message");
        let draft = super::QueueEditDraft {
            session_id: "session".into(),
            message_id: message.id.clone(),
            expected_sequence: 5,
            text: message.text.clone(),
            selection: message.selection,
            preview_scroll: 0,
            cursor_byte: message.text.len(),
            follow_cursor: true,
            last_rendered_scroll: std::cell::Cell::new(0),
        };
        app.dialog = super::DialogState::QueueEdit {
            phase: super::QueueEditPhase::Editing,
            draft,
        };
        app.handle_key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL));
        for value in ["profile-2", "bad-mode"] {
            app.handle_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
            type_dialog_input(&mut app, value);
            press_enter(&mut app);
        }
        assert!(
            matches!(&app.dialog, super::DialogState::QueueEdit { draft, phase: super::QueueEditPhase::Selection { field: super::QueueSelectionField::Work, input, .. } } if draft.text == message.text && draft.selection.profile == "profile-2" && input.0 == "bad-mode")
        );
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE));
        assert!(
            matches!(&app.dialog, super::DialogState::QueueEdit { phase: super::QueueEditPhase::Selection { input, .. }, .. } if input.0 == "bad-mode")
        );
        for value in ["execute", "auto", "provider-2", "model-2", "variant-2"] {
            app.handle_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
            type_dialog_input(&mut app, value);
            press_enter(&mut app);
        }
        assert!(
            matches!(&app.dialog, super::DialogState::QueueEdit { draft, phase: super::QueueEditPhase::Editing } if draft.text == message.text && draft.selection.profile == "profile-2" && draft.selection.work == WorkMode::Execute && draft.selection.autonomy == Autonomy::Auto && draft.selection.provider == "provider-2" && draft.selection.model == "model-2" && draft.selection.variant == "variant-2")
        );
        press_enter(&mut app);
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        terminal
            .draw(|frame| super::draw_dialog(frame, &app.dialog, None))
            .unwrap();
        let rendered = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<Vec<_>>()
            .join("");
        assert!(rendered.contains("Selection (stored data; does not authorize execution)"));
        assert!(rendered.contains("Profile: profile-2"));
    }

    #[test]
    fn queue_dialog_debug_does_not_reveal_draft_or_input() {
        let draft = super::QueueDraft {
            text: "synthetic draft content".into(),
            ..Default::default()
        };
        let dialog = super::DialogState::QueueMessage {
            session_id: "session-1".into(),
            stage: super::QueueStage::Text,
            input: "synthetic current input".into(),
            draft: draft.clone(),
        };
        let text = format!("{dialog:?} {draft:?}");
        assert!(!text.contains("synthetic draft content"));
        assert!(!text.contains("synthetic current input"));
    }

    #[test]
    fn edit_racing_start_preserves_active_and_draft_when_refresh_fails() {
        let directory = PrivateDir::new();
        let database = directory.0.join("sessions.sqlite3");
        let mut registry = SessionRegistry::open(&database).unwrap();
        registry.create("session-1", 10).unwrap();
        let original = message_with_id("queued");
        registry.enqueue("session-1", original.clone(), 11).unwrap();
        let mut runtime = DaemonRuntime::open(&database, 20).unwrap();
        let socket = directory.0.join("daemon.sock");
        let server = IpcServer::bind(&socket).unwrap();
        let shutdown = Arc::new(AtomicBool::new(false));
        let signal = Arc::clone(&shutdown);
        let worker = thread::spawn(move || server.serve_until(&mut runtime, &signal).unwrap());
        let mut app = App::new(&socket);
        app.refresh();
        app.open_selected();
        app.begin_queue_edit();
        press_enter(&mut app);
        type_dialog_input(&mut app, " revised");
        press_enter(&mut app);
        registry.start_next("session-1", 21).unwrap();
        app.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));
        assert!(
            matches!(&app.dialog, super::DialogState::QueueEdit { draft, phase: super::QueueEditPhase::Recovery { refreshed: false } } if draft.text.ends_with(" revised"))
        );
        assert_eq!(
            registry.get("session-1").unwrap().active_message,
            Some(original)
        );
        shutdown.store(true, Ordering::Release);
        worker.join().unwrap();
        app.handle_key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE));
        assert!(app.error.is_some());
        assert!(
            matches!(&app.dialog, super::DialogState::QueueEdit { draft, phase: super::QueueEditPhase::Recovery { refreshed: false } } if draft.text.ends_with(" revised"))
        );
        app.handle_key(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE));
        assert!(matches!(
            &app.dialog,
            super::DialogState::QueueEdit {
                phase: super::QueueEditPhase::Recovery { refreshed: false },
                ..
            }
        ));
    }

    #[test]
    fn lost_edit_response_retains_draft_and_allows_explicit_requeue_after_inspection() {
        use std::io::{Read, Write};
        use std::os::unix::net::UnixListener;

        for mode in 0..3 {
            let directory = PrivateDir::new();
            let database = directory.0.join("sessions.sqlite3");
            let mut registry = SessionRegistry::open(&database).unwrap();
            registry.create("session-1", 10).unwrap();
            registry
                .enqueue("session-1", message_with_id("queued"), 11)
                .unwrap();
            drop(registry);
            let socket = directory.0.join("daemon.sock");
            let mut runtime = DaemonRuntime::open(&database, 20).unwrap();
            let server = IpcServer::bind(&socket).unwrap();
            let shutdown = Arc::new(AtomicBool::new(false));
            let signal = Arc::clone(&shutdown);
            let worker = thread::spawn(move || server.serve_until(&mut runtime, &signal).unwrap());
            let mut app = App::new(&socket);
            app.refresh();
            app.open_selected();
            app.begin_queue_edit();
            press_enter(&mut app);
            app.handle_key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL));
            for _ in 0..4 {
                press_enter(&mut app);
            }
            app.handle_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
            type_dialog_input(&mut app, "changed-model");
            press_enter(&mut app);
            press_enter(&mut app);
            type_dialog_input(&mut app, " revised");
            press_enter(&mut app);
            shutdown.store(true, Ordering::Release);
            worker.join().unwrap();

            let listener = UnixListener::bind(&socket).unwrap();
            let db_path = database.clone();
            let fake = thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                answer_operator_step(&mut stream);
                let mut header = [0; 4];
                stream.read_exact(&mut header).unwrap();
                let mut body = vec![0; u32::from_be_bytes(header) as usize];
                stream.read_exact(&mut body).unwrap();
                let request: carapana_protocol::Envelope<carapana_protocol::DaemonRequest> =
                    serde_json::from_slice(&body).unwrap();
                let carapana_protocol::DaemonRequest::EditQueuedMessage {
                    session_id,
                    message_id,
                    text,
                    selection,
                    expected_sequence,
                } = request.payload
                else {
                    panic!("unexpected request")
                };
                let mut registry = SessionRegistry::open(&db_path).unwrap();
                registry
                    .edit_queued_message(
                        &session_id,
                        &message_id,
                        &text,
                        &selection,
                        expected_sequence,
                        21,
                    )
                    .unwrap();
                if mode != 0 {
                    let payload = if mode == 1 {
                        carapana_protocol::DaemonResponse::Sessions {
                            sessions: Vec::new(),
                        }
                    } else {
                        carapana_protocol::DaemonResponse::Error {
                            code: carapana_protocol::DaemonErrorCode::StorageUnavailable,
                        }
                    };
                    let response = carapana_protocol::Envelope::new(payload);
                    let body = serde_json::to_vec(&response).unwrap();
                    stream
                        .write_all(&(body.len() as u32).to_be_bytes())
                        .unwrap();
                    stream.write_all(&body).unwrap();
                }
                drop(stream);
                listener
            });
            app.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));
            let listener = fake.join().unwrap();
            assert!(app.error.as_deref().unwrap().contains("uncertain"));
            assert!(
                matches!(&app.dialog, super::DialogState::QueueEdit { draft, phase: super::QueueEditPhase::Recovery { refreshed: false } } if draft.text.ends_with(" revised") && draft.selection.model == "changed-model")
            );
            listener.set_nonblocking(true).unwrap();
            assert_eq!(
                listener.accept().unwrap_err().kind(),
                std::io::ErrorKind::WouldBlock
            );
            drop(listener);
            fs::remove_file(&socket).unwrap();
            let mut registry = SessionRegistry::open(&database).unwrap();
            registry.start_next("session-1", 22).unwrap();
            let mut runtime = DaemonRuntime::open(&database, 23).unwrap();
            let server = IpcServer::bind(&socket).unwrap();
            let shutdown = Arc::new(AtomicBool::new(false));
            let signal = Arc::clone(&shutdown);
            let worker = thread::spawn(move || server.serve_until(&mut runtime, &signal).unwrap());
            app.handle_key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE));
            press_enter(&mut app);
            app.handle_key(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE));
            assert!(matches!(
                &app.dialog,
                super::DialogState::QueueEdit {
                    phase: super::QueueEditPhase::ConfirmRequeue,
                    ..
                }
            ));
            app.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));
            let state = registry.get("session-1").unwrap();
            assert!(state.active_message.unwrap().text.ends_with(" revised"));
            assert_eq!(state.queued_messages.len(), 1);
            assert!(state.queued_messages[0].text.ends_with(" revised"));
            let mut expected_selection = message_with_id("queued").selection;
            expected_selection.model = "changed-model".into();
            assert_eq!(state.queued_messages[0].selection, expected_selection);
            shutdown.store(true, Ordering::Release);
            worker.join().unwrap();
        }
    }

    #[test]
    fn queue_composer_requires_confirmation_before_discard() {
        let directory = PrivateDir::new();
        let mut app = App::new(&directory.0.join("unused.sock"));
        let draft = super::QueueDraft {
            text: "synthetic draft".into(),
            profile: "profile".into(),
            ..Default::default()
        };
        for stage in [super::QueueStage::Model, super::QueueStage::Confirm] {
            app.dialog = super::DialogState::QueueMessage {
                session_id: "session-1".into(),
                stage,
                input: "partial field".into(),
                draft: draft.clone(),
            };
            let cancel = if stage == super::QueueStage::Confirm {
                KeyCode::Char('n')
            } else {
                KeyCode::Esc
            };
            app.handle_key(KeyEvent::new(cancel, KeyModifiers::NONE));
            assert!(
                matches!(&app.dialog, super::DialogState::ConfirmQueueDraftDiscard { stage: saved, input, draft: retained, .. } if *saved == stage && input == "partial field" && retained == &draft)
            );
            assert!(!format!("{:?}", app.dialog).contains("synthetic draft"));
            app.handle_key(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE));
            assert!(
                matches!(&app.dialog, super::DialogState::QueueMessage { stage: saved, input, draft: retained, .. } if *saved == stage && input == "partial field" && retained == &draft)
            );
            app.handle_key(KeyEvent::new(cancel, KeyModifiers::NONE));
            app.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));
            assert!(matches!(app.dialog, super::DialogState::None));
        }
    }

    #[test]
    fn uncertain_create_requires_session_inspection() {
        use std::io::{Read, Write};
        use std::os::unix::net::UnixListener;

        for kind in 0..4 {
            let directory = PrivateDir::new();
            let database = directory.0.join("sessions.sqlite3");
            drop(SessionRegistry::open(&database).unwrap());
            let socket = directory.0.join("daemon.sock");
            let listener = UnixListener::bind(&socket).unwrap();
            let db_path = database.clone();
            let fake = thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                answer_operator_step(&mut stream);
                let mut header = [0; 4];
                stream.read_exact(&mut header).unwrap();
                let mut body = vec![0; u32::from_be_bytes(header) as usize];
                stream.read_exact(&mut body).unwrap();
                let request: carapana_protocol::Envelope<carapana_protocol::DaemonRequest> =
                    serde_json::from_slice(&body).unwrap();
                assert!(matches!(
                    request.payload,
                    carapana_protocol::DaemonRequest::CreateSession { .. }
                ));
                SessionRegistry::open(&db_path)
                    .unwrap()
                    .create("committed", 10)
                    .unwrap();
                let response = match kind {
                    0 => None,
                    1 => Some(carapana_protocol::DaemonResponse::Sessions {
                        sessions: Vec::new(),
                    }),
                    2 => Some(carapana_protocol::DaemonResponse::SessionCreated {
                        session_id: String::new(),
                    }),
                    _ => Some(carapana_protocol::DaemonResponse::Error {
                        code: carapana_protocol::DaemonErrorCode::StorageUnavailable,
                    }),
                };
                if let Some(response) = response {
                    let body =
                        serde_json::to_vec(&carapana_protocol::Envelope::new(response)).unwrap();
                    stream
                        .write_all(&(body.len() as u32).to_be_bytes())
                        .unwrap();
                    stream.write_all(&body).unwrap();
                }
                drop(stream);
                listener
            });
            let mut app = App::new(&socket);
            app.submit_create_workspace("/synthetic-private-path".into());
            let listener = fake.join().unwrap();
            app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
            app.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));
            assert!(
                matches!(&app.dialog, super::DialogState::CreateUncertain { input, phase: super::CreateUncertainPhase::Refresh } if input == "/synthetic-private-path")
            );
            assert!(
                !app.error
                    .as_deref()
                    .unwrap()
                    .contains("synthetic-private-path")
            );
            listener.set_nonblocking(true).unwrap();
            assert_eq!(
                listener.accept().unwrap_err().kind(),
                std::io::ErrorKind::WouldBlock
            );
            drop(listener);
            fs::remove_file(&socket).unwrap();
            app.handle_key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE));
            app.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));
            assert!(
                matches!(&app.dialog, super::DialogState::CreateUncertain { input, phase: super::CreateUncertainPhase::Refresh } if input == "/synthetic-private-path")
            );
            let mut runtime = DaemonRuntime::open(&database, 20).unwrap();
            let server = IpcServer::bind(&socket).unwrap();
            let shutdown = Arc::new(AtomicBool::new(false));
            let signal = Arc::clone(&shutdown);
            let worker = thread::spawn(move || server.serve_until(&mut runtime, &signal).unwrap());
            app.handle_key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE));
            assert!(matches!(
                &app.dialog,
                super::DialogState::CreateUncertain {
                    phase: super::CreateUncertainPhase::Inspect,
                    ..
                }
            ));
            assert!(
                app.sessions
                    .iter()
                    .any(|session| session.session_id == "committed")
            );
            app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
            assert!(matches!(
                &app.dialog,
                super::DialogState::CreateUncertain {
                    phase: super::CreateUncertainPhase::ConfirmRetry,
                    ..
                }
            ));
            app.handle_key(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE));
            assert!(
                matches!(&app.dialog, super::DialogState::CreateUncertain { input, phase: super::CreateUncertainPhase::Refresh } if input == "/synthetic-private-path")
            );
            shutdown.store(true, Ordering::Release);
            worker.join().unwrap();
        }
    }

    #[test]
    fn uncertain_enqueue_discard_requires_confirmation() {
        let directory = PrivateDir::new();
        let mut app = App::new(&directory.0.join("unused.sock"));
        let draft = super::QueueDraft {
            text: "synthetic intent".into(),
            ..Default::default()
        };
        app.dialog = super::DialogState::QueueMessage {
            session_id: "session-1".into(),
            stage: super::QueueStage::Uncertain,
            input: String::new(),
            draft: draft.clone(),
        };
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(
            matches!(&app.dialog, super::DialogState::QueueMessage { stage: super::QueueStage::ConfirmUncertainDiscard, draft: retained, .. } if retained == &draft)
        );
        app.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));
        assert!(matches!(app.dialog, super::DialogState::None));
    }

    #[test]
    fn uncertain_enqueue_requires_refresh_and_inspection() {
        use std::io::{Read, Write};
        use std::os::unix::net::UnixListener;

        for response_kind in 0..5 {
            let directory = PrivateDir::new();
            let database = directory.0.join("sessions.sqlite3");
            let mut registry = SessionRegistry::open(&database).unwrap();
            registry.create("session-1", 10).unwrap();
            drop(registry);
            let socket = directory.0.join("daemon.sock");
            let mut runtime = DaemonRuntime::open(&database, 20).unwrap();
            let server = IpcServer::bind(&socket).unwrap();
            let shutdown = Arc::new(AtomicBool::new(false));
            let signal = Arc::clone(&shutdown);
            let worker = thread::spawn(move || server.serve_until(&mut runtime, &signal).unwrap());
            let mut app = App::new(&socket);
            app.refresh();
            app.open_selected();
            shutdown.store(true, Ordering::Release);
            worker.join().unwrap();
            if socket.exists() {
                fs::remove_file(&socket).unwrap();
            }
            let listener = UnixListener::bind(&socket).unwrap();
            let db_path = database.clone();
            let fake = thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                answer_operator_step(&mut stream);
                let mut header = [0; 4];
                stream.read_exact(&mut header).unwrap();
                let mut body = vec![0; u32::from_be_bytes(header) as usize];
                stream.read_exact(&mut body).unwrap();
                let request: carapana_protocol::Envelope<carapana_protocol::DaemonRequest> =
                    serde_json::from_slice(&body).unwrap();
                let carapana_protocol::DaemonRequest::EnqueueMessage {
                    session_id,
                    text,
                    selection,
                    ..
                } = request.payload
                else {
                    panic!("unexpected request")
                };
                let mut message = message_with_id("committed");
                message.text = text;
                message.selection = selection;
                SessionRegistry::open(&db_path)
                    .unwrap()
                    .enqueue(&session_id, message, 21)
                    .unwrap();
                let response = match response_kind {
                    0 => None,
                    1 => Some(carapana_protocol::DaemonResponse::Sessions {
                        sessions: Vec::new(),
                    }),
                    2 => Some(carapana_protocol::DaemonResponse::MessageQueued {
                        session_id: "other".into(),
                        message_id: "committed".into(),
                    }),
                    3 => Some(carapana_protocol::DaemonResponse::MessageQueued {
                        session_id,
                        message_id: String::new(),
                    }),
                    _ => Some(carapana_protocol::DaemonResponse::Error {
                        code: carapana_protocol::DaemonErrorCode::StorageUnavailable,
                    }),
                };
                if let Some(response) = response {
                    let body =
                        serde_json::to_vec(&carapana_protocol::Envelope::new(response)).unwrap();
                    stream
                        .write_all(&(body.len() as u32).to_be_bytes())
                        .unwrap();
                    stream.write_all(&body).unwrap();
                }
                drop(stream);
                listener
            });
            let selection = message_with_id("x").selection;
            let draft = super::QueueDraft {
                text: "synthetic draft".into(),
                profile: selection.profile,
                work: Some(selection.work),
                autonomy: Some(selection.autonomy),
                provider: selection.provider,
                model: selection.model,
                variant: selection.variant,
            };
            app.submit_queue_message("session-1".into(), draft.clone());
            let listener = fake.join().unwrap();
            app.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));
            assert!(
                matches!(&app.dialog, super::DialogState::QueueMessage { stage: super::QueueStage::Uncertain, draft: retained, .. } if retained == &draft)
            );
            app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
            assert!(
                matches!(&app.dialog, super::DialogState::QueueMessage { stage: super::QueueStage::ConfirmUncertainDiscard, draft: retained, .. } if retained == &draft)
            );
            app.handle_key(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE));
            assert!(
                matches!(&app.dialog, super::DialogState::QueueMessage { stage: super::QueueStage::Uncertain, draft: retained, .. } if retained == &draft)
            );
            listener.set_nonblocking(true).unwrap();
            assert_eq!(
                listener.accept().unwrap_err().kind(),
                std::io::ErrorKind::WouldBlock
            );
            drop(listener);
            fs::remove_file(&socket).unwrap();
            let mut runtime = DaemonRuntime::open(&database, 22).unwrap();
            let server = IpcServer::bind(&socket).unwrap();
            let shutdown = Arc::new(AtomicBool::new(false));
            let signal = Arc::clone(&shutdown);
            let worker = thread::spawn(move || server.serve_until(&mut runtime, &signal).unwrap());
            app.handle_key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE));
            assert!(
                matches!(&app.dialog, super::DialogState::QueueMessage { stage: super::QueueStage::Inspect, draft: retained, .. } if retained == &draft)
            );
            assert_eq!(
                app.detail.as_ref().unwrap().queued_messages[0].id,
                "committed"
            );
            app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
            assert!(
                matches!(&app.dialog, super::DialogState::QueueMessage { stage: super::QueueStage::ConfirmRetry, draft: retained, .. } if retained == &draft)
            );
            app.handle_key(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE));
            assert_eq!(
                SessionRegistry::open(&database)
                    .unwrap()
                    .get("session-1")
                    .unwrap()
                    .queued_messages
                    .len(),
                1
            );
            shutdown.store(true, Ordering::Release);
            worker.join().unwrap();
        }
    }

    #[test]
    fn uncertain_requeue_retains_draft_and_never_retries() {
        use std::io::{Read, Write};
        use std::os::unix::net::UnixListener;

        for mode in 0..3 {
            let directory = PrivateDir::new();
            let database = directory.0.join("sessions.sqlite3");
            let mut registry = SessionRegistry::open(&database).unwrap();
            registry.create("session-1", 10).unwrap();
            registry
                .enqueue("session-1", message_with_id("active"), 11)
                .unwrap();
            registry.start_next("session-1", 12).unwrap();
            drop(registry);
            let socket = directory.0.join("daemon.sock");
            let listener = UnixListener::bind(&socket).unwrap();
            let db_path = database.clone();
            let fake = thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                answer_operator_step(&mut stream);
                let mut header = [0; 4];
                stream.read_exact(&mut header).unwrap();
                let mut body = vec![0; u32::from_be_bytes(header) as usize];
                stream.read_exact(&mut body).unwrap();
                let request: carapana_protocol::Envelope<carapana_protocol::DaemonRequest> =
                    serde_json::from_slice(&body).unwrap();
                let carapana_protocol::DaemonRequest::EnqueueMessage {
                    session_id,
                    text,
                    selection,
                    ..
                } = request.payload
                else {
                    panic!("unexpected request")
                };
                let mut message = message_with_id("new-message");
                message.text = text;
                message.selection = selection;
                let mut registry = SessionRegistry::open(&db_path).unwrap();
                registry.enqueue(&session_id, message, 13).unwrap();
                if mode != 0 {
                    let payload = if mode == 1 {
                        carapana_protocol::DaemonResponse::Sessions {
                            sessions: Vec::new(),
                        }
                    } else {
                        carapana_protocol::DaemonResponse::Error {
                            code: carapana_protocol::DaemonErrorCode::StorageUnavailable,
                        }
                    };
                    let response = carapana_protocol::Envelope::new(payload);
                    let body = serde_json::to_vec(&response).unwrap();
                    stream
                        .write_all(&(body.len() as u32).to_be_bytes())
                        .unwrap();
                    stream.write_all(&body).unwrap();
                }
                drop(stream);
                listener
            });
            let original = message_with_id("active");
            let mut edited_selection = original.selection.clone();
            edited_selection.model = "changed-model".into();
            let draft = super::QueueEditDraft {
                session_id: "session-1".into(),
                message_id: original.id.clone(),
                expected_sequence: 1,
                text: "synthetic draft".into(),
                selection: edited_selection.clone(),
                preview_scroll: 0,
                cursor_byte: 0,
                follow_cursor: true,
                last_rendered_scroll: std::cell::Cell::new(0),
            };
            let mut app = App::new(&socket);
            app.requeue_edited_draft(draft);
            let listener = fake.join().unwrap();
            assert!(
                matches!(&app.dialog, super::DialogState::QueueEdit { draft, phase: super::QueueEditPhase::Recovery { refreshed: false } } if draft.text == "synthetic draft" && draft.selection == edited_selection)
            );
            assert!(app.error.as_deref().unwrap().contains("uncertain"));
            listener.set_nonblocking(true).unwrap();
            assert_eq!(
                listener.accept().unwrap_err().kind(),
                std::io::ErrorKind::WouldBlock
            );
            drop(listener);
            fs::remove_file(&socket).unwrap();
            let mut runtime = DaemonRuntime::open(&database, 20).unwrap();
            let server = IpcServer::bind(&socket).unwrap();
            let shutdown = Arc::new(AtomicBool::new(false));
            let signal = Arc::clone(&shutdown);
            let worker = thread::spawn(move || server.serve_until(&mut runtime, &signal).unwrap());
            app.refresh();
            app.open_selected();
            app.handle_key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE));
            assert!(
                matches!(&app.dialog, super::DialogState::QueueEdit { draft, phase: super::QueueEditPhase::Inspect } if draft.text == "synthetic draft")
            );
            let snapshot = app.detail.as_ref().unwrap();
            assert_eq!(snapshot.active_message.as_ref().unwrap().id, "active");
            assert_eq!(snapshot.queued_messages.len(), 1);
            assert_eq!(snapshot.queued_messages[0].id, "new-message");
            assert_eq!(snapshot.queued_messages[0].selection, edited_selection);
            shutdown.store(true, Ordering::Release);
            worker.join().unwrap();
        }
    }

    #[test]
    fn queue_move_confirmation_preserves_active_work_and_rejects_stale_snapshot() {
        let directory = PrivateDir::new();
        let database = directory.0.join("sessions.sqlite3");
        let mut registry = SessionRegistry::open(&database).unwrap();
        registry.create("session-1", 10).unwrap();
        registry
            .enqueue("session-1", message_with_id("active"), 11)
            .unwrap();
        registry.start_next("session-1", 12).unwrap();
        registry
            .enqueue("session-1", message_with_id("first"), 13)
            .unwrap();
        registry
            .enqueue("session-1", message_with_id("second"), 14)
            .unwrap();
        drop(registry);
        let mut runtime = DaemonRuntime::open(&database, 20).unwrap();
        let socket = directory.0.join("daemon.sock");
        let server = IpcServer::bind(&socket).unwrap();
        let shutdown = Arc::new(AtomicBool::new(false));
        let signal = Arc::clone(&shutdown);
        let worker = thread::spawn(move || server.serve_until(&mut runtime, &signal).unwrap());
        let mut app = App::new(&socket);
        app.refresh();
        app.open_selected();
        app.begin_queue_move();
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE));
        let mut registry = SessionRegistry::open(&database).unwrap();
        assert_eq!(
            registry.get("session-1").unwrap().queued_messages[0].id,
            "first"
        );
        app.begin_queue_move();
        app.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));
        let state = registry.get("session-1").unwrap();
        assert_eq!(state.active_message.unwrap().id, "active");
        assert_eq!(state.queued_messages[0].id, "second");
        assert_eq!(state.queued_messages[1].id, "first");
        app.begin_queue_move();
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        registry
            .enqueue("session-1", message_with_id("later"), state.updated_at_ms)
            .unwrap();
        app.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));
        assert!(app.queue_mutation_requires_refresh);
        assert_eq!(app.pause_reason, super::PauseReasonView::Stale);
        app.begin_queue_move();
        assert_eq!(app.dialog, super::DialogState::None);
        app.begin_queue_removal();
        assert_eq!(app.dialog, super::DialogState::None);
        let state = registry.get("session-1").unwrap();
        assert_eq!(
            state
                .queued_messages
                .iter()
                .map(|message| message.id.as_str())
                .collect::<Vec<_>>(),
            ["second", "first", "later"]
        );
        shutdown.store(true, Ordering::Release);
        worker.join().unwrap();
    }

    #[test]
    fn lost_removal_response_requires_refresh_without_retry() {
        check_removal_uncertain_response(false);
    }

    #[test]
    fn typed_removal_error_requires_refresh_without_retry() {
        check_removal_uncertain_response(true);
    }

    fn check_removal_uncertain_response(typed_error: bool) {
        use std::io::{Read, Write};
        use std::os::unix::net::UnixListener;

        let directory = PrivateDir::new();
        let database = directory.0.join("sessions.sqlite3");
        let mut registry = SessionRegistry::open(&database).unwrap();
        registry.create("session-1", 10).unwrap();
        registry
            .enqueue("session-1", message_with_id("queued"), 11)
            .unwrap();
        drop(registry);
        let socket = directory.0.join("daemon.sock");
        let mut runtime = DaemonRuntime::open(&database, 20).unwrap();
        let server = IpcServer::bind(&socket).unwrap();
        let shutdown = Arc::new(AtomicBool::new(false));
        let signal = Arc::clone(&shutdown);
        let worker = thread::spawn(move || server.serve_until(&mut runtime, &signal).unwrap());
        let mut app = App::new(&socket);
        app.refresh();
        app.open_selected();
        app.begin_queue_removal();
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        shutdown.store(true, Ordering::Release);
        worker.join().unwrap();

        let listener = UnixListener::bind(&socket).unwrap();
        let db_path = database.clone();
        let fake = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            answer_operator_step(&mut stream);
            let mut header = [0; 4];
            stream.read_exact(&mut header).unwrap();
            let mut body = vec![0; u32::from_be_bytes(header) as usize];
            stream.read_exact(&mut body).unwrap();
            let request: carapana_protocol::Envelope<carapana_protocol::DaemonRequest> =
                serde_json::from_slice(&body).unwrap();
            let carapana_protocol::DaemonRequest::RemoveQueuedMessage {
                session_id,
                message_id,
                expected_sequence,
            } = request.payload
            else {
                panic!("unexpected request")
            };
            let mut registry = SessionRegistry::open(&db_path).unwrap();
            registry
                .remove_queued_message(&session_id, &message_id, expected_sequence, 21)
                .unwrap();
            if typed_error {
                let response =
                    carapana_protocol::Envelope::new(carapana_protocol::DaemonResponse::Error {
                        code: carapana_protocol::DaemonErrorCode::StorageUnavailable,
                    });
                let body = serde_json::to_vec(&response).unwrap();
                stream
                    .write_all(&(body.len() as u32).to_be_bytes())
                    .unwrap();
                stream.write_all(&body).unwrap();
            }
            drop(stream);
            listener
        });
        app.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));
        let listener = fake.join().unwrap();
        assert!(app.error.as_deref().unwrap().contains("uncertain"));
        assert!(app.queue_mutation_requires_refresh);
        assert_eq!(app.pause_reason, super::PauseReasonView::Stale);
        app.begin_queue_removal();
        assert_eq!(app.dialog, super::DialogState::None);
        listener.set_nonblocking(true).unwrap();
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
        drop(listener);
        fs::remove_file(&socket).unwrap();

        let mut runtime = DaemonRuntime::open(&database, 22).unwrap();
        let server = IpcServer::bind(&socket).unwrap();
        let shutdown = Arc::new(AtomicBool::new(false));
        let signal = Arc::clone(&shutdown);
        let worker = thread::spawn(move || server.serve_until(&mut runtime, &signal).unwrap());
        app.refresh_detail();
        assert!(!app.queue_mutation_requires_refresh);
        let snapshot = app.detail.as_ref().unwrap();
        assert!(snapshot.queued_messages.is_empty());
        assert!(snapshot.active_message.is_none());
        let registry = SessionRegistry::open(&database).unwrap();
        assert_eq!(
            registry.get("session-1").unwrap().event_sequence,
            snapshot.event_sequence
        );
        shutdown.store(true, Ordering::Release);
        worker.join().unwrap();
    }

    #[test]
    fn lost_move_response_requires_refresh_without_retry() {
        check_move_uncertain_response(false);
    }

    #[test]
    fn typed_move_error_requires_refresh_without_retry() {
        check_move_uncertain_response(true);
    }

    fn check_move_uncertain_response(typed_error: bool) {
        use std::io::{Read, Write};
        use std::os::unix::net::UnixListener;

        let directory = PrivateDir::new();
        let database = directory.0.join("sessions.sqlite3");
        let mut registry = SessionRegistry::open(&database).unwrap();
        registry.create("session-1", 10).unwrap();
        registry
            .enqueue("session-1", message_with_id("first"), 11)
            .unwrap();
        let initial = registry
            .enqueue("session-1", message_with_id("second"), 12)
            .unwrap();
        drop(registry);
        let socket = directory.0.join("daemon.sock");
        let mut runtime = DaemonRuntime::open(&database, 20).unwrap();
        let server = IpcServer::bind(&socket).unwrap();
        let shutdown = Arc::new(AtomicBool::new(false));
        let signal = Arc::clone(&shutdown);
        let worker = thread::spawn(move || server.serve_until(&mut runtime, &signal).unwrap());
        let mut app = App::new(&socket);
        app.refresh();
        app.open_selected();
        app.begin_queue_move();
        app.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
        shutdown.store(true, Ordering::Release);
        worker.join().unwrap();

        let listener = UnixListener::bind(&socket).unwrap();
        let db_path = database.clone();
        let fake = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            answer_operator_step(&mut stream);
            let mut header = [0; 4];
            stream.read_exact(&mut header).unwrap();
            let mut body = vec![0; u32::from_be_bytes(header) as usize];
            stream.read_exact(&mut body).unwrap();
            let request: carapana_protocol::Envelope<carapana_protocol::DaemonRequest> =
                serde_json::from_slice(&body).unwrap();
            let carapana_protocol::DaemonRequest::MoveQueuedMessage {
                session_id,
                message_id,
                before_message_id,
                expected_sequence,
            } = request.payload
            else {
                panic!("unexpected request")
            };
            let mut registry = SessionRegistry::open(&db_path).unwrap();
            registry
                .move_queued_message(
                    &session_id,
                    &message_id,
                    before_message_id.as_deref(),
                    expected_sequence,
                    21,
                )
                .unwrap();
            if typed_error {
                let response =
                    carapana_protocol::Envelope::new(carapana_protocol::DaemonResponse::Error {
                        code: carapana_protocol::DaemonErrorCode::StorageUnavailable,
                    });
                let body = serde_json::to_vec(&response).unwrap();
                stream
                    .write_all(&(body.len() as u32).to_be_bytes())
                    .unwrap();
                stream.write_all(&body).unwrap();
            }
            drop(stream);
            listener
        });
        app.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));
        let listener = fake.join().unwrap();
        assert!(app.error.as_deref().unwrap().contains("uncertain"));
        assert!(app.queue_mutation_requires_refresh);
        assert_eq!(app.pause_reason, super::PauseReasonView::Stale);
        app.begin_queue_move();
        assert_eq!(app.dialog, super::DialogState::None);
        app.begin_queue_removal();
        assert_eq!(app.dialog, super::DialogState::None);
        listener.set_nonblocking(true).unwrap();
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
        drop(listener);
        fs::remove_file(&socket).unwrap();

        let mut runtime = DaemonRuntime::open(&database, 22).unwrap();
        let server = IpcServer::bind(&socket).unwrap();
        let shutdown = Arc::new(AtomicBool::new(false));
        let signal = Arc::clone(&shutdown);
        let worker = thread::spawn(move || server.serve_until(&mut runtime, &signal).unwrap());
        app.refresh_detail();
        assert!(!app.queue_mutation_requires_refresh);
        let snapshot = app.detail.as_ref().unwrap();
        assert_eq!(snapshot.event_sequence, initial.event_sequence + 1);
        assert_eq!(snapshot.queued_messages[0].id, "second");
        assert_eq!(snapshot.queued_messages[1].id, "first");
        assert!(snapshot.active_message.is_none());
        shutdown.store(true, Ordering::Release);
        worker.join().unwrap();
    }

    #[test]
    fn refresh_keeps_selected_session_when_a_newer_session_appears() {
        let directory = PrivateDir::new();
        let database = directory.0.join("sessions.sqlite3");
        let mut registry = SessionRegistry::open(&database).unwrap();
        registry.create("selected", 10).unwrap();
        drop(registry);
        let mut runtime = DaemonRuntime::open(&database, 20).unwrap();
        let socket = directory.0.join("daemon.sock");
        let server = IpcServer::bind(&socket).unwrap();
        let shutdown = Arc::new(AtomicBool::new(false));
        let server_shutdown = Arc::clone(&shutdown);
        let worker =
            thread::spawn(move || server.serve_until(&mut runtime, &server_shutdown).unwrap());
        let mut app = App::new(&socket);
        app.refresh();
        assert_eq!(app.sessions[app.selected.unwrap()].session_id, "selected");
        SessionRegistry::open(&database)
            .unwrap()
            .create("newer", 30)
            .unwrap();
        app.refresh();
        assert_eq!(app.sessions[0].session_id, "newer");
        assert_eq!(app.sessions[app.selected.unwrap()].session_id, "selected");
        app.open_selected();
        assert_eq!(app.detail.as_ref().unwrap().session_id, "selected");
        app.detail = None;
        app.sessions[app.selected.unwrap()].session_id = "no-longer-present".into();
        app.refresh();
        assert_eq!(app.selected, None);
        app.open_selected();
        assert!(app.detail.is_none());
        app.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        assert_eq!(app.selected, Some(0));
        shutdown.store(true, Ordering::Release);
        worker.join().unwrap();
    }

    #[test]
    fn pause_reason_rejects_stale_state_and_marks_legacy_failure_unavailable() {
        use carapana_protocol::{DaemonResponse, Envelope, Outcome};
        for (sequence, reason) in [(0, None), (4, Some(Outcome::Success))] {
            assert_eq!(
                super::pause_reason_view(
                    sequence,
                    Ok(Envelope::new(DaemonResponse::PauseReason {
                        event_sequence: sequence,
                        reason,
                    }))
                ),
                super::PauseReasonView::Unavailable
            );
        }
        assert_eq!(
            super::pause_reason_view(
                4,
                Ok(Envelope::new(DaemonResponse::PauseReason {
                    event_sequence: 5,
                    reason: Some(Outcome::Failure),
                }))
            ),
            super::PauseReasonView::Stale
        );
        assert_eq!(
            super::pause_reason_view(4, Err(carapana_daemon::IpcError::InvalidFrame)),
            super::PauseReasonView::Unavailable
        );
        assert_eq!(
            super::pause_reason_view(
                4,
                Ok(Envelope::new(DaemonResponse::PauseReason {
                    event_sequence: 4,
                    reason: None,
                }))
            ),
            super::PauseReasonView::Current(None)
        );
    }

    #[test]
    fn tui_render_escapes_controls_without_changing_internal_values_or_styles() {
        use ratatui::{
            style::{Color, Style},
            text::{Line, Span},
        };
        let original = "ação\u{1b}[31m\u{202e}name";
        let style = Style::default().fg(Color::Red);
        let mut lines = vec![Line::from(Span::styled(original.to_owned(), style))];
        super::sanitize_tui_lines(&mut lines);
        assert_eq!(lines[0].spans[0].content, "ação\\u{1b}[31m\\u{202e}name");
        assert_eq!(lines[0].spans[0].style, style);

        let directory = PrivateDir::new();
        let mut app = App::new(&directory.0.join("missing.sock"));
        app.error = Some(original.into());
        let mut terminal = Terminal::new(TestBackend::new(100, 20)).unwrap();
        terminal.draw(|frame| super::draw(frame, &app)).unwrap();
        assert_eq!(app.error.as_deref(), Some(original));
        let buffer = terminal.backend().buffer();
        for cell in &buffer.content {
            assert!(!cell.symbol().contains('\u{1b}'));
            assert!(!cell.symbol().contains('\u{202e}'));
        }
    }

    #[test]
    fn recovery_rejects_mismatched_targets_and_lost_responses() {
        use carapana_protocol::{DaemonRequest, DaemonResponse, Envelope};
        use std::io::{Read, Write};
        use std::os::unix::net::UnixListener;

        for (operation, lost) in [
            ("ack", false),
            ("ack", true),
            ("resume", false),
            ("resume", true),
        ] {
            let directory = PrivateDir::new();
            let socket = directory.0.join("daemon.sock");
            let listener = UnixListener::bind(&socket).unwrap();
            let server = thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                answer_operator_step(&mut stream);
                let mut header = [0; 4];
                stream.read_exact(&mut header).unwrap();
                let mut body = vec![0; u32::from_be_bytes(header) as usize];
                stream.read_exact(&mut body).unwrap();
                let request: carapana_protocol::Envelope<carapana_protocol::DaemonRequest> =
                    serde_json::from_slice(&body).unwrap();
                if operation == "ack" {
                    assert!(matches!(
                        request.payload,
                        DaemonRequest::AcknowledgeRecoveryPath { .. }
                    ));
                } else {
                    assert!(matches!(
                        request.payload,
                        DaemonRequest::ResumeRecovered { .. }
                    ));
                }
                if !lost {
                    let response = if operation == "ack" {
                        DaemonResponse::RecoveryPathAcknowledged {
                            path: "synthetic-unrelated-path".into(),
                            status: carapana_protocol::WorkspaceFileReviewStatus::Changed,
                        }
                    } else {
                        DaemonResponse::RecoveryResumed {
                            session_id: "synthetic-unrelated-session".into(),
                        }
                    };
                    let body = serde_json::to_vec(&Envelope::new(response)).unwrap();
                    stream
                        .write_all(&(body.len() as u32).to_be_bytes())
                        .unwrap();
                    stream.write_all(&body).unwrap();
                }
                drop(listener);
            });
            let mut app = App::new(&socket);
            app.workspace_review = Some(carapana_protocol::WorkspaceFileReview { files: vec![] });
            app.dialog = if operation == "ack" {
                super::DialogState::AcknowledgePath {
                    session_id: "session-1".into(),
                    path: "source.txt".into(),
                    status: carapana_protocol::WorkspaceFileReviewStatus::Changed,
                }
            } else {
                super::DialogState::ConfirmResume {
                    session_id: "session-1".into(),
                }
            };
            app.confirm_recovery_dialog();
            server.join().unwrap();
            let error = app.error.as_deref().unwrap();
            assert!(error.contains("outcome may be uncertain"));
            assert!(error.contains("refresh and inspect"));
            assert!(!error.contains("synthetic-unrelated"));
            assert!(app.workspace_review.is_some());
        }
    }

    #[test]
    fn lost_lifecycle_response_after_commit_requires_reconciliation() {
        use std::io::{Read, Write};
        use std::os::unix::net::{UnixListener, UnixStream};

        for wake in [false, true] {
            let directory = PrivateDir::new();
            let database = directory.0.join("sessions.sqlite3");
            let mut registry = SessionRegistry::open(&database).unwrap();
            registry.create("session-1", 10).unwrap();
            if wake {
                registry.hibernate("session-1", 11).unwrap();
            }
            drop(registry);
            let daemon_socket = directory.0.join("daemon.sock");
            let proxy_socket = directory.0.join("proxy.sock");
            let mut runtime = DaemonRuntime::open(&database, 20).unwrap();
            let server = IpcServer::bind(&daemon_socket).unwrap();
            let shutdown = Arc::new(AtomicBool::new(false));
            let signal = Arc::clone(&shutdown);
            let worker = thread::spawn(move || server.serve_until(&mut runtime, &signal).unwrap());
            let mut app = App::new(&daemon_socket);
            app.refresh();
            app.open_selected();
            assert!(app.error.is_none());

            let proxy = UnixListener::bind(&proxy_socket).unwrap();
            let upstream_path = daemon_socket.clone();
            let forwarder = thread::spawn(move || {
                let (mut client, _) = proxy.accept().unwrap();
                let mut upstream = UnixStream::connect(upstream_path).unwrap();
                forward_operator_step(&mut client, &mut upstream);
                let mut header = [0; 4];
                client.read_exact(&mut header).unwrap();
                let mut request = vec![0; u32::from_be_bytes(header) as usize];
                client.read_exact(&mut request).unwrap();
                upstream.write_all(&header).unwrap();
                upstream.write_all(&request).unwrap();
                upstream.read_exact(&mut header).unwrap();
                let mut response = vec![0; u32::from_be_bytes(header) as usize];
                upstream.read_exact(&mut response).unwrap();
                let response: carapana_protocol::Envelope<carapana_protocol::DaemonResponse> =
                    serde_json::from_slice(&response).unwrap();
                if wake {
                    assert!(matches!(
                        response.payload,
                        carapana_protocol::DaemonResponse::SessionWoken { .. }
                    ));
                } else {
                    assert!(matches!(
                        response.payload,
                        carapana_protocol::DaemonResponse::SessionHibernated { .. }
                    ));
                }
                drop(client);
                proxy
            });
            app.socket_path = proxy_socket;
            if wake {
                app.wake_selected();
            } else {
                app.hibernate_selected();
            }
            let proxy = forwarder.join().unwrap();
            assert!(
                app.error
                    .as_deref()
                    .unwrap()
                    .contains("outcome may be uncertain")
            );
            assert!(app.lifecycle_requires_refresh.contains_key("session-1"));
            let persisted = SessionRegistry::open(&database)
                .unwrap()
                .get("session-1")
                .unwrap();
            assert_eq!(
                persisted.status,
                if wake {
                    carapana_storage::StoredSessionStatus::Paused
                } else {
                    carapana_storage::StoredSessionStatus::Hibernated
                }
            );
            if wake {
                app.wake_selected();
            } else {
                app.hibernate_selected();
            }
            proxy.set_nonblocking(true).unwrap();
            assert_eq!(
                proxy.accept().unwrap_err().kind(),
                std::io::ErrorKind::WouldBlock
            );
            assert_eq!(
                SessionRegistry::open(&database)
                    .unwrap()
                    .get("session-1")
                    .unwrap()
                    .event_sequence,
                persisted.event_sequence
            );
            app.socket_path = daemon_socket;
            app.refresh_detail();
            assert!(app.error.is_none());
            assert!(!app.lifecycle_requires_refresh.contains_key("session-1"));
            assert_eq!(
                app.detail.as_ref().unwrap().status,
                if wake {
                    SessionStatus::Paused
                } else {
                    SessionStatus::Hibernated
                }
            );
            shutdown.store(true, Ordering::Release);
            worker.join().unwrap();
        }
    }

    #[test]
    fn lost_recovery_response_after_commit_requires_reconciliation() {
        use std::io::{Read, Write};
        use std::os::unix::net::{UnixListener, UnixStream};

        for acknowledge in [true, false] {
            let directory = PrivateDir::new();
            let workspace = directory.0.join("workspace");
            fs::create_dir(&workspace).unwrap();
            fs::write(workspace.join("source.txt"), b"baseline").unwrap();
            let database = directory.0.join("sessions.sqlite3");
            let mut registry = SessionRegistry::open(&database).unwrap();
            registry
                .create_with_workspace(
                    "session-1",
                    WorkspaceMetadata::capture(&workspace).unwrap(),
                    10,
                )
                .unwrap();
            registry
                .observe_workspace_file_with_hash("session-1", "source.txt", 11)
                .unwrap();
            registry
                .enqueue("session-1", message_with_id("active"), 12)
                .unwrap();
            registry
                .enqueue("session-1", message_with_id("queued"), 13)
                .unwrap();
            registry.start_next("session-1", 14).unwrap();
            drop(registry);
            let mut registry = SessionRegistry::open(&database).unwrap();
            registry.recover_after_restart(20).unwrap();
            if acknowledge {
                fs::write(workspace.join("source.txt"), b"changed content").unwrap();
            }
            drop(registry);
            let daemon_socket = directory.0.join("daemon.sock");
            let proxy_socket = directory.0.join("proxy.sock");
            let mut runtime = DaemonRuntime::open(&database, 21).unwrap();
            let server = IpcServer::bind(&daemon_socket).unwrap();
            let shutdown = Arc::new(AtomicBool::new(false));
            let signal = Arc::clone(&shutdown);
            let worker = thread::spawn(move || server.serve_until(&mut runtime, &signal).unwrap());
            let mut app = App::new(&daemon_socket);
            app.refresh();
            app.open_selected();
            assert!(app.error.is_none());
            let before = app.detail.as_ref().unwrap().event_sequence;
            app.review_workspace();
            assert!(app.workspace_review.is_some());

            let proxy = UnixListener::bind(&proxy_socket).unwrap();
            let upstream_path = daemon_socket.clone();
            let forwarder = thread::spawn(move || {
                let (mut client, _) = proxy.accept().unwrap();
                let mut upstream = UnixStream::connect(upstream_path).unwrap();
                forward_operator_step(&mut client, &mut upstream);
                let mut header = [0; 4];
                client.read_exact(&mut header).unwrap();
                let mut request = vec![0; u32::from_be_bytes(header) as usize];
                client.read_exact(&mut request).unwrap();
                upstream.write_all(&header).unwrap();
                upstream.write_all(&request).unwrap();
                upstream.read_exact(&mut header).unwrap();
                let mut response = vec![0; u32::from_be_bytes(header) as usize];
                upstream.read_exact(&mut response).unwrap();
                let response: carapana_protocol::Envelope<carapana_protocol::DaemonResponse> =
                    serde_json::from_slice(&response).unwrap();
                if acknowledge {
                    assert!(matches!(
                        response.payload,
                        carapana_protocol::DaemonResponse::RecoveryPathAcknowledged { .. }
                    ));
                } else {
                    assert!(matches!(
                        response.payload,
                        carapana_protocol::DaemonResponse::RecoveryResumed { .. }
                    ));
                }
                drop(client);
                proxy
            });
            app.socket_path = proxy_socket;
            app.dialog = if acknowledge {
                super::DialogState::AcknowledgePath {
                    session_id: "session-1".into(),
                    path: "source.txt".into(),
                    status: WorkspaceFileReviewStatus::Changed,
                }
            } else {
                super::DialogState::ConfirmResume {
                    session_id: "session-1".into(),
                }
            };
            app.confirm_recovery_dialog();
            let proxy = forwarder.join().unwrap();
            assert!(
                app.error
                    .as_deref()
                    .unwrap()
                    .contains("outcome may be uncertain")
            );
            assert_eq!(
                app.lifecycle_requires_refresh.get("session-1"),
                Some(&before)
            );
            let committed = SessionRegistry::open(&database)
                .unwrap()
                .get("session-1")
                .unwrap();
            assert_eq!(committed.event_sequence, before + 1);
            assert_eq!(committed.recovery_needs_revalidation, acknowledge);
            let (events, _, _) = SessionRegistry::open(&database)
                .unwrap()
                .session_events_after("session-1", before, 2)
                .unwrap();
            assert_eq!(events.len(), 1);
            assert_eq!(
                events[0].event.event_type(),
                if acknowledge {
                    "recovery_path_acknowledged"
                } else {
                    "recovery_resumed"
                }
            );
            assert_eq!(committed.queued_messages.len(), 1);
            assert_eq!(committed.active_work_uncertain, acknowledge);
            assert_eq!(committed.active_message.as_ref().unwrap().id, "active");
            assert_eq!(committed.queued_messages[0].id, "queued");
            app.acknowledge_selected_path();
            app.begin_recovery_resume();
            proxy.set_nonblocking(true).unwrap();
            assert_eq!(
                proxy.accept().unwrap_err().kind(),
                std::io::ErrorKind::WouldBlock
            );
            assert_eq!(
                SessionRegistry::open(&database)
                    .unwrap()
                    .get("session-1")
                    .unwrap()
                    .event_sequence,
                committed.event_sequence
            );
            app.socket_path = daemon_socket;
            app.refresh_detail();
            assert!(app.error.is_none());
            assert!(!app.lifecycle_requires_refresh.contains_key("session-1"));
            assert_eq!(
                app.detail.as_ref().unwrap().event_sequence,
                committed.event_sequence
            );
            assert!(
                app.workspace_review.is_none(),
                "refresh must invalidate the old workspace review"
            );
            shutdown.store(true, Ordering::Release);
            worker.join().unwrap();
        }
    }

    #[test]
    fn queue_success_with_invalid_sequence_is_uncertain() {
        use std::io::{Read, Write};
        use std::os::unix::net::UnixListener;
        for operation in ["edit", "move", "remove"] {
            for returned in [3, 5] {
                let directory = PrivateDir::new();
                let socket = directory.0.join("daemon.sock");
                let listener = UnixListener::bind(&socket).unwrap();
                let server = thread::spawn(move || {
                    let (mut stream, _) = listener.accept().unwrap();
                    answer_operator_step(&mut stream);
                    let mut header = [0; 4];
                    stream.read_exact(&mut header).unwrap();
                    let mut body = vec![0; u32::from_be_bytes(header) as usize];
                    stream.read_exact(&mut body).unwrap();
                    let payload = match operation {
                        "edit" => carapana_protocol::DaemonResponse::QueueEdit {
                            result: carapana_protocol::QueueEditResult::Edited {
                                event_sequence: returned,
                            },
                        },
                        "move" => carapana_protocol::DaemonResponse::QueueMove {
                            result: carapana_protocol::QueueMoveResult::Moved {
                                event_sequence: returned,
                            },
                        },
                        _ => carapana_protocol::DaemonResponse::QueueRemoval {
                            result: carapana_protocol::QueueRemovalResult::Removed {
                                event_sequence: returned,
                            },
                        },
                    };
                    let frame =
                        serde_json::to_vec(&carapana_protocol::Envelope::new(payload)).unwrap();
                    stream
                        .write_all(&(frame.len() as u32).to_be_bytes())
                        .unwrap();
                    stream.write_all(&frame).unwrap();
                    drop(stream);
                    listener
                });
                let mut app = App::new(&socket);
                let queued = message_with_id("first");
                app.detail = Some(carapana_protocol::SessionSnapshot {
                    session_id: "session-1".into(),
                    status: SessionStatus::Paused,
                    queued_messages: vec![queued.clone(), message_with_id("second")],
                    active_message: None,
                    recovery_needs_revalidation: false,
                    active_work_uncertain: false,
                    attached_clients: 0,
                    created_at_ms: 10,
                    updated_at_ms: 10,
                    event_sequence: 3,
                });
                match operation {
                    "edit" => app.submit_queue_edit(super::QueueEditDraft {
                        session_id: "session-1".into(),
                        message_id: "first".into(),
                        expected_sequence: 3,
                        text: "synthetic draft".into(),
                        selection: queued.selection,
                        preview_scroll: 0,
                        cursor_byte: 0,
                        follow_cursor: true,
                        last_rendered_scroll: std::cell::Cell::new(0),
                    }),
                    "move" => app.confirm_queue_move(
                        "session-1".into(),
                        "second".into(),
                        Some("first".into()),
                        3,
                    ),
                    _ => app.confirm_queue_removal("session-1".into(), "first".into(), 3),
                }
                let listener = server.join().unwrap();
                assert!(
                    app.error.as_deref().unwrap().contains("uncertain"),
                    "{operation} {returned}"
                );
                assert!(app.queue_mutation_requires_refresh);
                if operation == "edit" {
                    assert!(
                        matches!(&app.dialog, super::DialogState::QueueEdit { draft, phase: super::QueueEditPhase::Recovery { refreshed: false } } if draft.text == "synthetic draft")
                    );
                }
                listener.set_nonblocking(true).unwrap();
                assert_eq!(
                    listener.accept().unwrap_err().kind(),
                    std::io::ErrorKind::WouldBlock
                );
            }
        }
    }

    #[test]
    fn confirmed_queue_mutation_rejects_precommit_snapshot() {
        use std::io::{Read, Write};
        use std::os::unix::net::UnixListener;
        for operation in ["edit", "move", "remove"] {
            let directory = PrivateDir::new();
            let socket = directory.0.join("daemon.sock");
            let listener = UnixListener::bind(&socket).unwrap();
            let snapshot = carapana_protocol::SessionSnapshot {
                session_id: "session-1".into(),
                status: SessionStatus::Paused,
                queued_messages: vec![message_with_id("first"), message_with_id("second")],
                active_message: None,
                recovery_needs_revalidation: false,
                active_work_uncertain: false,
                attached_clients: 0,
                created_at_ms: 10,
                updated_at_ms: 10,
                event_sequence: 3,
            };
            let old = snapshot.clone();
            let server = thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                answer_operator_step(&mut stream);
                let mut header = [0; 4];
                stream.read_exact(&mut header).unwrap();
                let mut body = vec![0; u32::from_be_bytes(header) as usize];
                stream.read_exact(&mut body).unwrap();
                let payload = match operation {
                    "edit" => carapana_protocol::DaemonResponse::QueueEdit {
                        result: carapana_protocol::QueueEditResult::Edited { event_sequence: 4 },
                    },
                    "move" => carapana_protocol::DaemonResponse::QueueMove {
                        result: carapana_protocol::QueueMoveResult::Moved { event_sequence: 4 },
                    },
                    _ => carapana_protocol::DaemonResponse::QueueRemoval {
                        result: carapana_protocol::QueueRemovalResult::Removed {
                            event_sequence: 4,
                        },
                    },
                };
                let frame = serde_json::to_vec(&carapana_protocol::Envelope::new(payload)).unwrap();
                stream
                    .write_all(&(frame.len() as u32).to_be_bytes())
                    .unwrap();
                stream.write_all(&frame).unwrap();
                drop(stream);
                let (mut stream, _) = listener.accept().unwrap();
                for response in [
                    carapana_protocol::DaemonResponse::Attached {
                        snapshot: Box::new(old),
                    },
                    carapana_protocol::DaemonResponse::Detached {
                        remaining_attached_clients: 0,
                    },
                ] {
                    stream.read_exact(&mut header).unwrap();
                    let mut body = vec![0; u32::from_be_bytes(header) as usize];
                    stream.read_exact(&mut body).unwrap();
                    let frame =
                        serde_json::to_vec(&carapana_protocol::Envelope::new(response)).unwrap();
                    stream
                        .write_all(&(frame.len() as u32).to_be_bytes())
                        .unwrap();
                    stream.write_all(&frame).unwrap();
                }
            });
            let mut app = App::new(&socket);
            app.detail = Some(snapshot.clone());
            match operation {
                "edit" => app.submit_queue_edit(super::QueueEditDraft {
                    session_id: "session-1".into(),
                    message_id: "first".into(),
                    expected_sequence: 3,
                    text: "synthetic draft".into(),
                    selection: snapshot.queued_messages[0].selection.clone(),
                    preview_scroll: 0,
                    cursor_byte: 0,
                    follow_cursor: true,
                    last_rendered_scroll: std::cell::Cell::new(0),
                }),
                "move" => app.confirm_queue_move(
                    "session-1".into(),
                    "second".into(),
                    Some("first".into()),
                    3,
                ),
                _ => app.confirm_queue_removal("session-1".into(), "first".into(), 3),
            }
            server.join().unwrap();
            assert!(app.queue_mutation_requires_refresh, "{operation}");
            assert_eq!(
                app.queue_refresh_floor.get("session-1"),
                Some(&4),
                "{operation}"
            );
            assert_eq!(app.detail.as_ref().unwrap().event_sequence, 3);
            assert!(app.error.is_some());
        }
    }

    #[test]
    fn navigation_preserves_uncertain_queue_sequence_floor() {
        use std::io::{Read, Write};
        use std::os::unix::net::UnixListener;
        let directory = PrivateDir::new();
        let database = directory.0.join("sessions.sqlite3");
        let mut registry = SessionRegistry::open(&database).unwrap();
        registry.create("session-1", 10).unwrap();
        registry
            .enqueue("session-1", message_with_id("queued"), 11)
            .unwrap();
        registry.create("session-2", 12).unwrap();
        drop(registry);
        let socket = directory.0.join("daemon.sock");
        let mut runtime = DaemonRuntime::open(&database, 20).unwrap();
        let server = IpcServer::bind(&socket).unwrap();
        let shutdown = Arc::new(AtomicBool::new(false));
        let signal = Arc::clone(&shutdown);
        let worker = thread::spawn(move || server.serve_until(&mut runtime, &signal).unwrap());
        let mut app = App::new(&socket);
        app.refresh();
        let first = app
            .sessions
            .iter()
            .position(|session| session.session_id == "session-1")
            .unwrap();
        let second = app
            .sessions
            .iter()
            .position(|session| session.session_id == "session-2")
            .unwrap();
        app.selected = Some(first);
        app.open_selected();
        let mut stale = app.detail.as_ref().unwrap().clone();
        let floor = stale.event_sequence;
        app.socket_path = directory.0.join("missing.sock");
        app.confirm_queue_removal("session-1".into(), "queued".into(), floor);
        assert!(app.queue_mutation_requires_refresh);
        app.socket_path = socket.clone();
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        app.selected = Some(second);
        app.open_selected();
        assert_eq!(app.detail.as_ref().unwrap().session_id, "session-2");
        assert_eq!(app.queue_refresh_floor.get("session-1"), Some(&floor));
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        shutdown.store(true, Ordering::Release);
        worker.join().unwrap();
        if socket.exists() {
            fs::remove_file(&socket).unwrap();
        }
        let listener = UnixListener::bind(&socket).unwrap();
        stale.event_sequence = floor - 1;
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            for response in [
                carapana_protocol::DaemonResponse::Attached {
                    snapshot: Box::new(stale),
                },
                carapana_protocol::DaemonResponse::Detached {
                    remaining_attached_clients: 0,
                },
            ] {
                let mut header = [0; 4];
                stream.read_exact(&mut header).unwrap();
                let mut body = vec![0; u32::from_be_bytes(header) as usize];
                stream.read_exact(&mut body).unwrap();
                let frame =
                    serde_json::to_vec(&carapana_protocol::Envelope::new(response)).unwrap();
                stream
                    .write_all(&(frame.len() as u32).to_be_bytes())
                    .unwrap();
                stream.write_all(&frame).unwrap();
            }
        });
        app.selected = Some(first);
        app.open_selected();
        server.join().unwrap();
        assert!(app.error.as_deref().unwrap().contains("older"));
        assert!(app.detail.is_none());
        assert_eq!(app.queue_refresh_floor.get("session-1"), Some(&floor));
        fs::remove_file(&socket).unwrap();
        let mut runtime = DaemonRuntime::open(&database, 21).unwrap();
        let server = IpcServer::bind(&socket).unwrap();
        let shutdown = Arc::new(AtomicBool::new(false));
        let signal = Arc::clone(&shutdown);
        let worker = thread::spawn(move || server.serve_until(&mut runtime, &signal).unwrap());
        app.open_selected();
        assert_eq!(app.detail.as_ref().unwrap().session_id, "session-1");
        assert!(!app.queue_refresh_floor.contains_key("session-1"));
        assert!(!app.queue_mutation_requires_refresh);
        shutdown.store(true, Ordering::Release);
        worker.join().unwrap();
    }

    #[test]
    fn navigation_preserves_lifecycle_sequence_floor() {
        use std::io::{Read, Write};
        use std::os::unix::net::UnixListener;

        let directory = PrivateDir::new();
        let database = directory.0.join("sessions.sqlite3");
        let mut registry = SessionRegistry::open(&database).unwrap();
        registry.create("session-1", 10).unwrap();
        registry.create("session-2", 11).unwrap();
        drop(registry);
        let socket = directory.0.join("daemon.sock");
        let mut runtime = DaemonRuntime::open(&database, 20).unwrap();
        let server = IpcServer::bind(&socket).unwrap();
        let shutdown = Arc::new(AtomicBool::new(false));
        let signal = Arc::clone(&shutdown);
        let worker = thread::spawn(move || server.serve_until(&mut runtime, &signal).unwrap());
        let mut app = App::new(&socket);
        app.refresh();
        let first = app
            .sessions
            .iter()
            .position(|session| session.session_id == "session-1")
            .unwrap();
        let second = app
            .sessions
            .iter()
            .position(|session| session.session_id == "session-2")
            .unwrap();
        app.selected = Some(first);
        app.open_selected();
        let mut stale = app.detail.as_ref().unwrap().clone();
        app.lifecycle_requires_refresh
            .insert("session-1".into(), stale.event_sequence + 1);
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        app.selected = Some(second);
        app.open_selected();
        assert_eq!(app.detail.as_ref().unwrap().session_id, "session-2");
        assert!(app.lifecycle_requires_refresh.contains_key("session-1"));
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        shutdown.store(true, Ordering::Release);
        worker.join().unwrap();
        if socket.exists() {
            fs::remove_file(&socket).unwrap();
        }
        let listener = UnixListener::bind(&socket).unwrap();
        stale.attached_clients = 1;
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            for response in [
                carapana_protocol::DaemonResponse::Attached {
                    snapshot: Box::new(stale),
                },
                carapana_protocol::DaemonResponse::Detached {
                    remaining_attached_clients: 0,
                },
            ] {
                let mut header = [0; 4];
                stream.read_exact(&mut header).unwrap();
                let mut body = vec![0; u32::from_be_bytes(header) as usize];
                stream.read_exact(&mut body).unwrap();
                let frame =
                    serde_json::to_vec(&carapana_protocol::Envelope::new(response)).unwrap();
                stream
                    .write_all(&(frame.len() as u32).to_be_bytes())
                    .unwrap();
                stream.write_all(&frame).unwrap();
            }
        });
        app.selected = Some(first);
        app.open_selected();
        server.join().unwrap();
        assert!(app.error.as_deref().unwrap().contains("older"));
        assert!(app.lifecycle_requires_refresh.contains_key("session-1"));
        assert!(app.detail.is_none());
    }

    #[test]
    fn stale_snapshot_does_not_clear_queue_reconciliation() {
        use std::io::{Read, Write};
        use std::os::unix::net::UnixListener;
        let directory = PrivateDir::new();
        let socket = directory.0.join("daemon.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let snapshot = carapana_protocol::SessionSnapshot {
            session_id: "session-1".into(),
            status: SessionStatus::Paused,
            queued_messages: vec![],
            active_message: None,
            recovery_needs_revalidation: false,
            active_work_uncertain: false,
            attached_clients: 0,
            created_at_ms: 10,
            updated_at_ms: 10,
            event_sequence: 2,
        };
        let mut stale = snapshot.clone();
        stale.event_sequence = 1;
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            for response in [
                carapana_protocol::DaemonResponse::Attached {
                    snapshot: Box::new(stale),
                },
                carapana_protocol::DaemonResponse::Detached {
                    remaining_attached_clients: 0,
                },
            ] {
                let mut header = [0; 4];
                stream.read_exact(&mut header).unwrap();
                let mut body = vec![0; u32::from_be_bytes(header) as usize];
                stream.read_exact(&mut body).unwrap();
                let frame =
                    serde_json::to_vec(&carapana_protocol::Envelope::new(response)).unwrap();
                stream
                    .write_all(&(frame.len() as u32).to_be_bytes())
                    .unwrap();
                stream.write_all(&frame).unwrap();
            }
        });
        let mut app = App::new(&socket);
        app.detail = Some(snapshot);
        app.queue_mutation_requires_refresh = true;
        app.refresh_detail();
        server.join().unwrap();
        assert!(app.queue_mutation_requires_refresh);
        assert_eq!(app.detail.as_ref().unwrap().event_sequence, 2);
        assert!(app.error.as_deref().unwrap().contains("older"));
    }

    #[test]
    fn stale_snapshot_does_not_clear_lifecycle_reconciliation() {
        use std::io::{Read, Write};
        use std::os::unix::net::UnixListener;
        let directory = PrivateDir::new();
        let socket = directory.0.join("daemon.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let snapshot = carapana_protocol::SessionSnapshot {
            session_id: "session-1".into(),
            status: SessionStatus::Paused,
            queued_messages: vec![],
            active_message: None,
            recovery_needs_revalidation: false,
            active_work_uncertain: false,
            attached_clients: 0,
            created_at_ms: 10,
            updated_at_ms: 10,
            event_sequence: 1,
        };
        let stale = snapshot.clone();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            for response in [
                carapana_protocol::DaemonResponse::Attached {
                    snapshot: Box::new(stale),
                },
                carapana_protocol::DaemonResponse::Detached {
                    remaining_attached_clients: 0,
                },
            ] {
                let mut header = [0; 4];
                stream.read_exact(&mut header).unwrap();
                let mut body = vec![0; u32::from_be_bytes(header) as usize];
                stream.read_exact(&mut body).unwrap();
                let frame =
                    serde_json::to_vec(&carapana_protocol::Envelope::new(response)).unwrap();
                stream
                    .write_all(&(frame.len() as u32).to_be_bytes())
                    .unwrap();
                stream.write_all(&frame).unwrap();
            }
        });
        let mut app = App::new(&socket);
        app.detail = Some(snapshot);
        app.lifecycle_requires_refresh.insert("session-1".into(), 2);
        app.refresh_detail();
        server.join().unwrap();
        assert!(app.lifecycle_requires_refresh.contains_key("session-1"));
        assert!(app.error.is_some());
    }

    #[test]
    fn lifecycle_reconciliation_requires_matching_successful_refresh() {
        use std::io::{Read, Write};
        use std::os::unix::net::UnixListener;

        let directory = PrivateDir::new();
        let database = directory.0.join("sessions.sqlite3");
        let mut registry = SessionRegistry::open(&database).unwrap();
        registry.create("session-1", 10).unwrap();
        registry.create("session-2", 10).unwrap();
        drop(registry);
        let socket = directory.0.join("daemon.sock");
        let mut app = App::new(&socket);
        let snapshot = carapana_protocol::SessionSnapshot {
            session_id: "session-1".into(),
            status: SessionStatus::Paused,
            queued_messages: vec![],
            active_message: None,
            recovery_needs_revalidation: false,
            active_work_uncertain: false,
            attached_clients: 0,
            created_at_ms: 10,
            updated_at_ms: 10,
            event_sequence: 1,
        };
        app.detail = Some(snapshot.clone());
        app.lifecycle_requires_refresh.insert("session-1".into(), 1);
        app.lifecycle_requires_refresh.insert("session-2".into(), 1);

        app.refresh_detail();
        assert!(app.error.is_some());
        assert!(app.lifecycle_requires_refresh.contains_key("session-1"));

        let listener = UnixListener::bind(&socket).unwrap();
        let fake = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            for (index, response) in [
                carapana_protocol::DaemonResponse::Attached {
                    snapshot: Box::new(carapana_protocol::SessionSnapshot {
                        session_id: "session-2".into(),
                        ..snapshot
                    }),
                },
                carapana_protocol::DaemonResponse::Detached {
                    remaining_attached_clients: 0,
                },
            ]
            .into_iter()
            .enumerate()
            {
                let mut header = [0; 4];
                if index == 1 {
                    assert_eq!(stream.read(&mut header).unwrap(), 0);
                    break;
                }
                stream.read_exact(&mut header).unwrap();
                let mut body = vec![0; u32::from_be_bytes(header) as usize];
                stream.read_exact(&mut body).unwrap();
                let frame =
                    serde_json::to_vec(&carapana_protocol::Envelope::new(response)).unwrap();
                stream
                    .write_all(&(frame.len() as u32).to_be_bytes())
                    .unwrap();
                stream.write_all(&frame).unwrap();
            }
        });
        app.refresh_detail();
        fake.join().unwrap();
        assert!(app.error.as_deref().unwrap().contains("incompatible"));
        assert_eq!(app.detail.as_ref().unwrap().session_id, "session-1");
        assert!(app.lifecycle_requires_refresh.contains_key("session-1"));
        assert!(app.lifecycle_requires_refresh.contains_key("session-2"));
        fs::remove_file(&socket).unwrap();

        let mut runtime = DaemonRuntime::open(&database, 20).unwrap();
        let server = IpcServer::bind(&socket).unwrap();
        let shutdown = Arc::new(AtomicBool::new(false));
        let signal = Arc::clone(&shutdown);
        let worker = thread::spawn(move || server.serve_until(&mut runtime, &signal).unwrap());
        app.refresh_detail();
        assert!(app.error.is_none());
        assert!(!app.lifecycle_requires_refresh.contains_key("session-1"));
        assert!(app.lifecycle_requires_refresh.contains_key("session-2"));
        app.hibernate_selected();
        assert!(app.error.is_none());
        assert_eq!(
            app.detail.as_ref().unwrap().status,
            SessionStatus::Hibernated
        );
        assert_eq!(
            SessionRegistry::open(&database)
                .unwrap()
                .get("session-1")
                .unwrap()
                .status,
            carapana_storage::StoredSessionStatus::Hibernated
        );
        shutdown.store(true, Ordering::Release);
        worker.join().unwrap();
    }

    #[test]
    fn hibernate_and_wake_report_uncertain_ipc_outcomes() {
        use std::io::{Read, Write};
        use std::os::unix::net::UnixListener;

        for wake in [false, true] {
            for mode in 0..3 {
                let directory = PrivateDir::new();
                let socket = directory.0.join("daemon.sock");
                let listener = UnixListener::bind(&socket).unwrap();
                let server = thread::spawn(move || {
                    let (mut stream, _) = listener.accept().unwrap();
                    answer_operator_step(&mut stream);
                    let mut header = [0; 4];
                    stream.read_exact(&mut header).unwrap();
                    let mut body = vec![0; u32::from_be_bytes(header) as usize];
                    stream.read_exact(&mut body).unwrap();
                    if mode != 1 {
                        let response = if mode == 2 {
                            carapana_protocol::DaemonResponse::Error {
                                code: carapana_protocol::DaemonErrorCode::StorageUnavailable,
                            }
                        } else if wake {
                            carapana_protocol::DaemonResponse::SessionWoken {
                                session_id: "synthetic-other".into(),
                            }
                        } else {
                            carapana_protocol::DaemonResponse::SessionHibernated {
                                session_id: "synthetic-other".into(),
                            }
                        };
                        let body = serde_json::to_vec(&carapana_protocol::Envelope::new(response))
                            .unwrap();
                        stream
                            .write_all(&(body.len() as u32).to_be_bytes())
                            .unwrap();
                        stream.write_all(&body).unwrap();
                    }
                    drop(stream);
                    listener
                });
                let mut app = App::new(&socket);
                app.detail = Some(carapana_protocol::SessionSnapshot {
                    session_id: "session-1".into(),
                    status: if wake {
                        SessionStatus::Hibernated
                    } else {
                        SessionStatus::Paused
                    },
                    queued_messages: vec![],
                    active_message: None,
                    recovery_needs_revalidation: false,
                    active_work_uncertain: false,
                    attached_clients: 0,
                    created_at_ms: 10,
                    updated_at_ms: 10,
                    event_sequence: 1,
                });
                if wake {
                    app.wake_selected();
                } else {
                    app.hibernate_selected();
                }
                let listener = server.join().unwrap();
                let error = app.error.as_deref().unwrap();
                assert!(error.contains("outcome may be uncertain"));
                assert!(error.contains("refresh and inspect"));
                if mode == 2 {
                    assert!(error.contains("StorageUnavailable"));
                }
                assert!(!error.contains("synthetic-other"));
                assert!(app.lifecycle_requires_refresh.contains_key("session-1"));
                if wake {
                    app.wake_selected();
                } else {
                    app.hibernate_selected();
                }
                assert!(
                    app.error
                        .as_deref()
                        .unwrap()
                        .contains("refresh and inspect")
                );
                listener.set_nonblocking(true).unwrap();
                assert_eq!(
                    listener.accept().unwrap_err().kind(),
                    std::io::ErrorKind::WouldBlock
                );
            }
        }
    }

    #[test]
    fn resumed_recovery_requires_refresh_if_session_list_read_fails() {
        use std::io::{Read, Write};
        use std::os::unix::net::UnixListener;

        let directory = PrivateDir::new();
        let socket = directory.0.join("daemon.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let server = thread::spawn(move || {
            let (mut first, _) = listener.accept().unwrap();
            answer_operator_step(&mut first);
            let mut header = [0; 4];
            first.read_exact(&mut header).unwrap();
            let mut body = vec![0; u32::from_be_bytes(header) as usize];
            first.read_exact(&mut body).unwrap();
            let response = carapana_protocol::Envelope::new(
                carapana_protocol::DaemonResponse::RecoveryResumed {
                    session_id: "session-1".into(),
                },
            );
            let body = serde_json::to_vec(&response).unwrap();
            first.write_all(&(body.len() as u32).to_be_bytes()).unwrap();
            first.write_all(&body).unwrap();
            drop(first);
            let (second, _) = listener.accept().unwrap();
            drop(second);
            drop(listener);
        });
        let mut app = App::new(&socket);
        app.detail = Some(carapana_protocol::SessionSnapshot {
            session_id: "session-1".into(),
            status: SessionStatus::Paused,
            queued_messages: vec![],
            active_message: None,
            recovery_needs_revalidation: true,
            active_work_uncertain: false,
            attached_clients: 0,
            created_at_ms: 10,
            updated_at_ms: 10,
            event_sequence: 5,
        });
        app.dialog = super::DialogState::ConfirmResume {
            session_id: "session-1".into(),
        };
        app.confirm_recovery_dialog();
        server.join().unwrap();
        assert_eq!(app.lifecycle_requires_refresh.get("session-1"), Some(&5));
        assert!(app.error.as_deref().unwrap().contains("refresh"));
        app.begin_recovery_resume();
        assert_eq!(app.dialog, super::DialogState::None);
        assert!(
            app.error
                .as_deref()
                .unwrap()
                .contains("refresh and inspect")
        );
    }

    #[test]
    fn acknowledged_recovery_requires_refresh_if_snapshot_read_fails() {
        use std::io::{Read, Write};
        use std::os::unix::net::UnixListener;

        let directory = PrivateDir::new();
        let socket = directory.0.join("daemon.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let server = thread::spawn(move || {
            let (mut first, _) = listener.accept().unwrap();
            answer_operator_step(&mut first);
            let mut header = [0; 4];
            first.read_exact(&mut header).unwrap();
            let mut body = vec![0; u32::from_be_bytes(header) as usize];
            first.read_exact(&mut body).unwrap();
            let response = carapana_protocol::Envelope::new(
                carapana_protocol::DaemonResponse::RecoveryPathAcknowledged {
                    path: "source.txt".into(),
                    status: WorkspaceFileReviewStatus::Changed,
                },
            );
            let body = serde_json::to_vec(&response).unwrap();
            first.write_all(&(body.len() as u32).to_be_bytes()).unwrap();
            first.write_all(&body).unwrap();
            drop(first);
            let (second, _) = listener.accept().unwrap();
            drop(second);
            drop(listener);
        });
        let mut app = App::new(&socket);
        app.detail = Some(carapana_protocol::SessionSnapshot {
            session_id: "session-1".into(),
            status: SessionStatus::Paused,
            queued_messages: vec![],
            active_message: None,
            recovery_needs_revalidation: true,
            active_work_uncertain: false,
            attached_clients: 0,
            created_at_ms: 10,
            updated_at_ms: 10,
            event_sequence: 5,
        });
        app.dialog = super::DialogState::AcknowledgePath {
            session_id: "session-1".into(),
            path: "source.txt".into(),
            status: WorkspaceFileReviewStatus::Changed,
        };
        app.confirm_recovery_dialog();
        server.join().unwrap();
        assert_eq!(app.lifecycle_requires_refresh.get("session-1"), Some(&5));
        assert!(app.error.as_deref().unwrap().contains("refresh"));
        app.begin_recovery_resume();
        assert_eq!(app.dialog, super::DialogState::None);
        assert!(
            app.error
                .as_deref()
                .unwrap()
                .contains("refresh and inspect")
        );
    }

    #[test]
    fn unexpected_ipc_responses_do_not_echo_sensitive_fields() {
        use std::io::{Read, Write};
        use std::os::unix::net::UnixListener;

        for scenario in ["sessions", "attention", "review", "ack", "resume"] {
            let directory = PrivateDir::new();
            let socket = directory.0.join("daemon.sock");
            let listener = UnixListener::bind(&socket).unwrap();
            let server = thread::spawn(move || {
                let count = if scenario == "attention" { 3 } else { 1 };
                for index in 0..count {
                    let (mut stream, _) = listener.accept().unwrap();
                    if matches!(scenario, "ack" | "resume") {
                        answer_operator_step(&mut stream);
                    }
                    let mut header = [0; 4];
                    stream.read_exact(&mut header).unwrap();
                    let mut body = vec![0; u32::from_be_bytes(header) as usize];
                    stream.read_exact(&mut body).unwrap();
                    let _: carapana_protocol::Envelope<carapana_protocol::DaemonRequest> =
                        serde_json::from_slice(&body).unwrap();
                    let response = if scenario == "attention" && index == 0 {
                        carapana_protocol::DaemonResponse::Sessions { sessions: vec![] }
                    } else if scenario == "attention" && index == 1 {
                        carapana_protocol::DaemonResponse::Error {
                            code: carapana_protocol::DaemonErrorCode::StorageUnavailable,
                        }
                    } else {
                        carapana_protocol::DaemonResponse::SessionCreated {
                            session_id: "synthetic-private-path-token".into(),
                        }
                    };
                    let frame =
                        serde_json::to_vec(&carapana_protocol::Envelope::new(response)).unwrap();
                    stream
                        .write_all(&(frame.len() as u32).to_be_bytes())
                        .unwrap();
                    stream.write_all(&frame).unwrap();
                }
            });
            let mut app = App::new(&socket);
            if scenario == "review" {
                app.detail = Some(carapana_protocol::SessionSnapshot {
                    session_id: "session".into(),
                    status: SessionStatus::Paused,
                    queued_messages: vec![],
                    active_message: None,
                    recovery_needs_revalidation: false,
                    active_work_uncertain: false,
                    attached_clients: 0,
                    created_at_ms: 10,
                    updated_at_ms: 10,
                    event_sequence: 1,
                });
                app.review_workspace();
            } else if scenario == "ack" {
                app.detail = Some(carapana_protocol::SessionSnapshot {
                    session_id: "session".into(),
                    status: SessionStatus::Paused,
                    queued_messages: vec![],
                    active_message: None,
                    recovery_needs_revalidation: true,
                    active_work_uncertain: false,
                    attached_clients: 0,
                    created_at_ms: 10,
                    updated_at_ms: 10,
                    event_sequence: 1,
                });
                app.dialog = super::DialogState::AcknowledgePath {
                    session_id: "session".into(),
                    path: "relative".into(),
                    status: carapana_protocol::WorkspaceFileReviewStatus::Changed,
                };
                app.confirm_recovery_dialog();
            } else if scenario == "resume" {
                app.detail = Some(carapana_protocol::SessionSnapshot {
                    session_id: "session".into(),
                    status: SessionStatus::Paused,
                    queued_messages: vec![],
                    active_message: None,
                    recovery_needs_revalidation: true,
                    active_work_uncertain: false,
                    attached_clients: 0,
                    created_at_ms: 10,
                    updated_at_ms: 10,
                    event_sequence: 1,
                });
                app.dialog = super::DialogState::ConfirmResume {
                    session_id: "session".into(),
                };
                app.confirm_recovery_dialog();
            } else {
                app.refresh();
            }
            server.join().unwrap();
            if scenario == "ack" || scenario == "resume" {
                assert!(
                    app.error
                        .as_deref()
                        .unwrap()
                        .contains("outcome may be uncertain")
                );
                assert_eq!(app.lifecycle_requires_refresh.get("session"), Some(&1));
                app.begin_recovery_resume();
                assert_eq!(app.dialog, super::DialogState::None);
                assert!(
                    app.error
                        .as_deref()
                        .unwrap()
                        .contains("refresh and inspect")
                );
                app.acknowledge_selected_path();
                assert_eq!(app.dialog, super::DialogState::None);
                assert!(
                    app.error
                        .as_deref()
                        .unwrap()
                        .contains("refresh and inspect")
                );
            } else {
                assert!(app.error.as_deref().unwrap().contains("unexpected"));
            }
            assert!(
                !app.error
                    .as_deref()
                    .unwrap()
                    .contains("synthetic-private-path-token")
            );
            let mut terminal = Terminal::new(TestBackend::new(100, 30)).unwrap();
            terminal.draw(|frame| super::draw(frame, &app)).unwrap();
            let text = terminal
                .backend()
                .buffer()
                .content()
                .iter()
                .map(|cell| cell.symbol())
                .collect::<String>();
            assert!(!text.contains("synthetic-private-path-token"));
        }
    }

    #[test]
    fn legacy_sensitive_session_text_is_hidden_without_modifying_session_data() {
        let marker = "-----BEGIN PRIVATE KEY-----synthetic-body";
        let directory = PrivateDir::new();
        let mut app = App::new(&directory.0.join("missing.sock"));
        let mut sensitive = message_with_id("legacy-1");
        sensitive.text = marker.into();
        let mut normal = message_with_id("legacy-2");
        normal.text = "ordinary visible message".into();
        app.detail = Some(carapana_protocol::SessionSnapshot {
            session_id: "session-1".into(),
            status: SessionStatus::Paused,
            queued_messages: vec![sensitive, normal],
            active_message: None,
            recovery_needs_revalidation: false,
            active_work_uncertain: false,
            attached_clients: 1,
            created_at_ms: 10,
            updated_at_ms: 11,
            event_sequence: 2,
        });
        let mut terminal = Terminal::new(TestBackend::new(100, 30)).unwrap();
        terminal.draw(|frame| super::draw(frame, &app)).unwrap();
        let rendered = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<Vec<_>>()
            .join("");
        assert!(!rendered.contains("-----BEGIN PRIVATE KEY-----"));
        assert!(!rendered.contains("synthetic-body"));
        assert!(rendered.contains("[protected content hidden]"));
        assert!(rendered.contains("ordinary visible message"));
        assert_eq!(app.detail.as_ref().unwrap().queued_messages[0].text, marker);
    }

    #[test]
    fn tui_hides_markers_split_across_spans_and_in_title_fields() {
        use ratatui::text::Line;
        let mut lines = vec![Line::from(vec![
            "secret -----BEGIN ".into(),
            "PRIVATE KEY-----body".into(),
        ])];
        super::sanitize_tui_lines(&mut lines);
        assert_eq!(lines[0].spans[0].content, "[protected content hidden]");
        assert_eq!(
            super::safe_tui_text("-----BEGIN RSA PRIVATE KEY-----synthetic"),
            "[protected content hidden]"
        );
        assert_eq!(super::safe_tui_text("ordinary"), "ordinary");
    }

    #[test]
    fn should_hibernate_and_wake_from_the_tui_without_starting_queued_work() {
        let directory = PrivateDir::new();
        let database_path = directory.0.join("sessions.sqlite3");
        let mut registry = SessionRegistry::open(&database_path).unwrap();
        registry.create("session-1", 10).unwrap();
        registry
            .enqueue("session-1", message_with_id("queued-1"), 11)
            .unwrap();
        drop(registry);

        let mut runtime = DaemonRuntime::open(&database_path, 20).unwrap();
        let socket_path = directory.0.join("daemon.sock");
        let server = IpcServer::bind(&socket_path).unwrap();
        let shutdown = Arc::new(AtomicBool::new(false));
        let server_shutdown = Arc::clone(&shutdown);
        let server_thread = thread::spawn(move || {
            server
                .serve_until(&mut runtime, server_shutdown.as_ref())
                .unwrap();
        });

        let mut app = App::new(&socket_path);
        app.refresh();
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.detail.as_ref().unwrap().status, SessionStatus::Paused);

        app.handle_key(KeyEvent::new(KeyCode::Char('h'), KeyModifiers::NONE));
        assert!(app.error.is_none());
        let hibernated = app.detail.as_ref().unwrap();
        assert_eq!(hibernated.status, SessionStatus::Hibernated);
        assert_eq!(
            hibernated.queued_messages,
            vec![message_with_id("queued-1")]
        );
        assert!(hibernated.active_message.is_none());

        app.handle_key(KeyEvent::new(KeyCode::Char('w'), KeyModifiers::NONE));
        assert!(app.error.is_none());
        let woken = app.detail.as_ref().unwrap();
        assert_eq!(woken.status, SessionStatus::Paused);
        assert_eq!(woken.queued_messages, vec![message_with_id("queued-1")]);
        assert!(woken.active_message.is_none());

        app.handle_key(KeyEvent::new(KeyCode::Char('e'), KeyModifiers::NONE));
        assert_eq!(app.events.len(), 4);
        assert!(matches!(
            &app.events[2].event,
            super::TuiEvent::Existing(DaemonSessionEvent::Hibernated)
        ));
        assert!(matches!(
            &app.events[3].event,
            super::TuiEvent::Existing(DaemonSessionEvent::Woken)
        ));
        assert!(app.events.iter().all(|event| {
            !matches!(
                &event.event,
                super::TuiEvent::Existing(DaemonSessionEvent::MessageStarted { .. })
            )
        }));

        shutdown.store(true, Ordering::Release);
        server_thread.join().unwrap();
        assert!(!socket_path.exists());
    }

    #[test]
    fn tui_provider_share_waits_for_confirmation_and_sends_nothing() {
        use carapana_daemon::ipc_request;
        use carapana_protocol::{DaemonRequest, DaemonResponse, Envelope, QueuedTurnStatus};

        let directory = PrivateDir::new();
        let database_path = directory.0.join("sessions.sqlite3");
        let mut registry = SessionRegistry::open(&database_path).unwrap();
        registry.create("session-1", 10).unwrap();
        registry
            .enqueue("session-1", message_with_id("queued-1"), 11)
            .unwrap();
        drop(registry);

        let mut runtime = DaemonRuntime::open(&database_path, 20).unwrap();
        let socket_path = directory.0.join("daemon.sock");
        let server = IpcServer::bind(&socket_path).unwrap();
        let shutdown = Arc::new(AtomicBool::new(false));
        let server_shutdown = Arc::clone(&shutdown);
        let server_thread = thread::spawn(move || {
            server
                .serve_until(&mut runtime, server_shutdown.as_ref())
                .unwrap();
        });

        let mut app = App::new(&socket_path);
        app.refresh();
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::NONE));
        assert!(matches!(
            &app.dialog,
            super::DialogState::ConfirmProviderShare {
                provider,
                revoke: false,
                ..
            } if provider == "mock"
        ));
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        terminal.draw(|frame| super::draw(frame, &app)).unwrap();
        let rendered = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<Vec<_>>()
            .join("");
        assert!(!rendered.contains("preserve this queued item"));
        assert!(rendered.contains("mock"));
        assert!(rendered.contains("Nothing is sent"));

        app.handle_key(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE));
        assert_eq!(app.dialog, super::DialogState::None);
        let declined = ipc_request(
            &socket_path,
            Envelope::new(DaemonRequest::AssessQueuedTurn {
                session_id: "session-1".into(),
                message_id: "queued-1".into(),
            }),
        )
        .unwrap();
        assert!(matches!(
            declined.payload,
            DaemonResponse::QueuedTurnAssessment {
                status: QueuedTurnStatus::NeedsConfirmation,
            }
        ));

        app.handle_key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));
        assert_eq!(app.dialog, super::DialogState::None);
        let notice = app.notice.as_deref().unwrap();
        assert!(notice.contains("No resolved provider catalog is available. Nothing was sent."));
        assert!(!notice.contains("preserve this queued item"));
        terminal.draw(|frame| super::draw(frame, &app)).unwrap();
        let assessed = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<Vec<_>>()
            .join("");
        assert!(assessed.contains("No resolved provider catalog is available"));
        let allowed = ipc_request(
            &socket_path,
            Envelope::new(DaemonRequest::AssessQueuedTurn {
                session_id: "session-1".into(),
                message_id: "queued-1".into(),
            }),
        )
        .unwrap();
        assert!(matches!(
            allowed.payload,
            DaemonResponse::QueuedTurnAssessment {
                status: QueuedTurnStatus::ProviderUnavailable,
            }
        ));

        app.handle_key(KeyEvent::new(KeyCode::Char('S'), KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));
        let revoked_notice = app.notice.as_deref().unwrap();
        assert!(
            revoked_notice
                .contains("This provider is not allowed for this session yet. Nothing was sent.")
        );
        assert!(!revoked_notice.contains("preserve this queued item"));
        let revoked = ipc_request(
            &socket_path,
            Envelope::new(DaemonRequest::AssessQueuedTurn {
                session_id: "session-1".into(),
                message_id: "queued-1".into(),
            }),
        )
        .unwrap();
        assert!(matches!(
            revoked.payload,
            DaemonResponse::QueuedTurnAssessment {
                status: QueuedTurnStatus::NeedsConfirmation,
            }
        ));

        shutdown.store(true, Ordering::Release);
        server_thread.join().unwrap();
    }

    #[test]
    fn should_create_and_queue_explicit_work_from_the_tui_without_starting_it() {
        let directory = PrivateDir::new();
        let workspace = directory.0.join("workspace");
        fs::create_dir(&workspace).unwrap();
        let database_path = directory.0.join("sessions.sqlite3");
        let mut runtime = DaemonRuntime::open(&database_path, 20).unwrap();
        let socket_path = directory.0.join("daemon.sock");
        let server = IpcServer::bind(&socket_path).unwrap();
        let shutdown = Arc::new(AtomicBool::new(false));
        let server_shutdown = Arc::clone(&shutdown);
        let server_thread = thread::spawn(move || {
            server
                .serve_until(&mut runtime, server_shutdown.as_ref())
                .unwrap();
        });

        let mut app = App::new(&socket_path);
        app.refresh();
        app.handle_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::NONE));
        type_dialog_input(&mut app, workspace.to_str().unwrap());
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        terminal.draw(|frame| super::draw(frame, &app)).unwrap();
        let rendered_workspace_dialog = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<Vec<_>>()
            .join("");
        assert!(!rendered_workspace_dialog.contains(workspace.to_str().unwrap()));
        assert!(rendered_workspace_dialog.contains("input hidden"));
        press_enter(&mut app);

        let snapshot = app.detail.as_ref().expect("new session should open");
        let session_id = snapshot.session_id.clone();
        assert_eq!(snapshot.status, SessionStatus::Paused);
        assert!(snapshot.queued_messages.is_empty());
        assert!(
            !app.notice
                .as_deref()
                .unwrap()
                .contains(workspace.to_str().unwrap())
        );

        app.handle_key(KeyEvent::new(KeyCode::Char('m'), KeyModifiers::NONE));
        type_dialog_input(&mut app, "first line");
        app.handle_key(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::CONTROL));
        type_dialog_input(&mut app, "second line");
        press_enter(&mut app);

        type_dialog_input(&mut app, "profile-operator");
        press_enter(&mut app);
        type_dialog_input(&mut app, "plan");
        press_enter(&mut app);
        type_dialog_input(&mut app, "ask");
        press_enter(&mut app);
        type_dialog_input(&mut app, "provider-not-configured");
        press_enter(&mut app);
        type_dialog_input(&mut app, "model-not-configured");
        press_enter(&mut app);
        type_dialog_input(&mut app, "default");
        press_enter(&mut app);
        assert!(matches!(
            &app.dialog,
            super::DialogState::QueueMessage {
                stage: super::QueueStage::Confirm,
                ..
            }
        ));
        app.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));

        let snapshot = app.detail.as_ref().unwrap();
        assert_eq!(snapshot.session_id, session_id);
        assert_eq!(snapshot.status, SessionStatus::Paused);
        assert!(snapshot.active_message.is_none());
        assert_eq!(snapshot.queued_messages.len(), 1);
        assert_eq!(snapshot.queued_messages[0].text, "first line\nsecond line");
        assert_eq!(snapshot.queued_messages[0].origin, "tui");
        assert_eq!(
            snapshot.queued_messages[0].selection.profile,
            "profile-operator"
        );
        assert_eq!(snapshot.queued_messages[0].selection.work, WorkMode::Plan);
        assert_eq!(
            snapshot.queued_messages[0].selection.autonomy,
            Autonomy::Ask
        );
        assert_eq!(
            snapshot.queued_messages[0].selection.provider,
            "provider-not-configured"
        );
        assert_eq!(
            snapshot.queued_messages[0].selection.model,
            "model-not-configured"
        );
        assert_eq!(snapshot.queued_messages[0].selection.variant, "default");
        let queued_id = snapshot.queued_messages[0].id.clone();
        assert!(
            app.notice
                .as_deref()
                .unwrap()
                .contains("no provider or tools were started")
        );

        app.handle_key(KeyEvent::new(KeyCode::Char('e'), KeyModifiers::NONE));
        assert_eq!(app.events.len(), 2);
        assert!(app.events.iter().all(|event| {
            !matches!(
                &event.event,
                super::TuiEvent::Existing(DaemonSessionEvent::MessageStarted { .. })
            )
        }));
        assert!(matches!(
            &app.events[1].event,
            super::TuiEvent::Queued { message_id }
                if message_id == &queued_id
        ));

        shutdown.store(true, Ordering::Release);
        server_thread.join().unwrap();
        assert!(!socket_path.exists());
    }

    #[test]
    fn should_keep_selected_sessions_visible_in_an_80_by_24_viewport() {
        let directory = PrivateDir::new();
        let mut app = App::new(&directory.0.join("unused.sock"));
        app.sessions = (0..40)
            .map(|index| SessionSummary {
                session_id: format!("session-{index:02}"),
                status: SessionStatus::Paused,
                queued_count: 0,
                has_active_message: false,
                recovery_needs_revalidation: false,
                active_work_uncertain: false,
                attached_clients: 0,
                updated_at_ms: index,
            })
            .collect();
        app.attention = (0..10)
            .map(|index| AttentionItem {
                session_id: format!("session-{index:02}"),
                reason: AttentionReason::RecoveryReview,
                active_work_uncertain: false,
                updated_at_ms: index,
                event_sequence: index,
            })
            .collect();
        app.selected = Some(39);

        let (lines, selected_line) = super::overview_lines(&app);
        let selected_line = selected_line.unwrap();
        let scroll = super::overview_scroll(selected_line, 16) as usize;
        assert!(selected_line >= scroll);
        assert!(selected_line - scroll < 16);
        assert_eq!(
            lines
                .iter()
                .filter(|line| line.to_string().contains("; inspect sessions below"))
                .count(),
            1
        );

        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        terminal.draw(|frame| super::draw(frame, &app)).unwrap();
    }

    #[test]
    fn should_refresh_navigate_and_inspect_without_mutating_the_session() {
        let directory = PrivateDir::new();
        let database_path = directory.0.join("sessions.sqlite3");
        let mut registry = SessionRegistry::open(&database_path).unwrap();
        registry.create("session-1", 10).unwrap();
        let queued_messages = (0..20)
            .map(|index| message_with_id(format!("queued-{index:02}")))
            .collect::<Vec<_>>();
        for (index, message) in queued_messages.iter().cloned().enumerate() {
            registry
                .enqueue("session-1", message, 11 + index as i64)
                .unwrap();
        }
        let workspace_path = directory.0.join("workspace");
        fs::create_dir(&workspace_path).unwrap();
        fs::write(workspace_path.join("review.txt"), b"original content").unwrap();
        fs::write(workspace_path.join("line\nbreak.txt"), b"stat-only file").unwrap();
        fs::write(workspace_path.join("tab\tbreak.txt"), b"stat-only tab file").unwrap();
        fs::write(
            workspace_path.join("escape\u{1b}[31m.txt"),
            b"stat-only control file",
        )
        .unwrap();
        #[cfg(not(target_os = "macos"))]
        let non_utf8_path = {
            let name = std::ffi::OsString::from_vec(vec![
                b'n', 0xff, b'a', b'm', b'e', b'.', b't', b'x', b't',
            ]);
            let path = PathBuf::from(&name);
            fs::write(
                workspace_path.join(&path),
                b"synthetic TUI filename contents",
            )
            .unwrap();
            path
        };
        registry
            .create_with_workspace(
                "session-2",
                WorkspaceMetadata::capture(&workspace_path).unwrap(),
                8,
            )
            .unwrap();
        registry
            .observe_workspace_file_with_hash("session-2", "review.txt", 9)
            .unwrap();
        registry
            .observe_workspace_file("session-2", "line\nbreak.txt", 10)
            .unwrap();
        registry
            .observe_workspace_file("session-2", "tab\tbreak.txt", 11)
            .unwrap();
        registry
            .observe_workspace_file("session-2", "escape\u{1b}[31m.txt", 12)
            .unwrap();
        #[cfg(not(target_os = "macos"))]
        registry
            .observe_workspace_file("session-2", &non_utf8_path, 13)
            .unwrap();
        drop(registry);
        fs::write(workspace_path.join("review.txt"), b"changed content").unwrap();

        let mut runtime = DaemonRuntime::open(&database_path, 20).unwrap();
        let socket_path = directory.0.join("daemon.sock");
        let server = IpcServer::bind(&socket_path).unwrap();
        let shutdown = Arc::new(AtomicBool::new(false));
        let server_shutdown = Arc::clone(&shutdown);
        let server_thread = thread::spawn(move || {
            server
                .serve_until(&mut runtime, server_shutdown.as_ref())
                .unwrap();
        });

        let mut app = App::new(&socket_path);
        app.refresh();
        assert_eq!(app.sessions.len(), 2);
        assert!(app.attention.is_empty());
        assert_eq!(app.sessions[0].status, SessionStatus::Paused);

        app.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        assert_eq!(app.selected, Some(1));
        let selected_session_id = app.sessions[app.selected.unwrap()].session_id.clone();
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.detail.as_ref().unwrap().session_id, selected_session_id);
        app.handle_key(KeyEvent::new(KeyCode::Char('v'), KeyModifiers::NONE));
        let review = app
            .workspace_review
            .as_ref()
            .unwrap_or_else(|| panic!("workspace review missing: {:?}", app.error));
        #[cfg(not(target_os = "macos"))]
        assert_eq!(review.files.len(), 5);
        #[cfg(target_os = "macos")]
        assert_eq!(review.files.len(), 4);
        assert_eq!(review.files[0].path, "review.txt");
        assert_eq!(review.files[0].status, WorkspaceFileReviewStatus::Changed);
        assert_eq!(review.files[1].path, "line\nbreak.txt");
        assert_eq!(review.files[1].status, WorkspaceFileReviewStatus::Unchanged);
        assert_eq!(review.files[2].path, "tab\tbreak.txt");
        assert_eq!(review.files[2].status, WorkspaceFileReviewStatus::Unchanged);
        assert_eq!(review.files[3].path, "escape\u{1b}[31m.txt");
        assert_eq!(review.files[3].status, WorkspaceFileReviewStatus::Unchanged);
        #[cfg(not(target_os = "macos"))]
        let safe_non_utf8_name = {
            let safe_name = non_utf8_path.to_string_lossy();
            assert_eq!(review.files[4].path, safe_name);
            assert_eq!(review.files[4].status, WorkspaceFileReviewStatus::Unchanged);
            safe_name
        };
        let detail = super::detail_lines(
            app.detail.as_ref().unwrap(),
            app.workspace_review.as_ref(),
            app.selected_review_file,
            &app.dialog,
            app.notice.as_deref(),
            None,
        );
        assert!(
            detail
                .iter()
                .any(|line| line.to_string().contains("review.txt"))
        );
        assert!(
            detail
                .iter()
                .any(|line| line.to_string().contains("changed"))
        );
        assert!(
            detail
                .iter()
                .any(|line| line.to_string().contains("line\\nbreak.txt"))
        );
        assert!(
            detail
                .iter()
                .any(|line| line.to_string().contains("tab\\tbreak.txt"))
        );
        assert!(
            detail
                .iter()
                .any(|line| line.to_string().contains("escape\\u{1b}[31m.txt"))
        );
        #[cfg(not(target_os = "macos"))]
        assert!(
            detail
                .iter()
                .any(|line| { line.to_string().contains(safe_non_utf8_name.as_ref()) })
        );
        assert!(
            detail
                .iter()
                .all(|line| !line.to_string().contains("synthetic TUI filename contents"))
        );
        assert!(detail.iter().all(|line| {
            !line
                .to_string()
                .contains(workspace_path.to_string_lossy().as_ref())
        }));
        assert!(
            detail
                .iter()
                .all(|line| !line.to_string().contains('\u{1b}'))
        );
        assert!(
            detail
                .iter()
                .any(|line| line.to_string().contains("does not authorize resuming"))
        );
        let mut review_terminal = Terminal::new(TestBackend::new(100, 30)).unwrap();
        review_terminal
            .draw(|frame| super::draw(frame, &app))
            .unwrap();
        let rendered = review_terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<Vec<_>>()
            .join("");
        assert!(rendered.contains("line\\nbreak.txt"));
        assert!(rendered.contains("tab\\tbreak.txt"));
        assert!(rendered.contains("escape\\u{1b}[31m.txt"));
        #[cfg(not(target_os = "macos"))]
        assert!(rendered.contains(safe_non_utf8_name.as_ref()));
        assert!(rendered.contains("changed"));
        assert!(rendered.contains("unchanged"));
        assert!(!rendered.contains('\n'));
        assert!(!rendered.contains('\t'));
        assert!(!rendered.contains('\u{1b}'));
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        let session_one_index = app
            .sessions
            .iter()
            .position(|session| session.session_id == "session-1")
            .unwrap();
        if app.selected.unwrap() < session_one_index {
            app.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        } else if app.selected.unwrap() > session_one_index {
            app.handle_key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
        }
        assert_eq!(app.sessions[app.selected.unwrap()].session_id, "session-1");

        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(
            app.detail.as_ref().unwrap().queued_messages,
            queued_messages
        );
        assert!(app.error.is_none());
        app.handle_key(KeyEvent::new(KeyCode::Char('e'), KeyModifiers::NONE));
        assert!(app.event_mode);
        assert_eq!(app.events.len(), 16);
        assert!(app.event_has_more);
        let first_page_last_sequence = app.events.last().unwrap().sequence;
        app.handle_key(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE));
        assert_eq!(app.events.len(), 21);
        assert!(!app.event_has_more);
        assert_eq!(app.events[16].sequence, first_page_last_sequence + 1);
        assert!(
            app.events
                .windows(2)
                .all(|pair| pair[1].sequence == pair[0].sequence + 1)
        );
        app.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        assert_eq!(app.detail_scroll, 1);
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        terminal.draw(|frame| super::draw(frame, &app)).unwrap();
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(!app.event_mode);
        assert!(app.detail.is_some());
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(app.detail.is_none());

        app.handle_key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE));
        assert_eq!(app.sessions[0].attached_clients, 0);
        let registry = SessionRegistry::open(&database_path).unwrap();
        let session = registry.get("session-1").unwrap();
        assert_eq!(
            session.status,
            carapana_storage::StoredSessionStatus::Paused
        );
        assert_eq!(session.queued_messages, queued_messages);
        let reviewed_session = registry.get("session-2").unwrap();
        #[cfg(not(target_os = "macos"))]
        assert_eq!(reviewed_session.event_sequence, 6);
        #[cfg(target_os = "macos")]
        assert_eq!(reviewed_session.event_sequence, 5);
        assert!(!reviewed_session.recovery_needs_revalidation);

        shutdown.store(true, Ordering::Release);
        server_thread.join().unwrap();
        assert!(!socket_path.exists());
    }

    #[test]
    fn should_require_tui_acknowledgment_and_final_confirmation_to_resume_recovery() {
        let directory = PrivateDir::new();
        let database_path = directory.0.join("sessions.sqlite3");
        let workspace_path = directory.0.join("workspace");
        fs::create_dir(&workspace_path).unwrap();
        fs::write(workspace_path.join("source.txt"), b"original contents").unwrap();
        {
            let mut registry = SessionRegistry::open(&database_path).unwrap();
            registry
                .create_with_workspace(
                    "session-1",
                    WorkspaceMetadata::capture(&workspace_path).unwrap(),
                    10,
                )
                .unwrap();
            registry
                .observe_workspace_file_with_hash("session-1", "source.txt", 11)
                .unwrap();
            registry
                .enqueue("session-1", message_with_id("active-work"), 12)
                .unwrap();
            registry
                .enqueue("session-1", message_with_id("queued-work"), 13)
                .unwrap();
            registry.start_next("session-1", 14).unwrap();
        }
        fs::write(workspace_path.join("source.txt"), b"operator edit").unwrap();

        let mut runtime = DaemonRuntime::open(&database_path, 20).unwrap();
        assert_eq!(runtime.startup_recovered().len(), 1);
        let socket_path = directory.0.join("daemon.sock");
        let server = IpcServer::bind(&socket_path).unwrap();
        let shutdown = Arc::new(AtomicBool::new(false));
        let server_shutdown = Arc::clone(&shutdown);
        let server_thread = thread::spawn(move || {
            server
                .serve_until(&mut runtime, server_shutdown.as_ref())
                .unwrap();
        });

        let mut app = App::new(&socket_path);
        app.refresh();
        assert_eq!(app.attention.len(), 1);
        assert!(app.sessions[0].recovery_needs_revalidation);
        assert!(app.sessions[0].active_work_uncertain);
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        let snapshot = app.detail.as_ref().unwrap();
        assert_eq!(snapshot.status, SessionStatus::Paused);
        assert!(snapshot.recovery_needs_revalidation);
        assert!(snapshot.active_work_uncertain);
        assert_eq!(snapshot.active_message.as_ref().unwrap().id, "active-work");
        assert_eq!(snapshot.queued_messages[0].id, "queued-work");

        app.handle_key(KeyEvent::new(KeyCode::Char('v'), KeyModifiers::NONE));
        assert_eq!(
            app.workspace_review.as_ref().unwrap().files[0].status,
            WorkspaceFileReviewStatus::Changed
        );
        app.handle_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE));
        assert!(matches!(
            app.dialog,
            super::DialogState::AcknowledgePath { .. }
        ));
        app.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));
        let snapshot = app.detail.as_ref().unwrap();
        assert_eq!(snapshot.status, SessionStatus::Paused);
        assert!(snapshot.recovery_needs_revalidation);
        assert!(snapshot.active_work_uncertain);
        assert_eq!(snapshot.active_message.as_ref().unwrap().id, "active-work");
        assert_eq!(snapshot.queued_messages[0].id, "queued-work");
        assert_eq!(snapshot.event_sequence, 7);
        app.handle_key(KeyEvent::new(KeyCode::Char('R'), KeyModifiers::NONE));
        assert!(matches!(
            app.dialog,
            super::DialogState::ConfirmResume { .. }
        ));
        app.handle_key(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE));
        assert_eq!(app.detail.as_ref().unwrap().status, SessionStatus::Paused);
        app.handle_key(KeyEvent::new(KeyCode::Char('R'), KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));
        let snapshot = app.detail.as_ref().unwrap();
        assert_eq!(snapshot.status, SessionStatus::Active);
        assert!(!snapshot.recovery_needs_revalidation);
        assert!(!snapshot.active_work_uncertain);
        assert_eq!(snapshot.active_message.as_ref().unwrap().id, "active-work");
        assert_eq!(snapshot.queued_messages[0].id, "queued-work");
        assert!(app.attention.is_empty());

        let detail = super::detail_lines(
            snapshot,
            None,
            app.selected_review_file,
            &app.dialog,
            app.notice.as_deref(),
            None,
        );
        assert!(detail.iter().any(|line| {
            line.to_string()
                .contains("Recovery needs revalidation: false")
        }));
        assert!(
            detail
                .iter()
                .any(|line| line.to_string().contains("Active work uncertain: false"))
        );
        let mut terminal = Terminal::new(TestBackend::new(100, 30)).unwrap();
        terminal.draw(|frame| super::draw(frame, &app)).unwrap();
        let rendered = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<Vec<_>>()
            .join("");
        assert!(rendered.contains("v review"));
        assert!(rendered.contains("R resume"));
        assert!(rendered.contains("no provider or tool runner"));

        shutdown.store(true, Ordering::Release);
        server_thread.join().unwrap();
        let registry = SessionRegistry::open(&database_path).unwrap();
        let session = registry.get("session-1").unwrap();
        assert_eq!(
            session.status,
            carapana_storage::StoredSessionStatus::Active
        );
        assert!(!session.recovery_needs_revalidation);
        assert!(!session.active_work_uncertain);
        assert_eq!(session.active_message, Some(message_with_id("active-work")));
        assert_eq!(
            session.queued_messages,
            vec![message_with_id("queued-work")]
        );
        assert_eq!(session.event_sequence, 8);
    }
}
