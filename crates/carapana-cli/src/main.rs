use carapana_core::provider::{
    CancellationToken, ModelCapabilities, ProviderAdapter, ProviderEvent, ProviderMessage,
    ProviderMessageRole, ProviderRequest, ProviderStream, ResolvedModelSelection,
};
use carapana_openai::{
    ChatGptProvider, CredentialStore, authenticate, enable_plan_usage, load_fresh_account,
};
use clap::{Parser, Subcommand};
use futures_util::StreamExt;
use std::{
    error::Error,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::ExitCode,
    time::{SystemTime, UNIX_EPOCH},
};

const SMOKE_EXPECTED_RESPONSE: &str = "Carapana SIWC smoke test OK.";
const MAX_SMOKE_RESPONSE_BYTES: usize = 1024;

#[cfg(unix)]
mod chat;
#[cfg(unix)]
mod tracker;
#[cfg(unix)]
mod tui;
#[cfg(unix)]
mod web;
#[cfg(unix)]
mod work;

#[cfg(unix)]
use carapana_daemon::{DaemonService, IpcAttachment, ipc_request};
#[cfg(unix)]
use carapana_protocol::{
    DaemonRequest, DaemonResponse, Envelope, MAX_QUEUED_MESSAGE_BYTES, MessageOrigin, Selection,
};
#[cfg(unix)]
use carapana_storage::user_database_path;

#[derive(Parser)]
#[command(name = "carapanan", about = "Local Carapanã session client")]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Verify a fixed synthetic Linux sandbox fixture; this does not enable tools.
    SandboxProbe,
    /// Assess a caller-declared whole-request token count; does not send context.
    ContextBudget {
        #[arg(long)]
        window: u64,
        #[arg(long)]
        output_reserve: u64,
        /// Exact count or conservative upper bound declared for the entire request.
        #[arg(long, conflicts_with = "estimate")]
        upper_bound: Option<u64>,
        /// An estimate is never proof that the request fits.
        #[arg(long)]
        estimate: Option<u64>,
        /// Exit unsuccessfully unless the caller-declared upper bound fits.
        #[arg(long)]
        require_fit: bool,
    },
    /// Inspect built-in guidance manually; does not load skills into an agent.
    Skills {
        #[command(subcommand)]
        command: SkillCommands,
    },
    /// Run the local daemon until SIGINT or SIGTERM.
    Daemon,
    /// Create a paused session for an explicitly selected workspace.
    #[command(name = "create")]
    CreateSession {
        #[arg(long, value_name = "PATH")]
        workspace: PathBuf,
    },
    /// Queue one message from JSON on stdin; this does not start processing.
    Queue { session_id: String },
    /// Inspect one queue item at a consistent session version; output contains message content.
    QueueItem {
        session_id: String,
        #[arg(long, default_value_t = 0)]
        index: u64,
        #[arg(long)]
        expected_sequence: Option<i64>,
        /// Maximum serialized item bytes to assemble locally; does not alter stored data.
        #[arg(long)]
        max_bytes: usize,
    },
    /// Inspect a queued item's identity without returning text or selection.
    QueueIdentity {
        session_id: String,
        #[arg(long)]
        index: u64,
        #[arg(long)]
        expected_sequence: Option<i64>,
    },
    /// List a bounded, versioned page of queue identities without message content.
    QueueIdentities {
        session_id: String,
        #[arg(long, default_value_t = 0)]
        index: u64,
        #[arg(long)]
        expected_sequence: Option<i64>,
        /// Maximum number of identities in the page (1 through 64).
        #[arg(long)]
        limit: u8,
        /// Use the newer single-page IPC operation; omit for compatibility with older daemons.
        #[arg(long)]
        ipc_page: bool,
        /// Display a terminal-safe human-readable page instead of JSON.
        #[arg(long)]
        text: bool,
    },
    /// Remove a queued message only if the inspected session sequence still matches.
    QueueRemove {
        session_id: String,
        message_id: String,
        #[arg(long)]
        expected_sequence: i64,
    },
    /// Read one page of queue-change metadata without message text or selections.
    QueueHistory {
        session_id: String,
        #[arg(long, default_value_t = 0)]
        after: i64,
        /// Include historical pause outcomes using the newer opt-in IPC feed.
        #[arg(long)]
        pause_outcomes: bool,
        /// Show a human-readable page instead of JSON.
        #[arg(long)]
        text: bool,
        /// Filter this page by exact message ID; pagination still covers all session events.
        #[arg(long)]
        message_id: Option<String>,
    },
    /// Inspect event types and sequence numbers without attaching or exposing event payloads.
    QueueTimeline {
        session_id: String,
        #[arg(long, default_value_t = 0)]
        after: i64,
        /// Display a human-readable page instead of JSON.
        #[arg(long)]
        text: bool,
        /// Filter this page by event type; the cursor still covers all events.
        #[arg(long)]
        event_type: Option<String>,
    },
    /// Edit queued work from a private draft file, retained on success or failure.
    QueueEdit {
        session_id: String,
        message_id: String,
        #[arg(long)]
        expected_sequence: i64,
        #[arg(long, value_name = "PATH")]
        draft_file: PathBuf,
    },
    /// Move a queued message before another message or to the end, using a snapshot sequence.
    QueueMove {
        session_id: String,
        message_id: String,
        #[arg(long, required_unless_present = "end", conflicts_with = "end")]
        before: Option<String>,
        #[arg(long, required_unless_present = "before")]
        end: bool,
        #[arg(long)]
        expected_sequence: i64,
    },
    /// Mark an idle, paused session as hibernated without changing its queue.
    Hibernate { session_id: String },
    /// Wake a hibernated session into the paused state without starting work.
    Wake { session_id: String },
    /// List persisted sessions from the running daemon.
    Sessions {
        #[arg(long)]
        json: bool,
    },
    /// List sessions that need operator attention.
    Attention {
        #[arg(long)]
        json: bool,
        /// Include paused failures, incomplete validation, and pending approvals.
        #[arg(long)]
        extended: bool,
    },
    /// Review explicitly observed workspace files without changing the session.
    ReviewWorkspace {
        session_id: String,
        #[arg(long)]
        json: bool,
    },
    /// Explicitly acknowledge one changed, missing, or too-large recovery path.
    AcknowledgeRecoveryPath {
        session_id: String,
        path: String,
        #[arg(long)]
        confirm: bool,
    },
    /// Resume recovered active work after fresh review and explicit confirmation.
    ResumeRecovered {
        session_id: String,
        #[arg(long)]
        confirm: bool,
    },
    /// Inspect a session snapshot and optionally read events after a cursor.
    Show {
        session_id: String,
        #[arg(long)]
        json: bool,
        #[arg(long)]
        events_after: Option<i64>,
    },
    /// Allow this session to share later context with one provider. Nothing is sent.
    ConfirmProviderShare {
        session_id: String,
        provider: String,
    },
    /// Forget that allowance for one provider. Nothing is sent.
    RevokeProviderShare {
        session_id: String,
        provider: String,
    },
    /// Decide whether one queued message could be sent. The text is not printed.
    AssessQueuedTurn {
        session_id: String,
        message_id: String,
    },
    /// Inspect the persisted pause reason and event sequence without changing the session.
    PauseReason {
        session_id: String,
        /// Reject a response from a different session event sequence.
        #[arg(long)]
        expected_sequence: Option<i64>,
    },
    /// Hand approved tasks to external agents, verify them and keep evidence.
    #[cfg(unix)]
    #[command(subcommand)]
    Work(work::WorkCommands),
    /// Talk to Claude Code or OpenCode, with your own accounts, in this folder.
    #[cfg(unix)]
    Chat(chat::ChatArgs),
    /// Use the conversations and cards from a browser, on this computer or on a paired phone.
    #[cfg(unix)]
    #[command(subcommand)]
    Web(web::WebCommands),
    /// Connect the work tracker whose issues become cards.
    #[cfg(unix)]
    #[command(subcommand)]
    Tracker(tracker::TrackerCommands),
    /// Open the terminal client for session management, inspection, and gated recovery actions.
    Tui,
    /// Sign in to ChatGPT and use its eligible plan without configuring an API key.
    #[command(subcommand, name = "chatgpt")]
    ChatGpt(ChatGptCommands),
}

#[derive(Subcommand)]
enum SkillCommands {
    /// List the available manual references.
    List,
    /// Show an available manual reference.
    Show { name: String },
    /// Suggest available manual references for explicit topics only.
    Match {
        /// Repeat for each explicit topic (for example: testing, integration, or smoke).
        #[arg(long, required = true)]
        topic: Vec<String>,
    },
}

#[derive(Subcommand)]
enum ChatGptCommands {
    /// Register a new ChatGPT account or reauthorize an existing registration.
    SignIn {
        #[arg(long, value_name = "CLIENT_ID")]
        client_id: Option<String>,
        /// Explicitly request consent again for ChatGPT-plan usage on an existing registration.
        #[arg(long)]
        enable_plan_usage: bool,
    },
    /// List locally saved ChatGPT registrations without displaying credentials.
    Accounts {
        #[arg(long)]
        json: bool,
    },
    /// List models visible to one saved ChatGPT account.
    Models {
        #[arg(long, value_name = "CLIENT_ID")]
        client_id: String,
    },
    /// Install that account's model list for later assessment. No session text is sent.
    InstallCatalog {
        #[arg(long, value_name = "CLIENT_ID")]
        client_id: String,
    },
    /// Send one fixed synthetic prompt to the selected model; no session or workspace context is sent.
    SmokeTest {
        #[arg(long, value_name = "CLIENT_ID")]
        client_id: String,
        #[arg(long, value_name = "MODEL")]
        model: String,
        /// Confirm one real remote inference request using the selected account's ChatGPT plan.
        #[arg(long)]
        confirm_remote: bool,
    },
}

#[cfg(unix)]
fn socket_path() -> Result<std::path::PathBuf, Box<dyn Error>> {
    Ok(user_database_path()?.with_file_name("daemon.sock"))
}

#[cfg(unix)]
fn run_daemon() -> Result<(), Box<dyn Error>> {
    use std::sync::{Arc, atomic::AtomicBool};

    let now_ms = i64::try_from(SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis())?;
    let mut service = DaemonService::open_user(now_ms)?;
    let shutdown = Arc::new(AtomicBool::new(false));
    signal_hook::flag::register(signal_hook::consts::SIGINT, Arc::clone(&shutdown))?;
    signal_hook::flag::register(signal_hook::consts::SIGTERM, Arc::clone(&shutdown))?;
    eprintln!(
        "Carapanã daemon listening on {}",
        service.socket_path().display()
    );
    service.serve_until(&shutdown)?;
    Ok(())
}

#[cfg(unix)]
fn operator_effect<T>(
    operator: &carapana_core::command_approval::LocalOperatorDesk,
    workspace: &str,
    task: &str,
    action: &'static str,
    subject: &str,
    effect: impl FnOnce() -> T,
) -> Result<T, Box<dyn Error>> {
    match operator.confirm_operator(action, subject) {
        Ok(grant) => carapana_core::command_approval::with_operator_grant(
            operator, grant, workspace, task, action, subject, effect,
        ),
        Err(_) => carapana_core::command_approval::with_local_control(
            operator, workspace, task, action, subject, effect,
        ),
    }
    .map_err(|_| "local control rejected this confirmation; nothing was sent".into())
}

