// rust-style: allow(module-too-large, reason = "the compilation checker context keeps one complete lazy checker-query adapter")

use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock};

use bray_binder::{
    BindingQueryContext, BindingQueryError, SymbolQueryErrorProvider, SymbolQueryProvider,
};
use bray_bound_tree::{BoundSourceAnchor, BoundUnitKey};
use bray_checker::{
    CheckerOutcome, CheckerRequestContext, CheckerSemanticQueryProvider, CheckerSource,
    DefaultTargetValidityChecker, ImplementationHookResolution, TargetValidity,
    TargetValidityChecker, TargetValidityContext, TargetValidityRequest,
};
use bray_compiler_known::{
    COMPILER_KNOWN_CATALOG, RecognizedStandardLibraryDeclarationDescriptor,
    RecognizedStandardLibraryDeclarationIdentity, RecognizedStandardLibraryDeclarationOwner,
};
use bray_diagnostics::{DiagnosticBag, DiagnosticResult};
use bray_source::{SourceSnapshot, SourceSpan};
use bray_standard_library::{
    PUBLIC_STANDARD_LIBRARY_PACKAGE_IDENTITY, is_public_standard_library_package,
};
use bray_symbols::{
    AnySymbolId, AvailableCompilerKnownSymbols, DeclaredTypeRepresentation, GenericOwnerId,
    ImplementationInstanceId, ImplementationRequirementKey, ImplementationSelection,
    MemberLookupResult, NamedTypeSymbolId, PackageIdentity, SemanticValueStore, StructSymbol,
    StructSymbolId, SymbolName, SymbolQueryContract, SymbolQueryRequest, SymbolRelationshipKind,
    TraitApplicationId, TraitSymbolId, TraitTypeMemberSymbolId, TypeId, UnionSymbol, UnionSymbolId,
    UnionVariantSymbol, UnionVariantSymbolId, catalog_declaration_symbol_kind,
};
use bray_target::{TargetAtomicRepresentation, TargetProfile};

use super::Compilation;
use super::binder::CompilationBindingContext;
use super::implementation::{
    TypeValuedMemberResolution, implementation_fulfillments, selected_type_valued_member,
};
use super::standard_library::{ImportedStandardLibraryRecognition, source_standard_library_scope_owner};
use crate::fact::{CancellationToken, FactQueryError};

type CheckerQueryError = bray_checker::CheckerQueryError<FactQueryError>;
type CheckerQueryResult<T> = bray_checker::CheckerQueryResult<T, FactQueryError>;

pub(super) struct CompilationCheckerContext<'compilation> {
    binding_context: CompilationBindingContext<'compilation>,
    implementation_witnesses: Arc<[ImplementationInstanceId]>,
    type_equalities: DiagnosticResult<Vec<(TypeId, TypeId)>>,
    source_standard_library_implementations:
        OnceLock<Result<BTreeMap<AnySymbolId, ImplementationHookResolution>, CheckerQueryError>>,
}

impl<'compilation> CompilationCheckerContext<'compilation> {
    pub(super) fn new(binding_context: CompilationBindingContext<'compilation>) -> Self {
        Self {
            binding_context,
            implementation_witnesses: Arc::from([]),
            type_equalities: DiagnosticResult::new(Vec::new(), DiagnosticBag::new()),
            source_standard_library_implementations: OnceLock::new(),
        }
    }

    pub(super) fn with_implementation_witnesses(
        mut self,
        witnesses: impl IntoIterator<Item = ImplementationInstanceId>,
    ) -> Self {
        self.implementation_witnesses = witnesses.into_iter().collect::<Vec<_>>().into();

        self
    }

    pub(super) fn with_type_constraints(
        mut self,
        constraints: &[(GenericOwnerId, bray_symbols::CheckedConstraint)],
    ) -> Self {
        let equalities = constraints
            .iter()
            .filter_map(|(_, constraint)| constraint.type_equality_requirement())
            .collect();

        self.type_equalities = DiagnosticResult::new(equalities, DiagnosticBag::new());

        self
    }

    pub(super) fn with_contextual_self(
        mut self,
        binding: Option<(bray_symbols::SelfTypeContext, TypeId)>,
    ) -> Result<Self, FactQueryError> {
        if let Some((context, subject)) = binding {
            let contextual = self
                .binding_context
                .semantic_values()
                .intern_type(bray_symbols::TypeData::ContextualSelf(context))?;

            let (mut equalities, diagnostics) = self.type_equalities.into_parts();

            equalities.push((contextual, subject));
            self.type_equalities = DiagnosticResult::new(equalities, diagnostics);
        }

        Ok(self)
    }

    pub(super) fn symbols(&self) -> &bray_symbols::SymbolGraph {
        self.binding_context.symbols()
    }

    fn matching_implementation_witness(
        &self,
        requirement: ImplementationRequirementKey,
        witnesses: &[ImplementationInstanceId],
    ) -> CheckerQueryResult<Option<ImplementationInstanceId>> {
        let selected = super::implementation::matching_implementation_witness(
            &self.binding_context,
            requirement,
            witnesses,
        )
        .map_err(checker_query_error)?;

        match selected {
            Some(witness) => Ok(Some(witness)),
            None => super::implementation::matching_implementation_witness(
                &self.binding_context,
                requirement,
                &self.implementation_witnesses,
            )
            .map_err(checker_query_error),
        }
    }

    fn statically_establishes_copyability(
        &self,
        context: &bray_checker::SemanticUnitContext,
        ty: TypeId,
    ) -> CheckerQueryResult<bool> {
        let copyable_key = bray_compiler_known::CompilerKnownDeclarationKey::try_new("Copyable").unwrap_or_else(|| panic!("statically_establishes_copyability requires retained checked input: bray_compiler_known::CompilerKnownDeclarationKey::try_new(\"Copyable\"), ty: {ty:?}"));

        let copyable = self
            .available_compiler_known_symbols()
            .declaration_symbol::<TraitSymbolId>(&copyable_key).unwrap_or_else(|| panic!("statically_establishes_copyability requires retained checked input: self .available_compiler_known_symbols() .declaration_symbol::<TraitSymbolId>(&copyable_key), ty: {ty:?}"));

        let Some(mut symbol) = self
            .symbols()
            .symbol_for_key(context.key().declared_owner())
        else {
            panic!(
                "Canonical semantic value construction or lookup failed without an available store cause. in statically_establishes_copyability"
            );
        };

        loop {
            if let Some(owner) = GenericOwnerId::try_new(symbol)
                && self.generic_owner_establishes_copyability(context, owner, copyable, ty)?
            {
                return Ok(true);
            }

            let Some(containing) = self.symbols().containing_symbol(symbol) else {
                break;
            };

            symbol = containing;
        }

        Ok(false)
    }

    fn generic_owner_establishes_copyability(
        &self,
        context: &bray_checker::SemanticUnitContext,
        owner: GenericOwnerId,
        copyable: TraitSymbolId,
        ty: TypeId,
    ) -> CheckerQueryResult<bool> {
        let scope = self.generic_constraint_scope(context, owner)?;

        if *scope.value() == bray_checker::GenericConstraintScope::Unavailable {
            return Ok(false);
        }

        let constraints = self
            .binding_context
            .resolve_symbol_query(SymbolQueryRequest::<
                bray_symbols::GenericTypeConstraintsQuery,
            >::new(owner))
            .map_err(checker_binder_error)?;

        if constraints.diagnostics().has_errors() {
            return Ok(false);
        }

        let mut normalizer = bray_checker::TypeNormalizer::new(self, None);

        for constraint in constraints.value().constraints() {
            let Some((subject, application)) = constraint.trait_satisfaction_requirement() else {
                continue;
            };

            let application = self
                .binding_context
                .semantic_values()
                .trait_application_data(application);

            if application.definition() != copyable {
                continue;
            }

            if subject == ty
                || normalizer.normalize_type(subject)? == normalizer.normalize_type(ty)?
            {
                return Ok(true);
            }
        }

        Ok(false)
    }

