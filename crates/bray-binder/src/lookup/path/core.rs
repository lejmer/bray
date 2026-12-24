use bray_bound_tree::BoundPatternTarget;
use bray_diagnostics::{DiagnosticBag, DiagnosticNameKind, DiagnosticResult};
use bray_source::SourceSnapshot;
use bray_symbols::{
    AnySymbolId, ImportedSymbolSkeleton, MemberLookupResult, ModuleOwnerId, ModuleSymbolId, SymbolGraph,
};
use bray_syntax::{PathSyntax, SyntaxToken};

use super::super::binding::{
    NameLookupResult, combine_name_lookups, enclosing_value_name, lookup_declared_name, lookup_module_name,
    lookup_surface_name,
};
use super::super::category::{ResolvedName, ResolvedValueName, classify_value};
use super::super::diagnostic::{NameReference, lookup_diagnostic, malformed_lookup, report_lookup_result};
use super::prefix::{
    PathLookup, combine_path_prefixes, compiler_known_module_for_owner, imported_path_prefix,
    lookup_surface_name_with_imports, module_prefix_as_path_prefix, next_imported_module_prefix, next_module_prefix,
    path_lookup, path_references, source_module_prefix, token_reference,
};
use crate::{BindingQueryContext, BindingQueryResult, ImportedPathRoot, binder::Binder};

#[cfg(test)]
use super::super::binding::lookup_member_index;
#[cfg(test)]
use super::super::category::{
    ResolvedMemberName, ResolvedTypeName, classify_callable_overload, classify_member, classify_trait, classify_type,
};
#[cfg(test)]
use bray_symbols::{CallableOverloadSymbolId, MemberLookupIndex, MemberVisibility, TraitSymbolId};

pub use bray_symbols::NameAccess;

/// Stable semantic roots used while resolving one path.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct PathBindingContext {
    scope: bray_symbols::LocalScopeId,
    module: Option<ModuleSymbolId>,
    module_owner: ModuleOwnerId,
    access: NameAccess,
}

impl PathBindingContext {
    pub(crate) const fn new(
        scope: bray_symbols::LocalScopeId,
        module: ModuleSymbolId,
        module_owner: ModuleOwnerId,
        access: NameAccess,
    ) -> Self {
        Self { scope, module: Some(module), module_owner, access }
    }

    pub(crate) const fn without_module(
        scope: bray_symbols::LocalScopeId,
        module_owner: ModuleOwnerId,
        access: NameAccess,
    ) -> Self {
        Self { scope, module: None, module_owner, access }
    }

    pub(crate) const fn scope(self) -> bray_symbols::LocalScopeId {
        self.scope
    }

    pub(crate) const fn module(self) -> Option<ModuleSymbolId> {
        self.module
    }

    pub(crate) const fn access(self) -> NameAccess {
        self.access
    }

    pub(crate) const fn module_owner(self) -> ModuleOwnerId {
        self.module_owner
    }

    pub(crate) const fn with_scope(self, scope: bray_symbols::LocalScopeId) -> Self {
        Self { scope, ..self }
    }
}

pub(crate) fn bind_module_path<C>(
    binding_context: &C,
    module: ModuleSymbolId,
    path: &PathSyntax,
    access: NameAccess,
) -> BindingQueryResult<NameLookupResult<ResolvedName>, C::UpstreamError>
where
    C: BindingQueryContext + ?Sized,
{
    bind_module_path_with_member_lookup(binding_context, module, path, access, &mut |owner, name, access| {
        binding_context.semantic_member_lookup(owner, name, access)
    })
}

#[expect(
    clippy::too_many_arguments,
    reason = "source path lookup joins local and imported scopes, access, ordinary lookup, and semantic members"
)]
pub(crate) fn bind_source_path<Upstream>(
    symbols: &SymbolGraph,
    declarations: &bray_declarations::DeclarationTable,
    imported_root: Option<ImportedPathRoot<'_>>,
    module: ModuleSymbolId,
    references: Vec<NameReference>,
    access: NameAccess,
    ordinary: NameLookupResult<ResolvedName>,
    members: &mut impl FnMut(AnySymbolId, &str, NameAccess) -> BindingQueryResult<MemberLookupResult<AnySymbolId>, Upstream>,
) -> BindingQueryResult<NameLookupResult<ResolvedName>, Upstream> {
    let module = symbols.module(module).expect("source path has a module in its symbol graph");

    Ok(bind_path_with_ordinary(
        symbols,
        imported_root,
        module.owner(),
        Some((declarations, module.id())),
        access,
        references,
        ordinary,
        members,
    )?
    .result)
}

pub(crate) fn visible_imported_path_root<'binding_context, C>(
    binding_context: &'binding_context C,
    module: ModuleSymbolId,
    components: &[&str],
) -> BindingQueryResult<Option<ImportedPathRoot<'binding_context>>, C::UpstreamError>
where
    C: BindingQueryContext + ?Sized,
{
    let acknowledged = super::dependency::module_using_access(
        binding_context.symbols(),
        binding_context.declarations(),
        module,
        components,
    );

    Ok(binding_context.imported_path_root(components)?.map(|root| {
        root.with_internal_access(
            acknowledged.is_some_and(|(length, internal)| internal && length > root.consumed_components()),
        )
    }))
}

/// Resolves one module-relative surface path with caller-provided semantic member lookup.
pub fn bind_surface_path_with_member_lookup<C>(
    binding_context: &C,
    module: ModuleSymbolId,
    path: &PathSyntax,
    access: NameAccess,
    members: &mut impl FnMut(
        AnySymbolId,
        &str,
        NameAccess,
    ) -> BindingQueryResult<MemberLookupResult<AnySymbolId>, C::UpstreamError>,
) -> BindingQueryResult<DiagnosticResult<MemberLookupResult<AnySymbolId>>, C::UpstreamError>
where
    C: BindingQueryContext + ?Sized,
{
    let lookup = bind_module_path_lookup(binding_context, module, path, access, members)?;
    let result = surface_lookup(lookup.result);

    let diagnostics = lookup.reference.map_or_else(DiagnosticBag::new, |reference| {
        lookup_diagnostic(&reference, DiagnosticNameKind::Symbol, &result)
            .map_or_else(DiagnosticBag::new, DiagnosticBag::single)
    });

    Ok(DiagnosticResult::new(result, diagnostics))
}

pub(crate) fn surface_lookup(result: NameLookupResult<ResolvedName>) -> MemberLookupResult<AnySymbolId> {
    match result {
        MemberLookupResult::Found(ResolvedName::Surface(symbol)) => MemberLookupResult::Found(symbol),
        MemberLookupResult::Found(ResolvedName::Local(_)) => MemberLookupResult::Malformed(Box::new([])),
        MemberLookupResult::NotFound => MemberLookupResult::NotFound,
        MemberLookupResult::UndeclaredDependency => MemberLookupResult::UndeclaredDependency,
        MemberLookupResult::WrongKind(candidates) => MemberLookupResult::WrongKind(surface_candidates(candidates)),
        MemberLookupResult::Ambiguous(candidates) => MemberLookupResult::Ambiguous(surface_candidates(candidates)),
        MemberLookupResult::Inaccessible(candidates) => {
            MemberLookupResult::Inaccessible(surface_candidates(candidates))
        }
        MemberLookupResult::Malformed(candidates) => MemberLookupResult::Malformed(surface_candidates(candidates)),
    }
}

