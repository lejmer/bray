use crate::SemanticUnitContext;
use bray_base::Cancellation;
use bray_compiler_known::ImplementationHook;
use bray_declarations::SyntaxAnchor;
use bray_diagnostics::{DiagnosticResult, DiagnosticSnippet};
use bray_source::{SourceSnapshot, SourceSpan, StableRange, TextRange, TextSize};
use bray_symbols::{
    AnySymbolId, AvailableCompilerKnownSymbols, DeclaredTypeRepresentation, GenericConstraintObligationKey,
    ImplementationRequirementKey, ImplementationSelection, MemberLookupResult, NamedTypeSymbolId, ProofOutcome,
    SemanticValueStore, StructSymbol, StructSymbolId, SymbolGraph, SymbolKey, SymbolName, SymbolQueryContract,
    SymbolQueryRequest, TraitApplicationId, TraitTypeMemberSymbolId, TypeId, UnionPayloadFieldSymbol,
    UnionPayloadFieldSymbolId, UnionSymbol, UnionSymbolId, UnionVariantSymbol, UnionVariantSymbolId,
};
use std::sync::Arc;

use bray_target::TargetProfile;

use super::errors::CheckerQueryResult;

/// The already-established generic premises available to one lexical checking unit.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GenericConstraintScope {
    /// The unit is a prerequisite of its owner's type header.
    Unavailable,
    /// Type and trait premises are established, but source predicates are being checked.
    TypeHeader,
    /// The owner's complete checked constraint set is available.
    Complete,
}

/// One recognized implementation hook and its availability for the selected target.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct ImplementationHookResolution {
    hook: ImplementationHook,
    available: bool,
}

impl ImplementationHookResolution {
    /// Creates a resolved implementation hook.
    pub const fn new(hook: ImplementationHook, available: bool) -> Self {
        Self { hook, available }
    }

    /// Returns the compiler implementation hook.
    pub const fn hook(self) -> ImplementationHook {
        self.hook
    }

    /// Returns whether the declaration is available for the selected target.
    pub const fn is_available(self) -> bool {
        self.available
    }
}

/// The exact source snapshot and range covered by one bound source anchor.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct CheckerSource<'source> {
    snapshot: &'source SourceSnapshot,
    range: TextRange,
}

impl<'source> CheckerSource<'source> {
    /// Creates a resolved checker source view.
    ///
    /// # Panics
    ///
    /// Panics when `range` is not a valid UTF-8 range of `snapshot`.
    pub fn new(snapshot: &'source SourceSnapshot, range: TextRange) -> Self {
        assert!(
            snapshot.text_slice(range).is_some(),
            "bound source range {range:?} must be a valid UTF-8 range of {:?}",
            snapshot.source_id()
        );

        Self { snapshot, range }
    }

    /// Returns the exact anchored source span.
    pub fn span(self) -> SourceSpan {
        self.snapshot.span(self.range)
    }

