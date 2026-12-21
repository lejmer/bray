//! What generic code passes to the implementations that its constraints get.
//!
//! A generic body doesn't know what it runs there, so nothing inside of it shows whether the calls lead back to its caller.
//! It only says how the inputs of those calls compare to its own. A caller that gives it an implementation puts that
//! together with what the caller itself passes to the body.

use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet};

use bray_bound_tree::{BoundUnitKey, BoundUnitKind};
use bray_checker::body::{BodyLocation, CalledWith, InputChanges};
use bray_lowering::EndCalls;
use bray_symbols::{ImplementationRequirementKey, TraitCallableMemberSymbolId};

use super::super::super::Compilation;
use super::reached::{Callee, ConstraintEvidence, EvidenceSource, ReachedCall};
use crate::fact::{CancellationToken, FactQueryError};

/// The calls of members that constraints require, with how the inputs of each call compare to those of the generic code.
type MemberCalls = BTreeMap<(ImplementationRequirementKey, TraitCallableMemberSymbolId), InputChanges>;

/// What the generic bodies that some calls lead to pass on. A body that isn't here can pass on anything.
#[derive(Default)]
pub(super) struct PassedInputs(BTreeMap<BoundUnitKey, MemberCalls>);

/// What a call through generic code can run.
pub(super) enum Run {
    Body(BoundUnitKey),
    /// A member that a constraint of the caller requires.
    Member(ImplementationRequirementKey, TraitCallableMemberSymbolId),
}

/// What a call runs, and how the inputs of that compare to those of the call, unless they are the same.
type RunWith = (Run, Option<InputChanges>);

impl Compilation {
    /// Returns what a call runs, also through what the constraints of generic code get.
    pub(super) fn run_by(
        &self,
        call: &ReachedCall,
        passed: &PassedInputs,
        cancellation: &CancellationToken,
    ) -> Result<Vec<RunWith>, FactQueryError> {
        let mut run = Vec::new();

        let calls = match &call.callee {
            Callee::Body(body) => {
                run.push((Run::Body(body.clone()), None));

                passed.0.get(body)
            }
            Callee::Member { requirement, member } => {
                run.push((Run::Member(*requirement, *member), None));

                None
            }
            Callee::Unseen => None,
        };

        self.add_run_through(&call.evidence, calls, None, passed, &mut run, cancellation)?;

        Ok(run)
    }

    /// Adds what code runs of the implementations that its constraints get. `calls` has the members that it calls, when
    /// that is known, and `before` how its inputs compare to those of the first call.
    fn add_run_through(
        &self,
        evidence: &[ConstraintEvidence],
        calls: Option<&MemberCalls>,
        before: Option<&InputChanges>,
        passed: &PassedInputs,
        run: &mut Vec<RunWith>,
        cancellation: &CancellationToken,
    ) -> Result<(), FactQueryError> {
        // An implementation that needs itself again, and a call that no constraint of the declaration names, could lead
        // to anything.
        let calls = calls.filter(|calls| {
            !evidence.iter().any(|constraint| repeats(&constraint.source))
                && calls
                    .keys()
                    .all(|(called, _)| evidence.iter().any(|constraint| constraint.constraint == *called))
        });

        for ConstraintEvidence { constraint, source } in evidence {
            let changes_of = |member| match calls {
                Some(calls) => calls.get(&(*constraint, member)).map(|changes| match before {
                    Some(before) => changes.after(before),
                    None => changes.clone(),
                }),
                None => Some(InputChanges::unknown()),
            };

            match source {
                EvidenceSource::Repeated => {}
                EvidenceSource::Constraint(required) => {
                    for member in self.trait_members(*required, cancellation)? {
                        let changes = changes_of(member);

                        run.extend(changes.map(|changes| (Run::Member(*required, member), Some(changes))));
                    }
                }
                EvidenceSource::Implementation { witness, evidence } => {
                    let is_type_form = self.compares_type_form(*witness, cancellation)?;

                    for (member, body) in self.members_of(*witness, cancellation)? {
                        let Some(changes) = changes_of(member) else {
                            continue;
                        };

                        // A built-in comparison of a type form passes the parts of its operands to the same member.
                        if is_type_form {
                            let inside = changes.inside();

                            let calls = evidence
                                .iter()
                                .map(|part| ((part.constraint, member), inside.clone()))
                                .collect::<MemberCalls>();

                            self.add_run_through(evidence, Some(&calls), None, passed, run, cancellation)?;

                            continue;
                        }

                        let calls = body.as_ref().and_then(|body| passed.0.get(body));

                        run.extend(body.clone().map(|body| (Run::Body(body), Some(changes.clone()))));

                        self.add_run_through(evidence, calls, Some(&changes), passed, run, cancellation)?;
                    }
                }
            }
        }

        Ok(())
    }

