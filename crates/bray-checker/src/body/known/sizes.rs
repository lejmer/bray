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

            // What ends inside of a value is a part of it.
            let inside = matches!(call.with, CalledWith::Ended { inside: true, .. });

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
                            .map(|(before, start)| self.change(&mut facts, (size, &next), (before, start), inside))
                            .collect()
                    })
                    .collect();

                found.push(sizes_at);
            }
        }

        Ok(found)
    }

    /// Returns how the sizes of the inputs where the body returns compare to those where it started, at each of some
    /// returns. Each return counts as a call from the body to itself.
    ///
    /// After the sizes come the gaps `b - a` between two amounts of one type, in the order of [`gaps`]. A gap gets
    /// smaller where `a < b` held at the start, `a` grew, and `b` didn't.
    pub(in crate::body) fn returned_sizes(
        &self,
        known: &KnownFacts,
        sizes: &[InputSize],
        returns: &[BodyLocation],
    ) -> Vec<CallSizes> {
        let inputs = self.inputs.iter().map(|input| input.entry.clone()).collect::<Vec<_>>();
        let start = sizes.iter().map(|size| self.sized(size, &inputs)).collect::<Vec<_>>();

        returns
            .iter()
            .map(|location| {
                let mut facts = self.at(known, *location);

                let returned = self.terms.at(*location, |terms| {
                    self.inputs.iter().map(|input| input.completed(terms)).collect::<Vec<_>>()
                });

                let next = sizes.iter().map(|size| self.sized(size, &returned)).collect::<Vec<_>>();
                let gaps = gaps(sizes);
                let mut returned_sizes = CallSizes::unknown(0, 0, source(self.unit, *location));

                returned_sizes.changes = sizes
                    .iter()
                    .zip(&next)
                    .map(|(size, next)| {
                        let mut changes = sizes
                            .iter()
                            .zip(&start)
                            .map(|(before, start)| self.change(&mut facts, (size, next), (before, start), false))
                            .collect::<Vec<_>>();

                        changes.resize(sizes.len() + gaps.len(), SizeChange::Unknown);

                        changes
                    })
                    .collect();

                for (position, &(low, high)) in gaps.iter().enumerate() {
                    let mut changes = vec![SizeChange::Unknown; sizes.len() + gaps.len()];

                    changes[sizes.len() + position] =
                        self.gap_change(&mut facts, (&start[low], &next[low]), (&start[high], &next[high]));

                    returned_sizes.changes.push(changes);
                }

                returned_sizes
            })
            .collect()
    }

    /// Returns how the gap `high - low` changes from the start to the next values.
    fn gap_change(
        &self,
        facts: &mut Facts,
        (low, next_low): (&ExecutionCondition, &ExecutionCondition),
        (high, next_high): (&ExecutionCondition, &ExecutionCondition),
    ) -> SizeChange {
        if [low, next_low, high, next_high].iter().any(|term| term.contains_unknown()) {
            return SizeChange::Unknown;
        }

        let mut holds = |operator, left: &ExecutionCondition, right: &ExecutionCondition| {
            self.prove(facts, &compare(operator, left.clone(), right.clone()))
        };

        if !holds(BoundOperator::LessEqual, next_high, high) {
            SizeChange::Unknown
        } else if holds(BoundOperator::Less, low, next_low) && holds(BoundOperator::Less, low, high) {
            SizeChange::Smaller
        } else if holds(BoundOperator::LessEqual, low, next_low) {
            SizeChange::NotLarger
        } else {
            SizeChange::Unknown
        }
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
        inside: bool,
    ) -> SizeChange {
        if next.contains_unknown() || start.contains_unknown() {
            return SizeChange::Unknown;
        }

        match (self.number_type(size.kind), self.number_type(before.kind)) {
            (None, None) => {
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

/// Returns the pairs of positions of two amounts of one type, lower one first, whose gap can measure progress.
pub(in crate::body) fn gaps(sizes: &[InputSize]) -> Vec<(usize, usize)> {
    let amount = |size: &InputSize| match size.kind {
        SizeKind::Amount(ty) => Some(ty),
        SizeKind::Length(_) | SizeKind::Contents => None,
    };

    (0..sizes.len())
        .flat_map(|low| (0..sizes.len()).map(move |high| (low, high)))
        .filter(|&(low, high)| {
            low != high && amount(&sizes[low]).is_some() && amount(&sizes[low]) == amount(&sizes[high])
        })
        .collect()
}
