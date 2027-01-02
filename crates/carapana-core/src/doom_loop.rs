//! Isolated PD-11 state machine. The caller must establish equivalence and real progress;
//! this module neither classifies evidence nor controls a runtime, queue, or provider.

use std::num::NonZeroU32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoopState {
    Monitoring,
    DiagnosisRequired,
    AfterDiagnosis,
    Paused,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoopError {
    DiagnosisRequired,
    NotAwaitingDiagnosis,
    Paused,
}

/// In-memory bookkeeping only; callers must not treat a model's assertion as evidence.
pub struct DoomLoopGuard {
    threshold: NonZeroU32,
    attempts: u32,
    state: LoopState,
}

impl Default for DoomLoopGuard {
    fn default() -> Self {
        Self::new(NonZeroU32::new(3).expect("three is nonzero"))
    }
}

impl DoomLoopGuard {
    pub fn new(threshold: NonZeroU32) -> Self {
        Self {
            threshold,
            attempts: 0,
            state: LoopState::Monitoring,
        }
    }

    pub fn state(&self) -> LoopState {
        self.state
    }

    pub fn attempts_in_phase(&self) -> u32 {
        self.attempts
    }

    /// Record one attempt that the trusted caller determined was equivalent and made no progress.
    pub fn record_no_progress(&mut self) -> Result<LoopState, LoopError> {
        match self.state {
            LoopState::DiagnosisRequired => return Err(LoopError::DiagnosisRequired),
            LoopState::Paused => return Err(LoopError::Paused),
            LoopState::Monitoring | LoopState::AfterDiagnosis => {}
        }
        self.attempts = self.attempts.saturating_add(1);
        if self.attempts >= self.threshold.get() {
            self.attempts = 0;
            self.state = match self.state {
                LoopState::Monitoring => LoopState::DiagnosisRequired,
                LoopState::AfterDiagnosis => LoopState::Paused,
                LoopState::DiagnosisRequired | LoopState::Paused => unreachable!(),
            };
        }
        Ok(self.state)
    }

    /// A completed diagnosis permits another phase, but is not itself progress.
    pub fn complete_diagnosis(&mut self) -> Result<(), LoopError> {
        if self.state != LoopState::DiagnosisRequired {
            return Err(LoopError::NotAwaitingDiagnosis);
        }
        self.state = LoopState::AfterDiagnosis;
        Ok(())
    }

    /// Reset only after independently verified progress; a pause requires external intervention.
    pub fn record_verified_progress(&mut self) -> Result<(), LoopError> {
        if self.state == LoopState::Paused {
            return Err(LoopError::Paused);
        }
        self.state = LoopState::Monitoring;
        self.attempts = 0;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{DoomLoopGuard, LoopError, LoopState};
    use std::num::NonZeroU32;

    #[test]
    fn three_attempts_require_diagnosis_then_three_more_pause() {
        let mut guard = DoomLoopGuard::default();
        assert_eq!(guard.record_no_progress(), Ok(LoopState::Monitoring));
        assert_eq!(guard.record_no_progress(), Ok(LoopState::Monitoring));
        assert_eq!(guard.record_no_progress(), Ok(LoopState::DiagnosisRequired));
        assert_eq!(
            guard.record_no_progress(),
            Err(LoopError::DiagnosisRequired)
        );
        guard.complete_diagnosis().unwrap();
        assert_eq!(guard.record_no_progress(), Ok(LoopState::AfterDiagnosis));
        assert_eq!(guard.record_no_progress(), Ok(LoopState::AfterDiagnosis));
        assert_eq!(guard.record_no_progress(), Ok(LoopState::Paused));
        assert_eq!(guard.record_no_progress(), Err(LoopError::Paused));
        assert_eq!(guard.record_verified_progress(), Err(LoopError::Paused));
        assert_eq!(
            guard.complete_diagnosis(),
            Err(LoopError::NotAwaitingDiagnosis)
        );
    }

    #[test]
    fn only_verified_progress_resets_and_custom_threshold_applies() {
        let mut guard = DoomLoopGuard::new(NonZeroU32::new(2).unwrap());
        assert_eq!(
            guard.complete_diagnosis(),
            Err(LoopError::NotAwaitingDiagnosis)
        );
        guard.record_no_progress().unwrap();
        guard.record_verified_progress().unwrap();
        assert_eq!(guard.attempts_in_phase(), 0);
        guard.record_no_progress().unwrap();
        assert_eq!(guard.record_no_progress(), Ok(LoopState::DiagnosisRequired));
        guard.complete_diagnosis().unwrap();
        guard.record_no_progress().unwrap();
        guard.record_verified_progress().unwrap();
        assert_eq!(guard.state(), LoopState::Monitoring);
        assert_eq!(guard.attempts_in_phase(), 0);
    }
}
