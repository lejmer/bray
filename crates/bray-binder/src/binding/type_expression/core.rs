use std::collections::BTreeMap;
use std::sync::Arc;

use bray_base::Cancellation;
use bray_compiler_known::RepresentationRole;
use bray_declarations::SyntaxAnchor;
use bray_diagnostics::{DiagnosticBag, DiagnosticResult};
use bray_source::SourceSpan;
use bray_symbols::{
    AnySymbolId, BorrowKind, ConstantTermData, GenericArgument, GenericOwnerId, GenericParameterSymbolId,
    GenericSubstitutionData, GenericTypeParameterSymbolId, ImportedSymbolSkeleton, ModuleSymbolId, SelfTypeContext,
    SemanticValueStore, SymbolGraph, SymbolName, TraitApplicationData, TraitApplicationId, TraitApplicationTemplate,
    TraitTypeMemberSymbolId, TypeData, TypeExpressionTemplate, TypeId,
};
use bray_syntax::{ImplementationSubjectSyntax, PathSyntax, SyntaxToken, TraitApplicationSyntax, TypeExpressionSyntax};

use super::contract::TypeExpressionScope;
use crate::{
    BindingError, BindingQueryContext, BindingQueryError, BindingQueryResult, ImportedPathRoot,
    InherentTypeMemberLookup,
};

/// Supplies source dependencies and demand-loaded semantic paths for type binding.
pub trait TypeExpressionImports<Upstream = std::convert::Infallible> {
    /// Returns the immutable source dependency declarations.
    fn declarations(&self) -> &bray_declarations::DeclarationTable;

    /// Selects an imported package root for a qualified source path.
    fn imported_path_root(
        &self,
        module: ModuleSymbolId,
        components: &[&str],
    ) -> BindingQueryResult<Option<ImportedPathRoot<'_>>, Upstream>;

    /// Resolves checked re-exports and associated declarations beyond the identity graph.
    fn semantic_member_lookup(
        &self,
        owner: AnySymbolId,
        name: &str,
        access: bray_symbols::NameAccess,
    ) -> BindingQueryResult<bray_symbols::MemberLookupResult<AnySymbolId>, Upstream>;

    /// Returns the imported identity skeleton when imported declaration details are required.
    fn imported_symbols(&self) -> BindingQueryResult<Option<&ImportedSymbolSkeleton>, Upstream>;

    /// Checks caller predicates carried by an explicitly contracted callable type.
    fn callable_type_contracts(
        &self,
        _owner: AnySymbolId,
        _syntax: bray_syntax::SyntaxNodeView<'_>,
        _callable: &TypeExpressionTemplate,
    ) -> BindingQueryResult<DiagnosticResult<bray_symbols::CallablePhaseBehaviors>, Upstream> {
        Err(BindingQueryError::DependencyUnavailable)
    }

    /// Returns the type template named by a callable contract or an implementation type member.
    ///
    /// Returns `None` when the definition's value is still being bound by a request that reached
    /// this reference, so the definition depends on itself.
    fn type_definition_value(
        &self,
        definition: AnySymbolId,
    ) -> BindingQueryResult<Option<Arc<DiagnosticResult<TypeExpressionTemplate>>>, Upstream>;

    /// Finds the type member `name` that an inherent implementation declares for a written type.
    ///
    /// `reference` is what the diagnostics of a member that doesn't apply to the type point to. Returns `None` when
    /// the member's type is still being bound by a request that reached this reference, so it depends on itself.
    fn inherent_type_member(
        &self,
        subject: &TypeExpressionTemplate,
        name: &str,
        reference: SourceSpan,
    ) -> BindingQueryResult<Option<InherentTypeMemberLookup>, Upstream>;
}

