//! What the ends of values could break.

use std::collections::BTreeSet;

use bray_diagnostics::DiagnosticExecutionProofFailure as Cause;
use bray_ir::{MirCleanupPlan, MirEndAction, MirPlace, MirValueEnd};
use bray_symbols::TypeId;

use super::model::{Breach, EndingGuard, EndingPromise, Excuse, ExecutionPromise, PromisedEffect, ValueEnding};
use super::scan::PromiseScan;
use crate::flow::dataflow::BodyLocation;
use crate::flow::initialization::{InitializationAnalysis, initialized_before};

/// Decides whether the end of a value of a type keeps a limit.
pub type EndingRule<'a, E> = dyn FnMut(TypeId, ValueEnding, &PromisedEffect) -> Result<EndingPromise, E> + 'a;

/// The values whose ends keep a limit only under a condition, and those whose ends may break it.
type EndPromises = (Vec<(MirPlace, EndingGuard)>, Vec<MirPlace>);

/// Returns what the ends of values promise about a limit.
fn guarded_ends<E>(
    ends: &[MirValueEnd],
    effect: &PromisedEffect,
    rule: &mut EndingRule<'_, E>,
) -> Result<EndPromises, E> {
    let mut guarded = Vec::new();
    let mut missing = Vec::new();

    for end in ends {
        let ty = end.place().ty();

        let promise = match end.action() {
            MirEndAction::Cleanup => rule(ty, ValueEnding::Whole, effect)?,
            MirEndAction::Destroy => rule(ty, ValueEnding::Destruction, effect)?,
            MirEndAction::ReleaseStorage => rule(ty, ValueEnding::Storage, effect)?,
            MirEndAction::OwnedTarget(ends) => promise_inside(ends, effect, rule)?,
            MirEndAction::Elements(elements) => promise_inside(elements.ends(), effect, rule)?,
            MirEndAction::Matched(matched) => promise_inside(matched.ends(), effect, rule)?,
        };

        match promise {
            EndingPromise::Kept => {}
            EndingPromise::Guarded(guard) => guarded.push((end.place().clone(), guard)),
            EndingPromise::Missing => missing.push(end.place().clone()),
        }
    }

    Ok((guarded, missing))
}

/// Returns what the ends inside a value promise. The facts don't name the values there, so no condition helps.
fn promise_inside<E>(
    ends: &[MirValueEnd],
    effect: &PromisedEffect,
    rule: &mut EndingRule<'_, E>,
) -> Result<EndingPromise, E> {
    let (guarded, missing) = guarded_ends(ends, effect, rule)?;

    Ok(if guarded.is_empty() && missing.is_empty() {
        EndingPromise::Kept
    } else {
        EndingPromise::Missing
    })
}

impl PromiseScan<'_> {
    /// Finds the ends of values that could break some promises.
    pub fn ending_breaches<E>(
        &self,
        plan: &MirCleanupPlan,
        promises: &[ExecutionPromise],
        rule: &mut EndingRule<'_, E>,
    ) -> Result<Vec<Breach>, E> {
        let effects = promises.iter().map(|promise| &promise.effect).collect::<BTreeSet<_>>();
        let mut found = Vec::new();

        for effect in &effects {
            // A `const` function also promises to end normally, so an end that can report something breaks that promise.
            if **effect == PromisedEffect::Constant && effects.contains(&PromisedEffect::Total) {
                continue;
            }

            let reached = self.reached_blocks(effect).into_iter().collect::<BTreeSet<_>>();

            for exit in plan.exits() {
                let location = BodyLocation::Operation(exit.candidates()[0]);

                if !reached.contains(&self.facts.block(location)) {
                    continue;
                }

                let (guarded, missing) = guarded_ends(exit.ends(), effect, rule)?;

                let mut breach = |location, excuse| {
                    found.push(Breach {
                        location,
                        effect: (*effect).clone(),
                        cause: Cause::Unproven,
                        excuse,
                    });
                };

                if !guarded.is_empty() {
                    breach(location, Excuse::Ended(guarded));
                }

                if !missing.is_empty() {
                    for location in self.held_before(location, &missing) {
                        breach(location, Excuse::Unreached);
                    }
                }
            }
        }

        Ok(found)
    }

    /// Returns points that control reaches on every way to an exit where one of some values ends there. A value that is
    /// there on some ways only ends on those, so the points are the latest before the exit where the value is there.
    fn held_before(&self, exit: BodyLocation, values: &[MirPlace]) -> BTreeSet<BodyLocation> {
        let paths = self.facts.move_paths();
        let analysis = InitializationAnalysis::new(self.unit, self.facts);
        let results = &self.loans.initialized;
        let mut found = BTreeSet::new();

        for value in values {
            // The body may never name a part that ends.
            let Some(path) = paths.registered(value.storage(), value.projections()) else {
                return BTreeSet::from([exit]);
            };

            let mut state = None;

            results.replay(&analysis, self.unit, self.facts.block(exit), |location, current| {
                if location == exit {
                    state = Some(current.own_state(path));
                }
            });

            match state.expect("a value ends where control reaches") {
                (true, true) => found.extend(initialized_before(self.unit, self.facts, &analysis, results, exit, path)),
                _ => return BTreeSet::from([exit]),
            }
        }

        found
    }
}
