//! Exact, ephemeral proposal approval contracts, with compatibility aliases for commands.
//! No paths are opened and no effects are executed here.
//!
//! An approval token is only one gate. A future effect boundary must take it by value, validate it
//! immediately before the effect, and independently enforce sandbox/content/resource/concurrency policy.

use crate::trust::{IdentifierError, TaskId, WorkspaceId};
use std::{
    ffi::{OsStr, OsString},
    path::{Component, Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};

const MAX_PATH_BYTES: usize = 4 * 1024;
const MAX_ARGUMENT_COUNT: usize = 128;
const MAX_ARGUMENT_BYTES: usize = 32 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandProposalError {
    InvalidExecutable,
    InvalidWorkingDirectory,
    TooManyArguments,
    ArgumentsTooLarge,
    ArgumentContainsNul,
}

/// An immutable, bounded command description; this is not a safe-to-execute command.
/// Payloads intentionally implement neither `Debug`, `Clone`, nor serialization.
pub struct CommandProposal {
    workspace: WorkspaceId,
    task: TaskId,
    executable: PathBuf,
    arguments: Vec<OsString>,
    relative_working_directory: PathBuf,
}

impl CommandProposal {
    pub fn new(
        workspace: WorkspaceId,
        task: TaskId,
        executable: PathBuf,
        arguments: Vec<OsString>,
        relative_working_directory: PathBuf,
    ) -> Result<Self, CommandProposalError> {
        if !executable.is_absolute()
            || executable.as_os_str().as_encoded_bytes().len() > MAX_PATH_BYTES
            || executable.as_os_str().as_encoded_bytes().contains(&0)
            || executable.file_name().is_none()
            || executable.components().any(|component| {
                matches!(
                    component,
                    Component::ParentDir | Component::CurDir | Component::Prefix(_)
                )
            })
        {
            return Err(CommandProposalError::InvalidExecutable);
        }
        if relative_working_directory
            .as_os_str()
            .as_encoded_bytes()
            .len()
            > MAX_PATH_BYTES
            || relative_working_directory
                .as_os_str()
                .as_encoded_bytes()
                .contains(&0)
            || relative_working_directory
                .components()
                .any(|component| !matches!(component, Component::Normal(_)))
        {
            return Err(CommandProposalError::InvalidWorkingDirectory);
        }
        if arguments.len() > MAX_ARGUMENT_COUNT {
            return Err(CommandProposalError::TooManyArguments);
        }
        let mut argument_bytes = 0_usize;
        for argument in &arguments {
            let bytes = argument.as_encoded_bytes();
            if bytes.contains(&0) {
                return Err(CommandProposalError::ArgumentContainsNul);
            }
            argument_bytes = argument_bytes
                .checked_add(bytes.len())
                .ok_or(CommandProposalError::ArgumentsTooLarge)?;
            if argument_bytes > MAX_ARGUMENT_BYTES {
                return Err(CommandProposalError::ArgumentsTooLarge);
            }
        }
        Ok(Self {
            workspace,
            task,
            executable,
            arguments,
            relative_working_directory,
        })
    }

    pub fn workspace(&self) -> &WorkspaceId {
        &self.workspace
    }
    pub fn task(&self) -> &TaskId {
        &self.task
    }
    /// Untrusted path for review; not canonicalized or authorized for access.
    pub fn executable(&self) -> &Path {
        &self.executable
    }
    /// Untrusted arguments: escape before display and apply separate secret gates.
    pub fn arguments(&self) -> impl ExactSizeIterator<Item = &OsStr> {
        self.arguments.iter().map(OsString::as_os_str)
    }
    /// An empty relative cwd represents the workspace root, not the caller's current directory.
    pub fn relative_working_directory(&self) -> &Path {
        &self.relative_working_directory
    }
}

/// Trusted application proposal types implement this with immutable workspace/task and payload fields.
/// The trait models scope only: it cannot prove immutability of arbitrary external implementations.
pub trait ApprovalSubject {
    fn workspace(&self) -> &WorkspaceId;
    fn task(&self) -> &TaskId;
}

impl ApprovalSubject for CommandProposal {
    fn workspace(&self) -> &WorkspaceId {
        &self.workspace
    }
    fn task(&self) -> &TaskId {
        &self.task
    }
}

pub type CommandApproval<'proposal> = ProposalApproval<'proposal, CommandProposal>;
pub type ApprovedCommand<'proposal> = ApprovedProposal<'proposal, CommandProposal>;

/// In-memory identity. It cannot be forged from a numeric/string ID or survive a restart.
#[derive(Clone)]
pub struct CommandApprovalId(Arc<()>);

/// Local operator capability. It is not a session id, a click payload, or a model event.
/// Only the authority that opened a request can approve or deny it. The value cannot be
/// serialized, parsed, or rebuilt from daemon JSON.
#[derive(Clone)]
pub struct OperatorAuthority(Arc<()>);

impl OperatorAuthority {
    /// Mint a capability for the local control path. Model loops and IPC decoders must not receive it.
    pub fn mint_local() -> Self {
        Self(Arc::new(()))
    }
}

/// In-process description of one local control effect.
/// It is not a command, not an IPC payload, and not safe to log.
pub struct LocalControlProposal {
    workspace: WorkspaceId,
    task: TaskId,
    action: &'static str,
    subject: String,
}

impl LocalControlProposal {
    /// `subject` identifies the exact target, such as a message id. Do not pass message text.
    pub fn new(
        workspace: impl Into<String>,
        task: impl Into<String>,
        action: &'static str,
        subject: impl Into<String>,
    ) -> Result<Self, IdentifierError> {
        let subject = subject.into();
        if action.is_empty() || subject.trim().is_empty() {
            return Err(IdentifierError::Empty);
        }
        Ok(Self {
            workspace: WorkspaceId::new(workspace)?,
            task: TaskId::new(task)?,
            action,
            subject,
        })
    }

    pub fn action(&self) -> &'static str {
        self.action
    }

    pub fn subject(&self) -> &str {
        &self.subject
    }
}

