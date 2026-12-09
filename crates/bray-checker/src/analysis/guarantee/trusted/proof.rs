use crate::execution_guarantees::ExecutionAssumptions;
use std::collections::{BTreeSet, HashMap};

use super::super::flow::ExecutionFlowDomain;
use super::super::state::ExecutionState;
use crate::{CheckerRequestContext, ExecutionCondition};

impl<C: CheckerRequestContext + ?Sized> ExecutionFlowDomain<'_, '_, C> {
    pub(in crate::analysis::guarantee) fn empty_memory_copy(
        &self,
        state: &ExecutionState,
        invocation: bray_bound_tree::BoundExecutionSite,
    ) -> bool {
        if !invocation
            .expression()
            .and_then(|expression| self.memory.operation(expression))
            .is_some_and(|operation| {
                matches!(operation.kind(), bray_bound_tree::CheckedMemoryOperationKind::Copy { .. })
            })
        {
            return false;
        }

        let Some(entry) = state.entries.get(&invocation) else {
            return false;
        };

        let Some(count) = crate::ValueName::argument(bray_symbols::SymbolOrdinal::new(2)).value_in(&entry.arguments)
        else {
            return false;
        };

        let equalities = self.proofs.equalities(&entry.assumptions, None);
        let count = count.computed_value().with_equalities(&equalities);

        matches!(count.kind(), crate::ExecutionConditionKind::Literal(value)
            if matches!(value.kind(), bray_symbols::ConstantValueKind::Integer(integer) if integer.to_u64() == Some(0)))
    }

    pub(in crate::analysis::guarantee) fn allocation_subjects(
        &self,
        conditions: &[ExecutionCondition],
    ) -> Vec<(ExecutionCondition, crate::ValueName)> {
        let mut pending = conditions.iter().collect::<Vec<_>>();
        let mut subjects = Vec::new();

        while let Some(condition) = pending.pop() {
            match condition.kind() {
                crate::ExecutionConditionKind::Trusted(condition) => pending.push(condition),
                crate::ExecutionConditionKind::Operation(_, operands) => pending.extend(operands.iter()),
                crate::ExecutionConditionKind::Predicate(predicate, _, arguments)
                    if Some(*predicate) == self.owned_allocation =>
                {
                    for input in arguments[0].inputs() {
                        if !input.projections.is_empty() {
                            let mut input = input.clone();

                            input.projections = std::sync::Arc::new([]);
                            subjects.push((condition.clone(), input));
                        }
                    }
                }
                _ => {}
            }
        }

        subjects
    }

    pub(in crate::analysis::guarantee) fn call_trusted_assumptions(
        &self,
        state: &ExecutionState,
        invocation: bray_bound_tree::BoundExecutionSite,
        arguments: &std::collections::BTreeMap<crate::ValueName, ExecutionCondition>,
        transferred: &BTreeSet<crate::ValueName>,
    ) -> ExecutionAssumptions {
        if state.allocation_owners.is_empty() {
            return state.trusted_assumptions.clone();
        }

        let subjects = self
            .request
            .trusted_contracts()
            .and_then(|contracts| contracts.calls.get(&invocation))
            .map(|contract| self.allocation_subjects(&contract.requirements))
            .unwrap_or_default();

        state.call_trusted_assumptions(subjects.into_iter().filter_map(|(_, subject)| {
            transferred
                .contains(&subject)
                .then(|| subject.value_in(arguments))
                .flatten()
                .filter(|value| *value != ExecutionCondition::unknown())
        }))
    }

    pub(in crate::analysis::guarantee) fn prove_trusted_requirements(
        &self,
        entry: &crate::ExecutionCallEvidence,
        requirements: &[ExecutionCondition],
    ) -> Result<(), crate::UnprovenExecutionCondition> {
        if requirements.is_empty() {
            return Ok(());
        }

        let normalize = |condition: &ExecutionCondition| {
            condition
                .with_reference_origins(self.request.semantic_values(), self.dependencies, &entry.assumptions)
                .pointer_observations(&self.pointer_predicates)
        };

        let facts = self
            .proofs
            .rewritten(&entry.trusted_assumptions, &entry.assumptions, |condition| {
                normalize(&condition.without_captured_storage())
            });

        let [known, ordinary] = facts.as_ref();

        let proof = self.proofs.proof(known, ordinary);
        let ordinary = self.proofs.ordinary_proof(ordinary);

        let storage_initialized = (entry.memory_access
            == Some(crate::execution_guarantees::MemoryAccessProof::ProtectedCellInitialized))
        .then(|| self.initialization_requirement(["UninitInitialized"]));

        let instantiated = requirements
            .iter()
            .filter(|required| !storage_initialized.as_ref().is_some_and(|initialized| initialized(required)))
            .map(|requirement| {
                (
                    requirement,
                    normalize(&entry.bind_condition(requirement, &ExecutionCondition::unknown())),
                )
            });

        let mut prove_condition = |condition: &ExecutionCondition| {
            if proof.proves(condition) {
                return true;
            }

            let crate::ExecutionConditionKind::Trusted(condition) = condition.kind() else {
                return false;
            };

            let crate::ExecutionConditionKind::Predicate(predicate, substitution, arguments) =
                condition.as_ref().kind()
            else {
                return false;
            };

            let [pointer, count] = arguments.as_ref() else {
                return false;
            };

            if !self.pointer_predicates.contains_key(predicate) {
                return false;
            }

            // Evidence about a range also covers a shorter range. The evidence can follow from conditional facts.
            proof.established().any(|known| {
                let crate::ExecutionConditionKind::Trusted(known) = known.kind() else {
                    return false;
                };

                let crate::ExecutionConditionKind::Predicate(other, arguments, operands) = known.kind() else {
                    return false;
                };

                let [start, extent] = operands.as_ref() else {
                    return false;
                };

                (predicate, substitution, pointer) == (other, arguments, start)
                    && ordinary.proves(&ExecutionCondition::operation(
                        bray_bound_tree::BoundOperator::LessEqual,
                        vec![count.clone(), extent.clone()],
                    ))
            })
        };

        for (required, actual) in instantiated {
            if let Err(failed) = prove_requirement(&actual, known, &mut prove_condition, &mut HashMap::new()) {
                return Err(crate::UnprovenExecutionCondition::new(
                    required.clone(),
                    failed,
                    entry.arguments.values(),
                ));
            }
        }

        Ok(())
    }
}

