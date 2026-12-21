//! The clauses whose inputs are local symbols of their own unit: those of a callable type or a lambda, which read its
//! parameters, and the requirements of a type or a trait, which read `self`.

use bray_binder::{BindingQueryContext, BindingQueryError, BoundUnitBindingError, BoundUnitComputation};
use bray_bound_tree::{BoundUnitId, BoundUnitKey};
use bray_declarations::SyntaxAnchor;
use bray_diagnostics::DiagnosticResult;
use bray_symbols::{SelfTypeContext, SymbolName, TypeData, TypeId};
use bray_syntax::RequiresClauseSyntax;

use super::super::callable_type::{bind_callable_clause_unit, callable_clause_header};
use crate::compilation::binder::{BindingQueryResult, CompilationBindingContext, binding_query_error};
use crate::fact::FactQueryError;

/// The types of what a clause reads.
pub(in crate::compilation) struct ClauseHeader {
    pub(in crate::compilation) inputs: Vec<TypeId>,
    /// The type of the result, which only a postcondition reads.
    pub(in crate::compilation) result: Option<TypeId>,
}

/// Returns the types of what a clause that owns its inputs reads.
pub(in crate::compilation) fn clause_header(
    context: &CompilationBindingContext<'_>,
    key: &BoundUnitKey,
) -> BindingQueryResult<DiagnosticResult<ClauseHeader>> {
    if key.is_type_requirement() {
        return Ok(DiagnosticResult::without_diagnostics(ClauseHeader {
            inputs: vec![required_type(context, key)?],
            result: None,
        }));
    }

    Ok(callable_clause_header(context, key)?.map(|header| ClauseHeader {
        inputs: header.parameters().iter().map(|parameter| parameter.ty()).collect(),
        result: Some(header.result()),
    }))
}

/// Returns the type of `self` in a requirement of a type or a trait.
fn required_type(context: &CompilationBindingContext<'_>, key: &BoundUnitKey) -> BindingQueryResult<TypeId> {
    let owner = context
        .symbols()
        .symbol_for_key(key.declared_owner())
        .and_then(SelfTypeContext::try_new)
        .expect("a requirement belongs to a type or a trait");

    let values = context.semantic_values();

    match owner {
        SelfTypeContext::NamedType(definition) => values
            .intern_open_named_type(context.symbols(), definition)
            .map(|ty| ty.expect("a declared type has a symbol")),
        SelfTypeContext::Trait(_) | SelfTypeContext::Implementation(_) => {
            values.intern_type(TypeData::ContextualSelf(owner))
        }
    }
    .map_err(BindingQueryError::SemanticValue)
}

/// Binds a clause that owns its inputs.
pub(in crate::compilation) fn bind_clause_unit(
    context: &CompilationBindingContext<'_>,
    unit: BoundUnitId,
    key: BoundUnitKey,
) -> Result<BoundUnitComputation, BoundUnitBindingError<FactQueryError>> {
    if !key.is_type_requirement() {
        return bind_callable_clause_unit(context, unit, key);
    }

    let clause = key
        .source()
        .syntax()
        .find_descendant::<RequiresClauseSyntax>(context.syntax())
        .expect("a requirement is a clause in source");

    bind_type_requirement(context, unit, key, &clause)
}

/// Binds a requirement of a type or a trait, whose conditions read `self`.
pub(in crate::compilation) fn bind_type_requirement(
    context: &CompilationBindingContext<'_>,
    unit: BoundUnitId,
    key: BoundUnitKey,
    clause: &RequiresClauseSyntax,
) -> Result<BoundUnitComputation, BoundUnitBindingError<FactQueryError>> {
    let subject = required_type(context, &key)
        .map_err(binding_query_error)
        .map_err(BoundUnitBindingError::Upstream)?;

    let name = SymbolName::try_new("self").expect("`self` is a name");

    let (bound, _) = bray_binder::bind_callable_type_clause(
        context,
        unit,
        key,
        &[(name, subject, SyntaxAnchor::from_node(clause))],
        None,
        clause.expressions().collect(),
    )?;

    Ok(bound)
}
