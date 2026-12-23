use std::collections::BTreeMap;

use super::{
    CodegenDefinitionVisibility, CodegenInstance, CodegenInstanceDependencyKind, CodegenInstanceKey,
    CodegenPartitionCompatibility, CodegenPartitionPolicy, CodegenWork,
};
use crate::CodegenLinkage;

/// Groups the definitions that have to share a unit, and those that gain from it.
pub(super) fn unit_groups<'a>(
    policy: CodegenPartitionPolicy,
    instances: &'a [CodegenInstance],
    indices: &BTreeMap<&'a CodegenInstanceKey, usize>,
    classes: &[CodegenPartitionCompatibility],
) -> BTreeMap<usize, Vec<usize>> {
    let mut edges = vec![Vec::new(); instances.len()];
    let mut callers = vec![Callers::None; instances.len()];
    let mut disjoint = DisjointSet::new(instances.len());

    for (source, instance) in instances.iter().enumerate() {
        for dependency in instance.dependencies() {
            let Some(&target) = indices.get(dependency.instance()) else {
                continue;
            };

            edges[source].push(target);
            callers[target].add(source, dependency.kind());

            // A private definition cannot be resolved by an external declaration.
            // Independent started tasks can import frame helpers across units.
            // direct-awaited frames and cycles remain indivisible.
            if dependency.kind() == CodegenInstanceDependencyKind::DirectAwaitedFrame
                || classes[target].visibility() == CodegenDefinitionVisibility::Unit
            {
                disjoint.union(source, target);
            }
        }
    }

    let components = bray_base::strongly_connected_components(0..edges.len(), |node| edges[node].iter().copied());

    for component in &components {
        let Some((&first, rest)) = component.split_first() else {
            continue;
        };

        for &member in rest {
            disjoint.union(first, member);
        }
    }

    join_sole_callers(policy, instances, classes, &components, &callers, &mut disjoint);

    let mut groups = BTreeMap::new();

    for index in 0..instances.len() {
        groups.entry(disjoint.find(index)).or_insert_with(Vec::new).push(index);
    }

    groups
}

/// Puts each function that only one other function calls into the unit of its caller.
///
/// The backend inlines such a function at almost any size, because no other copy remains. It can only do that within
/// one unit, so without this the speed of a program depends on where the units happen to end.
fn join_sole_callers(
    policy: CodegenPartitionPolicy,
    instances: &[CodegenInstance],
    classes: &[CodegenPartitionCompatibility],
    components: &[Vec<usize>],
    callers: &[Callers],
    disjoint: &mut DisjointSet,
) {
    let mut work = vec![CodegenWork::new(0); instances.len()];

    for (index, instance) in instances.iter().enumerate() {
        let group = disjoint.find(index);

        work[group] = work[group].saturating_add(policy.estimate(instance));
    }

    // Callees join first, so the bound cuts long call chains near their start.
    for component in components.iter().rev() {
        // The backend does not inline recursive functions into their callers.
        let &[callee] = component.as_slice() else {
            continue;
        };

        let Callers::One(caller) = callers[callee] else {
            continue;
        };

        // Other products can call a public function without its caller here, and must not link that caller.
        if classes[callee].visibility() == CodegenDefinitionVisibility::Public
            || publishes_alone(policy, &instances[callee], &classes[callee])
            || publishes_alone(policy, &instances[caller], &classes[caller])
        {
            continue;
        }

        let groups = (disjoint.find(caller), disjoint.find(callee));
        let joined = work[groups.0].saturating_add(work[groups.1]);

        if groups.0 != groups.1 && joined <= CodegenPartitionPolicy::SOLE_CALLER_BOUND {
            disjoint.union(groups.0, groups.1);
            work[disjoint.find(caller)] = joined;
        }
    }
}

/// The other definitions that refer to one definition.
#[derive(Clone, Copy)]
enum Callers {
    None,
    One(usize),
    Many,
}

