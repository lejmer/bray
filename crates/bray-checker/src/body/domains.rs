use std::collections::BTreeSet;
use std::sync::Arc;

use bray_bound_tree::BoundOperator;
use bray_ir::{MirBlockId, MirOperand, MirOperationId, MirPlace};
use bray_symbols::{ConstantTermId, ExecutionProperty, SemanticValueStoreError};

use super::dataflow::BodyLocation;
use super::obligations::{FinalizerPromise, Obligations};
use crate::execution_guarantees::{Facts, decode_condition};
use crate::{ExecutionCondition, ExecutionConditionKind};

/// What a finalizer promises when its graceful step has nothing to do.
const COMPLETE: [ExecutionProperty; 2] = [ExecutionProperty::Pure, ExecutionProperty::Total];

/// What is known about a finalizer that can't return an error for a value.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Settled {
    /// The finalizer has nothing to do, so it doesn't run.
    Complete,
    /// The finalizer runs and returns no error.
    Succeeds,
}

/// The `when(...)` domains of declarations, whose entry conditions decide whether they apply.
impl Obligations<'_> {
    /// Whether the body proves the entry conditions of a domain of the callable that `call` calls, when the conditions
    /// `assumed` hold at its own entry.
    pub fn meets_entry(
        &self,
        call: MirOperationId,
        entry: &Arc<[ConstantTermId]>,
        assumed: &[ConstantTermId],
    ) -> Result<bool, SemanticValueStoreError> {
        let location = BodyLocation::Operation(call);

        // Nothing holds in a block that control never reaches.
        if self.premises.facts.position(self.premises.facts.block(location)).is_none() {
            return Ok(false);
        }

        let alternatives = self.premises.terms.at(location, |terms| {
            self.premises.promised(location, std::slice::from_ref(entry), terms)
        })?;

        let mut known = if assumed.is_empty() {
            None
        } else {
            let assumed = self.own_entry(assumed)?;

            let Some(known) = self.premises.at_with_entry(self.known()?, location, &assumed) else {
                return Ok(true);
            };

            Some(known)
        };

        for condition in alternatives.iter().flatten() {
            let follows = known.as_mut().is_some_and(|known| self.premises.prove(known, condition));

            if !follows && !self.holds(location, condition)? {
                return Ok(false);
            }
        }

        Ok(true)
    }

    /// Returns conditions on the entry of the body in terms of its inputs.
    fn own_entry(&self, entry: &[ConstantTermId]) -> Result<Vec<ExecutionCondition>, SemanticValueStoreError> {
        let inputs = self.premises.inputs.iter().map(|input| input.entry.clone()).collect::<Vec<_>>();

        self.premises.decoded(entry, &inputs)
    }

    /// Returns the blocks that control never gets to when some conditions hold at the entry of the body.
    pub(super) fn unreached_from(
        &self,
        entry: &[ConstantTermId],
    ) -> Result<BTreeSet<MirBlockId>, SemanticValueStoreError> {
        let entry = self.own_entry(entry)?;
        let known = self.known()?;

        let is_unreached = |block: &MirBlockId| {
            let start = self
                .premises
                .block(*block)
                .operations()
                .first()
                .map_or(BodyLocation::Terminator(*block), |first| BodyLocation::Operation(*first));

            self.premises.at_with_entry(known, start, &entry).is_none()
        };

        Ok(self.premises.facts.order().iter().copied().filter(is_unreached).collect())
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
        let mut facts = self.facts_at(location)?;

        let settled = self.settling_domain(location, owner, promise, true, |condition| {
            Ok(self.premises.decide(&mut facts, condition) == Some(true))
        })?;

        Ok(settled.is_some())
    }

    /// Returns what is known about the finalizer of `owner` at `location`, when it can't return an error there. An owner
    /// inside a nullable or a union may also not be there.
    ///
    /// Where a value has to be settled, anything else is an error, so this also asks what holds on every path into a
    /// merge on the way.
    pub(super) fn finalizer_settles(
        &self,
        location: BodyLocation,
        owner: &MirPlace,
        promise: &FinalizerPromise,
    ) -> Result<Option<Settled>, SemanticValueStoreError> {
        let missing = self.missing(location, owner);

        self.settling_domain(location, owner, promise, false, |condition| {
            let goal = missing.iter().rev().fold(condition.clone(), |goal, missing| {
                ExecutionCondition::operation(BoundOperator::LogicalOr, vec![missing.clone(), goal])
            });

            let types = self.premises.groups.types();
            let counts = condition.observations().into_iter().any(|term| types.is_integer(term));

            self.holds_with(location, &goal, counts)
        })
    }

    /// Returns the most that a declared domain of a finalizer says about its step, among the domains that apply to
    /// `owner` at `location`, as `holds` decides their entries, and whose postconditions give a successful result. With
    /// `complete`, only the domains count in which the step has nothing to do.
    fn settling_domain(
        &self,
        location: BodyLocation,
        owner: &MirPlace,
        promise: &FinalizerPromise,
        complete: bool,
        mut holds: impl FnMut(&ExecutionCondition) -> Result<bool, SemanticValueStoreError>,
    ) -> Result<Option<Settled>, SemanticValueStoreError> {
        let receiver = [self.premises.terms.operand_at(location, &MirOperand::Copy(owner.clone()))];

        let succeeded = promise.success.map(|variant| {
            ExecutionCondition::new(ExecutionConditionKind::VariantTest(
                variant,
                Arc::new(ExecutionCondition::result()),
            ))
        });

        let mut settled = None;

        for domain in promise.contract.domains.iter() {
            let completes = COMPLETE.iter().all(|property| domain.properties.contains(property));

            if !completes && (complete || settled.is_some()) {
                continue;
            }

            let entry = domain
                .entry
                .iter()
                .map(|term| decode_condition(self.premises.constants, *term, &receiver))
                .collect::<Result<Vec<_>, SemanticValueStoreError>>()?;

            let mut applies = true;

            for (term, condition) in domain.entry.iter().zip(&entry) {
                applies = applies && (promise.requires.contains(term) || holds(condition)?);
            }

            if !applies {
                continue;
            }

            // The postconditions of the domain tell the result, together with its entry, which holds.
            if let Some(succeeded) = &succeeded {
                let postconditions = domain
                    .postconditions
                    .iter()
                    .map(|(_, term)| Ok((decode_condition(self.premises.constants, *term, &receiver)?, true)))
                    .collect::<Result<Vec<_>, SemanticValueStoreError>>()?;

                let mut known = Facts::new([]);

                for fact in postconditions.iter().chain(
                    entry
                        .iter()
                        .map(|condition| (condition.clone(), true))
                        .collect::<Vec<_>>()
                        .iter(),
                ) {
                    self.premises.add(&mut known, fact);
                }

                if self.premises.decide(&mut known, succeeded) != Some(true) {
                    continue;
                }
            }

            if completes {
                return Ok(Some(Settled::Complete));
            }

            settled = Some(Settled::Succeeds);
        }

        Ok(settled)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::sync::Arc;

    use bray_ir::{MirBinaryOperator, MirOperand, MirStorageKind};
    use bray_symbols::{
        AccessClauses, CallableExecutionContract, CallableExecutionDomain, ConstantBinaryOperation, ConstantTermData,
        ConstantTermId, ExecutionProperty, SymbolId, SymbolOrdinal, UnionVariantSymbolId,
    };

    use crate::body::dataflow::BodyLocation;
    use crate::body::facts::BodyFacts;
    use crate::body::loans::BodyLoans;
    use crate::body::obligations::{FinalizerPromise, Obligations};
    use crate::body::terms::BodyTerms;
    use crate::body::test_support::{Body, NO_CALLEES, NO_CLAUSES, NO_CONDITIONS, RETURN, branch_on, rules};
    use crate::body::types::BodyTypes;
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

        let obligations =
            Obligations::new(&unit, &facts, &terms, &constants, NO_CLAUSES, BodyTypes::default(), &NO_CALLEES);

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
                    clauses: AccessClauses::default(),
                }]),
                ..Default::default()
            };

        let completes = |block, contract: &CallableExecutionContract, success| {
            let promise = FinalizerPromise {
                contract: Arc::new(contract.clone()),
                success,
                requires: BTreeSet::new(),
                waits: false,
            };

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