    /// Returns the source text covered by the anchor.
    pub fn text(self) -> &'source str {
        self.snapshot
            .text_slice(self.range)
            .expect("checker source ranges are validated at construction")
    }

    /// Returns the text of this source up to the start of `inner`, a source within it.
    ///
    /// # Panics
    ///
    /// Panics when `inner` doesn't start within this source.
    pub fn text_before(self, inner: Self) -> &'source str {
        self.snapshot
            .text_slice(TextRange::new(self.range.start(), inner.range.start()))
            .unwrap_or_else(|| panic!("{:?} must start within {:?}", inner.range, self.range))
    }

    /// Returns the diagnostic snippet of the source text covered by the anchor.
    pub fn snippet(self) -> DiagnosticSnippet {
        DiagnosticSnippet::from_source(self.snapshot, self.range)
    }

    /// Returns the span of the token that ends this source, which is one byte long.
    pub fn closing_brace(self) -> SourceSpan {
        let end = self.range.end();

        let start = end.checked_sub(TextSize::new(1)).expect("a block ends with a brace");

        self.snapshot.span(TextRange::new(start, end))
    }

    /// Returns the view of the part that starts `start` bytes into this source and spans `length` bytes.
    ///
    /// # Panics
    ///
    /// Panics when the part leaves this source or splits a character.
    pub fn part(self, start: usize, length: usize) -> Self {
        let size = |bytes: usize| TextSize::new(u32::try_from(bytes).expect("source part offsets fit in u32"));

        let range = self
            .range
            .start()
            .checked_add(size(start))
            .and_then(|start| TextRange::with_len(start, size(length)))
            .unwrap_or_else(|| panic!("source part {start}+{length} of {:?} must fit in u32", self.range));

        assert!(
            self.range.contains_range(range),
            "source part {range:?} must lie within {:?}",
            self.range
        );

        Self::new(self.snapshot, range)
    }

    /// Returns text for an exact subrange of this resolved source view.
    pub fn text_for_range(self, range: StableRange) -> Option<&'source str> {
        let range = self.snapshot.layout().text_range(range);

        if !self.range.contains_range(range) {
            return None;
        }

        self.snapshot.text_slice(range)
    }
}

/// Narrow immutable services shared by checker unit views.
pub trait CheckerRequestContext: Sync {
    /// Exact failure type owned by the coordinating query layer.
    type UpstreamError: Send;

    /// Returns the canonical semantic values used by bound structure and queries.
    fn semantic_values(&self) -> &SemanticValueStore;

    /// Returns checked type equalities available in this lexical checking context.
    fn type_equalities(&self) -> DiagnosticResult<&[(TypeId, TypeId)]> {
        DiagnosticResult::new(&[], bray_diagnostics::DiagnosticBag::new())
    }

    /// Returns the constraints that hold in the current checking unit because of its place, besides those of its
    /// declarations. Inside a trait, `Self` implements the trait. Inside an implementation, the `with(...)` clauses of
    /// the types in its header hold. A `when(...)` group adds its static guards.
    fn placement_constraints(
        &self,
        context: &SemanticUnitContext,
    ) -> CheckerQueryResult<Vec<bray_symbols::CheckedConstraint>, Self::UpstreamError>;

    /// Returns the constraints that hold in the surface of a declaration because of its place, such as in its signature.
    fn declaration_placement_constraints(
        &self,
        declaration: bray_symbols::AnySymbolId,
    ) -> CheckerQueryResult<Vec<bray_symbols::CheckedConstraint>, Self::UpstreamError>;

    /// Identifies which owner premises precede the current checking unit.
    fn generic_constraint_scope(
        &self,
        context: &SemanticUnitContext,
        owner: bray_symbols::GenericOwnerId,
    ) -> CheckerQueryResult<DiagnosticResult<GenericConstraintScope>, Self::UpstreamError>;

    /// Returns the first two implementations that satisfy the same trait constraint of two types that don't differ in
    /// anything before it.
    fn differing_implementations(
        &self,
        first: bray_symbols::TypeId,
        second: bray_symbols::TypeId,
    ) -> CheckerQueryResult<Option<[bray_symbols::ImplementationSymbolId; 2]>, Self::UpstreamError>;

    /// Returns the implementation that a generic instance states for a requirement of its trait constraints, or `None`
    /// where the current package selects one.
    fn stated_implementation(
        &self,
        substitution: bray_symbols::GenericSubstitutionId,
        requirement: bray_symbols::ImplementationRequirementKey,
    ) -> CheckerQueryResult<Option<bray_symbols::ImplementationInstanceId>, Self::UpstreamError>;

    /// Matches inherited named-type arguments to an inherent callable's implementation header.
    fn inherited_callable_substitution(
        &self,
        instance: bray_symbols::CallableInstanceData,
    ) -> CheckerQueryResult<DiagnosticResult<Option<bray_symbols::GenericSubstitutionId>>, Self::UpstreamError>;

