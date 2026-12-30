use std::{
    cell::Cell,
    error::Error,
    fmt, fs,
    io::{self, Read, Write},
    os::unix::{
        fs::{FileTypeExt, MetadataExt, PermissionsExt},
        net::{UnixListener, UnixStream},
    },
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};

use carapana_core::command_approval::{
    LocalControlError, LocalOperatorDesk, OperatorGrant, with_local_control, with_operator_grant,
};
use carapana_protocol::{
    DaemonErrorCode, DaemonRequest, DaemonResponse, Envelope, SessionSnapshot,
};
use carapana_storage::{UserDatabaseError, user_database_path};

const MAX_FRAME_BYTES: usize = 64 * 1024;
const CONNECTION_TIMEOUT: Duration = Duration::from_secs(5);
const SOCKET_NAME: &str = "daemon.sock";
const MAX_CLIENT_CONNECTIONS: usize = 128;
const MAX_ACCEPTS_PER_TICK: usize = 32;
const MAX_READS_PER_TICK: usize = 8;

pub enum IpcError {
    Io(io::Error),
    InvalidFrame,
    UnsafeSocketPath(PathBuf),
    UserDatabase(UserDatabaseError),
    PersistentConnectionRequired,
    UnexpectedResponse,
    PeerIdentityRejected,
    Daemon(DaemonErrorCode),
}

impl fmt::Debug for IpcError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_tuple("IpcError")
            .field(&self.to_string())
            .finish()
    }
}

impl fmt::Display for IpcError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(formatter, "local daemon IPC failed: {:?}", error.kind()),
            Self::InvalidFrame => formatter.write_str("invalid local IPC frame"),
            Self::UnsafeSocketPath(_) => formatter.write_str(
                "refusing to use a socket outside a private directory or an existing path",
            ),
            Self::UserDatabase(error) => write!(formatter, "could not resolve IPC path: {error}"),
            Self::PersistentConnectionRequired => {
                formatter.write_str("attach/detach requires a persistent IPC connection")
            }
            Self::UnexpectedResponse => {
                formatter.write_str("daemon returned a response incompatible with the request")
            }
            Self::PeerIdentityRejected => {
                formatter.write_str("local IPC peer identity is unavailable or does not match")
            }
            Self::Daemon(code) => write!(formatter, "daemon request failed: {code:?}"),
        }
    }
}

impl Error for IpcError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::UserDatabase(error) => Some(error),
            Self::Io(_)
            | Self::InvalidFrame
            | Self::UnsafeSocketPath(_)
            | Self::PersistentConnectionRequired
            | Self::UnexpectedResponse
            | Self::PeerIdentityRejected
            | Self::Daemon(_) => None,
        }
    }
}

// Same-UID is a transport isolation check, not proof of an operator action or of a trustworthy
// process. Platforms without a verified peer-credential implementation fail closed.
fn verify_peer(stream: &UnixStream) -> Result<(), IpcError> {
    #[cfg(target_os = "linux")]
    let peer = nix::sys::socket::getsockopt(stream, nix::sys::socket::sockopt::PeerCredentials)
        .map(|credentials| credentials.uid());
    #[cfg(target_os = "macos")]
    let peer = nix::unistd::getpeereid(stream).map(|(uid, _)| uid.as_raw());
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    let peer: Result<u32, nix::errno::Errno> = Err(nix::errno::Errno::ENOTSUP);
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    let _ = stream;
    verify_peer_uid(peer.ok(), nix::unistd::geteuid().as_raw())
}

fn verify_peer_uid(peer: Option<u32>, expected: u32) -> Result<(), IpcError> {
    if peer != Some(expected) {
        return Err(IpcError::PeerIdentityRejected);
    }
    Ok(())
}

impl From<io::Error> for IpcError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<serde_json::Error> for IpcError {
    fn from(_: serde_json::Error) -> Self {
        Self::InvalidFrame
    }
}

impl From<UserDatabaseError> for IpcError {
    fn from(error: UserDatabaseError) -> Self {
        Self::UserDatabase(error)
    }
}

fn validate_socket_path_ancestors(path: &Path) -> Result<(), IpcError> {
    use std::path::Component;

    if !path.is_absolute() {
        return Err(IpcError::UnsafeSocketPath(path.to_owned()));
    }
    let parent = path
        .parent()
        .ok_or_else(|| IpcError::UnsafeSocketPath(path.to_owned()))?;

    let mut component_path = PathBuf::new();
    for component in parent.components() {
        match component {
            Component::RootDir => component_path.push(component.as_os_str()),
            Component::Normal(name) => component_path.push(name),
            Component::CurDir | Component::ParentDir | Component::Prefix(_) => {
                return Err(IpcError::UnsafeSocketPath(path.to_owned()));
            }
        }

        match fs::symlink_metadata(&component_path) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                return Err(IpcError::UnsafeSocketPath(component_path));
            }
            Ok(_) => {}
            Err(_) => return Err(IpcError::UnsafeSocketPath(component_path)),
        }
    }
    Ok(())
}

/// Single-process local socket listener for the versioned session API.
///
/// Existing paths (including stale sockets) are never removed on startup. The caller
/// must resolve a stale endpoint explicitly rather than risk unlinking another process's
/// socket. A socket created here is unlinked on drop only if the path still identifies
/// the same filesystem entry.
pub struct IpcServer {
    listener: UnixListener,
    path: PathBuf,
    device: u64,
    inode: u64,
}

impl IpcServer {
    /// Bind the conventional socket beside this user's SQLite database.
    pub fn bind_user() -> Result<Self, IpcError> {
        let path = user_database_path()?.with_file_name(SOCKET_NAME);
        Self::bind(path)
    }

    /// Bind only inside an existing owner-private directory (no group/other access).
    pub fn bind(path: impl AsRef<Path>) -> Result<Self, IpcError> {
        let path = path.as_ref().to_owned();
        validate_socket_path_ancestors(&path)?;
        let parent = path
            .parent()
            .ok_or_else(|| IpcError::UnsafeSocketPath(path.clone()))?;
        let directory = fs::symlink_metadata(parent)
            .map_err(|_| IpcError::UnsafeSocketPath(parent.to_owned()))?;
        if !directory.file_type().is_dir() || directory.mode() & 0o077 != 0 {
            return Err(IpcError::UnsafeSocketPath(parent.to_owned()));
        }
        if fs::symlink_metadata(&path).is_ok() {
            return Err(IpcError::UnsafeSocketPath(path));
        }

        let listener = UnixListener::bind(&path)?;
        if let Err(error) = fs::set_permissions(&path, fs::Permissions::from_mode(0o600)) {
            drop(listener);
            return Err(error.into());
        }
        let metadata = fs::symlink_metadata(&path)?;
        if !metadata.file_type().is_socket() || metadata.mode() & 0o077 != 0 {
            drop(listener);
            return Err(IpcError::UnsafeSocketPath(path));
        }

        Ok(Self {
            listener,
            path,
            device: metadata.dev(),
            inode: metadata.ino(),
        })
    }

    /// Accept and handle exactly one one-shot request. Attachments require `serve_until`.
    pub fn accept_once(&self, runtime: &mut crate::DaemonRuntime) -> Result<(), IpcError> {
        let (mut stream, _) = self.listener.accept()?;
        verify_peer(&stream)?;
        handle_connection(&mut stream, runtime)
    }