fn surface_candidates(candidates: Box<[ResolvedName]>) -> Box<[AnySymbolId]> {
    candidates
        .into_vec()
        .into_iter()
        .filter_map(|candidate| match candidate {
            ResolvedName::Surface(symbol) => Some(symbol),
            ResolvedName::Local(_) => None,
        })
        .collect()
}

fn bind_module_path_with_member_lookup<C>(
    binding_context: &C,
    module: ModuleSymbolId,
    path: &PathSyntax,
    access: NameAccess,
    members: &mut impl FnMut(
        AnySymbolId,
        &str,
        NameAccess,
    ) -> BindingQueryResult<MemberLookupResult<AnySymbolId>, C::UpstreamError>,
) -> BindingQueryResult<NameLookupResult<ResolvedName>, C::UpstreamError>
where
    C: BindingQueryContext + ?Sized,
{
    Ok(bind_module_path_lookup(binding_context, module, path, access, members)?.result)
}

pub(super) fn bind_module_path_lookup<C>(
    binding_context: &C,
    module: ModuleSymbolId,
    path: &PathSyntax,
    access: NameAccess,
    members: &mut impl FnMut(
        AnySymbolId,
        &str,
        NameAccess,
    ) -> BindingQueryResult<MemberLookupResult<AnySymbolId>, C::UpstreamError>,
) -> BindingQueryResult<PathLookup, C::UpstreamError>
where
    C: BindingQueryContext + ?Sized,
{
    let Some(references) = path_references(path) else {
        return Ok(PathLookup { result: malformed_lookup(), reference: None });
    };

    let declarations = Some(binding_context.declarations());

    bind_module_reference_lookup(binding_context, module, declarations, references, access, members)
}

/// Binds the module path that `references` spell from `module`, as a `using` or export path does.
///
/// A `using` declaration in `declarations` must cover the module that the path starts with. The path of a `using`
/// declaration that is still being written has no such declaration, so its caller passes `None`.
pub(super) fn bind_module_reference_lookup<C>(
    binding_context: &C,
    module: ModuleSymbolId,
    declarations: Option<&bray_declarations::DeclarationTable>,
    references: Vec<NameReference>,
    access: NameAccess,
    members: &mut impl FnMut(
        AnySymbolId,
        &str,
        NameAccess,
    ) -> BindingQueryResult<MemberLookupResult<AnySymbolId>, C::UpstreamError>,
) -> BindingQueryResult<PathLookup, C::UpstreamError>
where
    C: BindingQueryContext + ?Sized,
{
    let Some(module) = binding_context.symbols().module(module) else {
        return Ok(PathLookup { result: malformed_lookup(), reference: None });
    };

    let Some(first) = references.first() else {
        return Ok(PathLookup { result: malformed_lookup(), reference: None });
    };

    let components = references.iter().map(NameReference::text).collect::<Vec<_>>();

    let imported_root = visible_imported_path_root(binding_context, module.id(), &components)?;
    let compiler_known = binding_context.symbols().compiler_known_environment();

    let ordinary = combine_name_lookups(
        lookup_surface_name(binding_context.symbols(), module.id().into(), first.text(), access),
        lookup_surface_name(binding_context.symbols(), compiler_known.id().into(), first.text(), access),
    );

    bind_path_with_ordinary(
        binding_context.symbols(),
        imported_root,
        module.owner(),
        declarations.map(|declarations| (declarations, module.id())),
        access,
        references,
        ordinary,
        members,
    )
}

