use std::collections::{BTreeMap, BTreeSet};

use bray_compiler_known::{
    COMPILER_KNOWN_CATALOG, CatalogScopeLocation, CompilerKnownCatalog, CompilerKnownDeclarationDescriptor,
    CompilerKnownDeclarationId, CompilerKnownDeclarationKey, CompilerKnownDeclarationOwner, CompilerKnownScopeKey,
};

use super::super::{
    CompilerKnownDeclarationSemantics, CompilerKnownSemanticKey, CompilerKnownSymbolBuildError,
    CompilerKnownSymbolRoleRegistry,
};
use super::lookup::{add_member_entry, build_member_indexes};
use super::signature::{CompilerKnownSignatureSymbols, allocate_signature_symbols, order_completion_children};
use super::support::required_declaration_value;
use super::validation::{resolve_declaration_symbol_kinds, validate_scope_id};
use crate::allocator::SymbolIdAllocator;
use crate::build::declaration_symbol_id;
use crate::collection::TypedSymbolRecords;
use crate::record::{
    CompilerKnownEnvironmentSymbol, DeclarationSymbolIdentity, ModuleSymbol, ModuleSymbolInput,
    ReceiverParameterSymbol, for_each_declaration_symbol,
};
use crate::relationship::{ModuleRelationships, RelationshipIndex};
use crate::{
    AnySymbolId, CompilerKnownEnvironmentSymbolId, ConstantSymbolId, ExactSymbolId, MemberEntry, MemberLookupIndex,
    MemberValidity, MemberVisibility, ModuleOwnerId, ModulePathKey, ModuleSymbolId, NamedTypeSymbolId,
    ReceiverParameterSymbolId, SymbolId, SymbolKey, SymbolKind, SymbolName, SymbolOrigin, SymbolProvider,
    SymbolRootKey,
};

const HEAP_STORAGE_POLICY_KEY: &str = "Heap";

/// The symbol identity materialized for one compiler-known scope descriptor.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum CompilerKnownScopeSymbolId {
    /// The ambient scope is the compiler-known environment root itself.
    Environment(CompilerKnownEnvironmentSymbolId),
    /// A path scope is an ordinary compiler-known module.
    Module(ModuleSymbolId),
}

impl CompilerKnownScopeSymbolId {
    pub(in crate::compiler_known) fn into_any(self) -> AnySymbolId {
        match self {
            Self::Environment(id) => id.into(),
            Self::Module(id) => id.into(),
        }
    }
}

macro_rules! define_compiler_known_records {
    ($($record:ident, $id:ident, $variant:ident, $singular:ident, $plural:ident, $relationships:ty;)+) => {
        #[derive(Clone, Debug, Eq, Hash, PartialEq)]
        enum CompilerKnownRecord {
            $($variant(crate::$record),)+
        }

        impl CompilerKnownRecord {
            fn new(
                id: AnySymbolId,
                identity: DeclarationSymbolIdentity,
                relationships: &RelationshipIndex,
            ) -> Option<Self> {
                match id {
                    $(
                        AnySymbolId::$variant(id) => {
                            crate::$record::new(id, identity, relationships).map(Self::$variant)
                        }
                    )+
                    _ => None,
                }
            }

            fn id(&self) -> AnySymbolId {
                match self {
                    $(Self::$variant(record) => record.id().into(),)+
                }
            }

            fn key(&self) -> &SymbolKey {
                match self {
                    $(Self::$variant(record) => record.key(),)+
                }
            }
        }

        $(
            impl CompilerKnownSymbolProvider {
                pub(crate) fn $plural(&self) -> Vec<crate::$record> {
                    self.records
                        .values()
                        .filter_map(|record| match record {
                            CompilerKnownRecord::$variant(record) => Some(record.clone()),
                            _ => None,
                        })
                        .collect()
                }
            }

            impl SymbolProvider<crate::$id> for CompilerKnownSymbolProvider {
                fn symbol(&self, id: crate::$id) -> Option<&crate::$record> {
                    match self.records.get(&id.symbol_id())? {
                        CompilerKnownRecord::$variant(record) => Some(record),
                        _ => None,
                    }
                }
            }
        )+
    };
}

for_each_declaration_symbol!(define_compiler_known_records);

