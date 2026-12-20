use bray_binder::{BindingQueryContext, SymbolQueryProvider};
use bray_diagnostics::DiagnosticBag;

use bray_symbols::{
    AnySymbolId, CheckedConstraint, CheckedConstraintKind, GenericOwnerId, GenericTypeConstraintsQuery,
    SymbolQueryRequest,
};

use crate::compilation::binder::{CompilationBindingContext, binding_query_error};
use crate::fact::FactQueryError;

pub(in crate::compilation) fn enclosing_generic_constraints(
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

/// Returns what constraints say, as evidence for the implementations that they select.
pub(in crate::compilation) fn constraint_evidence(constraints: &[CheckedConstraint]) -> Vec<CheckedConstraintKind> {
    constraints.iter().map(|constraint| constraint.kind()).collect()
}