#[cfg(unix)]
fn run_client(
    command: Commands,
    path: &Path,
    output: &mut impl Write,
) -> Result<(), Box<dyn Error>> {
    let operator = carapana_core::command_approval::LocalOperatorDesk::mint();
    match command {
        Commands::Daemon => unreachable!("daemon command is handled before client dispatch"),
        Commands::Tui => return tui::run(path),
        Commands::Chat(_) => unreachable!("chat is handled before IPC dispatch"),
        Commands::Web(_) => unreachable!("web is handled before IPC dispatch"),
        Commands::Tracker(_) => unreachable!("tracker is handled before IPC dispatch"),
        Commands::Work(_) => unreachable!("work commands are handled before IPC dispatch"),
        Commands::ChatGpt(_) => unreachable!("ChatGPT commands are handled before IPC dispatch"),
        Commands::SandboxProbe => unreachable!("sandbox probe is handled before IPC dispatch"),
        Commands::ContextBudget { .. } => {
            unreachable!("context budget is handled before IPC dispatch")
        }
        Commands::Skills { .. } => unreachable!("skills are handled before IPC dispatch"),
        Commands::CreateSession { workspace } => {
            let workspace = if workspace.is_absolute() {
                workspace
            } else {
                std::env::current_dir()?.join(workspace)
            };
            let workspace_path = workspace.to_str().ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "workspace path must be valid UTF-8",
                )
            })?;
            let response = operator_effect(
                &operator,
                workspace_path,
                "create-session",
                "create-session",
                workspace_path,
                || {
                    ipc_request(
                        path,
                        Envelope::new(DaemonRequest::CreateSession {
                            workspace_path: workspace_path.to_owned(),
                        }),
                    )
                },
            )?
            .map_err(|_| "session creation request failed; outcome may be uncertain; inspect sessions before retry")?;
            match response.payload {
                DaemonResponse::SessionCreated { session_id } if !session_id.trim().is_empty() => {
                    let session_id = terminal_field(&session_id);
                    writeln!(
                        output,
                        "Created paused session {session_id}. No provider or tools were started."
                    )?;
                }
                DaemonResponse::Error { code } => {
                    return Err(format!("daemon reported session creation error: {code:?}; outcome may be uncertain; inspect sessions before retry").into());
                }
                _ => return Err("incompatible session-creation response; outcome may be uncertain; inspect sessions before retry".into()),
            }
        }
        Commands::Queue { session_id } => {
            let (text, selection) = read_queue_input()?;
            let response = operator_effect(
                &operator,
                &session_id,
                "enqueue",
                "enqueue",
                &session_id,
                || {
                    ipc_request(
                        path,
                        Envelope::new(DaemonRequest::EnqueueMessage {
                            session_id: session_id.clone(),
                            text,
                            selection,
                            origin: MessageOrigin::Cli,
                        }),
                    )
                },
            )?
            .map_err(|_| "enqueue request failed; outcome may be uncertain; inspect session before retry")?;
            match response.payload {
                DaemonResponse::MessageQueued {
                    session_id: response_session_id,
                    message_id,
                } if response_session_id == session_id && !message_id.trim().is_empty() => {
                    let session_id = terminal_field(&session_id);
                    let message_id = terminal_field(&message_id);
                    writeln!(
                        output,
                        "Queued message {message_id} for session {session_id}. No provider or tools were started by this request."
                    )?;
                }
                DaemonResponse::Error { code } => {
                    return Err(format!("daemon reported enqueue error: {code:?}; outcome may be uncertain; inspect session before retry").into());
                }
                _ => return Err("incompatible enqueue response; outcome may be uncertain; inspect session before retry".into()),
            }
        }
        Commands::QueueItem {
            session_id,
            index,
            expected_sequence,
            max_bytes,
        } => {
            let page = match carapana_daemon::read_queue_item(path, &session_id, index, expected_sequence, max_bytes) {
                Ok(page) => page,
                Err(carapana_daemon::QueueItemReadError::NotQueued) if index == 0 || expected_sequence.is_some() => {
                    let response = ipc_request(path, Envelope::new(DaemonRequest::QueueItemPage {
                        session_id, index, expected_sequence,
                    })).map_err(|_| "empty queue inspection failed; inspect again")?;
                    match response.payload {
                        DaemonResponse::QueueItemPage { result: carapana_protocol::QueueItemPageResult::Page {
                            event_sequence, index: returned_index, item: None, has_more: false,
                        } } if event_sequence > 0 && returned_index == index && expected_sequence.is_none_or(|expected| expected == event_sequence) => {
                            write_json_value(output, &serde_json::json!({"event_sequence": event_sequence, "index": index, "has_more": false}), true)?;
                            writeln!(output)?;
                            return Ok(());
                        }
                        _ => return Err("empty queue inspection conflicted or returned an incompatible response; inspect again".into()),
                    }
                }
                Err(error) => return Err(format!("queue item inspection failed: {error:?}; inspect again from index zero after a conflict").into()),
            };
            write_json_value(
                output,
                &serde_json::json!({"event_sequence": page.event_sequence, "index": index, "item": page.item, "has_more": page.has_more_items}),
                true,
            )?;
            writeln!(output)?;
        }
        Commands::QueueIdentities {
            session_id,
            index,
            expected_sequence,
            limit,
            ipc_page,
            text,
        } => {
            use carapana_protocol::QueueItemIdentityResult as Identity;
            if limit == 0
                || limit > 64
                || expected_sequence.is_some_and(|sequence| sequence <= 0)
                || (index != 0 && expected_sequence.is_none())
            {
                return Err("queue identity page requires limit 1..=64 and a positive sequence for continuation".into());
            }
            if ipc_page {
                let page = carapana_daemon::read_queue_identities_page(
                    path,
                    &session_id,
                    index,
                    expected_sequence,
                    limit,
                )
                .map_err(|error| {
                    use carapana_daemon::QueueIdentitiesReadError;
                    let guidance = match &error {
                        QueueIdentitiesReadError::Conflict => "restart inspection at index zero",
                        QueueIdentitiesReadError::IdentityTooLarge => "identity exceeds the page budget; stored data was not changed",
                        QueueIdentitiesReadError::InvalidCursor => "check the index, sequence and limit",
                        QueueIdentitiesReadError::InvalidPage | QueueIdentitiesReadError::Ipc(_) => "inspect the daemon and retry explicitly; no automatic fallback was attempted",
                    };
                    format!("queue identity IPC page unavailable: {error:?}; no page returned; {guidance}")
                })?;
                let next_index = page
                    .index
                    .checked_add(u64::try_from(page.message_ids.len())?)
                    .ok_or("queue identity cursor overflow")?;
                if text {
                    write_identity_page_text(
                        output,
                        page.event_sequence,
                        page.index,
                        &page.message_ids,
                        page.has_more,
                    )?;
                    return Ok(());
                }
                let mut result = serde_json::json!({"event_sequence": page.event_sequence, "index": page.index, "message_ids": page.message_ids, "has_more": page.has_more});
                if page.has_more {
                    result["next_index"] = serde_json::json!(next_index);
                }
                write_json_value(output, &result, true)?;
                writeln!(output)?;
                return Ok(());
            }
            let mut sequence = expected_sequence;
            let mut cursor = index;
            let mut ids = Vec::new();
            let mut seen = std::collections::HashSet::new();
            let has_more = loop {
                let request = match sequence {
                    Some(value) => DaemonRequest::QueueItemIdentity {
                        session_id: session_id.clone(),
                        index: cursor,
                        expected_sequence: value,
                    },
                    None => DaemonRequest::QueueHeadIdentity {
                        session_id: session_id.clone(),
                    },
                };
                let response = ipc_request(path, Envelope::new(request))
                    .map_err(|_| "queue identity page unavailable; no page returned")?;
                match response.payload {
                    DaemonResponse::QueueItemIdentity {
                        result: Identity::Empty { event_sequence },
                    } if sequence.is_none()
                        && cursor == 0
                        && event_sequence > 0
                        && ids.is_empty() =>
                    {
                        sequence = Some(event_sequence);
                        break false;
                    }
                    DaemonResponse::QueueItemIdentity {
                        result:
                            Identity::Found {
                                event_sequence,
                                index: returned_index,
                                message_id,
                                has_more,
                            },
                    } if event_sequence > 0
                        && sequence.is_none_or(|value| value == event_sequence)
                        && returned_index == cursor
                        && !message_id.trim().is_empty() =>
                    {
                        if !seen.insert(message_id.clone()) {
                            return Err("duplicate queue identity; no page returned".into());
                        }
                        sequence = Some(event_sequence);
                        ids.push(message_id);
                        if !has_more || ids.len() == usize::from(limit) {
                            break has_more;
                        }
                        cursor = cursor
                            .checked_add(1)
                            .ok_or("queue identity cursor overflow; no page returned")?;
                    }
                    _ => {
                        return Err(
                            "queue identity page changed or is incompatible; no page returned"
                                .into(),
                        );
                    }
                }
            };
            let sequence = sequence.ok_or("queue identity page has no sequence")?;
            if text {
                write_identity_page_text(output, sequence, index, &ids, has_more)?;
                return Ok(());
            }
            let mut page = serde_json::json!({"event_sequence": sequence, "index": index, "message_ids": ids, "has_more": has_more});
            if has_more {
                let next = cursor
                    .checked_add(1)
                    .ok_or("queue identity cursor overflow; no page returned")?;
                page["next_index"] = serde_json::json!(next);
            }
            write_json_value(output, &page, true)?;
            writeln!(output)?;
        }
        Commands::QueueIdentity {
            session_id,
            index,
            expected_sequence,
        } => {
            let request = match expected_sequence {
                Some(sequence) if sequence > 0 => DaemonRequest::QueueItemIdentity {
                    session_id,
                    index,
                    expected_sequence: sequence,
                },
                None if index == 0 => DaemonRequest::QueueHeadIdentity { session_id },
                _ => {
                    return Err(
                        "queue identity requires a positive sequence except at index zero".into(),
                    );
                }
            };
            let response = ipc_request(path, Envelope::new(request))
                .map_err(|_| "queue identity inspection failed; inspect again")?;
            match response.payload {
                DaemonResponse::QueueItemIdentity {
                    result: carapana_protocol::QueueItemIdentityResult::Empty { event_sequence },
                } if index == 0 && expected_sequence.is_none() && event_sequence > 0 => {
                    write_json_value(
                        output,
                        &serde_json::json!({"event_sequence": event_sequence, "index": 0, "has_more": false}),
                        true,
                    )?;
                    writeln!(output)?;
                }
                DaemonResponse::QueueItemIdentity {
                    result:
                        carapana_protocol::QueueItemIdentityResult::Found {
                            event_sequence,
                            index: returned_index,
                            message_id,
                            has_more,
                        },
                } if event_sequence > 0
                    && expected_sequence.is_none_or(|expected| event_sequence == expected)
                    && returned_index == index
                    && !message_id.trim().is_empty() =>
                {
                    write_json_value(
                        output,
                        &serde_json::json!({"event_sequence": event_sequence, "index": index, "message_id": message_id, "has_more": has_more}),
                        true,
                    )?;
                    writeln!(output)?;
                }
                DaemonResponse::QueueItemIdentity {
                    result: carapana_protocol::QueueItemIdentityResult::Conflict,
                } => return Err("queue identity conflict; restart inspection".into()),
                DaemonResponse::QueueItemIdentity {
                    result: carapana_protocol::QueueItemIdentityResult::InvalidCursor,
                } => return Err("invalid queue identity cursor".into()),
                DaemonResponse::QueueItemIdentity {
                    result: carapana_protocol::QueueItemIdentityResult::IdentityTooLarge,
                } => return Err("queue identity exceeds IPC frame".into()),
                _ => return Err("incompatible queue identity response; inspect again".into()),
            }
        }
        Commands::QueueRemove {
            session_id,
            message_id,
            expected_sequence,
        } => {
            let response = operator_effect(
                &operator,
                &session_id,
                "queue-remove",
                "remove",
                &message_id,
                || {
                    ipc_request(
                        path,
                        Envelope::new(DaemonRequest::RemoveQueuedMessage {
                            session_id: session_id.clone(),
                            message_id: message_id.clone(),
                            expected_sequence,
                        }),
                    )
                },
            )?
            .map_err(|_| "queue removal request failed; outcome may be uncertain; inspect session before retry")?;
            match response.payload {
                DaemonResponse::QueueRemoval {
                    result: carapana_protocol::QueueRemovalResult::Removed { event_sequence },
                } if expected_sequence.checked_add(1) == Some(event_sequence) => {
                    writeln!(
                        output,
                        "Queued message removed. Event sequence: {event_sequence}. No work was started."
                    )?;
                }
                DaemonResponse::QueueRemoval {
                    result: carapana_protocol::QueueRemovalResult::Conflict,
                } => return Err("session changed; refresh before removing queued work".into()),
                DaemonResponse::QueueRemoval {
                    result: carapana_protocol::QueueRemovalResult::NotQueued,
                } => return Err("message is not queued".into()),
                DaemonResponse::Error { code } => {
                    return Err(format!("daemon reported queue removal error: {code:?}; outcome may be uncertain; inspect session before retry").into());
                }
                _ => return Err("incompatible queue-removal response; outcome may be uncertain; inspect session before retry".into()),
            }
        }
        Commands::QueueTimeline {
            session_id,
            after,
            text,
            event_type,
        } => {
            if event_type
                .as_deref()
                .is_some_and(|kind| !is_known_timeline_event_type(kind))
            {
                return Err("invalid timeline event type".into());
            }
            let mut batch = read_queue_timeline(path, &session_id, after)?;
            if let Some(kind) = event_type {
                batch.events.retain(|event| event.event_type == kind);
            }
            if text {
                writeln!(output, "Sequence\tOccurred at (unix ms)\tEvent")?;
                for event in &batch.events {
                    writeln!(
                        output,
                        "{}\t{}\t{}",
                        event.sequence,
                        event.occurred_at_ms,
                        terminal_field(&event.event_type)
                    )?;
                }
                writeln!(
                    output,
                    "Next sequence: {} · More: {}",
                    batch.next_sequence, batch.has_more
                )?;
            } else {
                write_json_value(output, &serde_json::to_value(batch)?, true)?;
                writeln!(output)?;
            }
        }
        Commands::QueueHistory {
            session_id,
            after,
            pause_outcomes,
            text,
            message_id,
        } => {
            use carapana_protocol::{
                DaemonSessionEvent, PauseOutcomeEvent, QueueAwareEvent, QueueEditEvent,
                QueueMoveEvent,
            };
            enum HistoryEvent {
                Existing(QueueEditEvent),
                PausedForOutcome {
                    message_id: String,
                    outcome: carapana_protocol::Outcome,
                },
            }
            let mut attachment = IpcAttachment::attach(path, session_id)?;
            let (records, next_sequence, has_more) = if pause_outcomes {
                let batch = attachment.events_after_with_pause_outcomes(after)?;
                let mut records = Vec::new();
                for record in batch.events {
                    let event = match record.event {
                        PauseOutcomeEvent::Existing { event } => HistoryEvent::Existing(event),
                        PauseOutcomeEvent::PausedForOutcome {
                            message_id,
                            outcome,
                        } => HistoryEvent::PausedForOutcome {
                            message_id,
                            outcome,
                        },
                    };
                    records.push((record.sequence, record.occurred_at_ms, event));
                }
                (records, batch.next_sequence, batch.has_more)
            } else {
                let batch = attachment.events_after_with_queue_edits(after)?;
                let mut records = Vec::new();
                for record in batch.events {
                    records.push((
                        record.sequence,
                        record.occurred_at_ms,
                        HistoryEvent::Existing(record.event),
                    ));
                }
                (records, batch.next_sequence, batch.has_more)
            };
            attachment.detach()?;
            let mut events = Vec::new();
            for (sequence, occurred_at_ms, event) in records {
                let event = match event {
                    HistoryEvent::Existing(event) => event,
                    HistoryEvent::PausedForOutcome {
                        message_id,
                        outcome,
                    } => {
                        events.push(serde_json::json!({"sequence":sequence, "occurred_at_ms":occurred_at_ms, "type":"message_paused_for_outcome", "message_id":message_id, "outcome":outcome}));
                        continue;
                    }
                };
                if matches!(
                    event,
                    QueueEditEvent::Existing {
                        event: QueueMoveEvent::Existing {
                            event: QueueAwareEvent::Existing {
                                event: DaemonSessionEvent::Paused,
                            },
                        },
                    }
                ) {
                    events.push(serde_json::json!({"sequence":sequence, "occurred_at_ms":occurred_at_ms, "type":"session_paused"}));
                    continue;
                }
                let (kind, message_id, before, outcome) = match event {
                    QueueEditEvent::MessageEdited { message } => {
                        ("message_edited", message.id, None, None)
                    }
                    QueueEditEvent::Existing {
                        event:
                            QueueMoveEvent::MessageMoved {
                                message_id,
                                before_message_id,
                            },
                    } => ("message_moved", message_id, before_message_id, None),
                    QueueEditEvent::Existing {
                        event:
                            QueueMoveEvent::Existing {
                                event: QueueAwareEvent::MessageRemoved { message_id },
                            },
                    } => ("message_removed", message_id, None, None),
                    QueueEditEvent::Existing {
                        event:
                            QueueMoveEvent::Existing {
                                event:
                                    QueueAwareEvent::Existing {
                                        event: DaemonSessionEvent::MessageQueued { message },
                                    },
                            },
                    } => ("message_queued", message.id, None, None),
                    QueueEditEvent::Existing {
                        event:
                            QueueMoveEvent::Existing {
                                event:
                                    QueueAwareEvent::Existing {
                                        event: DaemonSessionEvent::MessageStarted { message_id },
                                    },
                            },
                    } => ("message_started", message_id, None, None),
                    QueueEditEvent::Existing {
                        event:
                            QueueMoveEvent::Existing {
                                event:
                                    QueueAwareEvent::Existing {
                                        event:
                                            DaemonSessionEvent::Completed {
                                                message_id,
                                                outcome,
                                            },
                                    },
                            },
                    } => ("message_outcome", message_id, None, Some(outcome)),
                    _ => continue,
                };
                let mut item = serde_json::json!({"sequence":sequence, "occurred_at_ms":occurred_at_ms, "type":kind, "message_id":message_id});
                if let Some(before) = before {
                    item["before_message_id"] = serde_json::Value::String(before);
                }
                if let Some(outcome) = outcome {
                    item["outcome"] = serde_json::to_value(outcome)?;
                }
                events.push(item);
            }
            if let Some(message_id) = message_id.as_deref() {
                events.retain(|event| event["message_id"].as_str() == Some(message_id));
            }
            if text {
                if events.is_empty() {
                    writeln!(output, "No queue events on this page.")?;
                } else {
                    writeln!(output, "Sequence\tOccurred at (unix ms)\tEvent")?;
                }
                for event in &events {
                    if let (Some(sequence), Some(occurred_at), Some(kind)) = (
                        event["sequence"].as_i64(),
                        event["occurred_at_ms"].as_i64(),
                        event["type"].as_str(),
                    ) {
                        write!(
                            output,
                            "{sequence}\t{occurred_at}\t{}",
                            terminal_field(kind)
                        )?;
                        for field in ["message_id", "before_message_id", "outcome"] {
                            if let Some(value) = event[field].as_str() {
                                write!(output, "\t{field}={}", terminal_field(value))?;
                            }
                        }
                        if kind == "message_moved" && event.get("before_message_id").is_none() {
                            write!(output, "\tdestination=end")?;
                        }
                        writeln!(output)?;
                    }
                }
                writeln!(output, "Next sequence: {next_sequence} · More: {has_more}")?;
            } else {
                write_json_value(
                    output,
                    &serde_json::json!({"events":events, "next_sequence":next_sequence, "has_more":has_more}),
                    false,
                )?;
                writeln!(output)?;
            }
        }
        Commands::QueueEdit {
            session_id,
            message_id,
            expected_sequence,
            draft_file,
        } => {
            let (text, selection) = read_queue_draft(&draft_file)?;
            let response = operator_effect(
                &operator,
                &session_id,
                "queue-edit",
                "edit",
                &message_id,
                || {
                    ipc_request(
                        path,
                        Envelope::new(DaemonRequest::EditQueuedMessage {
                            session_id: session_id.clone(),
                            message_id: message_id.clone(),
                            text,
                            selection,
                            expected_sequence,
                        }),
                    )
                },
            )?
            .map_err(|_| "edit request failed; outcome may be uncertain; draft file was not changed; inspect session before retry")?;
            match response.payload {
                DaemonResponse::QueueEdit { result: carapana_protocol::QueueEditResult::Edited { event_sequence } } if expected_sequence.checked_add(1) == Some(event_sequence) => {
                    writeln!(output, "Queued message edited. Event sequence: {event_sequence}. Draft file retained; no work was started.")?;
                }
                DaemonResponse::QueueEdit { result: carapana_protocol::QueueEditResult::Conflict | carapana_protocol::QueueEditResult::NotQueued } => return Err("session changed or message is no longer queued; draft file retained; inspect session before requeueing".into()),
                DaemonResponse::QueueEdit { result: carapana_protocol::QueueEditResult::NoChange } => return Err("queued message is unchanged; draft file retained".into()),
                DaemonResponse::QueueEdit { result: carapana_protocol::QueueEditResult::InvalidRequest } => return Err("invalid queue edit; draft file retained".into()),
                DaemonResponse::Error { code } => return Err(format!("daemon reported queue edit error: {code:?}; outcome may be uncertain; draft file retained; inspect session before retry").into()),
                _ => return Err("incompatible daemon response; outcome may be uncertain; draft file retained; inspect session before retry".into()),
            }
        }
        Commands::QueueMove {
            session_id,
            message_id,
            before,
            end,
            expected_sequence,
        } => {
            if before.is_some() == end {
                return Err("specify exactly one of --before or --end".into());
            }
            let response = operator_effect(
                &operator,
                &session_id,
                "queue-move",
                "move",
                &message_id,
                || {
                    ipc_request(
                        path,
                        Envelope::new(DaemonRequest::MoveQueuedMessage {
                            session_id: session_id.clone(),
                            message_id: message_id.clone(),
                            before_message_id: before,
                            expected_sequence,
                        }),
                    )
                },
            )?
            .map_err(|_| "queue move request failed; outcome may be uncertain; inspect session before retry")?;
            match response.payload {
                DaemonResponse::QueueMove {
                    result: carapana_protocol::QueueMoveResult::Moved { event_sequence },
                } if expected_sequence.checked_add(1) == Some(event_sequence) => {
                    writeln!(
                        output,
                        "Queued message moved. Event sequence: {event_sequence}. No work was started."
                    )?;
                }
                DaemonResponse::QueueMove {
                    result: carapana_protocol::QueueMoveResult::Conflict,
                } => return Err("session changed; refresh before moving queued work".into()),
                DaemonResponse::QueueMove {
                    result: carapana_protocol::QueueMoveResult::NotQueued,
                } => return Err("message or target is not queued".into()),
                DaemonResponse::QueueMove {
                    result: carapana_protocol::QueueMoveResult::NoChange,
                } => return Err("queue order would not change".into()),
                DaemonResponse::QueueMove {
                    result: carapana_protocol::QueueMoveResult::InvalidRequest,
                } => return Err("invalid queued message identifier".into()),
                DaemonResponse::Error { code } => {
                    return Err(format!("daemon reported queue move error: {code:?}; outcome may be uncertain; inspect session before retry").into());
                }
                _ => return Err("incompatible queue-move response; outcome may be uncertain; inspect session before retry".into()),
            }
        }
        Commands::Hibernate { session_id } => {
            let response = operator_effect(
                &operator,
                &session_id,
                "hibernate",
                "hibernate",
                &session_id,
                || {
                    ipc_request(
                        path,
                        Envelope::new(DaemonRequest::HibernateSession {
                            session_id: session_id.clone(),
                        }),
                    )
                },
            )?
            .map_err(|_| "hibernation request failed; outcome may be uncertain; inspect session before retry")?;
            match response.payload {
                DaemonResponse::SessionHibernated { session_id: returned_id } if returned_id == session_id => {
                    let session_id = terminal_field(&returned_id);
                    writeln!(
                        output,
                        "Session {session_id} hibernated. Queue and history are preserved; no resources or processes were changed."
                    )?;
                }
                DaemonResponse::Error { code } => {
                    return Err(format!("daemon reported session hibernation error: {code:?}; outcome may be uncertain; inspect session before retry").into());
                }
                _ => return Err("incompatible hibernation response; outcome may be uncertain; inspect session before retry".into()),
            }
        }
        Commands::Wake { session_id } => {
            let response = operator_effect(
                &operator,
                &session_id,
                "wake",
                "wake",
                &session_id,
                || {
                    ipc_request(
                        path,
                        Envelope::new(DaemonRequest::WakeSession {
                            session_id: session_id.clone(),
                        }),
                    )
                },
            )?
            .map_err(
                |_| "wake request failed; outcome may be uncertain; inspect session before retry",
            )?;
            match response.payload {
                DaemonResponse::SessionWoken { session_id: returned_id } if returned_id == session_id => {
                    let session_id = terminal_field(&returned_id);
                    writeln!(
                        output,
                        "Session {session_id} is paused again. Queue is preserved; no work was started."
                    )?;
                }
                DaemonResponse::Error { code } => {
                    return Err(format!("daemon reported wake error: {code:?}; outcome may be uncertain; inspect session before retry").into());
                }
                _ => return Err("incompatible wake response; outcome may be uncertain; inspect session before retry".into()),
            }
        }
        Commands::Sessions { json } => {
            let response = ipc_request(path, Envelope::new(DaemonRequest::ListSessions {}))?;
            if let DaemonResponse::Error { code } = response.payload {
                return Err(format!("daemon error: {code:?}").into());
            }
            let DaemonResponse::Sessions { sessions } = response.payload else {
                return Err("daemon returned unexpected response for sessions".into());
            };
            if json {
                write_json_value(output, &sessions, true)?;
                writeln!(output)?;
            } else if sessions.is_empty() {
                writeln!(output, "No sessions.")?;
            } else {
                for session in sessions {
                    writeln!(
                        output,
                        "{}\t{:?}\tqueued={}\tactive={}\tattention={}",
                        terminal_field(&session.session_id),
                        session.status,
                        session.queued_count,
                        session.has_active_message,
                        session.recovery_needs_revalidation || session.active_work_uncertain,
                    )?;
                }
            }
        }
        Commands::PauseReason {
            session_id,
            expected_sequence,
        } => {
            if expected_sequence.is_some_and(|sequence| sequence <= 0) {
                return Err("invalid session event sequence".into());
            }
            let response = ipc_request(
                path,
                Envelope::new(DaemonRequest::InspectPauseReason { session_id }),
            )?;
            let DaemonResponse::PauseReason {
                event_sequence,
                reason,
            } = &response.payload
            else {
                return Err("daemon did not return a pause reason".into());
            };
            if *event_sequence <= 0 || *reason == Some(carapana_protocol::Outcome::Success) {
                return Err("daemon returned an invalid pause reason".into());
            }
            if expected_sequence.is_some_and(|expected| expected != *event_sequence) {
                return Err("session event sequence changed; refresh the snapshot".into());
            }
            write_json_value(output, &response.payload, false)?;
            writeln!(output)?;
        }
        Commands::Attention { json, extended } => {
            let request = if extended {
                DaemonRequest::ListAttentionExtended {}
            } else {
                DaemonRequest::ListAttention {}
            };
            let response = ipc_request(path, Envelope::new(request))?;
            if let DaemonResponse::Error { code } = response.payload {
                return Err(format!("daemon error: {code:?}").into());
            }
            let DaemonResponse::Attention { items } = response.payload else {
                return Err("daemon returned unexpected response for attention".into());
            };
            if json {
                write_json_value(output, &items, true)?;
                writeln!(output)?;
            } else if items.is_empty() {
                writeln!(output, "Nothing needs attention.")?;
            } else {
                for item in items {
                    writeln!(
                        output,
                        "{}\t{:?}\tactive_work_uncertain={}\tevent_sequence={}",
                        terminal_field(&item.session_id),
                        item.reason,
                        item.active_work_uncertain,
                        item.event_sequence,
                    )?;
                }
            }
        }
        Commands::ReviewWorkspace { session_id, json } => {
            let response = ipc_request(
                path,
                Envelope::new(DaemonRequest::ReviewWorkspace { session_id }),
            )?;
            if let DaemonResponse::Error { code } = response.payload {
                return Err(format!("daemon error: {code:?}").into());
            }
            let DaemonResponse::WorkspaceReview { review } = response.payload else {
                return Err("daemon returned unexpected response for workspace review".into());
            };
            if json {
                write_json_value(output, &review.files, true)?;
                writeln!(output)?;
            } else {
                writeln!(
                    output,
                    "Read-only report; this does not authorize resuming."
                )?;
                if review.files.is_empty() {
                    writeln!(output, "No explicitly observed workspace files.")?;
                } else {
                    for file in review.files {
                        writeln!(
                            output,
                            "{}\t{}",
                            terminal_field(&format!("{:?}", file.path)),
                            review_status_label(file.status)
                        )?;
                    }
                }
            }
        }
        Commands::AcknowledgeRecoveryPath {
            session_id,
            path: relative_path,
            confirm,
        } => {
            if !confirm {
                return Err("acknowledging a recovery path requires --confirm".into());
            }
            let response = operator_effect(
                &operator,
                &session_id,
                "recovery-ack",
                "acknowledge-recovery",
                &relative_path,
                || {
                    ipc_request(
                        path,
                        Envelope::new(DaemonRequest::AcknowledgeRecoveryPath {
                            session_id: session_id.clone(),
                            path: relative_path.clone(),
                        }),
                    )
                },
            )?
            .map_err(|_| "recovery acknowledgment failed; outcome may be uncertain; inspect session before retry")?;
            let (path, status) = match response.payload {
                DaemonResponse::RecoveryPathAcknowledged { path, status }
                    if Path::new(&path) == Path::new(&relative_path) => (path, status),
                DaemonResponse::Error { code } => return Err(format!("daemon reported recovery acknowledgment error: {code:?}; outcome may be uncertain; inspect session before retry").into()),
                _ => return Err("incompatible recovery acknowledgment response; outcome may be uncertain; inspect session before retry".into()),
            };
            writeln!(
                output,
                "Acknowledged {} as {}. This does not resume the session.",
                terminal_field(&format!("{path:?}")),
                review_status_label(status)
            )?;
        }
        Commands::ResumeRecovered {
            session_id,
            confirm,
        } => {
            let report_response = ipc_request(
                path,
                Envelope::new(DaemonRequest::ReviewWorkspace {
                    session_id: session_id.clone(),
                }),
            )?;
            let review = match report_response.payload {
                DaemonResponse::WorkspaceReview { review } => review,
                DaemonResponse::Error { code } => {
                    return Err(format!("daemon could not review before resume: {code:?}").into());
                }
                _ => {
                    return Err(
                        "daemon returned an incompatible review response before resume".into(),
                    );
                }
            };
            writeln!(output, "Fresh recovery review:")?;
            if review.files.is_empty() {
                writeln!(output, "No explicitly observed workspace files.")?;
            } else {
                for file in review.files {
                    writeln!(
                        output,
                        "{}\t{}",
                        terminal_field(&format!("{:?}", file.path)),
                        review_status_label(file.status)
                    )?;
                }
            }
            output.flush()?;
            if !confirm {
                let session_id = terminal_field(&session_id);
                writeln!(
                    output,
                    "Session remains paused. Review the paths, then run `resume-recovered {session_id} --confirm` to explicitly resume."
                )?;
                return Ok(());
            }
            let response = operator_effect(
                &operator,
                &session_id,
                "recovery-resume",
                "resume-recovered",
                &session_id,
                || {
                    ipc_request(
                        path,
                        Envelope::new(DaemonRequest::ResumeRecovered {
                            session_id: session_id.clone(),
                        }),
                    )
                },
            )?
            .map_err(|_| "recovery resume failed; outcome may be uncertain; inspect session before retry")?;
            let session_id = match response.payload {
                DaemonResponse::RecoveryResumed { session_id: returned_id } if returned_id == session_id => returned_id,
                DaemonResponse::Error { code } => return Err(format!("daemon reported recovery resume error: {code:?}; outcome may be uncertain; inspect session before retry").into()),
                _ => return Err("incompatible recovery resume response; outcome may be uncertain; inspect session before retry".into()),
            };
            let session_id = terminal_field(&session_id);
            writeln!(
                output,
                "Recovery resumed for {session_id}. No provider or tools were started."
            )?;
        }
        Commands::ConfirmProviderShare {
            session_id,
            provider,
        } => {
            if carapana_storage::release_is_restricted(provider.as_bytes()) {
                return Err("provider id contains protected content; nothing was sent".into());
            }
            let response = operator_effect(
                &operator,
                &session_id,
                "share-confirm",
                "confirm-provider-share",
                &provider,
                || {
                    ipc_request(
                        path,
                        Envelope::new(DaemonRequest::ConfirmProviderShare {
                            session_id: session_id.clone(),
                            provider: provider.clone(),
                        }),
                    )
                },
            )?
            .map_err(|_| "provider share confirmation failed; nothing was sent")?;
            match response.payload {
                DaemonResponse::ProviderShareUpdated {
                    session_id: returned_id,
                } if returned_id == session_id => {
                    writeln!(
                        output,
                        "Session {} may share later context with {}. Nothing was sent.",
                        terminal_field(&returned_id),
                        terminal_field(&provider)
                    )?;
                }
                DaemonResponse::Error { code } => {
                    return Err(format!(
                        "daemon reported provider share error: {code:?}; nothing was sent"
                    )
                    .into());
                }
                _ => {
                    return Err("incompatible provider share response; nothing was sent".into());
                }
            }
        }
        Commands::RevokeProviderShare {
            session_id,
            provider,
        } => {
            if carapana_storage::release_is_restricted(provider.as_bytes()) {
                return Err("provider id contains protected content; nothing was changed".into());
            }
            let response = operator_effect(
                &operator,
                &session_id,
                "share-revoke",
                "revoke-provider-share",
                &provider,
                || {
                    ipc_request(
                        path,
                        Envelope::new(DaemonRequest::RevokeProviderShare {
                            session_id: session_id.clone(),
                            provider: provider.clone(),
                        }),
                    )
                },
            )?
            .map_err(|_| "provider share revocation failed; outcome may be uncertain")?;
            match response.payload {
                DaemonResponse::ProviderShareUpdated {
                    session_id: returned_id,
                } if returned_id == session_id => {
                    writeln!(
                        output,
                        "Session {} will ask again before sharing context with {}. Nothing was sent.",
                        terminal_field(&returned_id),
                        terminal_field(&provider)
                    )?;
                }
                DaemonResponse::Error { code } => {
                    return Err(format!(
                        "daemon reported provider share revocation error: {code:?}"
                    )
                    .into());
                }
                _ => return Err("incompatible provider share revocation response".into()),
            }
        }
        Commands::AssessQueuedTurn {
            session_id,
            message_id,
        } => {
            let response = ipc_request(
                path,
                Envelope::new(DaemonRequest::AssessQueuedTurn {
                    session_id: session_id.clone(),
                    message_id,
                }),
            )
            .map_err(|_| "queued turn assessment failed; nothing was sent")?;
            let status = match response.payload {
                DaemonResponse::QueuedTurnAssessment { status } => status,
                DaemonResponse::Error { code } => {
                    return Err(format!(
                        "daemon reported queued turn assessment error: {code:?}; nothing was sent"
                    )
                    .into());
                }
                _ => {
                    return Err("incompatible queued turn assessment; nothing was sent".into());
                }
            };
            writeln!(output, "{}", tui::queued_turn_assessment_sentence(status))?;
        }
        Commands::Show {
            session_id,
            json,
            events_after,
        } => {
            let mut attachment = IpcAttachment::attach(path, session_id)?;
            let snapshot = attachment.snapshot().clone();
            let events = match events_after {
                Some(cursor) => Some(attachment.events_after(cursor)?),
                None => None,
            };
            attachment.detach()?;

            if json {
                write_json_value(
                    output,
                    &serde_json::json!({ "snapshot": snapshot, "events": events }),
                    true,
                )?;
                writeln!(output)?;
            } else {
                let pause_reason = tui::pause_reason_view(
                    snapshot.event_sequence,
                    ipc_request(
                        path,
                        Envelope::new(DaemonRequest::InspectPauseReason {
                            session_id: snapshot.session_id.clone(),
                        }),
                    ),
                );
                writeln!(
                    output,
                    "Session {}\nStatus: {:?}\nQueued: {}\nActive work uncertain: {}\nRecovery needs revalidation: {}\nEvent sequence: {}",
                    terminal_field(&snapshot.session_id),
                    snapshot.status,
                    snapshot.queued_messages.len(),
                    snapshot.active_work_uncertain,
                    snapshot.recovery_needs_revalidation,
                    snapshot.event_sequence,
                )?;
                writeln!(output, "Pause reason: {}", pause_reason.label())?;
                if let Some(active) = &snapshot.active_message {
                    writeln!(output, "Active message: {}", terminal_field(&active.id))?;
                }
                if !snapshot.queued_messages.is_empty() {
                    writeln!(output, "Queued message IDs (in order):")?;
                    for (index, message) in snapshot.queued_messages.iter().enumerate() {
                        writeln!(output, "  {}. {}", index + 1, terminal_field(&message.id))?;
                    }
                }
                if let Some(events) = events {
                    for event in events.events {
                        match event.event {
                            carapana_protocol::DaemonSessionEvent::MessageQueued { message } => {
                                writeln!(
                                    output,
                                    "{}\tMessageQueued: {}",
                                    event.sequence,
                                    terminal_field(&message.id)
                                )?;
                            }
                            other => {
                                writeln!(
                                    output,
                                    "{}\t{}",
                                    event.sequence,
                                    terminal_field(&format!("{other:?}"))
                                )?;
                            }
                        }
                    }
                    if events.has_more {
                        writeln!(
                            output,
                            "More events after sequence {}.",
                            events.next_sequence
                        )?;
                    }
                }
            }
        }
    }
    output.flush()?;
    Ok(())
}