/// Immutable provider for generated compiler-known symbols and semantics.
///
/// Its identities come from canonical catalog tables, so one instance can be shared across
/// compilation snapshots in the same process.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct CompilerKnownSymbolProvider {
    catalog: &'static CompilerKnownCatalog,
    environment: CompilerKnownEnvironmentSymbol,
    modules: TypedSymbolRecords<ModuleSymbolId, ModuleSymbol>,
    scope_symbols: BTreeMap<CompilerKnownScopeKey, CompilerKnownScopeSymbolId>,
    declaration_symbols: BTreeMap<CompilerKnownDeclarationKey, AnySymbolId>,
    symbol_keys: BTreeMap<SymbolKey, AnySymbolId>,
    declaration_descriptors: BTreeMap<SymbolId, CompilerKnownDeclarationId>,
    target_properties: BTreeMap<bray_target::TargetPropertyKind, ConstantSymbolId>,
    symbol_target_properties: BTreeMap<ConstantSymbolId, bray_target::TargetPropertyKind>,
    role_registry: CompilerKnownSymbolRoleRegistry,
    pub(super) member_indexes: BTreeMap<AnySymbolId, MemberLookupIndex<AnySymbolId>>,
    pub(super) internal_types: BTreeMap<SymbolName, NamedTypeSymbolId>,
    completion_children: BTreeMap<AnySymbolId, Box<[AnySymbolId]>>,
    receivers: TypedSymbolRecords<ReceiverParameterSymbolId, ReceiverParameterSymbol>,
    records: BTreeMap<SymbolId, CompilerKnownRecord>,
    next_symbol_index: usize,
}

type DeclarationSymbolMaps = (
    BTreeMap<CompilerKnownDeclarationKey, AnySymbolId>,
    BTreeMap<CompilerKnownDeclarationId, AnySymbolId>,
);

struct BuiltCompilerKnownDeclarations {
    records: BTreeMap<SymbolId, CompilerKnownRecord>,
    relationships: RelationshipIndex,
    member_indexes: BTreeMap<AnySymbolId, MemberLookupIndex<AnySymbolId>>,
    receivers: Vec<ReceiverParameterSymbol>,
    signature_completion_children: BTreeMap<AnySymbolId, Box<[AnySymbolId]>>,
}

impl CompilerKnownSymbolProvider {
    /// Constructs a shareable provider from checked-in generated catalog tables.
    pub fn build() -> Result<Self, CompilerKnownSymbolBuildError> {
        Self::build_from_catalog(&COMPILER_KNOWN_CATALOG)
    }

    fn build_from_catalog(catalog: &'static CompilerKnownCatalog) -> Result<Self, CompilerKnownSymbolBuildError> {
        let mut allocator = SymbolIdAllocator::new();

        let environment_id = CompilerKnownEnvironmentSymbolId::from_symbol_id(allocator.next()?);

        let BuiltCompilerKnownScopes { scope_symbols, modules, module_members } =
            build_scopes(catalog, environment_id, &mut allocator)?;

        let declaration_kinds = resolve_declaration_symbol_kinds(catalog)?;

        let (declaration_symbols, descriptor_symbols) =
            allocate_declarations(catalog, &declaration_kinds, &mut allocator)?;

        let declaration_keys = declaration_keys(catalog, &descriptor_symbols)?;

        let signature_symbols =
            allocate_signature_symbols(catalog, &descriptor_symbols, &declaration_keys, &mut allocator)?;

        let declarations = build_declarations(
            catalog,
            &scope_symbols,
            &descriptor_symbols,
            &declaration_symbols,
            declaration_keys,
            signature_symbols,
            module_members,
        )?;

        let BuiltCompilerKnownDeclarations {
            records,
            relationships,
            member_indexes,
            receivers,
            signature_completion_children,
        } = declarations;

        let super::target::TargetPropertySymbols {
            properties: target_properties,
            symbols: symbol_target_properties,
        } = super::target::build_target_properties(&declaration_symbols)?;

        let role_registry = CompilerKnownSymbolRoleRegistry::build(catalog, &descriptor_symbols)?;

        let modules = modules
            .into_iter()
            .map(|module| {
                let module_relationships = ModuleRelationships::new(module.id().into(), &relationships);

                module.with_relationships(module_relationships)
            })
            .collect();

        let modules = TypedSymbolRecords::new(modules, ModuleSymbol::id);
        let module_ids = modules.records().iter().map(ModuleSymbol::id).collect();

        // Record construction still needs the relationship index after completion takes ownership
        // of an independently mutable child map.
        let completion_children = relationships.clone().into_completion_children();

        let mut completion_children = order_completion_children(completion_children, signature_completion_children);

        let mut environment_children = modules
            .records()
            .iter()
            .map(ModuleSymbol::id)
            .map(Into::into)
            .collect::<Vec<_>>();

        environment_children.extend(match completion_children.remove(&AnySymbolId::from(environment_id)) {
            Some(children) => children,
            None => Box::new([]),
        });

        completion_children.insert(environment_id.into(), environment_children.into_boxed_slice());

        let symbol_keys = records
            .values()
            .map(|record| (record.key().clone(), record.id()))
            .chain(receivers.iter().map(|receiver| (receiver.key().clone(), receiver.id().into())))
            .collect();

        let receivers = TypedSymbolRecords::new(receivers, ReceiverParameterSymbol::id);

        let environment = CompilerKnownEnvironmentSymbol::new(
            environment_id,
            SymbolKey::compiler_known_environment(),
            module_ids,
            ModuleRelationships::new(environment_id.into(), &relationships),
        );

        let mut provider = Self {
            catalog,
            environment,
            modules,
            scope_symbols,
            declaration_symbols,
            symbol_keys,
            declaration_descriptors: descriptor_symbols
                .iter()
                .map(|(descriptor, symbol)| (symbol.symbol_id(), *descriptor))
                .collect(),
            target_properties,
            symbol_target_properties,
            role_registry,
            member_indexes,
            internal_types: BTreeMap::new(),
            completion_children,
            receivers,
            records,
            next_symbol_index: allocator.next_index(),
        };

        provider.internal_types = super::lookup::internal_types(&provider);

        Ok(provider)
    }

