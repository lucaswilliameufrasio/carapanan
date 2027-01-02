//! Isolated structural checks for a proposed context compaction. No content, IO or effects.
//!
//! The caller must inventory every item and mark essential information correctly. This validator
//! cannot verify the inventory, the identity or contents of retained items, or summary quality.
//! Success is not authorization to compact or send context to a provider.

use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContextLayer {
    Immutable,
    Task,
    Project,
    WorkingSet,
    Retrieved,
    Ephemeral,
    Archive,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ContextItem {
    /// Opaque identity within this inventory, not a content hash or authorization token.
    pub id: u64,
    pub layer: ContextLayer,
    /// Caller marks goal, plan, authorizations, pending work and other essential information.
    pub essential: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompactionAction {
    Keep,
    Summarize,
    Drop,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CompactionDecision {
    pub item_id: u64,
    pub action: CompactionAction,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompactionPlanError {
    DuplicateItem,
    DuplicateDecision,
    UnknownItem,
    MissingDecision,
    ProtectedItemChanged,
    MissingImmutableLayer,
    MissingTaskLayer,
}

/// Check complete coverage and conservative preservation; never applies the plan.
pub fn validate_compaction_plan(
    inventory: &[ContextItem],
    decisions: &[CompactionDecision],
) -> Result<(), CompactionPlanError> {
    let mut items = HashMap::with_capacity(inventory.len());
    for item in inventory {
        if items.insert(item.id, item).is_some() {
            return Err(CompactionPlanError::DuplicateItem);
        }
    }
    let mut seen = HashSet::with_capacity(inventory.len());
    for decision in decisions {
        let Some(item) = items.get(&decision.item_id) else {
            return Err(CompactionPlanError::UnknownItem);
        };
        if !seen.insert(decision.item_id) {
            return Err(CompactionPlanError::DuplicateDecision);
        }
        if (item.essential || matches!(item.layer, ContextLayer::Immutable | ContextLayer::Task))
            && decision.action != CompactionAction::Keep
        {
            return Err(CompactionPlanError::ProtectedItemChanged);
        }
    }
    if seen.len() != items.len() {
        return Err(CompactionPlanError::MissingDecision);
    }
    if !inventory
        .iter()
        .any(|item| item.layer == ContextLayer::Immutable)
    {
        return Err(CompactionPlanError::MissingImmutableLayer);
    }
    if !inventory
        .iter()
        .any(|item| item.layer == ContextLayer::Task)
    {
        return Err(CompactionPlanError::MissingTaskLayer);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: u64, layer: ContextLayer, essential: bool) -> ContextItem {
        ContextItem {
            id,
            layer,
            essential,
        }
    }

    fn decision(item_id: u64, action: CompactionAction) -> CompactionDecision {
        CompactionDecision { item_id, action }
    }

    #[test]
    fn preserves_immutable_task_and_essential_items() {
        let items = [
            item(1, ContextLayer::Immutable, false),
            item(2, ContextLayer::Task, false),
            item(3, ContextLayer::Ephemeral, true),
            item(4, ContextLayer::Retrieved, false),
        ];
        let mut plan = [
            decision(1, CompactionAction::Keep),
            decision(2, CompactionAction::Keep),
            decision(3, CompactionAction::Keep),
            decision(4, CompactionAction::Drop),
        ];
        assert_eq!(validate_compaction_plan(&items, &plan), Ok(()));
        for index in 0..3 {
            for action in [CompactionAction::Drop, CompactionAction::Summarize] {
                plan[index].action = action;
                assert_eq!(
                    validate_compaction_plan(&items, &plan),
                    Err(CompactionPlanError::ProtectedItemChanged)
                );
                plan[index].action = CompactionAction::Keep;
            }
        }
        plan[3].action = CompactionAction::Summarize;
        assert_eq!(validate_compaction_plan(&items, &plan), Ok(()));
    }

    #[test]
    fn rejects_incomplete_ambiguous_or_foreign_inventory_references() {
        let items = [
            item(1, ContextLayer::Project, false),
            item(2, ContextLayer::Archive, false),
        ];
        let keep = decision(1, CompactionAction::Keep);
        assert_eq!(
            validate_compaction_plan(&[items[0], items[0]], &[keep]),
            Err(CompactionPlanError::DuplicateItem)
        );
        assert_eq!(
            validate_compaction_plan(&items, &[keep, keep]),
            Err(CompactionPlanError::DuplicateDecision)
        );
        assert_eq!(
            validate_compaction_plan(&items, &[keep, decision(3, CompactionAction::Keep)]),
            Err(CompactionPlanError::UnknownItem)
        );
        assert_eq!(
            validate_compaction_plan(&items, &[keep]),
            Err(CompactionPlanError::MissingDecision)
        );
    }

    #[test]
    fn rejects_inventory_without_immutable_and_task_layers() {
        assert_eq!(
            validate_compaction_plan(&[], &[]),
            Err(CompactionPlanError::MissingImmutableLayer)
        );
        let immutable = item(1, ContextLayer::Immutable, false);
        assert_eq!(
            validate_compaction_plan(&[immutable], &[decision(1, CompactionAction::Keep)]),
            Err(CompactionPlanError::MissingTaskLayer)
        );
        let task = item(2, ContextLayer::Task, false);
        assert_eq!(
            validate_compaction_plan(&[task], &[decision(2, CompactionAction::Keep)]),
            Err(CompactionPlanError::MissingImmutableLayer)
        );
        assert_eq!(
            validate_compaction_plan(
                &[immutable, task],
                &[
                    decision(1, CompactionAction::Keep),
                    decision(2, CompactionAction::Keep)
                ]
            ),
            Ok(())
        );
    }
}