    fn source_standard_library_implementations(
        &self,
    ) -> CheckerQueryResult<BTreeMap<AnySymbolId, ImplementationHookResolution>> {
        if !is_public_standard_library_source(self.binding_context.compilation()) {
            return Ok(BTreeMap::new());
        }

        let standard_library = standard_library_package_identity()?;
        let symbols = self.symbols();

        let Some(package) = symbols
            .packages()
            .iter()
            .find(|package| package.identity() == &standard_library)
        else {
            return Ok(BTreeMap::new());
        };

        let target = self
            .binding_context
            .compilation()
            .selected_target()
            .target();

        let mut implementations = BTreeMap::new();
        let mut declarations = BTreeMap::new();

        for descriptor in COMPILER_KNOWN_CATALOG.recognized_standard_library_declarations() {
            let owner = match descriptor.owner() {
                RecognizedStandardLibraryDeclarationOwner::Scope(scope) => {
                    let Some(owner) =
                        source_standard_library_scope_owner(symbols, package.id(), scope)
                    else {
                        continue;
                    };

                    owner
                }
                RecognizedStandardLibraryDeclarationOwner::Declaration(owner) => {
                    let Some(owner) = declarations.get(&owner).copied() else {
                        continue;
                    };

                    owner
                }
            };

            let Some(symbol) = source_standard_library_declaration(symbols, owner, descriptor)
            else {
                continue;
            };

            declarations.insert(descriptor.id(), symbol);

            let Some(hook) = descriptor.implementation_hook() else {
                continue;
            };

            implementations.insert(
                symbol,
                ImplementationHookResolution::new(
                    hook,
                    target.supports(descriptor.availability_rule()),
                ),
            );
        }

        Ok(implementations)
    }
}

fn source_standard_library_declaration(
    symbols: &bray_symbols::SymbolGraph,
    owner: AnySymbolId,
    descriptor: &RecognizedStandardLibraryDeclarationDescriptor,
) -> Option<AnySymbolId> {
    let kind = catalog_declaration_symbol_kind(descriptor.kind(), owner.kind())?;

    match descriptor.identity() {
        RecognizedStandardLibraryDeclarationIdentity::Name(name) => {
            let MemberLookupResult::Found(symbol) = symbols.lookup_member(owner, name.as_ref())
            else {
                return None;
            };

            (symbol.kind() == kind).then_some(symbol)
        }
        RecognizedStandardLibraryDeclarationIdentity::Ordinal(ordinal) => {
            let relationship = SymbolRelationshipKind::between(owner.kind(), kind)?;
            let ordinal = usize::try_from(*ordinal).ok()?;

            let symbol = symbols
                .declaration_children(owner)
                .iter()
                .copied()
                .filter(|member| {
                    SymbolRelationshipKind::between(owner.kind(), member.kind())
                        == Some(relationship)
                })
                .nth(ordinal)?;

            (symbol.kind() == kind).then_some(symbol)
        }
    }
}

fn is_public_standard_library_source(compilation: &Compilation) -> bool {
    compilation.package_source_authority().is_standard_library()
        && is_public_standard_library_package(compilation.package_identity())
}

fn standard_library_package_identity() -> CheckerQueryResult<PackageIdentity> {
    Ok(
        PackageIdentity::try_new(PUBLIC_STANDARD_LIBRARY_PACKAGE_IDENTITY).unwrap_or_else(|| {
            panic!(
                "standard_library_package_identity must satisfy its checked construction contract"
            )
        }),
    )
}

