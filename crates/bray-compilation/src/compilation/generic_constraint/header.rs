use bray_binder::{BindingQueryContext, SymbolQueryProvider};
use bray_symbols::{
    AnySymbolId, CheckedConstraintKind, GenericConstraintsQuery, GenericOwnerId, GenericSubstitutionId,
    GenericTypeConstraintsQuery, ImplementationCoherenceQuery, ImplementationSymbolId, SemanticValueStore,
    SymbolQueryRequest,
};

use super::application::{applied_declaration, type_applications};
use crate::compilation::binder::{CompilationBindingContext, binding_query_error, symbol_ancestry};
use crate::fact::FactQueryError;

/// Which `with(...)` clauses of the types in a header to return.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum HeaderClauses {
    /// Those about types.
    Types,
    /// Those about types, and the predicates.
    All,
}

/// Returns what the types in the header of the implementation around a declaration require of their arguments.
///
/// A value of such a type exists only where its `with(...)` clause holds, so the members of the implementation can rely
/// on it. The header itself can't: its constant arguments say which type is meant.
pub(in crate::compilation) fn enclosing_header_constraints(
    context: &CompilationBindingContext<'_>,
    declaration: AnySymbolId,
) -> Result<Vec<CheckedConstraintKind>, FactQueryError> {
    match enclosing_implementation(context, declaration) {
        Some(implementation) => implementation_header_constraints(context, implementation),
        None => Ok(Vec::new()),
    }
}

/// Returns the part of [`enclosing_header_constraints`] that says something about types.
pub(in crate::compilation) fn enclosing_header_type_constraints(
    context: &CompilationBindingContext<'_>,
    declaration: AnySymbolId,
) -> Result<Vec<CheckedConstraintKind>, FactQueryError> {
    match enclosing_implementation(context, declaration) {
        Some(implementation) => header_constraints(context, implementation, HeaderClauses::Types),
        None => Ok(Vec::new()),
    }
}

/// Returns what the types in the header of an implementation require of their arguments.
pub(in crate::compilation) fn implementation_header_constraints(
    context: &CompilationBindingContext<'_>,
    implementation: ImplementationSymbolId,
) -> Result<Vec<CheckedConstraintKind>, FactQueryError> {
    match header_constraints(context, implementation, HeaderClauses::All) {
        // A predicate of the type can use a member of the implementation, as in `with(N == Loop<1>.SIZE)`.
        Err(FactQueryError::Cycle(_)) => header_constraints(context, implementation, HeaderClauses::Types),
        constraints => constraints,
    }
}

fn enclosing_implementation(
    context: &CompilationBindingContext<'_>,
    declaration: AnySymbolId,
) -> Option<ImplementationSymbolId> {
    symbol_ancestry(context.symbols(), declaration)
        .into_iter()
        .filter(|symbol| *symbol != declaration)
        .find_map(ImplementationSymbolId::try_from_any)
}

fn header_constraints(
    context: &CompilationBindingContext<'_>,
    implementation: ImplementationSymbolId,
    clauses: HeaderClauses,
) -> Result<Vec<CheckedConstraintKind>, FactQueryError> {
    let header = context
        .resolve_symbol_query(SymbolQueryRequest::<ImplementationCoherenceQuery>::new(implementation))
        .map_err(binding_query_error)?;

    // A header with errors was reported where it is written.
    if header.diagnostics().has_errors() {
        return Ok(Vec::new());
    }

    let values = context.semantic_values();
    let mut found = Vec::new();

    for ty in type_applications(values, header.value().subject()) {
        let (definition, substitution) = applied_declaration(values, ty).expect("the type applies a declaration");

        let owner = GenericOwnerId::try_new(definition).expect("a named type or trait owns its constraints");

        let constraints = match clauses {
            HeaderClauses::Types => {
                context.resolve_symbol_query(SymbolQueryRequest::<GenericTypeConstraintsQuery>::new(owner))
            }
            HeaderClauses::All => {
                context.resolve_symbol_query(SymbolQueryRequest::<GenericConstraintsQuery>::new(owner))
            }
        }
        .map_err(binding_query_error)?;

        if constraints.diagnostics().has_errors() {
            continue;
        }

        for constraint in constraints.value().constraints() {
            let constraint = substitute_constraint(values, constraint.kind(), substitution)?;

            if !found.contains(&constraint) {
                found.push(constraint);
            }
        }
    }

    Ok(found)
}

fn substitute_constraint(
    values: &SemanticValueStore,
    constraint: CheckedConstraintKind,
    substitution: GenericSubstitutionId,
) -> Result<CheckedConstraintKind, FactQueryError> {
    let substitute = |ty| values.substitute_type(ty, substitution);

    Ok(match constraint {
        CheckedConstraintKind::Predicate(predicate) => {
            let condition = predicate
                .condition()
                .map(|condition| values.substitute_constant_term(condition, substitution))
                .transpose()?;

            CheckedConstraintKind::Predicate(predicate.with_condition(condition, predicate.domain()))
        }
        CheckedConstraintKind::TraitSatisfaction { subject, application } => CheckedConstraintKind::TraitSatisfaction {
            subject: substitute(subject)?,
            application: values.substitute_trait_application(application, substitution)?,
        },
        CheckedConstraintKind::TypeEquality { left, right } => {
            CheckedConstraintKind::TypeEquality { left: substitute(left)?, right: substitute(right)? }
        }
        CheckedConstraintKind::Condition { condition, subject } => {
            CheckedConstraintKind::Condition { condition, subject: substitute(subject)? }
        }
    })
}