impl ApprovalSubject for LocalControlProposal {
    fn workspace(&self) -> &WorkspaceId {
        &self.workspace
    }

    fn task(&self) -> &TaskId {
        &self.task
    }
}

/// Holder of the local operator capability. Cloning shares the same capability.
/// A new [`LocalOperatorDesk::mint`] is a different operator. IPC frames cannot build this value.
#[derive(Clone)]
pub struct LocalOperatorDesk {
    authority: OperatorAuthority,
}

const LOCAL_CONTROL_NOW: u64 = 1;
const LOCAL_CONTROL_EXPIRES: u64 = 2;

impl LocalOperatorDesk {
    /// Mint the capability for one local control path. This does not prove a human click.
    pub fn mint() -> Self {
        Self {
            authority: OperatorAuthority::mint_local(),
        }
    }

    pub fn open<'proposal, P: ApprovalSubject>(
        &self,
        proposal: &'proposal P,
        expires_at: u64,
        now: u64,
    ) -> Result<ProposalApproval<'proposal, P>, CommandApprovalError> {
        ProposalApproval::new(&self.authority, proposal, expires_at, now)
    }

    pub fn approve<'proposal, P: ApprovalSubject>(
        &self,
        request: &mut ProposalApproval<'proposal, P>,
        id: &CommandApprovalId,
        workspace: &WorkspaceId,
        task: &TaskId,
        now: u64,
    ) -> Result<ApprovedProposal<'proposal, P>, CommandApprovalError> {
        request.approve_by_operator(&self.authority, id, workspace, task, now)
    }

    pub fn deny<'proposal, P: ApprovalSubject>(
        &self,
        request: &mut ProposalApproval<'proposal, P>,
        id: &CommandApprovalId,
        workspace: &WorkspaceId,
        task: &TaskId,
        now: u64,
    ) -> Result<(), CommandApprovalError> {
        request.deny_by_operator(&self.authority, id, workspace, task, now)
    }
}

/// This desk could not approve the proposal. The effect was not run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LocalControlError {
    Rejected,
    /// The desk opened a request and did not approve it. The effect was not run.
    AwaitingOperator,
}

/// One in-process record that `desk` confirmed `action` on `subject`.
/// It is not a click, not serializable, and not reusable. A same-user peer can
/// still mint its own desk and record its own step.
pub struct OperatorGrant {
    authority: OperatorAuthority,
    action: String,
    subject: String,
}

