//! What the ends of values could break.

use std::collections::BTreeSet;

use bray_diagnostics::DiagnosticExecutionProofFailure as Cause;
use bray_ir::{MirCleanupPlan, MirEndAction, MirPlace, MirValueEnd};
use bray_symbols::{ExecutionProperty, TypeId};

use super::model::{Breach, EndingGuard, EndingPromise, Excuse, ExecutionPromise, ValueEnding};
use super::scan::PromiseScan;
use crate::body::dataflow::BodyLocation;

/// Decides whether the end of a value of a type keeps a property.
pub type EndingRule<'a, E> = dyn FnMut(TypeId, ValueEnding, ExecutionProperty) -> Result<EndingPromise, E> + 'a;

/// Returns the values whose ends keep a property only under a condition, or `None` when an end doesn't keep it.
fn guarded_ends<E>(
    ends: &[MirValueEnd],
    property: ExecutionProperty,
    rule: &mut EndingRule<'_, E>,
) -> Result<Option<Vec<(MirPlace, EndingGuard)>>, E> {
    let mut guarded = Vec::new();

    for end in ends {
        let ty = end.place().ty();

        let promise = match end.action() {
            MirEndAction::Cleanup => rule(ty, ValueEnding::Whole, property)?,
            MirEndAction::Destroy => rule(ty, ValueEnding::Destruction, property)?,
            MirEndAction::ReleaseStorage => rule(ty, ValueEnding::Storage, property)?,
            MirEndAction::OwnedTarget(ends) => promise_inside(ends, property, rule)?,
            MirEndAction::Elements(elements) => promise_inside(elements.ends(), property, rule)?,
            MirEndAction::Matched(matched) => promise_inside(matched.ends(), property, rule)?,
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
    property: ExecutionProperty,
    rule: &mut EndingRule<'_, E>,
) -> Result<EndingPromise, E> {
    let guarded = guarded_ends(ends, property, rule)?;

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
        let properties = promises.iter().map(|promise| promise.property).collect::<BTreeSet<_>>();
        let mut found = Vec::new();

        for property in properties {
            let reached = self.reached_blocks(property).into_iter().collect::<BTreeSet<_>>();

            for exit in plan.exits() {
                let location = BodyLocation::Operation(exit.candidates()[0]);

                if !reached.contains(&self.facts.block(location)) {
                    continue;
                }

                let excuse = match guarded_ends(exit.ends(), property, rule)? {
                    Some(guarded) if guarded.is_empty() => continue,
                    Some(guarded) => Excuse::Ended(guarded),
                    None => Excuse::Unreached,
                };

                found.push(Breach { location, property, cause: Cause::Unproven, excuse });
            }
        }

        Ok(found)
    }
}
