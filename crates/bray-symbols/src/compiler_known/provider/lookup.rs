use std::collections::BTreeMap;

use bray_compiler_known::{CatalogDeclarationSurfaceSyntax, CatalogSurfaceElement};
use bray_syntax::SyntaxKind;

use super::CompilerKnownSymbolProvider;
use crate::{
    AnySymbolId, MemberEntry, MemberLookupIndex, MemberLookupResult, MemberValidity, MemberVisibility,
    NamedTypeSymbolId, SymbolKind, SymbolName,
};

pub(super) fn add_member_entry(
    entries: &mut BTreeMap<AnySymbolId, Vec<MemberEntry<AnySymbolId>>>,
    surface: &CatalogDeclarationSurfaceSyntax,
    symbol: AnySymbolId,
    owner: AnySymbolId,
) {
    if has_internal_visibility(surface) {
        return;
    }

    let Some(name) = member_name(surface, symbol.kind()) else {
        return;
    };

    entries.entry(owner).or_default().push(MemberEntry::new(
        symbol,
        name,
        MemberVisibility::Public,
        MemberValidity::Valid,
    ));
}

pub(super) fn build_member_indexes(
    entries: BTreeMap<AnySymbolId, Vec<MemberEntry<AnySymbolId>>>,
) -> BTreeMap<AnySymbolId, MemberLookupIndex<AnySymbolId>> {
    entries
        .into_iter()
        .map(|(owner, entries)| {
            let index = match MemberLookupIndex::new(entries) {
                Ok(index) => index,
                Err(_) => panic!("compiler-known member entries must have distinct identities"),
            };

            (owner, index)
        })
        .collect()
}

impl CompilerKnownSymbolProvider {
    /// Resolves a hidden type name for binding compiler-owned declaration surfaces.
    /// Ordinary source lookup does not consult this index.
    pub fn internal_type(&self, name: &str) -> Option<NamedTypeSymbolId> {
        self.internal_types.get(name).copied()
    }

    /// Returns the name of a hidden compiler-owned type, which has no ordinary member name.
    pub fn internal_type_name(&self, ty: NamedTypeSymbolId) -> Option<&SymbolName> {
        self.internal_types
            .iter()
            .find_map(|(name, internal)| (*internal == ty).then_some(name))
    }

    /// Returns one compiler-known member's ordinary name.
    pub fn member_name(&self, owner: AnySymbolId, member: AnySymbolId) -> Option<&SymbolName> {
        self.member_indexes.get(&owner).and_then(|index| index.name(member))
    }

    /// Returns the ordinary members of one compiler-known owner in enumeration order.
    pub fn members(&self, owner: AnySymbolId) -> &[MemberEntry<AnySymbolId>] {
        self.member_indexes.get(&owner).map_or(&[], MemberLookupIndex::members)
    }

    pub(crate) fn member_entry(&self, owner: AnySymbolId, member: AnySymbolId) -> Option<&MemberEntry<AnySymbolId>> {
        self.member_indexes.get(&owner).and_then(|index| index.entry(member))
    }

    /// Resolves one compiler-known ordinary member through caller-provided visibility policy.
    pub fn lookup_member_with_access(
        &self,
        owner: AnySymbolId,
        name: &str,
        is_accessible: impl FnMut(AnySymbolId, MemberVisibility) -> bool,
    ) -> MemberLookupResult<AnySymbolId> {
        self.member_indexes.get(&owner).map_or(MemberLookupResult::NotFound, |index| {
            index.lookup_with_access(name, is_accessible)
        })
    }
}

pub(super) fn internal_types(provider: &CompilerKnownSymbolProvider) -> BTreeMap<SymbolName, NamedTypeSymbolId> {
    let mut types = BTreeMap::new();

    for symbol in provider.declaration_symbols().values().copied() {
        let ty = match symbol {
            AnySymbolId::Struct(ty) => NamedTypeSymbolId::Struct(ty),
            AnySymbolId::Union(ty) => NamedTypeSymbolId::Union(ty),
            _ => continue,
        };

        let surface = provider
            .declaration_semantics_for_symbol(symbol)
            .expect("compiler-known type retains its declaration surface")
            .surface();

        if !has_internal_visibility(surface) {
            continue;
        }

        let name = member_name(surface, symbol.kind()).expect("compiler-known hidden type has a declaration name");

        assert!(
            types.insert(name.clone(), ty).is_none(),
            "compiler-owned hidden type names are unique: {name:?}"
        );
    }

    types
}

pub(super) fn member_name(surface: &CatalogDeclarationSurfaceSyntax, kind: SymbolKind) -> Option<SymbolName> {
    if matches!(
        kind,
        SymbolKind::InherentImplementation
            | SymbolKind::UnnamedTraitImplementation
            | SymbolKind::ImplementationOverload
            | SymbolKind::Constructor
            | SymbolKind::Finalizer
            | SymbolKind::Destructor
            | SymbolKind::ScopeEnter
            | SymbolKind::ScopeExit
            | SymbolKind::TraitFinalizerRequirement
            | SymbolKind::TraitDestructorRequirement
            | SymbolKind::TraitScopeEnterRequirement
            | SymbolKind::TraitScopeExitRequirement
            | SymbolKind::TraitScopeEnterFulfillment
            | SymbolKind::TraitScopeExitFulfillment
    ) {
        return None;
    }

    // The name is the first identifier outside the directives, which name themselves.
    let mut directives = 0_usize;

    surface.elements().iter().find_map(|element| match element {
        CatalogSurfaceElement::EnterNode(kind) => {
            directives += usize::from(is_directives(*kind));

            None
        }
        CatalogSurfaceElement::ExitNode(kind) => {
            directives -= usize::from(is_directives(*kind));

            None
        }
        CatalogSurfaceElement::Token(token) if token.is_identifier() && directives == 0 => {
            SymbolName::try_new(token.spelling())
        }
        CatalogSurfaceElement::Token(_) => None,
    })
}

const fn is_directives(kind: SyntaxKind) -> bool {
    matches!(
        kind,
        SyntaxKind::CallableDirectives
            | SyntaxKind::FunctionDirectives
            | SyntaxKind::ModuleDirectives
            | SyntaxKind::StaticDirectives
            | SyntaxKind::TypeDirectives
            | SyntaxKind::VariantDirectives
    )
}

fn has_internal_visibility(surface: &CatalogDeclarationSurfaceSyntax) -> bool {
    surface.elements().iter().any(|element| {
        matches!(
            element,
            CatalogSurfaceElement::Token(token) if token.is_internal_visibility()
        )
    })
}