impl CheckerRequestContext for CompilationCheckerContext<'_> {
    type UpstreamError = FactQueryError;

    fn maximum_recursion_depth(&self) -> usize {
        self.binding_context
            .compilation()
            .semantic_recursion_limit()
    }

    fn for_each_index(
        &self,
        count: usize,
        work: &(dyn Fn(usize) + Sync),
    ) -> CheckerQueryResult<()> {
        self.binding_context
            .compilation()
            .state
            .fact_runtime
            .map_indexed(count, work)
            .map(drop)
            .map_err(checker_query_error)
    }

    fn generic_constraint_scope(
        &self,
        context: &bray_checker::SemanticUnitContext,
        owner: GenericOwnerId,
    ) -> CheckerQueryResult<DiagnosticResult<bray_checker::GenericConstraintScope>> {
        super::generic_constraint::generic_constraint_scope(
            &self.binding_context,
            context.key(),
            owner,
        )
        .map_err(checker_query_error)
    }

    fn inherited_callable_substitution(
        &self,
        instance: bray_symbols::CallableInstanceData,
    ) -> CheckerQueryResult<DiagnosticResult<Option<bray_symbols::GenericSubstitutionId>>> {
        self.binding_context
            .compilation()
            .inherited_callable_substitution(&self.binding_context, instance)
            .map_err(checker_query_error)
    }

    fn enclosing_self_type_context(
        &self,
        symbol: AnySymbolId,
    ) -> CheckerQueryResult<Option<bray_symbols::SelfTypeContext>> {
        self.binding_context
            .enclosing_self_type_context(symbol)
            .map_err(checker_binder_error)
    }

    fn implementation_subject_type(
        &self,
        implementation: bray_symbols::ImplementationSymbolId,
    ) -> CheckerQueryResult<DiagnosticResult<TypeId>> {
        let mut diagnostics = bray_diagnostics::DiagnosticBag::new();

        let ty = self
            .binding_context
            .compilation()
            .resolve_implementation_self_type(
                &self.binding_context,
                implementation,
                &mut diagnostics,
            )
            .map_err(checker_query_error)?;

        Ok(DiagnosticResult::new(ty, diagnostics))
    }

    fn dispatch_requirement(
        &self,
        dispatch: bray_symbols::TraitConstraintDispatch,
    ) -> CheckerQueryResult<ImplementationRequirementKey> {
        super::implementation::dispatch_requirement(&self.binding_context, dispatch)
    }

    fn witness_callable(
        &self,
        callable: bray_symbols::CallableInstanceId,
        requirement: ImplementationRequirementKey,
        witnesses: &[ImplementationInstanceId],
    ) -> CheckerQueryResult<
        Option<(
            bray_symbols::CallableInstanceData,
            bray_symbols::SelfTypeContext,
            bray_symbols::ImplementationInstanceId,
        )>,
    > {
        let selected = self.implementation_selection(requirement, witnesses)?;

        let ImplementationSelection::Selected(witness) = selected.value() else {
            return Ok(None);
        };

        super::implementation::witness_callable(
            &self.binding_context,
            callable,
            requirement,
            *witness,
        )
    }

    fn callable_predicate_contracts(
        &self,
        callable: bray_symbols::CallableSymbolId,
    ) -> CheckerQueryResult<
        bray_diagnostics::DiagnosticResult<Arc<[bray_symbols::CallableContractClause]>>,
    > {
        self.binding_context
            .resolve_symbol_query(SymbolQueryRequest::<
                bray_symbols::CallablePredicateContractsQuery,
            >::new(callable))
            .map(|result| {
                bray_diagnostics::DiagnosticResult::new(
                    Arc::clone(result.value()),
                    result.diagnostics().clone(),
                )
            })
            .map_err(checker_binder_error)
    }

    fn classify_trusted_completion(
        &self,
        contract: &mut bray_checker::TrustedCallContract,
        diagnostics: &mut bray_diagnostics::DiagnosticBag,
    ) -> CheckerQueryResult<()> {
        self.binding_context.compilation()
            .classify_trusted_completion(contract, self.binding_context.cancellation(), diagnostics)
            .map_err(checker_query_error)
    }

    fn callable_result_dependencies(
        &self,
        callable: bray_symbols::CallableSymbolId,
    ) -> CheckerQueryResult<bray_symbols::DependencyContractTemplateId> {
        self.binding_context
            .resolve_symbol_query(SymbolQueryRequest::<
                bray_symbols::CallableResultDependenciesQuery,
            >::new(callable))
            .map(|result| *result.value())
            .map_err(checker_binder_error)
    }

    fn anonymous_result_dependencies(
        &self,
        key: &bray_bound_tree::BoundUnitKey,
    ) -> CheckerQueryResult<bray_symbols::DependencyContractTemplateId> {
        super::binder::anonymous_result_dependencies(&self.binding_context, key)
            .map(|result| *result.value())
            .map_err(checker_binder_error)
    }

    fn static_result_dependencies(
        &self,
        declaration: bray_symbols::StaticSymbolId,
    ) -> CheckerQueryResult<bray_symbols::DependencyContractTemplateId> {
        super::binder::static_result_dependencies(&self.binding_context, declaration)
            .map(|result| *result.value())
            .map_err(checker_binder_error)
    }

    fn default_result_dependencies(
        &self,
        provider: bray_symbols::DefaultValueProvider,
    ) -> CheckerQueryResult<bray_symbols::DependencyContractTemplateId> {
        super::binder::default_result_dependencies(&self.binding_context, provider)
            .map_err(checker_binder_error)
    }

    fn semantic_values(&self) -> &SemanticValueStore {
        self.binding_context.semantic_values()
    }

    fn type_equalities(&self) -> DiagnosticResult<&[(TypeId, TypeId)]> {
        // Normalization shares the immutable diagnostics of the lexical premises.
        DiagnosticResult::new(
            self.type_equalities.value().as_slice(),
            self.type_equalities.diagnostics().clone(),
        )
    }

    fn symbols(&self) -> &bray_symbols::SymbolGraph {
        CompilationCheckerContext::symbols(self)
    }

    fn symbol_key(
        &self,
        symbol: AnySymbolId,
    ) -> CheckerQueryResult<Option<&bray_symbols::SymbolKey>> {
        self.binding_context
            .symbol_key(symbol)
            .map_err(checker_binder_error)
    }

    fn lookup_member(
        &self,
        owner: AnySymbolId,
        name: &str,
    ) -> CheckerQueryResult<MemberLookupResult<AnySymbolId>> {
        self.binding_context
            .lookup_member(owner, name)
            .map_err(checker_binder_error)
    }

    fn check_member_access(
        &self,
        unit: bray_bound_tree::BoundUnitView<'_>,
        reference: bray_bound_tree::AnyBoundNodeId,
        owner: AnySymbolId,
        member: AnySymbolId,
    ) -> CheckerQueryResult<DiagnosticResult<bool>> {
        let mut diagnostics = bray_diagnostics::DiagnosticBag::new();

        let accessible = bray_binder::check_member_access(
            &self.binding_context,
            unit,
            reference,
            owner,
            member,
            &mut diagnostics,
        )
        .map_err(checker_binder_error)?;

        Ok(DiagnosticResult::new(accessible, diagnostics))
    }

    fn member_name(&self, member: AnySymbolId) -> CheckerQueryResult<Option<&SymbolName>> {
        self.binding_context
            .member_name(member)
            .map_err(checker_binder_error)
    }

    fn callable_parameter(
        &self,
        parameter: bray_symbols::CallableParameterSymbolId,
    ) -> CheckerQueryResult<Option<&bray_symbols::CallableParameterSymbol>> {
        self.binding_context.callable_parameter(parameter).map_err(checker_binder_error)
    }

    fn structure(&self, id: StructSymbolId) -> CheckerQueryResult<Option<&StructSymbol>> {
        self.binding_context
            .structure(id)
            .map_err(checker_binder_error)
    }

    fn open_named_type(&self, definition: NamedTypeSymbolId) -> CheckerQueryResult<TypeId> {
        super::substitution::open_named_type(&self.binding_context, definition).map_err(checker_query_error)
    }

    fn struct_field(
        &self,
        id: bray_symbols::StructFieldSymbolId,
    ) -> CheckerQueryResult<Option<&bray_symbols::StructFieldSymbol>> {
        self.binding_context
            .struct_field(id)
            .map_err(checker_binder_error)
    }

    fn union(&self, id: UnionSymbolId) -> CheckerQueryResult<Option<&UnionSymbol>> {
        self.binding_context.union(id).map_err(checker_binder_error)
    }

    fn union_variant(
        &self,
        id: UnionVariantSymbolId,
    ) -> CheckerQueryResult<Option<&UnionVariantSymbol>> {
        self.binding_context
            .union_variant(id)
            .map_err(checker_binder_error)
    }

    fn union_payload_field(
        &self,
        id: bray_symbols::UnionPayloadFieldSymbolId,
    ) -> CheckerQueryResult<Option<&bray_symbols::UnionPayloadFieldSymbol>> {
        self.binding_context
            .union_payload_field(id)
            .map_err(checker_binder_error)
    }

    fn available_compiler_known_symbols(&self) -> &AvailableCompilerKnownSymbols {
        self.binding_context
            .compilation()
            .selected_target()
            .available_compiler_known_symbols()
    }

    fn recognized_standard_library_implementation_hook(
        &self,
        symbol: AnySymbolId,
    ) -> CheckerQueryResult<Option<ImplementationHookResolution>> {
        let compilation = self.binding_context.compilation();

        let source = if is_public_standard_library_source(compilation) {
            // Source identities belong to this context's discovery or product graph.
            Some(
                self.source_standard_library_implementations
                    .get_or_init(|| self.source_standard_library_implementations())
                    .as_ref()
                    .map_err(Clone::clone)?,
            )
        } else {
            None
        };

        let imported = compilation
            .imported_standard_library_recognition(self.binding_context.cancellation())
            .map_err(checker_query_error)?;

        Ok(imported
            .and_then(|imported| imported.implementation_hook(symbol))
            .or_else(|| source.and_then(|source| source.get(&symbol).copied())))
    }

    fn recognized_standard_library_callable(
        &self,
        hook: bray_compiler_known::ImplementationHook,
    ) -> CheckerQueryResult<
        Option<(bray_symbols::CallableSymbolId, Vec<bray_symbols::GenericParameterSymbolId>)>,
    > {
        let compilation = self.binding_context.compilation();

        let imported = compilation
            .imported_standard_library_recognition(self.binding_context.cancellation())
            .map_err(checker_query_error)?
            .and_then(|imported| imported.callable(hook));

        if let Some(callable) = imported {
            let symbols = self
                .binding_context
                .imported_symbols()
                .map_err(checker_binder_error)?
                .expect("an imported recognized declaration retains its provider");

            let parameters = super::binder::generic_parameter_ids(symbols, callable.into_any())
                .map_err(checker_binder_error)?;

            return Ok(Some((callable, parameters)));
        }

        if !is_public_standard_library_source(compilation) {
            return Ok(None);
        }

        let source = self
            .source_standard_library_implementations
            .get_or_init(|| self.source_standard_library_implementations())
            .as_ref()
            .map_err(Clone::clone)?;

        let Some(callable) = source
            .iter()
            .find(|(_, resolution)| resolution.hook() == hook && resolution.is_available())
            .and_then(|(symbol, _)| bray_symbols::CallableSymbolId::try_from_any(*symbol))
        else {
            return Ok(None);
        };

        let parameters = super::binder::generic_parameter_ids(self.symbols(), callable.into_any())
            .map_err(checker_binder_error)?;

        Ok(Some((callable, parameters)))
    }

    fn selected_target(&self) -> &TargetProfile {
        self.binding_context
            .compilation()
            .selected_target()
            .target()
            .profile()
    }

    fn checked_constant_expression(
        &self,
        occurrence: bray_symbols::ConstantExpressionOccurrence,
    ) -> CheckerQueryResult<DiagnosticResult<bray_symbols::ConstantTermId>> {
        // The checker request contract returns an owned result across the crate boundary.
        self.binding_context
            .compilation()
            .embedded_constant_term_with_cancellation(
                occurrence,
                self.binding_context.cancellation(),
            )
            .map(|result| (*result).clone())
            .map_err(checker_query_error)
    }

    fn normalize_array_length(
        &self,
        term: bray_symbols::ConstantTermId,
    ) -> CheckerQueryResult<DiagnosticResult<bray_symbols::ConstantTermId>> {
        let values = self.semantic_values();

        if matches!(
            values.constant_term_data(term),
            bray_symbols::ConstantTermData::IntegerLiteral {
                ty: bray_symbols::TargetSizedIntegerType::Usize,
                ..
            }
        ) || !values.constant_term_is_closed(term)
        {
            return Ok(DiagnosticResult::without_diagnostics(term));
        }

        let resolver = crate::compilation::constant::CompilationConstantTemplateResolver::new(
            self.binding_context.compilation(),
            self.binding_context.cancellation(),
        )
        .with_implementation_witnesses(&self.implementation_witnesses);

        let result_type = bray_checker::representation_type_for_context(
            self,
            bray_compiler_known::RepresentationRole::ScalarUsize,
        );

        let evaluated = checker_result(bray_checker::evaluate_constant_term(
            self,
            term,
            result_type,
            &resolver,
            None,
        ))
        .map_err(checker_query_error)?;

        Ok(evaluated.map(|evaluated| {
            let Some(evaluated) = evaluated else {
                return term;
            };

            let data = values.constant_value_data(evaluated.value());

            let bray_symbols::ConstantValueKind::Integer(value) = data.kind() else {
                panic!("checked array extent must retain its integer value: {term:?}");
            };

            // IntegerConstant shares its immutable arbitrary-precision value.
            values
                .intern_constant_term(bray_symbols::ConstantTermData::IntegerLiteral {
                    ty: bray_symbols::TargetSizedIntegerType::Usize,
                    value: value.clone(),
                })
                .expect("checked array extent retains a valid semantic value")
        }))
    }

    fn normalize_constant_argument(
        &self,
        parameter: bray_symbols::GenericConstParameterSymbolId,
        substitution: bray_symbols::GenericSubstitutionId,
        contextual_self: Option<(bray_symbols::SelfTypeContext, TypeId)>,
        term: bray_symbols::ConstantTermId,
    ) -> CheckerQueryResult<DiagnosticResult<bray_symbols::ConstantTermId>> {
        let values = self.semantic_values();

        if matches!(
            values.constant_term_data(term),
            bray_symbols::ConstantTermData::Value(_)
        ) || !values.constant_term_is_closed(term)
        {
            return Ok(DiagnosticResult::without_diagnostics(term));
        }

        let template = self
            .binding_context
            .resolve_symbol_query(SymbolQueryRequest::<
                bray_symbols::GenericConstParameterDeclaredTypeQuery,
            >::new(parameter))
            .map_err(checker_binder_error)?;

        let compilation = self.binding_context.compilation();

        let constants = compilation
            .checked_constant_terms_for_templates_with_cancellation(
                [template.value()],
                self.binding_context.cancellation(),
            )
            .map_err(checker_query_error)?;

        let mut diagnostics =
            DiagnosticBag::merged_all([template.diagnostics(), constants.diagnostics()]);

        if diagnostics.has_errors() {
            return Ok(DiagnosticResult::new(term, diagnostics));
        }

        let ty = bray_checker::resolve_type_expression_template(
            values,
            template.value(),
            constants.value(),
        )
        .expect("checked constant parameter retains its declared type");

        let ty = values
            .substitute_type(ty, substitution)
            .expect("constant parameter type uses established generic bindings");

        let ty = match contextual_self {
            Some((context, subject)) => values
                .substitute_contextual_self(ty, context, subject)
                .expect("constant parameter type retains selected Self"),
            None => ty,
        };

        let mut normalizer = bray_checker::TypeNormalizer::new(self, Some(substitution));
        let ty = normalizer.normalize_type(ty)?;

        diagnostics.extend(normalizer.take_diagnostics());

        if diagnostics.has_errors() || !values.type_is_concrete(ty) {
            return Ok(DiagnosticResult::new(term, diagnostics));
        }

        let resolver = crate::compilation::constant::CompilationConstantTemplateResolver::new(
            compilation,
            self.binding_context.cancellation(),
        );

        let evaluated = checker_result(bray_checker::evaluate_constant_term(
            self, term, ty, &resolver, None,
        ))
        .map_err(checker_query_error)?;

        diagnostics.extend(evaluated.diagnostics().iter().cloned());

        let normalized = evaluated.value().as_ref().map_or(term, |evaluated| {
            values
                .intern_constant_term(bray_symbols::ConstantTermData::Value(evaluated.value()))
                .expect("evaluated generic constant retains its materialized value")
        });

        Ok(DiagnosticResult::new(normalized, diagnostics))
    }

    fn generic_constraints(
        &self,
        obligation: bray_symbols::GenericConstraintObligationKey,
    ) -> CheckerQueryResult<DiagnosticResult<bray_symbols::ProofOutcome>> {
        match self
            .binding_context
            .compilation()
            .generic_constraint_satisfaction_with_cancellation(
                obligation,
                self.binding_context.cancellation(),
            ) {
            Ok(result) => Ok((*result).clone()),
            Err(FactQueryError::Cycle(_)) => Ok(DiagnosticResult::without_diagnostics(
                bray_symbols::ProofOutcome::Unknown,
            )),
            Err(error) => Err(checker_query_error(error)),
        }
    }

    fn implementation_selection(
        &self,
        requirement: ImplementationRequirementKey,
        witnesses: &[ImplementationInstanceId],
    ) -> CheckerQueryResult<DiagnosticResult<ImplementationSelection>> {
        if let Some(witness) = self.matching_implementation_witness(requirement, witnesses)? {
            return Ok(DiagnosticResult::without_diagnostics(
                ImplementationSelection::Selected(witness),
            ));
        }

        self.binding_context
            .compilation()
            .implementation_selection_result_with_cancellation(
                requirement,
                self.binding_context.cancellation(),
            )
            .map(|result| (*result).clone())
            .map_err(checker_query_error)
    }

    fn implementation_selection_with_constraint_evidence(
        &self,
        requirement: ImplementationRequirementKey,
        evidence: &[(TypeId, TraitApplicationId)],
    ) -> CheckerQueryResult<DiagnosticResult<ImplementationSelection>> {
        if let Some(witness) = self.matching_implementation_witness(requirement, &[])? {
            return Ok(DiagnosticResult::without_diagnostics(
                ImplementationSelection::Selected(witness),
            ));
        }

        self.binding_context
            .compilation()
            .implementation_selection_with_constraint_evidence(
                requirement,
                evidence,
                self.binding_context.cancellation(),
            )
            .map_err(checker_query_error)
    }

    fn selected_type_valued_member(
        &self,
        subject: TypeId,
        application: TraitApplicationId,
        member: TraitTypeMemberSymbolId,
    ) -> CheckerQueryResult<DiagnosticResult<Option<TypeId>>> {
        if let Some(ty) =
            bray_checker::built_in_operation_result_type(self, subject, application, member)
        {
            return Ok(DiagnosticResult::without_diagnostics(Some(ty)));
        }

        let requirement = ImplementationRequirementKey::new(subject, application);

        let (instance, mut diagnostics) =
            if let Some(instance) = self.matching_implementation_witness(requirement, &[])? {
                (instance, bray_diagnostics::DiagnosticBag::new())
            } else {
                let selection = self
                    .binding_context
                    .compilation()
                    .implementation_selection_result_with_cancellation(
                        requirement,
                        self.binding_context.cancellation(),
                    )
                    .map_err(checker_query_error)?;

                let diagnostics = selection.diagnostics().clone();

                let ImplementationSelection::Selected(instance) = selection.value() else {
                    return Ok(DiagnosticResult::new(None, diagnostics));
                };

                (*instance, diagnostics)
            };

        let instance = self
            .semantic_values()
            .implementation_instance_data(instance);

        let fulfillments =
            implementation_fulfillments(&self.binding_context, instance.definition())
                .map_err(checker_query_error)?;

        let resolved = selected_type_valued_member(
            &self.binding_context,
            instance.substitution(),
            fulfillments.types,
            member,
            &mut diagnostics,
        )
        .map_err(checker_query_error)?;

        let ty = match resolved {
            TypeValuedMemberResolution::Resolved(ty) => Some(ty),
            TypeValuedMemberResolution::Invalid | TypeValuedMemberResolution::Deferred => None,
        };

        Ok(DiagnosticResult::new(ty, diagnostics))
    }

    fn storage_declaration_type(
        &self,
        member: AnySymbolId,
    ) -> CheckerQueryResult<Arc<DiagnosticResult<bray_symbols::TypeExpressionTemplate>>> {
        match member {
            AnySymbolId::StructField(field) => {
                self.resolve_symbol_query(bray_symbols::SymbolQueryRequest::<
                    bray_symbols::StructFieldTypeQuery,
                >::new(field))
            }
            AnySymbolId::UnionPayloadField(field) => {
                self.resolve_symbol_query(bray_symbols::SymbolQueryRequest::<
                    bray_symbols::UnionPayloadFieldTypeQuery,
                >::new(field))
            }
            AnySymbolId::Static(declaration) => {
                self.resolve_symbol_query(bray_symbols::SymbolQueryRequest::<
                    bray_symbols::StaticDeclaredTypeQuery,
                >::new(declaration))
            }
            _ => panic!("storage declaration type requires a checked field or static: {member:?}"),
        }
    }

    fn declared_type_representation(
        &self,
        subject: NamedTypeSymbolId,
    ) -> CheckerQueryResult<DiagnosticResult<DeclaredTypeRepresentation>> {
        // The checker request contract returns an owned result across the crate boundary.
        self.binding_context
            .compilation()
            .declared_type_representation_with_cancellation(
                subject,
                self.binding_context.cancellation(),
            )
            .map(|result| (*result).clone())
            .map_err(checker_query_error)
    }

    fn raw_buffer_element(
        &self,
        definition: bray_symbols::NamedTypeSymbolId,
        substitution: bray_symbols::GenericSubstitutionId,
    ) -> CheckerQueryResult<Option<TypeId>> {
        self.binding_context
            .compilation()
            .raw_buffer_element(
                definition,
                substitution,
                self.binding_context.cancellation(),
            )
            .map_err(checker_query_error)
    }

    fn standard_deallocation_completes(&self) -> CheckerQueryResult<bool> {
        self.binding_context
            .compilation()
            .standard_deallocation_is_total(&self.binding_context)
            .map_err(checker_query_error)
    }

    fn plain_storage_atomic_representation(
        &self,
        ty: TypeId,
    ) -> CheckerQueryResult<Option<TargetAtomicRepresentation>> {
        self.binding_context
            .compilation()
            .plain_storage_atomic_representation(ty, self.binding_context.cancellation())
            .map_err(checker_query_error)
    }

    fn storage_protocol_callable(
        &self,
        storage: TypeId,
        target: TypeId,
        member: &bray_compiler_known::CompilerKnownDeclarationKey,
    ) -> CheckerQueryResult<
        DiagnosticResult<
            Option<(
                bray_symbols::CallableInstanceData,
                bray_symbols::CallableSignature,
            )>,
        >,
    > {
        let selected = super::operation::selected_storage_callable(
            self.binding_context.compilation(),
            &self.binding_context,
            storage,
            target,
            member,
            self.binding_context.cancellation(),
        )
        .map_err(checker_query_error)?;

        let (selected, diagnostics) = selected.into_parts();

        Ok(DiagnosticResult::new(
            selected.map(|(_, _, callable, signature)| (callable, signature)),
            diagnostics,
        ))
    }

    fn constrained_storage_protocol_callable(
        &self,
        owner: AnySymbolId,
        storage: TypeId,
        target: TypeId,
        member: &bray_compiler_known::CompilerKnownDeclarationKey,
    ) -> CheckerQueryResult<
        Option<(
            bray_symbols::CallableInstanceData,
            bray_symbols::CallableSignature,
            bray_symbols::TraitConstraintDispatch,
        )>,
    > {
        super::operation::constrained_storage_callable(
            self.binding_context.compilation(),
            &self.binding_context,
            owner,
            storage,
            target,
            member,
        )
        .map_err(checker_query_error)
    }

    fn lifecycle_callable(
        &self,
        ty: TypeId,
        slot: bray_symbols::TypeAssociatedLifecycleSlot,
    ) -> CheckerQueryResult<
        DiagnosticResult<
            Option<(
                bray_symbols::CallableInstanceData,
                bray_symbols::CallableSignature,
            )>,
        >,
    > {
        self.binding_context
            .compilation()
            .selected_lifecycle_signature(ty, slot, self.binding_context.cancellation())
            .map_err(checker_query_error)
    }

    fn declared_type_lifecycle(
        &self,
        subject: NamedTypeSymbolId,
    ) -> CheckerQueryResult<DiagnosticResult<bray_symbols::TypeLifecycle>> {
        let surface = self
            .binding_context
            .compilation()
            .type_associated_surface_result_with_cancellation(
                subject,
                self.binding_context.cancellation(),
            )
            .map_err(checker_query_error)?;

        use bray_symbols::{TypeAssociatedLifecycleSlot, TypeLifecycle};

        let lifecycle = surface.value().lifecycle_members().iter().fold(
            TypeLifecycle::None,
            |current, member| match member.slot() {
                TypeAssociatedLifecycleSlot::Finalizer => TypeLifecycle::Graceful,
                TypeAssociatedLifecycleSlot::Destructor if current == TypeLifecycle::None => {
                    TypeLifecycle::Destruction
                }
                _ => current,
            },
        );

        Ok(DiagnosticResult::new(
            lifecycle,
            surface.diagnostics().clone(),
        ))
    }

    fn statically_establishes_copyability(
        &self,
        context: &bray_checker::SemanticUnitContext,
        ty: TypeId,
    ) -> CheckerQueryResult<bool> {
        CompilationCheckerContext::statically_establishes_copyability(self, context, ty)
    }

    fn source(&self, anchor: BoundSourceAnchor) -> CheckerSource<'_> {
        checker_source(self.binding_context.compilation(), anchor)
    }

    fn source_syntax(&self, anchor: bray_declarations::SyntaxAnchor) -> CheckerSource<'_> {
        checker_syntax_source(self.binding_context.compilation(), anchor)
    }

    fn cancellation(&self) -> &dyn bray_base::Cancellation {
        self.binding_context.cancellation()
    }
}