fn run_chatgpt(command: ChatGptCommands, output: &mut impl Write) -> Result<(), Box<dyn Error>> {
    match command {
        ChatGptCommands::SignIn {
            client_id,
            enable_plan_usage: request_consent,
        } => {
            let account = if request_consent {
                let client_id = client_id.as_deref().ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "--enable-plan-usage requires an existing --client-id",
                    )
                })?;
                enable_plan_usage(client_id)?
            } else {
                authenticate(client_id.as_deref())?
            };
            let summary = account.summary();
            write_sign_in_summary(output, &summary)?;
        }
        ChatGptCommands::Accounts { json } => {
            let accounts = CredentialStore::for_user()?.accounts()?;
            let summaries = carapana_openai::ChatGptAccount::summaries(&accounts);
            validate_account_summaries(&summaries)?;
            if json {
                let accounts = summaries
                    .iter()
                    .map(|summary| {
                        serde_json::json!({
                            "client_id": summary.client_id,
                            "email": summary.email,
                            "plan_usage_enabled": summary.plan_usage_enabled,
                            "has_refresh_token": summary.has_refresh_token,
                            "expires_at_unix_seconds": summary.expires_at_unix_seconds,
                        })
                    })
                    .collect::<Vec<_>>();
                write_json_value(output, &accounts, true)?;
                writeln!(output)?;
            } else if summaries.is_empty() {
                writeln!(
                    output,
                    "No saved ChatGPT accounts. Run `carapanan chatgpt sign-in`."
                )?;
            } else {
                for summary in summaries {
                    write_account_summary_line(output, &summary)?;
                }
            }
        }
        ChatGptCommands::Models { client_id } => {
            let account = load_fresh_account(&client_id)?;
            let provider = ChatGptProvider::new(account)
                .map_err(|error| provider_error("could not initialize ChatGPT", error))?;
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?;
            let models = runtime
                .block_on(provider.available_models(CancellationToken::new()))
                .map_err(|error| provider_error("model listing failed", error))?;
            if models.is_empty() {
                writeln!(
                    output,
                    "No models are currently available for this account."
                )?;
            } else {
                for model in models {
                    writeln!(output, "{}\t{}", model.slug, model.display_name)?;
                }
            }
        }
        ChatGptCommands::InstallCatalog { client_id } => {
            #[cfg(not(unix))]
            {
                let _ = client_id;
                return Err("installing a ChatGPT catalog requires the local Unix daemon".into());
            }
            #[cfg(unix)]
            {
                let account = load_fresh_account(&client_id)?;
                let provider = ChatGptProvider::new(account)
                    .map_err(|error| provider_error("could not initialize ChatGPT", error))?;
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()?;
                let descriptor = runtime
                    .block_on(provider.catalog(CancellationToken::new()))
                    .map_err(|error| provider_error("model listing failed", error))?;
                let models = descriptor
                    .models
                    .iter()
                    .map(|model| model.id.clone())
                    .collect::<Vec<_>>();
                let operator = carapana_core::command_approval::LocalOperatorDesk::mint();
                let path = socket_path()?;
                let response = operator_effect(
                    &operator,
                    "chatgpt",
                    "install-catalog",
                    "install-chatgpt-catalog",
                    "chatgpt",
                    || {
                        ipc_request(
                            &path,
                            Envelope::new(DaemonRequest::InstallChatGptCatalog { models }),
                        )
                    },
                )?
                .map_err(|_| "catalog install failed; no session context was sent")?;
                match response.payload {
                    DaemonResponse::ChatGptCatalogInstalled { model_count } => {
                        writeln!(
                            output,
                            "Installed {model_count} ChatGPT models for assessment. No session context was sent."
                        )?;
                    }
                    DaemonResponse::Error { code } => {
                        return Err(format!(
                            "daemon rejected the ChatGPT catalog: {code:?}; no session context was sent"
                        )
                        .into());
                    }
                    _ => {
                        return Err(
                            "incompatible catalog install response; no session context was sent"
                                .into(),
                        );
                    }
                }
            }
        }
        ChatGptCommands::SmokeTest {
            client_id,
            model,
            confirm_remote,
        } => {
            if !confirm_remote {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "a real inference request requires --confirm-remote",
                )
                .into());
            }
            let account = load_fresh_account(&client_id)?;
            let provider = ChatGptProvider::new(account)
                .map_err(|error| provider_error("could not initialize ChatGPT", error))?;
            let request = ProviderRequest {
                selection: ResolvedModelSelection {
                    provider: "chatgpt".to_owned(),
                    model,
                    variant: "default".to_owned(),
                    capabilities: ModelCapabilities {
                        streaming: true,
                        cancellation: true,
                        tool_calling: false,
                    },
                },
                messages: vec![ProviderMessage {
                    role: ProviderMessageRole::User,
                    content: "Reply with exactly: Carapana SIWC smoke test OK.".to_owned(),
                }],
            };
            writeln!(
                output,
                "Sending one fixed synthetic prompt to ChatGPT. No session or workspace context and no tools will be sent."
            )?;
            output.flush()?;
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?;
            runtime
                .block_on(async {
                    let events = provider.stream(request, CancellationToken::new());
                    verify_smoke_response(events).await?;
                    write_terminal_safe_text(output, SMOKE_EXPECTED_RESPONSE)?;
                    writeln!(output)?;
                    writeln!(
                        output,
                        "Smoke test completed; no conversation was persisted."
                    )?;
                    Ok::<(), io::Error>(())
                })
                .map_err(|error| -> Box<dyn Error> { Box::new(error) })?;
        }
    }
    output.flush()?;
    Ok(())
}

