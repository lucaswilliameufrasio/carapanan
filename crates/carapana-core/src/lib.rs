//! Extracted Delivery 0 script. Pure deterministic decisions, no tools or IO.
use carapana_protocol::{Autonomy, WorkMode};

pub mod approval;
pub mod command_approval;
pub mod completion;
pub mod configuration;
pub mod context_budget;
pub mod context_compaction;
pub mod doom_loop;
pub mod intervention;
pub mod provider;
pub mod provider_turn;
pub mod queue;
pub mod session;
pub mod tracing;
pub mod trust;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DemoRequest {
    pub step: u8,
    pub work: WorkMode,
    pub autonomy: Autonomy,
    pub explicit_demo: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DemoResponse {
    Acknowledge,
    Read,
    Plan,
    PlanComplete,
    ApprovalRequired,
    MockPolicyAllows,
    ApprovedActivity,
    Validation,
    Complete,
}

/// A mock-only boundary. This is not the real inference-provider API.
pub trait DemoProvider {
    fn next(&self, request: DemoRequest) -> DemoResponse;
}

pub struct DeterministicDemoProvider;

impl DemoProvider for DeterministicDemoProvider {
    fn next(&self, request: DemoRequest) -> DemoResponse {
        if !request.explicit_demo {
            return DemoResponse::Acknowledge;
        }
        match request.step {
            0 => DemoResponse::Read,
            1 => DemoResponse::Plan,
            // Plan can never acquire edit/test activity, even for later steps.
            _ if request.work == WorkMode::Plan => DemoResponse::PlanComplete,
            2 if request.autonomy == Autonomy::Ask => DemoResponse::ApprovalRequired,
            2 => DemoResponse::MockPolicyAllows,
            3 => DemoResponse::ApprovedActivity,
            4 => DemoResponse::Validation,
            _ => DemoResponse::Complete,
        }
    }
}