pub(in crate::compilation) fn checker_query_error(error: FactQueryError) -> CheckerQueryError {
    match error {
        FactQueryError::Cancelled => CheckerQueryError::Cancelled,
        error => CheckerQueryError::Upstream(error),
    }
}

struct CompilationTargetValidityContext<'compilation> {
    compilation: &'compilation Compilation,
    cancellation: &'compilation CancellationToken,
}

impl TargetValidityContext for CompilationTargetValidityContext<'_> {
    fn selected_target(&self) -> &TargetProfile {
        self.compilation.selected_target().target().profile()
    }

    fn source(&self, anchor: BoundSourceAnchor) -> CheckerSource<'_> {
        checker_source(self.compilation, anchor)
    }

    fn cancellation(&self) -> &dyn bray_base::Cancellation {
        self.cancellation
    }
}

fn checker_source_snapshot(
    compilation: &Compilation,
    anchor: BoundSourceAnchor,
) -> &SourceSnapshot {
    let source_id = anchor.syntax().source_id();

    let Some(source) = compilation.source(source_id) else {
        panic!("bound source {source_id:?} must exist in the immutable compilation snapshot");
    };

    if source.version() != anchor.source_version() {
        panic!(
            "bound source {source_id:?} requires revision {:?}, but the immutable compilation has {:?}",
            anchor.source_version(),
            source.version(),
        );
    }

    source
}

