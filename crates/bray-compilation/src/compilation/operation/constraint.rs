use bray_binder::{BindingQueryContext, SymbolQueryProvider};
use bray_diagnostics::DiagnosticBag;

use bray_symbols::{
    AnySymbolId, CheckedConstraint, CheckedConstraintKind, GenericOwnerId, GenericTypeConstraintsQuery,
    SymbolQueryRequest, TraitApplicationId, TypeId,
};

use crate::compilation::binder::{CompilationBindingContext, binding_query_error};
use crate::fact::FactQueryError;

pub(super) fn enclosing_generic_constraints(
    binding_context: &CompilationBindingContext<'_>,
    mut owner: AnySymbolId,
    diagnostics: &mut DiagnosticBag,
) -> Result<Vec<CheckedConstraint>, FactQueryError> {
    let mut result = Vec::new();

    loop {
        if let Some(generic_owner) = GenericOwnerId::try_new(owner) {
            let constraints = binding_context
                .resolve_symbol_query(SymbolQueryRequest::<GenericTypeConstraintsQuery>::new(generic_owner))
                .map_err(binding_query_error)?;

            *diagnostics = diagnostics.merged(constraints.diagnostics());

            result.extend(constraints.value().constraints());
        }

        let Some(container) = binding_context.symbols().containing_symbol(owner) else {
            break;
        };

        owner = container;
    }

    let checker =
        crate::compilation::checker::CompilationCheckerContext::new(*binding_context).with_type_constraints(&result);

    let mut normalizer = bray_checker::TypeNormalizer::new(&checker, None);

    for constraint in &mut result {
        *constraint = normalizer.normalize_constraint(*constraint)?;
    }

    diagnostics.extend(normalizer.take_diagnostics());

    Ok(result)
}

/// Returns the traits that constraints say types implement.
pub(super) fn constraint_evidence(constraints: &[CheckedConstraint]) -> Vec<(TypeId, TraitApplicationId)> {
    constraints
        .iter()
        .filter_map(|constraint| match constraint.kind() {
            CheckedConstraintKind::TraitSatisfaction { subject, application } => Some((subject, application)),
            _ => None,
        })
        .collect()
}