impl<C> Binder<'_, C>
where
    C: BindingQueryContext + ?Sized,
{
    pub(crate) fn bind_pattern_path(
        &mut self,
        context: PathBindingContext,
        path: &PathSyntax,
    ) -> BindingQueryResult<NameLookupResult<BoundPatternTarget>, C::UpstreamError> {
        let lookup = self.bind_path(context, path)?;

        let result = lookup.result.classify(classify_pattern_target);

        if matches!(
            result,
            MemberLookupResult::Ambiguous(_)
                | MemberLookupResult::Inaccessible(_)
                | MemberLookupResult::UndeclaredDependency
                | MemberLookupResult::Malformed(_)
        ) && let Some(reference) = lookup.reference
        {
            report_lookup_result(self, &reference, DiagnosticNameKind::Pattern, &result);
        }

        Ok(result)
    }

    pub(crate) fn bind_assignment_pattern_path(
        &mut self,
        context: PathBindingContext,
        path: &PathSyntax,
    ) -> BindingQueryResult<NameLookupResult<BoundPatternTarget>, C::UpstreamError> {
        let lookup = self.bind_path(context, path)?;

        let result = lookup.result.map(
            |name| match name {
                ResolvedName::Local(id) => BoundPatternTarget::Local(id),
                ResolvedName::Surface(id) => BoundPatternTarget::Surface(id),
            },
            |name| name,
        );

        if let Some(reference) = lookup.reference {
            report_lookup_result(self, &reference, DiagnosticNameKind::Value, &result);
        }

        Ok(result)
    }

    #[cfg(test)]
    pub(crate) fn bind_module_path(
        &mut self,
        context: PathBindingContext,
        path: &PathSyntax,
    ) -> BindingQueryResult<NameLookupResult<ModuleSymbolId>, C::UpstreamError> {
        let lookup = self.bind_path(context, path)?;

        let result = lookup.result.classify(|name| match name {
            ResolvedName::Surface(AnySymbolId::Module(id)) => Some(id),
            ResolvedName::Local(_) | ResolvedName::Surface(_) => None,
        });

        if let Some(reference) = lookup.reference {
            report_lookup_result(self, &reference, DiagnosticNameKind::Module, &result);
        }

        Ok(result)
    }

    #[cfg(test)]
    pub(crate) fn bind_type_path(
        &mut self,
        context: PathBindingContext,
        path: &PathSyntax,
    ) -> BindingQueryResult<NameLookupResult<ResolvedTypeName>, C::UpstreamError> {
        self.bind_classified_path(context, path, DiagnosticNameKind::Type, classify_type)
    }

    #[cfg(test)]
    pub(crate) fn bind_trait_path(
        &mut self,
        context: PathBindingContext,
        path: &PathSyntax,
    ) -> BindingQueryResult<NameLookupResult<TraitSymbolId>, C::UpstreamError> {
        self.bind_classified_path(context, path, DiagnosticNameKind::Trait, classify_trait)
    }

    pub(crate) fn bind_value_path(
        &mut self,
        context: PathBindingContext,
        path: &PathSyntax,
    ) -> BindingQueryResult<NameLookupResult<ResolvedValueName>, C::UpstreamError> {
        self.bind_classified_path(context, path, DiagnosticNameKind::Value, classify_value)
    }

    #[cfg(test)]
    pub(crate) fn bind_surface_path(
        &mut self,
        context: PathBindingContext,
        path: &PathSyntax,
    ) -> BindingQueryResult<NameLookupResult<AnySymbolId>, C::UpstreamError> {
        self.bind_classified_path(context, path, DiagnosticNameKind::Symbol, |name| match name {
            ResolvedName::Surface(symbol) => Some(symbol),
            ResolvedName::Local(_) => None,
        })
    }

    pub(crate) fn bind_trusted_capability_path(
        &mut self,
        context: PathBindingContext,
        path: &PathSyntax,
    ) -> BindingQueryResult<NameLookupResult<bray_symbols::TrustedCapabilitySymbolId>, C::UpstreamError> {
        self.bind_classified_path(context, path, DiagnosticNameKind::TrustedCapability, |name| match name {
            ResolvedName::Surface(AnySymbolId::TrustedCapability(capability)) => Some(capability),
            ResolvedName::Surface(_) | ResolvedName::Local(_) => None,
        })
    }

    pub(crate) fn bind_reference_identifier(
        &mut self,
        context: PathBindingContext,
        source: &SourceSnapshot,
        token: SyntaxToken,
    ) -> BindingQueryResult<NameLookupResult<ResolvedName>, C::UpstreamError> {
        let (reference, result) = self.reference_identifier_lookup(context, source, token)?;

        if let Some(reference) = reference {
            report_lookup_result(self, &reference, DiagnosticNameKind::Value, &result);
        }

        Ok(result)
    }

    pub(crate) fn bind_contextual_variant_identifier(
        &mut self,
        context: PathBindingContext,
        source: &SourceSnapshot,
        token: SyntaxToken,
    ) -> BindingQueryResult<NameLookupResult<ResolvedName>, C::UpstreamError> {
        let (reference, result) = self.reference_identifier_lookup(context, source, token)?;

        if !matches!(result, MemberLookupResult::NotFound)
            && let Some(reference) = reference
        {
            report_lookup_result(self, &reference, DiagnosticNameKind::Value, &result);
        }

        Ok(result)
    }

    pub(crate) fn lookup_reference_identifier(
        &self,
        context: PathBindingContext,
        source: &SourceSnapshot,
        token: SyntaxToken,
    ) -> BindingQueryResult<NameLookupResult<ResolvedName>, C::UpstreamError> {
        self.reference_identifier_lookup(context, source, token)
            .map(|(_, result)| result)
    }

    fn reference_identifier_lookup(
        &self,
        context: PathBindingContext,
        source: &SourceSnapshot,
        token: SyntaxToken,
    ) -> BindingQueryResult<(Option<NameReference>, NameLookupResult<ResolvedName>), C::UpstreamError> {
        let Some(reference) = token_reference(source, token) else {
            return Ok((None, malformed_lookup()));
        };

        let result = self.lookup_reference_name(context, &reference)?;

        Ok((Some(reference), result))
    }

    #[cfg(test)]
    pub(crate) fn bind_callable_overload_path(
        &mut self,
        context: PathBindingContext,
        path: &PathSyntax,
    ) -> BindingQueryResult<NameLookupResult<CallableOverloadSymbolId>, C::UpstreamError> {
        self.bind_classified_path(context, path, DiagnosticNameKind::CallableOverload, classify_callable_overload)
    }

    /// Looks up a name in the scopes around it. The predicates of a trait have their own names in its members and in
    /// those of its implementations.
    fn lookup_ordinary_name(
        &self,
        context: PathBindingContext,
        name: &str,
    ) -> BindingQueryResult<NameLookupResult<ResolvedName>, C::UpstreamError> {
        let symbols = self.binding_context().symbols();

        let key = self.unit().key();

        let mut found = lookup_declared_name(self.unit(), symbols, context.scope, name);

        if matches!(found, MemberLookupResult::NotFound) {
            found = self.lookup_refined_trait_name(name)?;
        }

        if matches!(found, MemberLookupResult::NotFound) {
            found = lookup_module_name(symbols, context.module, name, context.access);
        }

        let can_be_predicate = match found {
            MemberLookupResult::Found(ResolvedName::Surface(_)) => key.kind().states_conditions(),
            MemberLookupResult::NotFound => true,
            _ => false,
        };

        let owner = symbols.symbol_for_key(key.declared_owner()).filter(|_| can_be_predicate);

        let predicate = match owner {
            Some(owner) => self.binding_context().own_trait_predicate(owner, name)?,
            None => None,
        };

        Ok(match predicate {
            Some((predicate, _)) => MemberLookupResult::Found(ResolvedName::Surface(predicate.into())),
            None => found,
        })
    }

    /// Looks up a value of the trait that the refinement around this unit refines.
    fn lookup_refined_trait_name(
        &self,
        name: &str,
    ) -> BindingQueryResult<NameLookupResult<ResolvedName>, C::UpstreamError> {
        let binding = self.binding_context();
        let symbols = binding.symbols();

        let refined = match symbols.symbol_for_key(self.unit().key().declared_owner()) {
            Some(owner) => binding.refined_trait(owner)?,
            None => None,
        };

        let Some(refined) = refined else {
            return Ok(MemberLookupResult::NotFound);
        };

        // The refinement sees what the members of the trait see, whichever package declares it.
        let found = binding
            .lookup_member(refined.into(), name)?
            .map(ResolvedName::Surface, ResolvedName::Surface);

        // The lookup of a type or of a predicate reports a name of another kind.
        Ok(match enclosing_value_name(found, true) {
            MemberLookupResult::WrongKind(_) => MemberLookupResult::NotFound,
            found => found,
        })
    }

    fn lookup_reference_name(
        &self,
        context: PathBindingContext,
        reference: &NameReference,
    ) -> BindingQueryResult<NameLookupResult<ResolvedName>, C::UpstreamError> {
        let ordinary = self.lookup_ordinary_name(context, reference.text())?;

        let module_prefix = source_module_prefix(
            self.binding_context().symbols(),
            context.module_owner,
            None,
            reference,
            context.access,
        );

        Ok(combine_name_lookups(ordinary, module_prefix))
    }

    #[cfg(test)]
    pub(crate) fn bind_member_from_index(
        &mut self,
        index: &MemberLookupIndex<AnySymbolId>,
        source: &SourceSnapshot,
        token: SyntaxToken,
        is_accessible: impl FnMut(AnySymbolId, MemberVisibility) -> bool,
    ) -> NameLookupResult<ResolvedMemberName> {
        let Some(reference) = token_reference(source, token) else {
            return malformed_lookup();
        };

        let result = lookup_member_index(index, reference.text(), is_accessible).classify(classify_member);

        report_lookup_result(self, &reference, DiagnosticNameKind::Member, &result);

        result
    }

    fn bind_classified_path<T>(
        &mut self,
        context: PathBindingContext,
        path: &PathSyntax,
        expected: DiagnosticNameKind,
        classify: fn(ResolvedName) -> Option<T>,
    ) -> BindingQueryResult<NameLookupResult<T>, C::UpstreamError> {
        let lookup = self.bind_path(context, path)?;
        let result = lookup.result.classify(classify);

        if let Some(reference) = lookup.reference {
            report_lookup_result(self, &reference, expected, &result);
        }

        Ok(result)
    }

    fn bind_path(
        &self,
        context: PathBindingContext,
        path: &PathSyntax,
    ) -> BindingQueryResult<PathLookup, C::UpstreamError> {
        let Some(references) = path_references(path) else {
            return Ok(PathLookup { result: malformed_lookup(), reference: None });
        };

        let Some(first) = references.first() else {
            return Ok(PathLookup { result: malformed_lookup(), reference: None });
        };

        let components = references.iter().map(NameReference::text).collect::<Vec<_>>();

        let imported_root = match context.module {
            Some(module) => visible_imported_path_root(self.binding_context(), module, &components)?,
            None => None,
        };

        let ordinary = self.lookup_ordinary_name(context, first.text())?;

        bind_path_with_ordinary(
            self.binding_context().symbols(),
            imported_root,
            context.module_owner,
            context.module.map(|module| (self.binding_context().declarations(), module)),
            context.access,
            references,
            ordinary,
            &mut |owner, name, access| self.binding_context().semantic_member_lookup(owner, name, access),
        )
    }
}

