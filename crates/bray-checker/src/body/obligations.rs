use std::sync::Arc;

use bray_bound_tree::BoundOperator;
use bray_ir::{
    MirBlock, MirBlockId, MirCall, MirCallArgument, MirOperationId, MirOperationKind, MirPatternPredicate,
    MirSwitchCase, MirTerminatorKind, MirUnit,
};
use bray_symbols::{
    CallableContractClause, CallableContractClauseKind, ConstantValueId, PredicateDomain, PredicateSemanticSummary,
    SemanticValueStore, SemanticValueStoreError, SymbolOrdinal,
};

use super::dataflow::BodyLocation;
use super::facts::BodyFacts;
use super::terms::BodyTerms;
use crate::execution_guarantees::{FactGroups, Facts, ValueTypes, decode_condition};
use crate::{ExecutionCondition, ExecutionConditionKind};

/// The contract clauses of a call's callee, from its declaration.
pub type CallClauses<'body> = &'body dyn Fn(&MirCall) -> Arc<[CallableContractClause]>;

/// Decides obligations of one body from the conditions on the paths that reach them.
///
/// An obligation slices its facts from the MIR on demand. Each branch edge that every path to it takes says that the
/// branch condition held or failed. Each call that every path to it completes says that the callee's `requires` and
/// `ensures` held. Terms name values by definitions that dominate their uses, so such a fact still holds where the
/// obligation is.
pub struct Obligations<'body> {
    unit: &'body MirUnit,
    facts: &'body BodyFacts,
    terms: &'body BodyTerms<'body>,
    constants: &'body SemanticValueStore,
    clauses: CallClauses<'body>,
    groups: FactGroups,
}