fn validate_account_summaries(summaries: &[carapana_openai::AccountSummary]) -> io::Result<()> {
    for summary in summaries {
        if carapana_storage::release_is_restricted(summary.client_id.as_bytes())
            || summary
                .email
                .as_deref()
                .is_some_and(|email| carapana_storage::release_is_restricted(email.as_bytes()))
        {
            return Err(io::Error::other(
                "account metadata contains protected content",
            ));
        }
    }
    Ok(())
}

fn write_account_summary_line(
    output: &mut impl Write,
    summary: &carapana_openai::AccountSummary,
) -> io::Result<()> {
    let email = summary
        .email
        .as_deref()
        .filter(|email| is_safe_terminal_text(email, 320))
        .unwrap_or("email unavailable");
    writeln!(
        output,
        "{}\t{}\tplan_usage={}\trefresh_token={}",
        terminal_field(&summary.client_id),
        email,
        summary.plan_usage_enabled,
        summary.has_refresh_token
    )
}

fn write_sign_in_summary(
    output: &mut impl Write,
    summary: &carapana_openai::AccountSummary,
) -> io::Result<()> {
    writeln!(output, "ChatGPT account authorized.")?;
    let client_id = if carapana_storage::release_is_restricted(summary.client_id.as_bytes()) {
        "[protected content hidden]".to_owned()
    } else {
        terminal_field(&summary.client_id)
    };
    writeln!(output, "client_id: {client_id}")?;
    if let Some(email) = summary.email.as_deref().filter(|email| {
        is_safe_terminal_text(email, 320)
            && !carapana_storage::release_is_restricted(email.as_bytes())
    }) {
        writeln!(output, "account: {email}")?;
    }
    writeln!(output, "ChatGPT plan usage: {}", summary.plan_usage_enabled)?;
    writeln!(
        output,
        "Refresh token available: {}",
        summary.has_refresh_token
    )?;
    if !summary.plan_usage_enabled {
        writeln!(
            output,
            "No inference will run until plan usage is authorized. To request consent again, use `carapanan chatgpt sign-in --client-id YOUR_CLIENT_ID --enable-plan-usage`. Replace YOUR_CLIENT_ID with the client ID using your shell's argument-quoting rules."
        )?;
    }
    writeln!(output, "No session, tools, or tasks were started.")
}