pub(crate) fn classify_pattern_target(name: ResolvedName) -> Option<BoundPatternTarget> {
    let target = match name {
        ResolvedName::Local(id) => BoundPatternTarget::Local(id),
        ResolvedName::Surface(id) => BoundPatternTarget::Surface(id),
    };

    match target {
        target if target.is_constant() => Some(target),
        BoundPatternTarget::Surface(AnySymbolId::UnionVariant(_)) => Some(target),
        BoundPatternTarget::Local(_) | BoundPatternTarget::Surface(_) => None,
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "path lookup retains module ownership, source scope, imported visibility, and member lookup"
)]
fn bind_path_with_ordinary<Upstream>(
    symbols: &SymbolGraph,
    imported_root: Option<ImportedPathRoot<'_>>,
    module_owner: ModuleOwnerId,
    module_scope: Option<(&bray_declarations::DeclarationTable, ModuleSymbolId)>,
    access: NameAccess,
    references: Vec<NameReference>,
    ordinary: NameLookupResult<ResolvedName>,
    members: &mut impl FnMut(AnySymbolId, &str, NameAccess) -> BindingQueryResult<MemberLookupResult<AnySymbolId>, Upstream>,
) -> BindingQueryResult<PathLookup, Upstream> {
    let access = imported_root.map_or(access, |root| root.name_access(access));
    let source_prefix = next_module_prefix(symbols, module_owner, None, &references, access);
    let compiler_known_owner = ModuleOwnerId::from(symbols.compiler_known_environment().id());

    let imported_prefix = imported_root.map(|root| imported_path_prefix(root, &references, access));

    let compiler_known_prefix = if source_prefix.is_none() && imported_prefix.is_none() {
        next_module_prefix(symbols, compiler_known_owner, None, &references, access)
    } else {
        None
    };

    let prefixes = std::iter::once((ordinary, 1))
        .chain(source_prefix.map(module_prefix_as_path_prefix))
        .chain(compiler_known_prefix.map(module_prefix_as_path_prefix))
        .chain(imported_prefix);

    let (result, consumed) = combine_path_prefixes(prefixes);

    if let Some((declarations, module)) = module_scope {
        let components = references.iter().map(NameReference::text).collect::<Vec<_>>();

        if !super::dependency::lookup_dependency_declared(symbols, declarations, module, &components, &result) {
            return Ok(path_lookup(
                MemberLookupResult::UndeclaredDependency,
                references,
                consumed.saturating_sub(1),
            ));
        }
    }

    bind_remaining_path(
        symbols,
        imported_root.map(ImportedPathRoot::symbols),
        access,
        references,
        result,
        consumed,
        members,
    )
}

pub(super) fn bind_remaining_path<Upstream>(
    symbols: &SymbolGraph,
    imported_symbols: Option<&ImportedSymbolSkeleton>,
    access: NameAccess,
    references: Vec<NameReference>,
    mut result: NameLookupResult<ResolvedName>,
    mut consumed: usize,
    members: &mut impl FnMut(AnySymbolId, &str, NameAccess) -> BindingQueryResult<MemberLookupResult<AnySymbolId>, Upstream>,
) -> BindingQueryResult<PathLookup, Upstream> {
    while consumed < references.len() {
        let owner = match &result {
            MemberLookupResult::Found(ResolvedName::Surface(owner)) => *owner,
            _ => return Ok(path_lookup(result, references, consumed.saturating_sub(1))),
        };

        let mut ordinary =
            lookup_surface_name_with_imports(symbols, imported_symbols, owner, references[consumed].text(), access);

        let compiler_known = compiler_known_module_for_owner(symbols, imported_symbols, owner);

        if let Some(compiler_known) = compiler_known {
            ordinary = combine_name_lookups(
                ordinary,
                lookup_surface_name(symbols, compiler_known.into(), references[consumed].text(), access),
            );
        }

        let module_prefix = match owner {
            AnySymbolId::Module(module) => symbols
                .module(module)
                .and_then(|module| {
                    next_module_prefix(symbols, module.owner(), Some(module.path()), &references[consumed..], access)
                        .or_else(|| {
                            next_module_prefix(
                                symbols,
                                ModuleOwnerId::from(symbols.compiler_known_environment().id()),
                                Some(module.path()),
                                &references[consumed..],
                                access,
                            )
                        })
                })
                .or_else(|| {
                    imported_symbols.and_then(|symbols| symbols.module(module)).and_then(|module| {
                        match module.owner() {
                            ModuleOwnerId::Package(package) => next_imported_module_prefix(
                                imported_symbols?,
                                package,
                                Some(module.path()),
                                &references[consumed..],
                                access,
                            ),
                            ModuleOwnerId::CompilerKnownEnvironment(_) => None,
                        }
                    })
                }),
            AnySymbolId::Package(package) => imported_symbols.and_then(|symbols| {
                next_imported_module_prefix(symbols, package, None, &references[consumed..], access)
            }),
            _ => None,
        };

        // A declared module path is independent of that module's using declarations.
        // Only missing names need the recursively resolved export surface.
        if matches!(ordinary, MemberLookupResult::NotFound)
            && module_prefix.is_none()
            && (bray_symbols::NamedTypeSymbolId::try_from_any(owner).is_some()
                || matches!(owner, AnySymbolId::Module(module) if symbols.symbol_origin(module.into()) == Some(bray_symbols::SymbolOrigin::Source)))
        {
            ordinary =
                members(owner, references[consumed].text(), access)?.map(ResolvedName::Surface, ResolvedName::Surface);
        }

        let prefixes = std::iter::once((ordinary, 1)).chain(module_prefix.map(module_prefix_as_path_prefix));

        let (next, length) = combine_path_prefixes(prefixes);

        result = next;

        consumed += length;
    }

    Ok(path_lookup(result, references, consumed.saturating_sub(1)))
}

