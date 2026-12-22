use bray_diagnostics::{DiagnosticBag, DiagnosticNameKind, DiagnosticResult};
use bray_source::SourceSnapshot;
use bray_symbols::{AnySymbolId, MemberLookupResult, StaticSymbolId};
use bray_syntax::{PathSyntax, SyntaxToken};

use super::super::binding::{NameLookupResult, lookup_surface_name};
use super::super::category::ResolvedName;
use super::super::diagnostic::{NameReference, lookup_diagnostic, malformed_lookup};
use super::core::{NameAccess, bind_module_reference_lookup, bind_remaining_path, surface_lookup};
use super::prefix::{PathLookup, path_references, token_reference};
use crate::{BindingQueryContext, BindingQueryResult};

/// The names that a path starts with, before a step that isn't a name.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NamedPath {
    names: Vec<NameReference>,
    access: NameAccess,
}

impl NamedPath {
    /// Creates the path from the tokens of its names.
    pub(crate) fn new(
        source: &SourceSnapshot,
        names: impl IntoIterator<Item = SyntaxToken>,
        access: NameAccess,
    ) -> Self {
        Self {
            names: names.into_iter().map_while(|name| token_reference(source, name)).collect(),
            access,
        }
    }
}

/// Resolves the static that a path starts with, from its owner first, then its containing module.
///
/// Returns the static with the number of names that lead to it. The names after them select its parts.
pub fn bind_owner_static<C>(
    binding_context: &C,
    owner: AnySymbolId,
    path: &NamedPath,
) -> BindingQueryResult<DiagnosticResult<Option<(StaticSymbolId, usize)>>, C::UpstreamError>
where
    C: BindingQueryContext + ?Sized,
{
    let mut diagnostics = DiagnosticBag::new();

    for length in 1..=path.names.len() {
        let lookup = bind_owner_reference_lookup(binding_context, owner, path.names[..length].to_vec(), path.access)?;

        let result = match surface_lookup(lookup.result) {
            MemberLookupResult::Found(AnySymbolId::Static(symbol)) => {
                return Ok(DiagnosticResult::new(Some((symbol, length)), DiagnosticBag::new()));
            }
            // The next name selects in the module.
            MemberLookupResult::Found(AnySymbolId::Module(_)) if length < path.names.len() => continue,
            MemberLookupResult::Found(symbol) => MemberLookupResult::WrongKind([symbol].into()),
            result => result,
        };

        diagnostics = lookup
            .reference
            .and_then(|reference| lookup_diagnostic(&reference, DiagnosticNameKind::Value, &result))
            .map_or_else(DiagnosticBag::new, DiagnosticBag::single);

        // A longer path can still name a module, also when `using` declares only that module.
        if !matches!(result, MemberLookupResult::NotFound | MemberLookupResult::UndeclaredDependency) {
            break;
        }
    }

    Ok(DiagnosticResult::new(None, diagnostics))
}

fn bind_owner_path_lookup<C>(
    binding_context: &C,
    owner: AnySymbolId,
    path: &PathSyntax,
    access: NameAccess,
) -> BindingQueryResult<PathLookup, C::UpstreamError>
where
    C: BindingQueryContext + ?Sized,
{
    match path_references(path) {
        Some(references) => bind_owner_reference_lookup(binding_context, owner, references, access),
        None => Ok(PathLookup { result: malformed_lookup(), reference: None }),
    }
}

fn bind_owner_reference_lookup<C>(
    binding_context: &C,
    owner: AnySymbolId,
    references: Vec<NameReference>,
    access: NameAccess,
) -> BindingQueryResult<PathLookup, C::UpstreamError>
where
    C: BindingQueryContext + ?Sized,
{
    let Some(first) = references.first() else {
        return Ok(PathLookup { result: malformed_lookup(), reference: None });
    };

    let ordinary = lookup_surface_name(binding_context.symbols(), owner, first.text(), access);

    if let Some(module) = binding_context.symbols().containing_module(owner) {
        let components = references.iter().map(NameReference::text).collect::<Vec<_>>();

        if !super::dependency::lookup_dependency_declared(
            binding_context.symbols(),
            binding_context.declarations(),
            module.id(),
            &components,
            &ordinary,
        ) {
            return Ok(super::prefix::path_lookup(
                MemberLookupResult::UndeclaredDependency,
                references,
                0,
            ));
        }
    }

    let lookup = bind_remaining_path(
        binding_context.symbols(),
        None,
        access,
        references.clone(),
        ordinary,
        1,
        &mut |owner, name, access| binding_context.semantic_member_lookup(owner, name, access),
    )?;

    if !matches!(lookup.result, MemberLookupResult::NotFound) {
        return Ok(lookup);
    }

    let Some(module) = binding_context.symbols().containing_module(owner) else {
        return Ok(lookup);
    };

    let declarations = Some(binding_context.declarations());

    bind_module_reference_lookup(
        binding_context,
        module.id(),
        declarations,
        references,
        access,
        &mut |owner, name, access| binding_context.semantic_member_lookup(owner, name, access),
    )
}

pub(crate) fn bind_owner_path<C>(
    binding_context: &C,
    owner: AnySymbolId,
    path: &PathSyntax,
    access: NameAccess,
) -> BindingQueryResult<NameLookupResult<ResolvedName>, C::UpstreamError>
where
    C: BindingQueryContext + ?Sized,
{
    Ok(bind_owner_path_lookup(binding_context, owner, path, access)?.result)
}

/// Resolves one declaration path from its owner first, then its containing module.
pub fn bind_owner_surface_path<C>(
    binding_context: &C,
    owner: AnySymbolId,
    path: &PathSyntax,
    access: NameAccess,
) -> BindingQueryResult<DiagnosticResult<MemberLookupResult<AnySymbolId>>, C::UpstreamError>
where
    C: BindingQueryContext + ?Sized,
{
    let lookup = bind_owner_path_lookup(binding_context, owner, path, access)?;
    let result = surface_lookup(lookup.result);

    let diagnostics = lookup.reference.map_or_else(DiagnosticBag::new, |reference| {
        lookup_diagnostic(&reference, DiagnosticNameKind::Symbol, &result)
            .map_or_else(DiagnosticBag::new, DiagnosticBag::single)
    });

    Ok(DiagnosticResult::new(result, diagnostics))
}