/// Smoke output is untrusted; never display remote deltas, tool payloads, or partial results.
async fn verify_smoke_response(mut events: ProviderStream) -> io::Result<()> {
    let mut text = String::new();
    while let Some(event) = events.next().await {
        match event {
            Ok(ProviderEvent::TextDelta(delta)) => {
                if text.len().saturating_add(delta.len()) > MAX_SMOKE_RESPONSE_BYTES {
                    return Err(io::Error::other("smoke response exceeded its size limit"));
                }
                text.push_str(&delta);
            }
            Ok(ProviderEvent::ToolCallRequested { .. }) => {
                return Err(io::Error::other(
                    "smoke returned a tool request; nothing was executed",
                ));
            }
            Err(error) => return Err(provider_error("inference failed", error)),
        }
    }
    if text.trim() != SMOKE_EXPECTED_RESPONSE {
        return Err(io::Error::other(
            "smoke response did not match the expected synthetic text",
        ));
    }
    Ok(())
}

fn provider_error(context: &str, error: carapana_core::provider::ProviderError) -> io::Error {
    io::Error::other(format!("{context}: {error:?}"))
}

fn is_safe_terminal_text(value: &str, max_bytes: usize) -> bool {
    !value.is_empty()
        && value.len() <= max_bytes
        && !value
            .chars()
            .any(|character| character.is_control() || is_bidi_control(character))
}

fn is_bidi_control(character: char) -> bool {
    matches!(character as u32, 0x061c | 0x200e..=0x200f | 0x202a..=0x202e | 0x2066..=0x2069)
}

fn write_json_value<T: serde::Serialize>(
    output: &mut impl Write,
    value: &T,
    pretty: bool,
) -> Result<(), Box<dyn Error>> {
    let json = if pretty {
        serde_json::to_string_pretty(value)?
    } else {
        serde_json::to_string(value)?
    };
    write_json_without_bidi_controls(output, &json)?;
    Ok(())
}

/// Escaping directional controls preserves their decoded JSON values without emitting them raw.
fn write_json_without_bidi_controls(output: &mut impl Write, json: &str) -> io::Result<()> {
    use std::fmt::Write as _;
    let mut safe = String::with_capacity(json.len());
    for character in json.chars() {
        if is_bidi_control(character) {
            write!(&mut safe, "\\u{:04x}", character as u32)
                .expect("writing to String cannot fail");
        } else {
            safe.push(character);
        }
    }
    output.write_all(safe.as_bytes())
}