#[cfg(test)]
mod tests {
    use bray_diagnostics::DiagnosticKind;
    use bray_source::TextSize;
    use bray_symbols::{
        AnyLocalSymbolId, AnySymbolId, LocalSymbolRegionId, MemberEntry, MemberLookupIndex, MemberLookupResult,
        MemberValidity, MemberVisibility, SymbolKind, SymbolName, SymbolOrigin,
    };
    use bray_syntax::{PathSyntax, SourceSyntaxNode, SyntaxKind, SyntaxToken};
    use bray_testing::{diagnostics_of_kind, test_source_at, test_source_store};

    use super::{NameAccess, PathBindingContext};
    use crate::BindingQueryContext;
    use crate::binder::Binder;
    use crate::lookup::binding::NameLookupResult;
    use crate::lookup::category::{ResolvedName, ResolvedTypeName, ResolvedValueName};
    use crate::lookup::test_support::{path, source_module, text_range};
    use crate::query::test_support::TestFixture as QueryFixture;
    use crate::unit::test_support::{builder, fixture, push_binding};

    #[test]
    fn typed_paths_resolve_modules_declarations_overloads_and_members() {
        let query_fixture = QueryFixture::from_source(concat!(
            "module app;\n",
            "const size: bool = true;\n",
            "struct Point\n",
            "{\n",
            "    x: bool;\n",
            "}\n",
            "trait Display\n",
            "{\n",
            "}\n",
            "func choose_value()\n",
            "{\n",
            "}\n",
            "overload choose =\n",
            "{\n",
            "    choose_value\n",
            "}",
        ));

        let binding_context = query_fixture.context();

        let unit_fixture = fixture();
        let unit = builder(&unit_fixture, LocalSymbolRegionId::new(30));
        let root = unit.root_scope();

        let (module, owner) = source_module(&binding_context);

        let context = PathBindingContext::new(root, module, owner, NameAccess::Internal);
        let mut binder = Binder::new(&binding_context, unit);

        assert!(matches!(
            binder.bind_module_path(context, &path("app")),
            Ok(MemberLookupResult::Found(id)) if id == module
        ));

        assert!(matches!(
            binder.bind_type_path(context, &path("Point")),
            Ok(MemberLookupResult::Found(ResolvedTypeName::Named(_)))
        ));

        assert!(matches!(
            binder.bind_trait_path(context, &path("Display")),
            Ok(MemberLookupResult::Found(_))
        ));

        assert!(matches!(
            binder.bind_value_path(context, &path("size")),
            Ok(MemberLookupResult::Found(ResolvedValueName::Constant(_)))
        ));

        assert!(matches!(
            binder.bind_callable_overload_path(context, &path("choose")),
            Ok(MemberLookupResult::Found(_))
        ));

        let Ok(MemberLookupResult::Found(ResolvedTypeName::Named(structure))) =
            binder.bind_type_path(context, &path("Point"))
        else {
            panic!("Point must bind as a named type");
        };

        let structure = structure.into_any();

        let AnySymbolId::Struct(structure) = structure else {
            panic!("Point must retain its struct identity");
        };

        let member_path = path("x");

        let Some(member_token) = member_path.identifier_tokens().next() else {
            panic!("test member path must contain one identifier");
        };

        assert!(matches!(
            binder.bind_member(
                structure.into(),
                member_path.source(),
                member_token,
                NameAccess::Internal,
            ),
            Ok(MemberLookupResult::Found(member))
                if matches!(member.symbol(), AnySymbolId::StructField(_))
        ));

        let Some(structure_record) = binding_context.symbols().structure(structure) else {
            panic!("Point must resolve to its struct record");
        };

        let [field] = structure_record.fields() else {
            panic!("Point must contain one field");
        };

        let Some(field_name) = SymbolName::try_new("x") else {
            panic!("test field name must be valid");
        };

        let associated = match MemberLookupIndex::new([MemberEntry::new(
            (*field).into(),
            field_name,
            MemberVisibility::Public,
            MemberValidity::Valid,
        )]) {
            Ok(index) => index,
            Err(error) => panic!("test associated-member index must build: {error:?}"),
        };

        let Some(associated_token) = member_path.identifier_tokens().next() else {
            panic!("test member path must contain one identifier");
        };

        assert!(matches!(
            binder.bind_member_from_index(
                &associated,
                member_path.source(),
                associated_token,
                |_, visibility| NameAccess::Internal.allows(visibility, SymbolOrigin::Source),
            ),
            MemberLookupResult::Found(member)
                if matches!(member.symbol(), AnySymbolId::StructField(_))
        ));

        let result = finish(binder);

        assert!(result.diagnostics().is_empty());
    }

    #[test]
    fn imported_packages_modules_and_named_implementations_use_typed_path_lookup() {
        let imported = bray_symbols::testing::imported_lookup_fixture(
            "dependency",
            "api",
            SymbolKind::NamedTraitImplementation,
            "DisplayVec",
        );

        assert_imported_surface_path(&imported);
    }

    #[test]
    fn imported_package_root_module_exposes_its_direct_declarations() {
        let imported =
            bray_symbols::testing::imported_lookup_fixture("dependency", "dependency", SymbolKind::Function, "convert");

        let (result, output) = bind_imported_surface_path(
            &imported,
            "module app; using dependency.convert; const ready: bool = true;",
            "dependency.convert",
        );

        assert_eq!(result, MemberLookupResult::Found(imported.declaration));
        assert!(output.diagnostics().is_empty());
    }

    #[test]
    fn imported_reexports_follow_the_exporting_module_lookup_edge() {
        let imported = bray_symbols::testing::imported_reexport_lookup_fixture(
            "dependency",
            "implementations",
            "api",
            SymbolKind::NamedTraitImplementation,
            "DisplayVec",
        );

        assert_imported_surface_path(&imported);
    }

    #[test]
    fn imported_paths_require_a_matching_using_declaration() {
        let imported = bray_symbols::testing::imported_lookup_fixture(
            "dependency",
            "api",
            SymbolKind::NamedTraitImplementation,
            "DisplayVec",
        );

        let (result, output) =
            bind_imported_surface_path(&imported, "module app; const ready: bool = true;", "dependency.api.DisplayVec");

        assert_eq!(result, MemberLookupResult::UndeclaredDependency);

        assert_eq!(
            bray_testing::diagnostic_at(output.diagnostics(), 0).kind(),
            DiagnosticKind::BindingUndeclaredDependency
        );

        bray_testing::assert_goal_state_diagnostic_kind(
            output.diagnostics(),
            DiagnosticKind::BindingUndeclaredDependency,
        );
    }

