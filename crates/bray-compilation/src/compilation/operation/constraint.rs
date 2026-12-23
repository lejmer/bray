use bray_binder::{BindingQueryContext, SymbolQueryProvider};
use bray_diagnostics::DiagnosticBag;

use bray_bound_tree::{BoundUnitKey, BoundUnitKind};
use bray_symbols::{
    AnySymbolId, CallableSymbolId, CheckedConstraint, CheckedConstraintKind, GenericDeclarationTemplateQuery,
    GenericOwnerId, GenericTypeConstraintsQuery, ImplementationSymbolId, SelfTypeContext, SymbolOrdinal,
    SymbolQueryRequest, TraitApplicationData, TypeData,
};

use crate::compilation::binder::{CompilationBindingContext, binding_query_error, symbol_ancestry};
use crate::compilation::generic_constraint::{enclosing_header_constraints, implementation_header_constraints};
use crate::compilation::substitution::identity_substitution;
use crate::fact::FactQueryError;

/// Returns the constraints in force in a unit: those of the declarations around it, and those that its place gives it.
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

    result.extend(placement_constraints(binding_context, key, result.len())?);

    normalized(binding_context, result, diagnostics)
}

/// Returns the constraints that hold in a unit because of its place, numbered from `first`. Inside a trait, `Self`
/// implements the trait. Inside an implementation, the clauses of the types in its header hold. A contract clause inside
/// `when(...)` groups has the trait conditions of their static guards.
pub(in crate::compilation) fn placement_constraints(
    binding_context: &CompilationBindingContext<'_>,
    key: &BoundUnitKey,
    first: usize,
) -> Result<Vec<CheckedConstraint>, FactQueryError> {
    let owner = binding_context
        .symbols()
        .symbol_for_key(key.declared_owner())
        .expect("a checked unit retains its declaration");

    let mut found = static_guards(binding_context, key)?;

    // The constraints of the trait's own parameters come before anything that implements it.
    if key.kind() != BoundUnitKind::Constraint {
        found.extend(own_trait(binding_context, owner)?);
    }

    found.extend(enclosing_header_constraints(binding_context, owner)?);

    Ok(numbered(found, first))
}

/// Returns the constraints that hold where a declaration writes types because of its place, as
/// [`placement_constraints`] does for a unit.
pub(in crate::compilation) fn declaration_placement_constraints(
    binding_context: &CompilationBindingContext<'_>,
    declaration: AnySymbolId,
) -> Result<Vec<CheckedConstraint>, FactQueryError> {
    let mut found = Vec::from_iter(own_trait(binding_context, declaration)?);

    found.extend(match ImplementationSymbolId::try_from_any(declaration) {
        Some(implementation) => implementation_header_constraints(binding_context, implementation)?,
        None => enclosing_header_constraints(binding_context, declaration)?,
    });

    Ok(numbered(found, 0))
}

fn numbered(constraints: Vec<CheckedConstraintKind>, first: usize) -> Vec<CheckedConstraint> {
    constraints
        .into_iter()
        .enumerate()
        .map(|(index, kind)| {
            let ordinal = u32::try_from(first + index).expect("the constraints of a unit fit in u32");

            CheckedConstraint::from_kind(SymbolOrdinal::new(ordinal), kind)
        })
        .collect()
}

/// Says that `Self` implements the trait around a declaration, for the trait's own generic parameters.
fn own_trait(
    binding_context: &CompilationBindingContext<'_>,
    owner: AnySymbolId,
) -> Result<Option<CheckedConstraintKind>, FactQueryError> {
    let symbols = binding_context.symbols();

    let Some(definition) = symbol_ancestry(symbols, owner).into_iter().find_map(|symbol| match symbol {
        AnySymbolId::Trait(definition) => Some(definition),
        _ => None,
    }) else {
        return Ok(None);
    };

    let values = binding_context.semantic_values();
    let owner = GenericOwnerId::try_new(definition.into()).expect("a trait owns generic parameters");

    let declaration = binding_context
        .resolve_symbol_query(SymbolQueryRequest::<GenericDeclarationTemplateQuery>::new(owner))
        .map_err(binding_query_error)?;

    let application = values.intern_trait_application(TraitApplicationData::new(
        definition,
        identity_substitution(values, owner, declaration.value().parameters())?,
    ))?;

    let subject = values.intern_type(TypeData::ContextualSelf(SelfTypeContext::Trait(definition)))?;

    Ok(Some(CheckedConstraintKind::TraitSatisfaction { subject, application }))
}

/// Returns the trait conditions of the static guards of the `when(...)` groups around a contract clause.
fn static_guards(
    binding_context: &CompilationBindingContext<'_>,
    key: &BoundUnitKey,
) -> Result<Vec<CheckedConstraintKind>, FactQueryError> {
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

            let guard = CheckedConstraintKind::TraitSatisfaction { subject, application };

            if around && !guards.contains(&guard) {
                guards.push(guard);
            }
        }
    }

    Ok(guards)
}

/// Returns the constraints of a declaration and of the declarations around it, with the types that they make equal
/// replaced by the same one.
pub(in crate::compilation) fn enclosing_generic_constraints(
    binding_context: &CompilationBindingContext<'_>,
    owner: AnySymbolId,
    diagnostics: &mut DiagnosticBag,
) -> Result<Vec<CheckedConstraint>, FactQueryError> {
    let mut result = generic_constraints_of(binding_context, owner, diagnostics)?;

    result.extend(numbered(enclosing_header_constraints(binding_context, owner)?, result.len()));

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