    /// Returns the dedicated compiler-known environment root.
    pub const fn environment(&self) -> &CompilerKnownEnvironmentSymbol {
        &self.environment
    }

    /// Returns compiler-known module records in canonical scope order.
    pub fn modules(&self) -> &[ModuleSymbol] {
        self.modules.records()
    }

    /// Returns the symbol represented by a stable compiler-known scope key.
    pub fn scope_symbol(&self, key: &CompilerKnownScopeKey) -> Option<CompilerKnownScopeSymbolId> {
        self.scope_symbols.get(key).copied()
    }

    /// Returns the complete stable scope-key map for compilation infrastructure.
    pub const fn scope_symbols(&self) -> &BTreeMap<CompilerKnownScopeKey, CompilerKnownScopeSymbolId> {
        &self.scope_symbols
    }

    /// Returns the exact ordinary symbol identity represented by a stable declaration key.
    pub fn declaration_symbol<I: ExactSymbolId>(&self, key: &CompilerKnownDeclarationKey) -> Option<I> {
        I::try_from_any(*self.declaration_symbols.get(key)?)
    }

    /// Returns the compiler-known default heap storage-policy type.
    pub fn heap_storage_policy(&self) -> Option<crate::StructSymbolId> {
        let key = CompilerKnownDeclarationKey::try_new(HEAP_STORAGE_POLICY_KEY)?;

        self.declaration_symbol(&key)
    }

    /// Returns the compiler-known constant exposing one language target property.
    pub fn target_property_symbol(&self, property: bray_target::TargetPropertyKind) -> Option<ConstantSymbolId> {
        self.target_properties.get(&property).copied()
    }

    /// Returns the language target property exposed by a compiler-known constant.
    pub fn symbol_target_property(&self, symbol: ConstantSymbolId) -> Option<bray_target::TargetPropertyKind> {
        self.symbol_target_properties.get(&symbol).copied()
    }

    pub(in crate::compiler_known) fn untyped_declaration_symbol(
        &self,
        key: &CompilerKnownDeclarationKey,
    ) -> Option<AnySymbolId> {
        self.declaration_symbols.get(key).copied()
    }

    /// Returns the stable key of a declaration.
    pub fn declaration_key(&self, symbol: AnySymbolId) -> Option<&'static CompilerKnownDeclarationKey> {
        let declaration = self.declaration_id(symbol)?;