impl LocalOperatorDesk {
    /// Record one operator step. Minting a desk does not call this.
    /// An empty action or subject is not a step.
    pub fn confirm_operator(
        &self,
        action: &str,
        subject: &str,
    ) -> Result<OperatorGrant, IdentifierError> {
        if action.is_empty() || subject.trim().is_empty() {
            return Err(IdentifierError::Empty);
        }
        Ok(OperatorGrant {
            authority: self.authority.clone(),
            action: action.to_owned(),
            subject: subject.to_owned(),
        })
    }
}

/// Open `subject` with `desk` and do not run `effect`.
/// An empty scope still runs the effect: malformed payloads keep their existing errors.
/// The opened request is dropped here, so it cannot be approved later by another mint.
pub fn with_local_control<T>(
    desk: &LocalOperatorDesk,
    workspace: &str,
    task: &str,
    action: &'static str,
    subject: &str,
    effect: impl FnOnce() -> T,
) -> Result<T, LocalControlError> {
    let proposal = match LocalControlProposal::new(workspace, task, action, subject) {
        Ok(proposal) => proposal,
        Err(IdentifierError::Empty) => return Ok(effect()),
    };
    let _request = match desk.open(&proposal, LOCAL_CONTROL_EXPIRES, LOCAL_CONTROL_NOW) {
        Ok(request) => request,
        Err(_) => return Err(LocalControlError::Rejected),
    };
    Err(LocalControlError::AwaitingOperator)
}

