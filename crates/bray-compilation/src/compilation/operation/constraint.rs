use bray_binder::{BindingQueryContext, SymbolQueryProvider};
use bray_diagnostics::DiagnosticBag;

use bray_bound_tree::{BoundUnitKey, BoundUnitKind};
use bray_symbols::{
    AnySymbolId, CallableSymbolId, CheckedConstraint, CheckedConstraintKind, GenericOwnerId,
    GenericTypeConstraintsQuery, SymbolOrdinal, SymbolQueryRequest,
};

use crate::compilation::binder::{CompilationBindingContext, binding_query_error};
use crate::fact::FactQueryError;

/// Returns the constraints in force in a unit: those of the declarations around it, and the static guards of the
/// `when(...)` groups around a contract clause.
pub(super) fn unit_generic_constraints(
    binding_context: &CompilationBindingContext<'_>,
    key: &BoundUnitKey,
    diagnostics: &mut DiagnosticBag,
) -> Result<Vec<CheckedConstraint>, FactQueryError> {
    let owner = binding_context
        .symbols()
        .symbol_for_key(key.declared_owner())
        .expect("a checked unit retains its declaration");

    let mut result = generic_constraints_of(binding_context, owner, diagnostics)?;

    result.extend(static_guard_constraints(binding_context, key, result.len())?);

    normalized(binding_context, result, diagnostics)
}

/// Returns, for a contract clause inside `when(...)` groups with static guards, the trait conditions of those guards,
/// numbered from `first`. A clause outside such groups, and any other unit, gets none.
pub(in crate::compilation) fn static_guard_constraints(
    binding_context: &CompilationBindingContext<'_>,
    key: &BoundUnitKey,
    first: usize,
) -> Result<Vec<CheckedConstraint>, FactQueryError> {
    if key.kind() != BoundUnitKind::ContractClause {
        return Ok(Vec::new());
    }

    let Some(callable) = binding_context
        .symbols()
        .symbol_for_key(key.declared_owner())
        .and_then(CallableSymbolId::try_from_any)
    else {
        return Ok(Vec::new());
    };

    let clause = key.source().syntax();
    let mut guards = Vec::new();

    for chain in
        crate::compilation::binder::static_guard_groups(binding_context, callable).map_err(binding_query_error)?
    {
        for (group, subject, application) in chain {
            let around = group.source_id() == clause.source_id() && group.range().contains_range(clause.range());

            if around && !guards.contains(&(subject, application)) {
                guards.push((subject, application));
            }
        }
    }

    Ok(guards
        .into_iter()
        .enumerate()
        .map(|(index, (subject, application))| {
            let ordinal = u32::try_from(first + index).expect("the constraints of a unit fit in u32");

            CheckedConstraint::trait_satisfaction(SymbolOrdinal::new(ordinal), subject, application)
        })
        .collect())
}

pub(super) fn enclosing_generic_constraints(
    binding_context: &CompilationBindingContext<'_>,
    owner: AnySymbolId,
    diagnostics: &mut DiagnosticBag,
) -> Result<Vec<CheckedConstraint>, FactQueryError> {
    let result = generic_constraints_of(binding_context, owner, diagnostics)?;

    normalized(binding_context, result, diagnostics)
}

/// Returns the constraints of a declaration and of the declarations around it, as they state them.
fn generic_constraints_of(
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

    Ok(result)
}

fn normalized(
    binding_context: &CompilationBindingContext<'_>,
    mut result: Vec<CheckedConstraint>,
    diagnostics: &mut DiagnosticBag,
) -> Result<Vec<CheckedConstraint>, FactQueryError> {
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
pub(super) fn constraint_evidence(constraints: &[CheckedConstraint]) -> Vec<CheckedConstraintKind> {
    constraints.iter().map(|constraint| constraint.kind()).collect()
}
