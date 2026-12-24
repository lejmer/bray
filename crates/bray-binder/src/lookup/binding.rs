use bray_symbols::{AnySymbolId, LocalScopeBoundary, LocalScopeId, MemberLookupResult, ModuleSymbolId, SymbolGraph};

use super::access::can_access_symbol;
use super::category::ResolvedName;
use super::path::NameAccess;
use crate::unit::BoundUnitLocalBuilder;

pub(super) type NameLookupResult<T> = MemberLookupResult<T, ResolvedName>;

pub(crate) fn lookup_unqualified_name(
    unit: &BoundUnitLocalBuilder,
    symbols: &SymbolGraph,
    scope: LocalScopeId,
    module: Option<ModuleSymbolId>,
    name: &str,
    access: NameAccess,
) -> NameLookupResult<ResolvedName> {
    match lookup_declared_name(unit, symbols, scope, name) {
        MemberLookupResult::NotFound => lookup_module_name(symbols, module, name, access),
        declared => declared,
    }
}

/// Looks up a name that the unit or a declaration around it declares, inside the module.
pub(super) fn lookup_declared_name(
    unit: &BoundUnitLocalBuilder,
    symbols: &SymbolGraph,
    scope: LocalScopeId,
    name: &str,
) -> NameLookupResult<ResolvedName> {
    let mut current = Some(scope);

    while let Some(scope) = current {
        if name == "result" {
            let result = unit.postcondition_result(scope);

            if let Some(result) = result {
                let is_recovered = unit.local_symbol_is_recovered(result.into());
                let result = ResolvedName::Local(result.into());

                return match is_recovered {
                    true => MemberLookupResult::Malformed(Box::new([result])),
                    false => MemberLookupResult::Found(result),
                };
            }
        }

        let locals = unit.local_symbols_named(scope, name);
        let surfaces = unit.surface_symbols_named(scope, name);

        if !locals.is_empty() || !surfaces.is_empty() {
            let mut has_recovered_local = false;

            for local in locals {
                if unit.local_symbol_is_recovered(*local) {
                    has_recovered_local = true;
                    break;
                }
            }

            let mut has_recovered_surface = false;

            for surface in surfaces {
                match symbols.symbol_is_recovered(*surface) {
                    Some(true) => {
                        has_recovered_surface = true;
                        break;
                    }
                    Some(false) => {}
                    None => {
                        panic!(
                            "local scope {scope:?} references surface symbol {surface:?} absent from its symbol graph"
                        );
                    }
                }
            }

            let candidates = locals
                .iter()
                .copied()
                .map(ResolvedName::Local)
                .chain(surfaces.iter().copied().map(ResolvedName::Surface))
                .collect::<Vec<_>>();

            if has_recovered_local || has_recovered_surface {
                return MemberLookupResult::Malformed(candidates.into_boxed_slice());
            }

            return match candidates.as_slice() {
                [candidate] => MemberLookupResult::Found(*candidate),
                _ => MemberLookupResult::Ambiguous(candidates.into_boxed_slice()),
            };
        }

        let boundary = unit.scope_boundary(scope);

        if boundary == LocalScopeBoundary::Callable {
            break;
        }

        current = unit.scope_parent(scope);
    }

    symbols
        .symbol_for_key(unit.key().declared_owner())
        .map(|owner| lookup_enclosing_declaration(symbols, owner, name))
        .unwrap_or(MemberLookupResult::NotFound)
}

/// Looks up a name that the module or the language declares.
pub(super) fn lookup_module_name(
    symbols: &SymbolGraph,
    module: Option<ModuleSymbolId>,
    name: &str,
    access: NameAccess,
) -> NameLookupResult<ResolvedName> {
    let module_lookup = module
        .map(|module| lookup_surface_name(symbols, module.into(), name, access))
        .unwrap_or(MemberLookupResult::NotFound);

    let ambient_lookup = lookup_surface_name(symbols, symbols.compiler_known_environment().id().into(), name, access);

    combine_name_lookups(module_lookup, ambient_lookup)
}

/// Keeps the names that the members of a declaration can use alone: its generic parameters and, when it has members of
/// its own, its constants.
pub(super) fn enclosing_value_name(
    lookup: NameLookupResult<ResolvedName>,
    associated_scope: bool,
) -> NameLookupResult<ResolvedName> {
    lookup.classify(|candidate| match candidate {
        ResolvedName::Surface(AnySymbolId::GenericTypeParameter(_) | AnySymbolId::GenericConstParameter(_)) => {
            Some(candidate)
        }
        ResolvedName::Surface(
            AnySymbolId::Constant(_) | AnySymbolId::TraitConstantMember(_) | AnySymbolId::TraitConstantFulfillment(_),
        ) if associated_scope => Some(candidate),
        ResolvedName::Local(_) | ResolvedName::Surface(_) => None,
    })
}