    /// Returns the declaring Self context of a source or imported declaration.
    fn enclosing_self_type_context(
        &self,
        symbol: AnySymbolId,
    ) -> CheckerQueryResult<Option<bray_symbols::SelfTypeContext>, Self::UpstreamError> {
        Ok(self.symbols().enclosing_self_type_context(symbol))
    }

    /// Resolves the open subject type that defines an implementation's contextual Self.
    fn implementation_subject_type(
        &self,
        implementation: bray_symbols::ImplementationSymbolId,
    ) -> CheckerQueryResult<DiagnosticResult<TypeId>, Self::UpstreamError>;

    /// Adds what the declaration of an instance requires and promises for its generic arguments to its signature.
    fn with_declared_promises(
        &self,
        signature: bray_symbols::CallableSignature,
        _instance: bray_symbols::CallableInstanceData,
    ) -> CheckerQueryResult<DiagnosticResult<bray_symbols::CallableSignature>, Self::UpstreamError> {
        Ok(DiagnosticResult::without_diagnostics(signature))
    }

    /// Decides a condition on types or constants where the unit of the context and some `given` conditions hold.
    fn static_condition_outcome(
        &self,
        condition: bray_symbols::CheckedConstraintKind,
        given: &[bray_symbols::CheckedConstraintKind],
    ) -> CheckerQueryResult<bray_symbols::ProofOutcome, Self::UpstreamError> {
        Ok(if given.contains(&condition) {
            bray_symbols::ProofOutcome::Proven
        } else {
            bray_symbols::ProofOutcome::Unknown
        })
    }

    /// Resolves an abstract method using captured witnesses before the active context.
    fn witness_callable(
        &self,
        callable: bray_symbols::CallableInstanceId,
        requirement: ImplementationRequirementKey,
        witnesses: &[bray_symbols::ImplementationInstanceId],
    ) -> CheckerQueryResult<
        Option<(
            bray_symbols::CallableInstanceData,
            bray_symbols::SelfTypeContext,
            bray_symbols::ImplementationInstanceId,
        )>,
        Self::UpstreamError,
    >;

    /// Returns the predicate that says what a trait's predicate means for the type of an implementation: the one of the
    /// implementation, or the trait's own where the trait defines it.
    fn implemented_predicate(
        &self,
        predicate: bray_symbols::PredicateInstanceData,
        implementation: bray_symbols::ImplementationInstanceId,
    ) -> CheckerQueryResult<Option<bray_symbols::PredicateInstanceData>, Self::UpstreamError>;

    /// Returns the compilation-wide symbol graph.
    fn symbols(&self) -> &SymbolGraph;

    /// Returns the stable semantic key of a source or imported declaration.
    fn symbol_key(&self, symbol: AnySymbolId) -> CheckerQueryResult<Option<&SymbolKey>, Self::UpstreamError> {
        Ok(self.symbols().symbol_key(symbol))
    }

    /// Resolves one ordinary member from a source or imported declaration.
    fn lookup_member(
        &self,
        owner: AnySymbolId,
        name: &str,
    ) -> CheckerQueryResult<MemberLookupResult<AnySymbolId>, Self::UpstreamError> {
        Ok(self.symbols().lookup_member(owner, name))
    }

    /// Checks a member reference in the bound unit's lexical scope.
    fn check_member_access(
        &self,
        unit: bray_bound_tree::BoundUnitView<'_>,
        reference: bray_bound_tree::AnyBoundNodeId,
        owner: AnySymbolId,
        member: AnySymbolId,
    ) -> CheckerQueryResult<DiagnosticResult<bool>, Self::UpstreamError>;

    /// Returns the ordinary name of a source or imported declaration member.
    fn member_name(&self, member: AnySymbolId) -> CheckerQueryResult<Option<&SymbolName>, Self::UpstreamError> {
        Ok(self.symbols().member_name(member))
    }

