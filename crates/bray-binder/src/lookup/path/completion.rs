use std::collections::BTreeMap;

use bray_source::SourceSpan;
use bray_symbols::{AnySymbolId, MemberLookupResult, ModulePathKey, ModuleSymbol, ModuleSymbolId, SymbolName};

use super::super::binding::NameLookupResult;
use super::super::category::ResolvedName;
use super::super::diagnostic::NameReference;
use super::core::{NameAccess, bind_module_reference_lookup};
use super::member::lookup_member_name;
use super::prefix::compiler_known_module_for_owner;
use crate::{BindingQueryContext, BindingQueryResult};

/// Lists the names that a member access on the module or declaration `owner` resolves with `access`.
///
/// Each candidate is resolved through the lookup that binds a member access. The list holds the names
/// that lookup accepts, and also declarations it finds that have errors of their own. A child module is
/// listed whether or not a `using` declaration covers it yet. `span` locates the unfinished access.
pub fn member_name_candidates<C>(
    context: &C,
    owner: AnySymbolId,
    span: SourceSpan,
    access: NameAccess,
) -> BindingQueryResult<BTreeMap<SymbolName, AnySymbolId>, C::UpstreamError>
where
    C: BindingQueryContext + ?Sized,
{
    let mut candidates = BTreeMap::new();

    for name in member_names(context, owner)? {
        if candidates.contains_key(&name) {
            continue;
        }

        let reference = NameReference::declared(&name, span);

        let lookup = lookup_member_name(context, owner, &reference, access)?;

        if let Some(member) = offered_member(lookup.map(|member| ResolvedName::Surface(member.symbol()), |name| name)) {
            candidates.insert(name, member);
        }
    }

    Ok(candidates)
}

/// Lists the names that can follow `prefix` in a `using` or export path of `module`.
///
/// The prefix and each extended path are bound by the path binding that `using` declarations use, with
/// `members` resolving each member along the path. `span` locates the unfinished path.
pub fn module_path_candidates<C>(
    context: &C,
    module: ModuleSymbolId,
    prefix: &[SymbolName],
    span: SourceSpan,
    access: NameAccess,
    members: &mut impl FnMut(
        AnySymbolId,
        &str,
        NameAccess,
    ) -> BindingQueryResult<MemberLookupResult<AnySymbolId>, C::UpstreamError>,
) -> BindingQueryResult<BTreeMap<SymbolName, AnySymbolId>, C::UpstreamError>
where
    C: BindingQueryContext + ?Sized,
{
    let mut bind = |names: &mut dyn Iterator<Item = &SymbolName>| {
        // The unfinished path declares its own dependency.
        let references = names.map(|name| NameReference::declared(name, span)).collect();

        bind_module_reference_lookup(context, module, None, references, access, members).map(|lookup| lookup.result)
    };

    let Some(owner) = offered_member(bind(&mut prefix.iter())?) else {
        return Ok(BTreeMap::new());
    };

    let mut candidates = BTreeMap::new();

    for name in member_names(context, owner)? {
        if candidates.contains_key(&name) {
            continue;
        }

        let lookup = bind(&mut prefix.iter().chain([&name]))?;

        if let Some(member) = offered_member(lookup) {
            candidates.insert(name, member);
        }
    }

    Ok(candidates)
}

/// Returns the declaration a completion offers for one lookup.
///
/// A declaration that has errors of its own, such as the function being edited, is still offered.
fn offered_member(lookup: NameLookupResult<ResolvedName>) -> Option<AnySymbolId> {
    match lookup {
        MemberLookupResult::Found(ResolvedName::Surface(member)) => Some(member),
        MemberLookupResult::Found(ResolvedName::Local(_)) => None,
        MemberLookupResult::Malformed(candidates) => match *candidates {
            [ResolvedName::Surface(member)] => Some(member),
            _ => None,
        },
        MemberLookupResult::NotFound
        | MemberLookupResult::UndeclaredDependency
        | MemberLookupResult::WrongKind(_)
        | MemberLookupResult::Ambiguous(_)
        | MemberLookupResult::Inaccessible(_) => None,
    }
}

/// Lists the names that may follow `owner` in a path: its ordinary members, those of its compiler-known
/// counterpart, its child modules and its re-exports.
fn member_names<C>(context: &C, owner: AnySymbolId) -> BindingQueryResult<Vec<SymbolName>, C::UpstreamError>
where
    C: BindingQueryContext + ?Sized,
{
    let symbols = context.symbols();
    let imported_symbols = context.imported_symbols()?;

    let mut names = if symbols.symbol_key(owner).is_some() {
        symbols
            .members(owner)
            .iter()
            .map(|member| member.name().clone())
            .collect::<Vec<_>>()
    } else {
        imported_symbols
            .map(|imported| imported.members(owner).iter().map(|member| member.name().clone()).collect())
            .unwrap_or_default()
    };

    if let Some(compiler_known) = compiler_known_module_for_owner(symbols, imported_symbols, owner) {
        names.extend(
            symbols
                .members(compiler_known.into())
                .iter()
                .map(|member| member.name().clone()),
        );
    }

    if let AnySymbolId::Module(module) = owner {
        let path = symbols
            .module(module)
            .or_else(|| imported_symbols.and_then(|imported| imported.module(module)))
            .map(ModuleSymbol::path);

        if let Some(path) = path {
            let modules = symbols
                .modules()
                .iter()
                .chain(imported_symbols.into_iter().flat_map(|imported| imported.modules()));

            names.extend(modules.filter_map(|child| child_segment(path, child.path())));
        }

        if symbols.symbol_origin(owner) == Some(bray_symbols::SymbolOrigin::Source) {
            let surface = context.module_surface(module)?;

            names.extend(surface.value().re_exports().iter().map(|re_export| re_export.name().clone()));
        }
    }

    Ok(names)
}

/// Returns the path segment that follows `parent` in `path`, when `path` lies below `parent`.
fn child_segment(parent: &ModulePathKey, path: &ModulePathKey) -> Option<SymbolName> {
    let mut segments = path.segments();

    if !parent.segments().all(|segment| segments.next() == Some(segment)) {
        return None;
    }

    segments.next().and_then(SymbolName::try_new)
}
