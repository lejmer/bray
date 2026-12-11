use std::sync::Arc;

use bray_bound_tree::BoundOperator;
use bray_ir::{MirBlockId, MirPatternPredicate, MirSwitchCase, MirTerminatorKind, MirUnit};
use bray_symbols::{ConstantValueId, SemanticValueStore};

use super::dataflow::BodyLocation;
use super::facts::BodyFacts;
use super::terms::BodyTerms;
use crate::execution_guarantees::{FactGroups, Facts, ValueTypes};
use crate::{ExecutionCondition, ExecutionConditionKind};

/// Decides obligations of one body from the conditions on the paths that reach them.
///
/// An obligation slices its facts from the MIR on demand: each branch edge that every path to it takes says that the
/// branch condition held or failed. Terms name values by definitions that dominate their uses, so such a fact still
/// holds where the obligation is.
pub struct Obligations<'body> {
    unit: &'body MirUnit,
    facts: &'body BodyFacts,
    terms: &'body BodyTerms<'body>,
    constants: &'body SemanticValueStore,
    groups: FactGroups,
}

impl<'body> Obligations<'body> {
    /// Prepares the obligations of one body. `types` describes the values its terms mention.
    pub(crate) fn new(
        unit: &'body MirUnit,
        facts: &'body BodyFacts,
        terms: &'body BodyTerms<'body>,
        constants: &'body SemanticValueStore,
        types: Arc<ValueTypes>,
    ) -> Self {
        Self {
            unit,
            facts,
            terms,
            constants,
            groups: FactGroups::new(types),
        }
    }

    /// Returns the conditions that hold on every path to a block, and whether each holds or fails.
    pub fn path_facts(&self, block: MirBlockId) -> Vec<(ExecutionCondition, bool)> {
        let mut facts = Vec::new();
        let mut current = block;

        while let Some(dominator) = self.facts.immediate_dominator(current) {
            // Only an edge that every path to `current` takes says something there.
            if self.facts.predecessors(current) == [dominator] {
                self.edge_facts(dominator, current, &mut facts);
            }

            current = dominator;
        }

        facts
    }

    /// Decides a goal where it must hold. `None` means the facts neither prove nor refute it.
    pub fn decide(&self, location: BodyLocation, goal: &ExecutionCondition) -> Option<bool> {
        let facts = self.path_facts(self.facts.block(location));

        Facts::new(facts.iter()).decide(goal, &self.groups)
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

        let obligations = Obligations::new(&unit, &facts, &terms, &constants, Arc::new(types));
        let value = terms.operand_at(BodyLocation::Terminator(entry), &read);
        let zero = terms.operand_at(BodyLocation::Terminator(entry), &zero);
        let nonzero = ExecutionCondition::operation(BoundOperator::NotEqual, vec![value.clone(), zero.clone()]);
        let positive = ExecutionCondition::operation(BoundOperator::Greater, vec![value, zero]);
        let decide = |block, goal| obligations.decide(BodyLocation::Terminator(block), goal);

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
        let obligations = Obligations::new(&unit, &facts, &terms, &constants, Arc::new(ValueTypes::default()));

        let is_three = ExecutionCondition::operation(
            BoundOperator::Equal,
            vec![
                terms.operand_at(BodyLocation::Terminator(entry), &read),
                terms.operand_at(BodyLocation::Terminator(entry), &constant),
            ],
        );

        assert_eq!(obligations.decide(BodyLocation::Terminator(three), &is_three), Some(true));

        assert_eq!(obligations.decide(BodyLocation::Terminator(other), &is_three), Some(false));
    }
}