        self.catalog
            .compiler_known_declaration(declaration)
            .map(|descriptor| descriptor.key())
    }

    /// Returns the complete stable declaration-key map for compilation infrastructure.
    pub const fn declaration_symbols(&self) -> &BTreeMap<CompilerKnownDeclarationKey, AnySymbolId> {
        &self.declaration_symbols
    }

    /// Returns every declaration-surface symbol by its stable compiler-known key.
    pub const fn symbol_keys(&self) -> &BTreeMap<SymbolKey, AnySymbolId> {
        &self.symbol_keys
    }

    /// Returns stable typed routes for compiler-known semantic roles.
    pub const fn role_registry(&self) -> &CompilerKnownSymbolRoleRegistry {
        &self.role_registry
    }

    /// Creates a typed semantic key when a declaration has the requested ordinary symbol kind.
    pub fn semantic_key<I: ExactSymbolId>(
        &self,
        key: &CompilerKnownDeclarationKey,
    ) -> Option<CompilerKnownSemanticKey<I>> {
        let symbol = self.declaration_symbol::<I>(key)?;
        let declaration = *self.declaration_descriptors.get(&symbol.symbol_id())?;

        Some(CompilerKnownSemanticKey::new(declaration))
    }

    /// Resolves immutable descriptor-backed semantics for one validated typed request.
    pub fn declaration_semantics<I: ExactSymbolId>(
        &self,
        key: CompilerKnownSemanticKey<I>,
    ) -> Option<CompilerKnownDeclarationSemantics<'static>> {
        let descriptor = self.catalog.compiler_known_declaration(key.declaration())?;
        let symbol = self.declaration_symbols.get(descriptor.key())?;

        if symbol.kind() != I::KIND {
            return None;
        }

        let surface = self.catalog.declaration_surface(descriptor.surface())?;

        Some(CompilerKnownDeclarationSemantics::new(descriptor, surface))
    }

    /// Resolves descriptor-backed semantics for one independently cataloged symbol.
    pub fn declaration_semantics_for_symbol(
        &self,
        symbol: AnySymbolId,
    ) -> Option<CompilerKnownDeclarationSemantics<'static>> {
        let declaration = *self.declaration_descriptors.get(&symbol.symbol_id())?;
        let descriptor = self.catalog.compiler_known_declaration(declaration)?;
        let surface = self.catalog.declaration_surface(descriptor.surface())?;

        Some(CompilerKnownDeclarationSemantics::new(descriptor, surface))
    }

    pub(crate) const fn next_symbol_index(&self) -> usize {
        self.next_symbol_index
    }

    /// Returns the syntax of every built-in declaration.
    pub fn declaration_syntax() -> bray_syntax::GeneratedSyntax {
        let surfaces = COMPILER_KNOWN_CATALOG.declaration_surfaces();

        bray_syntax::GeneratedSyntax::new(
            surfaces.iter().map(|surface| (surface.source_id(), surface.node_count())),
            |source_id| {
                COMPILER_KNOWN_CATALOG
                    .declaration_surface_with_source(source_id)
                    .expect("generated syntax only asks for the surfaces that describe it")
                    .syntax_fragment()
                    .unwrap_or_else(|cause| panic!("a catalog surface has valid preparsed syntax: cause={cause:?}"))
            },
        )
    }

    pub(in crate::compiler_known) const fn catalog(&self) -> &'static CompilerKnownCatalog {
        self.catalog
    }

    pub(crate) fn completion_children(&self, symbol: AnySymbolId) -> &[AnySymbolId] {
        self.completion_children.get(&symbol).map_or(&[], Box::as_ref)
    }

    pub(crate) fn receivers(&self) -> Vec<ReceiverParameterSymbol> {
        self.receivers.records().to_vec()
    }

    pub(in crate::compiler_known) fn declaration_id(&self, symbol: AnySymbolId) -> Option<CompilerKnownDeclarationId> {
        self.declaration_descriptors.get(&symbol.symbol_id()).copied()
    }
}

impl SymbolProvider<CompilerKnownEnvironmentSymbolId> for CompilerKnownSymbolProvider {
    fn symbol(&self, id: CompilerKnownEnvironmentSymbolId) -> Option<&CompilerKnownEnvironmentSymbol> {
        (self.environment.id() == id).then_some(&self.environment)
    }
}

impl SymbolProvider<ModuleSymbolId> for CompilerKnownSymbolProvider {
    fn symbol(&self, id: ModuleSymbolId) -> Option<&ModuleSymbol> {
        self.modules.get(id)
    }
}

impl SymbolProvider<ReceiverParameterSymbolId> for CompilerKnownSymbolProvider {
    fn symbol(&self, id: ReceiverParameterSymbolId) -> Option<&ReceiverParameterSymbol> {
        self.receivers.get(id)
    }
}

struct BuiltCompilerKnownScopes {
    scope_symbols: BTreeMap<CompilerKnownScopeKey, CompilerKnownScopeSymbolId>,
    modules: Vec<ModuleSymbol>,
    module_members: BTreeMap<AnySymbolId, Vec<MemberEntry<AnySymbolId>>>,
}