impl Callers {
    fn add(&mut self, caller: usize, kind: CodegenInstanceDependencyKind) {
        *self = match self {
            // A started task runs on its own, so it cannot be part of the function that starts it.
            _ if kind == CodegenInstanceDependencyKind::StartedTask => Self::Many,
            Self::None => Self::One(caller),
            Self::One(known) if *known == caller => Self::One(caller),
            Self::One(_) | Self::Many => Self::Many,
        };
    }
}

/// Whether a library publishes this definition in a unit of its own.
///
/// Overridable definitions and optional native references can make bitcode summaries opaque. Their unit must not hide
/// unrelated exports.
pub(super) fn publishes_alone(
    policy: CodegenPartitionPolicy,
    instance: &CodegenInstance,
    class: &CodegenPartitionCompatibility,
) -> bool {
    policy.identity() == CodegenPartitionPolicy::NATIVE_LIBRARY_PUBLICATION.identity()
        && (class.native_selection_boundary()
            || matches!(class.linkage(), CodegenLinkage::Weak | CodegenLinkage::Fallback)
            || class.linkage() == CodegenLinkage::LinkOnce
                && instance.key().target().machine().object_format() != bray_target::ObjectFormat::Coff)
}

struct DisjointSet {
    parents: Vec<usize>,
    ranks: Vec<u8>,
}

impl DisjointSet {
    fn new(length: usize) -> Self {
        Self {
            parents: (0..length).collect(),
            ranks: vec![0; length],
        }
    }

    fn find(&mut self, mut member: usize) -> usize {
        let mut root = member;

        while self.parents[root] != root {
            root = self.parents[root];
        }

        while self.parents[member] != member {
            let parent = self.parents[member];

            self.parents[member] = root;
            member = parent;
        }

        root
    }

