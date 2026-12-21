//! How the sizes of inputs change from one call to the next.

use bray_bound_tree::BoundOperator;
use bray_ir::MirOperand;
use bray_symbols::{SemanticValueStoreError, SizeChange};

use super::cycles::{CalculatedFrom, Distances, is_part};
use super::find::{BodyPremises, KnownFacts};
use super::operations::StartedCall;
use super::promises::compare;
use crate::ExecutionCondition;
use crate::body::accesses::source;
use crate::body::dataflow::BodyLocation;
use crate::body::promises::PromisedEffect;
use crate::body::recursion::{
    CallSizes, CalledWith, InputChanges, InputNumber, InputPart, InputSize, NumberValue, RecursiveCall,
};
use crate::body::terms::constant_term;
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
        let mut found = Vec::new();

        for call in calls {
            let mut compared = CallSizes::unknown(caller, call.callee, source(self.unit, call.location));

            if let CalledWith::Through { with, changes } = &call.with {
                let passed = changes.after(&self.contents_changes(call.location, with, &inputs));
                let happens = !self.facts_while_total(known, call.location, &inputs)?.is_empty();

                compared.changes = passed.of_sizes(&sizes[caller], &sizes[call.callee]);
                found.extend(happens.then_some(compared));

                continue;
            }

            let with = self.called_with(call.location, &call.with);
            let results = self.results_at(known, call.location);

            for mut facts in self.facts_while_total(known, call.location, &inputs)? {
                let passed = PassedInputs {
                    start: &inputs,
                    next: &with,
                    inside: call.with.is_inside(),
                    results: &results,
                };

                found.push(CallSizes {
                    changes: self.changes(&mut facts, &sizes[caller], &sizes[call.callee], passed),
                    ..compared.clone()
                });
            }
        }

        Ok(found)
    }

    /// Returns what holds at a location where each promise of the body to be `total` applies, without those promises that
    /// say that control never gets there.
    fn facts_while_total(
        &self,
        known: &KnownFacts,
        location: BodyLocation,
        inputs: &[ExecutionCondition],
    ) -> Result<Vec<Facts>, SemanticValueStoreError> {
        let mut found = Vec::new();

        for promise in self.clauses.promises {
            if promise.effect != PromisedEffect::Total {
                continue;
            }

            let mut facts = self.at(known, location);

            for condition in self.decoded(&promise.entry, inputs)? {
                self.held(&condition).for_each(|fact| self.add(&mut facts, &fact));
            }

            if !facts.contradict(&self.groups) {
                found.push(facts);
            }
        }

        Ok(found)
    }

    /// Returns how what the body passes on at some locations compares to what the body gets, or `None` for a location that
    /// control never gets to while the body promises to be `total`.
    pub(in crate::body) fn input_changes(
        &self,
        known: &KnownFacts,
        calls: &[(BodyLocation, CalledWith)],
    ) -> Result<Vec<Option<InputChanges>>, SemanticValueStoreError> {
        let inputs = self.inputs.iter().map(|input| input.entry.clone()).collect::<Vec<_>>();

        calls
            .iter()
            .map(|(location, with)| {
                let happens = !self.facts_while_total(known, *location, &inputs)?.is_empty();

                Ok(happens.then(|| self.contents_changes(*location, with, &inputs)))
            })
            .collect()
    }

    /// Returns how what each input of called code contains compares to what each input of the body contains.
    fn contents_changes(
        &self,
        location: BodyLocation,
        with: &CalledWith,
        inputs: &[ExecutionCondition],
    ) -> InputChanges {
        InputChanges(
            self.called_with(location, with)
                .iter()
                .map(|next| {
                    inputs
                        .iter()
                        .map(|start| contents_change(start, next, with.is_inside()))
                        .collect()
                })
                .collect(),
        )
    }

    /// Returns how the sizes of the inputs where the body returns compare to those where it started, at each of some
    /// returns. Each return counts as a call from the body to itself.
    pub(in crate::body) fn returned_sizes(
        &self,
        known: &KnownFacts,
        sizes: &[InputSize],
        returns: &[BodyLocation],
    ) -> Vec<CallSizes> {
        let inputs = self.inputs.iter().map(|input| input.entry.clone()).collect::<Vec<_>>();

        returns
            .iter()
            .map(|location| {
                let returned = self.terms.at(*location, |terms| {
                    self.inputs.iter().map(|input| input.completed(terms)).collect::<Vec<_>>()
                });

                let results = self.results_at(known, *location);
                let mut facts = self.at(known, *location);
                let mut compared = CallSizes::unknown(0, 0, source(self.unit, *location));

                let passed = PassedInputs {
                    start: &inputs,
                    next: &returned,
                    inside: false,
                    results: &results,
                };

                compared.changes = self.changes(&mut facts, sizes, sizes, passed);

                compared
            })
            .collect()
    }

    /// Returns what the inputs of called code hold when the call starts, as far as it's known.
    fn called_with(&self, location: BodyLocation, with: &CalledWith) -> Vec<ExecutionCondition> {
        match with {
            CalledWith::Operands { .. } => {
                let BodyLocation::Operation(id) = location else {
                    panic!("only an operation has operands for a call");
                };

                self.terms
                    .at(location, |terms| StartedCall::new(id, self.operation(id), terms).before())
            }
            CalledWith::Ended { place, .. } => {
                vec![self.terms.observed_at(location, &MirOperand::Copy(place.clone()))]
            }
            CalledWith::Through { .. } | CalledWith::Anything => Vec::new(),
        }
    }

    /// Returns what the names known before a location were calculated from.
    fn results_at(&self, known: &KnownFacts, location: BodyLocation) -> CalculatedFrom {
        let mut results = CalculatedFrom::default();

        self.visit_facts_at(&known.blocks, location, &mut |fact| results.add(fact));

        results
    }

    /// Returns, for each size of a called declaration, how it compares to each size of the caller.
    fn changes(
        &self,
        facts: &mut Facts,
        caller: &[InputSize],
        callee: &[InputSize],
        passed: PassedInputs<'_>,
    ) -> Vec<Vec<SizeChange>> {
        callee
            .iter()
            .map(|size| caller.iter().map(|before| self.change(facts, before, size, passed)).collect())
            .collect()
    }

    /// Returns how a size of the called declaration compares to one of the caller.
    fn change(
        &self,
        facts: &mut Facts,
        before: &InputSize,
        size: &InputSize,
        PassedInputs { start, next, inside, results }: PassedInputs<'_>,
    ) -> SizeChange {
        match (before, size) {
            (InputSize::Contents(before), InputSize::Contents(size)) => {
                match (input(start, *before), input(next, *size)) {
                    (Some(start), Some(next)) => contents_change(start, next, inside),
                    _ => SizeChange::Unknown,
                }
            }
            (InputSize::Amount(before), InputSize::Amount(size))
                if !inside && before.representation == size.representation =>
            {
                let ends = [self.number(before, start), self.number(size, next)];

                let [Some(start), Some(next)] = ends else {
                    return SizeChange::Unknown;
                };

                self.ordered(facts, |operator| vec![vec![compare(operator, next.clone(), start.clone())]])
            }
            (InputSize::Distance { from, to }, InputSize::Distance { from: next_from, to: next_to })
                if !inside && from.representation == next_from.representation =>
            {
                let ends = [
                    self.number(from, start),
                    self.number(next_from, next),
                    self.number(to, start),
                    self.number(next_to, next),
                ];

                let [Some(from), Some(next_from), Some(to), Some(next_to)] = ends else {
                    return SizeChange::Unknown;
                };

                let is_left = compare(BoundOperator::LessEqual, from.clone(), to.clone());
                let distances = Distances { from: [from, next_from], to: [to, next_to] };

                let change = self.ordered(facts, |operator| {
                    let mut alternatives = distances.towards_each_other(operator);

                    // Comparing the distances themselves says more only where both ends move the same way.
                    if before == size {
                        alternatives.push(vec![distances.by_amounts(operator, results)]);
                    }

                    alternatives
                });

                // Below zero, a distance could get smaller forever.
                if change == SizeChange::Smaller && !self.prove(facts, &is_left) {
                    SizeChange::NotLarger
                } else {
                    change
                }
            }
            _ => SizeChange::Unknown,
        }
    }

    /// Returns how a size compares to an earlier one, given what shows that it compares in a certain way. Each
    /// alternative is enough.
    fn ordered(
        &self,
        facts: &mut Facts,
        alternatives: impl Fn(BoundOperator) -> Vec<Vec<ExecutionCondition>>,
    ) -> SizeChange {
        let mut holds = |operator| {
            alternatives(operator)
                .iter()
                .any(|conditions| conditions.iter().all(|condition| self.prove(facts, condition)))
        };

        if holds(BoundOperator::Less) {
            SizeChange::Smaller
        } else if holds(BoundOperator::LessEqual) {
            SizeChange::NotLarger
        } else {
            SizeChange::Unknown
        }
    }

    /// Returns the number that some inputs say, when it's known.
    fn number(&self, number: &InputNumber, inputs: &[ExecutionCondition]) -> Option<ExecutionCondition> {
        let part = |InputPart { input: position, parts }: &InputPart| {
            let input = input(inputs, *position)?;

            Some(parts.iter().fold(input.clone(), |value, part| value.project(*part)))
        };

        let value = match &number.value {
            NumberValue::Part(value) => part(value)?,
            NumberValue::Length(value, ty) => self.length(&part(value)?, *ty)?,
            NumberValue::Constant(value) => constant_term(self.constants, *value),
        };

        (!value.contains_unknown()).then_some(value)
    }
}

/// What the inputs hold where a caller started, and what it passes on.
#[derive(Clone, Copy)]
struct PassedInputs<'a> {
    start: &'a [ExecutionCondition],
    next: &'a [ExecutionCondition],
    /// Whether the called declaration gets something inside of the value that it is passed.
    inside: bool,
    results: &'a CalculatedFrom,
}

/// Returns how what a value contains compares to what another one contained. `inside` says that something inside of it
/// counts.
fn contents_change(start: &ExecutionCondition, next: &ExecutionCondition, inside: bool) -> SizeChange {
    if next.contains_unknown() || start.contains_unknown() {
        SizeChange::Unknown
    } else if is_part(next, start) || inside && next == start {
        SizeChange::Smaller
    } else if next == start {
        SizeChange::NotLarger
    } else {
        SizeChange::Unknown
    }
}

fn input(inputs: &[ExecutionCondition], position: u32) -> Option<&ExecutionCondition> {
    inputs.get(usize::try_from(position).ok()?)
}