/// Approve `subject` with a grant from the same desk and run `effect` while that request is alive.
/// Dropping the request revokes the token, so the effect must happen inside this call.
/// The grant is consumed by this call. It is not serializable and is not available to the effect.
/// A grant is not a click.
pub fn with_operator_grant<T>(
    desk: &LocalOperatorDesk,
    grant: OperatorGrant,
    workspace: &str,
    task: &str,
    action: &'static str,
    subject: &str,
    effect: impl FnOnce() -> T,
) -> Result<T, LocalControlError> {
    if !Arc::ptr_eq(&desk.authority.0, &grant.authority.0) {
        return Err(LocalControlError::Rejected);
    }
    if grant.action != action || grant.subject != subject {
        return Err(LocalControlError::Rejected);
    }
    let proposal = match LocalControlProposal::new(workspace, task, action, subject) {
        Ok(proposal) => proposal,
        Err(IdentifierError::Empty) => return Ok(effect()),
    };
    let mut request = match desk.open(&proposal, LOCAL_CONTROL_EXPIRES, LOCAL_CONTROL_NOW) {
        Ok(request) => request,
        Err(_) => return Err(LocalControlError::Rejected),
    };
    let id = request.id();
    let approved = match desk.approve(
        &mut request,
        &id,
        proposal.workspace(),
        proposal.task(),
        LOCAL_CONTROL_NOW,
    ) {
        Ok(approved) => approved,
        Err(_) => return Err(LocalControlError::Rejected),
    };
    if approved
        .validate_for_effect(proposal.workspace(), proposal.task(), LOCAL_CONTROL_NOW)
        .is_err()
    {
        return Err(LocalControlError::Rejected);
    }
    let value = effect();
    drop(approved);
    drop(request);
    Ok(value)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandApprovalState {
    Pending,
    Approved,
    Denied,
    Invalidated,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandApprovalError {
    ExpiryNotInFuture,
    Expired,
    WrongRequest,
    UnauthenticatedOrigin,
    WrongWorkspace,
    WrongTask,
    NotPending,
    Invalidated,
}

/// A single request for one immutable proposal, bound to the local operator authority that opened it.
pub struct ProposalApproval<'proposal, P: ApprovalSubject> {
    proposal: &'proposal P,
    authority: OperatorAuthority,
    id: CommandApprovalId,
    state: CommandApprovalState,
    expires_at: u64,
    revoked: Arc<AtomicBool>,
    clock: Arc<ApprovalClock>,
}

struct ApprovalClock {
    expired: AtomicBool,
    observed_time: AtomicU64,
}

impl<'proposal, P: ApprovalSubject> ProposalApproval<'proposal, P> {
    /// `now` and `expires_at` must use the same caller-defined monotonic clock.
    /// `authority` is the local operator capability that may later approve this exact request.
    pub fn new(
        authority: &OperatorAuthority,
        proposal: &'proposal P,
        expires_at: u64,
        now: u64,
    ) -> Result<Self, CommandApprovalError> {
        if expires_at <= now {
            return Err(CommandApprovalError::ExpiryNotInFuture);
        }
        Ok(Self {
            proposal,
            authority: authority.clone(),
            id: CommandApprovalId(Arc::new(())),
            state: CommandApprovalState::Pending,
            expires_at,
            revoked: Arc::new(AtomicBool::new(false)),
            clock: Arc::new(ApprovalClock {
                expired: AtomicBool::new(false),
                observed_time: AtomicU64::new(now),
            }),
        })
    }

    pub fn id(&self) -> CommandApprovalId {
        self.id.clone()
    }
    pub fn state(&self) -> CommandApprovalState {
        self.state
    }
    pub fn proposal(&self) -> &P {
        self.proposal
    }

    /// Records a decision from the same local authority that opened the request.
    /// A cloned approval id, a model event, or a different mint cannot approve it.
    pub fn approve_by_operator(
        &mut self,
        authority: &OperatorAuthority,
        id: &CommandApprovalId,
        workspace: &WorkspaceId,
        task: &TaskId,
        now: u64,
    ) -> Result<ApprovedProposal<'proposal, P>, CommandApprovalError> {
        self.validate_decision(authority, id, workspace, task, now)?;
        self.state = CommandApprovalState::Approved;
        Ok(ApprovedProposal {
            proposal: self.proposal,
            expires_at: self.expires_at,
            revoked: Arc::clone(&self.revoked),
            clock: Arc::clone(&self.clock),
        })
    }

    pub fn deny_by_operator(
        &mut self,
        authority: &OperatorAuthority,
        id: &CommandApprovalId,
        workspace: &WorkspaceId,
        task: &TaskId,
        now: u64,
    ) -> Result<(), CommandApprovalError> {
        self.validate_decision(authority, id, workspace, task, now)?;
        self.state = CommandApprovalState::Denied;
        self.revoked.store(true, Ordering::Release);
        Ok(())
    }

    /// Revoke pending and already-issued approvals after intervention or scope changes.
    pub fn invalidate(&mut self) {
        self.revoked.store(true, Ordering::Release);
        if matches!(
            self.state,
            CommandApprovalState::Pending | CommandApprovalState::Approved
        ) {
            self.state = CommandApprovalState::Invalidated;
        }
    }

    fn validate_decision(
        &self,
        authority: &OperatorAuthority,
        id: &CommandApprovalId,
        workspace: &WorkspaceId,
        task: &TaskId,
        now: u64,
    ) -> Result<(), CommandApprovalError> {
        if !Arc::ptr_eq(&self.authority.0, &authority.0) {
            return Err(CommandApprovalError::UnauthenticatedOrigin);
        }
        if !Arc::ptr_eq(&self.id.0, &id.0) {
            return Err(CommandApprovalError::WrongRequest);
        }
        if self.revoked.load(Ordering::Acquire)
            && matches!(
                self.state,
                CommandApprovalState::Pending | CommandApprovalState::Invalidated
            )
        {
            return Err(CommandApprovalError::Invalidated);
        }
        if self.state != CommandApprovalState::Pending {
            return Err(CommandApprovalError::NotPending);
        }
        validate_scope(
            self.proposal,
            self.expires_at,
            &self.clock,
            &self.revoked,
            workspace,
            task,
            now,
        )
    }
}

impl<P: ApprovalSubject> Drop for ProposalApproval<'_, P> {
    fn drop(&mut self) {
        self.revoked.store(true, Ordering::Release);
    }
}

/// Non-cloneable, borrowed, one-shot approval token. This is not a process-execution capability.
/// A future executor must consume this token by value and independently enforce all remaining gates.
/// The request controller must remain alive: dropping it revokes all issued tokens.
///
/// ```compile_fail
/// fn duplicate(token: carapana_core::command_approval::ApprovedCommand<'_>) {
///     let _duplicate = token.clone();
/// }
/// ```
#[must_use]
pub struct ApprovedProposal<'proposal, P: ApprovalSubject> {
    proposal: &'proposal P,
    expires_at: u64,
    revoked: Arc<AtomicBool>,
    clock: Arc<ApprovalClock>,
}

impl<P: ApprovalSubject> ApprovedProposal<'_, P> {
    pub fn proposal(&self) -> &P {
        self.proposal
    }

    pub fn validate_for_effect(
        &self,
        workspace: &WorkspaceId,
        task: &TaskId,
        now: u64,
    ) -> Result<(), CommandApprovalError> {
        if self.revoked.load(Ordering::Acquire) {
            return Err(CommandApprovalError::Invalidated);
        }
        validate_scope(
            self.proposal,
            self.expires_at,
            &self.clock,
            &self.revoked,
            workspace,
            task,
            now,
        )
    }
}