fn build_scopes(
    catalog: &CompilerKnownCatalog,
    environment: CompilerKnownEnvironmentSymbolId,
    allocator: &mut SymbolIdAllocator,
) -> Result<BuiltCompilerKnownScopes, CompilerKnownSymbolBuildError> {
    let mut scope_symbols = BTreeMap::new();
    let mut has_ambient = false;
    let mut module_paths = BTreeSet::new();

    // Scope keys and module paths retain shared catalog text in both indexes and symbol records.
    for (index, scope) in catalog.compiler_known_scopes().iter().enumerate() {
        validate_scope_id(index, scope.id())?;

        match scope.location() {
            CatalogScopeLocation::Ambient => {
                if has_ambient {
                    return Err(CompilerKnownSymbolBuildError::DuplicateAmbientScope { duplicate: scope.id() });
                }

                has_ambient = true;

                scope_symbols.insert(scope.key().clone(), CompilerKnownScopeSymbolId::Environment(environment));
            }
            CatalogScopeLocation::Module(path) => {
                let segments = path.segments().collect::<Vec<_>>();

                for length in 1..=segments.len() {
                    // Catalog paths hold one or more catalog identifiers, so every prefix is a module path.
                    let path = ModulePathKey::try_new(segments[..length].iter().copied())
                        .unwrap_or_else(|error| panic!("catalog scope {:?} path prefix: {error:?}", scope.id()));

                    module_paths.insert(path);
                }
            }
        }
    }

    if !has_ambient {
        return Err(CompilerKnownSymbolBuildError::MissingAmbientScope);
    }

    let mut module_ids = BTreeMap::new();
    let mut modules = Vec::new();

    for path in module_paths {
        let id = ModuleSymbolId::from_symbol_id(allocator.next()?);
        let key = SymbolKey::module(SymbolRootKey::CompilerKnownEnvironment, path.clone());

        module_ids.insert(path.clone(), id);

        modules.push(ModuleSymbol::new(ModuleSymbolInput {
            id,
            key,
            owner: ModuleOwnerId::from(environment),
            path,
            origin: SymbolOrigin::CompilerKnown,
            visibility: MemberVisibility::Public,
            declarations: Box::new([]),
            module_parts: Box::new([]),
            is_recovered: false,
        }));
    }

    let mut module_members = BTreeMap::new();

    for module in &modules {
        let segments = module.path().segments().collect::<Vec<_>>();

        let Some(name) = segments.last().copied().and_then(SymbolName::try_new) else {
            return Err(CompilerKnownSymbolBuildError::InvalidModuleHierarchy);
        };

        let owner = match segments.split_last() {
            Some((_, [])) => AnySymbolId::from(environment),
            Some((_, parent)) => {
                let parent = ModulePathKey::try_new(parent.iter().copied())
                    .unwrap_or_else(|error| panic!("catalog module parent path: {error:?}"));

                module_ids
                    .get(&parent)
                    .copied()
                    .map(AnySymbolId::from)
                    .ok_or(CompilerKnownSymbolBuildError::InvalidModuleHierarchy)?
            }
            None => return Err(CompilerKnownSymbolBuildError::InvalidModuleHierarchy),
        };

        module_members.entry(owner).or_insert_with(Vec::new).push(MemberEntry::new(
            module.id().into(),
            name,
            MemberVisibility::Public,
            MemberValidity::Valid,
        ));
    }

    for scope in catalog.compiler_known_scopes() {
        let CatalogScopeLocation::Module(path) = scope.location() else {
            continue;
        };

        let path = ModulePathKey::try_new(path.segments())
            .unwrap_or_else(|error| panic!("catalog scope {:?} path: {error:?}", scope.id()));

        let symbol = module_ids
            .get(&path)
            .copied()
            .map(CompilerKnownScopeSymbolId::Module)
            .ok_or(CompilerKnownSymbolBuildError::InvalidModulePath { scope: scope.id() })?;

        scope_symbols.insert(scope.key().clone(), symbol);
    }

    Ok(BuiltCompilerKnownScopes { scope_symbols, modules, module_members })
}

fn allocate_declarations(
    catalog: &CompilerKnownCatalog,
    declaration_kinds: &BTreeMap<CompilerKnownDeclarationId, SymbolKind>,
    allocator: &mut SymbolIdAllocator,
) -> Result<DeclarationSymbolMaps, CompilerKnownSymbolBuildError> {
    let mut stable_symbols = BTreeMap::new();
    let mut descriptor_symbols = BTreeMap::new();

    for descriptor in catalog.compiler_known_declarations() {
        let kind = required_declaration_value(declaration_kinds, descriptor.id()).copied()?;

        let raw_id = allocator.next()?;

        let Some(symbol) = declaration_symbol_id(raw_id, kind) else {
            return Err(CompilerKnownSymbolBuildError::InvalidDeclarationSurface { declaration: descriptor.id() });
        };

        stable_symbols.insert(descriptor.key().clone(), symbol);
        descriptor_symbols.insert(descriptor.id(), symbol);
    }

    Ok((stable_symbols, descriptor_symbols))
}

