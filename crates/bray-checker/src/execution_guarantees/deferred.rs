use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use super::{ExecutionCallEvidence, ExecutionCondition};
use bray_bound_tree::StorageDeferredProducer;

/// An invocation's captured environment and selection facts, retained by its actual frame value.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct ExecutionDeferredInvocation<Entry = Arc<ExecutionCallEvidence>> {
    /// Selected callable and witnesses. Its operand positions describe the captured environment.
    pub(crate) callee: Option<Arc<bray_symbols::CapturedCallable>>,
    /// The operation's already resolved storage transition, captured once at formation.
    pub(crate) transition: Option<Arc<bray_bound_tree::StorageDeferredTransition>>,
    pub(crate) entry: Entry,
    /// Result dependencies bound when this frame captures its evaluated inputs.
    pub(crate) completed: Option<Arc<BTreeSet<bray_symbols::DependencyRequirement>>>,
    pub(crate) selection: BTreeSet<(ExecutionCondition, bool)>,
}

/// Feasible latent producers carried directly by one future or task value.
#[derive(Clone, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct ExecutionDeferredValue {
    pub(crate) producers: BTreeMap<StorageDeferredProducer, ExecutionDeferredInvocation>,
    pub(crate) unknown: Option<ExecutionDeferredInvocation<()>>,
}

impl ExecutionDeferredValue {
    pub(crate) fn conditions(&self) -> impl Iterator<Item = &ExecutionCondition> {
        self.producers
            .values()
            .flat_map(|producer| {
                producer
                    .entry
                    .conditions()
                    .chain(producer.selection.iter().map(|(condition, _)| condition))
            })
            .chain(
                self.unknown
                    .iter()
                    .flat_map(|unknown| unknown.selection.iter().map(|(condition, _)| condition)),
            )
    }

    pub(super) fn rebind_input_conditions(
        self: &Arc<Self>,
        rename: &impl Fn(&ExecutionCondition) -> ExecutionCondition,
        rename_owner: &impl Fn(&ExecutionCondition) -> ExecutionCondition,
    ) -> Arc<Self> {
        let mut updated = Arc::clone(self);

        for (source, producer) in &self.producers {
            if let Some(entry) = producer.entry.joined_conditions(rename, rename_owner) {
                Arc::make_mut(&mut updated)
                    .producers
                    .get_mut(source)
                    .expect("substitution retains the captured frame producer")
                    .entry = Arc::new(entry);
            }
        }

        updated
    }

    pub(crate) fn try_map_conditions<E>(
        &self,
        mut map: impl FnMut(&ExecutionCondition) -> Result<ExecutionCondition, E>,
    ) -> Result<Self, E> {
        let mut mapped = self.clone();

        for (key, original) in &self.producers {
            let producer = mapped.producers.get_mut(key).expect("mapping retains every frame alternative");

            producer.entry = Arc::new(original.entry.try_map_conditions(&mut map)?);

            producer.selection = original
                .selection
                .iter()
                .map(|(condition, holds)| Ok((map(condition)?, *holds)))
                .collect::<Result<_, E>>()?;
        }

        if let Some(original) = &self.unknown {
            let unknown = mapped.unknown.as_mut().expect("mapping retains the opaque alternative");

            unknown.selection = original
                .selection
                .iter()
                .map(|(condition, holds)| Ok((map(condition)?, *holds)))
                .collect::<Result<_, E>>()?;
        }

        Ok(mapped)
    }
}
