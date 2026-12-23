use bray_diagnostics::{DiagnosticNameKind, DiagnosticResult};
use bray_source::{SourceSnapshot, TextRange};
use bray_symbols::{
    AnySymbolId, GenericArgumentTemplate, GenericConstParameterSymbolId, GenericOwnerId, GenericParameterSymbolId,
    GenericSubstitutionData, GenericTypeParameterSymbolId, MemberLookupResult, NamedTypeSymbolId, TraitApplicationData,
    TraitApplicationId, TraitApplicationTemplate, TraitSymbolId, TraitTypeMemberSymbolId,
};
use bray_syntax::{
    GenericArgumentListSyntax, PathSyntax, SourceSyntaxNode, TraitApplicationSyntax, TypeExpressionSyntax,
};

use super::core::{TypeExpressionBinder, token_text};
use crate::lookup::{
    NameReference, ResolvedName, ResolvedTypeName, bind_source_path, classify_type, combine_name_lookups,
    lookup_diagnostic, lookup_surface_name, lookup_surface_name_with_imports, path_references,
};
use crate::{BindingError, BindingQueryError, BindingQueryResult};

impl<Upstream> TypeExpressionBinder<'_, Upstream> {
    /// Resolves a source path in this declaration's lexical type scope.
    pub fn bind_surface_path(
        &self,
        path: &PathSyntax,
    ) -> BindingQueryResult<MemberLookupResult<AnySymbolId>, Upstream> {
        self.check_cancellation()?;

        self.bind_path(path).map(crate::lookup::surface_lookup)
    }

    pub(super) fn bind_trait(
        &mut self,
        syntax: &TraitApplicationSyntax,
    ) -> BindingQueryResult<Option<TraitApplicationTemplate>, Upstream> {
        let definition = self.bind_trait_path(&syntax.path())?;

        let MemberLookupResult::Found(definition) = definition else {
            return Ok(None);
        };

        let arguments = syntax.generic_argument_lists().next();

        let path = syntax.path();

        self.bind_trait_arguments(definition, path.source(), path.range(), arguments.as_ref())
    }

    /// Binds generic arguments for a trait whose name has already been resolved.
    ///
    /// `reference` locates the trait name in `source` for diagnostics.
    pub fn bind_trait_reference(
        mut self,
        definition: TraitSymbolId,
        source: &SourceSnapshot,
        reference: TextRange,
        arguments: Option<&GenericArgumentListSyntax>,
    ) -> BindingQueryResult<DiagnosticResult<Option<TraitApplicationTemplate>>, Upstream> {
        self.check_cancellation()?;

        let application = self.bind_trait_arguments(definition, source, reference, arguments)?;

        Ok(DiagnosticResult::new(application, self.diagnostics))
    }

    fn bind_trait_arguments(
        &mut self,
        definition: TraitSymbolId,
        source: &SourceSnapshot,
        reference: TextRange,
        arguments: Option<&GenericArgumentListSyntax>,
    ) -> BindingQueryResult<Option<TraitApplicationTemplate>, Upstream> {
        let parameters = self.trait_parameters(definition)?;

        if !self.validate_generic_argument_count(source, reference, arguments, parameters.len())? {
            return Ok(None);
        }

        let arguments = self.bind_generic_arguments(arguments, &parameters)?;

        Ok(Some(TraitApplicationTemplate::new(definition, parameters, arguments)))
    }

    /// Produces a canonical trait application when every argument is already resolved.
    pub fn resolve_trait_application_template(
        &self,
        template: &TraitApplicationTemplate,
    ) -> BindingQueryResult<Option<TraitApplicationId>, Upstream> {
        let arguments = template
            .arguments()
            .iter()
            .map(GenericArgumentTemplate::resolved_argument)
            .collect::<Option<Vec<_>>>();

        let Some(arguments) = arguments else {
            return Ok(None);
        };

        let Some(owner) = GenericOwnerId::try_new(template.definition().into()) else {
            return Err(BindingQueryError::Binding(BindingError::GenericOwnerUnavailable(
                template.definition().into(),
            )));
        };

        let substitution = GenericSubstitutionData::try_new(owner, template.parameters().iter().copied(), arguments)
            .map_err(|error| BindingQueryError::Binding(BindingError::GenericSubstitution(error)))?;

        let substitution = self
            .semantic_values
            .intern_generic_substitution(substitution)
            .map_err(BindingQueryError::SemanticValue)?;

        let application = self
            .semantic_values
            .intern_trait_application(TraitApplicationData::new(template.definition(), substitution))
            .map_err(BindingQueryError::SemanticValue)?;

        Ok(Some(application))
    }

    pub(super) fn bind_type_path(
        &mut self,
        path: &PathSyntax,
    ) -> BindingQueryResult<MemberLookupResult<crate::lookup::ResolvedTypeName, ResolvedName>, Upstream> {
        let lookup = self.bind_path(path);

        // The members of a type depend on the subjects of its implementations.
        let Some(lookup) = self.reported_cycle(lookup, path.source(), path.range())? else {
            return Ok(MemberLookupResult::Malformed(Box::new([])));
        };

        let lookup = lookup.classify(classify_type);

        self.report_lookup(path, DiagnosticNameKind::Type, &lookup);

        if matches!(lookup, MemberLookupResult::Found(ResolvedTypeName::InherentMember(_)))
            && !self.names_type_without_arguments(path)?
        {
            return Ok(MemberLookupResult::Malformed(Box::new([])));
        }

        Ok(lookup)
    }

    /// Checks that the type before the last name of a path, such as `Buffer` in `Buffer.Cursor`, takes no generic
    /// arguments, because the path gives it none.
    fn names_type_without_arguments(&mut self, path: &PathSyntax) -> BindingQueryResult<bool, Upstream> {
        let mut names = path_references(path).expect("a resolved path has names");

        names.pop();

        let Some(subject) = names.last().map(NameReference::span) else {
            return Ok(true);
        };

        match self.bind_path_names(names)?.classify(classify_type) {
            MemberLookupResult::Found(ResolvedTypeName::Named(definition)) => {
                let parameters = self.named_type_parameters(definition)?.len();

                self.validate_generic_argument_count(
                    path.source(),
                    subject.resolve(path.source()).range(),
                    None,
                    parameters,
                )
            }
            _ => Ok(true),
        }
    }

    pub(super) fn bind_trait_path(
        &mut self,
        path: &PathSyntax,
    ) -> BindingQueryResult<MemberLookupResult<TraitSymbolId, ResolvedName>, Upstream> {
        let lookup = self.bind_path(path)?.classify(|name| match name {
            ResolvedName::Surface(AnySymbolId::Trait(id)) => Some(id),
            ResolvedName::Local(_) | ResolvedName::Surface(_) => None,
        });

        self.report_lookup(path, DiagnosticNameKind::Trait, &lookup);

        Ok(lookup)
    }

    pub(super) fn bind_trait_type_member(
        &mut self,
        definition: TraitSymbolId,
        syntax: &TypeExpressionSyntax,
    ) -> BindingQueryResult<MemberLookupResult<TraitTypeMemberSymbolId, ResolvedName>, Upstream> {
        let Some(token) = syntax.identifier_token() else {
            return Ok(MemberLookupResult::Malformed(Box::new([])));
        };

        let Some(text) = token_text(syntax.source(), &token) else {
            return Ok(MemberLookupResult::Malformed(Box::new([])));
        };

        let imported_symbols = self.imports.imported_symbols()?;

        // The admitted trait application establishes its members' inherited visibility.
        // Trait members cannot declare an independent visibility boundary.
        let lookup = lookup_surface_name_with_imports(
            self.symbols,
            imported_symbols,
            definition.into(),
            text,
            crate::lookup::NameAccess::Internal,
        )
        .classify(|name| match name {
            ResolvedName::Surface(AnySymbolId::TraitTypeMember(member)) => Some(member),
            ResolvedName::Local(_) | ResolvedName::Surface(_) => None,
        });

        let reference = NameReference::new(text, syntax.source(), token.range());

        if let Some(diagnostic) = lookup_diagnostic(&reference, DiagnosticNameKind::Type, &lookup) {
            self.diagnostics.add(diagnostic);
        }

        Ok(lookup)
    }

    pub(super) fn bind_path(
        &self,
        path: &PathSyntax,
    ) -> BindingQueryResult<MemberLookupResult<ResolvedName>, Upstream> {
        match path_references(path) {
            Some(names) => self.bind_path_names(names),
            None => Ok(MemberLookupResult::Malformed(Box::new([]))),
        }
    }

    fn bind_path_names(
        &self,
        names: Vec<NameReference>,
    ) -> BindingQueryResult<MemberLookupResult<ResolvedName>, Upstream> {
        let references = names.iter().map(NameReference::text).collect::<Vec<_>>();

        let Some(first) = references.first() else {
            return Ok(MemberLookupResult::Malformed(Box::new([])));
        };

        if references.len() == 1
            && let Some(parameter) = self.type_parameters.get(*first).copied()
        {
            return Ok(MemberLookupResult::Found(ResolvedName::Surface(parameter.into())));
        }

        // Compiler-owned surfaces may name their hidden representation types.
        // Every source declaration has a lexical module and uses ordinary lookup.
        if self.module.is_none()
            && matches!(
                self.symbols.symbol_origin(self.owner),
                Some(bray_symbols::SymbolOrigin::CompilerKnown | bray_symbols::SymbolOrigin::CompilerProvided)
            )
            && references.len() == 1
            && let Some(ty) = self.symbols.compiler_known_provider().internal_type(first)
        {
            return Ok(MemberLookupResult::Found(ResolvedName::Surface(ty.into_any())));
        }

        if references.len() == 1
            && let Some(context) = self.self_type
        {
            let contextual =
                lookup_surface_name(self.symbols, context.symbol(), first, crate::lookup::NameAccess::Local);

            if contextual != MemberLookupResult::NotFound {
                return Ok(contextual);
            }

            if let Some(application) = self.refined_application {
                let refined = self.semantic_values.trait_application_data(application).definition();

                let inherited = lookup_surface_name_with_imports(
                    self.symbols,
                    self.imports.imported_symbols()?,
                    refined.into(),
                    first,
                    crate::lookup::NameAccess::Internal,
                );

                if inherited != MemberLookupResult::NotFound {
                    return Ok(inherited);
                }
            }
        }

        let ambient = lookup_surface_name(
            self.symbols,
            self.symbols.compiler_known_environment().id().into(),
            first,
            crate::lookup::NameAccess::Local,
        );

        let Some(module) = self.module else {
            return Ok(ambient);
        };

        let ordinary = combine_name_lookups(
            lookup_surface_name(self.symbols, module.into(), first, crate::lookup::NameAccess::Local),
            ambient,
        );

        let imported_root = self.imports.imported_path_root(module, &references)?;

        bind_source_path(
            self.symbols,
            self.imports.declarations(),
            imported_root,
            module,
            names,
            crate::lookup::NameAccess::Local,
            ordinary,
            &mut |owner, name, access| self.imports.semantic_member_lookup(owner, name, access),
        )
    }

    fn report_lookup<T>(
        &mut self,
        path: &PathSyntax,
        expected: DiagnosticNameKind,
        result: &MemberLookupResult<T, ResolvedName>,
    ) {
        let Some(token) = path.identifier_tokens().last() else {
            return;
        };

        let Some(text) = token_text(path.source(), &token) else {
            return;
        };

        let reference = if matches!(result, MemberLookupResult::UndeclaredDependency) {
            NameReference::from_path(path, token.range())
        } else {
            NameReference::new(text, path.source(), token.range())
        };

        if let Some(diagnostic) = lookup_diagnostic(&reference, expected, result) {
            self.diagnostics.add(diagnostic);
        }
    }

    pub(super) fn named_type_parameters(
        &self,
        definition: NamedTypeSymbolId,
    ) -> BindingQueryResult<Vec<GenericParameterSymbolId>, Upstream> {
        let (type_parameters, const_parameters) = match definition {
            NamedTypeSymbolId::Struct(id) => match self.symbols.structure(id) {
                Some(symbol) => Some((symbol.generic_type_parameters(), symbol.generic_const_parameters())),
                None => self.imports.imported_symbols()?.and_then(|symbols| {
                    symbols
                        .structure(id)
                        .map(|symbol| (symbol.generic_type_parameters(), symbol.generic_const_parameters()))
                }),
            },
            NamedTypeSymbolId::Union(id) => match self.symbols.union(id) {
                Some(symbol) => Some((symbol.generic_type_parameters(), symbol.generic_const_parameters())),
                None => self.imports.imported_symbols()?.and_then(|symbols| {
                    symbols
                        .union(id)
                        .map(|symbol| (symbol.generic_type_parameters(), symbol.generic_const_parameters()))
                }),
            },
        }
        .ok_or(BindingQueryError::Binding(BindingError::SymbolRecordUnavailable(
            definition.into_any(),
        )))?;

        self.generic_parameters(type_parameters, const_parameters)
    }

    pub(super) fn callable_contract_parameters(
        &self,
        definition: bray_symbols::CallableContractSymbolId,
    ) -> BindingQueryResult<Vec<GenericParameterSymbolId>, Upstream> {
        let parameters = match self.symbols.callable_contract(definition) {
            Some(symbol) => Some((symbol.generic_type_parameters(), symbol.generic_const_parameters())),
            None => self.imports.imported_symbols()?.and_then(|symbols| {
                symbols
                    .callable_contract(definition)
                    .map(|symbol| (symbol.generic_type_parameters(), symbol.generic_const_parameters()))
            }),
        }
        .ok_or(BindingQueryError::Binding(BindingError::SymbolRecordUnavailable(
            definition.into(),
        )))?;

        self.generic_parameters(parameters.0, parameters.1)
    }

    pub(super) fn trait_parameters(
        &self,
        definition: TraitSymbolId,
    ) -> BindingQueryResult<Vec<GenericParameterSymbolId>, Upstream> {
        let parameters = match self.symbols.trait_symbol(definition) {
            Some(symbol) => Some((symbol.generic_type_parameters(), symbol.generic_const_parameters())),
            None => self.imports.imported_symbols()?.and_then(|symbols| {
                symbols
                    .trait_symbol(definition)
                    .map(|symbol| (symbol.generic_type_parameters(), symbol.generic_const_parameters()))
            }),
        }
        .ok_or(BindingQueryError::Binding(BindingError::SymbolRecordUnavailable(
            definition.into(),
        )))?;

        self.generic_parameters(parameters.0, parameters.1)
    }

    fn generic_parameters(
        &self,
        type_parameters: &[GenericTypeParameterSymbolId],
        const_parameters: &[GenericConstParameterSymbolId],
    ) -> BindingQueryResult<Vec<GenericParameterSymbolId>, Upstream> {
        let mut parameters = Vec::with_capacity(type_parameters.len() + const_parameters.len());

        for parameter in type_parameters {
            let ordinal = match self.symbols.generic_type_parameter(*parameter) {
                Some(record) => Some(record.ordinal()),
                None => self
                    .imports
                    .imported_symbols()?
                    .and_then(|symbols| symbols.generic_type_parameter(*parameter))
                    .map(|record| record.ordinal()),
            }
            .ok_or(BindingQueryError::Binding(BindingError::SymbolRecordUnavailable(
                (*parameter).into(),
            )))?;

            parameters.push((ordinal, GenericParameterSymbolId::from(*parameter)));
        }

        for parameter in const_parameters {
            let ordinal = match self.symbols.generic_const_parameter(*parameter) {
                Some(record) => Some(record.ordinal()),
                None => self
                    .imports
                    .imported_symbols()?
                    .and_then(|symbols| symbols.generic_const_parameter(*parameter))
                    .map(|record| record.ordinal()),
            }
            .ok_or(BindingQueryError::Binding(BindingError::SymbolRecordUnavailable(
                (*parameter).into(),
            )))?;

            parameters.push((ordinal, GenericParameterSymbolId::from(*parameter)));
        }

        parameters.sort_by_key(|(ordinal, _)| *ordinal);

        Ok(parameters.into_iter().map(|(_, parameter)| parameter).collect())
    }
}