    #[test]
    fn lexical_names_take_part_in_typed_value_lookup() {
        let query_fixture = QueryFixture::new();
        let binding_context = query_fixture.context();

        let unit_fixture = fixture();
        let mut unit = builder(&unit_fixture, LocalSymbolRegionId::new(31));
        let root = unit.root_scope();

        let local = push_binding(&mut unit, root, unit_fixture.first, false);

        unit.activate_local(root, local);

        let (module, owner) = source_module(&binding_context);

        let context = PathBindingContext::new(root, module, owner, NameAccess::Internal);
        let mut binder = Binder::new(&binding_context, unit);

        assert_eq!(
            binder.bind_value_path(context, &path("value")),
            Ok(MemberLookupResult::Found(ResolvedValueName::Local(AnyLocalSymbolId::from(
                local
            ))))
        );

        assert!(finish(binder).diagnostics().is_empty());
    }

    #[test]
    fn source_modules_consult_the_ambient_compiler_known_surface() {
        let query_fixture = QueryFixture::new();
        let binding_context = query_fixture.context();

        let unit_fixture = fixture();
        let unit = builder(&unit_fixture, LocalSymbolRegionId::new(35));
        let root = unit.root_scope();

        let (module, owner) = source_module(&binding_context);

        let context = PathBindingContext::new(root, module, owner, NameAccess::Internal);
        let mut binder = Binder::new(&binding_context, unit);

        assert!(matches!(
            binder.bind_type_path(context, &path("bool")),
            Ok(MemberLookupResult::Found(ResolvedTypeName::Named(_)))
        ));

        assert!(matches!(
            binder.bind_type_path(context, &path("Unit")),
            Ok(MemberLookupResult::NotFound)
        ));

        assert_eq!(
            finish(binder)
                .diagnostics()
                .iter()
                .map(|diagnostic| diagnostic.kind())
                .collect::<Vec<_>>(),
            [DiagnosticKind::BindingUnresolvedName]
        );
    }

    #[test]
    fn source_modules_resolve_compiler_known_module_paths() {
        let query_fixture = QueryFixture::from_source("module app; using core.memory; const ready: bool = true;");

        let binding_context = query_fixture.context();

        let unit_fixture = fixture();
        let unit = builder(&unit_fixture, LocalSymbolRegionId::new(45));
        let root = unit.root_scope();

        let (module, owner) = source_module(&binding_context);

        let context = PathBindingContext::new(root, module, owner, NameAccess::Internal);
        let mut binder = Binder::new(&binding_context, unit);

        assert!(matches!(
            binder.bind_module_path(context, &path("core.memory")),
            Ok(MemberLookupResult::Found(_))
        ));

        assert!(matches!(
            binder.bind_value_path(context, &path("core.memory.copy")),
            Ok(MemberLookupResult::Found(ResolvedValueName::Function(_)))
        ));

        assert!(finish(binder).diagnostics().is_empty());
    }

    #[test]
    fn recovered_surface_names_in_lexical_scopes_remain_malformed() {
        let query_fixture =
            QueryFixture::from_source(concat!("module app;\n", "const size: bool = true;\n", "func broken(",));

        let binding_context = query_fixture.context();

        let unit_fixture = fixture();
        let mut unit = builder(&unit_fixture, LocalSymbolRegionId::new(36));
        let root = unit.root_scope();

        let (module, owner) = source_module(&binding_context);

        let Some(recovered) = binding_context
            .symbols()
            .functions()
            .iter()
            .find(|function| function.origin() == SymbolOrigin::Source && function.is_recovered())
            .map(|function| AnySymbolId::from(function.id()))
        else {
            panic!("test graph must contain one recovered source function");
        };

        let Some(name) = SymbolName::try_new("broken") else {
            panic!("test surface name must be valid");
        };

        unit.insert_surface_name(root, name, recovered);

        let context = PathBindingContext::new(root, module, owner, NameAccess::Internal);
        let mut binder = Binder::new(&binding_context, unit);

        assert!(matches!(
            binder.bind_value_path(context, &path("broken")),
            Ok(MemberLookupResult::Malformed(candidates))
                if candidates.as_ref() == [ResolvedName::Surface(recovered)]
        ));

        let result = finish(binder);

        assert_eq!(
            result
                .diagnostics()
                .iter()
                .map(|diagnostic| diagnostic.kind())
                .collect::<Vec<_>>(),
            [DiagnosticKind::BindingMalformedName]
        );
    }

    #[test]
    fn recovered_lexical_names_remain_malformed_lookup_candidates() {
        let query_fixture = QueryFixture::new();
        let binding_context = query_fixture.context();

        let unit_fixture = fixture();
        let mut unit = builder(&unit_fixture, LocalSymbolRegionId::new(34));
        let root = unit.root_scope();

        let local = push_binding(&mut unit, root, unit_fixture.first, true);

        unit.activate_local(root, local);

        let (module, owner) = source_module(&binding_context);

        let context = PathBindingContext::new(root, module, owner, NameAccess::Internal);
        let mut binder = Binder::new(&binding_context, unit);

        assert!(matches!(
            binder.bind_value_path(context, &path("value")),
            Ok(MemberLookupResult::Malformed(candidates))
                if candidates.as_ref() == [ResolvedName::Local(local.into())]
        ));

        let result = finish(binder);

        assert_eq!(
            result
                .diagnostics()
                .iter()
                .map(|diagnostic| diagnostic.kind())
                .collect::<Vec<_>>(),
            [DiagnosticKind::BindingMalformedName]
        );
    }