fn declaration_keys(
    catalog: &CompilerKnownCatalog,
    descriptor_symbols: &BTreeMap<CompilerKnownDeclarationId, AnySymbolId>,
) -> Result<BTreeMap<CompilerKnownDeclarationId, SymbolKey>, CompilerKnownSymbolBuildError> {
    let mut keys = BTreeMap::new();

    for descriptor in catalog.compiler_known_declarations() {
        let symbol = required_declaration_value(descriptor_symbols, descriptor.id())?;

        let Some(key) = SymbolKey::compiler_known_declaration(descriptor.key().clone(), symbol.kind()) else {
            return Err(CompilerKnownSymbolBuildError::InvalidDeclarationSurface { declaration: descriptor.id() });
        };

        keys.insert(descriptor.id(), key);
    }

    Ok(keys)
}

fn build_declarations(
    catalog: &CompilerKnownCatalog,
    scopes: &BTreeMap<CompilerKnownScopeKey, CompilerKnownScopeSymbolId>,
    descriptor_symbols: &BTreeMap<CompilerKnownDeclarationId, AnySymbolId>,
    stable_symbols: &BTreeMap<CompilerKnownDeclarationKey, AnySymbolId>,
    mut declaration_keys: BTreeMap<CompilerKnownDeclarationId, SymbolKey>,
    signature_symbols: CompilerKnownSignatureSymbols,
    mut member_entries: BTreeMap<AnySymbolId, Vec<MemberEntry<AnySymbolId>>>,
) -> Result<BuiltCompilerKnownDeclarations, CompilerKnownSymbolBuildError> {
    let CompilerKnownSignatureSymbols {
        declarations: signature_declarations,
        receivers,
        completion_children,
    } = signature_symbols;

    let mut relationships = RelationshipIndex::new(SymbolId::new(0));
    let mut identities = Vec::new();

    for descriptor in catalog.compiler_known_declarations() {
        let symbol = required_declaration_value(descriptor_symbols, descriptor.id()).copied()?;

        let owner = declaration_owner(catalog, descriptor, scopes, descriptor_symbols)?;

        let origin = if descriptor.implementation_hook().is_some() {
            SymbolOrigin::CompilerProvided
        } else {
            SymbolOrigin::CompilerKnown
        };

        let Some(key) = declaration_keys.remove(&descriptor.id()) else {
            return Err(CompilerKnownSymbolBuildError::InvalidDeclarationKind {
                declaration: descriptor.id(),
                catalog_kind: descriptor.kind(),
                owner_kind: owner.kind(),
            });
        };

        let Some(surface) = catalog.declaration_surface(descriptor.surface()) else {
            return Err(CompilerKnownSymbolBuildError::InvalidDeclarationSurface { declaration: descriptor.id() });
        };

        let surface_matches = surface.kind() == descriptor.kind()
            || descriptor.kind() == bray_compiler_known::CatalogDeclarationKind::TrustedCapability
                && surface.kind() == bray_compiler_known::CatalogDeclarationKind::Predicate;

        if !surface_matches || stable_symbols.get(descriptor.key()) != Some(&symbol) {
            return Err(CompilerKnownSymbolBuildError::InvalidDeclarationSurface { declaration: descriptor.id() });
        }

        relationships.add_symbol(symbol, owner);

        let signature = surface.signature();

        if signature.is_mutable() {
            relationships.allow_mutation(symbol);
        }

        if signature.is_positional() {
            relationships.allow_positional(symbol);
        }

        add_member_entry(&mut member_entries, surface, symbol, owner);

        identities.push((
            descriptor.id(),
            symbol,
            DeclarationSymbolIdentity::compiler_known(key, owner, descriptor.id(), descriptor.surface(), origin),
        ));
    }

    for (declaration, symbol, identity) in signature_declarations {
        relationships.add_symbol(symbol, identity.containing_symbol());

        // As in source, a generic parameter is a name in the scope of the declaration it belongs to.
        if matches!(
            symbol,
            AnySymbolId::GenericTypeParameter(_) | AnySymbolId::GenericConstParameter(_)
        ) && let Some(name) = identity.inferred_name()
        {
            member_entries
                .entry(identity.containing_symbol())
                .or_default()
                .push(MemberEntry::new(
                    symbol,
                    name.clone(),
                    MemberVisibility::Public,
                    MemberValidity::Valid,
                ));
        }

        identities.push((declaration, symbol, identity));
    }

    for receiver in &receivers {
        relationships.add_symbol(receiver.id().into(), receiver.owner().into_any());
    }

    let mut records = BTreeMap::new();

    for (declaration, symbol, identity) in identities {
        let Some(record) = CompilerKnownRecord::new(symbol, identity, &relationships) else {
            return Err(CompilerKnownSymbolBuildError::InvalidDeclarationSurface { declaration });
        };

        records.insert(symbol.symbol_id(), record);
    }

    let member_indexes = build_member_indexes(member_entries);
    let mut signature_completion_children = BTreeMap::new();

    for (declaration, children) in completion_children {
        let owner = required_declaration_value(descriptor_symbols, declaration).copied()?;

        signature_completion_children.insert(owner, children);
    }

    Ok(BuiltCompilerKnownDeclarations {
        records,
        relationships,
        member_indexes,
        receivers,
        signature_completion_children,
    })
}

