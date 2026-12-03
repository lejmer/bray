use std::sync::Arc;

use bray_symbols::{AnyConstantDefinitionId, AnySymbolId, SemanticSymbol, SymbolKey};

use crate::{ InterfaceSemanticInternError, InterfaceSymbolReference,
    InterfaceSymbolResolver,
};

pub(super) fn resolve_symbol(
    symbols: &impl InterfaceSymbolResolver,
    reference: &InterfaceSymbolReference,
) -> Result<AnySymbolId, InterfaceSemanticInternError> {
    // Resolution errors own an Arc-backed reference so they can cross the loading boundary.
    symbols
        .resolve(reference)
        .ok_or_else(|| InterfaceSemanticInternError::UnresolvedSymbol(reference.clone()))
}

pub(super) fn resolve_symbol_key(
    symbols: &impl InterfaceSymbolResolver,
    reference: &InterfaceSymbolReference,
) -> Result<SymbolKey, InterfaceSemanticInternError> {
    // Interface references are Arc-backed and errors own their stable reference.
    symbols
        .symbol_key(reference)
        .ok_or_else(|| InterfaceSemanticInternError::UnresolvedSymbol(reference.clone()))
}

pub(super) fn resolve<S: SemanticSymbol>(
    symbols: &impl InterfaceSymbolResolver,
    reference: &InterfaceSymbolReference,
) -> Result<S, InterfaceSemanticInternError> {
    let symbol = resolve_symbol(symbols, reference)?;

    S::try_from_symbol(symbol).ok_or_else(|| invalid_symbol(reference))
}

pub(super) fn resolve_constant_definition(
    symbols: &impl InterfaceSymbolResolver,
    reference: &InterfaceSymbolReference,
) -> Result<AnyConstantDefinitionId, InterfaceSemanticInternError> {
    let symbol = resolve_symbol(symbols, reference)?;

    match symbol {
        AnySymbolId::Constant(id) => Ok(id.into()),
        AnySymbolId::TraitConstantMember(id) => Ok(id.into()),
        AnySymbolId::TraitConstantFulfillment(id) => Ok(id.into()),
        _ => Err(invalid_symbol(reference)),
    }
}

pub(super) fn invalid_symbol(reference: &InterfaceSymbolReference) -> InterfaceSemanticInternError {
    // The error owns this Arc-backed reference independently of the decoded table.
    InterfaceSemanticInternError::InvalidSymbolKind(reference.clone())
}

pub(super) fn collect_ids<I: Copy, O>(
    values: &[I],
    resolve: impl Fn(&I) -> Option<O>,
) -> Option<Vec<O>> {
    values.iter().map(resolve).collect()
}

pub(super) fn lookup<I: Copy>(table: &[Option<I>], index: Option<usize>) -> Option<I> {
    table.get(index?)?.as_ref().copied()
}

pub(super) fn finish_table<I>(
    table: Vec<Option<I>>,
) -> Result<Arc<[I]>, InterfaceSemanticInternError> {
    table
        .into_iter()
        .collect::<Option<Vec<_>>>()
        .map(Arc::from)
        .ok_or(InterfaceSemanticInternError::UnresolvedValueGraph)
}