// Share one lazy range index across every Boolean clause in the caller's contract.
fn prove_requirement<'a>(
    condition: &'a ExecutionCondition,
    known: &BTreeSet<(ExecutionCondition, bool)>,
    prove_condition: &mut impl FnMut(&ExecutionCondition) -> bool,
    answers: &mut HashMap<&'a ExecutionCondition, bool>,
) -> Result<(), &'a ExecutionCondition> {
    if let Some(proven) = answers.get(condition) {
        return proven.then_some(()).ok_or(condition);
    }

    // Preserve conditional evidence as a whole without proving each subtree again.
    if known.contains(&(condition.clone(), true)) {
        return Ok(());
    }

    let result = match condition.kind() {
        crate::ExecutionConditionKind::Operation(bray_bound_tree::BoundOperator::LogicalAnd, operands) => operands
            .iter()
            .try_for_each(|operand| prove_requirement(operand, known, prove_condition, answers)),
        crate::ExecutionConditionKind::Operation(bray_bound_tree::BoundOperator::LogicalOr, operands) => {
            if prove_condition(condition)
                || operands
                    .iter()
                    .any(|operand| prove_requirement(operand, known, prove_condition, answers).is_ok())
            {
                Ok(())
            } else {
                Err(condition)
            }
        }
        _ => prove_condition(condition).then_some(()).ok_or(condition),
    };

    answers.insert(condition, result.is_ok());

    result
}

#[cfg(test)]
mod tests {
    use super::prove_requirement;
    use crate::{ExecutionCondition, ValueName};
    use bray_bound_tree::BoundOperator;
    use bray_symbols::SymbolOrdinal;
    use std::collections::{BTreeSet, HashMap};

    #[test]
    fn disjunction_requirements_use_whole_clause_proof_before_selecting_alternatives() {
        let input = |ordinal| {
            ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::argument(SymbolOrdinal::new(
                ordinal,
            ))))
        };

        let promised = ExecutionCondition::new(crate::ExecutionConditionKind::Trusted(std::sync::Arc::new(input(2))));
        let extra = ExecutionCondition::new(crate::ExecutionConditionKind::Trusted(std::sync::Arc::new(input(1))));
        let established = ExecutionCondition::operation(BoundOperator::LogicalOr, vec![input(0), promised]);
        let required = ExecutionCondition::operation(BoundOperator::LogicalOr, vec![established.clone(), extra]);
        let known = BTreeSet::from([(established, true)]);

        let mut prove =
            |condition: &ExecutionCondition| condition.prove_trusted(&known, &BTreeSet::new()) == Some(true);

        assert_eq!(prove_requirement(&required, &known, &mut prove, &mut HashMap::new()), Ok(()));
    }

    #[test]
    fn failed_conjunction_reports_the_unproven_leaf() {
        let first =
            ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::argument(SymbolOrdinal::new(0))));

        let second =
            ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::argument(SymbolOrdinal::new(1))));

        let known = BTreeSet::from([(first.clone(), true)]);

        let condition = ExecutionCondition::operation(BoundOperator::LogicalAnd, vec![first, second.clone()]);

        assert_eq!(
            prove_requirement(&condition, &known, &mut |_| false, &mut HashMap::new()),
            Err(&second)
        );
    }

    #[test]
    fn failed_disjunction_retains_all_alternatives() {
        let first =
            ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::argument(SymbolOrdinal::new(0))));

        let second =
            ExecutionCondition::new(crate::ExecutionConditionKind::Input(ValueName::argument(SymbolOrdinal::new(1))));

        let condition = ExecutionCondition::operation(BoundOperator::LogicalOr, vec![first, second]);

        assert_eq!(
            prove_requirement(&condition, &BTreeSet::new(), &mut |_| false, &mut HashMap::new()),
            Err(&condition)
        );
    }
}