impl<T> TypeExpressionImports<T::UpstreamError> for T
where
    T: BindingQueryContext + ?Sized,
{
    fn declarations(&self) -> &bray_declarations::DeclarationTable {
        BindingQueryContext::declarations(self)
    }

    fn imported_path_root(
        &self,
        module: ModuleSymbolId,
        components: &[&str],
    ) -> BindingQueryResult<Option<ImportedPathRoot<'_>>, T::UpstreamError> {
        crate::lookup::visible_imported_path_root(self, module, components)
    }

    fn semantic_member_lookup(
        &self,
        owner: AnySymbolId,
        name: &str,
        access: bray_symbols::NameAccess,
    ) -> BindingQueryResult<bray_symbols::MemberLookupResult<AnySymbolId>, T::UpstreamError> {
        BindingQueryContext::semantic_member_lookup(self, owner, name, access)
    }

    fn imported_symbols(&self) -> BindingQueryResult<Option<&ImportedSymbolSkeleton>, T::UpstreamError> {
        BindingQueryContext::imported_symbols(self)
    }

    fn callable_type_contracts(
        &self,
        owner: AnySymbolId,
        syntax: bray_syntax::SyntaxNodeView<'_>,
        callable: &TypeExpressionTemplate,
    ) -> BindingQueryResult<DiagnosticResult<bray_symbols::CallablePhaseBehaviors>, T::UpstreamError> {
        BindingQueryContext::callable_type_contracts(self, owner, syntax, callable)
    }

    fn type_definition_value(
        &self,
        definition: AnySymbolId,
    ) -> BindingQueryResult<Option<Arc<DiagnosticResult<TypeExpressionTemplate>>>, T::UpstreamError> {
        BindingQueryContext::type_definition_value(self, definition)
    }

    fn inherent_type_member(
        &self,
        subject: &TypeExpressionTemplate,
        name: &str,
        reference: SourceSpan,
    ) -> BindingQueryResult<Option<InherentTypeMemberLookup>, T::UpstreamError> {
        BindingQueryContext::inherent_type_member(self, subject, name, reference)
    }
}

/// Binds declaration type syntax while preserving unchecked constant-expression occurrences.
pub struct TypeExpressionBinder<'binding_context, Upstream = std::convert::Infallible> {
    pub(super) symbols: &'binding_context SymbolGraph,
    pub(super) imports: &'binding_context dyn TypeExpressionImports<Upstream>,
    pub(super) semantic_values: &'binding_context SemanticValueStore,
    pub(super) owner: AnySymbolId,
    pub(super) module: Option<ModuleSymbolId>,
    pub(super) type_parameters: BTreeMap<SymbolName, GenericTypeParameterSymbolId>,
    pub(super) self_type: Option<SelfTypeContext>,
    pub(super) refined_application: Option<TraitApplicationId>,
    pub(super) cancellation: &'binding_context dyn Cancellation,
    pub(super) diagnostics: DiagnosticBag,
}

impl<'binding_context, Upstream> TypeExpressionBinder<'binding_context, Upstream> {
    /// Creates a binder for one declaration surface and its lexical generic scope.
    pub fn new(
        symbols: &'binding_context SymbolGraph,
        imports: &'binding_context dyn TypeExpressionImports<Upstream>,
        semantic_values: &'binding_context SemanticValueStore,
        scope: TypeExpressionScope,
        cancellation: &'binding_context dyn Cancellation,
    ) -> Self {
        let type_parameters = scope
            .type_parameters
            .into_iter()
            .map(|binding| (binding.name, binding.symbol))
            .collect();

        Self {
            symbols,
            imports,
            semantic_values,
            owner: scope.owner,
            module: scope.module,
            type_parameters,
            self_type: scope.self_type,
            refined_application: scope.refined_application,
            cancellation,
            diagnostics: DiagnosticBag::new(),
        }
    }

    /// Binds one type expression without checking embedded constant expressions.
    pub fn bind_type_expression(
        mut self,
        syntax: &TypeExpressionSyntax,
    ) -> BindingQueryResult<DiagnosticResult<TypeExpressionTemplate>, Upstream> {
        self.check_cancellation()?;

        let ty = self.bind_type(syntax)?;

        self.check_cancellation()?;

        Ok(DiagnosticResult::new(ty, self.diagnostics))
    }