fn declaration_owner(
    catalog: &CompilerKnownCatalog,
    descriptor: &CompilerKnownDeclarationDescriptor,
    scopes: &BTreeMap<CompilerKnownScopeKey, CompilerKnownScopeSymbolId>,
    declarations: &BTreeMap<CompilerKnownDeclarationId, AnySymbolId>,
) -> Result<AnySymbolId, CompilerKnownSymbolBuildError> {
    match descriptor.owner() {
        CompilerKnownDeclarationOwner::Scope(scope_id) => {
            let Some(scope) = catalog.compiler_known_scope(scope_id) else {
                return Err(CompilerKnownSymbolBuildError::MissingScopeOwner {
                    declaration: descriptor.id(),
                    scope: scope_id,
                });
            };

            let Some(symbol) = scopes.get(scope.key()) else {
                return Err(CompilerKnownSymbolBuildError::MissingScopeOwner {
                    declaration: descriptor.id(),
                    scope: scope_id,
                });
            };

            Ok(symbol.into_any())
        }
        CompilerKnownDeclarationOwner::Declaration(owner) => declarations
            .get(&owner)
            .copied()
            .ok_or(CompilerKnownSymbolBuildError::MissingDeclarationOwner { declaration: descriptor.id(), owner }),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use bray_compiler_known::COMPILER_KNOWN_CATALOG;
    use bray_target::TargetPropertyKind;

    use crate::compiler_known::test_support::{build_provider, declaration_key, scope_key, struct_id};
    use crate::{
        CallablePosition, CompilerKnownScopeSymbolId, CompilerKnownSymbolProvider, FunctionSymbolId, StructSymbolId,
        SymbolKind, SymbolOrigin, SymbolProvider, TrustedCapabilitySymbolId, UnionPayloadFieldSymbolId,
    };

    #[test]
    fn generated_catalog_builds_deterministic_typed_symbols() {
        let first = build_provider();
        let second = build_provider();

        assert_eq!(first, second);
        assert_eq!(first.environment().id().symbol_id().raw(), 0);

        let bool_key = declaration_key("Bool");

        let Some(bool_id) = first.declaration_symbol::<StructSymbolId>(&bool_key) else {
            panic!("Bool must have a compiler-known symbol");
        };

        assert_eq!(bool_id.kind(), SymbolKind::Struct);
    }

    #[test]
    fn declaration_syntax_numbers_all_nodes_without_gaps() {
        let syntax = CompilerKnownSymbolProvider::declaration_syntax();
        let mut ordinals = Vec::new();

        for fragment in syntax.fragments() {
            bray_syntax::walk_syntax_node(&fragment.root(), |event| {
                if let bray_syntax::SyntaxWalkEvent::EnterNode(node) = event {
                    ordinals.extend(syntax.node_ordinal(
                        node.source().source_id(),
                        node.kind(),
                        node.source().layout().stable_full_range(node.full_range()),
                        node.is_recovered(),
                    ));
                }

                bray_syntax::SyntaxWalkControl::Continue
            });
        }

        assert!(ordinals.iter().copied().eq(0..ordinals.len()));
    }

    #[test]
    fn stable_scope_and_declaration_keys_recover_only_exact_categories() {
        let provider = build_provider();
        let ambient = scope_key("Ambient");

        assert_eq!(
            provider.scope_symbol(&ambient),
            Some(CompilerKnownScopeSymbolId::Environment(provider.environment().id()))
        );

        assert_eq!(provider.scope_symbol(&scope_key("Missing")), None);

        assert_eq!(
            provider.scope_symbols().len(),
            COMPILER_KNOWN_CATALOG.compiler_known_scopes().len()
        );

        let bool_key = declaration_key("Bool");

        assert!(provider.semantic_key::<StructSymbolId>(&bool_key).is_some());
        assert_eq!(provider.semantic_key::<FunctionSymbolId>(&bool_key), None);

        assert_eq!(provider.declaration_symbol::<StructSymbolId>(&declaration_key("Missing")), None);

        let raw_memory = declaration_key("RawMemoryCapability");

        assert!(provider.declaration_symbol::<TrustedCapabilitySymbolId>(&raw_memory).is_some());

        assert_eq!(provider.declaration_symbol::<crate::PredicateSymbolId>(&raw_memory), None);

        assert_eq!(
            provider.declaration_symbols().len(),
            COMPILER_KNOWN_CATALOG.compiler_known_declarations().len()
        );
    }

    #[test]
    fn ordinary_records_retain_catalog_origin_and_typed_containment() {
        let provider = build_provider();

        let bool_key = declaration_key("Bool");
        let raw_pointer_key = declaration_key("DataPointer");
        let memory_copy_key = declaration_key("MemoryCopy");

        let bool_id = struct_id(&provider, &bool_key);
        let raw_pointer_id = struct_id(&provider, &raw_pointer_key);

        let Some(bool_symbol) = SymbolProvider::<StructSymbolId>::symbol(&provider, bool_id) else {
            panic!("Bool struct record must resolve");
        };

        let Some(raw_pointer) = SymbolProvider::<StructSymbolId>::symbol(&provider, raw_pointer_id) else {
            panic!("RawPointer struct record must resolve");
        };

        assert_eq!(bool_symbol.origin(), SymbolOrigin::CompilerKnown);
        assert_eq!(raw_pointer.fields().len(), 1);
        assert_eq!(bool_symbol.declaration(), None);

        assert!(bool_symbol.compiler_known_declaration().is_some());
        assert!(bool_symbol.compiler_known_surface().is_some());
        assert!(provider.environment().structures().contains(&bool_id));

        let module_ids = provider.modules().iter().map(|module| module.id()).collect::<Vec<_>>();

        assert_eq!(provider.environment().modules(), module_ids);

        let Some(function_id) = provider.declaration_symbol::<FunctionSymbolId>(&memory_copy_key) else {
            panic!("MemoryCopy must have a symbol");
        };

        let Some(memory_copy) = SymbolProvider::<FunctionSymbolId>::symbol(&provider, function_id) else {
            panic!("MemoryCopy function record must resolve");
        };

        assert_eq!(memory_copy.origin(), SymbolOrigin::CompilerProvided);

        let error_field_key = declaration_key("ResultVariant1ErrorError");

        let Some(error_field_id) = provider.declaration_symbol::<UnionPayloadFieldSymbolId>(&error_field_key) else {
            panic!("Result.Error payload field must have a symbol");
        };

        let Some(error_field) = SymbolProvider::<UnionPayloadFieldSymbolId>::symbol(&provider, error_field_id) else {
            panic!("Result.Error payload field record must resolve");
        };

        assert_eq!(error_field.position(), CallablePosition::PositionalOrNamed);
    }

    #[test]
    fn concurrent_provider_construction_and_semantic_reads_are_deterministic() {
        let expected = Arc::new(build_provider());

        let workers = (0..4)
            .map(|_| {
                let expected = Arc::clone(&expected);

                std::thread::spawn(move || {
                    let actual = build_provider();

                    assert_eq!(actual, *expected);

                    let key = declaration_key("Bool");

                    let Some(semantic_key) = actual.semantic_key::<StructSymbolId>(&key) else {
                        panic!("Bool semantic key must resolve concurrently");
                    };

                    let Some(semantics) = actual.declaration_semantics(semantic_key) else {
                        panic!("Bool semantics must resolve concurrently");
                    };

                    assert_eq!(semantics.descriptor().key(), &key);
                })
            })
            .collect::<Vec<_>>();

        for worker in workers {
            if let Err(error) = worker.join() {
                panic!("parallel compiler-known provider failed: {error:?}");
            }
        }
    }

    #[test]
    fn target_properties_round_trip_through_exact_constant_symbols() {
        let provider = build_provider();
        let mut symbols = std::collections::BTreeSet::new();

        for &property in TargetPropertyKind::ALL {
            let symbol = provider
                .target_property_symbol(property)
                .unwrap_or_else(|| panic!("target property must have a compiler-known symbol: {property:?}"));

            assert!(symbols.insert(symbol));
            assert_eq!(provider.symbol_target_property(symbol), Some(property));
        }

        assert_eq!(symbols.len(), TargetPropertyKind::ALL.len());
    }
}