    /// Returns the parameter or the field that a default value belongs to.
    fn default_subject(
        &self,
        provider: bray_symbols::DefaultValueProvider,
    ) -> CheckerQueryResult<Option<AnySymbolId>, Self::UpstreamError> {
        Ok(self.symbols().runtime_default_subject(provider.symbol()))
    }

    /// Returns a source or imported callable input, including unnamed positional inputs.
    fn callable_parameter(
        &self,
        parameter: bray_symbols::CallableParameterSymbolId,
    ) -> CheckerQueryResult<Option<&bray_symbols::CallableParameterSymbol>, Self::UpstreamError> {
        Ok(self.symbols().callable_parameter(parameter))
    }

    /// Returns a source or imported generic constant parameter. An imported one has no name.
    fn generic_const_parameter(
        &self,
        parameter: bray_symbols::GenericConstParameterSymbolId,
    ) -> CheckerQueryResult<Option<&bray_symbols::GenericConstParameterSymbol>, Self::UpstreamError> {
        Ok(self.symbols().generic_const_parameter(parameter))
    }

    /// Returns a source or imported structure declaration.
    fn structure(&self, id: StructSymbolId) -> CheckerQueryResult<Option<&StructSymbol>, Self::UpstreamError> {
        Ok(self.symbols().structure(id))
    }

    /// Returns a named type with the open arguments of its source or imported declaration.
    fn open_named_type(&self, definition: NamedTypeSymbolId) -> CheckerQueryResult<TypeId, Self::UpstreamError> {
        Ok(self
            .semantic_values()
            .intern_open_named_type(self.symbols(), definition)
            .expect("named type has a valid generic identity")
            .expect("named type retains its declaration"))
    }

    /// Returns a source or imported structure field declaration.
    fn struct_field(
        &self,
        id: bray_symbols::StructFieldSymbolId,
    ) -> CheckerQueryResult<Option<&bray_symbols::StructFieldSymbol>, Self::UpstreamError> {
        Ok(self.symbols().struct_field(id))
    }

    /// Returns a source or imported union declaration.
    fn union(&self, id: UnionSymbolId) -> CheckerQueryResult<Option<&UnionSymbol>, Self::UpstreamError> {
        Ok(self.symbols().union(id))
    }

    /// Returns a source or imported union variant declaration.
    fn union_variant(
        &self,
        id: UnionVariantSymbolId,
    ) -> CheckerQueryResult<Option<&UnionVariantSymbol>, Self::UpstreamError> {
        Ok(self.symbols().union_variant(id))
    }

    /// Returns a source or imported union payload field declaration.
    fn union_payload_field(
        &self,
        id: UnionPayloadFieldSymbolId,
    ) -> CheckerQueryResult<Option<&UnionPayloadFieldSymbol>, Self::UpstreamError> {
        Ok(self.symbols().union_payload_field(id))
    }

    /// Returns the canonical declared type of a field or static.
    fn storage_declaration_type(
        &self,
        member: AnySymbolId,
    ) -> CheckerQueryResult<Arc<DiagnosticResult<bray_symbols::TypeExpressionTemplate>>, Self::UpstreamError>;

    /// Returns whether a value of a type can contain a borrow or a raw pointer, so that it can depend on storage.
    fn may_contain_borrow(&self, ty: TypeId) -> CheckerQueryResult<bool, Self::UpstreamError>;

    /// Returns whether code can change storage that no input leads to through a result of a type, when the result depends on
    /// what an entry of a `borrows(...)` clause names.
    fn changes_outside(
        &self,
        entry: &bray_symbols::AccessPath,
        result: TypeId,
    ) -> CheckerQueryResult<bool, Self::UpstreamError>;

    /// Returns compiler-known symbols available for the current target.
    fn available_compiler_known_symbols(&self) -> &AvailableCompilerKnownSymbols;