    /// Finds what the generic bodies pass on that some calls lead to.
    pub(super) fn passed_inputs<'calls>(
        &self,
        calls: impl IntoIterator<Item = &'calls ReachedCall>,
        cancellation: &CancellationToken,
    ) -> Result<PassedInputs, FactQueryError> {
        let mut pending = BTreeSet::new();

        for call in calls {
            self.add_generic_bodies(call, &mut pending, cancellation)?;
        }

        let mut seen = pending.clone();
        let mut bodies = BTreeMap::new();

        while !pending.is_empty() {
            let keys = std::mem::take(&mut pending).into_iter().collect::<Vec<_>>();

            let calls = self.state.fact_runtime.map_indexed(keys.len(), |body| {
                cancellation.check()?;

                self.compared_inputs(&keys[body], cancellation)
            })?;

            for (key, calls) in keys.into_iter().zip(calls) {
                let Some(calls) = calls? else {
                    continue;
                };

                let mut found = BTreeSet::new();

                for (call, _) in &calls {
                    self.add_generic_bodies(call, &mut found, cancellation)?;
                }

                pending.extend(found.into_iter().filter(|body| seen.insert(body.clone())));
                bodies.insert(key, calls);
            }
        }

        // What a body passes on through another one can only get worse from round to round, and there are few ways to be
        // worse, so the rounds end.
        let mut passed = PassedInputs(bodies.keys().map(|body| (body.clone(), MemberCalls::new())).collect());

        loop {
            let mut changed = false;

            for (body, calls) in &bodies {
                let mut found = passed.0[body].clone();

                for (call, with) in calls {
                    for (run, changes) in self.run_by(call, &passed, cancellation)? {
                        let Run::Member(requirement, member) = run else {
                            continue;
                        };

                        let changes = changes.map_or_else(|| with.clone(), |changes| changes.after(with));

                        match found.entry((requirement, member)) {
                            Entry::Vacant(entry) => {
                                entry.insert(changes);
                                changed = true;
                            }
                            Entry::Occupied(mut entry) => {
                                changed |= entry.get_mut().join(&changes);
                            }
                        }
                    }
                }

                passed.0.insert(body.clone(), found);
            }

            if !changed {
                return Ok(passed);
            }
        }
    }

    /// Adds the bodies in this package that a call gives implementations for their constraints.
    fn add_generic_bodies(
        &self,
        call: &ReachedCall,
        found: &mut BTreeSet<BoundUnitKey>,
        cancellation: &CancellationToken,
    ) -> Result<(), FactQueryError> {
        if let Callee::Body(body) = &call.callee
            && !call.evidence.is_empty()
        {
            found.insert(body.clone());
        }

        let mut pending = call.evidence.iter().collect::<Vec<_>>();

        while let Some(constraint) = pending.pop() {
            if let EvidenceSource::Implementation { witness, evidence } = &constraint.source
                && !evidence.is_empty()
            {
                let members = self.members_of(*witness, cancellation)?;

                found.extend(members.into_iter().filter_map(|(_, body)| body));
                pending.extend(evidence);
            }
        }

        Ok(())
    }

    /// Returns the calls of a body with how their inputs compare to those of the body, or `None` when the body doesn't
    /// promise to end normally or has errors.
    fn compared_inputs(
        &self,
        key: &BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<Option<Vec<(ReachedCall, InputChanges)>>, FactQueryError> {
        if key.kind() != BoundUnitKind::CallableBody
            || !self.own_promises(key, None, None, cancellation)?.promises_total()
        {
            return Ok(None);
        }

        let Some((mir, _)) = self.body_before_check(key, cancellation)?.ok() else {
            return Ok(None);
        };

        let mut calls = self
            .calls_outside_operations(key, &mir, cancellation)?
            .into_iter()
            .map(|call| (call, InputChanges::unknown()))
            .collect::<Vec<_>>();

        let (_, compared) = self.analyze_body(mir, &EndCalls::new(), key, None, cancellation, |analysis| {
            self.with_proofs(analysis, key, cancellation, |proofs| {
                let plan = self
                    .planned_cleanup(key, analysis.mir, proofs, cancellation)?
                    .map(|(plan, _)| plan);

                let calls = self.calls_of(analysis.mir, plan.as_ref(), cancellation)?;

                let with = calls
                    .iter()
                    .map(|(location, _, with)| (*location, with.clone()))
                    .collect::<Vec<(BodyLocation, CalledWith)>>();

                let changes = proofs
                    .obligations
                    .input_changes(&with)
                    .map_err(FactQueryError::SemanticValueStore)?;

                Ok(calls
                    .into_iter()
                    .zip(changes)
                    .filter_map(|((_, call, _), changes)| Some((call, changes?)))
                    .collect::<Vec<_>>())
            })
        })?;

        calls.extend(compared);

        Ok(Some(calls))
    }
}

/// Whether an implementation needs itself again for its own constraints.
fn repeats(source: &EvidenceSource) -> bool {
    match source {
        EvidenceSource::Repeated => true,
        EvidenceSource::Implementation { evidence, .. } => {
            evidence.iter().any(|constraint| repeats(&constraint.source))
        }
        EvidenceSource::Constraint(_) => false,
    }
}
