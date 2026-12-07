//! Isolated arithmetic for context budgets. No tokenization, IO, compaction or provider calls.
//!
//! The caller is responsible for counting the entire final provider-specific request, including
//! framing, tool definitions and any other overhead. Adding per-message counts is not necessarily
//! equivalent to counting a serialized request. A caller-supplied bound is not authenticated.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputTokenCount {
    /// The caller asserts this is an exact count or a conservative upper bound for the full request.
    UpperBound(u64),
    /// An estimate cannot establish that the request fits.
    Estimate(u64),
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BudgetError {
    InvalidWindow,
    InvalidOutputReserve,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BudgetAssessment {
    Fits { remaining_input_tokens: u64 },
    Exceeds { excess_input_tokens: u64 },
    Unverified,
}

/// A caller-supplied window and output reservation. No model defaults are inferred.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ContextBudget {
    input_limit: u64,
}

impl ContextBudget {
    pub fn new(window_tokens: u64, output_reserve_tokens: u64) -> Result<Self, BudgetError> {
        if window_tokens == 0 {
            return Err(BudgetError::InvalidWindow);
        }
        if output_reserve_tokens == 0 || output_reserve_tokens > window_tokens {
            return Err(BudgetError::InvalidOutputReserve);
        }
        Ok(Self {
            input_limit: window_tokens - output_reserve_tokens,
        })
    }

    /// Assess one complete request; never trims context or grants permission to send it.
    pub fn assess(self, count: InputTokenCount) -> BudgetAssessment {
        let InputTokenCount::UpperBound(tokens) = count else {
            return BudgetAssessment::Unverified;
        };
        if tokens <= self.input_limit {
            BudgetAssessment::Fits {
                remaining_input_tokens: self.input_limit - tokens,
            }
        } else {
            BudgetAssessment::Exceeds {
                excess_input_tokens: tokens - self.input_limit,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{BudgetAssessment, BudgetError, ContextBudget, InputTokenCount};

    #[test]
    fn reserves_output_and_handles_exact_boundary() {
        let budget = ContextBudget::new(100, 20).unwrap();
        assert_eq!(
            budget.assess(InputTokenCount::UpperBound(79)),
            BudgetAssessment::Fits {
                remaining_input_tokens: 1
            }
        );
        assert_eq!(
            budget.assess(InputTokenCount::UpperBound(80)),
            BudgetAssessment::Fits {
                remaining_input_tokens: 0
            }
        );
        assert_eq!(
            budget.assess(InputTokenCount::UpperBound(81)),
            BudgetAssessment::Exceeds {
                excess_input_tokens: 1
            }
        );
    }

    #[test]
    fn rejects_invalid_limits_and_does_not_overflow() {
        assert_eq!(ContextBudget::new(0, 1), Err(BudgetError::InvalidWindow));
        assert_eq!(
            ContextBudget::new(100, 0),
            Err(BudgetError::InvalidOutputReserve)
        );
        assert_eq!(
            ContextBudget::new(100, 101),
            Err(BudgetError::InvalidOutputReserve)
        );
        let budget = ContextBudget::new(u64::MAX, 1).unwrap();
        assert_eq!(
            budget.assess(InputTokenCount::UpperBound(u64::MAX)),
            BudgetAssessment::Exceeds {
                excess_input_tokens: 1
            }
        );
        let reserved = ContextBudget::new(100, 100).unwrap();
        assert_eq!(
            reserved.assess(InputTokenCount::UpperBound(0)),
            BudgetAssessment::Fits {
                remaining_input_tokens: 0
            }
        );
        assert_eq!(
            reserved.assess(InputTokenCount::UpperBound(u64::MAX)),
            BudgetAssessment::Exceeds {
                excess_input_tokens: u64::MAX
            }
        );
    }

    #[test]
    fn estimates_and_missing_counts_are_never_treated_as_fitting() {
        let budget = ContextBudget::new(100, 20).unwrap();
        assert_eq!(
            budget.assess(InputTokenCount::Estimate(1)),
            BudgetAssessment::Unverified
        );
        assert_eq!(
            budget.assess(InputTokenCount::Estimate(u64::MAX)),
            BudgetAssessment::Unverified
        );
        assert_eq!(
            budget.assess(InputTokenCount::Unknown),
            BudgetAssessment::Unverified
        );
    }
}