fn checker_source(compilation: &Compilation, anchor: BoundSourceAnchor) -> CheckerSource<'_> {
    let source = checker_source_snapshot(compilation, anchor);
    let range = anchor.syntax().range();
    let span = SourceSpan::new(source.source_id(), range);

    let Some(text) = source.text_slice(range) else {
        panic!("bound source span {span:?} must be a valid UTF-8 range in its snapshot");
    };

    CheckerSource::new(span, text)
}

fn checker_syntax_source(
    compilation: &Compilation,
    anchor: bray_declarations::SyntaxAnchor,
) -> CheckerSource<'_> {
    let source_id = anchor.source_id();

    let Some(source) = compilation.source(source_id) else {
        panic!("bound source {source_id:?} must exist in the immutable compilation snapshot");
    };

    let span = SourceSpan::new(source_id, anchor.range());

    let Some(text) = source.text_slice(span.range()) else {
        panic!("bound source span {span:?} must be a valid UTF-8 range in its snapshot");
    };

    CheckerSource::new(span, text)
}

pub(in crate::compilation) fn checker_binder_error(
    error: BindingQueryError<FactQueryError>,
) -> CheckerQueryError {
    match super::binder::binding_query_error(error) {
        FactQueryError::Cancelled => CheckerQueryError::Cancelled,
        error => CheckerQueryError::Upstream(error),
    }
}