#[cfg(unix)]
fn read_queue_timeline(
    path: &Path,
    session_id: &str,
    after: i64,
) -> Result<carapana_protocol::QueueTimelineBatch, Box<dyn Error>> {
    if after < 0 {
        return Err("invalid timeline cursor".into());
    }
    let response = ipc_request(
        path,
        Envelope::new(DaemonRequest::QueueTimeline {
            session_id: session_id.to_owned(),
            after_sequence: after,
        }),
    )
    .map_err(|_| "timeline unavailable")?;
    let batch = match response.payload {
        DaemonResponse::QueueTimeline { batch } => batch,
        DaemonResponse::Error { code } => {
            return Err(format!("timeline unavailable: {code:?}").into());
        }
        _ => return Err("incompatible timeline response".into()),
    };
    let mut previous = after;
    if batch.events.len() > 16 {
        return Err("incompatible timeline response".into());
    }
    for event in &batch.events {
        if previous.checked_add(1) != Some(event.sequence)
            || event.occurred_at_ms < 0
            || !is_known_timeline_event_type(&event.event_type)
        {
            return Err("incompatible timeline response".into());
        }
        previous = event.sequence;
    }
    if batch.next_sequence != previous || (batch.has_more && batch.events.is_empty()) {
        return Err("incompatible timeline response".into());
    }
    Ok(batch)
}

#[cfg(unix)]
const TIMELINE_EVENT_TYPES: &[&str] = &[
    "created",
    "workspace_file_observed",
    "message_queued",
    "message_removed",
    "message_moved",
    "message_edited",
    "hibernated",
    "woken",
    "message_started",
    "paused",
    "paused_for_outcome",
    "completed",
    "recovered_paused",
    "recovery_path_acknowledged",
    "recovery_resumed",
];

#[cfg(unix)]
fn is_known_timeline_event_type(kind: &str) -> bool {
    TIMELINE_EVENT_TYPES.contains(&kind)
}

fn terminal_field(value: &str) -> String {
    let mut safe = String::with_capacity(value.len());
    for character in value.chars() {
        if character.is_control() || is_bidi_control(character) {
            safe.extend(character.escape_default());
        } else {
            safe.push(character);
        }
    }
    safe
}

fn write_identity_page_text(
    output: &mut impl Write,
    sequence: i64,
    index: u64,
    ids: &[String],
    has_more: bool,
) -> Result<(), Box<dyn Error>> {
    let next = index
        .checked_add(u64::try_from(ids.len())?)
        .ok_or("queue identity cursor overflow")?;
    writeln!(output, "Sequence: {sequence} · Start: {index}")?;
    for (offset, id) in ids.iter().enumerate() {
        let position = index
            .checked_add(u64::try_from(offset)?)
            .ok_or("queue identity cursor overflow")?;
        writeln!(output, "{position}\t{}", terminal_field(id))?;
    }
    if has_more {
        writeln!(output, "More: true · Next index: {next}")?;
    } else {
        writeln!(output, "More: false")?;
    }
    Ok(())
}

fn write_terminal_safe_text(output: &mut impl Write, text: &str) -> io::Result<()> {
    let mut safe_text = String::with_capacity(text.len());
    for character in text.chars() {
        if character == '\n' || character == '\t' {
            safe_text.push(character);
        } else if character.is_control() || is_bidi_control(character) {
            safe_text.push_str(&character.escape_default().to_string());
        } else {
            safe_text.push(character);
        }
    }
    output.write_all(safe_text.as_bytes())
}

#[cfg(unix)]
fn read_queue_input() -> Result<(String, Selection), Box<dyn Error>> {
    read_queue_data(io::stdin())
}

#[cfg(unix)]
fn read_queue_draft(path: &Path) -> Result<(String, Selection), Box<dyn Error>> {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
        .open(path)
        .map_err(|_| {
            io::Error::new(io::ErrorKind::InvalidInput, "cannot safely open draft file")
        })?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.mode() & 0o077 != 0 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "draft must be a private regular file",
        )
        .into());
    }
    read_stable_queue_draft(path, file, |file| read_queue_data(file))
}

#[cfg(unix)]
fn read_stable_queue_draft<F>(
    path: &Path,
    mut file: std::fs::File,
    read: F,
) -> Result<(String, Selection), Box<dyn Error>>
where
    F: FnOnce(&mut std::fs::File) -> Result<(String, Selection), Box<dyn Error>>,
{
    use std::os::unix::fs::MetadataExt;
    let before = file.metadata()?;
    if !before.is_file() || before.mode() & 0o077 != 0 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "draft must be a private regular file",
        )
        .into());
    }
    let result = read(&mut file);
    let after = file.metadata()?;
    let current = std::fs::symlink_metadata(path).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "draft changed while being read; file retained",
        )
    })?;
    let same = |left: &std::fs::Metadata, right: &std::fs::Metadata| {
        left.dev() == right.dev()
            && left.ino() == right.ino()
            && left.mode() == right.mode()
            && left.uid() == right.uid()
            && left.len() == right.len()
            && left.mtime() == right.mtime()
            && left.mtime_nsec() == right.mtime_nsec()
            && left.ctime() == right.ctime()
            && left.ctime_nsec() == right.ctime_nsec()
    };
    if !same(&before, &after) || !same(&after, &current) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "draft changed while being read; file retained",
        )
        .into());
    }
    result
}

#[cfg(unix)]
fn read_queue_data(reader: impl Read) -> Result<(String, Selection), Box<dyn Error>> {
    // JSON may expand one input control byte to a six-byte escape before IPC framing.
    const MAX_QUEUE_INPUT_BYTES: usize = MAX_QUEUED_MESSAGE_BYTES * 6 + 8 * 1024;

    let mut input = Vec::new();
    let mut bounded =
        reader.take(u64::try_from(MAX_QUEUE_INPUT_BYTES + 1).expect("queue input bound fits u64"));
    bounded.read_to_end(&mut input)?;
    if input.len() > MAX_QUEUE_INPUT_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "queue input exceeds the maximum size",
        )
        .into());
    }

    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct QueueInput {
        text: String,
        selection: Selection,
    }
    let draft: QueueInput = serde_json::from_slice(&input).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "queue input must contain unique text and selection fields",
        )
    })?;
    Ok((draft.text, draft.selection))
}

#[cfg(unix)]
fn review_status_label(status: carapana_protocol::WorkspaceFileReviewStatus) -> &'static str {
    use carapana_protocol::WorkspaceFileReviewStatus;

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

#[cfg(unix)]
fn run(cli: Cli) -> Result<(), Box<dyn Error>> {
    match cli.command {
        Commands::SandboxProbe => run_sandbox_probe(&mut io::stdout().lock()),
        Commands::ContextBudget {
            window,
            output_reserve,
            upper_bound,
            estimate,
            require_fit,
        } => run_context_budget(
            window,
            output_reserve,
            upper_bound,
            estimate,
            require_fit,
            &mut io::stdout().lock(),
        ),
        Commands::Skills { command } => run_skill_reference(command, &mut io::stdout().lock()),
        Commands::Daemon => run_daemon(),
        Commands::Tui => tui::run(&socket_path()?),
        Commands::Chat(args) => chat::run(args),
        Commands::Web(command) => web::run(command),
        Commands::Tracker(command) => tracker::run(command),
        Commands::Work(command) => work::run(command),
        Commands::ChatGpt(command) => run_chatgpt(command, &mut io::stdout().lock()),
        command => run_client(command, &socket_path()?, &mut io::stdout().lock()),
    }
}

#[cfg(unix)]
fn run_context_budget(
    window: u64,
    output_reserve: u64,
    upper_bound: Option<u64>,
    estimate: Option<u64>,
    require_fit: bool,
    output: &mut impl Write,
) -> Result<(), Box<dyn Error>> {
    use carapana_core::context_budget::{BudgetAssessment, ContextBudget, InputTokenCount};
    let budget = ContextBudget::new(window, output_reserve)
        .map_err(|_| "invalid context window or output reserve")?;
    let count = match (upper_bound, estimate) {
        (Some(value), None) => InputTokenCount::UpperBound(value),
        (None, Some(value)) => InputTokenCount::Estimate(value),
        (None, None) => InputTokenCount::Unknown,
        (Some(_), Some(_)) => return Err("choose either upper bound or estimate".into()),
    };
    let assessment = budget.assess(count);
    match assessment {
        BudgetAssessment::Fits {
            remaining_input_tokens,
        } => writeln!(
            output,
            "fits declared bound; remaining input tokens: {remaining_input_tokens}"
        )?,
        BudgetAssessment::Exceeds {
            excess_input_tokens,
        } => writeln!(
            output,
            "exceeds declared bound; excess input tokens: {excess_input_tokens}"
        )?,
        BudgetAssessment::Unverified => {
            writeln!(output, "unverified: estimate or count unavailable")?
        }
    }
    writeln!(
        output,
        "Caller-supplied counts are not verified; this does not authorize sending context."
    )?;
    if require_fit && !matches!(assessment, BudgetAssessment::Fits { .. }) {
        return Err("declared context budget does not establish a fit".into());
    }
    Ok(())
}

#[cfg(unix)]
fn run_skill_reference(
    command: SkillCommands,
    output: &mut impl Write,
) -> Result<(), Box<dyn Error>> {
    match command {
        SkillCommands::List => {
            writeln!(
                output,
                "testing — manual reference only; not loaded or enforced by the agent"
            )?;
            writeln!(
                output,
                "maintainability — manual reference only; not loaded or enforced by the agent"
            )?;
        }
        SkillCommands::Show { name } if name == "testing" => {
            writeln!(output, "Testing — manual reference")?;
            writeln!(
                output,
                "Do not claim functionality without corresponding evidence."
            )?;
            writeln!(
                output,
                "When applicable, verify format, lint, build, unit, integration, end-to-end and smoke checks."
            )?;
            writeln!(
                output,
                "Report what passed, failed or was not run, including limitations."
            )?;
            writeln!(
                output,
                "This reference does not run checks or authorize tool execution."
            )?;
        }
        SkillCommands::Show { name } if name == "maintainability" => {
            writeln!(output, "Maintainability — manual reference")?;
            writeln!(
                output,
                "Before writing, inspect existing implementations, similar functions, abstractions, dependencies and local conventions."
            )?;
            writeln!(
                output,
                "Afterward, review duplication, dead code, premature abstractions, unnecessary dependencies, copy-paste and oversized modules."
            )?;
            writeln!(
                output,
                "This reference does not run checks or authorize tool execution."
            )?;
        }
        SkillCommands::Match { topic } => {
            if topic.len() > 32 || topic.iter().any(|value| value.len() > 64) {
                return Err("skill topics exceed the supported input limit".into());
            }
            let testing_matched = topic.iter().any(|value| {
                matches!(
                    value.as_str(),
                    "testing"
                        | "format"
                        | "lint"
                        | "build"
                        | "unit"
                        | "integration"
                        | "e2e"
                        | "smoke"
                )
            });
            let maintainability_matched = topic.iter().any(|value| {
                matches!(
                    value.as_str(),
                    "maintainability" | "duplication" | "dead-code" | "refactoring"
                )
            });
            if testing_matched {
                writeln!(
                    output,
                    "testing — manual reference only; not loaded or enforced by the agent"
                )?;
            }
            if maintainability_matched {
                writeln!(
                    output,
                    "maintainability — manual reference only; not loaded or enforced by the agent"
                )?;
            }
            if !testing_matched && !maintainability_matched {
                writeln!(
                    output,
                    "No manual references matched; no skills were loaded."
                )?;
            }
        }
        SkillCommands::Show { .. } => return Err("unknown manual skill reference".into()),
    }
    Ok(())
}

#[cfg(unix)]
fn run_sandbox_probe(output: &mut impl Write) -> Result<(), Box<dyn Error>> {
    carapana_sandbox::probe_linux_bubblewrap()?;
    writeln!(
        output,
        "Synthetic Linux sandbox fixture verified. User commands and tools remain disabled."
    )?;
    Ok(())
}