    fn union(&mut self, left: usize, right: usize) {
        let mut left = self.find(left);
        let mut right = self.find(right);

        if left == right {
            return;
        }

        if self.ranks[left] < self.ranks[right] {
            std::mem::swap(&mut left, &mut right);
        }

        self.parents[right] = left;

        if self.ranks[left] == self.ranks[right] {
            self.ranks[left] = self.ranks[left].saturating_add(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use bray_symbols::PackageIdentity;
    use bray_testing::{test_mir_content_identity, test_mir_unit_with_declaration};

    use crate::{
        CodegenDefinitionVisibility, CodegenInstance, CodegenInstanceDependency, CodegenInstanceDependencyKind,
        CodegenLinkage, CodegenPartitionCompatibility, CodegenPartitionPolicy, CodegenReachabilityBuilder, CodegenUnit,
        CodegenWork, partition_codegen_units,
    };

    #[test]
    fn sole_callees_share_the_unit_of_their_caller() {
        let callee = instance(1, []);
        let caller = instance(2, [CodegenInstanceDependency::definition(callee.key().clone())]);
        let units = library_units([caller, callee], |_| CodegenLinkage::Internal);

        assert_eq!(units.len(), 1);
    }

    #[test]
    fn callees_with_several_callers_stay_apart() {
        let callee = instance(1, []);
        let first = instance(2, [CodegenInstanceDependency::definition(callee.key().clone())]);
        let second = instance(3, [CodegenInstanceDependency::definition(callee.key().clone())]);
        let units = library_units([first, second, callee.clone()], |_| CodegenLinkage::Internal);

        assert_eq!(unit_of(&units, &callee).instances().len(), 1);
    }

    #[test]
    fn started_tasks_stay_apart_from_the_function_that_starts_them() {
        let task = instance(1, []);

        let starter = instance(
            2,
            [CodegenInstanceDependency::new(
                CodegenInstanceDependencyKind::StartedTask,
                task.key().clone(),
            )],
        );

        let units = library_units([starter, task.clone()], |_| CodegenLinkage::Internal);

        assert_eq!(unit_of(&units, &task).instances().len(), 1);
    }

    #[test]
    fn library_exports_do_not_pull_in_their_only_known_caller() {
        let exported = instance(1, []);

        let caller = instance(
            2,
            [CodegenInstanceDependency::definition(
                exported.key().clone(),
            )],
        );

        let units = library_units([caller, exported.clone()], |instance| {
            if instance.key() == exported.key() {
                CodegenLinkage::Export
            } else {
                CodegenLinkage::Internal
            }
        });

        assert_eq!(unit_of(&units, &exported).instances().len(), 1);
    }

    #[test]
    fn long_call_chains_stay_within_the_bound() {
        let mut chain = vec![instance(0, [])];

        for index in 1..1_024 {
            let callee = chain[chain.len() - 1].key().clone();

            chain.push(instance(index, [CodegenInstanceDependency::definition(callee)]));
        }

        let total = chain.iter().fold(CodegenWork::new(0), |work, instance| {
            work.saturating_add(CodegenPartitionPolicy::NATIVE_LIBRARY_PUBLICATION.estimate(instance))
        });

        assert!(
            total > CodegenPartitionPolicy::SOLE_CALLER_BOUND,
            "the chain is too short: {total:?}"
        );

        let units = library_units(chain, |_| CodegenLinkage::Internal);

        assert!(units.iter().any(|unit| unit.instances().len() > 1));

        assert!(
            units
                .iter()
                .all(|unit| unit.estimated_work() <= CodegenPartitionPolicy::SOLE_CALLER_BOUND)
        );
    }

    fn instance(ordinal: u32, dependencies: impl IntoIterator<Item = CodegenInstanceDependency>) -> CodegenInstance {
        let mir = test_mir_unit_with_declaration(ordinal.saturating_add(1), ordinal);

        CodegenInstance::try_new(crate::CodegenInstanceKey::non_generic(&mir), mir, dependencies)
            .unwrap_or_else(|error| panic!("test instance must validate: {error:?}"))
    }

    fn unit_of<'units>(units: &'units [CodegenUnit], instance: &CodegenInstance) -> &'units CodegenUnit {
        units
            .iter()
            .find(|unit| unit.key().instances().contains(instance.key()))
            .unwrap_or_else(|| panic!("every instance must have a unit"))
    }

    /// Partitions for a library, whose units never mix definitions with different dependencies on their own.
    fn library_units(
        instances: impl IntoIterator<Item = CodegenInstance>,
        linkage: impl Fn(&CodegenInstance) -> CodegenLinkage,
    ) -> Arc<[CodegenUnit]> {
        let instances: Vec<_> = instances.into_iter().collect();

        let mut builder = CodegenReachabilityBuilder::try_new(instances.iter().map(|instance| instance.key().clone()))
            .unwrap_or_else(|error| panic!("test roots must validate: {error:?}"));

        let _ = builder.take_frontier();

        for instance in instances {
            if let Err(error) = builder.push_instance(instance) {
                panic!("test instance must publish: {error:?}");
            }
        }

        let graph = builder
            .finish()
            .unwrap_or_else(|error| panic!("test graph must close: {error:?}"));

        let package =
            PackageIdentity::try_new("test.package").unwrap_or_else(|| panic!("test package identity must be valid"));

        partition_codegen_units(
            CodegenPartitionPolicy::NATIVE_LIBRARY_PUBLICATION,
            &graph,
            |instance| {
                let linkage = linkage(instance);

                let visibility = if linkage == CodegenLinkage::Export {
                    CodegenDefinitionVisibility::Public
                } else {
                    CodegenDefinitionVisibility::Product
                };

                Some(CodegenPartitionCompatibility::new(
                    package.clone(),
                    [0; 32],
                    linkage,
                    visibility,
                ))
            },
            test_mir_content_identity,
        )
        .unwrap_or_else(|error| panic!("test partitions must validate: {error:?}"))
    }
}
