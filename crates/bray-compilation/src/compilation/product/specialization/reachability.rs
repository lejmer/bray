use std::collections::BTreeMap;
use std::sync::Arc;

use bray_codegen::{CodegenInstanceKey, CodegenReachability};

use super::instance::ConcreteCodegenInstance;

pub(in crate::compilation::product) struct ConcreteCodegenReachability {
    execution_requirements: BTreeMap<CodegenInstanceKey, &'static [bray_runtime_interface::ExecutionLaneRequirement]>,
    cancellation_free: std::collections::BTreeSet<CodegenInstanceKey>,
    graph: CodegenReachability,
    instances: BTreeMap<CodegenInstanceKey, ConcreteCodegenInstance>,
    demands: Arc<[crate::compilation::product::codegen::NativeDemand]>,
    selected_native: BTreeMap<CodegenInstanceKey, crate::compilation::product::codegen::reuse::SelectedNativeUnit>,
}

type ConcreteReachabilityParts = (
    CodegenReachability,
    BTreeMap<CodegenInstanceKey, ConcreteCodegenInstance>,
    Arc<[crate::compilation::product::codegen::NativeDemand]>,
    BTreeMap<CodegenInstanceKey, crate::compilation::product::codegen::reuse::SelectedNativeUnit>,
);

impl ConcreteCodegenReachability {
    pub(in crate::compilation::product) fn new(
        execution_requirements: BTreeMap<
            CodegenInstanceKey,
            &'static [bray_runtime_interface::ExecutionLaneRequirement],
        >,
        cancellation_free: std::collections::BTreeSet<CodegenInstanceKey>,
        graph: CodegenReachability,
        instances: BTreeMap<CodegenInstanceKey, ConcreteCodegenInstance>,
        demands: impl Into<Arc<[crate::compilation::product::codegen::NativeDemand]>>,
        selected_native: BTreeMap<CodegenInstanceKey, crate::compilation::product::codegen::reuse::SelectedNativeUnit>,
    ) -> Self {
        Self {
            execution_requirements,
            cancellation_free,
            graph,
            instances,
            demands: demands.into(),
            selected_native,
        }
    }

    pub(in crate::compilation::product) fn execution_requirements(
        &self,
        key: &CodegenInstanceKey,
    ) -> Option<&'static [bray_runtime_interface::ExecutionLaneRequirement]> {
        self.execution_requirements.get(key).copied()
    }

    /// Lanes required by one reachable instance's frame operations and, for a
    /// generated lifecycle helper, by the invocations it selects.
    pub(in crate::compilation::product) fn instance_lanes<'a>(
        &'a self,
        instance: &'a bray_codegen::CodegenInstance,
    ) -> impl Iterator<Item = bray_runtime_interface::ExecutionLaneRequirement> + 'a {
        let frames = instance
            .mir()
            .frame_descriptor()
            .into_iter()
            .flat_map(|frame| frame.states())
            .flat_map(|state| state.retention().operation_requirements().iter().copied());

        frames.chain(self.execution_requirements(instance.key())).flatten().copied()
    }

    /// Returns whether a generated lifecycle can never enter current-run cancellation.
    pub(in crate::compilation::product) fn cancellation_free(&self, key: &CodegenInstanceKey) -> bool {
        self.cancellation_free.contains(key)
    }

    pub(in crate::compilation::product) const fn graph(&self) -> &CodegenReachability {
        &self.graph
    }

    pub(in crate::compilation::product) fn instance(
        &self,
        key: &CodegenInstanceKey,
    ) -> Option<&ConcreteCodegenInstance> {
        self.instances.get(key)
    }

    pub(in crate::compilation::product) fn selected_native(
        &self,
        key: &CodegenInstanceKey,
    ) -> Option<&crate::compilation::product::codegen::reuse::SelectedNativeUnit> {
        self.selected_native.get(key)
    }

    #[cfg(test)]
    pub(in crate::compilation::product) fn selected_native_units(
        &self,
    ) -> impl Iterator<Item = &crate::compilation::product::codegen::reuse::SelectedNativeUnit> {
        self.selected_native.values()
    }

    pub(in crate::compilation::product) fn demands(&self) -> &[crate::compilation::product::codegen::NativeDemand] {
        &self.demands
    }

    pub(in crate::compilation::product) fn with_demands(
        mut self,
        added: impl IntoIterator<Item = crate::compilation::product::codegen::NativeDemand>,
    ) -> Self {
        // Existing Arc-backed demands remain shared while the planning phase extends them.
        let mut demands = self.demands.iter().cloned().chain(added).collect::<Vec<_>>();

        demands.sort_unstable();
        demands.dedup();

        self.demands = demands.into();

        self
    }

    pub(in crate::compilation::product) fn into_parts(self) -> ConcreteReachabilityParts {
        (self.graph, self.instances, self.demands, self.selected_native)
    }
}
