//! How the sizes of inputs change from one call to the next.

use bray_bound_tree::BoundOperator;
use bray_ir::MirOperand;
use bray_symbols::{SemanticValueStoreError, TypeId};

use super::cycles::is_part;
use super::find::{BodyPremises, KnownFacts};
use super::operations::StartedCall;
use super::promises::compare;
use crate::ExecutionCondition;
use crate::body::accesses::source;
use crate::body::dataflow::BodyLocation;
use crate::body::promises::PromisedEffect;
use crate::body::recursion::{CallSizes, CalledWith, InputSize, RecursiveCall, SizeChange, SizeKind};
use crate::execution_guarantees::Facts;

impl BodyPremises<'_> {
    /// Returns how the sizes of the inputs change in some calls that can lead back to the body, without those calls that
    /// never happen while the body promises to be `total`.
    pub(in crate::body) fn call_sizes(
        &self,
        known: &KnownFacts,
        caller: usize,
        sizes: &[Vec<InputSize>],
        calls: &[RecursiveCall],
    ) -> Result<Vec<CallSizes>, SemanticValueStoreError> {
        let inputs = self.inputs.iter().map(|input| input.entry.clone()).collect::<Vec<_>>();
        let start = sizes[caller].iter().map(|size| self.sized(size, &inputs)).collect::<Vec<_>>();
        let mut found = Vec::new();

        for call in calls {
            let source = source(self.unit, call.location);
            let with = self.called_with(call);

            for promise in self.clauses.promises {
                if promise.effect != PromisedEffect::Total {
                    continue;
                }

                let mut facts = self.at(known, call.location);

                for condition in self.decoded(&promise.entry, &inputs)? {
                    self.held(&condition).for_each(|fact| self.add(&mut facts, &fact));
                }

                if facts.contradict(&self.groups) {
                    continue;
                }

                let mut sizes_at = CallSizes::unknown(caller, call.callee, source);

                sizes_at.changes = sizes[call.callee]
                    .iter()
                    .map(|size| {
                        let next = self.sized(size, &with);

                        sizes[caller]
                            .iter()
                            .zip(&start)
                            .map(|(before, start)| self.change(&mut facts, (size, &next), (before, start), &call.with))
                            .collect()
                    })
                    .collect();

                found.push(sizes_at);
            }
        }

        Ok(found)
    }

    /// Returns what the inputs of a called declaration hold when the call starts, as far as it's known.
    fn called_with(&self, call: &RecursiveCall) -> Vec<ExecutionCondition> {
        match &call.with {
            CalledWith::Operands => {
                let BodyLocation::Operation(id) = call.location else {
                    panic!("only an operation has operands for a call");
                };

                self.terms
                    .at(call.location, |terms| StartedCall::new(id, self.operation(id), terms).before())
            }
            CalledWith::Ended { place, .. } => {
                vec![self.terms.observed_at(call.location, &MirOperand::Copy(place.clone()))]
            }
            CalledWith::Anything => Vec::new(),
        }
    }

    /// Returns what a size measures, with the integer itself for an amount or a length.
    fn sized(&self, size: &InputSize, inputs: &[ExecutionCondition]) -> ExecutionCondition {
        let input = usize::try_from(size.input).ok().and_then(|position| inputs.get(position));

        let Some(input) = input else {
            return ExecutionCondition::unknown();
        };

        let value = size.parts.iter().fold(input.clone(), |value, part| value.project(*part));

        match size.kind {
            SizeKind::Length(ty) => self.length(&value, ty).unwrap_or_else(ExecutionCondition::unknown),
            SizeKind::Amount(_) | SizeKind::Contents => value,
        }
    }

    /// Returns the type of the integer that a size is.
    fn number_type(&self, kind: SizeKind) -> Option<TypeId> {
        match kind {
            SizeKind::Amount(ty) => Some(ty),
            SizeKind::Length(_) => self.length.map(|(_, returned)| returned.ty),
            SizeKind::Contents => None,
        }
    }

    /// Returns how a size of the called declaration compares to one of the caller.
    fn change(
        &self,
        facts: &mut Facts,
        (size, next): (&InputSize, &ExecutionCondition),
        (before, start): (&InputSize, &ExecutionCondition),
        with: &CalledWith,
    ) -> SizeChange {
        if next.contains_unknown() || start.contains_unknown() {
            return SizeChange::Unknown;
        }

        let inside = matches!(with, CalledWith::Ended { inside: true, .. });

        match (self.number_type(size.kind), self.number_type(before.kind)) {
            (None, None) => {
                // What ends inside of a value is a part of it.
                if is_part(next, start) || inside && next == start {
                    SizeChange::Smaller
                } else if next == start {
                    SizeChange::NotLarger
                } else {
                    SizeChange::Unknown
                }
            }
            (ty, other) if ty != other || inside => SizeChange::Unknown,
            _ => {
                let mut holds = |operator| self.prove(facts, &compare(operator, next.clone(), start.clone()));

                if holds(BoundOperator::Less) {
                    SizeChange::Smaller
                } else if holds(BoundOperator::LessEqual) {
                    SizeChange::NotLarger
                } else {
                    SizeChange::Unknown
                }
            }
        }
    }
}
