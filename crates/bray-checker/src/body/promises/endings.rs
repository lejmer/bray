//! What the ends of values could break.

use std::collections::BTreeSet;

use bray_diagnostics::DiagnosticExecutionProofFailure as Cause;
use bray_ir::{MirCleanupPlan, MirEndAction, MirPlace, MirValueEnd};
use bray_symbols::TypeId;

use super::model::{Breach, EndingGuard, EndingPromise, Excuse, ExecutionPromise, PromisedEffect, ValueEnding};
use super::scan::PromiseScan;
use crate::body::dataflow::BodyLocation;

/// Decides whether the end of a value of a type keeps a limit.
pub type EndingRule<'a, E> = dyn FnMut(TypeId, ValueEnding, &PromisedEffect) -> Result<EndingPromise, E> + 'a;

/// Returns the values whose ends keep a limit only under a condition, or `None` when an end doesn't keep it.
fn guarded_ends<E>(
    ends: &[MirValueEnd],
    effect: &PromisedEffect,
    rule: &mut EndingRule<'_, E>,
) -> Result<Option<Vec<(MirPlace, EndingGuard)>>, E> {
    let mut guarded = Vec::new();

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
            EndingPromise::Missing => return Ok(None),
        }
    }

    Ok(Some(guarded))
}

/// Returns what the ends inside a value promise. The facts don't name the values there, so no condition helps.
fn promise_inside<E>(
    ends: &[MirValueEnd],
    effect: &PromisedEffect,
    rule: &mut EndingRule<'_, E>,
) -> Result<EndingPromise, E> {
    let guarded = guarded_ends(ends, effect, rule)?;

    Ok(if guarded.is_some_and(|guarded| guarded.is_empty()) {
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

        for effect in effects {
            let reached = self.reached_blocks(effect).into_iter().collect::<BTreeSet<_>>();

            for exit in plan.exits() {
                let location = BodyLocation::Operation(exit.candidates()[0]);

                if !reached.contains(&self.facts.block(location)) {
                    continue;
                }

                let excuse = match guarded_ends(exit.ends(), effect, rule)? {
                    Some(guarded) if guarded.is_empty() => continue,
                    Some(guarded) => Excuse::Ended(guarded),
                    None => Excuse::Unreached,
                };

                found.push(Breach {
                    location,
                    effect: effect.clone(),
                    cause: Cause::Unproven,
                    excuse,
                });
            }
        }

        Ok(found)
    }
}
