use std::collections::BTreeMap;
use std::sync::Arc;

use bray_bound_tree::BoundOperator;
use bray_ir::{
    MirBlock, MirBlockId, MirCall, MirCallArgument, MirCallReportEdge, MirOperand, MirOperationId, MirOperationKind,
    MirPatternPredicate, MirPlace, MirStorageKind, MirSwitchCase, MirTerminatorKind, MirUnit,
};
use bray_symbols::{
    AvailableCompilerKnownSymbols, CallableContractClause, CallableContractClauseKind, CallableExecutionContract,
    ConstantTermData, ConstantValueData, ConstantValueKind, ExecutionProperty, PredicateDomain,
    PredicateSemanticSummary, SemanticValueStore, SemanticValueStoreError, SymbolOrdinal, UnionVariantSymbolId,
};

use super::dataflow::BodyLocation;
use super::facts::BodyFacts;
use super::terms::{BodyTerms, constant_term};
use super::types::value_types;
use crate::execution_guarantees::{FactGroups, Facts, ValueTypes, decode_condition};
use crate::{ExecutionCondition, ExecutionConditionKind};

/// The contract clauses that the declarations of a body and of its callees state.
#[derive(Clone, Copy)]
pub struct BodyClauses<'body> {
    /// The clauses of the body's own declaration. Its `requires` hold when the body starts.
    pub body: &'body [CallableContractClause],
    /// The number of inputs the body's declaration takes, counting a receiver.
    pub inputs: usize,
    /// The clauses of a call's callee.
    pub callee: &'body dyn Fn(&MirCall) -> Arc<[CallableContractClause]>,
}

/// What a finalizer's declaration promises about its result.
#[derive(Clone, Debug)]
pub struct FinalizerPromise {
    /// The declared execution contract, over the finalized value.
    pub contract: Arc<CallableExecutionContract>,
    /// The variant of a successful `Result`. `None` means that the finalizer returns `unit`.
    pub success: Option<UnionVariantSymbolId>,
}

/// Decides obligations of one body from the conditions on the paths that reach them.
///
/// An obligation slices its facts from the MIR on demand. Each branch edge that every path to it takes says that the
/// branch condition held or failed. Each call that every path to it starts says that the callee's `requires` held, and
/// one that every path to it completes says that its `ensures` held. Terms name values by definitions that dominate
/// their uses, so such a fact still holds where the obligation is. The same goes for the body's own `requires`, which
/// name what its parameters held when it started.
pub struct Obligations<'body> {
    unit: &'body MirUnit,
    facts: &'body BodyFacts,
    terms: &'body BodyTerms<'body>,
    constants: &'body SemanticValueStore,
    clauses: BodyClauses<'body>,
    groups: FactGroups,
}

impl<'body> Obligations<'body> {
    /// Prepares the obligations of one body. Without `with_symbols`, its proofs know nothing about a value's type.
    pub fn new(
        unit: &'body MirUnit,
        facts: &'body BodyFacts,
        terms: &'body BodyTerms<'body>,
        constants: &'body SemanticValueStore,
        clauses: BodyClauses<'body>,
    ) -> Self {
        Self {
            unit,
            facts,
            terms,
            constants,
            clauses,
            groups: FactGroups::new(Arc::new(ValueTypes::default())),
        }
    }

    /// Lets proofs use what the types of the body's values say, such as the integers that a type contains.
    #[must_use]
    pub fn with_symbols(self, symbols: &AvailableCompilerKnownSymbols) -> Self {
        let types = value_types(self.unit, self.constants, symbols);

        self.with_types(types)
    }

    /// Lets proofs use these types of the body's values.
    fn with_types(mut self, types: ValueTypes) -> Self {
        self.groups = FactGroups::new(Arc::new(types));

        self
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

            self.call_facts(*operation, self.completes(current, *operation, None), &mut facts)?;
        }

        while let Some(dominator) = self.facts.immediate_dominator(current) {
            // Only an edge that every path to `current` takes says something there.
            if self.facts.predecessors(current) == [dominator] {
                self.edge_facts(dominator, current, &mut facts);
            }

            for operation in self.block(dominator).operations() {
                self.call_facts(*operation, self.completes(dominator, *operation, Some(current)), &mut facts)?;
            }

            current = dominator;
        }

        self.entry_facts(&mut facts)?;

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