impl<'compilation, C> CheckerSemanticQueryProvider<C> for CompilationCheckerContext<'compilation>
where
    C: SymbolQueryContract,
    CompilationBindingContext<'compilation>:
        SymbolQueryErrorProvider<UpstreamError = FactQueryError> + SymbolQueryProvider<C>,
{
    fn resolve_symbol_query(
        &self,
        request: SymbolQueryRequest<C>,
    ) -> CheckerQueryResult<
        Arc<bray_diagnostics::DiagnosticResult<<C as bray_symbols::SymbolQueryContract>::Value>>,
    > {
        self.binding_context
            .resolve_symbol_query(request)
            .map_err(checker_binder_error)
    }
}

impl Compilation {
    pub(in crate::compilation) fn imported_standard_library_recognition(
        &self,
        cancellation: &CancellationToken,
    ) -> Result<Option<&ImportedStandardLibraryRecognition>, FactQueryError> {
        self.query_with_cancellation(
            crate::fact::CompilationFactKey::ImportedStandardLibraryRecognition,
            &self.state.imported_standard_library_recognition,
            cancellation,
            |cancellation| {
                let imported =
                    self.imported_symbol_skeleton_result_with_cancellation(cancellation)?;

                let Some(imported) = imported.value() else {
                    return Ok(None);
                };

                let standard_library =
                    standard_library_package_identity().map_err(FactQueryError::from)?;

                let target = self.selected_target().target();

                Ok(Some(ImportedStandardLibraryRecognition {
                    all: Arc::clone(imported).recognize_standard_library(&standard_library, |_| true),
                    available: Arc::clone(imported)
                        .recognize_standard_library(&standard_library, |rule| target.supports(rule)),
                }))
            },
        )
        .map(Option::as_ref)
    }

    /// Returns post-selection validity and diagnostics for one exact target requirement.
    pub fn target_validity(
        &self,
        request: TargetValidityRequest,
    ) -> Result<Arc<DiagnosticResult<TargetValidity>>, FactQueryError> {
        self.target_validity_with_cancellation(request, &self.state.cancellation)
    }

    pub(in crate::compilation) fn target_validity_with_cancellation(
        &self,
        request: TargetValidityRequest,
        cancellation: &CancellationToken,
    ) -> Result<Arc<DiagnosticResult<TargetValidity>>, FactQueryError> {
        let cell = self.state.target_validity.cell(request.clone())?;

        let published = self.query_with_cancellation(
            crate::fact::CompilationFactKey::TargetValidity(Arc::new(request.clone())),
            &cell,
            cancellation,
            |cancellation| {
                let context = CompilationTargetValidityContext {
                    compilation: self,
                    cancellation,
                };

                checker_result(
                    DefaultTargetValidityChecker.check_target_validity(&context, &request),
                )
                .map(Arc::new)
            },
        )?;

        // The caller owns the immutable publication independently of the map cell guard.
        Ok(Arc::clone(published))
    }

    pub(super) fn checker_context<'compilation>(
        &'compilation self,
        cancellation: &'compilation CancellationToken,
    ) -> Result<CompilationCheckerContext<'compilation>, FactQueryError> {
        let binding_context = self.binding_context(cancellation)?;

        Ok(CompilationCheckerContext::new(binding_context))
    }

    pub(super) fn checker_context_for<'compilation>(
        &'compilation self,
        key: &BoundUnitKey,
        cancellation: &'compilation CancellationToken,
    ) -> Result<CompilationCheckerContext<'compilation>, FactQueryError> {
        let binding_context = self.binding_context_for(key, cancellation)?;

        let type_equalities =
            super::generic_constraint::lexical_type_equalities(&binding_context, key)?;

        let mut context = CompilationCheckerContext::new(binding_context);

        context.type_equalities = type_equalities;

        Ok(context)
    }
}

