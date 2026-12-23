use bray_symbols::{CallableInstanceData, StaticReferenceSelection, StaticSymbolId};

use crate::{
    CheckerQueryResult, ConstantCallRequest, ConstantCallResolution, ConstantCallResolver, ConstantReferenceResolution,
    ConstantTemplateResolver,
};

/// Resolves the references of a constant that has none.
pub(crate) struct UnusedTemplateResolver;

impl ConstantCallResolver for UnusedTemplateResolver {
    type UpstreamError = std::convert::Infallible;

    fn is_constant_callable(&self, _callable: CallableInstanceData) -> CheckerQueryResult<bool> {
        unreachable!("closed test template must not resolve calls")
    }

    fn contract(
        &self,
        _target: &crate::ConstantCallTarget,
        _selected_implementation: Option<bray_symbols::ImplementationInstanceId>,
        _implementation_witnesses: &[bray_symbols::ImplementationInstanceId],
    ) -> CheckerQueryResult<bray_diagnostics::DiagnosticResult<Option<crate::ConstantCallContract>>> {
        panic!("this fixture evaluates checked nodes without semantic contract queries")
    }

    fn resolve(&self, _request: &ConstantCallRequest) -> CheckerQueryResult<ConstantCallResolution> {
        unreachable!("closed test template must not resolve calls")
    }
}

impl ConstantTemplateResolver for UnusedTemplateResolver {
    fn requirement_template(
        &self,
        _target: &crate::ConstantCallTarget,
        _index: usize,
    ) -> CheckerQueryResult<bray_diagnostics::DiagnosticResult<Option<bray_bound_tree::CheckedTemplate>>> {
        panic!("this fixture does not invoke a contracted callable");
    }

    fn resolve_constant(
        &self,
        _instance: bray_symbols::ConstantInstanceKey,
        _call_depth: u32,
    ) -> CheckerQueryResult<bray_diagnostics::DiagnosticResult<ConstantReferenceResolution>> {
        unreachable!("closed test template must not resolve constants")
    }

    fn resolve_trait_constant(
        &self,
        _requirement: bray_symbols::ImplementationRequirementKey,
        _member: bray_symbols::TraitConstantMemberSymbolId,
        _implementation: Option<bray_symbols::ImplementationInstanceId>,
        _call_depth: u32,
    ) -> CheckerQueryResult<bray_diagnostics::DiagnosticResult<ConstantReferenceResolution>> {
        panic!("this fixture does not evaluate trait constant references");
    }

    fn resolve_static(
        &self,
        _declaration: StaticSymbolId,
        _substitution: bray_symbols::GenericSubstitutionId,
    ) -> CheckerQueryResult<bray_diagnostics::DiagnosticResult<StaticReferenceSelection>> {
        unreachable!("closed test template must not resolve statics")
    }

    fn requirement_entry(
        &self,
        _target: &crate::ConstantCallTarget,
        _index: usize,
    ) -> CheckerQueryResult<crate::ConstantContractEntry> {
        panic!("this fixture has no failing callable requirements")
    }
}