fn lookup_enclosing_declaration(
    symbols: &SymbolGraph,
    owner: AnySymbolId,
    name: &str,
) -> NameLookupResult<ResolvedName> {
    let mut current = Some(owner);

    while let Some(owner) = current {
        let associated_scope = matches!(
            owner,
            AnySymbolId::Struct(_)
                | AnySymbolId::Union(_)
                | AnySymbolId::Trait(_)
                | AnySymbolId::InherentImplementation(_)
                | AnySymbolId::NamedTraitImplementation(_)
                | AnySymbolId::UnnamedTraitImplementation(_)
        );

        let lookup = enclosing_value_name(
            lookup_surface_name(symbols, owner, name, NameAccess::Internal),
            associated_scope,
        );

        match lookup {
            MemberLookupResult::NotFound | MemberLookupResult::WrongKind(_) => {}
            result => return result,
        }

        current = symbols.containing_symbol(owner);
    }

    MemberLookupResult::NotFound
}

pub(crate) fn lookup_surface_name(
    symbols: &SymbolGraph,
    owner: AnySymbolId,
    name: &str,
    access: NameAccess,
) -> NameLookupResult<ResolvedName> {
    symbols
        .lookup_member_with_access(owner, name, |member, visibility| {
            access.allows(
                visibility,
                symbols.symbol_origin(member).expect("lookup candidate has a symbol origin"),
            ) && can_access_symbol(Some(symbols), None, member, access)
        })
        .map(ResolvedName::Surface, ResolvedName::Surface)
}

#[cfg(test)]
pub(super) fn lookup_member_index(
    index: &bray_symbols::MemberLookupIndex<AnySymbolId>,
    name: &str,
    is_accessible: impl FnMut(AnySymbolId, bray_symbols::MemberVisibility) -> bool,
) -> NameLookupResult<ResolvedName> {
    index
        .lookup_with_access(name, is_accessible)
        .map(ResolvedName::Surface, ResolvedName::Surface)
}

pub(crate) fn combine_name_lookups(
    first: NameLookupResult<ResolvedName>,
    second: NameLookupResult<ResolvedName>,
) -> NameLookupResult<ResolvedName> {
    if matches!(first, MemberLookupResult::UndeclaredDependency)
        || matches!(second, MemberLookupResult::UndeclaredDependency)
    {
        return MemberLookupResult::UndeclaredDependency;
    }

    let mut accessible = Vec::new();
    let mut inaccessible = Vec::new();
    let mut has_malformed = false;

    collect_lookup_candidates(first, &mut accessible, &mut inaccessible, &mut has_malformed);

    collect_lookup_candidates(second, &mut accessible, &mut inaccessible, &mut has_malformed);

    accessible.sort_unstable();
    accessible.dedup();
    inaccessible.sort_unstable();
    inaccessible.dedup();

    if has_malformed {
        return MemberLookupResult::Malformed(accessible.into_boxed_slice());
    }

    match accessible.as_slice() {
        [candidate] => MemberLookupResult::Found(*candidate),
        [] if inaccessible.is_empty() => MemberLookupResult::NotFound,
        [] => MemberLookupResult::Inaccessible(inaccessible.into_boxed_slice()),
        _ => MemberLookupResult::Ambiguous(accessible.into_boxed_slice()),
    }
}

fn collect_lookup_candidates(
    result: NameLookupResult<ResolvedName>,
    accessible: &mut Vec<ResolvedName>,
    inaccessible: &mut Vec<ResolvedName>,
    has_malformed: &mut bool,
) {
    match result {
        MemberLookupResult::Found(candidate) => accessible.push(candidate),
        MemberLookupResult::NotFound => {}
        MemberLookupResult::UndeclaredDependency => {
            panic!("dependency failure must be propagated before collecting name candidates");
        }
        MemberLookupResult::WrongKind(candidates) | MemberLookupResult::Ambiguous(candidates) => {
            accessible.extend(candidates)
        }
        MemberLookupResult::Inaccessible(candidates) => inaccessible.extend(candidates),
        MemberLookupResult::Malformed(candidates) => {
            *has_malformed = true;
            accessible.extend(candidates);
        }
    }
}

#[cfg(test)]
mod tests {
    use bray_symbols::LocalSymbolRegionId;

    use super::lookup_unqualified_name;
    use crate::lookup::NameAccess;
    use crate::unit::test_support::{builder, fixture};

    #[test]
    #[should_panic(expected = "absent from its symbol graph")]
    fn unqualified_lookup_exposes_unknown_surface_symbol() {
        let fixture = fixture();
        let mut unit = builder(&fixture, LocalSymbolRegionId::new(11));
        let scope = unit.root_scope();

        let symbol = bray_symbols::FunctionSymbolId::from_symbol_id(bray_symbols::SymbolId::new(u32::MAX));

        unit.insert_surface_name(
            scope,
            bray_symbols::SymbolName::try_new("value").expect("valid test name"),
            symbol.into(),
        );

        lookup_unqualified_name(&unit, &fixture.graph, scope, None, "value", NameAccess::Internal);
    }

    #[test]
    #[should_panic(expected = "belongs to another region")]
    fn unqualified_lookup_exposes_foreign_region_bug() {
        let fixture = fixture();
        let unit = builder(&fixture, LocalSymbolRegionId::new(11));
        let foreign = builder(&fixture, LocalSymbolRegionId::new(12));

        let _ =
            lookup_unqualified_name(&unit, &fixture.graph, foreign.root_scope(), None, "value", NameAccess::Internal);
    }
}