    #[test]
    fn failed_lookup_preserves_shape_and_emits_structured_diagnostics() {
        let query_fixture = QueryFixture::from_source(concat!(
            "module app;\n",
            "const size: bool = true;\n",
            "internal const secret: bool = true;\n",
            "func duplicate()\n",
            "{\n",
            "}\n",
            "const duplicate: bool = true;\n",
            "func broken(",
        ));

        let binding_context = query_fixture.context();

        let unit_fixture = fixture();
        let unit = builder(&unit_fixture, LocalSymbolRegionId::new(32));
        let root = unit.root_scope();

        let (module, owner) = source_module(&binding_context);

        let public = PathBindingContext::new(root, module, owner, NameAccess::Public);
        let mut binder = Binder::new(&binding_context, unit);

        assert_eq!(
            binder.bind_type_path(public, &path("Missing")),
            Ok(MemberLookupResult::NotFound)
        );

        let wrong_path = path("size");

        assert!(matches!(
            binder.bind_type_path(public, &wrong_path),
            Ok(MemberLookupResult::WrongKind(_))
        ));

        assert!(matches!(
            binder.bind_value_path(public, &path("secret")),
            Ok(MemberLookupResult::Inaccessible(_))
        ));

        assert!(matches!(
            binder.bind_value_path(public, &path("duplicate")),
            Ok(MemberLookupResult::Ambiguous(_))
        ));

        assert!(matches!(
            binder.bind_value_path(public, &path("broken")),
            Ok(MemberLookupResult::Malformed(_))
        ));

        let result = finish(binder);

        let unresolved = diagnostics_of_kind(result.diagnostics(), DiagnosticKind::BindingUnresolvedName);

        bray_testing::assert_goal_state_diagnostic_kind(&unresolved, DiagnosticKind::BindingUnresolvedName);

        let wrong_kind = diagnostics_of_kind(result.diagnostics(), DiagnosticKind::BindingWrongNameKind);

        bray_testing::assert_goal_state_diagnostic_kind(&wrong_kind, DiagnosticKind::BindingWrongNameKind);

        let inaccessible = diagnostics_of_kind(result.diagnostics(), DiagnosticKind::BindingInaccessibleName);

        bray_testing::assert_goal_state_diagnostic_kind(&inaccessible, DiagnosticKind::BindingInaccessibleName);

        let ambiguous = diagnostics_of_kind(result.diagnostics(), DiagnosticKind::BindingAmbiguousName);

        bray_testing::assert_goal_state_diagnostic_kind(&ambiguous, DiagnosticKind::BindingAmbiguousName);

        let malformed = diagnostics_of_kind(result.diagnostics(), DiagnosticKind::BindingMalformedName);

        bray_testing::assert_goal_state_diagnostic_kind(&malformed, DiagnosticKind::BindingMalformedName);

        let kinds = result
            .diagnostics()
            .iter()
            .map(|diagnostic| diagnostic.kind())
            .collect::<Vec<_>>();

        assert_eq!(
            kinds,
            [
                DiagnosticKind::BindingUnresolvedName,
                DiagnosticKind::BindingWrongNameKind,
                DiagnosticKind::BindingInaccessibleName,
                DiagnosticKind::BindingAmbiguousName,
                DiagnosticKind::BindingMalformedName,
            ]
        );

        let wrong_kind = bray_testing::diagnostic_at(result.diagnostics(), 1);

        assert_eq!(wrong_kind.primary_span(), Some(wrong_path.source().span(wrong_path.range())));

        assert_eq!(wrong_kind.args().len(), 2);
    }

    #[test]
    fn module_paths_apply_visibility_and_recovery() {
        let internal_fixture =
            QueryFixture::from_source(concat!("internal module hidden;\n", "const size: bool = true;",));

        let internal_context = internal_fixture.context();

        let internal_unit_fixture = fixture();
        let internal_unit = builder(&internal_unit_fixture, LocalSymbolRegionId::new(37));
        let internal_root = internal_unit.root_scope();

        let (internal_module, internal_owner) = source_module(&internal_context);

        let public = PathBindingContext::new(internal_root, internal_module, internal_owner, NameAccess::Public);

        let mut internal_request = Binder::new(&internal_context, internal_unit);

        assert!(matches!(
            internal_request.bind_module_path(public, &path("hidden")),
            Ok(MemberLookupResult::Inaccessible(_))
        ));

        let recovered_fixture = QueryFixture::from_source(concat!("module broken\n", "const size: bool = true;",));

        let recovered_context = recovered_fixture.context();

        let recovered_unit_fixture = fixture();
        let recovered_unit = builder(&recovered_unit_fixture, LocalSymbolRegionId::new(38));
        let recovered_root = recovered_unit.root_scope();

        let (recovered_module, recovered_owner) = source_module(&recovered_context);

        let internal = PathBindingContext::new(recovered_root, recovered_module, recovered_owner, NameAccess::Internal);

        let mut recovered_request = Binder::new(&recovered_context, recovered_unit);

        assert!(matches!(
            recovered_request.bind_module_path(internal, &path("broken")),
            Ok(MemberLookupResult::Malformed(_))
        ));
    }

    #[test]
    fn module_prefixes_do_not_take_precedence_over_ordinary_names() {
        let query_fixture = QueryFixture::from_source(concat!(
            "module app;\n",
            "const app: bool = true;\n",
            "struct Point\n",
            "{\n",
            "}",
        ));

        let binding_context = query_fixture.context();

        let unit_fixture = fixture();
        let unit = builder(&unit_fixture, LocalSymbolRegionId::new(39));
        let root = unit.root_scope();

        let (module, owner) = source_module(&binding_context);

        let context = PathBindingContext::new(root, module, owner, NameAccess::Internal);
        let mut binder = Binder::new(&binding_context, unit);

        assert!(matches!(
            binder.bind_value_path(context, &path("app.Point")),
            Ok(MemberLookupResult::Ambiguous(_))
        ));

        assert_eq!(
            bray_testing::diagnostic_at(finish(binder).diagnostics(), 0).kind(),
            DiagnosticKind::BindingAmbiguousName
        );
    }

    #[test]
    fn each_declared_module_boundary_participates_in_ordinary_lookup() {
        let query_fixture = QueryFixture::from_source(concat!(
            "module foo\n",
            "{\n",
            "    using foo.bar;\n",
            "    const bar: bool = true;\n",
            "}\n",
            "module foo.bar\n",
            "{\n",
            "    const size: bool = true;\n",
            "}",
        ));

        let binding_context = query_fixture.context();

        let unit_fixture = fixture();
        let unit = builder(&unit_fixture, LocalSymbolRegionId::new(42));
        let root = unit.root_scope();

        let (module, owner) = source_module(&binding_context);

        let context = PathBindingContext::new(root, module, owner, NameAccess::Internal);
        let mut binder = Binder::new(&binding_context, unit);

        assert!(matches!(
            binder.bind_module_path(context, &path("foo.bar")),
            Ok(MemberLookupResult::Ambiguous(_))
        ));

        assert!(matches!(
            binder.bind_value_path(context, &path("foo.bar")),
            Ok(MemberLookupResult::Ambiguous(_))
        ));
    }

    #[test]
    fn undeclared_module_prefixes_do_not_create_synthetic_symbols() {
        let query_fixture =
            QueryFixture::from_source(concat!("module foo.bar\n", "{\n", "    const size: bool = true;\n", "}",));

        let binding_context = query_fixture.context();

        assert!(
            !binding_context
                .symbols()
                .modules()
                .iter()
                .any(|module| { module.path().segments().eq(["foo"]) })
        );

        let unit_fixture = fixture();
        let unit = builder(&unit_fixture, LocalSymbolRegionId::new(43));
        let root = unit.root_scope();

        let (module, owner) = source_module(&binding_context);

        let context = PathBindingContext::new(root, module, owner, NameAccess::Internal);
        let mut binder = Binder::new(&binding_context, unit);

        assert_eq!(
            binder.bind_module_path(context, &path("foo.bar")),
            Ok(MemberLookupResult::Found(module))
        );

        assert!(finish(binder).diagnostics().is_empty());
    }

