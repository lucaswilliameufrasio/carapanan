//! Isolated completion bookkeeping for the six categories in the development plan.
//!
//! Results are assertions from a trusted caller, not proof that a command ran or that a
//! requirement was met. This module does not discover, run, persist, or authenticate evidence,
//! advance a queue, or authorize effects. The caller must detect changes and advance revisions.

use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompletionCheck {
    Requirements,
    Diff,
    Tests,
    Build,
    RuntimeEvidence,
    TodoStubScan,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheckResult {
    Passed,
    Failed,
    Incomplete,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompletionStatus {
    Passed,
    Failed,
    Incomplete,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RevisionError {
    NotAdvanced,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AttemptError {
    RevisionMismatch,
    ForeignGate,
    Stale,
    Exhausted,
}

/// Opaque, single-use bookkeeping token. It does not authenticate the source of a result.
///
/// ```compile_fail
/// fn duplicate(attempt: carapana_core::completion::CheckAttempt) {
///     let _copy = attempt.clone();
/// }
/// ```
#[must_use]
pub struct CheckAttempt {
    gate: Arc<()>,
    revision: u64,
    check: CompletionCheck,
    generation: u64,
}

/// All categories start incomplete; there is no implicit pass or automatic exemption.
pub struct CompletionGate {
    results: [CheckResult; 6],
    revision: u64,
    generations: [Option<u64>; 6],
    identity: Arc<()>,
}

impl Default for CompletionGate {
    fn default() -> Self {
        Self {
            results: [CheckResult::Incomplete; 6],
            revision: 0,
            generations: [Some(0); 6],
            identity: Arc::new(()),
        }
    }
}

impl CompletionGate {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Starting another attempt invalidates the prior result and any earlier in-flight attempt.
    pub fn begin(
        &mut self,
        revision: u64,
        check: CompletionCheck,
    ) -> Result<CheckAttempt, AttemptError> {
        if revision != self.revision {
            return Err(AttemptError::RevisionMismatch);
        }
        let index = check.index();
        let Some(generation) = self.generations[index].and_then(|value| value.checked_add(1))
        else {
            self.generations[index] = None;
            self.results[index] = CheckResult::Incomplete;
            return Err(AttemptError::Exhausted);
        };
        self.generations[index] = Some(generation);
        self.results[index] = CheckResult::Incomplete;
        Ok(CheckAttempt {
            gate: Arc::clone(&self.identity),
            revision,
            check,
            generation,
        })
    }

    /// Record a caller-verified result only for the latest attempt in this gate and revision.
    pub fn finish(
        &mut self,
        attempt: CheckAttempt,
        result: CheckResult,
    ) -> Result<(), AttemptError> {
        if !Arc::ptr_eq(&self.identity, &attempt.gate) {
            return Err(AttemptError::ForeignGate);
        }
        if attempt.revision != self.revision
            || self.generations[attempt.check.index()] != Some(attempt.generation)
        {
            return Err(AttemptError::Stale);
        }
        self.results[attempt.check.index()] = result;
        Ok(())
    }

    pub fn result(&self, check: CompletionCheck) -> CheckResult {
        self.results[check.index()]
    }

    /// Advance after changes that make observations stale. Revision numbers must never regress.
    pub fn advance_revision(&mut self, revision: u64) -> Result<(), RevisionError> {
        if revision <= self.revision {
            return Err(RevisionError::NotAdvanced);
        }
        self.revision = revision;
        self.results.fill(CheckResult::Incomplete);
        self.generations.fill(Some(0));
        Ok(())
    }

    pub fn status(&self) -> CompletionStatus {
        if self.results.contains(&CheckResult::Failed) {
            CompletionStatus::Failed
        } else if self.results.contains(&CheckResult::Incomplete) {
            CompletionStatus::Incomplete
        } else {
            CompletionStatus::Passed
        }
    }
}

impl CompletionCheck {
    fn index(self) -> usize {
        match self {
            Self::Requirements => 0,
            Self::Diff => 1,
            Self::Tests => 2,
            Self::Build => 3,
            Self::RuntimeEvidence => 4,
            Self::TodoStubScan => 5,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{CheckResult, CompletionCheck, CompletionGate, CompletionStatus};

    #[test]
    fn exhausted_generation_invalidates_the_last_inflight_attempt() {
        use super::AttemptError;
        let mut gate = CompletionGate::new();
        gate.generations[CompletionCheck::Tests.index()] = Some(u64::MAX - 1);
        let last = gate.begin(0, CompletionCheck::Tests).unwrap();
        assert_eq!(
            gate.begin(0, CompletionCheck::Tests).err(),
            Some(AttemptError::Exhausted)
        );
        assert_eq!(
            gate.finish(last, CheckResult::Passed),
            Err(AttemptError::Stale)
        );
        assert_eq!(gate.result(CompletionCheck::Tests), CheckResult::Incomplete);
        assert_eq!(
            gate.begin(0, CompletionCheck::Tests).err(),
            Some(AttemptError::Exhausted)
        );
        gate.advance_revision(1).unwrap();
        let next = gate.begin(1, CompletionCheck::Tests).unwrap();
        gate.finish(next, CheckResult::Passed).unwrap();
    }

    const CHECKS: [CompletionCheck; 6] = [
        CompletionCheck::Requirements,
        CompletionCheck::Diff,
        CompletionCheck::Tests,
        CompletionCheck::Build,
        CompletionCheck::RuntimeEvidence,
        CompletionCheck::TodoStubScan,
    ];

    fn record(gate: &mut CompletionGate, check: CompletionCheck, result: CheckResult) {
        let attempt = gate.begin(gate.revision(), check).unwrap();
        gate.finish(attempt, result).unwrap();
    }

    #[test]
    fn every_category_is_required_before_pass_and_invalidation_clears_all() {
        let mut gate = CompletionGate::new();
        assert_eq!(gate.status(), CompletionStatus::Incomplete);
        for (index, check) in CHECKS.into_iter().enumerate() {
            record(&mut gate, check, CheckResult::Passed);
            assert_eq!(
                gate.status(),
                if index == 5 {
                    CompletionStatus::Passed
                } else {
                    CompletionStatus::Incomplete
                }
            );
        }
        gate.advance_revision(1).unwrap();
        assert_eq!(gate.status(), CompletionStatus::Incomplete);
        for check in CHECKS {
            assert_eq!(gate.result(check), CheckResult::Incomplete);
        }
    }

    #[test]
    fn failure_takes_precedence_over_incomplete_and_must_be_replaced_explicitly() {
        let mut gate = CompletionGate::new();
        record(&mut gate, CompletionCheck::Tests, CheckResult::Failed);
        assert_eq!(gate.status(), CompletionStatus::Failed);
        record(&mut gate, CompletionCheck::Tests, CheckResult::Passed);
        assert_eq!(gate.status(), CompletionStatus::Incomplete);
        record(&mut gate, CompletionCheck::Build, CheckResult::Failed);
        gate.advance_revision(1).unwrap();
        assert_eq!(gate.status(), CompletionStatus::Incomplete);
    }

    #[test]
    fn stale_observation_cannot_repopulate_a_new_revision() {
        use super::{AttemptError, RevisionError};
        let mut gate = CompletionGate::new();
        assert_eq!(gate.revision(), 0);
        let stale = gate.begin(0, CompletionCheck::Tests).unwrap();
        gate.advance_revision(1).unwrap();
        assert_eq!(
            gate.finish(stale, CheckResult::Passed),
            Err(AttemptError::Stale)
        );
        assert_eq!(gate.result(CompletionCheck::Tests), CheckResult::Incomplete);
        assert_eq!(gate.advance_revision(0), Err(RevisionError::NotAdvanced));
        assert_eq!(gate.advance_revision(1), Err(RevisionError::NotAdvanced));
        assert_eq!(
            gate.begin(2, CompletionCheck::Tests).err(),
            Some(AttemptError::RevisionMismatch)
        );
        record(&mut gate, CompletionCheck::Tests, CheckResult::Passed);
        assert_eq!(gate.result(CompletionCheck::Tests), CheckResult::Passed);
    }

    #[test]
    fn maximum_revision_does_not_wrap_or_reuse_old_observations() {
        use super::{AttemptError, RevisionError};
        let mut gate = CompletionGate::new();
        gate.advance_revision(u64::MAX).unwrap();
        assert_eq!(gate.advance_revision(0), Err(RevisionError::NotAdvanced));
        assert_eq!(
            gate.advance_revision(u64::MAX),
            Err(RevisionError::NotAdvanced)
        );
        assert_eq!(
            gate.begin(0, CompletionCheck::Build).err(),
            Some(AttemptError::RevisionMismatch)
        );
        assert_eq!(gate.status(), CompletionStatus::Incomplete);
    }

    #[test]
    fn earlier_attempt_cannot_overwrite_newer_failure() {
        use super::AttemptError;
        let mut gate = CompletionGate::new();
        let old = gate.begin(0, CompletionCheck::Tests).unwrap();
        let new = gate.begin(0, CompletionCheck::Tests).unwrap();
        gate.finish(new, CheckResult::Failed).unwrap();
        assert_eq!(
            gate.finish(old, CheckResult::Passed),
            Err(AttemptError::Stale)
        );
        assert_eq!(gate.result(CompletionCheck::Tests), CheckResult::Failed);
    }

    #[test]
    fn attempts_are_bound_to_one_gate_and_exhaustion_fails_closed() {
        use super::AttemptError;
        let mut first = CompletionGate::new();
        let mut second = CompletionGate::new();
        let token = first.begin(0, CompletionCheck::Tests).unwrap();
        assert_eq!(
            second.finish(token, CheckResult::Passed),
            Err(AttemptError::ForeignGate)
        );
        assert_eq!(
            second.result(CompletionCheck::Tests),
            CheckResult::Incomplete
        );
        record(&mut first, CompletionCheck::Build, CheckResult::Passed);
        first.generations[CompletionCheck::Build.index()] = Some(u64::MAX);
        assert_eq!(
            first.begin(0, CompletionCheck::Build).err(),
            Some(AttemptError::Exhausted)
        );
        assert_eq!(
            first.result(CompletionCheck::Build),
            CheckResult::Incomplete
        );
    }
}