fn validate_scope(
    proposal: &impl ApprovalSubject,
    expires_at: u64,
    clock: &ApprovalClock,
    revoked: &AtomicBool,
    workspace: &WorkspaceId,
    task: &TaskId,
    now: u64,
) -> Result<(), CommandApprovalError> {
    if workspace != proposal.workspace() {
        return Err(CommandApprovalError::WrongWorkspace);
    }
    if task != proposal.task() {
        return Err(CommandApprovalError::WrongTask);
    }
    if clock.expired.load(Ordering::Acquire) || now >= expires_at {
        clock.expired.store(true, Ordering::Release);
        return Err(CommandApprovalError::Expired);
    }
    let previous = clock.observed_time.fetch_max(now, Ordering::AcqRel);
    if previous > now {
        revoked.store(true, Ordering::Release);
        return Err(CommandApprovalError::Invalidated);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn proposal(argument: &str) -> CommandProposal {
        CommandProposal::new(
            WorkspaceId::new("workspace-a").unwrap(),
            TaskId::new("task-a").unwrap(),
            PathBuf::from("/usr/bin/example"),
            vec![OsString::from(argument)],
            PathBuf::from("src"),
        )
        .unwrap()
    }

    #[test]
    fn should_bind_a_single_approval_to_the_exact_immutable_proposal() {
        let operator = OperatorAuthority::mint_local();
        let proposal = proposal("synthetic argument");
        let mut request = CommandApproval::new(&operator, &proposal, 20, 10).unwrap();
        let id = request.id();
        let approved = request
            .approve_by_operator(&operator, &id, proposal.workspace(), proposal.task(), 11)
            .unwrap();
        assert_eq!(request.state(), CommandApprovalState::Approved);
        assert!(std::ptr::eq(approved.proposal(), &proposal));
        assert_eq!(
            approved.proposal().arguments().next(),
            Some(OsStr::new("synthetic argument"))
        );
        assert!(
            approved
                .validate_for_effect(proposal.workspace(), proposal.task(), 19)
                .is_ok()
        );
        assert!(matches!(
            request.approve_by_operator(&operator, &id, proposal.workspace(), proposal.task(), 12),
            Err(CommandApprovalError::NotPending)
        ));
        assert_eq!(
            approved.validate_for_effect(proposal.workspace(), proposal.task(), 20),
            Err(CommandApprovalError::Expired)
        );
    }

    #[test]
    fn should_never_reactivate_an_expired_approval_when_clock_regresses() {
        let operator = OperatorAuthority::mint_local();
        let proposal = proposal("synthetic");
        let mut request = CommandApproval::new(&operator, &proposal, 20, 10).unwrap();
        let token = request
            .approve_by_operator(
                &operator,
                &request.id(),
                proposal.workspace(),
                proposal.task(),
                11,
            )
            .unwrap();
        assert_eq!(
            token.validate_for_effect(proposal.workspace(), proposal.task(), 20),
            Err(CommandApprovalError::Expired)
        );
        assert!(
            token
                .validate_for_effect(proposal.workspace(), proposal.task(), 12)
                .is_err()
        );
    }

    #[test]
    fn should_revoke_approval_when_effect_clock_regresses_before_expiry() {
        let operator = OperatorAuthority::mint_local();
        let proposal = proposal("synthetic");
        let mut request = CommandApproval::new(&operator, &proposal, 30, 10).unwrap();
        let token = request
            .approve_by_operator(
                &operator,
                &request.id(),
                proposal.workspace(),
                proposal.task(),
                15,
            )
            .unwrap();
        assert!(
            token
                .validate_for_effect(proposal.workspace(), proposal.task(), 20)
                .is_ok()
        );
        assert!(
            token
                .validate_for_effect(proposal.workspace(), proposal.task(), 19)
                .is_err()
        );
        assert!(
            token
                .validate_for_effect(proposal.workspace(), proposal.task(), 21)
                .is_err()
        );
    }

    #[test]
    fn should_not_approve_when_decision_clock_precedes_request_creation() {
        let operator = OperatorAuthority::mint_local();
        let proposal = proposal("synthetic");
        let mut request = CommandApproval::new(&operator, &proposal, 30, 10).unwrap();
        let id = request.id();
        assert!(
            request
                .approve_by_operator(&operator, &id, proposal.workspace(), proposal.task(), 9)
                .is_err()
        );
        assert!(
            request
                .approve_by_operator(&operator, &id, proposal.workspace(), proposal.task(), 11)
                .is_err()
        );
    }

    #[test]
    fn should_never_approve_a_pending_request_after_observed_expiry() {
        let operator = OperatorAuthority::mint_local();
        let proposal = proposal("synthetic");
        let mut request = CommandApproval::new(&operator, &proposal, 20, 10).unwrap();
        let id = request.id();
        assert!(matches!(
            request.approve_by_operator(&operator, &id, proposal.workspace(), proposal.task(), 20),
            Err(CommandApprovalError::Expired)
        ));
        assert!(
            request
                .approve_by_operator(&operator, &id, proposal.workspace(), proposal.task(), 12)
                .is_err()
        );
    }

    #[test]
    fn should_refuse_another_request_even_for_the_same_workspace_and_task() {
        let operator = OperatorAuthority::mint_local();
        let first = proposal("first");
        let second = proposal("second");
        let mut request = CommandApproval::new(&operator, &first, 20, 10).unwrap();
        let other_request = CommandApproval::new(&operator, &second, 20, 10).unwrap();
        assert!(matches!(
            request.approve_by_operator(
                &operator,
                &other_request.id(),
                first.workspace(),
                first.task(),
                11
            ),
            Err(CommandApprovalError::WrongRequest)
        ));
        assert_eq!(request.state(), CommandApprovalState::Pending);
    }

    #[test]
    fn should_reject_a_different_local_authority_without_consuming_the_request() {
        let owner = OperatorAuthority::mint_local();
        let stranger = OperatorAuthority::mint_local();
        let proposal = proposal("synthetic");
        let mut request = CommandApproval::new(&owner, &proposal, 20, 10).unwrap();
        let id = request.id();
        assert!(matches!(
            request.approve_by_operator(&stranger, &id, proposal.workspace(), proposal.task(), 11),
            Err(CommandApprovalError::UnauthenticatedOrigin)
        ));
        assert_eq!(
            request.deny_by_operator(&stranger, &id, proposal.workspace(), proposal.task(), 11),
            Err(CommandApprovalError::UnauthenticatedOrigin)
        );
        assert_eq!(request.state(), CommandApprovalState::Pending);
        assert!(
            request
                .approve_by_operator(&owner, &id, proposal.workspace(), proposal.task(), 11)
                .is_ok()
        );
    }

    #[test]
    fn a_foreign_desk_cannot_decide_a_local_control_request() {
        let owner = LocalOperatorDesk::mint();
        let stranger = LocalOperatorDesk::mint();
        let proposal =
            LocalControlProposal::new("workspace-a", "queue-remove", "remove", "message-1")
                .unwrap();
        assert_eq!(proposal.action(), "remove");
        assert_eq!(proposal.subject(), "message-1");
        let mut request = owner
            .open(&proposal, LOCAL_CONTROL_EXPIRES, LOCAL_CONTROL_NOW)
            .unwrap();
        let id = request.id();
        assert!(matches!(
            stranger.approve(
                &mut request,
                &id,
                proposal.workspace(),
                proposal.task(),
                LOCAL_CONTROL_NOW,
            ),
            Err(CommandApprovalError::UnauthenticatedOrigin)
        ));
        assert_eq!(
            stranger.deny(
                &mut request,
                &id,
                proposal.workspace(),
                proposal.task(),
                LOCAL_CONTROL_NOW,
            ),
            Err(CommandApprovalError::UnauthenticatedOrigin)
        );
        assert_eq!(request.state(), CommandApprovalState::Pending);
        assert!(
            owner
                .approve(
                    &mut request,
                    &id,
                    proposal.workspace(),
                    proposal.task(),
                    LOCAL_CONTROL_NOW,
                )
                .is_ok()
        );
        let mut ran = false;
        assert!(matches!(
            with_local_control(
                &owner,
                "workspace-a",
                "queue-remove",
                "remove",
                "message-1",
                || {
                    ran = true;
                },
            ),
            Err(crate::command_approval::LocalControlError::AwaitingOperator)
        ));
        assert!(!ran);
        let grant = owner.confirm_operator("remove", "message-1").unwrap();
        assert!(
            with_operator_grant(
                &owner,
                grant,
                "workspace-a",
                "queue-remove",
                "remove",
                "message-1",
                || {
                    ran = true;
                },
            )
            .is_ok()
        );
        assert!(ran);
        let foreign = stranger.confirm_operator("remove", "message-1").unwrap();
        let mut foreign_ran = false;
        assert!(matches!(
            with_operator_grant(
                &owner,
                foreign,
                "workspace-a",
                "queue-remove",
                "remove",
                "message-1",
                || {
                    foreign_ran = true;
                },
            ),
            Err(crate::command_approval::LocalControlError::Rejected)
        ));
        assert!(!foreign_ran);
        let mut empty_ran = false;
        assert!(
            with_local_control(&owner, " ", "queue-remove", "remove", "message-1", || {
                empty_ran = true;
            })
            .is_ok()
        );
        assert!(empty_ran);
        let mut blank_subject_ran = false;
        assert!(
            with_local_control(&owner, "workspace-a", "queue-remove", "remove", " ", || {
                blank_subject_ran = true;
            })
            .is_ok()
        );
        assert!(blank_subject_ran);
    }

    #[test]
    fn should_reject_scope_mismatch_without_consuming_a_pending_request() {
        let operator = OperatorAuthority::mint_local();
        let proposal = proposal("first");
        let mut request = CommandApproval::new(&operator, &proposal, 20, 10).unwrap();
        let id = request.id();
        assert!(matches!(
            request.approve_by_operator(
                &operator,
                &id,
                &WorkspaceId::new("other").unwrap(),
                proposal.task(),
                11
            ),
            Err(CommandApprovalError::WrongWorkspace)
        ));
        assert!(matches!(
            request.approve_by_operator(
                &operator,
                &id,
                proposal.workspace(),
                &TaskId::new("other").unwrap(),
                11
            ),
            Err(CommandApprovalError::WrongTask)
        ));
        assert_eq!(request.state(), CommandApprovalState::Pending);
        assert!(
            request
                .approve_by_operator(&operator, &id, proposal.workspace(), proposal.task(), 11)
                .is_ok()
        );
    }

    #[test]
    fn should_revoke_tokens_already_issued_before_intervention() {
        let operator = OperatorAuthority::mint_local();
        let proposal = proposal("first");
        let mut request = CommandApproval::new(&operator, &proposal, 20, 10).unwrap();
        let approved = request
            .approve_by_operator(
                &operator,
                &request.id(),
                proposal.workspace(),
                proposal.task(),
                11,
            )
            .unwrap();
        request.invalidate();
        assert_eq!(request.state(), CommandApprovalState::Invalidated);
        assert_eq!(
            approved.validate_for_effect(proposal.workspace(), proposal.task(), 12),
            Err(CommandApprovalError::Invalidated)
        );
    }

    #[test]
    fn should_revoke_issued_tokens_when_the_request_controller_is_dropped() {
        let operator = OperatorAuthority::mint_local();
        let proposal = proposal("first");
        let mut request = CommandApproval::new(&operator, &proposal, 20, 10).unwrap();
        let approved = request
            .approve_by_operator(
                &operator,
                &request.id(),
                proposal.workspace(),
                proposal.task(),
                11,
            )
            .unwrap();
        drop(request);
        assert_eq!(
            approved.validate_for_effect(proposal.workspace(), proposal.task(), 12),
            Err(CommandApprovalError::Invalidated)
        );
    }

    #[test]
    fn should_recheck_workspace_and_task_at_the_future_effect_boundary() {
        let operator = OperatorAuthority::mint_local();
        let proposal = proposal("first");
        let mut request = CommandApproval::new(&operator, &proposal, 20, 10).unwrap();
        let approved = request
            .approve_by_operator(
                &operator,
                &request.id(),
                proposal.workspace(),
                proposal.task(),
                11,
            )
            .unwrap();
        assert_eq!(
            approved.validate_for_effect(&WorkspaceId::new("other").unwrap(), proposal.task(), 12),
            Err(CommandApprovalError::WrongWorkspace)
        );
        assert_eq!(
            approved.validate_for_effect(proposal.workspace(), &TaskId::new("other").unwrap(), 12),
            Err(CommandApprovalError::WrongTask)
        );
    }

    #[cfg(unix)]
    #[test]
    fn should_preserve_non_utf8_arguments_without_rendering_or_logging_them() {
        use std::os::unix::ffi::{OsStrExt, OsStringExt};
        let argument = OsString::from_vec(vec![b'a', 0xff, b'b']);
        let proposal = CommandProposal::new(
            WorkspaceId::new("w").unwrap(),
            TaskId::new("t").unwrap(),
            PathBuf::from("/usr/bin/tool"),
            vec![argument],
            PathBuf::new(),
        )
        .unwrap();
        assert_eq!(
            proposal.arguments().next().unwrap().as_bytes(),
            &[b'a', 0xff, b'b']
        );
        assert!(proposal.relative_working_directory().as_os_str().is_empty());
        assert_eq!(proposal.executable(), Path::new("/usr/bin/tool"));
    }

    #[test]
    fn should_keep_denied_invalidated_and_expired_requests_closed() {
        let operator = OperatorAuthority::mint_local();
        let proposal = proposal("first");
        assert!(matches!(
            CommandApproval::new(&operator, &proposal, 10, 10),
            Err(CommandApprovalError::ExpiryNotInFuture)
        ));
        let mut request = CommandApproval::new(&operator, &proposal, 20, 10).unwrap();
        let id = request.id();
        request
            .deny_by_operator(&operator, &id, proposal.workspace(), proposal.task(), 11)
            .unwrap();
        assert_eq!(request.state(), CommandApprovalState::Denied);
        assert!(matches!(
            request.approve_by_operator(&operator, &id, proposal.workspace(), proposal.task(), 11),
            Err(CommandApprovalError::NotPending)
        ));
        let mut request = CommandApproval::new(&operator, &proposal, 20, 10).unwrap();
        request.invalidate();
        assert!(matches!(
            request.approve_by_operator(
                &operator,
                &request.id(),
                proposal.workspace(),
                proposal.task(),
                11
            ),
            Err(CommandApprovalError::Invalidated)
        ));
        let mut request = CommandApproval::new(&operator, &proposal, 20, 10).unwrap();
        assert!(matches!(
            request.approve_by_operator(
                &operator,
                &request.id(),
                proposal.workspace(),
                proposal.task(),
                20
            ),
            Err(CommandApprovalError::Expired)
        ));
    }

    #[test]
    fn should_reject_unsafe_structure_before_creating_a_proposal() {
        for executable in ["relative", "/usr/../bin/tool", "/", "/usr/bin/to\0ol"] {
            assert!(matches!(
                CommandProposal::new(
                    WorkspaceId::new("w").unwrap(),
                    TaskId::new("t").unwrap(),
                    PathBuf::from(executable),
                    vec![],
                    PathBuf::new()
                ),
                Err(CommandProposalError::InvalidExecutable)
            ));
        }
        for cwd in ["/outside", "../outside", "src/../../outside", "src\0dir"] {
            assert!(matches!(
                CommandProposal::new(
                    WorkspaceId::new("w").unwrap(),
                    TaskId::new("t").unwrap(),
                    PathBuf::from("/usr/bin/tool"),
                    vec![],
                    PathBuf::from(cwd)
                ),
                Err(CommandProposalError::InvalidWorkingDirectory)
            ));
        }
        assert!(matches!(
            CommandProposal::new(
                WorkspaceId::new("w").unwrap(),
                TaskId::new("t").unwrap(),
                PathBuf::from("/usr/bin/tool"),
                vec![OsString::from("x"); MAX_ARGUMENT_COUNT + 1],
                PathBuf::new()
            ),
            Err(CommandProposalError::TooManyArguments)
        ));
        assert!(matches!(
            CommandProposal::new(
                WorkspaceId::new("w").unwrap(),
                TaskId::new("t").unwrap(),
                PathBuf::from("/usr/bin/tool"),
                vec![OsString::from("x".repeat(MAX_ARGUMENT_BYTES + 1))],
                PathBuf::new()
            ),
            Err(CommandProposalError::ArgumentsTooLarge)
        ));
        assert!(matches!(
            CommandProposal::new(
                WorkspaceId::new("w").unwrap(),
                TaskId::new("t").unwrap(),
                PathBuf::from("/usr/bin/tool"),
                vec![OsString::from("x\0y")],
                PathBuf::new()
            ),
            Err(CommandProposalError::ArgumentContainsNul)
        ));
    }
}