pub(in crate::compilation) fn checker_result<T, Upstream>(
    outcome: CheckerOutcome<T, Upstream>,
) -> Result<DiagnosticResult<T>, FactQueryError>
where
    Upstream: Into<FactQueryError>,
{
    match outcome {
        CheckerOutcome::Complete(result) => Ok(result),
        CheckerOutcome::Cancelled => Err(FactQueryError::Cancelled),
        CheckerOutcome::UpstreamFailure(error) => Err(error.into()),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use bray_checker::semantic_unit_context;
    use bray_bound_tree::BoundSourceAnchor;
    use bray_checker::{
        CheckerRequestContext, CheckerUnitView, TargetValidity, TargetValidityRequest,
        TargetValidityRequirement,
    };
    use bray_compiler_known::{ImplementationHook, RepresentationRole};
    use bray_diagnostics::DiagnosticKind;
    use bray_source::SourceVersion;
    use bray_symbols::{
        CallableSignatureQuery, CallableSymbolId, PackageIdentity, SymbolOrigin, SymbolQueryRequest,
    };

    use super::{Compilation, checker_query_error, checker_result, is_public_standard_library_source};
    use crate::fact::{CompilationFactKey, FactQueryError};
    use crate::request::CompilationRequest;

    #[test]
    fn checker_boundaries_preserve_exact_compilation_failures() {
        let error = FactQueryError::SymbolCapacity { index: 7 };

        assert_eq!(
            checker_query_error(error.clone()),
            bray_checker::CheckerQueryError::Upstream(error.clone()),
        );

        assert_eq!(
            checker_result::<(), _>(bray_checker::CheckerOutcome::UpstreamFailure(error.clone())),
            Err(error),
        );
    }
    use crate::test_support::{
        compilation, source_callable_body_key, source_function_body_key, source_input,
    };

    #[test]
    fn contexts_resolve_only_the_source_range_named_by_a_bound_anchor() {
        let compilation = callable_compilation();
        let key = source_callable_body_key(&compilation);

        let context = match compilation.checker_context_for(&key, &compilation.state.cancellation) {
            Ok(context) => context,
            Err(error) => panic!("checker context must be available: {error:?}"),
        };

        let anchor = key.source();

        let source = context.source(anchor);

        let span = source.span();

        assert_eq!(span.source_id(), anchor.syntax().source_id());
        assert_eq!(span.range(), anchor.syntax().range());

        let Some(snapshot) = compilation.source(span.source_id()) else {
            panic!("test compilation must retain its source");
        };

        assert_eq!(snapshot.text_slice(span.range()), Some(source.text()));
        assert_ne!(source.text(), snapshot.text());
    }

    #[test]
    #[should_panic(expected = "requires revision")]
    fn contexts_reject_bound_anchors_from_another_source_revision() {
        let compilation = callable_compilation();
        let key = source_callable_body_key(&compilation);

        let context = match compilation.checker_context_for(&key, &compilation.state.cancellation) {
            Ok(context) => context,
            Err(error) => panic!("checker context must be available: {error:?}"),
        };

        let source = key.source();

        let stale = BoundSourceAnchor::new(
            source.syntax(),
            SourceVersion::new(source.source_version().raw() + 1),
        );

        context.source(stale);
    }

    #[test]
    fn contexts_supply_typed_symbol_semantics_without_origin_specific_apis() {
        let compilation = callable_compilation();
        let key = source_callable_body_key(&compilation);

        let context = match compilation.checker_context_for(&key, &compilation.state.cancellation) {
            Ok(context) => context,
            Err(error) => panic!("checker context must be available: {error:?}"),
        };

        let bound = match compilation.bound_unit(key.clone()) {
            Ok(bound) => bound,
            Err(error) => panic!("bound unit must be available: {error:?}"),
        };

        let entry = semantic_unit_context(context.symbols(), bound.value());

        let request = CheckerUnitView::new(bound.value(), &entry, &context);

        let graph = match compilation.symbol_graph() {
            Ok(graph) => graph,
            Err(error) => panic!("symbol graph must be available: {error:?}"),
        };

        let source_functions = graph
            .functions()
            .iter()
            .filter(|function| function.origin() == SymbolOrigin::Source)
            .collect::<Vec<_>>();

        let [function] = source_functions.as_slice() else {
            panic!("test source must contain one function");
        };

        let signature_request = SymbolQueryRequest::<CallableSignatureQuery>::new(
            CallableSymbolId::from(function.id()),
        );

        let signature = request.resolve_symbol_query(signature_request);

        assert!(signature.is_ok());
    }

    #[test]
    fn shared_fact_payloads_preserve_value_identity() {
        let compilation = callable_compilation();
        let source = source_callable_body_key(&compilation).source();

        let request = TargetValidityRequest::new(
            source,
            TargetValidityRequirement::Representation(RepresentationRole::ScalarI32),
        );

        let first = CompilationFactKey::TargetValidity(Arc::new(request.clone()));
        let second = CompilationFactKey::TargetValidity(Arc::new(request));

        let different = CompilationFactKey::TargetValidity(Arc::new(TargetValidityRequest::new(
            source,
            TargetValidityRequirement::Representation(RepresentationRole::ScalarR16),
        )));

        assert_eq!(first, second);
        assert_eq!(first.cmp(&second), std::cmp::Ordering::Equal);

        assert_eq!(
            crate::fact::fact_fingerprint(&first, &()),
            crate::fact::fact_fingerprint(&second, &())
        );

        assert_ne!(first, different);

        assert_ne!(
            crate::fact::fact_fingerprint(&first, &()),
            crate::fact::fact_fingerprint(&different, &())
        );

        let cloned = first.clone();

        let (
            CompilationFactKey::TargetValidity(original),
            CompilationFactKey::TargetValidity(shared),
        ) = (&first, &cloned)
        else {
            panic!("cloned fact key must preserve its variant");
        };

        assert!(Arc::ptr_eq(original, shared));
    }

    #[test]
    fn target_validity_reuses_one_exact_published_result() {
        let compilation = callable_compilation();
        let source = source_callable_body_key(&compilation).source();

        let request = TargetValidityRequest::new(
            source,
            TargetValidityRequirement::Representation(RepresentationRole::ScalarR16),
        );

        let first = match compilation.target_validity(request.clone()) {
            Ok(result) => result,
            Err(error) => panic!("target validity must be available: {error:?}"),
        };

        let second = match compilation.target_validity(request) {
            Ok(result) => result,
            Err(error) => panic!("target validity must be available: {error:?}"),
        };

        assert!(Arc::ptr_eq(&first, &second));
    }

    #[test]
    fn unconditional_target_validity_does_not_demand_target_or_source() {
        let compilation = callable_compilation();
        let source = source_callable_body_key(&compilation).source();

        let stale_source = BoundSourceAnchor::new(
            source.syntax(),
            SourceVersion::new(source.source_version().raw() + 1),
        );

        let request = TargetValidityRequest::new(
            stale_source,
            TargetValidityRequirement::Representation(RepresentationRole::ScalarI32),
        );

        let key = CompilationFactKey::TargetValidity(Arc::new(request.clone()));

        let validity = match compilation.target_validity(request) {
            Ok(result) => result,
            Err(error) => panic!("unconditional target validity must be available: {error:?}"),
        };

        let dependencies = match compilation.state.fact_runtime.input_dependencies(&key) {
            Ok(Some(dependencies)) => dependencies,
            Ok(None) => panic!("target-validity dependencies must be published"),
            Err(error) => panic!("target-validity dependencies must be readable: {error:?}"),
        };

        assert_eq!(*validity.value(), TargetValidity::Valid);
        assert!(validity.diagnostics().is_empty());
        assert!(dependencies.is_empty());
    }

    #[test]
    fn target_dependent_invalidity_demands_target_and_reports_source() {
        let compilation = callable_compilation();
        let source = source_callable_body_key(&compilation).source();

        let request = TargetValidityRequest::new(
            source,
            TargetValidityRequirement::Representation(RepresentationRole::ScalarR16),
        );

        let key = CompilationFactKey::TargetValidity(Arc::new(request.clone()));

        let validity = match compilation.target_validity(request) {
            Ok(result) => result,
            Err(error) => panic!("target validity must be available: {error:?}"),
        };

        let dependencies = match compilation.state.fact_runtime.input_dependencies(&key) {
            Ok(Some(dependencies)) => dependencies,
            Ok(None) => panic!("target-validity dependencies must be published"),
            Err(error) => panic!("target-validity dependencies must be readable: {error:?}"),
        };

        let diagnostic = bray_testing::single_diagnostic(validity.diagnostics());

        assert_eq!(*validity.value(), TargetValidity::Invalid);

        assert_eq!(
            diagnostic.kind(),
            DiagnosticKind::CheckingTargetRepresentationUnavailable
        );

        assert_eq!(
            diagnostic.primary_span().map(|span| span.range()),
            Some(source.syntax().range())
        );

        assert_eq!(
            dependencies.as_ref(),
            [
                crate::fact::CompilationInputKey::Source(bray_source::SourceId::new(0)),
                crate::fact::CompilationInputKey::SelectedTarget,
            ]
        );
    }

    #[test]
    fn source_standard_library_recognition_requires_exact_public_package_identity() {
        let public = standard_library_compilation("std");
        let support = standard_library_compilation("std.runtime");

        assert!(is_public_standard_library_source(&public));
        assert!(!is_public_standard_library_source(&support));
    }

    #[test]
    fn standard_library_source_facade_selects_checked_conversion() {
        let package = PackageIdentity::try_new("std")
            .unwrap_or_else(|| panic!("standard library identity must be valid"));

        let request = CompilationRequest::new(
            package,
            vec![
                source_input(
                    include_str!("../../../../standard-library/std/src/std.bray"),
                    0,
                ),
                source_input(
                    r#"module std;
struct Number
{
    value: u8;
}

impl NumberConversion = Number(CheckedConvertTo<u8>)
{
    type Error = ConversionError;

    consume func convert_checked() -> Result<u8, ConversionError>
    {
        return Ok(self.value);
    }
}

func exercise(pos value: Number) -> Result<u8, ConversionError>
{
    return std.convert<u8>(value);
}
"#,
                    1,
                ),
            ],
        )
        .with_standard_library_source_authority();

        let compilation = Compilation::load(request)
            .unwrap_or_else(|error| panic!("standard library compilation must load: {error:?}"));

        let lowered = compilation
            .lowered_unit(source_function_body_key(&compilation, "exercise"))
            .unwrap_or_else(|error| panic!("source checked conversion must lower: {error:?}"));

        assert!(
            lowered.diagnostics().is_empty(),
            "{:#?}",
            lowered.diagnostics()
        );

        assert!(lowered.value().is_some());
    }

    #[test]
    fn standard_library_source_facade_reports_unavailable_conversion() {
        let package = PackageIdentity::try_new("std")
            .unwrap_or_else(|| panic!("standard library identity must be valid"));

        let request = CompilationRequest::new(
            package,
            vec![
                source_input(
                    include_str!("../../../../standard-library/std/src/std.bray"),
                    0,
                ),
                source_input(
                    r#"module std;
struct Missing {}

func exercise(pos value: Missing) -> Result<u8, ConversionError>
{
    return std.convert<u8>(value);
}
"#,
                    1,
                ),
            ],
        )
        .with_standard_library_source_authority();

        let compilation = Compilation::load(request)
            .unwrap_or_else(|error| panic!("standard library compilation must load: {error:?}"));

        let selections = compilation
            .semantic_selections(source_function_body_key(&compilation, "exercise"))
            .unwrap_or_else(|error| panic!("unavailable conversion must be checked: {error:?}"));

        let diagnostic = selections
            .diagnostics()
            .by_kind(DiagnosticKind::CheckingNoApplicableCandidate)
            .next()
            .unwrap_or_else(|| panic!("missing conversion must reject the call"));

        assert!(diagnostic.primary_span().is_some(), "{diagnostic:#?}");
    }

    #[test]
    fn source_standard_library_recognizes_numeric_truncation() {
        let package = PackageIdentity::try_new("std")
            .unwrap_or_else(|| panic!("standard library identity must be valid"));

        let request = CompilationRequest::new(
            package,
            vec![
                source_input(
                    include_str!("../../../../standard-library/std/src/numeric/policy.bray"),
                    0,
                ),
                source_input(
                    concat!(
                        "module std.numeric;\n",
                        "func exercise(pos value: u128) -> u8\n",
                        "{\n",
                        "    return std.numeric.truncate_to<u8>(value);\n",
                        "}\n",
                    ),
                    1,
                ),
            ],
        )
        .with_standard_library_source_authority();

        let compilation = Compilation::load(request)
            .unwrap_or_else(|error| panic!("standard library compilation must load: {error:?}"));

        let key = source_callable_body_key(&compilation);

        let context = compilation
            .checker_context_for(&key, &compilation.state.cancellation)
            .unwrap_or_else(|error| panic!("checker context must be available: {error:?}"));

        let function = context
            .symbols()
            .functions()
            .iter()
            .find(|function| {
                context
                    .symbols()
                    .member_name(function.id().into())
                    .is_some_and(|name| name.as_ref() == "truncate_to")
            })
            .unwrap_or_else(|| panic!("truncate_to must be declared"));

        let hook = context
            .implementation_hook(function.id().into())
            .unwrap_or_else(|error| panic!("implementation hook must resolve: {error:?}"));

        assert!(hook.is_some_and(|hook| {
            hook.hook() == ImplementationHook::NumericTruncate && hook.is_available()
        }));
    }

    #[test]
    fn imported_hook_inventory_is_lazy_and_shared_across_checker_contexts() {
        let dependency = standard_library_hook_dependency();

        let request = CompilationRequest::new(
            crate::test_support::package_identity(),
            vec![source_input("module app; func main() {}", 0)],
        )
        .with_dependency_interfaces([dependency])
        .with_profile(crate::CompilationProfileConfiguration::new(
            bray_profile::CompilationProfileMode::Summary,
        ));

        let compilation = Compilation::load(request).expect("hook fixture must load");

        assert!(
            compilation
                .state
                .imported_standard_library_recognition
                .get()
                .is_none()
        );

        let context = compilation
            .checker_context(&compilation.state.cancellation)
            .expect("checker context must load");

        let function = context
            .symbols()
            .functions()
            .iter()
            .find(|function| {
                context
                    .symbols()
                    .member_name(function.id().into())
                    .is_some_and(|name| name.as_ref() == "main")
            })
            .expect("ordinary source function must exist")
            .id();

        assert!(
            compilation
                .state
                .imported_standard_library_recognition
                .get()
                .is_none()
        );

        std::thread::scope(|scope| {
            for _ in 0..8 {
                let compilation = &compilation;

                scope.spawn(move || {
                    let context = compilation
                        .checker_context(&compilation.state.cancellation)
                        .expect("parallel checker context must load");

                    assert_eq!(
                        context.recognized_standard_library_implementation_hook(function.into()),
                        Ok(None)
                    );

                    assert!(
                        context
                            .source_standard_library_implementations
                            .get()
                            .is_none()
                    );
                });
            }
        });

        let inventory = compilation
            .state
            .imported_standard_library_recognition
            .get()
            .expect("imported hooks must publish");

        assert!(
            inventory
                .as_ref()
                .is_some_and(|recognition| !recognition.all.declarations().is_empty())
        );

        let report = compilation
            .profile_report()
            .expect("fixture profile must exist");

        let query = report
            .queries
            .iter()
            .find(|query| query.id == 1_080)
            .expect("imported hooks must be profiled");

        assert_eq!(query.evaluations, 1);
        assert_eq!(query.requests, 8);
    }

    #[test]
    fn imported_hook_inventory_reuse_tracks_imports_and_target() {
        let target = crate::SelectedTarget::baseline();
        let dependency = standard_library_hook_dependency();

        let request = || {
            CompilationRequest::new(
                crate::test_support::package_identity(),
                vec![source_input("module app;", 0)],
            )
            .with_dependency_interfaces([dependency.clone()])
        };

        let previous = Compilation::load(request()).expect("hook fixture must load");

        assert!(
            previous
                .imported_standard_library_recognition(&previous.state.cancellation)
                .expect("imported hooks must resolve")
                .is_some_and(|recognition| !recognition.all.declarations().is_empty())
        );

        let stable = previous
            .updated(request())
            .expect("stable snapshot must load");

        assert!(
            previous
                .state
                .imported_standard_library_recognition
                .shares_storage_with(&stable.state.imported_standard_library_recognition)
        );

        let source_changed = previous
            .updated(
                CompilationRequest::new(
                    crate::test_support::package_identity(),
                    vec![source_input("module app; func added() {}", 1)],
                )
                .with_dependency_interfaces([dependency.clone()]),
            )
            .expect("changed source snapshot must load");

        assert!(
            source_changed
                .state
                .imported_standard_library_recognition
                .get()
                .is_none()
        );

        assert_ne!(
            previous
                .state
                .imported_standard_library_recognition
                .get()
                .expect("previous hooks must remain published")
                .as_ref(),
            source_changed
                .imported_standard_library_recognition(&source_changed.state.cancellation)
                .expect("changed source hooks must resolve"),
        );

        let changed_target = crate::SelectedTarget::new(
            target.profile().clone(),
            bray_runtime_interface::RuntimeAbiVersion::new(1, 1),
        );

        let changed = previous
            .updated(
                CompilationRequest::with_options(
                    crate::test_support::package_identity(),
                    vec![source_input("module app;", 0)],
                    crate::CompilationOptions::new(
                        crate::WorkerBudget::serial(),
                        bray_symbols::ProductKind::Library,
                        changed_target,
                    ),
                )
                .with_dependency_interfaces([dependency.clone()]),
            )
            .expect("target snapshot must load");

        assert!(
            changed
                .state
                .imported_standard_library_recognition
                .get()
                .is_none()
        );

        assert!(
            !previous
                .state
                .imported_standard_library_recognition
                .shares_storage_with(&changed.state.imported_standard_library_recognition)
        );

        let no_imports = previous
            .updated(CompilationRequest::new(
                crate::test_support::package_identity(),
                vec![source_input("module app;", 0)],
            ))
            .expect("snapshot without imports must load");

        assert!(
            no_imports
                .state
                .imported_standard_library_recognition
                .get()
                .is_none()
        );

        assert!(
            no_imports
                .imported_standard_library_recognition(&no_imports.state.cancellation)
                .expect("empty imported hooks must resolve")
                .is_none_or(|recognition| recognition.all.declarations().is_empty())
        );
    }

    fn standard_library_hook_dependency() -> crate::DependencyInterfaceInput {
        let package = PackageIdentity::try_new(
            bray_standard_library::PUBLIC_STANDARD_LIBRARY_PACKAGE_IDENTITY,
        )
        .expect("standard-library package must be valid");

        let product = bray_package_interface::InterfaceProductIdentity::try_new(
            bray_standard_library::PUBLIC_STANDARD_LIBRARY_PRODUCT_IDENTITY,
        )
        .expect("standard-library product must be valid");

        let identity = bray_package_interface::PackageInterfaceIdentity::try_new(
            package.clone(),
            crate::test_support::package_version(),
            product.clone(),
            bray_package_interface::InterfaceProductKind::Library,
            bray_standard_library::PUBLIC_STANDARD_LIBRARY_SURFACE_IDENTITY,
        )
        .expect("standard-library interface must be valid");

        let revision = bray_package_interface::InterfaceLanguageRevision::new(0);

        let request = CompilationRequest::new(
            package.clone(),
            vec![source_input(
                "module std.numeric; extern const func truncate_to<Target, Source>(pos source: Source) -> Target;",
                0,
            )],
        ).with_standard_library_source_authority()
        .with_package_interface_export(crate::request::PackageInterfaceExportRequest::new(identity, revision));

        let compilation =
            Compilation::load(request).expect("standard-library hook fixture must load");

        assert!(compilation.check_diagnostics().is_empty());

        let bundle = compilation
            .package_interface_export_bundle()
            .expect("standard-library interface must resolve")
            .as_ref()
            .expect("standard-library interface must export");

        let interface = bray_package_interface::encode_package_interface(bundle)
            .expect("standard-library interface must encode");

        crate::DependencyInterfaceInput::new(
            package,
            product,
            "std.brayi",
            interface.shared_bytes(),
            bray_package_interface::InterfaceValidationPolicy::new(revision),
        )
    }

    fn callable_compilation() -> Compilation {
        compilation(
            r#"module app;
func main()
{
}
"#,
        )
    }

    fn standard_library_compilation(package: &str) -> Compilation {
        let package = PackageIdentity::try_new(package)
            .unwrap_or_else(|| panic!("test package identity must be valid"));

        let request = CompilationRequest::new(package, vec![source_input("module std;", 0)])
            .with_standard_library_source_authority();

        Compilation::load(request)
            .unwrap_or_else(|error| panic!("standard library compilation must load: {error:?}"))
    }
}
