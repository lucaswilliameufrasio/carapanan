//! In-memory deterministic session lifecycle for contracts and mock frontends.
//!
//! This coordinator emits protocol events but does not call a provider, execute work,
//! persist state, or make authorization decisions.

use crate::{
    completion::{CompletionGate, CompletionStatus},
    queue::WorkQueue,
};
use carapana_protocol::{ContractError, ErrorCode, Outcome, QueuedMessage, SessionEvent};
use std::collections::HashSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionStatus {
    Running,
    Paused,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionError {
    EmptyMessageId,
    DuplicateMessageId,
    AlreadyProcessing,
    NoActiveMessage,
    AlreadyPaused,
    NotPaused,
}

impl SessionError {
    /// Converts a lifecycle failure to the public structured contract without exposing
    /// message text or other request content.
    pub fn contract_error(self, message_id: Option<String>) -> ContractError {
        let code = match self {
            Self::EmptyMessageId => ErrorCode::InvalidMessageId,
            Self::DuplicateMessageId => ErrorCode::DuplicateMessageId,
            Self::AlreadyProcessing => ErrorCode::AlreadyProcessing,
            Self::NoActiveMessage => ErrorCode::NoActiveMessage,
            Self::AlreadyPaused => ErrorCode::AlreadyPaused,
            Self::NotPaused => ErrorCode::NotPaused,
        };
        ContractError { code, message_id }
    }
}

struct ActiveMessage {
    message: QueuedMessage,
    status: SessionStatus,
    completion: CompletionGate,
}

pub struct SessionEngine {
    queue: WorkQueue<QueuedMessage>,
    active: Option<ActiveMessage>,
    seen_message_ids: HashSet<String>,
}

impl Default for SessionEngine {
    fn default() -> Self {
        Self {
            queue: WorkQueue::new(),
            active: None,
            seen_message_ids: HashSet::new(),
        }
    }
}

impl SessionEngine {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn enqueue(&mut self, message: QueuedMessage) -> Result<SessionEvent, SessionError> {
        if message.id.trim().is_empty() {
            return Err(SessionError::EmptyMessageId);
        }
        if !self.seen_message_ids.insert(message.id.clone()) {
            return Err(SessionError::DuplicateMessageId);
        }
        let event = SessionEvent::Queued {
            message_id: message.id.clone(),
        };
        self.queue.push(message);
        Ok(event)
    }

    /// Starts the oldest queued message. A caller must explicitly request each start.
    pub fn start_next(&mut self) -> Result<Option<SessionEvent>, SessionError> {
        if self.active.is_some() {
            return Err(SessionError::AlreadyProcessing);
        }
        let Some(message) = self.queue.take_next() else {
            return Ok(None);
        };
        let event = SessionEvent::Started {
            message_id: message.id.clone(),
        };
        self.active = Some(ActiveMessage {
            message,
            status: SessionStatus::Running,
            completion: CompletionGate::new(),
        });
        Ok(Some(event))
    }

    pub fn pause(&mut self, reason: Outcome) -> Result<SessionEvent, SessionError> {
        let active = self.active.as_mut().ok_or(SessionError::NoActiveMessage)?;
        if active.status == SessionStatus::Paused {
            return Err(SessionError::AlreadyPaused);
        }
        // A pause requires fresh caller-verified observations after explicit resumption. A new
        // gate also prevents in-flight attempts from the previous review from being reused.
        active.completion = CompletionGate::new();
        active.status = SessionStatus::Paused;
        Ok(SessionEvent::Paused { reason })
    }

    pub fn resume(&mut self) -> Result<SessionEvent, SessionError> {
        let active = self.active.as_mut().ok_or(SessionError::NoActiveMessage)?;
        if active.status != SessionStatus::Paused {
            return Err(SessionError::NotPaused);
        }
        active.status = SessionStatus::Running;
        Ok(SessionEvent::Resumed {
            message_id: active.message.id.clone(),
        })
    }

    pub fn complete(&mut self, outcome: Outcome) -> Result<SessionEvent, SessionError> {
        let active = self.active.as_ref().ok_or(SessionError::NoActiveMessage)?;
        if active.status == SessionStatus::Paused {
            return Err(SessionError::AlreadyPaused);
        }
        if outcome != Outcome::Success {
            return self.pause(outcome);
        }
        match active.completion.status() {
            CompletionStatus::Incomplete => return self.pause(Outcome::ValidationIncomplete),
            CompletionStatus::Failed => return self.pause(Outcome::Failure),
            CompletionStatus::Passed => {}
        }
        let message_id = active.message.id.clone();
        self.active = None;
        Ok(SessionEvent::Completed {
            message_id,
            outcome,
        })
    }

    /// Mock-only bookkeeping; the caller must verify observations and advance stale revisions.
    pub fn completion_gate_mut(&mut self) -> Result<&mut CompletionGate, SessionError> {
        let active = self.active.as_mut().ok_or(SessionError::NoActiveMessage)?;
        if active.status == SessionStatus::Paused {
            return Err(SessionError::AlreadyPaused);
        }
        Ok(&mut active.completion)
    }

    pub fn status(&self) -> Option<SessionStatus> {
        self.active.as_ref().map(|active| active.status)
    }

    pub fn active_message(&self) -> Option<&QueuedMessage> {
        self.active.as_ref().map(|active| &active.message)
    }

    pub fn queued_messages(&self) -> impl Iterator<Item = &QueuedMessage> {
        self.queue.iter()
    }
}

#[cfg(test)]
mod tests {
    use super::{SessionEngine, SessionError, SessionStatus};
    use carapana_protocol::{
        Autonomy, ErrorCode, Outcome, QueuedMessage, Selection, SessionEvent, WorkMode,
    };

    fn message(id: &str) -> QueuedMessage {
        QueuedMessage {
            id: id.into(),
            text: format!("message {id}"),
            origin: "test".into(),
            selection: Selection {
                profile: "ask".into(),
                work: WorkMode::Execute,
                autonomy: Autonomy::Ask,
                provider: "mock".into(),
                model: "mock-model".into(),
                variant: "default".into(),
            },
        }
    }

    fn mark_checks_passed(engine: &mut SessionEngine) {
        use crate::completion::{CheckResult, CompletionCheck};
        let gate = engine.completion_gate_mut().unwrap();
        for check in [
            CompletionCheck::Requirements,
            CompletionCheck::Diff,
            CompletionCheck::Tests,
            CompletionCheck::Build,
            CompletionCheck::RuntimeEvidence,
            CompletionCheck::TodoStubScan,
        ] {
            let attempt = gate.begin(gate.revision(), check).unwrap();
            gate.finish(attempt, CheckResult::Passed).unwrap();
        }
    }

    #[test]
    fn should_emit_queue_start_and_completion_events_in_fifo_order() {
        let mut engine = SessionEngine::new();
        assert_eq!(
            engine.enqueue(message("m1")),
            Ok(SessionEvent::Queued {
                message_id: "m1".into()
            })
        );
        engine.enqueue(message("m2")).unwrap();

        assert_eq!(
            engine.start_next(),
            Ok(Some(SessionEvent::Started {
                message_id: "m1".into()
            }))
        );
        assert_eq!(engine.status(), Some(SessionStatus::Running));
        assert_eq!(
            engine.active_message().map(|message| message.id.as_str()),
            Some("m1")
        );
        assert_eq!(engine.start_next(), Err(SessionError::AlreadyProcessing));
        mark_checks_passed(&mut engine);
        assert_eq!(
            engine.complete(Outcome::Success),
            Ok(SessionEvent::Completed {
                message_id: "m1".into(),
                outcome: Outcome::Success,
            })
        );

        assert_eq!(
            engine.start_next(),
            Ok(Some(SessionEvent::Started {
                message_id: "m2".into()
            }))
        );
        assert_eq!(engine.queued_messages().count(), 0);
    }

    #[test]
    fn should_pause_and_resume_only_the_active_message() {
        let mut engine = SessionEngine::new();
        assert_eq!(
            engine.pause(Outcome::Failure),
            Err(SessionError::NoActiveMessage)
        );
        engine.enqueue(message("m1")).unwrap();
        engine.start_next().unwrap();

        assert_eq!(
            engine.pause(Outcome::ApprovalPending),
            Ok(SessionEvent::Paused {
                reason: Outcome::ApprovalPending,
            })
        );
        assert_eq!(engine.status(), Some(SessionStatus::Paused));
        assert_eq!(
            engine.complete(Outcome::Success),
            Err(SessionError::AlreadyPaused)
        );
        assert_eq!(
            engine.resume(),
            Ok(SessionEvent::Resumed {
                message_id: "m1".into()
            })
        );
        assert_eq!(engine.status(), Some(SessionStatus::Running));
        assert_eq!(engine.resume(), Err(SessionError::NotPaused));
    }

    #[test]
    fn non_success_completion_pauses_and_preserves_active_and_queued_messages() {
        for outcome in [
            Outcome::Failure,
            Outcome::ValidationIncomplete,
            Outcome::ApprovalPending,
        ] {
            let mut engine = SessionEngine::new();
            engine.enqueue(message("m1")).unwrap();
            engine.enqueue(message("m2")).unwrap();
            engine.start_next().unwrap();
            assert_eq!(
                engine.complete(outcome),
                Ok(SessionEvent::Paused { reason: outcome })
            );
            assert_eq!(engine.status(), Some(SessionStatus::Paused));
            assert_eq!(engine.active_message().unwrap().id, "m1");
            assert_eq!(
                engine
                    .queued_messages()
                    .map(|item| item.id.as_str())
                    .collect::<Vec<_>>(),
                ["m2"]
            );
            assert_eq!(engine.start_next(), Err(SessionError::AlreadyProcessing));
            assert_eq!(
                engine.complete(Outcome::Success),
                Err(SessionError::AlreadyPaused)
            );
            engine.resume().unwrap();
            mark_checks_passed(&mut engine);
            engine.complete(Outcome::Success).unwrap();
            assert!(
                matches!(engine.start_next(), Ok(Some(SessionEvent::Started { message_id })) if message_id == "m2")
            );
        }
    }

    #[test]
    fn mock_success_without_validation_pauses_instead_of_advancing_queue() {
        let mut engine = SessionEngine::new();
        engine.enqueue(message("m1")).unwrap();
        engine.enqueue(message("m2")).unwrap();
        engine.start_next().unwrap();
        assert_eq!(
            engine.complete(Outcome::Success),
            Ok(SessionEvent::Paused {
                reason: Outcome::ValidationIncomplete
            })
        );
        assert_eq!(engine.active_message().unwrap().id, "m1");
        assert_eq!(engine.queued_messages().next().unwrap().id, "m2");
        assert_eq!(engine.start_next(), Err(SessionError::AlreadyProcessing));
    }

    #[test]
    fn mock_failed_check_pauses_and_old_attempt_cannot_cross_to_next_message() {
        use crate::completion::{AttemptError, CheckResult, CompletionCheck};
        let mut engine = SessionEngine::new();
        engine.enqueue(message("m1")).unwrap();
        engine.enqueue(message("m2")).unwrap();
        engine.start_next().unwrap();
        let gate = engine.completion_gate_mut().unwrap();
        let first_attempt = gate.begin(0, CompletionCheck::Tests).unwrap();
        let failed = gate.begin(0, CompletionCheck::Tests).unwrap();
        gate.finish(failed, CheckResult::Failed).unwrap();
        assert_eq!(
            engine.complete(Outcome::Success),
            Ok(SessionEvent::Paused {
                reason: Outcome::Failure
            })
        );
        assert!(matches!(
            engine.completion_gate_mut(),
            Err(SessionError::AlreadyPaused)
        ));
        engine.resume().unwrap();
        mark_checks_passed(&mut engine);
        engine.complete(Outcome::Success).unwrap();
        engine.start_next().unwrap();
        let next = engine.completion_gate_mut().unwrap();
        assert_eq!(
            next.finish(first_attempt, CheckResult::Passed),
            Err(AttemptError::ForeignGate)
        );
        assert_eq!(next.result(CompletionCheck::Tests), CheckResult::Incomplete);
    }

    #[test]
    fn mock_pause_invalidates_passed_checks_and_inflight_attempts() {
        use crate::completion::{AttemptError, CheckResult, CompletionCheck};
        for reason in [
            Outcome::Failure,
            Outcome::ValidationIncomplete,
            Outcome::ApprovalPending,
        ] {
            let mut engine = SessionEngine::new();
            engine.enqueue(message("m1")).unwrap();
            engine.enqueue(message("m2")).unwrap();
            engine.start_next().unwrap();
            let old = engine
                .completion_gate_mut()
                .unwrap()
                .begin(0, CompletionCheck::Build)
                .unwrap();
            mark_checks_passed(&mut engine);
            engine.pause(reason).unwrap();
            engine.resume().unwrap();
            let gate = engine.completion_gate_mut().unwrap();
            assert_eq!(
                gate.finish(old, CheckResult::Passed),
                Err(AttemptError::ForeignGate)
            );
            assert_eq!(gate.result(CompletionCheck::Tests), CheckResult::Incomplete);
            assert_eq!(
                engine.complete(Outcome::Success),
                Ok(SessionEvent::Paused {
                    reason: Outcome::ValidationIncomplete
                })
            );
            assert_eq!(engine.active_message().unwrap().id, "m1");
            assert_eq!(engine.queued_messages().next().unwrap().id, "m2");
        }
    }

    #[test]
    fn should_reject_empty_and_reused_message_ids() {
        let mut engine = SessionEngine::new();
        assert_eq!(
            engine.enqueue(message("  ")),
            Err(SessionError::EmptyMessageId)
        );
        engine.enqueue(message("m1")).unwrap();
        assert_eq!(
            engine.enqueue(message("m1")),
            Err(SessionError::DuplicateMessageId)
        );
        engine.start_next().unwrap();
        mark_checks_passed(&mut engine);
        engine.complete(Outcome::Success).unwrap();
        assert_eq!(
            engine.enqueue(message("m1")),
            Err(SessionError::DuplicateMessageId)
        );
    }

    #[test]
    fn should_not_start_when_the_queue_is_empty_or_complete_without_active_work() {
        let mut engine = SessionEngine::new();
        assert_eq!(engine.start_next(), Ok(None));
        assert_eq!(
            engine.complete(Outcome::Success),
            Err(SessionError::NoActiveMessage)
        );
    }

    #[test]
    fn should_map_session_failures_to_content_free_contract_errors() {
        for (error, code) in [
            (SessionError::EmptyMessageId, ErrorCode::InvalidMessageId),
            (
                SessionError::DuplicateMessageId,
                ErrorCode::DuplicateMessageId,
            ),
            (
                SessionError::AlreadyProcessing,
                ErrorCode::AlreadyProcessing,
            ),
            (SessionError::NoActiveMessage, ErrorCode::NoActiveMessage),
            (SessionError::AlreadyPaused, ErrorCode::AlreadyPaused),
            (SessionError::NotPaused, ErrorCode::NotPaused),
        ] {
            assert_eq!(
                error.contract_error(Some("message-7".into())),
                carapana_protocol::ContractError {
                    code,
                    message_id: Some("message-7".into()),
                }
            );
        }
        assert_eq!(
            SessionError::EmptyMessageId.contract_error(None).message_id,
            None
        );
    }
}