    /// Resolves a compiler-known or recognized standard-library implementation hook.
    fn implementation_hook(
        &self,
        symbol: AnySymbolId,
    ) -> CheckerQueryResult<Option<ImplementationHookResolution>, Self::UpstreamError> {
        let available = self.available_compiler_known_symbols();

        if let Some(hook) = available.provider().role_registry().symbol_implementation(symbol) {
            return Ok(Some(ImplementationHookResolution::new(
                hook,
                available.symbol_implementation(symbol).is_some(),
            )));
        }

        self.recognized_standard_library_implementation_hook(symbol)
    }

    /// Resolves an implementation hook carried by an imported standard-library declaration.
    fn recognized_standard_library_implementation_hook(
        &self,
        _symbol: AnySymbolId,
    ) -> CheckerQueryResult<Option<ImplementationHookResolution>, Self::UpstreamError> {
        Ok(None)
    }

    /// Returns the recognized standard-library callable that implements a hook, with its generic
    /// parameters in declaration order, when the selected target provides it.
    fn recognized_standard_library_callable(
        &self,
        _hook: ImplementationHook,
    ) -> CheckerQueryResult<
        Option<(bray_symbols::CallableSymbolId, Vec<bray_symbols::GenericParameterSymbolId>)>,
        Self::UpstreamError,
    > {
        Ok(None)
    }

    /// Returns the selected language-level target profile.
    fn selected_target(&self) -> &TargetProfile;

    /// Checks one source constant expression embedded in a type template.
    fn checked_constant_expression(
        &self,
        occurrence: bray_symbols::ConstantExpressionOccurrence,
    ) -> CheckerQueryResult<DiagnosticResult<bray_symbols::ConstantTermId>, Self::UpstreamError>;

    /// Normalizes a closed array extent while retaining unresolved generic terms.
    /// Errors point at `span`, the place that writes the extent, when the caller knows it.
    fn normalize_array_length(
        &self,
        term: bray_symbols::ConstantTermId,
        span: Option<bray_source::SourceSpan>,
    ) -> CheckerQueryResult<DiagnosticResult<bray_symbols::ConstantTermId>, Self::UpstreamError>;

    /// Materializes a closed generic constant in its instantiated declared type.
    /// Open terms or declared types retain their symbolic identity.
    fn normalize_constant_argument(
        &self,
        parameter: bray_symbols::GenericConstParameterSymbolId,
        substitution: bray_symbols::GenericSubstitutionId,
        contextual_self: Option<(bray_symbols::SelfTypeContext, TypeId)>,
        term: bray_symbols::ConstantTermId,
    ) -> CheckerQueryResult<DiagnosticResult<bray_symbols::ConstantTermId>, Self::UpstreamError>;

    /// Proves the static constraints for one exact generic declaration instance.
    fn generic_constraints(
        &self,
        obligation: GenericConstraintObligationKey,
    ) -> CheckerQueryResult<DiagnosticResult<ProofOutcome>, Self::UpstreamError>;

    /// Proves the one static constraint at `ordinal` for an exact generic declaration instance.
    fn generic_constraint(
        &self,
        obligation: GenericConstraintObligationKey,
        ordinal: bray_symbols::SymbolOrdinal,
    ) -> CheckerQueryResult<DiagnosticResult<ProofOutcome>, Self::UpstreamError>;

    /// Selects an implementation using captured witnesses before the active context.
    fn implementation_selection(
        &self,
        _requirement: ImplementationRequirementKey,
        _witnesses: &[bray_symbols::ImplementationInstanceId],
    ) -> CheckerQueryResult<DiagnosticResult<ImplementationSelection>, Self::UpstreamError> {
        Ok(DiagnosticResult::without_diagnostics(ImplementationSelection::Unavailable))
    }

    /// Selects an implementation using the constraints established by the active source context.
    fn implementation_selection_with_constraint_evidence(
        &self,
        requirement: ImplementationRequirementKey,
        _evidence: &[bray_symbols::CheckedConstraintKind],
    ) -> CheckerQueryResult<DiagnosticResult<ImplementationSelection>, Self::UpstreamError> {
        self.implementation_selection(requirement, &[])
    }