#[cfg(not(unix))]
fn run(_cli: Cli) -> Result<(), Box<dyn Error>> {
    Err("the Carapanã local daemon client currently requires Unix IPC".into())
}

fn main() -> ExitCode {
    #[cfg(unix)]
    {
        let mut arguments = std::env::args_os();
        let _ = arguments.next();
        let mode = arguments.next();
        #[cfg(target_os = "linux")]
        if mode.as_deref()
            == Some(std::ffi::OsStr::new(
                "__carapana_internal_image_launcher_v1",
            ))
        {
            if arguments.next().is_some() {
                return ExitCode::FAILURE;
            }
            return match carapana_sandbox::image_launcher::run_image_helper() {
                Ok(()) => ExitCode::SUCCESS,
                Err(_) => ExitCode::FAILURE,
            };
        }
        if mode.is_some_and(|argument| argument == "__carapana_internal_process_host_v1") {
            if arguments.next().is_some() {
                return ExitCode::FAILURE;
            }
            return match carapana_daemon::run_process_host() {
                Ok(()) => ExitCode::SUCCESS,
                // In resource-scoped mode stderr is a pinned cgroup kill switch, never a log sink.
                // Report failure through exit status only; protocol failures stay content-free.
                Err(_) => ExitCode::FAILURE,
            };
        }
    }
    match run(Cli::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("carapanan: {}", terminal_field(&error.to_string()));
            ExitCode::FAILURE
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    #[test]
    fn sign_in_consent_hint_never_interpolates_client_id_into_shell_command() {
        let summary = carapana_openai::AccountSummary {
            client_id: "synthetic;touch-sentinel".into(),
            subject: "synthetic-subject".into(),
            email: None,
            plan_usage_enabled: false,
            has_refresh_token: true,
            expires_at_unix_seconds: 1,
        };
        let mut output = Vec::new();
        super::write_sign_in_summary(&mut output, &summary).unwrap();
        let text = String::from_utf8(output).unwrap();
        assert!(text.contains("client_id: synthetic;touch-sentinel"));
        let hint = text
            .lines()
            .find(|line| line.contains("--enable-plan-usage"))
            .unwrap();
        assert!(hint.contains("--client-id YOUR_CLIENT_ID --enable-plan-usage"));
        assert!(!hint.contains("synthetic;touch-sentinel"));
    }

    #[test]
    fn json_output_escapes_directional_controls_without_changing_values() {
        let value = serde_json::json!({"value": "literal \\u202e and \u{202e} and \u{2066}"});
        for pretty in [false, true] {
            let mut output = Vec::new();
            super::write_json_value(&mut output, &value, pretty).unwrap();
            let text = std::str::from_utf8(&output).unwrap();
            assert!(!text.contains('\u{202e}'));
            assert!(!text.contains('\u{2066}'));
            assert_eq!(
                serde_json::from_slice::<serde_json::Value>(&output).unwrap(),
                value
            );
        }
    }
    use super::{
        ChatGptCommands, Commands, is_safe_terminal_text, review_status_label, run_chatgpt,
        run_client, write_terminal_safe_text,
    };
    use carapana_daemon::{DaemonRuntime, IpcServer};
    use carapana_protocol::{Autonomy, QueuedMessage, Selection, WorkMode};
    use carapana_storage::{SessionRegistry, WorkspaceMetadata};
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

    struct PrivateDir(PathBuf);

    impl PrivateDir {
        fn new() -> Self {
            static NEXT_ID: AtomicU64 = AtomicU64::new(0);
            let nonce = SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
            // `/tmp` is short on macOS, where Unix socket paths have a small `SUN_LEN` limit.
            let temporary_root = if cfg!(target_os = "macos") {
                PathBuf::from("/tmp")
            } else {
                std::env::temp_dir()
            };
            let path = fs::canonicalize(temporary_root)
                .unwrap()
                .join(format!("carapanan-cli-{}-{nonce}-{id}", std::process::id()));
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

    fn message() -> QueuedMessage {
        QueuedMessage {
            id: "message-1".into(),
            text: "preserved user message".into(),
            origin: "cli-test".into(),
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

    #[test]
    fn should_keep_workspace_review_json_status_names_stable() {
        use carapana_protocol::WorkspaceFileReviewStatus as Status;

        for (status, expected) in [
            (Status::Unchanged, "unchanged"),
            (Status::Changed, "changed"),
            (Status::Missing, "missing"),
            (Status::Unreadable, "unreadable"),
            (Status::Unsafe, "unsafe"),
            (Status::TooLarge, "too_large"),
            (Status::Unavailable, "unavailable"),
        ] {
            assert_eq!(review_status_label(status), expected);
        }
    }

    #[test]
    fn queue_edit_draft_rejects_symlinks_and_non_private_files() {
        use std::os::unix::fs::symlink;
        let directory = PrivateDir::new();
        let path = directory.0.join("draft.json");
        fs::write(&path, br#"{"text":"draft","selection":{"profile":"ask","work":"plan","autonomy":"ask","provider":"mock","model":"mock","variant":"default"}}"#).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(super::read_queue_draft(&path).is_err());
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        let link = directory.0.join("link.json");
        symlink(&path, &link).unwrap();
        assert!(super::read_queue_draft(&link).is_err());
        assert_eq!(super::read_queue_draft(&path).unwrap().0, "draft");
        let duplicate = br#"{"text":"first","text":"second","selection":{"profile":"ask","work":"plan","autonomy":"ask","provider":"mock","model":"mock","variant":"default"}}"#;
        assert!(super::read_queue_data(&duplicate[..]).is_err());
        let nested_duplicate = br#"{"text":"first","selection":{"profile":"ask","work":"plan","autonomy":"ask","provider":"mock","model":"one","\u006dodel":"two","variant":"default"}}"#;
        assert!(super::read_queue_data(&nested_duplicate[..]).is_err());
    }

    #[test]
    fn queue_edit_refuses_draft_changed_or_replaced_during_read() {
        let directory = PrivateDir::new();
        let path = directory.0.join("draft.json");
        let original = br#"{"text":"draft","selection":{"profile":"ask","work":"plan","autonomy":"ask","provider":"mock","model":"mock","variant":"default"}}"#;
        for replace in [false, true] {
            fs::write(&path, original).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
            let file = fs::File::open(&path).unwrap();
            let result = super::read_stable_queue_draft(&path, file, |file| {
                let parsed = super::read_queue_data(file);
                if replace {
                    let replacement = directory.0.join("replacement.json");
                    fs::write(&replacement, b"synthetic replacement").unwrap();
                    fs::rename(replacement, &path).unwrap();
                } else {
                    fs::write(&path, b"synthetic changed content").unwrap();
                }
                parsed
            });
            assert!(result.is_err());
            assert_eq!(
                fs::read(&path).unwrap(),
                if replace {
                    b"synthetic replacement".as_slice()
                } else {
                    b"synthetic changed content".as_slice()
                }
            );
        }
    }

    #[test]
    fn show_displays_pause_reason_without_changing_json_or_session() {
        use carapana_protocol::Outcome;
        let directory = PrivateDir::new();
        let database = directory.0.join("sessions.sqlite3");
        let mut registry = SessionRegistry::open(&database).unwrap();
        registry.create("session-1", 10).unwrap();
        registry.enqueue("session-1", message(), 11).unwrap();
        registry.start_next("session-1", 12).unwrap();
        let expected = registry
            .complete("session-1", Outcome::ValidationIncomplete, 13)
            .unwrap();
        drop(registry);
        let mut runtime = DaemonRuntime::open(&database, 20).unwrap();
        let socket = directory.0.join("daemon.sock");
        let server = IpcServer::bind(&socket).unwrap();
        let shutdown = Arc::new(AtomicBool::new(false));
        let server_shutdown = Arc::clone(&shutdown);
        let worker =
            thread::spawn(move || server.serve_until(&mut runtime, &server_shutdown).unwrap());
        let mut text = Vec::new();
        let mut attention = Vec::new();
        run_client(
            Commands::Attention {
                json: false,
                extended: true,
            },
            &socket,
            &mut attention,
        )
        .unwrap();
        assert!(
            String::from_utf8(attention)
                .unwrap()
                .contains("ValidationIncomplete")
        );
        run_client(
            Commands::Show {
                session_id: "session-1".into(),
                json: false,
                events_after: None,
            },
            &socket,
            &mut text,
        )
        .unwrap();
        assert!(
            String::from_utf8(text)
                .unwrap()
                .contains("Pause reason: validation incomplete")
        );
        let mut json = Vec::new();
        run_client(
            Commands::Show {
                session_id: "session-1".into(),
                json: true,
                events_after: None,
            },
            &socket,
            &mut json,
        )
        .unwrap();
        let json: serde_json::Value = serde_json::from_slice(&json).unwrap();
        assert!(json.get("snapshot").is_some());
        assert!(json.get("events").is_some());
        assert!(json.get("pause_reason").is_none());
        let mut reason = Vec::new();
        run_client(
            Commands::PauseReason {
                session_id: "session-1".into(),
                expected_sequence: None,
            },
            &socket,
            &mut reason,
        )
        .unwrap();
        let reason: serde_json::Value = serde_json::from_slice(&reason).unwrap();
        assert_eq!(reason["type"], "pause_reason");
        assert_eq!(reason["reason"], "validation_incomplete");
        assert_eq!(reason["event_sequence"], expected.event_sequence);
        let mut matching = Vec::new();
        run_client(
            Commands::PauseReason {
                session_id: "session-1".into(),
                expected_sequence: Some(expected.event_sequence),
            },
            &socket,
            &mut matching,
        )
        .unwrap();
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&matching).unwrap(),
            reason
        );
        let mut stale = Vec::new();
        assert!(
            run_client(
                Commands::PauseReason {
                    session_id: "session-1".into(),
                    expected_sequence: Some(expected.event_sequence - 1),
                },
                &socket,
                &mut stale,
            )
            .is_err()
        );
        assert!(stale.is_empty());
        let mut missing = Vec::new();
        assert!(
            run_client(
                Commands::PauseReason {
                    session_id: "missing".into(),
                    expected_sequence: None,
                },
                &socket,
                &mut missing,
            )
            .is_err()
        );
        assert!(missing.is_empty());
        shutdown.store(true, Ordering::Release);
        worker.join().unwrap();
        assert_eq!(
            SessionRegistry::open(&database)
                .unwrap()
                .get("session-1")
                .unwrap(),
            expected
        );
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn should_honor_linux_tmpdir_for_private_socket_fixtures() {
        let directory = PrivateDir::new();
        assert_eq!(
            directory.0.parent().unwrap(),
            fs::canonicalize(std::env::temp_dir()).unwrap()
        );
    }

    #[test]
    fn should_create_short_canonical_socket_paths_for_tests() {
        let directory = PrivateDir::new();
        let socket_path = directory.0.join("daemon.sock");

        assert_eq!(fs::canonicalize(&directory.0).unwrap(), directory.0);
        assert!(socket_path.to_str().unwrap().len() < 104);
    }

    #[test]
    fn chatgpt_smoke_test_requires_explicit_remote_confirmation_before_loading_account() {
        let mut output = Vec::new();

        let result = run_chatgpt(
            ChatGptCommands::SmokeTest {
                client_id: "oaiapp-not-a-real-account".to_owned(),
                model: "explicit-test-model".to_owned(),
                confirm_remote: false,
            },
            &mut output,
        );

        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("requires --confirm-remote")
        );
        assert!(output.is_empty());
    }

    #[test]
    fn sign_in_summary_does_not_disclose_known_pem_markers() {
        let marker = "-----BEGIN DSA PRIVATE KEY-----";
        let summary = carapana_openai::AccountSummary {
            client_id: format!("synthetic-{marker}"),
            subject: "synthetic".into(),
            email: Some(format!("{marker}@example.invalid")),
            plan_usage_enabled: true,
            has_refresh_token: false,
            expires_at_unix_seconds: 1,
        };
        let mut output = Vec::new();
        super::write_sign_in_summary(&mut output, &summary).unwrap();
        let text = String::from_utf8(output).unwrap();
        assert!(!text.contains(marker));
        assert!(text.contains("ChatGPT account authorized."));
        assert!(text.contains("[protected content hidden]"));
        assert!(super::validate_account_summaries(&[summary]).is_err());
    }

    #[test]
    fn account_metadata_validation_checks_every_displayed_field() {
        let clean = carapana_openai::AccountSummary {
            client_id: "synthetic-client".into(),
            subject: "synthetic-subject".into(),
            email: Some("user@example.invalid".into()),
            plan_usage_enabled: false,
            has_refresh_token: false,
            expires_at_unix_seconds: 1,
        };
        assert!(super::validate_account_summaries(std::slice::from_ref(&clean)).is_ok());
        let mut protected = clean.clone();
        protected.email = Some("-----BEGIN PRIVATE KEY-----".into());
        assert!(super::validate_account_summaries(&[clean, protected]).is_err());
    }

    #[test]
    fn account_list_escapes_untrusted_client_id_terminal_controls() {
        let summary = carapana_openai::AccountSummary {
            client_id: "synthetic\u{1b}[31m\u{202e}id\n".into(),
            subject: "synthetic".into(),
            email: None,
            plan_usage_enabled: false,
            has_refresh_token: false,
            expires_at_unix_seconds: 1,
        };
        let mut output = Vec::new();
        super::write_account_summary_line(&mut output, &summary).unwrap();
        let text = String::from_utf8(output).unwrap();
        assert!(!text.contains('\u{1b}'));
        assert!(!text.contains('\u{202e}'));
        assert!(text.contains("synthetic\\u{1b}[31m\\u{202e}id\\n"));
    }

    #[test]
    fn chatgpt_output_escapes_terminal_controls_and_omits_unsafe_email() {
        let mut output = Vec::new();

        write_terminal_safe_text(&mut output, "plain\n\u{1b}[31mred\u{1b}[0m").unwrap();

        assert_eq!(
            String::from_utf8(output).unwrap(),
            "plain\n\\u{1b}[31mred\\u{1b}[0m"
        );
        assert!(is_safe_terminal_text("account@example.invalid", 320));
        assert!(!is_safe_terminal_text("account\nname@example.invalid", 320));
    }

    #[test]
    fn chatgpt_output_escapes_bidirectional_controls() {
        let mut output = Vec::new();
        write_terminal_safe_text(&mut output, "safe\u{202e}hidden\u{2066}tail").unwrap();
        assert_eq!(
            String::from_utf8(output).unwrap(),
            "safe\\u{202e}hidden\\u{2066}tail"
        );
        assert!(!is_safe_terminal_text("account\u{202e}example", 320));
    }

    #[test]
    fn identity_page_text_escapes_controls_and_reports_cursor() {
        let mut output = Vec::new();
        super::write_identity_page_text(&mut output, 7, 4, &["id\n\u{1b}\u{202e}".into()], true)
            .unwrap();
        let text = String::from_utf8(output).unwrap();
        assert!(text.contains("4\tid\\n\\u{1b}\\u{202e}"));
        assert!(text.contains("Next index: 5"));
        assert!(!text.contains('\u{1b}'));
        assert!(!text.contains('\u{202e}'));
        let mut empty = Vec::new();
        super::write_identity_page_text(&mut empty, 1, 0, &[], false).unwrap();
        assert!(String::from_utf8(empty).unwrap().contains("More: false"));
    }

    #[test]
    fn terminal_fields_escape_controls_without_altering_normal_unicode() {
        assert_eq!(
            super::terminal_field("ação\n\t\u{1b}\u{202e}"),
            "ação\\n\\t\\u{1b}\\u{202e}"
        );
    }

    #[test]
    fn smoke_displays_only_validated_fixed_output_and_rejects_untrusted_events() {
        use carapana_core::provider::{ProviderError, ProviderEvent, ProviderStream};
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let stream = |events: Vec<Result<ProviderEvent, ProviderError>>| -> ProviderStream {
            Box::pin(futures_util::stream::iter(events))
        };
        assert!(
            runtime
                .block_on(super::verify_smoke_response(stream(vec![
                    Ok(ProviderEvent::TextDelta("Carapana SIWC ".into())),
                    Ok(ProviderEvent::TextDelta("smoke test OK.\n".into())),
                ])))
                .is_ok()
        );
        let marker = "synthetic-private-marker";
        let rejected = [
            vec![Ok(ProviderEvent::TextDelta(marker.into()))],
            vec![Ok(ProviderEvent::TextDelta(marker.repeat(1024)))],
            vec![
                Ok(ProviderEvent::TextDelta(marker.into())),
                Err(ProviderError::Cancelled),
            ],
            vec![Ok(ProviderEvent::ToolCallRequested {
                id: marker.into(),
                name: marker.into(),
                arguments_json: marker.into(),
            })],
        ];
        for events in rejected {
            let error = runtime
                .block_on(super::verify_smoke_response(stream(events)))
                .unwrap_err();
            assert!(!error.to_string().contains(marker));
        }
    }

    #[test]
    fn should_inspect_sessions_attention_and_recovery_events_without_mutations() {
        let directory = PrivateDir::new();
        let database_path = directory.0.join("sessions.sqlite3");
        let mut registry = SessionRegistry::open(&database_path).unwrap();
        registry.create("session-1", 10).unwrap();
        registry.enqueue("session-1", message(), 11).unwrap();
        registry.start_next("session-1", 12).unwrap();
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

        let mut sessions_json = Vec::new();
        run_client(
            Commands::Sessions { json: true },
            &socket_path,
            &mut sessions_json,
        )
        .unwrap();
        let sessions: serde_json::Value = serde_json::from_slice(&sessions_json).unwrap();
        assert_eq!(sessions[0]["session_id"], "session-1");
        assert_eq!(sessions[0]["status"], "paused");
        assert_eq!(sessions[0]["active_work_uncertain"], true);

        let mut attention_json = Vec::new();
        run_client(
            Commands::Attention {
                json: true,
                extended: false,
            },
            &socket_path,
            &mut attention_json,
        )
        .unwrap();
        let attention: serde_json::Value = serde_json::from_slice(&attention_json).unwrap();
        assert_eq!(attention[0]["session_id"], "session-1");
        assert_eq!(attention[0]["reason"], "recovery_review");

        let mut show_json = Vec::new();
        run_client(
            Commands::Show {
                session_id: "session-1".into(),
                json: true,
                events_after: Some(0),
            },
            &socket_path,
            &mut show_json,
        )
        .unwrap();
        let inspected: serde_json::Value = serde_json::from_slice(&show_json).unwrap();
        assert_eq!(inspected["snapshot"]["status"], "paused");
        assert_eq!(inspected["snapshot"]["active_work_uncertain"], true);
        assert_eq!(inspected["events"]["events"].as_array().unwrap().len(), 4);

        shutdown.store(true, Ordering::Release);
        server_thread.join().unwrap();
        assert!(!socket_path.exists());
    }

    #[test]
    fn session_listing_escapes_untrusted_terminal_controls_but_keeps_json_exact() {
        let directory = PrivateDir::new();
        let database_path = directory.0.join("sessions.sqlite3");
        let session_id = "synthetic\u{1b}[31m\u{202e}name";
        let mut registry = SessionRegistry::open(&database_path).unwrap();
        registry.create(session_id, 10).unwrap();
        drop(registry);
        let mut runtime = DaemonRuntime::open(&database_path, 20).unwrap();
        let socket_path = directory.0.join("daemon.sock");
        let server = IpcServer::bind(&socket_path).unwrap();
        let shutdown = Arc::new(AtomicBool::new(false));
        let server_shutdown = Arc::clone(&shutdown);
        let server_thread =
            thread::spawn(move || server.serve_until(&mut runtime, &server_shutdown).unwrap());
        let mut text = Vec::new();
        run_client(Commands::Sessions { json: false }, &socket_path, &mut text).unwrap();
        let text = String::from_utf8(text).unwrap();
        let mut json = Vec::new();
        run_client(Commands::Sessions { json: true }, &socket_path, &mut json).unwrap();
        shutdown.store(true, Ordering::Release);
        server_thread.join().unwrap();
        assert!(!text.contains('\u{1b}'));
        assert!(!text.contains('\u{202e}'));
        assert!(text.contains("\\u{1b}") && text.contains("\\u{202e}"));
        let parsed: serde_json::Value = serde_json::from_slice(&json).unwrap();
        assert_eq!(parsed[0]["session_id"], session_id);
    }

    #[test]
    fn should_display_workspace_review_paths_and_statuses_without_mutating_recovery() {
        let directory = PrivateDir::new();
        let database_path = directory.0.join("sessions.sqlite3");
        let workspace_path = directory.0.join("workspace");
        fs::create_dir(&workspace_path).unwrap();
        fs::write(workspace_path.join("review.txt"), b"private file contents").unwrap();
        fs::write(
            workspace_path.join("line\nbreak.txt"),
            b"another private file",
        )
        .unwrap();
        fs::write(
            workspace_path.join("tab\tbreak.txt"),
            b"tabbed private file",
        )
        .unwrap();
        fs::write(
            workspace_path.join("escape\u{1b}[31m.txt"),
            b"control private file",
        )
        .unwrap();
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
                .observe_workspace_file_with_hash("session-1", "review.txt", 11)
                .unwrap();
            registry
                .observe_workspace_file("session-1", "line\nbreak.txt", 12)
                .unwrap();
            registry
                .observe_workspace_file("session-1", "tab\tbreak.txt", 13)
                .unwrap();
            registry
                .observe_workspace_file("session-1", "escape\u{1b}[31m.txt", 14)
                .unwrap();
        }
        fs::write(
            workspace_path.join("review.txt"),
            b"changed private file contents",
        )
        .unwrap();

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

        let mut json_output = Vec::new();
        run_client(
            Commands::ReviewWorkspace {
                session_id: "session-1".into(),
                json: true,
            },
            &socket_path,
            &mut json_output,
        )
        .unwrap();
        let report: serde_json::Value = serde_json::from_slice(&json_output).unwrap();
        assert_eq!(report.as_array().unwrap().len(), 4);
        assert_eq!(report[0]["path"], "review.txt");
        assert_eq!(report[0]["status"], "changed");
        assert_eq!(report[1]["path"], "line\nbreak.txt");
        assert_eq!(report[1]["status"], "unchanged");
        assert_eq!(report[2]["path"], "tab\tbreak.txt");
        assert_eq!(report[2]["status"], "unchanged");
        assert_eq!(report[3]["path"], "escape\u{1b}[31m.txt");
        assert_eq!(report[3]["status"], "unchanged");
        assert!(
            !json_output
                .windows(b"private file contents".len())
                .any(|window| window == b"private file contents")
        );
        assert!(!String::from_utf8_lossy(&json_output).contains("content_sha256"));
        assert!(
            !String::from_utf8_lossy(&json_output).contains(&*workspace_path.to_string_lossy())
        );

        let mut text_output = Vec::new();
        run_client(
            Commands::ReviewWorkspace {
                session_id: "session-1".into(),
                json: false,
            },
            &socket_path,
            &mut text_output,
        )
        .unwrap();
        assert_eq!(
            String::from_utf8(text_output).unwrap(),
            "Read-only report; this does not authorize resuming.\n\"review.txt\"\tchanged\n\"line\\nbreak.txt\"\tunchanged\n\"tab\\tbreak.txt\"\tunchanged\n\"escape\\u{1b}[31m.txt\"\tunchanged\n"
        );
        assert!(!String::from_utf8_lossy(&json_output).contains('\u{1b}'));
        assert!(!String::from_utf8_lossy(&json_output).contains("private file contents"));

        shutdown.store(true, Ordering::Release);
        server_thread.join().unwrap();
        let registry = SessionRegistry::open(&database_path).unwrap();
        let session = registry.get("session-1").unwrap();
        assert_eq!(session.event_sequence, 5);
        assert!(!session.recovery_needs_revalidation);
        assert_eq!(
            session.status,
            carapana_storage::StoredSessionStatus::Paused
        );
    }
}