    /// Serve clients until the caller sets `shutdown` to true.
    ///
    /// The loop multiplexes one-shot queries and persistent attachments. Malformed
    /// requests, disconnects, and failed response writes only remove that connection.
    /// EOF implicitly detaches the client; explicit detach sends an acknowledgement.
    /// The socket is polled nonblocking so shutdown remains responsive. The host is
    /// responsible for translating OS shutdown signals into the atomic flag.
    pub fn serve_until(
        &self,
        runtime: &mut crate::DaemonRuntime,
        shutdown: &AtomicBool,
    ) -> Result<(), IpcError> {
        self.listener.set_nonblocking(true)?;
        let mut clients = Vec::<ClientConnection>::new();
        let result = 'serve: loop {
            if shutdown.load(Ordering::Acquire) {
                break Ok(());
            }
            let mut did_work = match self.accept_batch(&mut clients) {
                Ok(did_work) => did_work,
                Err(error) => break 'serve Err(error),
            };
            let mut index = 0;
            while index < clients.len() {
                let connected = clients[index].poll(runtime);
                did_work |= clients[index].did_work;
                clients[index].did_work = false;
                if connected {
                    index += 1;
                } else {
                    clients[index].detach(runtime);
                    clients.swap_remove(index);
                    did_work = true;
                }
            }
            if !did_work {
                thread::sleep(Duration::from_millis(10));
            }
        };
        for client in &mut clients {
            client.detach(runtime);
        }
        self.listener.set_nonblocking(false)?;
        result
    }

    fn accept_batch(&self, clients: &mut Vec<ClientConnection>) -> Result<bool, IpcError> {
        let mut did_work = false;
        for _ in 0..MAX_ACCEPTS_PER_TICK {
            match self.listener.accept() {
                Ok((stream, _)) => {
                    did_work = true;
                    if clients.len() >= MAX_CLIENT_CONNECTIONS || verify_peer(&stream).is_err() {
                        continue;
                    }
                    if stream.set_nonblocking(true).is_ok() {
                        clients.push(ClientConnection::new(stream));
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(IpcError::Io(error)),
            }
        }
        Ok(did_work)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

struct LocalControlScope<'a> {
    workspace: &'a str,
    task: &'static str,
    action: &'static str,
    subject: &'a str,
}

/// Scope of an operator mutation. Message text is intentionally not part of the scope.
fn local_control_scope(request: &DaemonRequest) -> Option<LocalControlScope<'_>> {
    match request {
        DaemonRequest::CreateSession { workspace_path } => Some(LocalControlScope {
            workspace: workspace_path,
            task: "create-session",
            action: "create-session",
            subject: workspace_path,
        }),
        DaemonRequest::EnqueueMessage { session_id, .. } => Some(LocalControlScope {
            workspace: session_id,
            task: "enqueue",
            action: "enqueue",
            subject: session_id,
        }),
        DaemonRequest::RemoveQueuedMessage {
            session_id,
            message_id,
            ..
        } => Some(LocalControlScope {
            workspace: session_id,
            task: "queue-remove",
            action: "remove",
            subject: message_id,
        }),
        DaemonRequest::MoveQueuedMessage {
            session_id,
            message_id,
            ..
        } => Some(LocalControlScope {
            workspace: session_id,
            task: "queue-move",
            action: "move",
            subject: message_id,
        }),
        DaemonRequest::EditQueuedMessage {
            session_id,
            message_id,
            ..
        } => Some(LocalControlScope {
            workspace: session_id,
            task: "queue-edit",
            action: "edit",
            subject: message_id,
        }),
        DaemonRequest::HibernateSession { session_id } => Some(LocalControlScope {
            workspace: session_id,
            task: "hibernate",
            action: "hibernate",
            subject: session_id,
        }),
        DaemonRequest::WakeSession { session_id } => Some(LocalControlScope {
            workspace: session_id,
            task: "wake",
            action: "wake",
            subject: session_id,
        }),
        DaemonRequest::AcknowledgeRecoveryPath { session_id, path } => Some(LocalControlScope {
            workspace: session_id,
            task: "recovery-ack",
            action: "acknowledge-recovery",
            subject: path,
        }),
        DaemonRequest::ResumeRecovered { session_id } => Some(LocalControlScope {
            workspace: session_id,
            task: "recovery-resume",
            action: "resume-recovered",
            subject: session_id,
        }),
        DaemonRequest::ConfirmProviderShare {
            session_id,
            provider,
        } => Some(LocalControlScope {
            workspace: session_id,
            task: "share-confirm",
            action: "confirm-provider-share",
            subject: provider,
        }),
        DaemonRequest::RevokeProviderShare {
            session_id,
            provider,
        } => Some(LocalControlScope {
            workspace: session_id,
            task: "share-revoke",
            action: "revoke-provider-share",
            subject: provider,
        }),
        DaemonRequest::InstallChatGptCatalog { .. } => Some(LocalControlScope {
            workspace: "chatgpt",
            task: "install-catalog",
            action: "install-chatgpt-catalog",
            subject: "chatgpt",
        }),
        _ => None,
    }
}

fn rejection_code(request: &DaemonRequest) -> DaemonErrorCode {
    match request {
        DaemonRequest::AcknowledgeRecoveryPath { .. } | DaemonRequest::ResumeRecovered { .. } => {
            DaemonErrorCode::RecoveryBlocked
        }
        DaemonRequest::HibernateSession { .. } => DaemonErrorCode::HibernationBlocked,
        DaemonRequest::WakeSession { .. } => DaemonErrorCode::SessionNotHibernated,
        DaemonRequest::CreateSession { .. } => DaemonErrorCode::WorkspaceCreationRejected,
        DaemonRequest::ConfirmProviderShare { .. } | DaemonRequest::RevokeProviderShare { .. } => {
            DaemonErrorCode::ProviderShareRejected
        }
        DaemonRequest::InstallChatGptCatalog { .. } => DaemonErrorCode::CatalogRejected,
        _ => DaemonErrorCode::InvalidQueuedMessage,
    }
}

struct OwnedLocalControl {
    workspace: String,
    task: &'static str,
    action: &'static str,
    subject: String,
    code: DaemonErrorCode,
}

/// Copy the mutation scope so the request itself can move into the effect.
/// Message text is not copied.
fn operator_step_applies(scope: Option<&OwnedLocalControl>) -> bool {
    let Some(scope) = scope else {
        return false;
    };
    !scope.action.is_empty()
        && !scope.subject.trim().is_empty()
        && !scope.workspace.trim().is_empty()
        && !scope.task.is_empty()
}

fn owned_local_control(request: &DaemonRequest) -> Option<OwnedLocalControl> {
    let scope = local_control_scope(request)?;
    Some(OwnedLocalControl {
        workspace: scope.workspace.to_owned(),
        task: scope.task,
        action: scope.action,
        subject: scope.subject.to_owned(),
        code: rejection_code(request),
    })
}

thread_local! {
    static LOCAL_CONTROL_DEPTH: Cell<u32> = const { Cell::new(0) };
}

struct LocalControlGuard;

impl LocalControlGuard {
    fn enter() -> Self {
        LOCAL_CONTROL_DEPTH.with(|depth| {
            depth.set(depth.get().saturating_add(1));
        });
        Self
    }
}

impl Drop for LocalControlGuard {
    fn drop(&mut self) {
        LOCAL_CONTROL_DEPTH.with(|depth| {
            depth.set(depth.get().saturating_sub(1));
        });
    }
}

pub(crate) fn local_control_is_active() -> bool {
    LOCAL_CONTROL_DEPTH.with(|depth| depth.get() > 0)
}

pub(crate) fn request_requires_local_control(request: &DaemonRequest) -> bool {
    local_control_scope(request).is_some()
}

/// In-process test seam. It records an operator step and then runs the mutation.
/// A socket accept does not do this. The recorded step is not a click, and another
/// same-user peer still has its own desk.
#[cfg(test)]
pub(crate) fn handle_under_local_desk(
    runtime: &mut crate::DaemonRuntime,
    request: Envelope<DaemonRequest>,
) -> Envelope<DaemonResponse> {
    let operator = LocalOperatorDesk::mint();
    let scope = owned_local_control(&request.payload);
    let grant = scope
        .as_ref()
        .and_then(|scope| operator.confirm_operator(scope.action, &scope.subject).ok());
    match grant {
        Some(grant) => {
            apply_with_operator_grant(&operator, grant, scope, || runtime.handle(request))
        }
        None => apply_with_local_control(&operator, scope, || runtime.handle(request)),
    }
}

/// Run `effect` while this desk still holds the approval request.
/// Non-mutations and empty scopes still run the effect. A rejected desk does not.
/// The authority is the one minted for the connection, not a frame field.
fn apply_with_local_control(
    desk: &LocalOperatorDesk,
    scope: Option<OwnedLocalControl>,
    effect: impl FnOnce() -> Envelope<DaemonResponse>,
) -> Envelope<DaemonResponse> {
    let _guard = LocalControlGuard::enter();
    let Some(scope) = scope else {
        return effect();
    };
    let code = scope.code;
    match with_local_control(
        desk,
        &scope.workspace,
        scope.task,
        scope.action,
        &scope.subject,
        effect,
    ) {
        Ok(response) => response,
        Err(LocalControlError::Rejected | LocalControlError::AwaitingOperator) => {
            Envelope::new(DaemonResponse::Error { code })
        }
    }
}

/// Run `effect` only when `grant` was recorded by this desk for the same action and subject.
/// A missing or mismatched grant does not run the effect. The grant is not a click.
fn apply_with_operator_grant(
    desk: &LocalOperatorDesk,
    grant: OperatorGrant,
    scope: Option<OwnedLocalControl>,
    effect: impl FnOnce() -> Envelope<DaemonResponse>,
) -> Envelope<DaemonResponse> {
    let _guard = LocalControlGuard::enter();
    let Some(scope) = scope else {
        return effect();
    };
    let code = scope.code;
    match with_operator_grant(
        desk,
        grant,
        &scope.workspace,
        scope.task,
        scope.action,
        &scope.subject,
        effect,
    ) {
        Ok(response) => response,
        Err(LocalControlError::Rejected | LocalControlError::AwaitingOperator) => {
            Envelope::new(DaemonResponse::Error { code })
        }
    }
}

fn handle_connection(
    stream: &mut UnixStream,
    runtime: &mut crate::DaemonRuntime,
) -> Result<(), IpcError> {
    stream.set_read_timeout(Some(CONNECTION_TIMEOUT))?;
    stream.set_write_timeout(Some(CONNECTION_TIMEOUT))?;
    let request: Envelope<DaemonRequest> = read_json_frame(stream)?;
    check_request_content(&request)?;
    // One-shot accepts mint a desk for this request only. It is not read from the frame
    // and cannot approve a request opened by another connection.
    let operator = LocalOperatorDesk::mint();
    let scope = owned_local_control(&request.payload);
    let response = apply_with_local_control(&operator, scope, || runtime.handle(request));
    write_checked_response(stream, &response)
}

impl Drop for IpcServer {
    fn drop(&mut self) {
        if let Ok(metadata) = fs::symlink_metadata(&self.path)
            && metadata.file_type().is_socket()
            && metadata.dev() == self.device
            && metadata.ino() == self.inode
        {
            let _ = fs::remove_file(&self.path);
        }
    }
}

/// Send one versioned request and receive one response over the local socket.
pub fn request(
    path: impl AsRef<Path>,
    request: Envelope<DaemonRequest>,
) -> Result<Envelope<DaemonResponse>, IpcError> {
    if matches!(
        request.payload,
        DaemonRequest::Attach { .. }
            | DaemonRequest::EventsAfter { .. }
            | DaemonRequest::EventsAfterWithQueueChanges { .. }
            | DaemonRequest::EventsAfterWithQueueMoves { .. }
            | DaemonRequest::EventsAfterWithQueueEdits { .. }
            | DaemonRequest::EventsAfterWithPauseOutcomes { .. }
            | DaemonRequest::Detach {}
    ) {
        return Err(IpcError::PersistentConnectionRequired);
    }
    check_request_content(&request)?;
    let mut stream = UnixStream::connect(path)?;
    verify_peer(&stream)?;
    stream.set_read_timeout(Some(CONNECTION_TIMEOUT))?;
    stream.set_write_timeout(Some(CONNECTION_TIMEOUT))?;
    if let Some(step_payload) = recorded_operator_step(&request.payload) {
        let step = Envelope::new(step_payload);
        check_request_content(&step)?;
        write_json_frame(&mut stream, &step)?;
        let recorded = read_checked_response(&mut stream)?;
        // Nothing was mutated yet, so only the recorded step may continue. A success for the
        // mutation here would report an effect that was never requested.
        match recorded.payload {
            DaemonResponse::OperatorStepRecorded => {}
            DaemonResponse::Error { .. } => return Ok(recorded),
            _ => return Err(IpcError::InvalidFrame),
        }
    }
    write_json_frame(&mut stream, &request)?;
    read_checked_response(&mut stream)
}

fn recorded_operator_step(request: &DaemonRequest) -> Option<DaemonRequest> {
    let scope = local_control_scope(request)?;
    let owned = OwnedLocalControl {
        workspace: scope.workspace.to_owned(),
        task: scope.task,
        action: scope.action,
        subject: scope.subject.to_owned(),
        code: rejection_code(request),
    };
    if !operator_step_applies(Some(&owned)) {
        return None;
    }
    Some(DaemonRequest::RecordOperatorStep {
        action: owned.action.to_owned(),
        subject: owned.subject,
    })
}

/// A completed item is returned only after all fragments are validated and decoded.
pub struct QueueItemRead {
    pub event_sequence: i64,
    pub item: carapana_protocol::QueuedMessage,
    pub has_more_items: bool,
}

/// A bounded metadata page; IDs may still contain sensitive information.
pub struct QueueIdentitiesRead {
    pub event_sequence: i64,
    pub index: u64,
    pub message_ids: Vec<String>,
    pub has_more: bool,
}

#[derive(Debug)]
pub enum QueueIdentitiesReadError {
    Ipc(IpcError),
    Conflict,
    InvalidCursor,
    IdentityTooLarge,
    InvalidPage,
}

/// Read one page without an automatic fallback to older daemon operations.
pub fn read_queue_identities_page(
    path: impl AsRef<Path>,
    session_id: &str,
    index: u64,
    expected_sequence: Option<i64>,
    limit: u8,
) -> Result<QueueIdentitiesRead, QueueIdentitiesReadError> {
    use carapana_protocol::QueueIdentitiesPageResult as Page;
    if limit == 0
        || limit > 64
        || (index != 0 && expected_sequence.is_none())
        || expected_sequence.is_some_and(|value| value <= 0)
    {
        return Err(QueueIdentitiesReadError::InvalidCursor);
    }
    let response = request(
        path,
        Envelope::new(DaemonRequest::QueueIdentitiesPage {
            session_id: session_id.to_owned(),
            index,
            expected_sequence,
            limit,
        }),
    )
    .map_err(QueueIdentitiesReadError::Ipc)?;
    match response.payload {
        DaemonResponse::QueueIdentitiesPage {
            result:
                Page::Page {
                    event_sequence,
                    index: returned_index,
                    message_ids,
                    has_more,
                },
        } => {
            let mut seen = std::collections::HashSet::new();
            if event_sequence <= 0
                || expected_sequence.is_some_and(|value| value != event_sequence)
                || returned_index != index
                || message_ids.len() > usize::from(limit)
                || (has_more && message_ids.is_empty())
                || u64::try_from(message_ids.len())
                    .ok()
                    .and_then(|length| index.checked_add(length))
                    .is_none()
            {
                return Err(QueueIdentitiesReadError::InvalidPage);
            }
            for id in &message_ids {
                if id.trim().is_empty() || !seen.insert(id.as_str()) {
                    return Err(QueueIdentitiesReadError::InvalidPage);
                }
            }
            Ok(QueueIdentitiesRead {
                event_sequence,
                index,
                message_ids,
                has_more,
            })
        }
        DaemonResponse::QueueIdentitiesPage {
            result: Page::Conflict,
        } => Err(QueueIdentitiesReadError::Conflict),
        DaemonResponse::QueueIdentitiesPage {
            result: Page::InvalidCursor,
        } => Err(QueueIdentitiesReadError::InvalidCursor),
        DaemonResponse::QueueIdentitiesPage {
            result: Page::IdentityTooLarge,
        } => Err(QueueIdentitiesReadError::IdentityTooLarge),
        DaemonResponse::Error { code } => {
            Err(QueueIdentitiesReadError::Ipc(IpcError::Daemon(code)))
        }
        _ => Err(QueueIdentitiesReadError::InvalidPage),
    }
}

#[derive(Debug)]
pub enum QueueItemReadError {
    Ipc(IpcError),
    Conflict,
    NotQueued,
    InvalidCursor,
    ContentRejected,
    ItemExceedsBudget,
    InvalidFragment,
}

/// `max_bytes` is a caller-selected memory budget, not a persistent queue limit.
pub fn read_queue_item(
    path: impl AsRef<Path>,
    session_id: &str,
    index: u64,
    expected_sequence: Option<i64>,
    max_bytes: usize,
) -> Result<QueueItemRead, QueueItemReadError> {
    assemble_queue_item(index, expected_sequence, max_bytes, |offset, sequence| {
        let response = request(
            path.as_ref(),
            Envelope::new(DaemonRequest::QueueItemFragment {
                session_id: session_id.to_owned(),
                index,
                offset,
                expected_sequence: sequence,
            }),
        )
        .map_err(QueueItemReadError::Ipc)?;
        match response.payload {
            DaemonResponse::QueueItemFragment { result } => Ok(result),
            DaemonResponse::Error { code } => Err(QueueItemReadError::Ipc(IpcError::Daemon(code))),
            _ => Err(QueueItemReadError::InvalidFragment),
        }
    })
}

fn assemble_queue_item<F>(
    index: u64,
    expected_sequence: Option<i64>,
    max_bytes: usize,
    mut fetch: F,
) -> Result<QueueItemRead, QueueItemReadError>
where
    F: FnMut(
        u64,
        Option<i64>,
    ) -> Result<carapana_protocol::QueueItemFragmentResult, QueueItemReadError>,
{
    use carapana_protocol::QueueItemFragmentResult;
    let mut data = Vec::new();
    let mut sequence = expected_sequence;
    let mut metadata: Option<(usize, bool)> = None;
    loop {
        let offset = u64::try_from(data.len()).map_err(|_| QueueItemReadError::InvalidFragment)?;
        let result = fetch(offset, sequence)?;
        let (event_sequence, returned_index, returned_offset, total_bytes, bytes, has_more_items) =
            match result {
                QueueItemFragmentResult::Fragment {
                    event_sequence,
                    index,
                    offset,
                    total_bytes,
                    bytes,
                    has_more_items,
                } => (
                    event_sequence,
                    index,
                    offset,
                    total_bytes,
                    bytes,
                    has_more_items,
                ),
                QueueItemFragmentResult::Conflict => return Err(QueueItemReadError::Conflict),
                QueueItemFragmentResult::NotQueued if data.is_empty() => {
                    return Err(QueueItemReadError::NotQueued);
                }
                QueueItemFragmentResult::InvalidCursor => {
                    return Err(QueueItemReadError::InvalidCursor);
                }
                QueueItemFragmentResult::ContentRejected => {
                    return Err(QueueItemReadError::ContentRejected);
                }
                _ => return Err(QueueItemReadError::InvalidFragment),
            };
        let total =
            usize::try_from(total_bytes).map_err(|_| QueueItemReadError::ItemExceedsBudget)?;
        if total > max_bytes {
            return Err(QueueItemReadError::ItemExceedsBudget);
        }
        if event_sequence < 1
            || sequence.is_some_and(|value| value != event_sequence)
            || returned_index != index
            || returned_offset != offset
            || bytes.is_empty()
            || bytes.len() > carapana_protocol::MAX_QUEUE_ITEM_FRAGMENT_BYTES
            || metadata.is_some_and(|value| value != (total, has_more_items))
            || bytes.len() > total.saturating_sub(data.len())
        {
            return Err(QueueItemReadError::InvalidFragment);
        }
        sequence = Some(event_sequence);
        metadata = Some((total, has_more_items));
        data.try_reserve(bytes.len())
            .map_err(|_| QueueItemReadError::ItemExceedsBudget)?;
        data.extend_from_slice(&bytes);
        if data.len() == total {
            if carapana_storage::release_is_restricted(&data) {
                return Err(QueueItemReadError::ContentRejected);
            }
            let item: carapana_protocol::QueuedMessage =
                serde_json::from_slice(&data).map_err(|_| QueueItemReadError::InvalidFragment)?;
            let canonical =
                serde_json::to_vec(&item).map_err(|_| QueueItemReadError::InvalidFragment)?;
            if carapana_storage::release_is_restricted(&canonical) {
                return Err(QueueItemReadError::ContentRejected);
            }
            return Ok(QueueItemRead {
                event_sequence,
                item,
                has_more_items,
            });
        }
    }
}

/// Persistent attachment to a session. Dropping the handle detaches via EOF.
pub struct IpcAttachment {
    stream: UnixStream,
    snapshot: SessionSnapshot,
}

impl IpcAttachment {
    pub fn attach(path: impl AsRef<Path>, session_id: impl Into<String>) -> Result<Self, IpcError> {
        let session_id = session_id.into();
        let request = Envelope::new(DaemonRequest::Attach {
            session_id: session_id.clone(),
        });
        check_request_content(&request)?;
        let mut stream = UnixStream::connect(path)?;
        verify_peer(&stream)?;
        stream.set_read_timeout(Some(CONNECTION_TIMEOUT))?;
        stream.set_write_timeout(Some(CONNECTION_TIMEOUT))?;
        write_json_frame(&mut stream, &request)?;
        let response = read_checked_response(&mut stream)?;
        let snapshot = match response.payload {
            DaemonResponse::Attached { snapshot } if snapshot.session_id == session_id => snapshot,
            DaemonResponse::Error { code } => return Err(IpcError::Daemon(code)),
            _ => return Err(IpcError::UnexpectedResponse),
        };
        Ok(Self {
            stream,
            snapshot: *snapshot,
        })
    }

    pub fn snapshot(&self) -> &SessionSnapshot {
        &self.snapshot
    }

    /// Fetch the next bounded page after the last sequence the client applied.
    pub fn events_after(
        &mut self,
        after_sequence: i64,
    ) -> Result<carapana_protocol::SessionEventBatch, IpcError> {
        write_json_frame(
            &mut self.stream,
            &Envelope::new(DaemonRequest::EventsAfter { after_sequence }),
        )?;
        let response = read_checked_response(&mut self.stream)?;
        let batch = match response.payload {
            DaemonResponse::Events { batch } => batch,
            DaemonResponse::Error { code } => return Err(IpcError::Daemon(code)),
            _ => return Err(IpcError::UnexpectedResponse),
        };
        validate_event_page(
            after_sequence,
            batch.events.iter().map(|event| event.sequence),
            batch.next_sequence,
            batch.has_more,
        )?;
        Ok(*batch)
    }

    /// Opt in to events that include durable queue removals.
    pub fn events_after_with_queue_changes(
        &mut self,
        after_sequence: i64,
    ) -> Result<carapana_protocol::QueueAwareEventBatch, IpcError> {
        write_json_frame(
            &mut self.stream,
            &Envelope::new(DaemonRequest::EventsAfterWithQueueChanges { after_sequence }),
        )?;
        match read_checked_response(&mut self.stream)?.payload {
            DaemonResponse::QueueAwareEvents { batch } => {
                validate_event_page(
                    after_sequence,
                    batch.events.iter().map(|event| event.sequence),
                    batch.next_sequence,
                    batch.has_more,
                )?;
                Ok(*batch)
            }
            DaemonResponse::Error { code } => Err(IpcError::Daemon(code)),
            _ => Err(IpcError::UnexpectedResponse),
        }
    }

    /// Opt in to events that include both removals and queue moves.
    pub fn events_after_with_queue_moves(
        &mut self,
        after_sequence: i64,
    ) -> Result<carapana_protocol::QueueMoveEventBatch, IpcError> {
        write_json_frame(
            &mut self.stream,
            &Envelope::new(DaemonRequest::EventsAfterWithQueueMoves { after_sequence }),
        )?;
        match read_checked_response(&mut self.stream)?.payload {
            DaemonResponse::QueueMoveEvents { batch } => {
                validate_event_page(
                    after_sequence,
                    batch.events.iter().map(|event| event.sequence),
                    batch.next_sequence,
                    batch.has_more,
                )?;
                Ok(*batch)
            }
            DaemonResponse::Error { code } => Err(IpcError::Daemon(code)),
            _ => Err(IpcError::UnexpectedResponse),
        }
    }

    /// Opt in to events that include queue edits, moves, and removals.
    pub fn events_after_with_queue_edits(
        &mut self,
        after_sequence: i64,
    ) -> Result<carapana_protocol::QueueEditEventBatch, IpcError> {
        write_json_frame(
            &mut self.stream,
            &Envelope::new(DaemonRequest::EventsAfterWithQueueEdits { after_sequence }),
        )?;
        match read_checked_response(&mut self.stream)?.payload {
            DaemonResponse::QueueEditEvents { batch } => {
                validate_event_page(
                    after_sequence,
                    batch.events.iter().map(|event| event.sequence),
                    batch.next_sequence,
                    batch.has_more,
                )?;
                Ok(*batch)
            }
            DaemonResponse::Error { code } => Err(IpcError::Daemon(code)),
            _ => Err(IpcError::UnexpectedResponse),
        }
    }

    /// Opt in to historical pause outcomes bound to the active message at that sequence.
    pub fn events_after_with_pause_outcomes(
        &mut self,
        after_sequence: i64,
    ) -> Result<carapana_protocol::PauseOutcomeEventBatch, IpcError> {
        write_json_frame(
            &mut self.stream,
            &Envelope::new(DaemonRequest::EventsAfterWithPauseOutcomes { after_sequence }),
        )?;
        match read_checked_response(&mut self.stream)?.payload {
            DaemonResponse::PauseOutcomeEvents { batch } => {
                validate_event_page(
                    after_sequence,
                    batch.events.iter().map(|event| event.sequence),
                    batch.next_sequence,
                    batch.has_more,
                )?;
                Ok(*batch)
            }
            DaemonResponse::Error { code } => Err(IpcError::Daemon(code)),
            _ => Err(IpcError::UnexpectedResponse),
        }
    }

    pub fn detach(mut self) -> Result<u64, IpcError> {
        write_json_frame(&mut self.stream, &Envelope::new(DaemonRequest::Detach {}))?;
        let response = read_checked_response(&mut self.stream)?;
        let DaemonResponse::Detached {
            remaining_attached_clients,
        } = response.payload
        else {
            return Err(IpcError::UnexpectedResponse);
        };
        Ok(remaining_attached_clients)
    }
}

fn validate_event_page(
    after_sequence: i64,
    sequences: impl IntoIterator<Item = i64>,
    next_sequence: i64,
    has_more: bool,
) -> Result<(), IpcError> {
    if after_sequence < 0 {
        return Err(IpcError::UnexpectedResponse);
    }
    let mut last = after_sequence;
    for sequence in sequences {
        if sequence <= last || sequence > next_sequence {
            return Err(IpcError::UnexpectedResponse);
        }
        last = sequence;
    }
    if next_sequence < after_sequence || (has_more && next_sequence == after_sequence) {
        return Err(IpcError::UnexpectedResponse);
    }
    Ok(())
}

struct ClientConnection {
    stream: UnixStream,
    incoming: Vec<u8>,
    outgoing: Vec<u8>,
    attached_session: Option<String>,
    close_after_write: bool,
    did_work: bool,
    frame_started: Option<Instant>,
    write_started: Option<Instant>,
    /// Minted when this verified local peer is accepted. Never decoded from a frame.
    operator: LocalOperatorDesk,
    /// Set only by `RecordOperatorStep` on this connection. A frame cannot rebuild it.
    /// Holding one is not a click.
    pending_grant: Option<OperatorGrant>,
}

impl ClientConnection {
    fn detach(&mut self, runtime: &mut crate::DaemonRuntime) {
        if let Some(session_id) = self.attached_session.take() {
            runtime.detach(&session_id);
        }
    }

    fn new(stream: UnixStream) -> Self {
        Self {
            stream,
            incoming: Vec::new(),
            outgoing: Vec::new(),
            attached_session: None,
            close_after_write: false,
            did_work: false,
            frame_started: Some(Instant::now()),
            write_started: None,
            operator: LocalOperatorDesk::mint(),
            pending_grant: None,
        }
    }

    fn poll(&mut self, runtime: &mut crate::DaemonRuntime) -> bool {
        if self
            .frame_started
            .is_some_and(|started| started.elapsed() >= CONNECTION_TIMEOUT)
            || self
                .write_started
                .is_some_and(|started| started.elapsed() >= CONNECTION_TIMEOUT)
        {
            return false;
        }
        if !self.close_after_write {
            let mut buffer = [0; 8192];
            for _ in 0..MAX_READS_PER_TICK {
                match self.stream.read(&mut buffer) {
                    Ok(0) => return false,
                    Ok(read) => {
                        self.did_work = true;
                        if self.frame_started.is_none() {
                            self.frame_started = Some(Instant::now());
                        }
                        self.incoming.extend_from_slice(&buffer[..read]);
                        if self.process_frames(runtime).is_err() {
                            return false;
                        }
                        if self.attached_session.is_some() && self.incoming.is_empty() {
                            self.frame_started = None;
                        }
                        if self.close_after_write {
                            break;
                        }
                    }
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                    Err(_) => return false,
                }
            }
        }

        while !self.outgoing.is_empty() {
            match self.stream.write(&self.outgoing) {
                Ok(0) => return false,
                Ok(written) => {
                    self.outgoing.drain(..written);
                    self.did_work = true;
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => return false,
            }
        }
        if self.outgoing.is_empty() {
            self.write_started = None;
        }
        !(self.close_after_write && self.outgoing.is_empty())
    }

    fn process_frames(&mut self, runtime: &mut crate::DaemonRuntime) -> Result<(), IpcError> {
        loop {
            if self.incoming.len() < 4 {
                return Ok(());
            }
            let length = usize::try_from(u32::from_be_bytes(
                self.incoming[..4]
                    .try_into()
                    .map_err(|_| IpcError::InvalidFrame)?,
            ))
            .map_err(|_| IpcError::InvalidFrame)?;
            if length == 0 || length > MAX_FRAME_BYTES {
                return Err(IpcError::InvalidFrame);
            }
            let frame_length = 4 + length;
            if self.incoming.len() < frame_length {
                return Ok(());
            }
            let frame = self.incoming[4..frame_length].to_vec();
            self.incoming.drain(..frame_length);
            let request: Envelope<DaemonRequest> = serde_json::from_slice(&frame)?;
            check_request_content(&request)?;
            let response = self.handle_request(runtime, request);
            let mut encoded = Vec::new();
            write_checked_response(&mut encoded, &response)?;
            if self.outgoing.len() + encoded.len() > 2 * (MAX_FRAME_BYTES + 4) {
                return Err(IpcError::InvalidFrame);
            }
            if self.outgoing.is_empty() {
                self.write_started = Some(Instant::now());
            }
            self.outgoing.extend_from_slice(&encoded);
            self.did_work = true;
            if self.close_after_write {
                return Ok(());
            }
        }
    }

    fn handle_request(
        &mut self,
        runtime: &mut crate::DaemonRuntime,
        request: Envelope<DaemonRequest>,
    ) -> Envelope<DaemonResponse> {
        if let DaemonRequest::RecordOperatorStep { action, subject } = request.payload {
            return self.record_operator_step(action, subject);
        }
        let operator = self.operator.clone();
        let scope = owned_local_control(&request.payload);
        let grant = if operator_step_applies(scope.as_ref()) {
            self.pending_grant.take()
        } else {
            None
        };
        if let Some(grant) = grant {
            return apply_with_operator_grant(&operator, grant, scope, || {
                self.dispatch_request(runtime, request)
            });
        }
        apply_with_local_control(&operator, scope, || self.dispatch_request(runtime, request))
    }

    fn record_operator_step(
        &mut self,
        action: String,
        subject: String,
    ) -> Envelope<DaemonResponse> {
        match self.operator.confirm_operator(&action, &subject) {
            Ok(grant) => {
                self.pending_grant = Some(grant);
                Envelope::new(DaemonResponse::OperatorStepRecorded)
            }
            Err(_) => Envelope::new(DaemonResponse::Error {
                code: carapana_protocol::DaemonErrorCode::InvalidQueuedMessage,
            }),
        }
    }

    fn dispatch_request(
        &mut self,
        runtime: &mut crate::DaemonRuntime,
        request: Envelope<DaemonRequest>,
    ) -> Envelope<DaemonResponse> {
        match (self.attached_session.as_deref(), request.payload) {
            (None, DaemonRequest::Attach { session_id }) => {
                let response = runtime.attach(&session_id);
                if matches!(response.payload, DaemonResponse::Attached { .. }) {
                    self.attached_session = Some(session_id);
                }
                response
            }
            (Some(session_id), DaemonRequest::Detach {}) => {
                let remaining_attached_clients = runtime.detach(session_id);
                self.attached_session = None;
                self.close_after_write = true;
                Envelope::new(DaemonResponse::Detached {
                    remaining_attached_clients,
                })
            }
            (None, DaemonRequest::Detach {}) => Envelope::new(DaemonResponse::Error {
                code: carapana_protocol::DaemonErrorCode::NotAttached,
            }),
            (Some(_), DaemonRequest::Attach { .. }) => Envelope::new(DaemonResponse::Error {
                code: carapana_protocol::DaemonErrorCode::AlreadyAttached,
            }),
            (None, DaemonRequest::EventsAfter { .. }) => Envelope::new(DaemonResponse::Error {
                code: carapana_protocol::DaemonErrorCode::NotAttached,
            }),
            (None, DaemonRequest::EventsAfterWithQueueChanges { .. }) => {
                Envelope::new(DaemonResponse::Error {
                    code: carapana_protocol::DaemonErrorCode::NotAttached,
                })
            }
            (None, DaemonRequest::EventsAfterWithQueueMoves { .. }) => {
                Envelope::new(DaemonResponse::Error {
                    code: carapana_protocol::DaemonErrorCode::NotAttached,
                })
            }
            (Some(session_id), DaemonRequest::EventsAfterWithQueueMoves { after_sequence }) => {
                match runtime.events_after_with_queue_moves(session_id, after_sequence) {
                    Ok(batch) => Envelope::new(DaemonResponse::QueueMoveEvents {
                        batch: Box::new(batch),
                    }),
                    Err(error) => Envelope::new(DaemonResponse::Error {
                        code: match error {
                            carapana_storage::SessionStoreError::SessionNotFound => {
                                carapana_protocol::DaemonErrorCode::SessionNotFound
                            }
                            carapana_storage::SessionStoreError::InvalidEventCursor => {
                                carapana_protocol::DaemonErrorCode::InvalidEventCursor
                            }
                            _ => carapana_protocol::DaemonErrorCode::StorageUnavailable,
                        },
                    }),
                }
            }
            (Some(session_id), DaemonRequest::EventsAfterWithQueueChanges { after_sequence }) => {
                match runtime.events_after_with_queue_changes(session_id, after_sequence) {
                    Ok(batch) => Envelope::new(DaemonResponse::QueueAwareEvents {
                        batch: Box::new(batch),
                    }),
                    Err(error) => Envelope::new(DaemonResponse::Error {
                        code: match error {
                            carapana_storage::SessionStoreError::SessionNotFound => {
                                carapana_protocol::DaemonErrorCode::SessionNotFound
                            }
                            carapana_storage::SessionStoreError::InvalidEventCursor => {
                                carapana_protocol::DaemonErrorCode::InvalidEventCursor
                            }
                            _ => carapana_protocol::DaemonErrorCode::StorageUnavailable,
                        },
                    }),
                }
            }
            (None, DaemonRequest::EventsAfterWithQueueEdits { .. }) => {
                Envelope::new(DaemonResponse::Error {
                    code: carapana_protocol::DaemonErrorCode::NotAttached,
                })
            }
            (None, DaemonRequest::EventsAfterWithPauseOutcomes { .. }) => {
                Envelope::new(DaemonResponse::Error {
                    code: carapana_protocol::DaemonErrorCode::NotAttached,
                })
            }
            (Some(session_id), DaemonRequest::EventsAfterWithPauseOutcomes { after_sequence }) => {
                match runtime.events_after_with_pause_outcomes(session_id, after_sequence) {
                    Ok(batch) => Envelope::new(DaemonResponse::PauseOutcomeEvents {
                        batch: Box::new(batch),
                    }),
                    Err(error) => Envelope::new(DaemonResponse::Error {
                        code: match error {
                            carapana_storage::SessionStoreError::SessionNotFound => {
                                carapana_protocol::DaemonErrorCode::SessionNotFound
                            }
                            carapana_storage::SessionStoreError::InvalidEventCursor => {
                                carapana_protocol::DaemonErrorCode::InvalidEventCursor
                            }
                            _ => carapana_protocol::DaemonErrorCode::StorageUnavailable,
                        },
                    }),
                }
            }
            (Some(session_id), DaemonRequest::EventsAfterWithQueueEdits { after_sequence }) => {
                match runtime.events_after_with_queue_edits(session_id, after_sequence) {
                    Ok(batch) => Envelope::new(DaemonResponse::QueueEditEvents {
                        batch: Box::new(batch),
                    }),
                    Err(error) => Envelope::new(DaemonResponse::Error {
                        code: match error {
                            carapana_storage::SessionStoreError::SessionNotFound => {
                                carapana_protocol::DaemonErrorCode::SessionNotFound
                            }
                            carapana_storage::SessionStoreError::InvalidEventCursor => {
                                carapana_protocol::DaemonErrorCode::InvalidEventCursor
                            }
                            _ => carapana_protocol::DaemonErrorCode::StorageUnavailable,
                        },
                    }),
                }
            }
            (Some(session_id), DaemonRequest::EventsAfter { after_sequence }) => {
                match runtime.events_after(session_id, after_sequence) {
                    Ok(batch) => Envelope::new(DaemonResponse::Events {
                        batch: Box::new(batch),
                    }),
                    Err(error) => Envelope::new(DaemonResponse::Error {
                        code: match error {
                            carapana_storage::SessionStoreError::SessionNotFound => {
                                carapana_protocol::DaemonErrorCode::SessionNotFound
                            }
                            carapana_storage::SessionStoreError::InvalidEventCursor => {
                                carapana_protocol::DaemonErrorCode::InvalidEventCursor
                            }
                            _ => carapana_protocol::DaemonErrorCode::StorageUnavailable,
                        },
                    }),
                }
            }
            (
                _,
                request @ (DaemonRequest::ListSessions {}
                | DaemonRequest::QueueTimeline { .. }
                | DaemonRequest::QueueItemPage { .. }
                | DaemonRequest::QueueItemFragment { .. }
                | DaemonRequest::QueueItemIdentity { .. }
                | DaemonRequest::QueueHeadIdentity { .. }
                | DaemonRequest::QueueIdentitiesPage { .. }
                | DaemonRequest::ListAttention {}
                | DaemonRequest::ListAttentionExtended {}
                | DaemonRequest::CreateSession { .. }
                | DaemonRequest::EnqueueMessage { .. }
                | DaemonRequest::RemoveQueuedMessage { .. }
                | DaemonRequest::MoveQueuedMessage { .. }
                | DaemonRequest::EditQueuedMessage { .. }
                | DaemonRequest::HibernateSession { .. }
                | DaemonRequest::WakeSession { .. }
                | DaemonRequest::ReviewWorkspace { .. }
                | DaemonRequest::InspectPauseReason { .. }
                | DaemonRequest::AcknowledgeRecoveryPath { .. }
                | DaemonRequest::ResumeRecovered { .. }
                | DaemonRequest::ConfirmProviderShare { .. }
                | DaemonRequest::RevokeProviderShare { .. }
                | DaemonRequest::AssessQueuedTurn { .. }
                | DaemonRequest::InstallChatGptCatalog { .. }
                | DaemonRequest::RecordOperatorStep { .. }),
            ) => runtime.handle(Envelope::new(request)),
        }
    }
}

fn read_json_frame<R, T>(reader: &mut R) -> Result<T, IpcError>
where
    R: Read,
    T: serde::de::DeserializeOwned,
{
    let mut header = [0; 4];
    reader.read_exact(&mut header)?;
    let length = usize::try_from(u32::from_be_bytes(header)).map_err(|_| IpcError::InvalidFrame)?;
    if length == 0 || length > MAX_FRAME_BYTES {
        return Err(IpcError::InvalidFrame);
    }
    let mut payload = vec![0; length];
    reader.read_exact(&mut payload)?;
    Ok(serde_json::from_slice(&payload)?)
}

// A same-UID peer is not necessarily our daemon. Check decoded responses before exposing them
// to callers, including when the peer used alternate JSON escapes. Non-matches remain untrusted.
fn read_checked_response<R: Read>(reader: &mut R) -> Result<Envelope<DaemonResponse>, IpcError> {
    let response: Envelope<DaemonResponse> = read_json_frame(reader)?;
    let canonical = serde_json::to_vec(&response)?;
    if carapana_storage::release_is_restricted(&canonical) {
        return Err(IpcError::InvalidFrame);
    }
    Ok(response)
}

fn write_json_frame<W, T>(writer: &mut W, value: &T) -> Result<(), IpcError>
where
    W: Write,
    T: serde::Serialize,
{
    let payload = serde_json::to_vec(value)?;
    if payload.is_empty() || payload.len() > MAX_FRAME_BYTES {
        return Err(IpcError::InvalidFrame);
    }
    let length = u32::try_from(payload.len()).map_err(|_| IpcError::InvalidFrame)?;
    writer.write_all(&length.to_be_bytes())?;
    writer.write_all(&payload)?;
    writer.flush()?;
    Ok(())
}

// Check the complete bounded response before writing to a client. This narrow deny rule is not
// proof that non-matching content is safe to disclose.
fn write_checked_response<W: Write>(
    writer: &mut W,
    response: &Envelope<DaemonResponse>,
) -> Result<(), IpcError> {
    if matches!(
        response.payload,
        DaemonResponse::QueueItemIdentity {
            result: carapana_protocol::QueueItemIdentityResult::Found { .. }
        }
    ) && serde_json::to_vec(response)?.len() > MAX_FRAME_BYTES
    {
        let fallback = Envelope::new(DaemonResponse::QueueItemIdentity {
            result: carapana_protocol::QueueItemIdentityResult::IdentityTooLarge,
        });
        return write_checked_response(writer, &fallback);
    }
    if matches!(
        response.payload,
        DaemonResponse::QueueItemPage {
            result: carapana_protocol::QueueItemPageResult::Page { .. }
        }
    ) && serde_json::to_vec(response)?.len() > MAX_FRAME_BYTES
    {
        let fallback = Envelope::new(DaemonResponse::QueueItemPage {
            result: carapana_protocol::QueueItemPageResult::ItemTooLarge,
        });
        return write_checked_response(writer, &fallback);
    }
    let mut frame = Vec::new();
    write_json_frame(&mut frame, response)?;
    if carapana_storage::release_is_restricted(&frame) {
        return Err(IpcError::InvalidFrame);
    }
    writer.write_all(&frame)?;
    writer.flush()?;
    Ok(())
}

// Inspect the decoded request in canonical JSON form so alternate JSON escaping cannot bypass
// the narrow marker rule. This runs before dispatch and does not classify other secrets.
fn check_request_content(request: &Envelope<DaemonRequest>) -> Result<(), IpcError> {
    let canonical = serde_json::to_vec(request)?;
    if carapana_storage::release_is_restricted(&canonical) {
        return Err(IpcError::InvalidFrame);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{IpcError, IpcServer, MAX_FRAME_BYTES, read_json_frame, write_json_frame};
    use crate::DaemonRuntime;
    use carapana_protocol::{
        Autonomy, DaemonRequest, DaemonResponse, Envelope, MAX_QUEUED_MESSAGE_BYTES,
        MAX_SELECTION_FIELD_BYTES, MessageOrigin, QueuedMessage, Selection, SessionStatus,
        WorkMode,
    };
    use carapana_storage::SessionRegistry;
    use std::{
        fs,
        io::{Cursor, Write},
        os::unix::fs::PermissionsExt,
        os::unix::net::UnixStream,
        path::{Path, PathBuf},
        sync::{
            Arc,
            atomic::{AtomicBool, AtomicU64, Ordering},
        },
        thread,
        time::{Duration, SystemTime},
    };

    #[test]
    fn approval_is_not_a_daemon_request_and_a_connection_desk_is_not_transferable() {
        use carapana_core::command_approval::ApprovalSubject;

        let parsed =
            serde_json::from_str::<DaemonRequest>(r#"{"type":"approve_proposal","id":"1"}"#);
        assert!(parsed.is_err());
        let (stream, _peer) = UnixStream::pair().unwrap();
        let connection = super::ClientConnection::new(stream);
        let proposal = carapana_core::command_approval::LocalControlProposal::new(
            "session-1",
            "queue-remove",
            "remove",
            "message-1",
        )
        .unwrap();
        let mut request = connection.operator.open(&proposal, 2, 1).unwrap();
        let id = request.id();
        let stranger = carapana_core::command_approval::LocalOperatorDesk::mint();
        assert!(matches!(
            stranger.approve(&mut request, &id, proposal.workspace(), proposal.task(), 1,),
            Err(carapana_core::command_approval::CommandApprovalError::UnauthenticatedOrigin)
        ));
        assert_eq!(
            request.state(),
            carapana_core::command_approval::CommandApprovalState::Pending
        );
        let mut ran = false;
        let removal = DaemonRequest::RemoveQueuedMessage {
            session_id: "session-1".into(),
            message_id: "message-1".into(),
            expected_sequence: 1,
        };
        let allowed = super::apply_with_local_control(
            &connection.operator,
            super::owned_local_control(&removal),
            || {
                ran = true;
                Envelope::new(DaemonResponse::Error {
                    code: carapana_protocol::DaemonErrorCode::InvalidQueuedMessage,
                })
            },
        );
        assert!(!ran);
        assert!(matches!(
            allowed.payload,
            DaemonResponse::Error {
                code: carapana_protocol::DaemonErrorCode::InvalidQueuedMessage,
            }
        ));
        let mut empty_ran = false;
        let empty_removal = DaemonRequest::RemoveQueuedMessage {
            session_id: " ".into(),
            message_id: " ".into(),
            expected_sequence: 1,
        };
        super::apply_with_local_control(
            &connection.operator,
            super::owned_local_control(&empty_removal),
            || {
                empty_ran = true;
                Envelope::new(DaemonResponse::Error {
                    code: carapana_protocol::DaemonErrorCode::SessionNotFound,
                })
            },
        );
        assert!(empty_ran);
    }

    /// A connection desk alone does not run a mutation. Recording a grant is a
    /// separate call, and this test does not make it. A grant is not a click:
    /// the same-user peer can still record one on its own connection.
    #[test]
    fn gate_2_mutation_without_operator_click_must_not_run() {
        let removal = DaemonRequest::RemoveQueuedMessage {
            session_id: "session-1".into(),
            message_id: "message-1".into(),
            expected_sequence: 1,
        };
        let desk = carapana_core::command_approval::LocalOperatorDesk::mint();
        let mut ran = false;
        let response =
            super::apply_with_local_control(&desk, super::owned_local_control(&removal), || {
                ran = true;
                Envelope::new(DaemonResponse::Error {
                    code: carapana_protocol::DaemonErrorCode::InvalidQueuedMessage,
                })
            });
        assert!(
            !ran,
            "a mutation ran from a connection desk with no operator approval"
        );
        assert!(matches!(
            response.payload,
            DaemonResponse::Error {
                code: carapana_protocol::DaemonErrorCode::InvalidQueuedMessage,
            }
        ));
    }

    #[test]
    fn connection_runs_a_mutation_only_after_a_recorded_step_on_that_connection() {
        let directory = PrivateDir::new();
        let mut runtime = DaemonRuntime::open(directory.0.join("sessions.sqlite3"), 10).unwrap();
        let (server, _peer) = UnixStream::pair().unwrap();
        let mut connection = super::ClientConnection::new(server);
        let removal = || {
            Envelope::new(DaemonRequest::RemoveQueuedMessage {
                session_id: "session-1".into(),
                message_id: "message-1".into(),
                expected_sequence: 1,
            })
        };
        let refused = connection.handle_request(&mut runtime, removal());
        assert!(matches!(
            refused.payload,
            DaemonResponse::Error {
                code: carapana_protocol::DaemonErrorCode::InvalidQueuedMessage,
            }
        ));
        let recorded = connection.handle_request(
            &mut runtime,
            Envelope::new(DaemonRequest::RecordOperatorStep {
                action: "remove".into(),
                subject: "message-1".into(),
            }),
        );
        assert!(matches!(
            recorded.payload,
            DaemonResponse::OperatorStepRecorded
        ));
        let ran = connection.handle_request(&mut runtime, removal());
        assert!(matches!(
            ran.payload,
            DaemonResponse::Error {
                code: carapana_protocol::DaemonErrorCode::SessionNotFound,
            }
        ));
        let spent = connection.handle_request(&mut runtime, removal());
        assert!(matches!(
            spent.payload,
            DaemonResponse::Error {
                code: carapana_protocol::DaemonErrorCode::InvalidQueuedMessage,
            }
        ));
        let (other_server, _other_peer) = UnixStream::pair().unwrap();
        let mut other = super::ClientConnection::new(other_server);
        let _ = other.handle_request(
            &mut runtime,
            Envelope::new(DaemonRequest::RecordOperatorStep {
                action: "remove".into(),
                subject: "message-1".into(),
            }),
        );
        let not_this_connection = connection.handle_request(&mut runtime, removal());
        assert!(matches!(
            not_this_connection.payload,
            DaemonResponse::Error {
                code: carapana_protocol::DaemonErrorCode::InvalidQueuedMessage,
            }
        ));
    }

    #[test]
    fn mutation_success_in_reply_to_the_operator_step_is_not_accepted() {
        let directory = PrivateDir::new();
        let socket = directory.0.join("daemon.sock");
        let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        let peer = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let step: Envelope<DaemonRequest> = super::read_json_frame(&mut stream).unwrap();
            assert!(matches!(
                step.payload,
                DaemonRequest::RecordOperatorStep { .. }
            ));
            let premature = Envelope::new(DaemonResponse::QueueRemoval {
                result: carapana_protocol::QueueRemovalResult::Removed { event_sequence: 2 },
            });
            super::write_json_frame(&mut stream, &premature).unwrap();
            assert!(super::read_json_frame::<_, Envelope<DaemonRequest>>(&mut stream).is_err());
        });
        let result = super::request(
            &socket,
            Envelope::new(DaemonRequest::RemoveQueuedMessage {
                session_id: "session-1".into(),
                message_id: "message-1".into(),
                expected_sequence: 1,
            }),
        );
        assert!(matches!(result, Err(super::IpcError::InvalidFrame)));
        peer.join().unwrap();
    }

    #[test]
    fn event_pages_reject_invalid_sequences_and_cursors() {
        assert!(super::validate_event_page(3, [4, 5], 5, true).is_ok());
        assert!(super::validate_event_page(3, [], 3, false).is_ok());
        assert!(super::validate_event_page(3, [5], 7, true).is_ok());
        assert!(super::validate_event_page(3, [], 7, true).is_ok());
        for (after, records, next, more) in [
            (3, vec![3], 3, false),
            (3, vec![5], 4, false),
            (3, vec![4, 4], 4, false),
            (3, vec![5, 4], 5, false),
            (3, vec![], 3, true),
            (-1, vec![], -1, false),
            (i64::MAX, vec![0], 0, false),
        ] {
            assert!(matches!(
                super::validate_event_page(after, records, next, more),
                Err(IpcError::UnexpectedResponse)
            ));
        }
    }

    #[test]
    fn every_event_feed_rejects_nonadvancing_page_from_peer() {
        for feed in 0..5 {
            let (client, mut server) = UnixStream::pair().unwrap();
            let worker = thread::spawn(move || {
                let _: Envelope<DaemonRequest> = read_json_frame(&mut server).unwrap();
                let response = match feed {
                    0 => DaemonResponse::Events {
                        batch: Box::new(carapana_protocol::SessionEventBatch {
                            events: vec![],
                            next_sequence: 3,
                            has_more: true,
                        }),
                    },
                    1 => DaemonResponse::QueueAwareEvents {
                        batch: Box::new(carapana_protocol::QueueAwareEventBatch {
                            events: vec![],
                            next_sequence: 3,
                            has_more: true,
                        }),
                    },
                    2 => DaemonResponse::QueueMoveEvents {
                        batch: Box::new(carapana_protocol::QueueMoveEventBatch {
                            events: vec![],
                            next_sequence: 3,
                            has_more: true,
                        }),
                    },
                    3 => DaemonResponse::QueueEditEvents {
                        batch: Box::new(carapana_protocol::QueueEditEventBatch {
                            events: vec![],
                            next_sequence: 3,
                            has_more: true,
                        }),
                    },
                    _ => DaemonResponse::PauseOutcomeEvents {
                        batch: Box::new(carapana_protocol::PauseOutcomeEventBatch {
                            events: vec![],
                            next_sequence: 3,
                            has_more: true,
                        }),
                    },
                };
                write_json_frame(&mut server, &Envelope::new(response)).unwrap();
            });
            let mut attachment = super::IpcAttachment {
                stream: client,
                snapshot: carapana_protocol::SessionSnapshot {
                    session_id: "session-1".into(),
                    status: SessionStatus::Paused,
                    queued_messages: vec![],
                    active_message: None,
                    recovery_needs_revalidation: false,
                    active_work_uncertain: false,
                    attached_clients: 0,
                    created_at_ms: 10,
                    updated_at_ms: 10,
                    event_sequence: 3,
                },
            };
            let rejected = match feed {
                0 => matches!(
                    attachment.events_after(3),
                    Err(IpcError::UnexpectedResponse)
                ),
                1 => matches!(
                    attachment.events_after_with_queue_changes(3),
                    Err(IpcError::UnexpectedResponse)
                ),
                2 => matches!(
                    attachment.events_after_with_queue_moves(3),
                    Err(IpcError::UnexpectedResponse)
                ),
                3 => matches!(
                    attachment.events_after_with_queue_edits(3),
                    Err(IpcError::UnexpectedResponse)
                ),
                _ => matches!(
                    attachment.events_after_with_pause_outcomes(3),
                    Err(IpcError::UnexpectedResponse)
                ),
            };
            worker.join().unwrap();
            assert!(rejected);
        }
    }

    #[test]
    fn ipc_errors_hide_paths_and_nested_untrusted_diagnostics() {
        use std::error::Error;
        let marker = "synthetic-private-path-\u{1b}-\u{202e}";
        let real_error = match IpcServer::bind(PathBuf::from(marker)) {
            Ok(_) => panic!("relative socket path unexpectedly accepted"),
            Err(error) => error,
        };
        assert!(
            matches!(&real_error, IpcError::UnsafeSocketPath(path) if path == std::path::Path::new(marker))
        );
        let errors = [
            real_error,
            IpcError::Io(std::io::Error::other(marker)),
            IpcError::UserDatabase(carapana_storage::UserDatabaseError::UnsafePath(
                PathBuf::from(marker),
            )),
        ];
        for error in errors {
            let mut current: Option<&dyn Error> = Some(&error);
            while let Some(cause) = current {
                for text in [format!("{cause:?}"), format!("{cause}")] {
                    assert!(!text.contains("synthetic-private-path"));
                    assert!(!text.contains('\u{1b}') && !text.contains('\u{202e}'));
                }
                current = cause.source();
            }
        }
    }

    #[test]
    fn should_not_reflect_invalid_ipc_variant_in_error_diagnostics() {
        let marker = "synthetic-private-marker";
        let payload = format!(r#"{{"protocol":3,"payload":{{"type":"{marker}"}}}}"#);
        let mut bytes = (payload.len() as u32).to_be_bytes().to_vec();
        bytes.extend_from_slice(payload.as_bytes());
        let error =
            read_json_frame::<_, Envelope<DaemonRequest>>(&mut Cursor::new(bytes)).unwrap_err();
        assert!(!format!("{error:?}").contains(marker));
        assert!(!error.to_string().contains(marker));
        assert!(std::error::Error::source(&error).is_none());
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn should_check_real_unix_peers_and_fail_closed_for_missing_or_different_uid() {
        let (first, second) = UnixStream::pair().unwrap();
        assert!(super::verify_peer(&first).is_ok());
        assert!(super::verify_peer(&second).is_ok());
        assert!(matches!(
            super::verify_peer_uid(None, 42),
            Err(IpcError::PeerIdentityRejected)
        ));
        assert!(matches!(
            super::verify_peer_uid(Some(41), 42),
            Err(IpcError::PeerIdentityRejected)
        ));
        assert!(super::verify_peer_uid(Some(42), 42).is_ok());
    }

    struct PrivateDir(PathBuf);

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
            let path = fs::canonicalize(temporary_root)
                .unwrap()
                .join(format!("carapana-ipc-{}-{nonce}-{id}", std::process::id()));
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

    // Construct a synthetic pre-gate database fixture without weakening the public creation API.
    fn create_legacy_session(database: &Path, legacy_id: &str) {
        let mut registry = SessionRegistry::open(database).unwrap();
        registry.create("legacy-fixture", 10).unwrap();
        drop(registry);
        let connection = rusqlite::Connection::open(database).unwrap();
        connection
            .pragma_update(None, "foreign_keys", false)
            .unwrap();
        connection.execute(
            "UPDATE session_events SET session_id = ?1, payload_json = json_set(payload_json, '$.session_id', ?1) WHERE session_id = 'legacy-fixture'",
            [legacy_id],
        ).unwrap();
        connection.execute(
            "UPDATE session_snapshots SET session_id = ?1, state_json = json_set(state_json, '$.session_id', ?1) WHERE session_id = 'legacy-fixture'",
            [legacy_id],
        ).unwrap();
        connection
            .execute(
                "UPDATE sessions SET session_id = ?1 WHERE session_id = 'legacy-fixture'",
                [legacy_id],
            )
            .unwrap();
    }

    #[test]
    fn incomplete_frames_expire_without_expiring_idle_attachments() {
        let directory = PrivateDir::new();
        let mut runtime = DaemonRuntime::open(directory.0.join("sessions.sqlite3"), 10).unwrap();
        let (server, mut client) = UnixStream::pair().unwrap();
        server.set_nonblocking(true).unwrap();
        let mut connection = super::ClientConnection::new(server);
        client.write_all(&[0, 0]).unwrap();
        assert!(connection.poll(&mut runtime));
        assert_eq!(connection.incoming.len(), 2);
        connection.frame_started = Some(std::time::Instant::now() - super::CONNECTION_TIMEOUT);
        client.write_all(&[0]).unwrap();
        assert!(!connection.poll(&mut runtime));

        let (server, _client) = UnixStream::pair().unwrap();
        server.set_nonblocking(true).unwrap();
        let mut attached = super::ClientConnection::new(server);
        attached.attached_session = Some("synthetic".into());
        attached.frame_started = None;
        assert!(attached.poll(&mut runtime));
    }

    #[test]
    fn pending_ipc_output_has_an_absolute_deadline_and_idle_attachments_remain() {
        use std::io::Read;

        let directory = PrivateDir::new();
        let mut runtime = DaemonRuntime::open(directory.0.join("sessions.sqlite3"), 10).unwrap();
        let (server, mut peer) = UnixStream::pair().unwrap();
        server.set_nonblocking(true).unwrap();
        peer.set_nonblocking(true).unwrap();
        let mut connection = super::ClientConnection::new(server);
        connection.attached_session = Some("synthetic".into());
        connection.frame_started = None;
        connection.outgoing.extend_from_slice(b"synthetic response");
        connection.write_started = Some(std::time::Instant::now() - super::CONNECTION_TIMEOUT);
        assert!(!connection.poll(&mut runtime));
        let mut buffer = [0; 64];
        assert_eq!(
            peer.read(&mut buffer).unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );

        let (server, mut peer) = UnixStream::pair().unwrap();
        server.set_nonblocking(true).unwrap();
        let mut active = super::ClientConnection::new(server);
        active.attached_session = Some("synthetic".into());
        active.frame_started = None;
        active.outgoing.extend_from_slice(b"synthetic response");
        active.write_started = Some(std::time::Instant::now());
        assert!(active.poll(&mut runtime));
        assert!(active.outgoing.is_empty());
        assert!(active.write_started.is_none());
        assert_eq!(peer.read(&mut buffer).unwrap(), b"synthetic response".len());
        assert!(active.poll(&mut runtime));
    }

    #[test]
    fn blocked_socket_response_expires_and_releases_real_attachment() {
        let directory = PrivateDir::new();
        let database = directory.0.join("sessions.sqlite3");
        let mut registry = SessionRegistry::open(&database).unwrap();
        registry.create("session-1", 10).unwrap();
        drop(registry);
        let mut runtime = DaemonRuntime::open(&database, 20).unwrap();
        let (mut server, mut peer) = UnixStream::pair().unwrap();
        server.set_nonblocking(true).unwrap();
        let filler = [b'x'; 8192];
        let mut blocked = false;
        for _ in 0..2048 {
            match server.write(&filler) {
                Ok(0) => panic!("socket closed while preparing test"),
                Ok(_) => {}
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    blocked = true;
                    break;
                }
                Err(error) => panic!("socket setup failed: {error}"),
            }
        }
        assert!(blocked, "bounded test did not fill the socket buffer");
        let mut connection = super::ClientConnection::new(server);
        write_json_frame(
            &mut peer,
            &Envelope::new(DaemonRequest::Attach {
                session_id: "session-1".into(),
            }),
        )
        .unwrap();
        assert!(connection.poll(&mut runtime));
        assert_eq!(connection.attached_session.as_deref(), Some("session-1"));
        assert!(!connection.outgoing.is_empty());
        assert!(connection.write_started.is_some());
        let started = connection.write_started;
        assert!(connection.poll(&mut runtime));
        assert_eq!(connection.write_started, started);
        let listed = runtime.handle(Envelope::new(DaemonRequest::ListSessions {}));
        let DaemonResponse::Sessions { sessions } = listed.payload else {
            panic!("missing sessions")
        };
        assert_eq!(sessions[0].attached_clients, 1);
        connection.write_started = Some(std::time::Instant::now() - super::CONNECTION_TIMEOUT);
        assert!(!connection.poll(&mut runtime));
        connection.detach(&mut runtime);
        let listed = runtime.handle(Envelope::new(DaemonRequest::ListSessions {}));
        let DaemonResponse::Sessions { sessions } = listed.payload else {
            panic!("missing sessions")
        };
        assert_eq!(sessions[0].attached_clients, 0);
        assert_eq!(sessions[0].status, SessionStatus::Paused);
    }

    #[test]
    fn legacy_sensitive_attach_response_is_not_sent_and_attachment_is_released() {
        use std::io::Read;
        let directory = PrivateDir::new();
        let database = directory.0.join("sessions.sqlite3");
        let session_id = "-----BEGIN PRIVATE KEY-----synthetic";
        create_legacy_session(&database, session_id);
        let mut runtime = DaemonRuntime::open(&database, 20).unwrap();
        let (server, mut peer) = UnixStream::pair().unwrap();
        server.set_nonblocking(true).unwrap();
        peer.set_nonblocking(true).unwrap();
        let mut connection = super::ClientConnection::new(server);
        write_json_frame(
            &mut peer,
            &Envelope::new(DaemonRequest::Attach {
                session_id: session_id.into(),
            }),
        )
        .unwrap();
        assert!(!connection.poll(&mut runtime));
        let mut buffer = [0; 1024];
        assert_eq!(
            peer.read(&mut buffer).unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
        connection.detach(&mut runtime);
        assert!(runtime.attached_clients.is_empty());
        assert_eq!(runtime.sessions().unwrap()[0].session_id, session_id);
    }

    #[test]
    fn client_rejects_sensitive_requests_before_connecting() {
        let directory = PrivateDir::new();
        let missing = directory.0.join("not-listening.sock");
        let marker = "-----BEGIN PRIVATE KEY-----synthetic";
        let result = super::request(
            &missing,
            Envelope::new(DaemonRequest::HibernateSession {
                session_id: marker.into(),
            }),
        );
        assert!(matches!(result, Err(IpcError::InvalidFrame)));
        assert!(matches!(
            super::IpcAttachment::attach(&missing, marker),
            Err(IpcError::InvalidFrame)
        ));
        assert!(matches!(
            super::request(&missing, Envelope::new(DaemonRequest::ListSessions {})),
            Err(IpcError::Io(_))
        ));
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn attachment_rejects_snapshot_for_another_session() {
        let directory = PrivateDir::new();
        let path = directory.0.join("untrusted.sock");
        let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
        let worker = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let _: Envelope<DaemonRequest> = read_json_frame(&mut stream).unwrap();
            let snapshot = carapana_protocol::SessionSnapshot {
                session_id: "synthetic-other".into(),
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
            write_json_frame(
                &mut stream,
                &Envelope::new(DaemonResponse::Attached {
                    snapshot: Box::new(snapshot),
                }),
            )
            .unwrap();
        });
        let result = super::IpcAttachment::attach(&path, "session-1");
        worker.join().unwrap();
        assert!(matches!(result, Err(IpcError::UnexpectedResponse)));
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn client_does_not_return_sensitive_response_from_same_uid_peer() {
        let directory = PrivateDir::new();
        let path = directory.0.join("untrusted.sock");
        let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
        let worker = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let _: Envelope<DaemonRequest> = read_json_frame(&mut stream).unwrap();
            let payload = br#"{"protocol":3,"payload":{"type":"session_created","session_id":"-----BEGIN \u0050RIVATE KEY-----synthetic"}}"#;
            stream
                .write_all(&(payload.len() as u32).to_be_bytes())
                .unwrap();
            stream.write_all(payload).unwrap();
        });
        let result = super::request(&path, Envelope::new(DaemonRequest::ListSessions {}));
        worker.join().unwrap();
        assert!(matches!(result, Err(IpcError::InvalidFrame)));
    }

    #[test]
    fn escaped_marker_in_request_is_rejected_before_hibernation_effect() {
        use std::io::Read;
        let directory = PrivateDir::new();
        let database = directory.0.join("sessions.sqlite3");
        let session_id = "-----BEGIN PRIVATE KEY-----synthetic";
        create_legacy_session(&database, session_id);
        let mut runtime = DaemonRuntime::open(&database, 20).unwrap();
        let (server, mut peer) = UnixStream::pair().unwrap();
        server.set_nonblocking(true).unwrap();
        peer.set_nonblocking(true).unwrap();
        let mut connection = super::ClientConnection::new(server);
        let payload = br#"{"protocol":3,"payload":{"type":"hibernate_session","session_id":"-----BEGIN \u0050RIVATE KEY-----synthetic"}}"#;
        peer.write_all(&(payload.len() as u32).to_be_bytes())
            .unwrap();
        peer.write_all(payload).unwrap();
        assert!(!connection.poll(&mut runtime));
        let mut buffer = [0; 128];
        assert_eq!(
            peer.read(&mut buffer).unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
        let sessions = runtime.sessions().unwrap();
        assert_eq!(
            sessions[0].status,
            carapana_storage::StoredSessionStatus::Paused
        );
        assert_eq!(sessions[0].event_sequence, 1);
    }

    #[test]
    fn sensitive_legacy_message_is_rejected_before_response_bytes_are_written() {
        let mut message = queued_message();
        message.text = "-----BEGIN OPENSSH PRIVATE KEY-----synthetic".into();
        let response = Envelope::new(DaemonResponse::Attached {
            snapshot: Box::new(carapana_protocol::SessionSnapshot {
                session_id: "session-1".into(),
                status: SessionStatus::Paused,
                queued_messages: vec![message],
                active_message: None,
                recovery_needs_revalidation: false,
                active_work_uncertain: false,
                attached_clients: 1,
                created_at_ms: 10,
                updated_at_ms: 11,
                event_sequence: 2,
            }),
        });
        let mut sink = Vec::new();
        assert!(matches!(
            super::write_checked_response(&mut sink, &response),
            Err(IpcError::InvalidFrame)
        ));
        assert!(sink.is_empty());
        super::write_checked_response(
            &mut sink,
            &Envelope::new(DaemonResponse::Detached {
                remaining_attached_clients: 0,
            }),
        )
        .unwrap();
        let decoded: Envelope<DaemonResponse> = read_json_frame(&mut Cursor::new(sink)).unwrap();
        assert_eq!(
            decoded.payload,
            DaemonResponse::Detached {
                remaining_attached_clients: 0
            }
        );
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn accept_batch_leaves_excess_connections_for_the_next_iteration() {
        let directory = PrivateDir::new();
        let socket = directory.0.join("daemon.sock");
        let server = IpcServer::bind(&socket).unwrap();
        server.listener.set_nonblocking(true).unwrap();
        let mut peers = Vec::new();
        for _ in 0..super::MAX_ACCEPTS_PER_TICK + 1 {
            peers.push(UnixStream::connect(&socket).unwrap());
        }
        let mut connections = Vec::new();
        assert!(server.accept_batch(&mut connections).unwrap());
        assert_eq!(connections.len(), super::MAX_ACCEPTS_PER_TICK);
        assert!(server.accept_batch(&mut connections).unwrap());
        assert_eq!(connections.len(), super::MAX_ACCEPTS_PER_TICK + 1);
        assert_eq!(peers.len(), connections.len());
    }

    #[test]
    fn one_client_cannot_consume_more_than_a_read_batch_per_poll() {
        let directory = PrivateDir::new();
        let mut runtime = DaemonRuntime::open(directory.0.join("sessions.sqlite3"), 10).unwrap();
        let (server, mut peer) = UnixStream::pair().unwrap();
        server.set_nonblocking(true).unwrap();
        peer.set_nonblocking(true).unwrap();
        let mut connection = super::ClientConnection::new(server);
        let mut frame = (super::MAX_FRAME_BYTES as u32).to_be_bytes().to_vec();
        frame.extend(vec![b'x'; super::MAX_FRAME_BYTES]);
        let mut sent = 0;
        let mut saw_bounded_read = false;
        let mut closed = false;
        for _ in 0..64 {
            if sent < frame.len() {
                match peer.write(&frame[sent..]) {
                    Ok(0) => {
                        break;
                    }
                    Ok(written) => {
                        sent += written;
                    }
                    Err(error)
                        if error.kind() == std::io::ErrorKind::WouldBlock
                            || error.kind() == std::io::ErrorKind::Interrupted => {}
                    Err(error) => {
                        panic!("peer write failed: {error}");
                    }
                }
            }
            if !connection.poll(&mut runtime) {
                closed = true;
                break;
            }
            if !connection.incoming.is_empty() {
                assert!(connection.incoming.len() <= 8192 * super::MAX_READS_PER_TICK);
                saw_bounded_read = true;
            }
        }
        assert_eq!(sent, frame.len());
        assert!(saw_bounded_read);
        assert!(closed);
    }

    #[test]
    fn should_round_trip_session_listing_over_private_unix_socket() {
        let directory = PrivateDir::new();
        let database_path = directory.0.join("sessions.sqlite3");
        let registry = SessionRegistry::open(&database_path).unwrap();
        drop(registry);
        let mut runtime = DaemonRuntime::open(&database_path, 10).unwrap();
        let socket_path = directory.0.join("daemon.sock");
        let server = IpcServer::bind(&socket_path).unwrap();
        assert_eq!(
            fs::metadata(&socket_path).unwrap().permissions().mode() & 0o777,
            0o600
        );

        let server_thread = thread::spawn(move || server.accept_once(&mut runtime).unwrap());
        let response =
            super::request(&socket_path, Envelope::new(DaemonRequest::ListSessions {})).unwrap();
        server_thread.join().unwrap();
        assert_eq!(
            response,
            Envelope::new(DaemonResponse::Sessions { sessions: vec![] })
        );
        assert!(!socket_path.exists());
    }

    #[test]
    fn should_refuse_public_directories_and_preserve_existing_paths() {
        let directory = PrivateDir::new();
        let broad = directory.0.join("broad");
        fs::create_dir(&broad).unwrap();
        fs::set_permissions(&broad, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(matches!(
            IpcServer::bind(broad.join("daemon.sock")),
            Err(IpcError::UnsafeSocketPath(_))
        ));

        let existing = directory.0.join("daemon.sock");
        fs::write(&existing, b"keep me").unwrap();
        assert!(matches!(
            IpcServer::bind(&existing),
            Err(IpcError::UnsafeSocketPath(_))
        ));
        assert_eq!(fs::read(existing).unwrap(), b"keep me");
    }

    #[test]
    fn should_refuse_socket_paths_with_symlinked_ancestors() {
        use std::os::unix::fs::symlink;

        let directory = PrivateDir::new();
        let external = directory.0.join("external");
        let private_child = external.join("private-child");
        fs::create_dir(&external).unwrap();
        fs::set_permissions(&external, fs::Permissions::from_mode(0o700)).unwrap();
        fs::create_dir(&private_child).unwrap();
        fs::set_permissions(&private_child, fs::Permissions::from_mode(0o700)).unwrap();

        let linked_parent = directory.0.join("linked-parent");
        symlink(&external, &linked_parent).unwrap();
        let socket_path = linked_parent.join("private-child/daemon.sock");

        assert!(matches!(
            IpcServer::bind(&socket_path),
            Err(IpcError::UnsafeSocketPath(_))
        ));
        assert!(
            fs::symlink_metadata(&linked_parent)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert!(!private_child.join("daemon.sock").exists());
    }

    #[test]
    fn should_refuse_relative_and_parent_traversal_socket_paths() {
        let directory = PrivateDir::new();
        let relative_path = Path::new("relative/daemon.sock");
        assert!(matches!(
            IpcServer::bind(relative_path),
            Err(IpcError::UnsafeSocketPath(_))
        ));

        let intermediate = directory.0.join("intermediate");
        fs::create_dir(&intermediate).unwrap();
        let traversal_path = intermediate.join("../daemon.sock");
        assert!(matches!(
            IpcServer::bind(&traversal_path),
            Err(IpcError::UnsafeSocketPath(_))
        ));
        assert!(!directory.0.join("daemon.sock").exists());
    }

    #[test]
    fn should_reject_frames_larger_than_the_limit_before_allocating_payload() {
        let length = u32::try_from(MAX_FRAME_BYTES + 1).unwrap().to_be_bytes();
        assert!(matches!(
            read_json_frame::<_, serde_json::Value>(&mut Cursor::new(length)),
            Err(IpcError::InvalidFrame)
        ));

        let mut cursor = Cursor::new(Vec::new());
        assert!(matches!(
            write_json_frame(&mut cursor, &"x".repeat(MAX_FRAME_BYTES)),
            Err(IpcError::InvalidFrame)
        ));
    }

    #[test]
    fn should_fit_maximum_message_and_selection_with_json_control_escaping() {
        let selection_field = "\0".repeat(MAX_SELECTION_FIELD_BYTES);
        let request = Envelope::new(DaemonRequest::EnqueueMessage {
            session_id: "session-identifier".into(),
            text: "\0".repeat(MAX_QUEUED_MESSAGE_BYTES),
            selection: Selection {
                profile: selection_field.clone(),
                work: WorkMode::Plan,
                autonomy: Autonomy::Ask,
                provider: selection_field.clone(),
                model: selection_field.clone(),
                variant: selection_field,
            },
            origin: MessageOrigin::Cli,
        });
        let mut frame = Cursor::new(Vec::new());

        write_json_frame(&mut frame, &request).unwrap();
        assert!(frame.get_ref().len() <= MAX_FRAME_BYTES + 4);
    }

    #[test]
    fn should_continue_after_malformed_client_and_stop_on_shutdown() {
        let directory = PrivateDir::new();
        let database_path = directory.0.join("sessions.sqlite3");
        let registry = SessionRegistry::open(&database_path).unwrap();
        drop(registry);
        let mut runtime = DaemonRuntime::open(&database_path, 10).unwrap();
        let socket_path = directory.0.join("daemon.sock");
        let server = IpcServer::bind(&socket_path).unwrap();
        let shutdown = Arc::new(AtomicBool::new(false));
        let server_shutdown = Arc::clone(&shutdown);
        let server_thread = thread::spawn(move || {
            server
                .serve_until(&mut runtime, server_shutdown.as_ref())
                .unwrap();
        });

        let mut malformed = UnixStream::connect(&socket_path).unwrap();
        let unsupported = br#"{"protocol":2,"payload":{"type":"list_sessions"}}"#;
        let length = u32::try_from(unsupported.len()).unwrap();
        malformed.write_all(&length.to_be_bytes()).unwrap();
        malformed.write_all(unsupported).unwrap();
        drop(malformed);

        let response =
            super::request(&socket_path, Envelope::new(DaemonRequest::ListSessions {})).unwrap();
        assert_eq!(
            response,
            Envelope::new(DaemonResponse::Sessions { sessions: vec![] })
        );

        shutdown.store(true, Ordering::Release);
        server_thread.join().unwrap();
        assert!(!socket_path.exists());
    }

    fn queued_message() -> QueuedMessage {
        QueuedMessage {
            id: "queued-1".into(),
            text: "preserve this work across attach".into(),
            origin: "tui".into(),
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
    fn versioned_queue_pages_work_without_attachment_and_fail_closed() {
        use carapana_protocol::QueueItemPageResult;
        let directory = PrivateDir::new();
        let database_path = directory.0.join("sessions.sqlite3");
        let mut registry = SessionRegistry::open(&database_path).unwrap();
        registry.create("session-1", 10).unwrap();
        let mut expected = Vec::new();
        for index in 0..9 {
            let mut message = queued_message();
            message.id = format!("item-{index}");
            message.text = "x".repeat(MAX_QUEUED_MESSAGE_BYTES);
            message.selection.model = format!("model-{index}");
            registry.enqueue("session-1", message.clone(), 11).unwrap();
            expected.push(message);
        }
        drop(registry);
        let mut runtime = DaemonRuntime::open(&database_path, 20).unwrap();
        let socket_path = directory.0.join("daemon.sock");
        let server = IpcServer::bind(&socket_path).unwrap();
        let shutdown = Arc::new(AtomicBool::new(false));
        let signal = Arc::clone(&shutdown);
        let worker = thread::spawn(move || server.serve_until(&mut runtime, &signal).unwrap());
        assert!(super::IpcAttachment::attach(&socket_path, "session-1").is_err());
        let mut sequence = None;
        for (index, expected_item) in expected.iter().enumerate() {
            let response = super::request(
                &socket_path,
                Envelope::new(DaemonRequest::QueueItemPage {
                    session_id: "session-1".into(),
                    index: index as u64,
                    expected_sequence: sequence,
                }),
            )
            .unwrap();
            let DaemonResponse::QueueItemPage {
                result:
                    QueueItemPageResult::Page {
                        event_sequence,
                        index: returned_index,
                        item,
                        has_more,
                    },
            } = response.payload
            else {
                panic!("unexpected page response");
            };
            assert_eq!(returned_index, index as u64);
            assert_eq!(item.as_ref(), Some(expected_item));
            assert_eq!(has_more, index + 1 < expected.len());
            assert_eq!(*sequence.get_or_insert(event_sequence), event_sequence);
        }
        let identity = super::request(
            &socket_path,
            Envelope::new(DaemonRequest::QueueItemIdentity {
                session_id: "session-1".into(),
                index: 1,
                expected_sequence: sequence.unwrap(),
            }),
        )
        .unwrap();
        let json = serde_json::to_string(&identity).unwrap();
        assert!(!json.contains(&expected[1].text));
        assert!(!json.contains(&expected[1].selection.model));
        assert!(
            matches!(identity.payload, DaemonResponse::QueueItemIdentity { result: carapana_protocol::QueueItemIdentityResult::Found { index: 1, ref message_id, has_more: true, .. } } if message_id == "item-1")
        );
        let invalid = super::request(
            &socket_path,
            Envelope::new(DaemonRequest::QueueItemIdentity {
                session_id: "session-1".into(),
                index: u64::MAX,
                expected_sequence: sequence.unwrap(),
            }),
        )
        .unwrap();
        assert!(matches!(
            invalid.payload,
            DaemonResponse::QueueItemIdentity {
                result: carapana_protocol::QueueItemIdentityResult::InvalidCursor
            }
        ));
        let mut registry = SessionRegistry::open(&database_path).unwrap();
        registry.enqueue("session-1", queued_message(), 21).unwrap();
        let conflict = super::request(
            &socket_path,
            Envelope::new(DaemonRequest::QueueItemIdentity {
                session_id: "session-1".into(),
                index: 1,
                expected_sequence: sequence.unwrap(),
            }),
        )
        .unwrap();
        assert!(matches!(
            conflict.payload,
            DaemonResponse::QueueItemIdentity {
                result: carapana_protocol::QueueItemIdentityResult::Conflict
            }
        ));
        let response = super::request(
            &socket_path,
            Envelope::new(DaemonRequest::QueueItemPage {
                session_id: "session-1".into(),
                index: 1,
                expected_sequence: sequence,
            }),
        )
        .unwrap();
        assert!(matches!(
            response.payload,
            DaemonResponse::QueueItemPage {
                result: QueueItemPageResult::Conflict
            }
        ));
        let response = super::request(
            &socket_path,
            Envelope::new(DaemonRequest::QueueItemPage {
                session_id: "session-1".into(),
                index: 1,
                expected_sequence: None,
            }),
        )
        .unwrap();
        assert!(matches!(
            response.payload,
            DaemonResponse::QueueItemPage {
                result: QueueItemPageResult::InvalidCursor
            }
        ));
        shutdown.store(true, Ordering::Release);
        worker.join().unwrap();
        assert_eq!(registry.get("session-1").unwrap().queued_messages.len(), 10);
    }

    #[test]
    fn queue_page_reports_serialized_item_too_large_without_mutation() {
        use carapana_protocol::QueueItemPageResult;
        let directory = PrivateDir::new();
        let database_path = directory.0.join("sessions.sqlite3");
        let mut registry = SessionRegistry::open(&database_path).unwrap();
        registry.create("session-1", 10).unwrap();
        registry.enqueue("session-1", queued_message(), 11).unwrap();
        drop(registry);
        let connection = rusqlite::Connection::open(&database_path).unwrap();
        // Raw bytes fit the frame, but JSON escapes expand each control character to six bytes.
        let oversized = "\u{0001}".repeat(12_000);
        assert!(oversized.len() < MAX_FRAME_BYTES);
        connection.execute("UPDATE session_events SET payload_json = json_set(payload_json, '$.message.text', ?1) WHERE session_id = 'session-1' AND event_type = 'message_queued'", [&oversized]).unwrap();
        connection.execute("UPDATE session_snapshots SET state_json = json_set(state_json, '$.queued_messages[0].text', ?1) WHERE session_id = 'session-1'", [&oversized]).unwrap();
        drop(connection);
        let mut runtime = DaemonRuntime::open(&database_path, 20).unwrap();
        let socket_path = directory.0.join("daemon.sock");
        let server = IpcServer::bind(&socket_path).unwrap();
        let shutdown = Arc::new(AtomicBool::new(false));
        let signal = Arc::clone(&shutdown);
        let worker = thread::spawn(move || server.serve_until(&mut runtime, &signal).unwrap());
        let response = super::request(
            &socket_path,
            Envelope::new(DaemonRequest::QueueItemPage {
                session_id: "session-1".into(),
                index: 0,
                expected_sequence: None,
            }),
        )
        .unwrap();
        assert!(matches!(
            response.payload,
            DaemonResponse::QueueItemPage {
                result: QueueItemPageResult::ItemTooLarge
            }
        ));
        let mut bytes = Vec::new();
        let mut version = None;
        loop {
            let response = super::request(
                &socket_path,
                Envelope::new(DaemonRequest::QueueItemFragment {
                    session_id: "session-1".into(),
                    index: 0,
                    offset: bytes.len() as u64,
                    expected_sequence: version,
                }),
            )
            .unwrap();
            let DaemonResponse::QueueItemFragment {
                result:
                    carapana_protocol::QueueItemFragmentResult::Fragment {
                        event_sequence,
                        index,
                        offset,
                        total_bytes,
                        bytes: part,
                        has_more_items,
                    },
            } = response.payload
            else {
                panic!("expected fragment");
            };
            assert_eq!(index, 0);
            assert_eq!(offset, bytes.len() as u64);
            assert!(!has_more_items);
            assert!(!part.is_empty());
            assert!(part.len() <= carapana_protocol::MAX_QUEUE_ITEM_FRAGMENT_BYTES);
            assert_eq!(*version.get_or_insert(event_sequence), event_sequence);
            bytes.extend(part);
            if bytes.len() as u64 == total_bytes {
                break;
            }
            assert!((bytes.len() as u64) < total_bytes);
        }
        let reconstructed: carapana_protocol::QueuedMessage =
            serde_json::from_slice(&bytes).unwrap();
        let mut registry = SessionRegistry::open(&database_path).unwrap();
        let assembled =
            super::read_queue_item(&socket_path, "session-1", 0, None, bytes.len()).unwrap();
        assert_eq!(assembled.item, reconstructed);
        assert_eq!(Some(assembled.event_sequence), version);
        assert!(!assembled.has_more_items);
        assert!(matches!(
            super::read_queue_item(&socket_path, "session-1", 0, None, 1024),
            Err(super::QueueItemReadError::ItemExceedsBudget)
        ));
        assert_eq!(
            reconstructed,
            registry.get("session-1").unwrap().queued_messages[0]
        );
        let mut next = queued_message();
        next.id = "another".into();
        registry.enqueue("session-1", next, 21).unwrap();
        let response = super::request(
            &socket_path,
            Envelope::new(DaemonRequest::QueueItemFragment {
                session_id: "session-1".into(),
                index: 0,
                offset: 4096,
                expected_sequence: version,
            }),
        )
        .unwrap();
        assert!(matches!(
            response.payload,
            DaemonResponse::QueueItemFragment {
                result: carapana_protocol::QueueItemFragmentResult::Conflict
            }
        ));
        assert_eq!(
            registry.get("session-1").unwrap().queued_messages[0].text,
            oversized
        );
        let connection = rusqlite::Connection::open(&database_path).unwrap();
        let marker = "-----BEGIN PRIVATE KEY-----";
        connection.execute("UPDATE session_events SET payload_json = json_set(payload_json, '$.message.text', ?1) WHERE session_id = 'session-1' AND sequence = 2", [marker]).unwrap();
        connection.execute("UPDATE session_snapshots SET state_json = json_set(state_json, '$.queued_messages[0].text', ?1) WHERE session_id = 'session-1'", [marker]).unwrap();
        let response = super::request(
            &socket_path,
            Envelope::new(DaemonRequest::QueueItemFragment {
                session_id: "session-1".into(),
                index: 0,
                offset: 0,
                expected_sequence: None,
            }),
        )
        .unwrap();
        assert!(matches!(
            response.payload,
            DaemonResponse::QueueItemFragment {
                result: carapana_protocol::QueueItemFragmentResult::ContentRejected
            }
        ));
        shutdown.store(true, Ordering::Release);
        worker.join().unwrap();
    }

    #[test]
    fn identity_pages_respect_frame_budget_without_losing_legacy_items() {
        use carapana_protocol::QueueIdentitiesPageResult as Page;
        let directory = PrivateDir::new();
        let database = directory.0.join("sessions.sqlite3");
        let mut registry = SessionRegistry::open(&database).unwrap();
        registry.create("session-1", 10).unwrap();
        let mut original = Vec::new();
        for (index, size) in [32_000, 32_000, 70_000].into_iter().enumerate() {
            let mut item = queued_message();
            item.id = format!("{index}{}", "x".repeat(size));
            item.text = format!("private text {index}");
            item.selection.model = format!("private-model-{index}");
            registry.enqueue("session-1", item.clone(), 11).unwrap();
            original.push(item);
        }
        let mut escaped = queued_message();
        escaped.id = "\u{0001}".repeat(12_000);
        registry.enqueue("session-1", escaped.clone(), 11).unwrap();
        original.push(escaped);
        let socket = directory.0.join("daemon.sock");
        let mut runtime = DaemonRuntime::open(&database, 20).unwrap();
        let server = IpcServer::bind(&socket).unwrap();
        let shutdown = Arc::new(AtomicBool::new(false));
        let signal = Arc::clone(&shutdown);
        let worker = thread::spawn(move || server.serve_until(&mut runtime, &signal).unwrap());
        let fetch = |index, expected_sequence, limit| {
            super::request(
                &socket,
                Envelope::new(DaemonRequest::QueueIdentitiesPage {
                    session_id: "session-1".into(),
                    index,
                    expected_sequence,
                    limit,
                }),
            )
            .unwrap()
        };
        let first = fetch(0, None, 3);
        let serialized = serde_json::to_vec(&first).unwrap();
        assert!(serialized.len() <= MAX_FRAME_BYTES);
        assert!(
            !serialized
                .windows(b"private text".len())
                .any(|w| w == b"private text")
        );
        assert!(
            !serialized
                .windows(b"private-model".len())
                .any(|w| w == b"private-model")
        );
        let DaemonResponse::QueueIdentitiesPage {
            result:
                Page::Page {
                    event_sequence,
                    index: 0,
                    message_ids,
                    has_more: true,
                },
        } = first.payload
        else {
            panic!("expected first page")
        };
        assert_eq!(message_ids, vec![original[0].id.clone()]);
        let second = fetch(1, Some(event_sequence), 3);
        assert!(
            matches!(second.payload, DaemonResponse::QueueIdentitiesPage { result: Page::Page { index: 1, ref message_ids, has_more: true, .. } } if message_ids == &[original[1].id.clone()])
        );
        assert!(matches!(
            fetch(2, Some(event_sequence), 3).payload,
            DaemonResponse::QueueIdentitiesPage {
                result: Page::IdentityTooLarge
            }
        ));
        assert!(matches!(
            fetch(3, Some(event_sequence), 3).payload,
            DaemonResponse::QueueIdentitiesPage {
                result: Page::IdentityTooLarge
            }
        ));
        assert!(matches!(
            fetch(1, None, 3).payload,
            DaemonResponse::QueueIdentitiesPage {
                result: Page::InvalidCursor
            }
        ));
        assert!(matches!(
            fetch(0, None, 0).payload,
            DaemonResponse::QueueIdentitiesPage {
                result: Page::InvalidCursor
            }
        ));
        assert_eq!(registry.get("session-1").unwrap().queued_messages, original);
        let mut later = queued_message();
        later.id = "later".into();
        registry.enqueue("session-1", later, 21).unwrap();
        assert!(matches!(
            fetch(1, Some(event_sequence), 3).payload,
            DaemonResponse::QueueIdentitiesPage {
                result: Page::Conflict
            }
        ));
        shutdown.store(true, Ordering::Release);
        worker.join().unwrap();
    }

    #[test]
    fn identity_page_client_rejects_inconsistent_peers_and_oversized_frames() {
        use carapana_protocol::QueueIdentitiesPageResult as Page;
        use std::io::Read;
        use std::os::unix::net::UnixListener;
        for case in 0..7 {
            let directory = PrivateDir::new();
            let socket = directory.0.join("peer.sock");
            let listener = UnixListener::bind(&socket).unwrap();
            let worker = thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                let mut header = [0; 4];
                stream.read_exact(&mut header).unwrap();
                let mut request = vec![0; u32::from_be_bytes(header) as usize];
                stream.read_exact(&mut request).unwrap();
                if case == 6 {
                    stream
                        .write_all(&((MAX_FRAME_BYTES as u32) + 1).to_be_bytes())
                        .unwrap();
                    return;
                }
                let result = Page::Page {
                    event_sequence: if case == 0 { 11 } else { 10 },
                    index: if case == 1 { 2 } else { 1 },
                    message_ids: match case {
                        2 => vec!["same".into(), "same".into()],
                        3 => vec![],
                        4 => vec!["a".into(), "b".into(), "c".into()],
                        5 => vec![" ".into()],
                        _ => vec!["ok".into()],
                    },
                    has_more: case == 3,
                };
                let encoded =
                    serde_json::to_vec(&Envelope::new(DaemonResponse::QueueIdentitiesPage {
                        result,
                    }))
                    .unwrap();
                stream
                    .write_all(&(encoded.len() as u32).to_be_bytes())
                    .unwrap();
                stream.write_all(&encoded).unwrap();
            });
            let result = super::read_queue_identities_page(&socket, "session-1", 1, Some(10), 2);
            worker.join().unwrap();
            assert!(result.is_err(), "case {case}");
        }
    }

    #[test]
    fn oversized_identity_is_replaced_with_bounded_error() {
        let response = Envelope::new(DaemonResponse::QueueItemIdentity {
            result: carapana_protocol::QueueItemIdentityResult::Found {
                event_sequence: 2,
                index: 0,
                message_id: "x".repeat(MAX_FRAME_BYTES),
                has_more: false,
            },
        });
        let mut frame = Vec::new();
        super::write_checked_response(&mut frame, &response).unwrap();
        let decoded: Envelope<DaemonResponse> =
            super::read_json_frame(&mut frame.as_slice()).unwrap();
        assert!(matches!(
            decoded.payload,
            DaemonResponse::QueueItemIdentity {
                result: carapana_protocol::QueueItemIdentityResult::IdentityTooLarge
            }
        ));
    }

    #[test]
    fn fragment_assembler_rejects_inconsistent_peer_responses() {
        use carapana_protocol::QueueItemFragmentResult as Fragment;
        for case in 0..8 {
            let mut calls = 0;
            let result = super::assemble_queue_item(0, None, 20, |offset, _| {
                calls += 1;
                let (sequence, index, returned_offset, total, bytes, more) = if calls == 1 {
                    (
                        1,
                        0,
                        0,
                        if case == 6 { 21 } else { 2 },
                        if case == 7 { vec![] } else { vec![b'{'] },
                        false,
                    )
                } else {
                    (
                        if case == 0 { 2 } else { 1 },
                        if case == 1 { 1 } else { 0 },
                        if case == 2 { offset + 1 } else { offset },
                        if case == 3 { 3 } else { 2 },
                        if case == 4 { vec![] } else { vec![b'}'] },
                        case == 5,
                    )
                };
                Ok(Fragment::Fragment {
                    event_sequence: sequence,
                    index,
                    offset: returned_offset,
                    total_bytes: total,
                    bytes,
                    has_more_items: more,
                })
            });
            assert!(
                matches!(
                    result,
                    Err(super::QueueItemReadError::InvalidFragment
                        | super::QueueItemReadError::ItemExceedsBudget)
                ),
                "case {case}"
            );
        }
    }

    #[test]
    #[ignore = "diagnóstico de limitação conhecida: attachment integral excede o frame IPC"]
    fn diagnose_accepted_queue_larger_than_attachment_frame() {
        let directory = PrivateDir::new();
        let database_path = directory.0.join("sessions.sqlite3");
        let mut registry = SessionRegistry::open(&database_path).unwrap();
        registry.create("session-1", 10).unwrap();
        drop(registry);
        let mut runtime = DaemonRuntime::open(&database_path, 20).unwrap();
        let socket_path = directory.0.join("daemon.sock");
        let server = IpcServer::bind(&socket_path).unwrap();
        let shutdown = Arc::new(AtomicBool::new(false));
        let signal = Arc::clone(&shutdown);
        let worker = thread::spawn(move || server.serve_until(&mut runtime, &signal).unwrap());
        for _ in 0..9 {
            let message = queued_message();
            let response = super::request(
                &socket_path,
                Envelope::new(DaemonRequest::EnqueueMessage {
                    session_id: "session-1".into(),
                    text: "x".repeat(MAX_QUEUED_MESSAGE_BYTES),
                    selection: message.selection,
                    origin: MessageOrigin::Cli,
                }),
            )
            .unwrap();
            assert!(matches!(
                response.payload,
                DaemonResponse::MessageQueued { .. }
            ));
        }
        let registry = SessionRegistry::open(&database_path).unwrap();
        let session = registry.get("session-1").unwrap();
        assert_eq!(session.queued_messages.len(), 9);
        assert!(
            session
                .queued_messages
                .iter()
                .all(|message| message.text.len() == MAX_QUEUED_MESSAGE_BYTES)
        );
        assert!(super::IpcAttachment::attach(&socket_path, "session-1").is_err());
        shutdown.store(true, Ordering::Release);
        worker.join().unwrap();
    }

    #[test]
    fn session_and_attention_ipc_fail_closed_on_divergent_snapshot() {
        let directory = PrivateDir::new();
        let database_path = directory.0.join("sessions.sqlite3");
        let mut registry = SessionRegistry::open(&database_path).unwrap();
        registry.create("healthy", 10).unwrap();
        registry.create("affected", 10).unwrap();
        registry.enqueue("affected", queued_message(), 11).unwrap();
        drop(registry);
        let mut runtime = DaemonRuntime::open(&database_path, 20).unwrap();
        let socket_path = directory.0.join("daemon.sock");
        let server = IpcServer::bind(&socket_path).unwrap();
        let shutdown = Arc::new(AtomicBool::new(false));
        let signal = Arc::clone(&shutdown);
        let worker = thread::spawn(move || server.serve_until(&mut runtime, &signal).unwrap());
        let connection = rusqlite::Connection::open(&database_path).unwrap();
        connection.execute("UPDATE session_snapshots SET state_json = json_set(state_json, '$.queued_messages[0].text', 'synthetic altered') WHERE session_id = 'affected'", []).unwrap();
        for request in [
            DaemonRequest::ListSessions {},
            DaemonRequest::ListAttention {},
            DaemonRequest::ListAttentionExtended {},
        ] {
            let response = super::request(&socket_path, Envelope::new(request)).unwrap();
            assert!(matches!(
                response.payload,
                DaemonResponse::Error {
                    code: carapana_protocol::DaemonErrorCode::StorageUnavailable
                }
            ));
        }
        assert!(matches!(
            super::IpcAttachment::attach(&socket_path, "affected"),
            Err(IpcError::Daemon(
                carapana_protocol::DaemonErrorCode::StorageUnavailable
            ))
        ));
        assert!(super::IpcAttachment::attach(&socket_path, "healthy").is_ok());
        let count: i64 = connection
            .query_row("SELECT COUNT(*) FROM sessions", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 2);
        shutdown.store(true, Ordering::Release);
        worker.join().unwrap();
    }

    #[test]
    fn event_feeds_fail_closed_when_persisted_tail_is_missing() {
        let directory = PrivateDir::new();
        let database_path = directory.0.join("sessions.sqlite3");
        let mut registry = SessionRegistry::open(&database_path).unwrap();
        registry.create("session-1", 10).unwrap();
        registry.enqueue("session-1", queued_message(), 11).unwrap();
        let original = registry.get("session-1").unwrap();
        drop(registry);

        let mut runtime = DaemonRuntime::open(&database_path, 20).unwrap();
        let socket_path = directory.0.join("daemon.sock");
        let server = IpcServer::bind(&socket_path).unwrap();
        let shutdown = Arc::new(AtomicBool::new(false));
        let signal = Arc::clone(&shutdown);
        let worker = thread::spawn(move || server.serve_until(&mut runtime, &signal).unwrap());
        let mut attachment = super::IpcAttachment::attach(&socket_path, "session-1").unwrap();
        assert_eq!(
            attachment.snapshot().event_sequence,
            original.event_sequence
        );
        let connection = rusqlite::Connection::open(&database_path).unwrap();
        let before: (i64, String, i64) = connection.query_row(
            "SELECT event_sequence, state_json, updated_at_ms FROM session_snapshots WHERE session_id = ?1",
            ["session-1"], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        ).unwrap();
        assert_eq!(
            connection
                .execute(
                    "DELETE FROM session_events WHERE session_id = ?1 AND sequence = ?2",
                    rusqlite::params!["session-1", original.event_sequence],
                )
                .unwrap(),
            1
        );
        drop(connection);
        assert!(matches!(
            attachment.events_after(0),
            Err(IpcError::Daemon(
                carapana_protocol::DaemonErrorCode::StorageUnavailable
            ))
        ));
        assert!(matches!(
            attachment.events_after_with_queue_changes(0),
            Err(IpcError::Daemon(
                carapana_protocol::DaemonErrorCode::StorageUnavailable
            ))
        ));
        assert!(matches!(
            attachment.events_after_with_queue_moves(0),
            Err(IpcError::Daemon(
                carapana_protocol::DaemonErrorCode::StorageUnavailable
            ))
        ));
        assert!(matches!(
            attachment.events_after_with_queue_edits(0),
            Err(IpcError::Daemon(
                carapana_protocol::DaemonErrorCode::StorageUnavailable
            ))
        ));
        assert!(matches!(
            attachment.events_after_with_pause_outcomes(0),
            Err(IpcError::Daemon(
                carapana_protocol::DaemonErrorCode::StorageUnavailable
            ))
        ));
        attachment.detach().unwrap();
        let connection = rusqlite::Connection::open(&database_path).unwrap();
        let after: (i64, String, i64) = connection.query_row(
            "SELECT event_sequence, state_json, updated_at_ms FROM session_snapshots WHERE session_id = ?1",
            ["session-1"], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        ).unwrap();
        assert_eq!(after, before);
        shutdown.store(true, Ordering::Release);
        worker.join().unwrap();
    }

    #[test]
    fn should_attach_multiple_clients_with_full_snapshot_and_detach_without_mutating_session() {
        let directory = PrivateDir::new();
        let database_path = directory.0.join("sessions.sqlite3");
        let mut registry = SessionRegistry::open(&database_path).unwrap();
        registry.create("session-1", 10).unwrap();
        registry.enqueue("session-1", queued_message(), 11).unwrap();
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

        let mut first = super::IpcAttachment::attach(&socket_path, "session-1").unwrap();
        assert_eq!(first.snapshot().status, SessionStatus::Paused);
        assert_eq!(first.snapshot().queued_messages, vec![queued_message()]);
        assert_eq!(first.snapshot().attached_clients, 1);

        let mut later_message = queued_message();
        later_message.id = "queued-2".into();
        later_message.text = "queued after the first snapshot".into();
        SessionRegistry::open(&database_path)
            .unwrap()
            .enqueue("session-1", later_message.clone(), 12)
            .unwrap();
        let catch_up = first.events_after(first.snapshot().event_sequence).unwrap();
        assert_eq!(catch_up.events.len(), 1);
        assert_eq!(catch_up.events[0].sequence, 3);
        assert_eq!(catch_up.next_sequence, 3);
        assert!(!catch_up.has_more);
        assert!(matches!(
            &catch_up.events[0].event,
            carapana_protocol::DaemonSessionEvent::MessageQueued { message }
                if message == &later_message
        ));
        assert!(matches!(
            first.events_after(999),
            Err(IpcError::Daemon(
                carapana_protocol::DaemonErrorCode::InvalidEventCursor
            ))
        ));

        let second = super::IpcAttachment::attach(&socket_path, "session-1").unwrap();
        assert_eq!(second.snapshot().attached_clients, 2);
        assert_eq!(
            second.snapshot().queued_messages,
            vec![queued_message(), later_message]
        );
        let listed =
            super::request(&socket_path, Envelope::new(DaemonRequest::ListSessions {})).unwrap();
        let DaemonResponse::Sessions { sessions } = listed.payload else {
            panic!("session listing should work while clients are attached");
        };
        assert_eq!(sessions[0].attached_clients, 2);

        assert_eq!(first.detach().unwrap(), 1);
        assert_eq!(second.detach().unwrap(), 0);
        let listed =
            super::request(&socket_path, Envelope::new(DaemonRequest::ListSessions {})).unwrap();
        let DaemonResponse::Sessions { sessions } = listed.payload else {
            panic!("session listing should work after detach");
        };
        assert_eq!(sessions[0].attached_clients, 0);
        assert_eq!(sessions[0].status, SessionStatus::Paused);
        assert_eq!(sessions[0].queued_count, 2);

        shutdown.store(true, Ordering::Release);
        server_thread.join().unwrap();
        assert!(!socket_path.exists());
    }

    #[test]
    fn should_page_more_than_one_event_batch_without_gaps_or_duplicates() {
        let directory = PrivateDir::new();
        let database_path = directory.0.join("sessions.sqlite3");
        let mut registry = SessionRegistry::open(&database_path).unwrap();
        registry.create("session-1", 10).unwrap();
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

        let mut attachment = super::IpcAttachment::attach(&socket_path, "session-1").unwrap();
        let mut writer = SessionRegistry::open(&database_path).unwrap();
        for index in 0..18 {
            let mut queued = queued_message();
            queued.id = format!("queued-{index}");
            queued.text = format!("message {index}");
            writer
                .enqueue("session-1", queued, 21 + i64::from(index))
                .unwrap();
        }

        let mut cursor = attachment.snapshot().event_sequence;
        let first_page = attachment.events_after(cursor).unwrap();
        assert_eq!(first_page.events.len(), 16);
        assert!(first_page.has_more);
        assert_eq!(first_page.events[0].sequence, cursor + 1);
        assert_eq!(first_page.next_sequence, first_page.events[15].sequence);
        cursor = first_page.next_sequence;

        let second_page = attachment.events_after(cursor).unwrap();
        assert_eq!(second_page.events.len(), 2);
        assert!(!second_page.has_more);
        assert_eq!(second_page.events[0].sequence, cursor + 1);
        assert_eq!(second_page.events[1].sequence, cursor + 2);
        assert_eq!(second_page.next_sequence, second_page.events[1].sequence);

        let initial_cursor = attachment.snapshot().event_sequence;
        let first_extended = attachment
            .events_after_with_queue_moves(initial_cursor)
            .unwrap();
        assert_eq!(first_extended.events.len(), 16);
        assert!(first_extended.has_more);
        assert_eq!(first_extended.events[0].sequence, initial_cursor + 1);
        let second_extended = attachment
            .events_after_with_queue_moves(first_extended.next_sequence)
            .unwrap();
        assert_eq!(second_extended.events.len(), 2);
        assert!(!second_extended.has_more);
        assert_eq!(
            second_extended.events[0].sequence,
            first_extended.next_sequence + 1
        );
        assert_eq!(
            second_extended.next_sequence,
            second_extended.events[1].sequence
        );
        let edits_page = attachment
            .events_after_with_queue_edits(initial_cursor)
            .unwrap();
        assert_eq!(edits_page.events.len(), 16);
        assert!(edits_page.has_more);
        let edits_next = attachment
            .events_after_with_queue_edits(edits_page.next_sequence)
            .unwrap();
        assert_eq!(edits_next.events.len(), 2);
        assert_eq!(edits_next.events[0].sequence, edits_page.next_sequence + 1);
        assert!(!edits_next.has_more);
        let outcome_page = attachment
            .events_after_with_pause_outcomes(initial_cursor)
            .unwrap();
        assert_eq!(outcome_page.events.len(), 16);
        assert!(outcome_page.has_more);
        let outcome_next = attachment
            .events_after_with_pause_outcomes(outcome_page.next_sequence)
            .unwrap();
        assert_eq!(outcome_next.events.len(), 2);
        assert_eq!(
            outcome_next.events[0].sequence,
            outcome_page.next_sequence + 1
        );
        assert!(!outcome_next.has_more);

        assert_eq!(attachment.detach().unwrap(), 0);
        shutdown.store(true, Ordering::Release);
        server_thread.join().unwrap();
        assert!(!socket_path.exists());
    }

    #[test]
    fn queue_removal_ipc_is_versioned_and_legacy_events_fail_closed() {
        use carapana_protocol::{DaemonErrorCode, QueueAwareEvent, QueueRemovalResult};
        let directory = PrivateDir::new();
        let database_path = directory.0.join("sessions.sqlite3");
        let mut registry = SessionRegistry::open(&database_path).unwrap();
        registry.create("session-1", 10).unwrap();
        let queued = registry.enqueue("session-1", queued_message(), 11).unwrap();
        let message_id = queued.queued_messages[0].id.clone();
        drop(registry);
        let mut runtime = DaemonRuntime::open(&database_path, 20).unwrap();
        let socket = directory.0.join("daemon.sock");
        let server = IpcServer::bind(&socket).unwrap();
        let shutdown = Arc::new(AtomicBool::new(false));
        let server_shutdown = Arc::clone(&shutdown);
        let worker =
            thread::spawn(move || server.serve_until(&mut runtime, &server_shutdown).unwrap());
        let mut attachment = super::IpcAttachment::attach(&socket, "session-1").unwrap();
        let request = || {
            Envelope::new(DaemonRequest::RemoveQueuedMessage {
                session_id: "session-1".into(),
                message_id: message_id.clone(),
                expected_sequence: queued.event_sequence,
            })
        };
        let response = super::request(&socket, request()).unwrap();
        assert!(
            matches!(response.payload, DaemonResponse::QueueRemoval { result: QueueRemovalResult::Removed { event_sequence } } if event_sequence == queued.event_sequence + 1)
        );
        let retry = super::request(&socket, request()).unwrap();
        assert!(matches!(
            retry.payload,
            DaemonResponse::QueueRemoval {
                result: QueueRemovalResult::Conflict
            }
        ));
        assert!(matches!(
            attachment.events_after(queued.event_sequence),
            Err(super::IpcError::Daemon(DaemonErrorCode::StorageUnavailable))
        ));
        let page = attachment
            .events_after_with_queue_changes(queued.event_sequence)
            .unwrap();
        assert_eq!(page.next_sequence, queued.event_sequence + 1);
        assert!(
            matches!(&page.events[0].event, QueueAwareEvent::MessageRemoved { message_id: id } if id == &message_id)
        );
        let page = attachment
            .events_after_with_queue_moves(queued.event_sequence)
            .unwrap();
        assert_eq!(page.next_sequence, queued.event_sequence + 1);
        assert!(
            matches!(&page.events[0].event, carapana_protocol::QueueMoveEvent::Existing { event: QueueAwareEvent::MessageRemoved { message_id: id } } if id == &message_id)
        );
        let page = attachment
            .events_after_with_queue_edits(queued.event_sequence)
            .unwrap();
        assert!(
            matches!(&page.events[0].event, carapana_protocol::QueueEditEvent::Existing { event: carapana_protocol::QueueMoveEvent::Existing { event: QueueAwareEvent::MessageRemoved { message_id: id } } } if id == &message_id)
        );
        attachment.detach().unwrap();
        let refreshed = super::IpcAttachment::attach(&socket, "session-1").unwrap();
        assert!(refreshed.snapshot().queued_messages.is_empty());
        assert!(refreshed.snapshot().active_message.is_none());
        refreshed.detach().unwrap();
        shutdown.store(true, Ordering::Release);
        worker.join().unwrap();
    }

    #[test]
    fn pause_outcome_feed_replays_history_before_the_cursor() {
        use carapana_protocol::{
            DaemonErrorCode, DaemonSessionEvent, Outcome, PauseOutcomeEvent, QueueAwareEvent,
            QueueEditEvent, QueueMoveEvent,
        };
        let directory = PrivateDir::new();
        let database_path = directory.0.join("sessions.sqlite3");
        let mut registry = SessionRegistry::open(&database_path).unwrap();
        registry.create("session-1", 10).unwrap();
        let mut active = queued_message();
        active.id = "active".into();
        registry.enqueue("session-1", active, 11).unwrap();
        let started = registry.start_next("session-1", 12).unwrap().unwrap();
        let paused = registry
            .complete("session-1", Outcome::ValidationIncomplete, 13)
            .unwrap();
        let mut later = queued_message();
        later.id = "later".into();
        registry.enqueue("session-1", later, 14).unwrap();
        drop(registry);
        let mut runtime = DaemonRuntime::open(&database_path, 20).unwrap();
        let socket = directory.0.join("daemon.sock");
        let server = IpcServer::bind(&socket).unwrap();
        let shutdown = Arc::new(AtomicBool::new(false));
        let signal = Arc::clone(&shutdown);
        let worker = thread::spawn(move || server.serve_until(&mut runtime, &signal).unwrap());
        let mut attachment = super::IpcAttachment::attach(&socket, "session-1").unwrap();
        let old = attachment
            .events_after_with_queue_edits(started.event_sequence)
            .unwrap();
        assert!(matches!(
            old.events[0].event,
            QueueEditEvent::Existing {
                event: QueueMoveEvent::Existing {
                    event: QueueAwareEvent::Existing {
                        event: DaemonSessionEvent::Paused
                    }
                }
            }
        ));
        let page = attachment
            .events_after_with_pause_outcomes(started.event_sequence)
            .unwrap();
        assert!(
            matches!(&page.events[0].event, PauseOutcomeEvent::PausedForOutcome { message_id, outcome: Outcome::ValidationIncomplete } if message_id == "active")
        );
        assert_eq!(page.events[0].sequence, paused.event_sequence);
        assert_eq!(page.next_sequence, paused.event_sequence + 1);
        assert!(!page.has_more);
        assert!(matches!(
            attachment.events_after_with_pause_outcomes(9999),
            Err(super::IpcError::Daemon(DaemonErrorCode::InvalidEventCursor))
        ));
        attachment.detach().unwrap();
        shutdown.store(true, Ordering::Release);
        worker.join().unwrap();
    }

    #[test]
    fn existing_event_feeds_fail_closed_on_queue_move() {
        use carapana_protocol::{DaemonErrorCode, QueueMoveEvent, QueueMoveResult};
        let directory = PrivateDir::new();
        let database_path = directory.0.join("sessions.sqlite3");
        let mut registry = SessionRegistry::open(&database_path).unwrap();
        registry.create("session-1", 10).unwrap();
        let mut first = queued_message();
        first.id = "m1".into();
        registry.enqueue("session-1", first, 11).unwrap();
        let mut second = queued_message();
        second.id = "m2".into();
        let queued = registry.enqueue("session-1", second, 12).unwrap();
        drop(registry);
        let mut runtime = DaemonRuntime::open(&database_path, 20).unwrap();
        let socket = directory.0.join("daemon.sock");
        let server = IpcServer::bind(&socket).unwrap();
        let shutdown = Arc::new(AtomicBool::new(false));
        let server_shutdown = Arc::clone(&shutdown);
        let worker =
            thread::spawn(move || server.serve_until(&mut runtime, &server_shutdown).unwrap());
        let mut attachment = super::IpcAttachment::attach(&socket, "session-1").unwrap();
        let request = || {
            Envelope::new(DaemonRequest::MoveQueuedMessage {
                session_id: "session-1".into(),
                message_id: "m2".into(),
                before_message_id: Some("m1".into()),
                expected_sequence: queued.event_sequence,
            })
        };
        let moved = super::request(&socket, request()).unwrap();
        assert!(
            matches!(moved.payload, DaemonResponse::QueueMove { result: QueueMoveResult::Moved { event_sequence } } if event_sequence == queued.event_sequence + 1)
        );
        let stale = super::request(&socket, request()).unwrap();
        assert!(matches!(
            stale.payload,
            DaemonResponse::QueueMove {
                result: QueueMoveResult::Conflict
            }
        ));
        assert!(matches!(
            attachment.events_after(queued.event_sequence),
            Err(super::IpcError::Daemon(DaemonErrorCode::StorageUnavailable))
        ));
        assert!(matches!(
            attachment.events_after_with_queue_changes(queued.event_sequence),
            Err(super::IpcError::Daemon(DaemonErrorCode::StorageUnavailable))
        ));
        let page = attachment
            .events_after_with_queue_moves(queued.event_sequence)
            .unwrap();
        assert_eq!(page.next_sequence, queued.event_sequence + 1);
        assert!(
            matches!(&page.events[0].event, QueueMoveEvent::MessageMoved { message_id, before_message_id: Some(before) } if message_id == "m2" && before == "m1")
        );
        let edit_page = attachment
            .events_after_with_queue_edits(queued.event_sequence)
            .unwrap();
        assert!(
            matches!(&edit_page.events[0].event, carapana_protocol::QueueEditEvent::Existing { event: QueueMoveEvent::MessageMoved { message_id, .. } } if message_id == "m2")
        );
        let no_change = super::request(
            &socket,
            Envelope::new(DaemonRequest::MoveQueuedMessage {
                session_id: "session-1".into(),
                message_id: "m2".into(),
                before_message_id: Some("m1".into()),
                expected_sequence: page.next_sequence,
            }),
        )
        .unwrap();
        assert!(matches!(
            no_change.payload,
            DaemonResponse::QueueMove {
                result: QueueMoveResult::NoChange
            }
        ));
        let missing = super::request(
            &socket,
            Envelope::new(DaemonRequest::MoveQueuedMessage {
                session_id: "session-1".into(),
                message_id: "m2".into(),
                before_message_id: Some("missing".into()),
                expected_sequence: page.next_sequence,
            }),
        )
        .unwrap();
        assert!(matches!(
            missing.payload,
            DaemonResponse::QueueMove {
                result: QueueMoveResult::NotQueued
            }
        ));
        let to_end = super::request(
            &socket,
            Envelope::new(DaemonRequest::MoveQueuedMessage {
                session_id: "session-1".into(),
                message_id: "m2".into(),
                before_message_id: None,
                expected_sequence: page.next_sequence,
            }),
        )
        .unwrap();
        assert!(matches!(
            to_end.payload,
            DaemonResponse::QueueMove {
                result: QueueMoveResult::Moved { .. }
            }
        ));
        let page = attachment
            .events_after_with_queue_moves(page.next_sequence)
            .unwrap();
        assert!(
            matches!(&page.events[0].event, QueueMoveEvent::MessageMoved { message_id, before_message_id: None } if message_id == "m2")
        );
        let mut registry = SessionRegistry::open(&database_path).unwrap();
        let current = registry.get("session-1").unwrap();
        let selection = current.queued_messages[0].selection.clone();
        registry
            .edit_queued_message(
                "session-1",
                "m1",
                "edited text",
                &selection,
                current.event_sequence,
                current.updated_at_ms,
            )
            .unwrap();
        drop(registry);
        assert!(matches!(
            attachment.events_after(page.next_sequence),
            Err(super::IpcError::Daemon(DaemonErrorCode::StorageUnavailable))
        ));
        assert!(matches!(
            attachment.events_after_with_queue_changes(page.next_sequence),
            Err(super::IpcError::Daemon(DaemonErrorCode::StorageUnavailable))
        ));
        assert!(matches!(
            attachment.events_after_with_queue_moves(page.next_sequence),
            Err(super::IpcError::Daemon(DaemonErrorCode::StorageUnavailable))
        ));
        attachment.detach().unwrap();
        let refreshed = super::IpcAttachment::attach(&socket, "session-1").unwrap();
        assert_eq!(refreshed.snapshot().queued_messages[0].id, "m1");
        assert_eq!(refreshed.snapshot().queued_messages[0].text, "edited text");
        assert_eq!(refreshed.snapshot().queued_messages[1].id, "m2");
        refreshed.detach().unwrap();
        shutdown.store(true, Ordering::Release);
        worker.join().unwrap();
    }

    #[test]
    fn queue_edit_ipc_versions_event_and_does_not_echo_late_draft() {
        use carapana_protocol::{DaemonErrorCode, QueueEditEvent, QueueEditResult};
        let directory = PrivateDir::new();
        let database = directory.0.join("sessions.sqlite3");
        let mut registry = SessionRegistry::open(&database).unwrap();
        registry.create("session-1", 10).unwrap();
        let queued = registry.enqueue("session-1", queued_message(), 11).unwrap();
        drop(registry);
        let mut runtime = DaemonRuntime::open(&database, 20).unwrap();
        let socket = directory.0.join("daemon.sock");
        let server = IpcServer::bind(&socket).unwrap();
        let shutdown = Arc::new(AtomicBool::new(false));
        let signal = Arc::clone(&shutdown);
        let worker = thread::spawn(move || server.serve_until(&mut runtime, &signal).unwrap());
        let mut attachment = super::IpcAttachment::attach(&socket, "session-1").unwrap();
        let original = &queued.queued_messages[0];
        let request = || {
            Envelope::new(DaemonRequest::EditQueuedMessage {
                session_id: "session-1".into(),
                message_id: original.id.clone(),
                text: "synthetic edited draft".into(),
                selection: original.selection.clone(),
                expected_sequence: queued.event_sequence,
            })
        };
        let response = super::request(&socket, request()).unwrap();
        assert!(
            matches!(response.payload, DaemonResponse::QueueEdit { result: QueueEditResult::Edited { event_sequence } } if event_sequence == queued.event_sequence + 1)
        );
        assert!(matches!(
            super::request(&socket, request()).unwrap().payload,
            DaemonResponse::QueueEdit {
                result: QueueEditResult::Conflict
            }
        ));
        assert!(matches!(
            attachment.events_after_with_queue_moves(queued.event_sequence),
            Err(super::IpcError::Daemon(DaemonErrorCode::StorageUnavailable))
        ));
        let page = attachment
            .events_after_with_queue_edits(queued.event_sequence)
            .unwrap();
        assert!(
            matches!(&page.events[0].event, QueueEditEvent::MessageEdited { message } if message.text == "synthetic edited draft")
        );
        let mut registry = SessionRegistry::open(&database).unwrap();
        let current = registry.get("session-1").unwrap();
        let started = registry
            .start_next("session-1", current.updated_at_ms)
            .unwrap()
            .unwrap();
        let late = super::request(
            &socket,
            Envelope::new(DaemonRequest::EditQueuedMessage {
                session_id: "session-1".into(),
                message_id: original.id.clone(),
                text: "synthetic late draft".into(),
                selection: original.selection.clone(),
                expected_sequence: started.event_sequence,
            }),
        )
        .unwrap();
        assert!(matches!(
            late.payload,
            DaemonResponse::QueueEdit {
                result: QueueEditResult::NotQueued
            }
        ));
        assert!(
            !serde_json::to_string(&late)
                .unwrap()
                .contains("synthetic late draft")
        );
        assert_eq!(
            registry
                .get("session-1")
                .unwrap()
                .active_message
                .unwrap()
                .text,
            "synthetic edited draft"
        );
        attachment.detach().unwrap();
        shutdown.store(true, Ordering::Release);
        worker.join().unwrap();
    }

    #[test]
    fn should_treat_connection_eof_as_detach_and_reconnect_with_a_fresh_snapshot() {
        let directory = PrivateDir::new();
        let database_path = directory.0.join("sessions.sqlite3");
        let mut registry = SessionRegistry::open(&database_path).unwrap();
        registry.create("session-1", 10).unwrap();
        registry.enqueue("session-1", queued_message(), 11).unwrap();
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

        let first = super::IpcAttachment::attach(&socket_path, "session-1").unwrap();
        drop(first);
        let deadline = std::time::Instant::now() + Duration::from_secs(1);
        loop {
            let response =
                super::request(&socket_path, Envelope::new(DaemonRequest::ListSessions {}))
                    .unwrap();
            let DaemonResponse::Sessions { sessions } = response.payload else {
                panic!("session listing should succeed");
            };
            if sessions[0].attached_clients == 0 {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "EOF did not detach client"
            );
            thread::sleep(Duration::from_millis(10));
        }

        let reconnected = super::IpcAttachment::attach(&socket_path, "session-1").unwrap();
        assert_eq!(reconnected.snapshot().attached_clients, 1);
        assert_eq!(
            reconnected.snapshot().queued_messages,
            vec![queued_message()]
        );
        assert_eq!(reconnected.detach().unwrap(), 0);

        shutdown.store(true, Ordering::Release);
        server_thread.join().unwrap();
        assert!(!socket_path.exists());
    }

    #[test]
    fn should_require_persistent_connection_for_attach_and_detach_requests() {
        let socket_path = PathBuf::from("unused.sock");
        assert!(matches!(
            super::request(
                &socket_path,
                Envelope::new(DaemonRequest::Attach {
                    session_id: "session-1".into()
                })
            ),
            Err(IpcError::PersistentConnectionRequired)
        ));
        assert!(matches!(
            super::request(
                &socket_path,
                Envelope::new(DaemonRequest::EventsAfter { after_sequence: 0 })
            ),
            Err(IpcError::PersistentConnectionRequired)
        ));
    }

    #[test]
    fn should_clear_all_attachment_presence_on_controlled_service_shutdown() {
        let directory = PrivateDir::new();
        let database_path = directory.0.join("sessions.sqlite3");
        let mut registry = SessionRegistry::open(&database_path).unwrap();
        registry.create("session-1", 10).unwrap();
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
            runtime
        });

        let attachment = super::IpcAttachment::attach(&socket_path, "session-1").unwrap();
        assert_eq!(attachment.snapshot().attached_clients, 1);
        shutdown.store(true, Ordering::Release);
        let mut runtime = server_thread.join().unwrap();
        let listed = runtime.handle(Envelope::new(DaemonRequest::ListSessions {}));
        let DaemonResponse::Sessions { sessions } = listed.payload else {
            panic!("runtime should remain inspectable after controlled shutdown");
        };
        assert_eq!(sessions[0].attached_clients, 0);
        drop(attachment);
        assert!(!socket_path.exists());
    }
}