    /// Returns the application that an applied trait refinement refines, or nothing when `application` names an
    /// ordinary trait.
    fn refined_trait_application(
        &self,
        _application: TraitApplicationId,
    ) -> CheckerQueryResult<Option<TraitApplicationId>, Self::UpstreamError> {
        Ok(None)
    }

    /// Whether `subject` meets the trait refinement `application` through `implementation`, which implements the
    /// application that the refinement refines, where the `known` conditions hold.
    fn implementation_meets_refinement(
        &self,
        (_subject, _application): (TypeId, TraitApplicationId),
        _implementation: bray_symbols::ImplementationInstanceId,
        _known: &[bray_symbols::CheckedConstraintKind],
    ) -> CheckerQueryResult<bool, Self::UpstreamError> {
        Ok(false)
    }

    /// Resolves one selected type-valued member projection when its witness is available.
    fn selected_type_valued_member(
        &self,
        _subject: TypeId,
        _application: TraitApplicationId,
        _member: TraitTypeMemberSymbolId,
    ) -> CheckerQueryResult<DiagnosticResult<Option<TypeId>>, Self::UpstreamError> {
        Ok(DiagnosticResult::without_diagnostics(None))
    }

    /// Returns the checked representation contract for one declared type.
    fn declared_type_representation(
        &self,
        subject: NamedTypeSymbolId,
    ) -> CheckerQueryResult<DiagnosticResult<DeclaredTypeRepresentation>, Self::UpstreamError>;

    /// Returns the element of an authoritatively recognized raw-buffer declaration.
    fn raw_buffer_element(
        &self,
        definition: NamedTypeSymbolId,
        substitution: bray_symbols::GenericSubstitutionId,
    ) -> CheckerQueryResult<Option<TypeId>, Self::UpstreamError>;

    /// Returns the target atomic representation selected for one concrete plain-storage type.
    fn plain_storage_atomic_representation(
        &self,
        _ty: TypeId,
    ) -> CheckerQueryResult<Option<bray_target::TargetAtomicRepresentation>, Self::UpstreamError> {
        Ok(None)
    }

    /// Selects one exact storage-policy protocol callable and its substituted signature.
    fn storage_protocol_callable(
        &self,
        _storage: TypeId,
        _target: TypeId,
        _member: &bray_compiler_known::CompilerKnownDeclarationKey,
    ) -> CheckerQueryResult<
        DiagnosticResult<Option<(bray_symbols::CallableInstanceData, bray_symbols::CallableSignature)>>,
        Self::UpstreamError,
    > {
        Ok(DiagnosticResult::without_diagnostics(None))
    }

    /// Selects the built-in declaration whose contract an access of a raw place of `pointee` meets, with its signature
    /// for that type.
    fn raw_place_callable(
        &self,
        pointee: TypeId,
        key: &bray_compiler_known::CompilerKnownDeclarationKey,
    ) -> CheckerQueryResult<
        DiagnosticResult<(bray_symbols::CallableInstanceData, bray_symbols::CallableSignature)>,
        Self::UpstreamError,
    >;

    /// Selects a storage-policy protocol member that a generic constraint of `owner` supplies.
    ///
    /// The result names the trait member, its signature with the policy as `Self`, and the
    /// constraint that realizes the member for each concrete policy.
    fn constrained_storage_protocol_callable(
        &self,
        _owner: AnySymbolId,
        _storage: TypeId,
        _target: TypeId,
        _member: &bray_compiler_known::CompilerKnownDeclarationKey,
    ) -> CheckerQueryResult<
        Option<(
            bray_symbols::CallableInstanceData,
            bray_symbols::CallableSignature,
            bray_symbols::ImplementationRequirementKey,
        )>,
        Self::UpstreamError,
    > {
        Ok(None)
    }