impl<'body> Obligations<'body> {
    /// Prepares the obligations of one body. `types` describes the values its terms mention.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "the MIR body check builds its value types once it replaces the old checker")
    )]
    pub(crate) fn new(
        unit: &'body MirUnit,
        facts: &'body BodyFacts,
        terms: &'body BodyTerms<'body>,
        constants: &'body SemanticValueStore,
        clauses: CallClauses<'body>,
        types: Arc<ValueTypes>,
    ) -> Self {
        Self {
            unit,
            facts,
            terms,
            constants,
            clauses,
            groups: FactGroups::new(types),
        }
    }

    /// Returns the conditions that hold on every path to a location, and whether each holds or fails.
    pub fn path_facts(
        &self,
        location: BodyLocation,
    ) -> Result<Vec<(ExecutionCondition, bool)>, SemanticValueStoreError> {
        let mut facts = Vec::new();
        let mut current = self.facts.block(location);

        for operation in self.block(current).operations() {
            if BodyLocation::Operation(*operation) == location {
                break;
            }

            self.call_facts(*operation, &mut facts)?;
        }

        while let Some(dominator) = self.facts.immediate_dominator(current) {
            // Only an edge that every path to `current` takes says something there.
            if self.facts.predecessors(current) == [dominator] {
                self.edge_facts(dominator, current, &mut facts);
            }

            for operation in self.block(dominator).operations() {
                self.call_facts(*operation, &mut facts)?;
            }

            current = dominator;
        }

        Ok(facts)
    }

    /// Decides a goal where it must hold. `None` means the facts neither prove nor refute it.
    pub fn decide(
        &self,
        location: BodyLocation,
        goal: &ExecutionCondition,
    ) -> Result<Option<bool>, SemanticValueStoreError> {
        let facts = self.path_facts(location)?;

        Ok(Facts::new(facts.iter()).decide(goal, &self.groups))
    }

    /// Returns the `requires` a call must prove, by clause ordinal. Clauses the callee asserts itself are checked at
    /// run time and need no proof.
    pub fn call_requirements(
        &self,
        operation: MirOperationId,
    ) -> Result<Vec<(SymbolOrdinal, ExecutionCondition)>, SemanticValueStoreError> {
        let mut requirements = Vec::new();

        self.call_clauses(operation, |clause, predicate, condition| {
            if clause.kind() == CallableContractClauseKind::Requires && predicate.assertion().is_none() {
                requirements.push((clause.ordinal(), condition));
            }
        })?;

        Ok(requirements)
    }

    /// Adds what a completed call says: its callee's `requires` held, whether proven or asserted, and so do its
    /// `ensures`.
    fn call_facts(
        &self,
        operation: MirOperationId,
        facts: &mut Vec<(ExecutionCondition, bool)>,
    ) -> Result<(), SemanticValueStoreError> {
        self.call_clauses(operation, |clause, _, condition| {
            if matches!(
                clause.kind(),
                CallableContractClauseKind::Requires | CallableContractClauseKind::Ensures
            ) {
                facts.push((condition, true));
            }
        })
    }

    /// Visits the value clauses of a call's callee, with each argument's term in place of the callee's parameter and
    /// the call's result in place of `result`. Trusted and execution clauses need evidence that later steps add.
    fn call_clauses(
        &self,
        operation: MirOperationId,
        mut visit: impl FnMut(CallableContractClause, PredicateSemanticSummary, ExecutionCondition),
    ) -> Result<(), SemanticValueStoreError> {
        let data = self
            .unit
            .operation(operation)
            .unwrap_or_else(|| panic!("{operation:?} belongs to its body"));

        let MirOperationKind::Call(call) = data.kind() else {
            return Ok(());
        };

        let at = BodyLocation::Operation(operation);
        let mut arguments = call.arguments().iter().collect::<Vec<_>>();

        // The callee's parameters count from the receiver, then in declaration order.
        arguments.sort_by_key(|argument| match argument {
            MirCallArgument::Receiver { .. } => None,
            MirCallArgument::Explicit { ordinal, .. } => Some(*ordinal),
        });

        let mut inputs = arguments
            .into_iter()
            .map(|argument| self.terms.operand_at(at, argument.value()))
            .collect::<Vec<_>>();

        inputs.push(match data.result() {
            Some(result) => self.terms.value(result),
            None => ExecutionCondition::unknown(),
        });

        for clause in (self.clauses)(call).iter() {
            let Some(predicate) = clause.predicate() else {
                continue;
            };

            let Some(condition) = predicate.condition() else {
                continue;
            };

            if predicate.domain() == PredicateDomain::Value {
                visit(*clause, predicate, decode_condition(self.constants, condition, &inputs)?);
            }
        }

        Ok(())
    }

    fn block(&self, block: MirBlockId) -> &MirBlock {
        self.unit
            .block(block)
            .unwrap_or_else(|| panic!("{block:?} belongs to its body"))
    }

    /// Adds what taking the edge from `from` to `to` says. Only an edge to a target no other edge of the terminator
    /// shares says anything.
    fn edge_facts(&self, from: MirBlockId, to: MirBlockId, facts: &mut Vec<(ExecutionCondition, bool)>) {
        let terminator = self
            .unit
            .block(from)
            .unwrap_or_else(|| panic!("{from:?} belongs to its body"))
            .terminator()
            .kind();

        let mut targets = Vec::new();

        terminator.for_each_successor(|target| targets.push(target));

        if targets.iter().filter(|target| **target == to).count() != 1 {
            return;
        }

        let at = BodyLocation::Terminator(from);

        match terminator {
            MirTerminatorKind::Branch { condition, then_edge, .. } => {
                facts.push((self.terms.operand_at(at, condition), then_edge.target() == to));
            }
            MirTerminatorKind::PatternBranch { subject, predicate, matched, .. } => {
                let subject = self.terms.operand_at(at, subject);

                let test = match predicate {
                    MirPatternPredicate::Literal(value) => {
                        ExecutionCondition::operation(BoundOperator::Equal, vec![subject, self.literal(*value)])
                    }
                    MirPatternPredicate::ActiveUnionVariant(variant) => {
                        ExecutionCondition::new(ExecutionConditionKind::VariantTest(*variant, Arc::new(subject)))
                    }
                    _ => return,
                };

                facts.push((test, matched.target() == to));
            }
            MirTerminatorKind::Switch { discriminant, cases, otherwise } => {
                let discriminant = self.terms.operand_at(at, discriminant);

                let equals = |case: &MirSwitchCase| {
                    ExecutionCondition::operation(
                        BoundOperator::Equal,
                        vec![discriminant.clone(), self.literal(case.value())],
                    )
                };

                if otherwise.target() == to {
                    facts.extend(cases.iter().map(|case| (equals(case), false)));
                } else if let Some(case) = cases.iter().find(|case| case.edge().target() == to) {
                    facts.push((equals(case), true));
                }
            }
            _ => {}
        }
    }

    fn literal(&self, value: ConstantValueId) -> ExecutionCondition {
        ExecutionCondition::new(ExecutionConditionKind::Literal(
            self.constants.shared_constant_value_data(value),
        ))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use bray_bound_tree::BoundOperator;
    use bray_ir::{
        MirBinaryOperator, MirBlockId, MirEdge, MirOperand, MirStorageKind, MirSwitchCase, MirTerminatorKind,
    };
    use num_bigint::BigInt;

    use bray_symbols::{
        CallableContractClause, CallableContractClauseKind, ConstantBinaryOperation, ConstantTermData, PredicateDomain,
        PredicateSemanticSummary, SymbolOrdinal,
    };

    use super::Obligations;
    use crate::ExecutionCondition;
    use crate::body::dataflow::BodyLocation;
    use crate::body::facts::BodyFacts;
    use crate::body::terms::BodyTerms;
    use crate::body::test_support::{Body, RETURN, goto};
    use crate::execution_guarantees::{Range, ScalarType, ValueTypes};

    fn branch_on(condition: bray_ir::MirValueId, then: MirBlockId, otherwise: MirBlockId) -> MirTerminatorKind {
        MirTerminatorKind::Branch {
            condition: MirOperand::Value(condition),
            then_edge: MirEdge::new(then, []),
            else_edge: MirEdge::new(otherwise, []),
        }
    }

    #[test]
    fn a_branch_condition_holds_where_its_edge_dominates() {
        let mut body = Body::new();
        let parameter = body.storage(MirStorageKind::Parameter(0));

        let [entry, then, otherwise, join] = [body.block(), body.block(), body.block(), body.block()];

        let zero = body.constant(0);
        let read = MirOperand::Copy(parameter.clone());
        let positive = body.binary(entry, MirBinaryOperator::GreaterThan, read.clone(), zero.clone());

        body.end(entry, branch_on(positive, then, otherwise));
        body.end(then, goto(join));
        body.end(otherwise, goto(join));
        body.end(join, RETURN);

        let ty = body.ty;

        let (unit, constants) = body.finish_with_constants(entry);

        let facts = BodyFacts::new(&unit);
        let terms = BodyTerms::new(&unit, &facts, &constants);

        let types = ValueTypes {
            scalars: [(ty, ScalarType::Integer(Range::new(BigInt::ZERO, BigInt::from(1023))))].into(),
            ..ValueTypes::default()
        };

        let obligations = Obligations::new(&unit, &facts, &terms, &constants, &|_| Arc::new([]), Arc::new(types));
        let value = terms.operand_at(BodyLocation::Terminator(entry), &read);
        let zero = terms.operand_at(BodyLocation::Terminator(entry), &zero);
        let nonzero = ExecutionCondition::operation(BoundOperator::NotEqual, vec![value.clone(), zero.clone()]);
        let positive = ExecutionCondition::operation(BoundOperator::Greater, vec![value, zero]);

        let decide = |block, goal| {
            obligations
                .decide(BodyLocation::Terminator(block), goal)
                .expect("test conditions decode")
        };

        assert_eq!(decide(then, &nonzero), Some(true));

        assert_eq!(decide(otherwise, &positive), Some(false));

        assert_eq!(decide(otherwise, &nonzero), Some(false));

        assert_eq!(decide(join, &nonzero), None);
    }

    #[test]
    fn a_switch_case_equals_its_value_and_the_otherwise_edge_equals_none() {
        let mut body = Body::new();
        let parameter = body.storage(MirStorageKind::Parameter(0));

        let [entry, three, other] = [body.block(), body.block(), body.block()];

        let constant = body.constant(3);

        let MirOperand::Constant { value, .. } = constant else {
            unreachable!("a test constant is a constant operand");
        };

        let read = MirOperand::Copy(parameter);

        body.end(
            entry,
            MirTerminatorKind::Switch {
                discriminant: read.clone(),
                cases: [MirSwitchCase::new(value, MirEdge::new(three, []))].into(),
                otherwise: MirEdge::new(other, []),
            },
        );

        body.end(three, RETURN);
        body.end(other, RETURN);

        let (unit, constants) = body.finish_with_constants(entry);

        let facts = BodyFacts::new(&unit);
        let terms = BodyTerms::new(&unit, &facts, &constants);

        let obligations = Obligations::new(
            &unit,
            &facts,
            &terms,
            &constants,
            &|_| Arc::new([]),
            Arc::new(ValueTypes::default()),
        );

        let is_three = ExecutionCondition::operation(
            BoundOperator::Equal,
            vec![
                terms.operand_at(BodyLocation::Terminator(entry), &read),
                terms.operand_at(BodyLocation::Terminator(entry), &constant),
            ],
        );

        assert_eq!(
            obligations
                .decide(BodyLocation::Terminator(three), &is_three)
                .expect("test conditions decode"),
            Some(true)
        );

        assert_eq!(
            obligations
                .decide(BodyLocation::Terminator(other), &is_three)
                .expect("test conditions decode"),
            Some(false)
        );
    }

    /// A callee with `requires(first > 0)` and `ensures(result == first)`.
    fn clauses(values: &bray_symbols::SemanticValueStore, zero: &MirOperand) -> Arc<[CallableContractClause]> {
        let MirOperand::Constant { value, .. } = zero else {
            unreachable!("a test constant is a constant operand");
        };

        let term = |data| values.intern_constant_term(data).expect("test term interns");
        let first = term(ConstantTermData::CallableArgument(SymbolOrdinal::new(0)));
        let result = term(ConstantTermData::CallableArgument(SymbolOrdinal::new(1)));
        let zero = term(ConstantTermData::Value(*value));
        let dependency = values.empty_dependency_contract_template().expect("test contract interns");

        let clause = |ordinal, kind, operation, left, right| {
            let condition = term(ConstantTermData::Binary { operation, left, right });

            CallableContractClause::new(
                SymbolOrdinal::new(ordinal),
                kind,
                PredicateSemanticSummary::new(dependency).with_condition(Some(condition), PredicateDomain::Value),
            )
        };

        Arc::new([
            clause(
                0,
                CallableContractClauseKind::Requires,
                ConstantBinaryOperation::Greater,
                first,
                zero,
            ),
            clause(
                1,
                CallableContractClauseKind::Ensures,
                ConstantBinaryOperation::Equal,
                result,
                first,
            ),
        ])
    }

    #[test]
    fn a_call_requires_its_precondition_and_establishes_its_postcondition() {
        for guarded in [true, false] {
            let mut body = Body::new();
            let parameter = body.storage(MirStorageKind::Parameter(0));

            let [entry, then, otherwise] = [body.block(), body.block(), body.block()];

            let zero = body.constant(0);
            let read = MirOperand::Copy(parameter);
            let positive = body.binary(entry, MirBinaryOperator::GreaterThan, read.clone(), zero.clone());

            let calling = if guarded {
                then
            } else {
                entry
            };

            if guarded {
                body.end(entry, branch_on(positive, then, otherwise));
            }

            let result = body.call(calling, [read.clone()]);

            body.end(calling, RETURN);
            body.end(otherwise, RETURN);

            if !guarded {
                // The branch blocks stay unreachable.
                body.end(then, RETURN);
            }

            let (unit, constants) = body.finish_with_constants(entry);

            let clauses = clauses(&constants, &zero);
            let call_clauses = |_: &bray_ir::MirCall| Arc::clone(&clauses);
            let facts = BodyFacts::new(&unit);
            let terms = BodyTerms::new(&unit, &facts, &constants);

            let obligations = Obligations::new(
                &unit,
                &facts,
                &terms,
                &constants,
                &call_clauses,
                Arc::new(ValueTypes::default()),
            );

            let call = unit
                .block(calling)
                .expect("calling block exists")
                .operations()
                .last()
                .copied()
                .expect("the call");

            let value = terms.operand_at(BodyLocation::Operation(call), &read);
            let zero = terms.operand_at(BodyLocation::Operation(call), &zero);
            let positive = ExecutionCondition::operation(BoundOperator::Greater, vec![value.clone(), zero]);
            let requirements = obligations.call_requirements(call).expect("test clauses decode");

            assert_eq!(requirements, [(SymbolOrdinal::new(0), positive.clone())]);

            let before = obligations
                .decide(BodyLocation::Operation(call), &positive)
                .expect("test clauses decode");

            assert_eq!(before, guarded.then_some(true));

            let returned = ExecutionCondition::operation(BoundOperator::Equal, vec![terms.value(result), value]);

            let after = |goal| {
                obligations
                    .decide(BodyLocation::Terminator(calling), goal)
                    .expect("test clauses decode")
            };

            assert_eq!((after(&positive), after(&returned)), (Some(true), Some(true)));
        }
    }
}
