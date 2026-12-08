use crate::execution_guarantees::ExecutionSubstitution;
use std::collections::BTreeSet;
use std::sync::Arc;

use crate::ExecutionCondition;

type Selection = BTreeSet<(ExecutionCondition, bool)>;

pub(super) use crate::execution_guarantees::ExecutionDeferredInvocation as DeferredInvocation;
pub(in crate::analysis) use crate::execution_guarantees::ExecutionDeferredValue as DeferredValue;
pub(super) use crate::execution_guarantees::{deferred_possible as possible, deferred_selection as selection};

impl DeferredValue {
    pub(super) fn join_values(
        &mut self,
        substitution: &ExecutionSubstitution<'_>,
        current_fact: &impl Fn(&ExecutionCondition) -> bool,
        context: &Selection,
    ) {
        for guard in self
            .unknown
            .iter_mut()
            .map(|candidate| &mut candidate.selection)
            .chain(self.producers.values_mut().map(|candidate| &mut candidate.selection))
        {
            guard.retain(|(condition, _)| current_fact(condition));

            guard.extend(context.iter().cloned());

            if !substitution.has_changes() {
                continue;
            }

            *guard = guard
                .iter()
                .flat_map(|(condition, holds)| {
                    let mut facts = BTreeSet::new();

                    substitution.value(condition).assume(*holds, &mut facts);

                    facts
                })
                .collect();
        }

        for candidate in self.producers.values_mut() {
            let stale = candidate
                .entry
                .assumptions
                .iter()
                .chain(&candidate.entry.trusted_assumptions)
                .any(|(condition, _)| !current_fact(condition));

            if stale {
                let entry = Arc::make_mut(&mut candidate.entry);

                entry.assumptions.retain(|(condition, _)| current_fact(condition));
                entry.trusted_assumptions.retain(|(condition, _)| current_fact(condition));
            }

            if let Some(entry) = candidate.entry.joined_values(substitution) {
                candidate.entry = Arc::new(entry);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{DeferredInvocation, DeferredValue};
    use crate::analysis::guarantee::state::ExecutionState;
    use crate::test_support::{error_type, expression_unit, push_expression};
    use crate::{ExecutionCallEvidence, ExecutionCondition, ExecutionPlace, ValueName};
    use bray_bound_tree::{BoundErrorExpression, BoundExpression, BoundUnitId};
    use bray_symbols::SymbolOrdinal;
    use std::sync::Arc;

    fn carried(state: &ExecutionState) -> &DeferredValue {
        state
            .expressions
            .values()
            .find_map(|value| value.deferred_value().map(Arc::as_ref))
            .expect("the state retains the evaluated frame")
    }

    #[test]
    fn frame_moves_freeze_copy_guards_and_do_not_import_old_loop_incarnations() {
        let (_, expressions) = expression_unit(BoundUnitId::new(92), |tree, origin| {
            [0, 1]
                .map(|_| push_expression(tree, BoundExpression::Error(BoundErrorExpression::new(origin, error_type()))))
                .to_vec()
        });

        let owner = ExecutionCondition::new(crate::ExecutionConditionKind::Expression(expressions[0]));
        let place = ExecutionPlace::slot(0);
        let join = crate::ExecutionJoinSite::Block(BoundUnitId::new(92), 6);

        let source = ExecutionCondition::opaque_scalar(ExecutionCondition::new(crate::ExecutionConditionKind::Joined(
            join,
            place.clone(),
        )));

        let captured = ExecutionCondition::opaque_scalar(ExecutionCondition::new(
            crate::ExecutionConditionKind::Expression(expressions[1]),
        ));

        let mut state = ExecutionState::default();

        state.current.insert(place.clone(), source.clone());
        state.assumptions.insert((source.clone(), true));

        state.expressions.insert(
            expressions[0],
            owner.clone().with_deferred_value(Arc::new(DeferredValue {
                producers: [(
                    expressions[0].into(),
                    DeferredInvocation {
                        callee: None,
                        transition: None,
                        entry: Arc::new(ExecutionCallEvidence {
                            outputs: Default::default(),
                            arguments: [(ValueName::initial(&place), captured.clone())].into(),
                            assumptions: [(captured.clone(), true), (source.clone(), true)].into(),
                            pending_execution: true,
                            ..Default::default()
                        }),
                        completed: None,
                        reports: Default::default(),
                        selection: Default::default(),
                    },
                )]
                .into(),
                unknown: Some(DeferredInvocation {
                    callee: None,
                    transition: None,
                    entry: (),
                    completed: None,
                    reports: Default::default(),
                    selection: [(source.clone(), true)].into(),
                }),
            })),
        );

        let middle = ExecutionCondition::result();

        state.join_values(
            &crate::execution_guarantees::ExecutionSubstitution::new(
                &[(owner.clone(), middle.clone())].into(),
                &[(owner, middle.clone())].into(),
            ),
            true,
        );

        assert!(
            carried(&state).producers[&expressions[0].into()]
                .entry
                .assumptions
                .contains(&(captured.clone(), true))
        );

        assert!(
            carried(&state).producers[&expressions[0].into()]
                .selection
                .contains(&(source.clone(), true))
        );

        state.current.insert(place, ExecutionCondition::boolean(false));

        state.join_values(
            &crate::execution_guarantees::ExecutionSubstitution::new(
                &[(middle.clone(), middle.clone())].into(),
                &[(middle.clone(), middle.clone())].into(),
            ),
            true,
        );

        let unchanged = &carried(&state).producers[&expressions[0].into()];

        assert!(
            !unchanged.selection.contains(&(source.clone(), true)),
            "identity joins still prune stale selectors"
        );

        let target = ExecutionCondition::new(crate::ExecutionConditionKind::Expression(expressions[1]));

        state.join_values(
            &crate::execution_guarantees::ExecutionSubstitution::new(
                &[(middle.clone(), target.clone())].into(),
                &[(middle, target.clone())].into(),
            ),
            true,
        );

        let moved = &carried(&state).producers[&expressions[0].into()];

        assert!(!moved.selection.contains(&(source.clone(), true)));
        assert!(!moved.entry.assumptions.contains(&(source, true)));

        assert!(
            carried(&state)
                .unknown
                .as_ref()
                .expect("opaque predecessor remains possible")
                .selection
                .is_empty()
        );

        assert!(moved.entry.assumptions.contains(&(captured, true)));
    }

    #[test]
    fn joined_frames_drop_guards_on_values_that_never_had_a_place() {
        let (_, expressions) = expression_unit(BoundUnitId::new(93), |tree, origin| {
            vec![push_expression(
                tree,
                BoundExpression::Error(BoundErrorExpression::new(origin, error_type())),
            )]
        });

        let argument = ValueName::argument(SymbolOrdinal::new(0));

        let captured = ValueName::from(crate::ValueOrigin::FrameInput {
            holder: Arc::new(ValueName::slot(0)),
            argument: SymbolOrdinal::new(0),
            source: Arc::new(ExecutionCondition::result()),
        });

        for name in [argument, captured] {
            let copied = ExecutionCondition::opaque_scalar(ExecutionCondition::post_state(
                bray_bound_tree::StorageMutation::Operation(expressions[0].into()),
                ExecutionCondition::new(crate::ExecutionConditionKind::Input(name)),
            ));

            let mut state = ExecutionState::default();

            state.expressions.insert(
                expressions[0],
                ExecutionCondition::result().with_deferred_value(Arc::new(DeferredValue {
                    producers: Default::default(),
                    unknown: Some(DeferredInvocation {
                        callee: None,
                        transition: None,
                        entry: (),
                        completed: None,
                        reports: Default::default(),
                        selection: [(copied, true)].into(),
                    }),
                })),
            );

            let unchanged = [(ExecutionCondition::result(), ExecutionCondition::result())].into();

            state.join_values(
                &crate::execution_guarantees::ExecutionSubstitution::new(&unchanged, &unchanged),
                true,
            );

            assert!(
                carried(&state)
                    .unknown
                    .as_ref()
                    .expect("the frame keeps its unknown producer")
                    .selection
                    .is_empty()
            );
        }
    }

    #[test]
    fn joining_frame_reports_preserves_output_channels_and_predecessors() {
        use bray_bound_tree::CallReportOutput::{DeferredAbnormal, DeferredCompleted};

        use bray_symbols::{
            DependencyFailureKind, DependencyRequirement, DependencyRequirementKind, DependencySubject,
            DependencySubjectRoot,
        };

        let requirement = |ordinal| {
            DependencyRequirement::direct(
                DependencySubject::root(DependencySubjectRoot::Parameter(SymbolOrdinal::new(ordinal))),
                DependencyRequirementKind::ValueDependencies,
            )
        };

        let captured = |ordinal| {
            Arc::new(bray_bound_tree::ReportDependencies {
                requirements: [requirement(ordinal)].into(),
                ..Default::default()
            })
        };

        let reports = |row, report| {
            let mut candidates = crate::dependency::ReportCandidates::default();

            candidates.insert(row, report);

            candidates
        };

        let completed = captured(0);
        let panic = captured(1);
        let panicked = DeferredAbnormal(Some(DependencyFailureKind::Panic));
        let cancelled = DeferredAbnormal(Some(DependencyFailureKind::Cancellation));

        use crate::execution_guarantees::FrameReportOwner::Boundary;

        let mut first = DeferredInvocation {
            callee: None,
            transition: None,
            entry: (),
            selection: Default::default(),
            completed: None,
            reports: [
                (Boundary(DeferredCompleted), reports(Some(0), Arc::clone(&completed))),
                (Boundary(panicked), reports(None, Arc::clone(&panic))),
            ]
            .into(),
        };

        let second = DeferredInvocation {
            callee: None,
            transition: None,
            entry: (),
            selection: Default::default(),
            completed: None,
            reports: [
                (Boundary(DeferredCompleted), reports(Some(1), captured(2))),
                (Boundary(cancelled), reports(None, captured(3))),
            ]
            .into(),
        };

        assert!(first.merge_capture(&second));

        let possible = first.reports[&Boundary(DeferredCompleted)]
            .admitted(|_| true)
            .expect("test fact is admitted");

        let retained_panic = first.reports[&Boundary(panicked)]
            .admitted(|_| true)
            .expect("test fact is admitted");

        let retained_cancellation = first.reports[&Boundary(cancelled)]
            .admitted(|_| true)
            .expect("test fact is admitted");

        assert_eq!(possible.requirements, [requirement(0), requirement(2)].into());
        assert_eq!(retained_panic.requirements, [requirement(1)].into());
        assert_eq!(retained_cancellation.requirements, [requirement(3)].into());
        assert_eq!(completed.requirements, [requirement(0)].into());
        assert!(Arc::ptr_eq(&retained_panic, &panic));
        assert!(!first.merge_capture(&second));
    }

    #[test]
    fn unrelated_value_joins_share_pending_evidence_without_modifying_predecessors() {
        let (_, source) = expression_unit(BoundUnitId::new(91), |tree, origin| {
            vec![push_expression(
                tree,
                BoundExpression::Error(BoundErrorExpression::new(origin, error_type())),
            )]
        });

        let expression = source[0];
        let source: bray_bound_tree::StorageDeferredProducer = expression.into();
        let argument = ValueName::argument(SymbolOrdinal::new(0));
        let value = ExecutionCondition::new(crate::ExecutionConditionKind::Input(argument.clone()));

        let term = crate::test_support::semantic_values()
            .intern_constant_term(bray_symbols::ConstantTermData::CallableArgument(SymbolOrdinal::new(0)))
            .expect("the extraction's formal input");

        let entry = Arc::new(ExecutionCallEvidence {
            outputs: Default::default(),
            arguments: [(argument.clone(), value.clone())].into(),
            witness_inputs: [(value.clone(), Arc::new(Default::default()))].into(),
            extracted_values: [(term, value.clone())].into(),
            ..ExecutionCallEvidence::default()
        });

        let owner = ExecutionCondition::result();
        let mut state = ExecutionState::default();

        state.expressions.insert(
            expression,
            owner.clone().with_deferred_value(Arc::new(DeferredValue {
                producers: [(
                    source.clone(),
                    DeferredInvocation {
                        callee: None,
                        transition: None,
                        entry: Arc::clone(&entry),
                        completed: None,
                        reports: Default::default(),
                        selection: Default::default(),
                    },
                )]
                .into(),
                ..DeferredValue::default()
            })),
        );

        let unrelated = ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::slot(1)));

        state.join_values(
            &crate::execution_guarantees::ExecutionSubstitution::new(
                &[(unrelated, ExecutionCondition::boolean(true))].into(),
                &Default::default(),
            ),
            true,
        );

        assert!(Arc::ptr_eq(&entry, &carried(&state).producers[&source].entry));

        let renamed = ExecutionCondition::boolean(false);

        let owner = &state.expressions[&expression];

        assert!(
            !state.owned_values(owner).any(|owned| owned == value),
            "capturing extraction evidence does not make the future own its borrowed source"
        );

        assert!(
            state.witness_values(owner).any(|source| source == value),
            "the future retains the existing source evidence for its checked extraction"
        );

        state.join_values(
            &crate::execution_guarantees::ExecutionSubstitution::new(
                &[(value.clone(), renamed.clone())].into(),
                &[(value.clone(), renamed.clone())].into(),
            ),
            true,
        );

        let completed = &carried(&state).producers[&source].entry;

        assert!(!Arc::ptr_eq(&entry, completed));
        assert_eq!(entry.arguments[&argument], value);
        assert_eq!(completed.arguments[&argument], renamed);
        assert!(completed.witness_inputs.contains_key(&renamed));
        assert_eq!(entry.extracted_values, [(term, value)].into());
        assert_eq!(completed.extracted_values, [(term, renamed)].into());
    }
}