    /// Returns whether a union is known to hold a variant where a location reaches into its payload.
    pub(super) fn holds_variant(
        &self,
        location: BodyLocation,
        union: &MirPlace,
        variant: UnionVariantSymbolId,
    ) -> Result<bool, SemanticValueStoreError> {
        let held = self.terms.operand_at(location, &MirOperand::Copy(union.clone()));

        Ok(self.decide(location, &held.matches_variant(variant))? == Some(true))
    }

    /// Decides the asserted checks of the body. A check without a result here stays for run time.
    pub fn decided_checks(&self) -> Result<BTreeMap<MirBlockId, bool>, SemanticValueStoreError> {
        let mut decided = BTreeMap::new();

        for block in self.unit.asserted_checks() {
            // Nothing holds in a block that control never reaches.
            if self.facts.position(*block).is_none() {
                continue;
            }

            let MirTerminatorKind::Branch { condition, .. } = self.block(*block).terminator().kind() else {
                panic!("the asserted check of {block:?} is a branch");
            };

            let location = BodyLocation::Terminator(*block);

            if let Some(holds) = self.decide(location, &self.terms.operand_at(location, condition))? {
                decided.insert(*block, holds);
            }
        }

        Ok(decided)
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

    /// Adds what held when the body started: its own `requires`, whether the caller proved them or they were asserted.
    fn entry_facts(&self, facts: &mut Vec<(ExecutionCondition, bool)>) -> Result<(), SemanticValueStoreError> {
        let requires = self
            .clauses
            .body
            .iter()
            .filter(|clause| clause.kind() == CallableContractClauseKind::Requires)
            .collect::<Vec<_>>();

        if requires.is_empty() {
            return Ok(());
        }

        // A body has no storage for a parameter it never uses.
        let mut inputs = vec![ExecutionCondition::unknown(); self.clauses.inputs];

        for (storage, data) in self.unit.storages_with_ids() {
            let (MirStorageKind::Parameter(position) | MirStorageKind::BorrowedParameter(position)) = data.kind()
            else {
                continue;
            };

            let input = usize::try_from(*position)
                .ok()
                .and_then(|position| inputs.get_mut(position))
                .unwrap_or_else(|| panic!("parameter {position} of {:?} is an input it declares", self.unit.key()));

            let place = MirPlace::new(storage, [], data.ty());

            *input = self.terms.operand_at_entry(&MirOperand::Copy(place));
        }

        for clause in requires {
            if let Some((_, condition)) = self.value_clause(clause, &inputs)? {
                facts.push((condition, true));
            }
        }

        Ok(())
    }

    /// Whether an operation of a block completes on every path that leaves the block for `next`, the next block that all
    /// those paths share. `None` asks about the end of the block itself. Only the last operation can be a call whose
    /// failure the terminator still has to check.
    fn completes(&self, block: MirBlockId, operation: MirOperationId, next: Option<MirBlockId>) -> bool {
        let data = self.block(block);

        let MirTerminatorKind::CheckCallOutcome { completed, reported, panicked, cancelled, .. } =
            data.terminator().kind()
        else {
            return true;
        };

        if data.operations().last() != Some(&operation) {
            return true;
        }

        let Some(next) = next else {
            return false;
        };

        // A call that leaves a report has completed too, and its path joins the plain completion later.
        let completions =
            || std::iter::once(completed.target()).chain(reported.as_deref().map(MirCallReportEdge::target));

        let completes = |predecessor: &MirBlockId| {
            if *predecessor == block {
                return completions().any(|target| target == next)
                    && ![panicked.target(), cancelled.target()].contains(&next);
            }

            completions().any(|target| {
                (target == next || self.facts.predecessors(target) == [block])
                    && self.facts.dominates(target, *predecessor)
            })
        };

        self.facts.predecessors(next).iter().all(completes)
    }

    /// Adds what a call says: its callee's `requires` held, whether proven or asserted, and once the call has completed,
    /// so do its `ensures`.
    fn call_facts(
        &self,
        operation: MirOperationId,
        completed: bool,
        facts: &mut Vec<(ExecutionCondition, bool)>,
    ) -> Result<(), SemanticValueStoreError> {
        self.call_clauses(operation, |clause, _, condition| {
            let holds = match clause.kind() {
                CallableContractClauseKind::Requires => true,
                CallableContractClauseKind::Ensures => completed,
                CallableContractClauseKind::Static => false,
            };

            if holds {
                facts.push((condition, true));
            }
        })
    }

    /// Visits the value clauses of a call's callee, with each argument's term in place of the callee's parameter and
    /// the call's result in place of `result`. A `requires` speaks of what the arguments hold when the call starts, and
    /// an `ensures` of what they hold when it completes. Trusted and execution clauses need evidence that later steps
    /// add.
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

        let clauses = (self.clauses.callee)(call);

        if clauses.is_empty() {
            return Ok(());
        }

        let mut arguments = call.arguments().iter().collect::<Vec<_>>();

        // The callee's parameters count from the receiver, then in declaration order.
        arguments.sort_by_key(|argument| match argument {
            MirCallArgument::Receiver { .. } => None,
            MirCallArgument::Explicit { ordinal, .. } => Some(*ordinal),
        });

        let (before, mut after): (Vec<_>, Vec<_>) = arguments
            .into_iter()
            .map(|argument| self.terms.argument(operation, argument.value()))
            .unzip();

        after.push(match data.result() {
            Some(result) => self.terms.value(result),
            None => ExecutionCondition::unknown(),
        });

        for clause in clauses.iter() {
            let inputs = match clause.kind() {
                CallableContractClauseKind::Ensures => &after,
                _ => &before,
            };

            if let Some((predicate, condition)) = self.value_clause(clause, inputs)? {
                visit(*clause, predicate, condition);
            }
        }

        Ok(())
    }