    #[test]
    fn dotted_modules_retain_their_internal_ancestor_cap() {
        let query_fixture = QueryFixture::from_source(concat!(
            "internal module foo\n",
            "{\n",
            "    const hidden: bool = true;\n",
            "}\n",
            "module foo.bar\n",
            "{\n",
            "    const size: bool = true;\n",
            "}",
        ));

        let binding_context = query_fixture.context();

        let unit_fixture = fixture();
        let unit = builder(&unit_fixture, LocalSymbolRegionId::new(44));
        let root = unit.root_scope();

        let (_, owner) = source_module(&binding_context);

        let public_module = binding_context
            .symbols()
            .modules()
            .iter()
            .find(|module| module.origin() == SymbolOrigin::Source && module.path().segments().eq(["foo", "bar"]));

        let Some(public_module) = public_module else {
            panic!("test graph must contain the public dotted module");
        };

        let context = PathBindingContext::new(root, public_module.id(), owner, NameAccess::Public);
        let mut binder = Binder::new(&binding_context, unit);

        assert!(matches!(
            binder.bind_module_path(context, &path("foo.bar")),
            Ok(MemberLookupResult::Inaccessible(_))
        ));

        let acknowledged = PathBindingContext::new(root, public_module.id(), owner, NameAccess::Internal);

        assert_eq!(
            binder.bind_module_path(acknowledged, &path("foo.bar")),
            Ok(MemberLookupResult::Found(public_module.id()))
        );

        assert_eq!(
            finish(binder)
                .diagnostics()
                .iter()
                .map(|diagnostic| diagnostic.kind())
                .collect::<Vec<_>>(),
            [bray_diagnostics::DiagnosticKind::BindingInaccessibleName]
        );
    }

    #[test]
    fn associated_member_lookup_uses_candidate_aware_accessibility() {
        let query_fixture = QueryFixture::from_source(concat!(
            "module app;\n",
            "const size: bool = true;\n",
            "struct Point\n",
            "{\n",
            "    x: bool;\n",
            "}",
        ));

        let binding_context = query_fixture.context();

        let unit_fixture = fixture();
        let unit = builder(&unit_fixture, LocalSymbolRegionId::new(40));
        let member_path = path("x");

        let Some(member_token) = member_path.identifier_tokens().next() else {
            panic!("test member path must contain one identifier");
        };

        let Some(name) = SymbolName::try_new("x") else {
            panic!("test member name must be valid");
        };

        let Some(field) = binding_context.symbols().struct_fields().first() else {
            panic!("test graph must contain one struct field");
        };

        let index = match MemberLookupIndex::new([MemberEntry::new(
            field.id().into(),
            name,
            MemberVisibility::Public,
            MemberValidity::Valid,
        )]) {
            Ok(index) => index,
            Err(error) => panic!("test member index must build: {error:?}"),
        };

        let mut binder = Binder::new(&binding_context, unit);

        assert!(matches!(
            binder.bind_member_from_index(&index, member_path.source(), member_token, |candidate, _| candidate
                != AnySymbolId::from(field.id()),),
            MemberLookupResult::Inaccessible(_)
        ));
    }

    #[test]
    fn missing_path_syntax_recovers_without_repeating_parser_diagnostics() {
        let query_fixture = QueryFixture::new();
        let binding_context = query_fixture.context();

        let unit_fixture = fixture();
        let unit = builder(&unit_fixture, LocalSymbolRegionId::new(33));
        let root = unit.root_scope();

        let (module, owner) = source_module(&binding_context);

        let context = PathBindingContext::new(root, module, owner, NameAccess::Internal);
        let mut binder = Binder::new(&binding_context, unit);

        let sources = test_source_store([""]);
        let snapshot = test_source_at(&sources, 0).clone();

        let mut missing = PathSyntax::builder(snapshot);

        missing.push_identifier_token(SyntaxToken::missing(SyntaxKind::IdentifierToken, TextSize::ZERO));

        assert!(matches!(
            binder.bind_type_path(context, &missing.build()),
            Ok(MemberLookupResult::Malformed(candidates)) if candidates.is_empty()
        ));

        assert!(finish(binder).diagnostics().is_empty());
    }

    #[test]
    fn missing_middle_path_segments_do_not_bind_repaired_paths() {
        let query_fixture = QueryFixture::from_source(concat!(
            "module app;\n",
            "const size: bool = true;\n",
            "struct Point\n",
            "{\n",
            "}",
        ));

        let binding_context = query_fixture.context();

        let unit_fixture = fixture();
        let unit = builder(&unit_fixture, LocalSymbolRegionId::new(41));
        let root = unit.root_scope();

        let (module, owner) = source_module(&binding_context);

        let context = PathBindingContext::new(root, module, owner, NameAccess::Internal);
        let mut binder = Binder::new(&binding_context, unit);

        let malformed = path_with_missing_middle();

        assert!(matches!(
            binder.bind_type_path(context, &malformed),
            Ok(MemberLookupResult::Malformed(candidates)) if candidates.is_empty()
        ));

        assert!(finish(binder).diagnostics().is_empty());
    }

    fn path_with_missing_middle() -> PathSyntax {
        let sources = test_source_store(["app..Point"]);
        let snapshot = test_source_at(&sources, 0).clone();

        let mut builder = PathSyntax::builder(snapshot);

        builder.push_identifier_token(SyntaxToken::new(SyntaxKind::IdentifierToken, text_range(0, 3)));

        builder.push_dot_token(SyntaxToken::new(SyntaxKind::DotToken, text_range(3, 4)));

        builder.push_identifier_token(SyntaxToken::missing(SyntaxKind::IdentifierToken, TextSize::new(4)));

        builder.push_dot_token(SyntaxToken::new(SyntaxKind::DotToken, text_range(4, 5)));

        builder.push_identifier_token(SyntaxToken::new(SyntaxKind::IdentifierToken, text_range(5, 10)));

        builder.build()
    }

    fn assert_imported_surface_path(imported: &bray_symbols::testing::ImportedLookupFixture) {
        let (result, output) = bind_imported_surface_path(
            imported,
            concat!("module app;\n", "using dependency.api;\n", "const ready: bool = true;",),
            "dependency.api.DisplayVec",
        );

        assert_eq!(result, MemberLookupResult::Found(imported.declaration));
        assert!(output.diagnostics().is_empty());
    }

    fn bind_imported_surface_path(
        imported: &bray_symbols::testing::ImportedLookupFixture,
        source: &str,
        path_name: &str,
    ) -> (NameLookupResult<AnySymbolId>, crate::binder::BinderOutput) {
        let query_fixture = QueryFixture::from_source(source);
        let binding_context = query_fixture.context_with_imported(&imported.symbols);

        let unit_fixture = fixture();
        let unit = builder(&unit_fixture, LocalSymbolRegionId::new(45));
        let root = unit.root_scope();

        let (module, owner) = source_module(&binding_context);

        let context = PathBindingContext::new(root, module, owner, NameAccess::Public);
        let mut binder = Binder::new(&binding_context, unit);

        let implementation_path = path(path_name);

        let result = binder
            .bind_surface_path(context, &implementation_path)
            .unwrap_or_else(|error| panic!("imported path must bind: {error:?}"));

        (result, finish(binder))
    }

    fn finish<C: BindingQueryContext + ?Sized>(binder: Binder<'_, C>) -> crate::binder::BinderOutput {
        binder.finish()
    }
}
