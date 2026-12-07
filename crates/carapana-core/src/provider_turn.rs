//! Session decision for one remote provider turn.
//!
//! This module does not open a network connection, execute a tool, or classify secrets.
//! A `blocked_marker` value of false only means the caller did not report a marker.

use std::{collections::BTreeSet, fmt, time::Duration};

use carapana_protocol::Autonomy;

use crate::provider::{
    ProviderError, ProviderEvent, ProviderMessage, ProviderRequest, ResolvedModelSelection,
};

const TURN_TEXT_LIMIT: usize = 256 * 1024;

/// Providers the operator allowed to receive context during this session.
/// A global prompt switch skips the question. It does not allow a reported secret marker.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SessionShareConsent {
    allowed: BTreeSet<String>,
    prompts_disabled: bool,
}

impl SessionShareConsent {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn confirm(&mut self, provider: &str) -> bool {
        self.allow(provider)
    }

    pub fn dismiss_for_session(&mut self, provider: &str) -> bool {
        self.allow(provider)
    }

    pub fn revoke(&mut self, provider: &str) {
        self.allowed.remove(provider);
    }

    pub fn set_prompts_disabled(&mut self, disabled: bool) {
        self.prompts_disabled = disabled;
    }

    pub fn allows(&self, provider: &str) -> bool {
        if provider.trim().is_empty() {
            return false;
        }
        if self.prompts_disabled {
            return true;
        }
        self.allowed.contains(provider)
    }