    /// Binds type expressions through one shared declaration lookup environment.
    pub fn bind_type_expressions<'syntax>(
        mut self,
        syntax: impl IntoIterator<Item = &'syntax TypeExpressionSyntax>,
    ) -> BindingQueryResult<DiagnosticResult<Vec<TypeExpressionTemplate>>, Upstream> {
        self.check_cancellation()?;

        let mut types = Vec::new();

        for expression in syntax {
            types.push(self.bind_type(expression)?);
        }

        self.check_cancellation()?;

        Ok(DiagnosticResult::new(types, self.diagnostics))
    }

    /// Binds the implicit unit result of a callable with no result clause.
    pub fn bind_omitted_callable_result(
        mut self,
    ) -> BindingQueryResult<DiagnosticResult<TypeExpressionTemplate>, Upstream> {
        self.check_cancellation()?;

        let result = self.bind_compiler_known_type(RepresentationRole::Unit)?;

        self.check_cancellation()?;

        Ok(DiagnosticResult::new(result, self.diagnostics))
    }

    /// Binds one trait application, or returns no application with source diagnostics when binding fails.
    pub fn bind_trait_application(
        mut self,
        syntax: &TraitApplicationSyntax,
    ) -> BindingQueryResult<DiagnosticResult<Option<TraitApplicationTemplate>>, Upstream> {
        self.check_cancellation()?;

        let application = self.bind_trait(syntax)?;

        self.check_cancellation()?;

        Ok(DiagnosticResult::new(application, self.diagnostics))
    }

    /// Binds one implementation subject through ordinary type rules.
    pub fn bind_implementation_subject(
        mut self,
        syntax: &ImplementationSubjectSyntax,
    ) -> BindingQueryResult<DiagnosticResult<TypeExpressionTemplate>, Upstream> {
        self.check_cancellation()?;

        let ty = self.bind_type(&syntax.type_expression())?;

        self.check_cancellation()?;

        Ok(DiagnosticResult::new(ty, self.diagnostics))
    }

    pub(super) fn bind_type(
        &mut self,
        syntax: &TypeExpressionSyntax,
    ) -> BindingQueryResult<TypeExpressionTemplate, Upstream> {
        self.check_cancellation()?;

        if syntax.is_recovered() {
            return self.error_type_template();
        }

        if syntax.func_keyword().is_some() {
            return self.bind_callable_type(syntax);
        }

        if syntax.unit_keyword().is_some() {
            return self.bind_compiler_known_type(RepresentationRole::Unit);
        }

        if syntax.box_keyword().is_some() {
            return self.bind_box_type(syntax);
        }

        if syntax.view_keyword().is_some() {
            return self.bind_view_type(syntax);
        }

        if syntax.self_keyword().is_some() {
            let Some(context) = self.self_type else {
                self.diagnostics.add(super::diagnostic::self_outside_type_diagnostic(syntax));

                return self.error_type_template();
            };

            return self
                .intern_type(TypeData::ContextualSelf(context))
                .map(TypeExpressionTemplate::Resolved);
        }

        if syntax.ampersand_token().is_some() {
            return self.bind_borrow_type(syntax);
        }

        if syntax.question_token().is_some() {
            return self.bind_unary_type(syntax, TypeData::Nullable, TypeExpressionTemplate::Nullable);
        }

        if syntax.dot_token().is_some() {
            return if syntax.trait_applications().next().is_some() {
                self.bind_type_valued_member_projection(syntax)
            } else {
                self.bind_inherent_type_member(syntax)
            };
        }

        if syntax.generic_argument_lists().next().is_some() {
            return self.bind_generic_named_type(syntax);
        }

        if let Some(path) = syntax.path() {
            return self.bind_path_type(&path);
        }

        if syntax.open_paren_token().is_some() {
            return self.bind_grouped_or_tuple_type(syntax);
        }

        if syntax.open_bracket_token().is_some() {
            return if syntax.semicolon_token().is_some() {
                self.bind_array_type(syntax)
            } else {
                self.bind_unary_type(syntax, TypeData::Slice, TypeExpressionTemplate::Slice)
            };
        }

        Err(BindingQueryError::Binding(BindingError::SyntaxContract(
            SyntaxAnchor::from_node(syntax),
        )))
    }

    fn bind_borrow_type(
        &mut self,
        syntax: &TypeExpressionSyntax,
    ) -> BindingQueryResult<TypeExpressionTemplate, Upstream> {
        let target = self.bind_only_nested_type(syntax)?;

        let kind = if syntax.mut_token().is_some() {
            BorrowKind::Mutable
        } else {
            BorrowKind::Shared
        };

        self.bind_borrow_template(kind, target)
    }

    fn bind_unary_type(
        &mut self,
        syntax: &TypeExpressionSyntax,
        resolved: impl FnOnce(TypeId) -> TypeData,
        deferred: impl FnOnce(Arc<TypeExpressionTemplate>) -> TypeExpressionTemplate,
    ) -> BindingQueryResult<TypeExpressionTemplate, Upstream> {
        let target = self.bind_only_nested_type(syntax)?;

        match target.resolved_type() {
            Some(target) => self.intern_type(resolved(target)).map(TypeExpressionTemplate::Resolved),
            None => Ok(deferred(Arc::new(target))),
        }
    }

    pub(super) fn bind_only_nested_type(
        &mut self,
        syntax: &TypeExpressionSyntax,
    ) -> BindingQueryResult<TypeExpressionTemplate, Upstream> {
        let mut nested = syntax.type_expressions();

        let Some(target) = nested.next() else {
            return Err(BindingQueryError::Binding(BindingError::SyntaxContract(
                SyntaxAnchor::from_node(syntax),
            )));
        };

        if nested.next().is_some() {
            return Err(BindingQueryError::Binding(BindingError::SyntaxContract(
                SyntaxAnchor::from_node(syntax),
            )));
        }

        self.bind_type(&target)
    }

    fn bind_path_type(&mut self, path: &PathSyntax) -> BindingQueryResult<TypeExpressionTemplate, Upstream> {
        self.bind_named_path(path, None)
    }

    pub(super) fn bind_contextual_trait_type_member(
        &self,
        member: TraitTypeMemberSymbolId,
    ) -> BindingQueryResult<TypeExpressionTemplate, Upstream> {
        let Some(context @ SelfTypeContext::Trait(trait_definition)) = self.self_type else {
            return self.error_type_template();
        };

        // A member of a refined trait is projected through the application that the refinement refines.
        if let Some(application) = self.refined_application
            && self.symbols.containing_symbol(member.into()) != Some(trait_definition.into())
        {
            return self
                .intern_type(TypeData::TypeValuedMemberProjection {
                    subject: self.intern_type(TypeData::ContextualSelf(context))?,
                    application,
                    member,
                })
                .map(TypeExpressionTemplate::Resolved);
        }

        let parameters = self.trait_parameters(trait_definition)?;

        let arguments = parameters
            .iter()
            .copied()
            .map(|parameter| self.contextual_generic_argument(parameter))
            .collect::<BindingQueryResult<Vec<_>, Upstream>>()?;

        let owner = GenericOwnerId::try_new(trait_definition.into()).ok_or(BindingQueryError::Binding(
            BindingError::GenericOwnerUnavailable(trait_definition.into()),
        ))?;

        let substitution = GenericSubstitutionData::try_new(owner, parameters, arguments)
            .map_err(|error| BindingQueryError::Binding(BindingError::GenericSubstitution(error)))?;

        let substitution = self
            .semantic_values
            .intern_generic_substitution(substitution)
            .map_err(BindingQueryError::SemanticValue)?;

        let application = self
            .semantic_values
            .intern_trait_application(TraitApplicationData::new(trait_definition, substitution))
            .map_err(BindingQueryError::SemanticValue)?;

        self.intern_type(TypeData::TypeValuedMemberProjection {
            subject: self.intern_type(TypeData::ContextualSelf(context))?,
            application,
            member,
        })
        .map(TypeExpressionTemplate::Resolved)
    }

    fn contextual_generic_argument(
        &self,
        parameter: GenericParameterSymbolId,
    ) -> BindingQueryResult<GenericArgument, Upstream> {
        match parameter {
            GenericParameterSymbolId::Type(parameter) => {
                self.intern_type(TypeData::TypeParameter(parameter)).map(GenericArgument::Type)
            }
            GenericParameterSymbolId::Const(parameter) => self
                .semantic_values
                .intern_constant_term(ConstantTermData::Parameter(parameter))
                .map(GenericArgument::Constant)
                .map_err(BindingQueryError::SemanticValue),
        }
    }

    pub(super) fn intern_type(&self, data: TypeData) -> BindingQueryResult<TypeId, Upstream> {
        self.semantic_values.intern_type(data).map_err(BindingQueryError::SemanticValue)
    }

    pub(super) fn error_type(&self) -> BindingQueryResult<TypeId, Upstream> {
        self.intern_type(TypeData::Error)
    }

    pub(super) fn error_type_template(&self) -> BindingQueryResult<TypeExpressionTemplate, Upstream> {
        self.error_type().map(TypeExpressionTemplate::Resolved)
    }

    pub(super) fn require_resolved_type(
        &self,
        template: &TypeExpressionTemplate,
    ) -> BindingQueryResult<TypeId, Upstream> {
        template
            .resolved_type()
            .ok_or(BindingQueryError::Binding(BindingError::UnresolvedTypeTemplate))
    }

    fn bind_borrow_template(
        &self,
        kind: BorrowKind,
        target: TypeExpressionTemplate,
    ) -> BindingQueryResult<TypeExpressionTemplate, Upstream> {
        match target.resolved_type() {
            Some(target) => self
                .intern_type(TypeData::Borrow { kind, target })
                .map(TypeExpressionTemplate::Resolved),
            None => Ok(TypeExpressionTemplate::Borrow { kind, target: Arc::new(target) }),
        }
    }

    pub(super) fn check_cancellation(&self) -> BindingQueryResult<(), Upstream> {
        if self.cancellation.is_cancelled() {
            return Err(BindingQueryError::Cancelled);
        }

        Ok(())
    }
}

pub(super) fn token_text<'source>(
    source: &'source bray_source::SourceSnapshot,
    token: &SyntaxToken,
) -> Option<&'source str> {
    if token.is_missing() {
        return None;
    }

    token.text(source.text())
}