    /// Returns the selected whole-value lifecycle implementation and substituted signature.
    fn lifecycle_callable(
        &self,
        ty: TypeId,
        slot: bray_symbols::TypeAssociatedLifecycleSlot,
    ) -> CheckerQueryResult<
        DiagnosticResult<Option<(bray_symbols::CallableInstanceData, bray_symbols::CallableSignature)>>,
        Self::UpstreamError,
    >;

    /// Whether a selected finalizer with this completion type has nothing to do for any value of its type.
    fn finalizer_always_completes(
        &self,
        finalizer: bray_symbols::CallableInstanceData,
        result: TypeId,
    ) -> CheckerQueryResult<bool, Self::UpstreamError>;

    /// Returns the declared whole-value cleanup category before represented-part expansion.
    fn declared_type_lifecycle(
        &self,
        subject: NamedTypeSymbolId,
    ) -> CheckerQueryResult<DiagnosticResult<bray_symbols::TypeLifecycle>, Self::UpstreamError>;

    /// Returns whether the enclosing static context establishes a copy contract for an open type.
    fn statically_establishes_copyability(
        &self,
        context: &SemanticUnitContext,
        ty: TypeId,
    ) -> CheckerQueryResult<bool, Self::UpstreamError>;

    /// Returns whether a type condition holds for a type, where `premises` are the conditions that the enclosing
    /// generic declarations state.
    fn type_condition_holds(
        &self,
        condition: bray_symbols::TypeCondition,
        ty: TypeId,
        premises: &[(bray_symbols::TypeCondition, TypeId)],
    ) -> CheckerQueryResult<bool, Self::UpstreamError>;

    /// Resolves a bound source anchor without exposing its source snapshot.
    ///
    /// The anchor must identify retained source and lie in its layout.
    fn source(&self, anchor: SyntaxAnchor) -> CheckerSource<'_>;

    /// Returns the cancellation source for the current request.
    fn cancellation(&self) -> &dyn Cancellation;
}

/// Origin-neutral typed access to one family of symbol-owned semantic queries.
pub trait CheckerSemanticQueryProvider<C>: CheckerRequestContext
where
    C: SymbolQueryContract,
{
    /// Returns the requested immutable semantic value and its owned diagnostics.
    fn resolve_symbol_query(
        &self,
        request: SymbolQueryRequest<C>,
    ) -> CheckerQueryResult<
        Arc<bray_diagnostics::DiagnosticResult<<C as bray_symbols::SymbolQueryContract>::Value>>,
        Self::UpstreamError,
    >;
}

#[cfg(test)]
mod tests {
    use bray_source::{TextRange, TextSize};
    use bray_symbols::CallableSignatureQuery;

    use super::{CheckerRequestContext, CheckerSemanticQueryProvider, CheckerSource};

    #[test]
    fn request_context_contracts_are_shareable() {
        fn assert_sync<T: Sync + ?Sized>() {}

        assert_sync::<dyn CheckerRequestContext<UpstreamError = std::convert::Infallible>>();

        assert_sync::<dyn CheckerSemanticQueryProvider<CallableSignatureQuery, UpstreamError = std::convert::Infallible>>(
        );
    }

    #[test]
    fn checker_sources_resolve_only_contained_subranges() {
        let snapshot = bray_testing::test_source_snapshot(
            "const first = \"éb\"
const second = 1
",
        );

        bray_parser::parse_source_unit(&snapshot);

        let text_range = |text: &str| {
            let start = snapshot.text().find(text).expect("test text occurs in the source");
            let start = u32::try_from(start).expect("test offset fits in u32");
            let length = u32::try_from(text.len()).expect("test length fits in u32");

            TextRange::new(TextSize::new(start), TextSize::new(start + length))
        };

        let stable_range = |text: &str| snapshot.layout().stable_range(text_range(text));
        let source = CheckerSource::new(&snapshot, text_range("first = \"éb\""));

        assert_eq!(source.text_for_range(stable_range("\"éb\"")), Some("\"éb\""));
        assert_eq!(source.text_for_range(stable_range("const first")), None);
        assert_eq!(source.text_for_range(stable_range("second")), None);
    }
}