    /// Returns the condition of a clause about values, with the inputs' terms in place of the parameters.
    fn value_clause(
        &self,
        clause: &CallableContractClause,
        inputs: &[ExecutionCondition],
    ) -> Result<Option<(PredicateSemanticSummary, ExecutionCondition)>, SemanticValueStoreError> {
        let Some(predicate) = clause.predicate() else {
            return Ok(None);
        };

        match predicate.condition() {
            Some(condition) if predicate.domain() == PredicateDomain::Value => {
                Ok(Some((predicate, decode_condition(self.constants, condition, inputs)?)))
            }
            _ => Ok(None),
        }
    }

    /// Whether a finalizer's graceful step for `owner` is complete at `location`, so cleanup there skips it. Some
    /// declared domain of the finalizer must promise `pure` and `total`, its entry must hold for the owner there, and
    /// its postconditions must give a successful result.
    pub fn finalizer_completes(
        &self,
        location: BodyLocation,
        owner: &MirPlace,
        promise: &FinalizerPromise,
    ) -> Result<bool, SemanticValueStoreError> {
        let receiver = [self.terms.operand_at(location, &MirOperand::Copy(owner.clone()))];

        let succeeded = promise.success.map(|variant| {
            ExecutionCondition::new(ExecutionConditionKind::VariantTest(
                variant,
                Arc::new(ExecutionCondition::result()),
            ))
        });

        let facts = self.path_facts(location)?;
        let facts = Facts::new(facts.iter());

        for domain in promise.contract.domains.iter() {
            if ![ExecutionProperty::Pure, ExecutionProperty::Total]
                .iter()
                .all(|property| domain.properties.contains(property))
            {
                continue;
            }

            if let Some(succeeded) = &succeeded {
                let postconditions = domain
                    .postconditions
                    .iter()
                    .map(|(_, term)| Ok((decode_condition(self.constants, *term, &receiver)?, true)))
                    .collect::<Result<Vec<_>, SemanticValueStoreError>>()?;

                if Facts::new(postconditions.iter()).decide(succeeded, &self.groups) != Some(true) {
                    continue;
                }
            }

            let mut entry = domain
                .entry
                .iter()
                .map(|term| decode_condition(self.constants, *term, &receiver));

            if entry.try_fold(true, |holds, condition| {
                Ok::<_, SemanticValueStoreError>(holds && facts.decide(&condition?, &self.groups) == Some(true))
            })? {
                return Ok(true);
            }
        }

        Ok(false)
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
                let Some(test) = self.pattern_test(at, subject, *predicate) else {
                    return;
                };

                facts.push((test, matched.target() == to));
            }
            MirTerminatorKind::Switch { discriminant, cases, otherwise } => {
                let discriminant = self.terms.operand_at(at, discriminant);

                let equals = |case: &MirSwitchCase| {
                    ExecutionCondition::operation(
                        BoundOperator::Equal,
                        vec![
                            discriminant.clone(),
                            constant_term(self.constants, case.value()),
                        ],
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

    /// Returns the condition a pattern test of `subject` checks. Shape tests say nothing a proof reads.
    fn pattern_test(
        &self,
        at: BodyLocation,
        subject: &MirOperand,
        predicate: MirPatternPredicate,
    ) -> Option<ExecutionCondition> {
        let term = self.terms.operand_at(at, subject);

        let (operator, expected) = match predicate {
            MirPatternPredicate::ActiveUnionVariant(variant) => {
                return Some(term.matches_variant(variant));
            }
            MirPatternPredicate::Literal(value) => (BoundOperator::Equal, constant_term(self.constants, value)),
            MirPatternPredicate::Constant(constant) => {
                let ConstantTermData::Value(value) = self.constants.constant_term_data(constant) else {
                    return None;
                };

                (BoundOperator::Equal, constant_term(self.constants, *value))
            }
            MirPatternPredicate::NullableAbsent | MirPatternPredicate::NullablePresent => {
                let ty = self.unit.operand_type(subject).expect("a pattern subject has a type");

                let absent =
                    ConstantValueData::new(self.constants.unborrowed_type(ty), ConstantValueKind::NullableAbsent);

                let operator = if predicate == MirPatternPredicate::NullablePresent {
                    BoundOperator::NotEqual
                } else {
                    BoundOperator::Equal
                };

                (
                    operator,
                    ExecutionCondition::new(ExecutionConditionKind::Literal(Arc::new(absent))),
                )
            }
            MirPatternPredicate::ProductShape(_)
            | MirPatternPredicate::TupleShape(_)
            | MirPatternPredicate::ArrayShape(_)
            | MirPatternPredicate::OwnedTarget => return None,
        };

        Some(ExecutionCondition::operation(operator, vec![term, expected]))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use bray_bound_tree::BoundOperator;
    use bray_ir::{
        MirBinaryOperator, MirBlockId, MirCallReportEdge, MirEdge, MirOperand, MirStorageKind, MirSwitchCase,
        MirTerminatorKind,
    };
    use num_bigint::BigInt;

    use bray_ir::MirPatternPredicate;
    use bray_symbols::{
        BorrowKind, CallableContractClause, CallableContractClauseKind, CallableExecutionContract,
        CallableExecutionDomain, ConstantBinaryOperation, ConstantTermData, ConstantTermId, ConstantValueData,
        ConstantValueKind, ExecutionProperty, PredicateDomain, PredicateSemanticSummary, SymbolId, SymbolOrdinal,
        UnionVariantSymbolId,
    };

    use super::{BodyClauses, FinalizerPromise, Obligations};
    use crate::ExecutionCondition;
    use crate::body::dataflow::BodyLocation;
    use crate::body::facts::BodyFacts;
    use crate::body::loans::BodyLoans;
    use crate::body::terms::{BodyTerms, PredicateCondition};
    use crate::body::test_support::{Body, NO_CLAUSES, NO_CONDITIONS, RETURN, goto, rules};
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
        let loans = BodyLoans::new(&unit, &facts, &constants, rules(&|_| false));
        let terms = BodyTerms::new(&unit, &facts, &constants, &loans, NO_CONDITIONS);

        let types = ValueTypes {
            scalars: [(ty, ScalarType::Integer(Range::new(BigInt::ZERO, BigInt::from(1023))))].into(),
            ..ValueTypes::default()
        };

        let obligations = Obligations::new(&unit, &facts, &terms, &constants, NO_CLAUSES).with_types(types);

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
        let loans = BodyLoans::new(&unit, &facts, &constants, rules(&|_| false));
        let terms = BodyTerms::new(&unit, &facts, &constants, &loans, NO_CONDITIONS);

        let obligations = Obligations::new(&unit, &facts, &terms, &constants, NO_CLAUSES);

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

    #[test]
    fn a_presence_test_says_whether_the_subject_is_absent() {
        let mut body = Body::new();
        let parameter = body.storage(MirStorageKind::Parameter(0));

        let [entry, present, absent] = [body.block(), body.block(), body.block()];

        let read = MirOperand::Copy(parameter);

        body.end(
            entry,
            MirTerminatorKind::PatternBranch {
                subject: read.clone(),
                predicate: MirPatternPredicate::NullablePresent,
                matched: MirEdge::new(present, []),
                unmatched: MirEdge::new(absent, []),
            },
        );

        body.end(present, RETURN);
        body.end(absent, RETURN);

        let (unit, constants) = body.finish_with_constants(entry);

        let facts = BodyFacts::new(&unit);
        let loans = BodyLoans::new(&unit, &facts, &constants, rules(&|_| false));
        let terms = BodyTerms::new(&unit, &facts, &constants, &loans, NO_CONDITIONS);

        let obligations = Obligations::new(&unit, &facts, &terms, &constants, NO_CLAUSES);

        let ty = constants.unborrowed_type(unit.operand_type(&read).expect("a parameter has a type"));
        let none = ConstantValueData::new(ty, ConstantValueKind::NullableAbsent);

        let is_absent = ExecutionCondition::operation(
            BoundOperator::Equal,
            vec![
                terms.operand_at(BodyLocation::Terminator(entry), &read),
                ExecutionCondition::new(crate::ExecutionConditionKind::Literal(Arc::new(none))),
            ],
        );

        let decide = |block| {
            obligations
                .decide(BodyLocation::Terminator(block), &is_absent)
                .expect("test conditions decode")
        };

        assert_eq!((decide(present), decide(absent)), (Some(false), Some(true)));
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
    fn a_body_starts_with_its_own_requirement_until_the_parameter_changes() {
        // The requirement names the first parameter. The body also declares one that it never uses.
        let mut body = Body::new();
        let parameter = body.storage(MirStorageKind::Parameter(0));
        let other = body.storage(MirStorageKind::Local);
        let entry = body.block();
        let zero = body.constant(0);
        let read = MirOperand::Copy(parameter.clone());

        body.store(entry, &other, zero.clone());

        let change = body.call(entry, []);

        body.store(entry, &parameter, MirOperand::Value(change));
        body.end(entry, RETURN);

        let (unit, constants) = body.finish_with_constants(entry);

        let clauses = clauses(&constants, &zero);
        let facts = BodyFacts::new(&unit);
        let loans = BodyLoans::new(&unit, &facts, &constants, rules(&|_| false));
        let terms = BodyTerms::new(&unit, &facts, &constants, &loans, NO_CONDITIONS);
        let own = BodyClauses { body: &clauses, inputs: 2, ..NO_CLAUSES };
        let obligations = Obligations::new(&unit, &facts, &terms, &constants, own);

        let first = unit.block(entry).expect("the entry block exists").operations()[0];

        let positive = |at| {
            let goal = ExecutionCondition::operation(
                BoundOperator::Greater,
                vec![terms.operand_at(at, &read), terms.operand_at(at, &zero)],
            );

            obligations.decide(at, &goal).expect("test conditions decode")
        };

        assert_eq!(positive(BodyLocation::Operation(first)), Some(true));
        assert_eq!(positive(BodyLocation::Terminator(entry)), None);
    }

    #[test]
    fn an_asserted_check_is_proven_until_what_it_observes_may_have_changed() {
        // The body requires `first > 0` and asserts it three times: at the start, after a call that can't reach the
        // parameter, and after a call that may write to it.
        let mut body = Body::new();
        let parameter = body.storage(MirStorageKind::Parameter(0));

        let [entry, second, third, done, failed] = std::array::from_fn(|_| body.block());

        let zero = body.constant(0);

        let assert_positive = |body: &mut Body, block, next| {
            let observed = body.borrow(block, BorrowKind::Shared, &parameter);
            let holds = body.predicate(block, [MirOperand::Value(observed)]);

            body.end(block, branch_on(holds, next, failed));
            body.builder.mark_asserted_check(block);
        };

        assert_positive(&mut body, entry, second);

        body.call(second, []);

        assert_positive(&mut body, second, third);

        let written = body.borrow(third, BorrowKind::Mutable, &parameter);

        // Only the last block borrows the parameter for a call that can write to it.
        body.call(third, [MirOperand::Value(written)]);

        assert_positive(&mut body, third, done);

        body.end(done, RETURN);
        body.end(failed, RETURN);

        let (unit, constants) = body.finish_with_constants(entry);

        let clauses = clauses(&constants, &zero);

        let positive = clauses[0]
            .predicate()
            .and_then(|predicate| predicate.condition())
            .expect("the requirement has a condition");

        let conditions = |_: &_| {
            Some(PredicateCondition {
                condition: positive,
                inputs: [Some(0), None].into(),
            })
        };

        let facts = BodyFacts::new(&unit);
        let loans = BodyLoans::new(&unit, &facts, &constants, rules(&|_| true));
        let terms = BodyTerms::new(&unit, &facts, &constants, &loans, &conditions);
        let own = BodyClauses { body: &clauses, inputs: 1, ..NO_CLAUSES };

        let decided = Obligations::new(&unit, &facts, &terms, &constants, own)
            .decided_checks()
            .expect("test conditions decode");

        assert_eq!(decided.get(&entry), Some(&true));
        assert_eq!(decided.get(&third), None);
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
            let loans = BodyLoans::new(&unit, &facts, &constants, rules(&|_| false));
            let terms = BodyTerms::new(&unit, &facts, &constants, &loans, NO_CONDITIONS);

            let obligations = Obligations::new(
                &unit,
                &facts,
                &terms,
                &constants,
                BodyClauses { callee: &call_clauses, ..NO_CLAUSES },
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

    #[test]
    fn a_failed_call_establishes_no_postcondition() {
        let mut body = Body::new();
        let parameter = body.storage(MirStorageKind::Parameter(0));
        let report = body.storage(MirStorageKind::Local);

        let [entry, completed, reported, joined, panicked, cancelled] = std::array::from_fn(|_| body.block());

        let zero = body.constant(0);
        let read = MirOperand::Copy(parameter);
        let result = body.call(entry, [read.clone()]);

        body.end(
            entry,
            MirTerminatorKind::CheckCallOutcome {
                completed: MirEdge::new(completed, []),
                reported: Some(Box::new(MirCallReportEdge::new(MirEdge::new(reported, []), report.clone()))),
                panicked: MirCallReportEdge::new(MirEdge::new(panicked, []), report.clone()),
                cancelled: MirCallReportEdge::new(MirEdge::new(cancelled, []), report),
                returned_input: None,
            },
        );

        for block in [completed, reported] {
            body.end(block, MirTerminatorKind::Goto(MirEdge::new(joined, [])));
        }

        for block in [joined, panicked, cancelled] {
            body.end(block, RETURN);
        }

        let (unit, constants) = body.finish_with_constants(entry);

        let clauses = clauses(&constants, &zero);
        let callee = |_: &bray_ir::MirCall| Arc::clone(&clauses);
        let facts = BodyFacts::new(&unit);
        let loans = BodyLoans::new(&unit, &facts, &constants, rules(&|_| false));
        let terms = BodyTerms::new(&unit, &facts, &constants, &loans, NO_CONDITIONS);
        let clauses = BodyClauses { callee: &callee, ..NO_CLAUSES };
        let obligations = Obligations::new(&unit, &facts, &terms, &constants, clauses);

        let holds = |block, operator, left, right: &MirOperand| {
            let at = BodyLocation::Terminator(block);
            let goal = ExecutionCondition::operation(operator, vec![left, terms.operand_at(at, right)]);

            obligations.decide(at, &goal).expect("test clauses decode")
        };

        for (block, returned) in [
            (completed, Some(true)),
            (reported, Some(true)),
            (joined, Some(true)),
            (panicked, None),
            (cancelled, None),
            (entry, None),
        ] {
            assert_eq!(holds(block, BoundOperator::Equal, terms.value(result), &read), returned);

            // The requirement held when the call started, whatever came of it.
            let argument = terms.operand_at(BodyLocation::Terminator(block), &read);

            assert_eq!(holds(block, BoundOperator::Greater, argument, &zero), Some(true));
        }
    }

    #[test]
    fn a_postcondition_about_a_borrowed_place_speaks_of_what_the_call_leaves_there() {
        let mut body = Body::new();
        let parameter = body.storage(MirStorageKind::Parameter(0));
        let value = body.storage(MirStorageKind::Local);
        let entry = body.block();
        let zero = body.constant(0);

        body.store(entry, &value, MirOperand::Copy(parameter.clone()));

        let borrow = body.borrow(entry, BorrowKind::Mutable, &value);
        let result = body.call(entry, [MirOperand::Value(borrow)]);

        body.end(entry, RETURN);

        let (unit, constants) = body.finish_with_constants(entry);

        let clauses = clauses(&constants, &zero);
        let callee = |_: &bray_ir::MirCall| Arc::clone(&clauses);
        let facts = BodyFacts::new(&unit);
        let loans = BodyLoans::new(&unit, &facts, &constants, rules(&|_| true));
        let terms = BodyTerms::new(&unit, &facts, &constants, &loans, NO_CONDITIONS);
        let clauses = BodyClauses { callee: &callee, ..NO_CLAUSES };
        let obligations = Obligations::new(&unit, &facts, &terms, &constants, clauses);
        let at = BodyLocation::Terminator(entry);

        let returned = |place| {
            let held = terms.operand_at(at, &MirOperand::Copy(place));
            let goal = ExecutionCondition::operation(BoundOperator::Equal, vec![terms.value(result), held]);

            obligations.decide(at, &goal).expect("test clauses decode")
        };

        assert_eq!(returned(value), Some(true));
        assert_eq!(returned(parameter), None);
    }

    #[test]
    fn a_finalizer_completes_where_a_pure_total_domain_holds_and_succeeds() {
        let mut body = Body::new();
        let owner = body.storage(MirStorageKind::Parameter(0));

        let [entry, then, otherwise] = [body.block(), body.block(), body.block()];

        let zero = body.constant(0);

        let positive = body.binary(
            entry,
            MirBinaryOperator::GreaterThan,
            MirOperand::Copy(owner.clone()),
            zero.clone(),
        );

        body.end(entry, branch_on(positive, then, otherwise));
        body.end(then, RETURN);
        body.end(otherwise, RETURN);

        let (unit, constants) = body.finish_with_constants(entry);

        let facts = BodyFacts::new(&unit);
        let loans = BodyLoans::new(&unit, &facts, &constants, rules(&|_| false));
        let terms = BodyTerms::new(&unit, &facts, &constants, &loans, NO_CONDITIONS);

        let obligations = Obligations::new(&unit, &facts, &terms, &constants, NO_CLAUSES);

        let MirOperand::Constant { value: zero, .. } = zero else {
            unreachable!("a test constant is a constant operand");
        };

        let term = |data| constants.intern_constant_term(data).expect("test term interns");
        let receiver = term(ConstantTermData::CallableArgument(SymbolOrdinal::new(0)));
        let result = term(ConstantTermData::CallableArgument(SymbolOrdinal::new(1)));
        let zero = term(ConstantTermData::Value(zero));
        let ok = UnionVariantSymbolId::from_symbol_id(SymbolId::new(1));
        let succeeds = term(ConstantTermData::VariantTest { subject: result, variant: ok });

        // `when(self > 0) { executes(...) ensures(...) }`
        let contract =
            |properties: &[ExecutionProperty], postconditions: &[ConstantTermId]| CallableExecutionContract {
                domains: Arc::new([CallableExecutionDomain {
                    ordinal: SymbolOrdinal::new(0),
                    entry: Arc::new([term(ConstantTermData::Binary {
                        operation: ConstantBinaryOperation::Greater,
                        left: receiver,
                        right: zero,
                    })]),
                    properties: properties.into(),
                    postconditions: postconditions.iter().map(|term| (SymbolOrdinal::new(1), *term)).collect(),
                }]),
                evidence: Arc::new([]),
            };

        let completes = |block, contract: &CallableExecutionContract, success| {
            let promise = FinalizerPromise { contract: Arc::new(contract.clone()), success };

            obligations
                .finalizer_completes(BodyLocation::Terminator(block), &owner, &promise)
                .expect("test clauses decode")
        };

        let both = [ExecutionProperty::Pure, ExecutionProperty::Total];
        let returns_unit = contract(&both, &[]);

        assert_eq!(
            (completes(then, &returns_unit, None), completes(otherwise, &returns_unit, None)),
            (true, false)
        );

        // A `Result` finalizer must also say it succeeds, and a domain must promise both properties.
        assert!(!completes(then, &returns_unit, Some(ok)));
        assert!(completes(then, &contract(&both, &[succeeds]), Some(ok)));
        assert!(!completes(then, &contract(&[ExecutionProperty::Total], &[]), None));
    }
}