    fn allow(&mut self, provider: &str) -> bool {
        if provider.trim().is_empty() {
            return false;
        }
        self.allowed.insert(provider.to_owned());
        true
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrepareError {
    NeedsConfirmation,
    SensitiveMarker,
    EmptyProvider,
    ProviderMismatch,
    EmptyMessages,
}

/// Build the request a later caller may send. This function does not send it.
pub fn prepare_remote_turn(
    consent: &SessionShareConsent,
    provider: &str,
    selection: ResolvedModelSelection,
    messages: Vec<ProviderMessage>,
    blocked_marker: bool,
) -> Result<ProviderRequest, PrepareError> {
    if provider.trim().is_empty() {
        return Err(PrepareError::EmptyProvider);
    }
    if blocked_marker {
        return Err(PrepareError::SensitiveMarker);
    }
    if !consent.allows(provider) {
        return Err(PrepareError::NeedsConfirmation);
    }
    if selection.provider != provider {
        return Err(PrepareError::ProviderMismatch);
    }
    if messages.is_empty() {
        return Err(PrepareError::EmptyMessages);
    }
    Ok(ProviderRequest {
        selection,
        messages,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuotaResume {
    /// Yolo may continue after the provider-supplied wait. A restart still stays paused.
    AutomaticWhenDue,
    OperatorChoice,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OperatorStop {
    AuthenticationRequired,
    ModelUnavailable,
    RemoteRejected,
    SensitiveInput,
    InvalidResponse,
    OutputLimit,
    Cancelled,
    TemporaryFailure,
}

#[derive(Clone, PartialEq, Eq)]
pub enum TurnStop {
    Completed {
        text: String,
        inert_tool_calls: u32,
    },
    QuotaPaused {
        retry_after: Option<Duration>,
        resume: QuotaResume,
    },
    NeedsOperator {
        kind: OperatorStop,
    },
}

impl fmt::Debug for TurnStop {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Completed {
                inert_tool_calls, ..
            } => formatter
                .debug_struct("Completed")
                .field("text", &"[redacted]")
                .field("inert_tool_calls", inert_tool_calls)
                .finish(),
            Self::QuotaPaused {
                retry_after,
                resume,
            } => formatter
                .debug_struct("QuotaPaused")
                .field("retry_after", retry_after)
                .field("resume", resume)
                .finish(),
            Self::NeedsOperator { kind } => formatter
                .debug_struct("NeedsOperator")
                .field("kind", kind)
                .finish(),
        }
    }
}

/// Consume one already-open stream. Tool calls stay counts. Partial text is not a result.
pub fn finish_streamed_turn(
    autonomy: Autonomy,
    events: impl IntoIterator<Item = Result<ProviderEvent, ProviderError>>,
) -> TurnStop {
    let mut text = String::new();
    let mut inert_tool_calls = 0_u32;
    for event in events {
        match event {
            Ok(ProviderEvent::TextDelta(delta)) => {
                if text.len().saturating_add(delta.len()) > TURN_TEXT_LIMIT {
                    return TurnStop::NeedsOperator {
                        kind: OperatorStop::OutputLimit,
                    };
                }
                text.push_str(&delta);
            }
            Ok(ProviderEvent::ToolCallRequested { .. }) => {
                inert_tool_calls = inert_tool_calls.saturating_add(1);
            }
            Err(ProviderError::RateLimited { retry_after, .. }) => {
                return TurnStop::QuotaPaused {
                    retry_after,
                    resume: quota_resume(autonomy, retry_after),
                };
            }
            Err(error) => {
                return TurnStop::NeedsOperator {
                    kind: operator_stop(error),
                };
            }
        }
    }
    TurnStop::Completed {
        text,
        inert_tool_calls,
    }
}

fn quota_resume(autonomy: Autonomy, retry_after: Option<Duration>) -> QuotaResume {
    if autonomy == Autonomy::Yolo && retry_after.is_some() {
        QuotaResume::AutomaticWhenDue
    } else {
        QuotaResume::OperatorChoice
    }
}

fn operator_stop(error: ProviderError) -> OperatorStop {
    match error {
        ProviderError::AuthenticationRequired(_) => OperatorStop::AuthenticationRequired,
        ProviderError::ModelUnavailable(_) => OperatorStop::ModelUnavailable,
        ProviderError::RemoteRejected(_) => OperatorStop::RemoteRejected,
        ProviderError::SensitiveInput => OperatorStop::SensitiveInput,
        ProviderError::InvalidResponse(_) => OperatorStop::InvalidResponse,
        ProviderError::Cancelled => OperatorStop::Cancelled,
        ProviderError::TemporarilyUnavailable(_) => OperatorStop::TemporaryFailure,
        ProviderError::RateLimited { .. } => OperatorStop::TemporaryFailure,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        OperatorStop, PrepareError, QuotaResume, SessionShareConsent, TurnStop,
        finish_streamed_turn, prepare_remote_turn,
    };
    use crate::provider::{
        ModelCapabilities, ProviderError, ProviderEvent, ProviderMessage, ProviderMessageRole,
        ProviderRemoteError, ResolvedModelSelection,
    };
    use carapana_protocol::Autonomy;
    use std::time::Duration;

    fn selection(provider: &str) -> ResolvedModelSelection {
        ResolvedModelSelection {
            provider: provider.to_owned(),
            model: "model".to_owned(),
            variant: "default".to_owned(),
            capabilities: ModelCapabilities {
                streaming: true,
                cancellation: true,
                tool_calling: true,
            },
        }
    }

    fn message(text: &str) -> ProviderMessage {
        ProviderMessage {
            role: ProviderMessageRole::User,
            content: text.to_owned(),
        }
    }

    #[test]
    fn unconfirmed_provider_does_not_produce_a_request() {
        let consent = SessionShareConsent::new();
        let error = prepare_remote_turn(
            &consent,
            "chatgpt",
            selection("chatgpt"),
            vec![message("fix the test")],
            false,
        );
        assert_eq!(error, Err(PrepareError::NeedsConfirmation));
    }

    #[test]
    fn confirmation_is_per_provider_and_a_marker_still_blocks() {
        let mut consent = SessionShareConsent::new();
        assert!(consent.confirm("chatgpt"));
        assert!(!consent.confirm(" "));
        let prepared = prepare_remote_turn(
            &consent,
            "chatgpt",
            selection("chatgpt"),
            vec![message("fix the test")],
            false,
        )
        .unwrap();
        assert_eq!(prepared.messages[0].content, "fix the test");
        assert_eq!(
            prepare_remote_turn(
                &consent,
                "other",
                selection("other"),
                vec![message("fix the test")],
                false,
            ),
            Err(PrepareError::NeedsConfirmation)
        );
        assert_eq!(
            prepare_remote_turn(
                &consent,
                "chatgpt",
                selection("chatgpt"),
                vec![message("-----BEGIN PGP PRIVATE KEY BLOCK-----")],
                true,
            ),
            Err(PrepareError::SensitiveMarker)
        );
    }

    #[test]
    fn disabled_prompts_still_refuse_a_reported_marker_and_a_different_selection() {
        let mut consent = SessionShareConsent::new();
        consent.set_prompts_disabled(true);
        assert_eq!(
            prepare_remote_turn(
                &consent,
                "chatgpt",
                selection("openai-api"),
                vec![message("fix the test")],
                false,
            ),
            Err(PrepareError::ProviderMismatch)
        );
        assert_eq!(
            prepare_remote_turn(
                &consent,
                "chatgpt",
                selection("chatgpt"),
                vec![message("fix the test")],
                true,
            ),
            Err(PrepareError::SensitiveMarker)
        );
        consent.set_prompts_disabled(false);
        consent.confirm("chatgpt");
        consent.revoke("chatgpt");
        assert_eq!(
            prepare_remote_turn(
                &consent,
                "chatgpt",
                selection("chatgpt"),
                vec![message("fix the test")],
                false,
            ),
            Err(PrepareError::NeedsConfirmation)
        );
    }

    #[test]
    fn unchecked_marker_flag_does_not_scan_message_text() {
        let mut consent = SessionShareConsent::new();
        consent.dismiss_for_session("chatgpt");
        let prepared = prepare_remote_turn(
            &consent,
            "chatgpt",
            selection("chatgpt"),
            vec![message("-----BEGIN PGP PRIVATE KEY BLOCK-----")],
            false,
        )
        .unwrap();
        assert_eq!(prepared.messages.len(), 1);
    }

    #[test]
    fn quota_pause_uses_only_a_supplied_wait_and_keeps_tools_inert() {
        let wait = Duration::from_secs(30);
        let yolo = finish_streamed_turn(
            Autonomy::Yolo,
            [
                Ok(ProviderEvent::TextDelta("partial".into())),
                Ok(ProviderEvent::ToolCallRequested {
                    id: "1".into(),
                    name: "shell".into(),
                    arguments_json: "{}".into(),
                }),
                Err(ProviderError::RateLimited {
                    retry_after: Some(wait),
                    remote: ProviderRemoteError::local(),
                }),
                Ok(ProviderEvent::TextDelta("later".into())),
            ],
        );
        assert_eq!(
            yolo,
            TurnStop::QuotaPaused {
                retry_after: Some(wait),
                resume: QuotaResume::AutomaticWhenDue,
            }
        );
        let ask = finish_streamed_turn(
            Autonomy::Ask,
            [Err(ProviderError::RateLimited {
                retry_after: None,
                remote: ProviderRemoteError::local(),
            })],
        );
        assert_eq!(
            ask,
            TurnStop::QuotaPaused {
                retry_after: None,
                resume: QuotaResume::OperatorChoice,
            }
        );
        let yolo_without_time = finish_streamed_turn(
            Autonomy::Yolo,
            [Err(ProviderError::RateLimited {
                retry_after: None,
                remote: ProviderRemoteError::local(),
            })],
        );
        assert_eq!(
            yolo_without_time,
            TurnStop::QuotaPaused {
                retry_after: None,
                resume: QuotaResume::OperatorChoice,
            }
        );
    }

    #[test]
    fn a_completed_stream_counts_tool_calls_and_authentication_is_not_quota() {
        let completed = finish_streamed_turn(
            Autonomy::Auto,
            [
                Ok(ProviderEvent::TextDelta("hello".into())),
                Ok(ProviderEvent::ToolCallRequested {
                    id: "1".into(),
                    name: "read".into(),
                    arguments_json: "{}".into(),
                }),
            ],
        );
        assert_eq!(
            completed,
            TurnStop::Completed {
                text: "hello".into(),
                inert_tool_calls: 1,
            }
        );
        assert!(format!("{completed:?}").contains("[redacted]"));
        let authentication = finish_streamed_turn(
            Autonomy::Yolo,
            [Err(ProviderError::AuthenticationRequired(
                ProviderRemoteError::local(),
            ))],
        );
        assert_eq!(
            authentication,
            TurnStop::NeedsOperator {
                kind: OperatorStop::AuthenticationRequired,
            }
        );
    }
}
