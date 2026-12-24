use std::hash::{Hash, Hasher};
use std::sync::Arc;

use bray_bound_tree::{BoundExpressionId, BoundUnitKey};
use bray_codegen::{
    BackendArtifactRequest, BackendCapabilityRevision, BackendIdentity, CodegenInstanceKey, CodegenMappings,
    CodegenOptions, CodegenTarget, CodegenUnitKey,
};
use bray_declarations::ModulePartId;
use bray_linker::LinkerDriverIdentity;
use bray_package_interface::{InterfaceConstantCode, InterfaceSemanticRecordKind};
use bray_runtime_interface::{RuntimeArtifactDigest, RuntimeArtifactId, RuntimeArtifactPurpose, RuntimeCapability};
use bray_source::SourceId;
use bray_symbols::{
    AnySymbolId, CallableTypeDirectiveKey, ConstantInstanceKey, ConstantValueId, FunctionSymbolId,
    GenericConstraintObligationKey, ImplementationCoherenceDomainKey, ImplementationInstanceId,
    ImplementationRequirementKey, ImplementationSymbolId, ImportedInterfaceId, ImportedSemanticAddress,
    InterfaceSymbolId, NamedTypeSymbolId, ProductIdentity, SymbolQueryKind, TypeId,
};
use bray_target::TargetProfile;

/// Exact declaration-owned executable template selected from an imported implementation artifact.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(crate) struct ImportedExecutableTemplateAddress {
    symbol: ImportedSemanticAddress,
    template: bray_ir::MirExecutableTemplateId,
}

impl ImportedExecutableTemplateAddress {
    /// Creates the root executable-template address for one imported declaration.
    pub(crate) const fn root(symbol: ImportedSemanticAddress) -> Self {
        Self::new(symbol, bray_ir::MirExecutableTemplateId::ROOT)
    }

    /// Creates one imported root or nested executable-template address.
    pub(crate) const fn new(symbol: ImportedSemanticAddress, template: bray_ir::MirExecutableTemplateId) -> Self {
        Self { symbol, template }
    }

    /// Returns the declaration's imported interface address.
    pub(crate) const fn symbol(self) -> ImportedSemanticAddress {
        self.symbol
    }

    /// Returns the artifact-local template identity.
    pub(crate) const fn template(self) -> bray_ir::MirExecutableTemplateId {
        self.template
    }
}

/// Some constant code of one imported declaration.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(crate) struct ImportedConstantCodeAddress {
    pub(crate) declaration: ImportedSemanticAddress,
    pub(crate) code: InterfaceConstantCode,
}

impl ImportedConstantCodeAddress {
    /// Creates the address of the body of one imported callable.
    pub(crate) const fn body(declaration: ImportedSemanticAddress) -> Self {
        Self { declaration, code: InterfaceConstantCode::Body }
    }
}

/// Exact host selections that determine one native product.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(crate) struct NativeProductQueryKey {
    product: ProductIdentity,
    configuration: crate::BuildConfiguration,
    linked_product: Option<bray_linker::LinkedProductKind>,
    runtime: Option<RuntimeNativeIndexQueryIdentity>,
    required_capabilities: Arc<[RuntimeCapability]>,
    linker_drivers: Arc<[LinkerDriverIdentity]>,
}

impl NativeProductQueryKey {
    pub(crate) fn new(
        product: ProductIdentity,
        configuration: crate::BuildConfiguration,
        linked_product: Option<bray_linker::LinkedProductKind>,
        runtime: Option<RuntimeNativeIndexQueryIdentity>,
        required_capabilities: impl Into<Arc<[RuntimeCapability]>>,
        linker_drivers: impl Into<Arc<[LinkerDriverIdentity]>>,
    ) -> Self {
        Self {
            product,
            configuration,
            linked_product,
            runtime,
            required_capabilities: required_capabilities.into(),
            linker_drivers: linker_drivers.into(),
        }
    }

    pub(crate) const fn product(&self) -> &ProductIdentity {
        &self.product
    }

    pub(crate) const fn configuration(&self) -> crate::BuildConfiguration {
        self.configuration
    }

    pub(crate) const fn linked_product(&self) -> Option<bray_linker::LinkedProductKind> {
        self.linked_product
    }

    pub(crate) const fn runtime(&self) -> Option<&RuntimeNativeIndexQueryIdentity> {
        self.runtime.as_ref()
    }

    pub(crate) fn required_capabilities(&self) -> &[RuntimeCapability] {
        &self.required_capabilities
    }

    pub(crate) fn linker_drivers(&self) -> &[LinkerDriverIdentity] {
        &self.linker_drivers
    }
}

/// Complete immutable identity of one selected runtime native index.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(crate) struct RuntimeNativeIndexQueryIdentity {
    artifact: RuntimeArtifactId,
    purpose: RuntimeArtifactPurpose,
    digest: RuntimeArtifactDigest,
    path: std::path::PathBuf,
}

impl RuntimeNativeIndexQueryIdentity {
    pub(crate) fn new(
        artifact: RuntimeArtifactId,
        purpose: RuntimeArtifactPurpose,
        digest: RuntimeArtifactDigest,
        path: std::path::PathBuf,
    ) -> Self {
        Self { artifact, purpose, digest, path }
    }

    pub(crate) const fn artifact(&self) -> &RuntimeArtifactId {
        &self.artifact
    }

    pub(crate) const fn purpose(&self) -> RuntimeArtifactPurpose {
        self.purpose
    }

    pub(crate) const fn digest(&self) -> RuntimeArtifactDigest {
        self.digest
    }

    pub(crate) fn path(&self) -> &std::path::Path {
        self.path.as_path()
    }
}

/// The exact artifact-local address of one imported symbol-owned semantic record.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct ImportedSemanticRecordKey {
    interface: ImportedInterfaceId,
    owner: InterfaceSymbolId,
    kind: InterfaceSemanticRecordKind,
}

impl ImportedSemanticRecordKey {
    /// Creates one exact imported semantic-record address.
    pub const fn new(
        interface: ImportedInterfaceId,
        owner: InterfaceSymbolId,
        kind: InterfaceSemanticRecordKind,
    ) -> Self {
        Self { interface, owner, kind }
    }

    /// Returns the loaded interface containing this record.
    pub const fn interface(self) -> ImportedInterfaceId {
        self.interface
    }

    /// Returns the interface-local symbol that owns this record.
    pub const fn owner(self) -> InterfaceSymbolId {
        self.owner
    }

    /// Returns the exact semantic record category.
    pub const fn kind(self) -> InterfaceSemanticRecordKind {
        self.kind
    }
}

/// The exact compilation-local key for one symbol-owned semantic query.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct SymbolQueryKey {
    symbol: AnySymbolId,
    kind: SymbolQueryKind,
}

impl SymbolQueryKey {
    /// Creates a key from an exact symbol identity and query category.
    pub const fn new(symbol: AnySymbolId, kind: SymbolQueryKind) -> Self {
        Self { symbol, kind }
    }

    pub(crate) const fn symbol(self) -> AnySymbolId {
        self.symbol
    }

    pub(crate) const fn kind(self) -> SymbolQueryKind {
        self.kind
    }
}

/// The complete compilation-local identity of one concrete constant evaluation.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(crate) struct ConstantInstanceQueryKey {
    instance: ConstantInstanceKey,
    target: TargetProfile,
    limits: bray_checker::ConstantEvaluationLimits,
}

/// The complete compilation-local identity of one selected constant call.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(crate) struct ConstantCallQueryKey {
    invocation: bray_checker::ConstantCallTarget,
    selected_implementation: Option<ImplementationInstanceId>,
    implementation_witnesses: Arc<[ImplementationInstanceId]>,
    arguments: Arc<[ConstantValueId]>,
    memory: Option<ConstantValueId>,
    result_type: TypeId,
    target: TargetProfile,
    limits: bray_checker::ConstantEvaluationLimits,
    observation: bool,
    checked_caller: bool,
}

/// The exact compilation-local identity of one iteration source selection.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(crate) struct IterationSourceQueryKey {
    unit: BoundUnitKey,
    expression: BoundExpressionId,
}

impl IterationSourceQueryKey {
    pub(crate) const fn new(unit: BoundUnitKey, expression: BoundExpressionId) -> Self {
        Self { unit, expression }
    }

    pub(crate) const fn unit(&self) -> &BoundUnitKey {
        &self.unit
    }

    pub(crate) const fn expression(&self) -> BoundExpressionId {
        self.expression
    }
}

/// Complete identity of one independently requested code generation contribution.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) struct CodegenArtifactQueryKey {
    unit: CodegenUnitKey,
    mappings: CodegenMappings,
    target: CodegenTarget,
    backend: BackendIdentity,
    capability_revision: BackendCapabilityRevision,
    product: bray_symbols::ProductKind,
    options: CodegenOptions,
    artifacts: BackendArtifactRequest,
}

/// One concrete body under the exact effective pass policy and raw template content.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(crate) struct OptimizedMirQueryKey {
    instance: CodegenInstanceKey,
    unit: bray_ir::MirUnitId,
    options: CodegenOptions,
    raw_content: [u8; 32],
}

impl OptimizedMirQueryKey {
    pub(crate) fn new(
        instance: CodegenInstanceKey,
        unit: bray_ir::MirUnitId,
        options: CodegenOptions,
        raw_content: [u8; 32],
    ) -> Self {
        Self { instance, unit, options, raw_content }
    }

    pub(crate) const fn instance(&self) -> &CodegenInstanceKey {
        &self.instance
    }

    pub(crate) const fn options(&self) -> CodegenOptions {
        self.options
    }
}

impl Hash for CodegenArtifactQueryKey {
    fn hash<H: Hasher>(&self, state: &mut H) {
        // Requests that share a unit are rare, and equality tells them apart.
        self.unit.hash(state);
    }
}

impl CodegenArtifactQueryKey {
    #[expect(
        clippy::too_many_arguments,
        reason = "codegen fact identity retains checked unit, mappings, target, backend capability, product, options, and artifact request"
    )]
    pub(crate) fn new(
        unit: CodegenUnitKey,
        mappings: CodegenMappings,
        target: CodegenTarget,
        backend: BackendIdentity,
        capability_revision: BackendCapabilityRevision,
        product: bray_symbols::ProductKind,
        options: CodegenOptions,
        artifacts: BackendArtifactRequest,
    ) -> Self {
        Self {
            unit,
            mappings,
            target,
            backend,
            capability_revision,
            product,
            options,
            artifacts,
        }
    }

    pub(crate) const fn unit(&self) -> &CodegenUnitKey {
        &self.unit
    }

    pub(crate) const fn mappings(&self) -> &CodegenMappings {
        &self.mappings
    }

    pub(crate) const fn target(&self) -> &CodegenTarget {
        &self.target
    }

    pub(crate) const fn backend(&self) -> &BackendIdentity {
        &self.backend
    }

    pub(crate) const fn capability_revision(&self) -> BackendCapabilityRevision {
        self.capability_revision
    }

    pub(crate) const fn product(&self) -> bray_symbols::ProductKind {
        self.product
    }

    pub(crate) const fn options(&self) -> CodegenOptions {
        self.options
    }

    pub(crate) const fn artifacts(&self) -> &BackendArtifactRequest {
        &self.artifacts
    }
}

/// The semantic call identity used for dependency-cycle detection.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(crate) struct ConstantCallDependencyKey {
    invocation: bray_checker::ConstantCallTarget,
    selected_implementation: Option<ImplementationInstanceId>,
    implementation_witnesses: Arc<[ImplementationInstanceId]>,
    arguments: Arc<[ConstantValueId]>,
    memory: Option<ConstantValueId>,
    result_type: TypeId,
    target: TargetProfile,
    observation: bool,
}

impl ConstantCallQueryKey {
    pub(crate) fn new(
        invocation: bray_checker::ConstantCallTarget,
        selected_implementation: Option<ImplementationInstanceId>,
        arguments: impl Into<Arc<[ConstantValueId]>>,
        result_type: TypeId,
        target: TargetProfile,
        limits: bray_checker::ConstantEvaluationLimits,
    ) -> Self {
        Self {
            invocation,
            selected_implementation,
            implementation_witnesses: bray_base::shared_slice(selected_implementation),
            arguments: arguments.into(),
            memory: None,
            result_type,
            target,
            limits,
            observation: false,
            checked_caller: false,
        }
    }

    pub(crate) fn with_implementation_witnesses(mut self, witnesses: &[ImplementationInstanceId]) -> Self {
        self.implementation_witnesses = Arc::from(witnesses);

        self
    }

    pub(crate) fn implementation_witnesses(&self) -> &[ImplementationInstanceId] {
        &self.implementation_witnesses
    }

    pub(crate) fn with_observation(mut self, observation: bool) -> Self {
        self.observation = observation;

        self
    }

    pub(crate) fn with_checked_caller(mut self, checked_caller: bool) -> Self {
        self.checked_caller = checked_caller;

        self
    }

    pub(crate) const fn has_checked_caller(&self) -> bool {
        self.checked_caller
    }

    pub(crate) const fn is_observation(&self) -> bool {
        self.observation
    }

    pub(crate) const fn invocation(&self) -> &bray_checker::ConstantCallTarget {
        &self.invocation
    }

    pub(crate) const fn selected_implementation(&self) -> Option<ImplementationInstanceId> {
        self.selected_implementation
    }

    pub(crate) fn arguments(&self) -> &[ConstantValueId] {
        &self.arguments
    }

    pub(crate) const fn result_type(&self) -> TypeId {
        self.result_type
    }

    pub(crate) const fn target(&self) -> &TargetProfile {
        &self.target
    }

    pub(crate) const fn limits(&self) -> bray_checker::ConstantEvaluationLimits {
        self.limits
    }

    pub(crate) const fn with_memory(mut self, memory: Option<ConstantValueId>) -> Self {
        self.memory = memory;

        self
    }

    pub(crate) const fn memory(&self) -> Option<ConstantValueId> {
        self.memory
    }

    pub(crate) fn dependency_key(&self) -> ConstantCallDependencyKey {
        ConstantCallDependencyKey {
            invocation: self.invocation.clone(),
            observation: self.observation,
            selected_implementation: self.selected_implementation,
            implementation_witnesses: Arc::clone(&self.implementation_witnesses),
            arguments: Arc::clone(&self.arguments),
            memory: self.memory,
            result_type: self.result_type,
            // Cycle coordination owns its key independently of the cache entry.
            target: self.target.clone(),
        }
    }
}

impl ConstantInstanceQueryKey {
    pub(crate) fn new(instance: ConstantInstanceKey, target: TargetProfile) -> Self {
        Self {
            instance,
            target,
            limits: bray_checker::ConstantEvaluationLimits::default(),
        }
    }

    /// Uses the number of nested calls and constants that the constant can still need.
    pub(crate) const fn with_call_depth(mut self, call_depth: u32) -> Self {
        self.limits = self.limits.with_call_depth(call_depth);

        self
    }

    pub(crate) const fn instance(&self) -> ConstantInstanceKey {
        self.instance
    }

    /// Returns the limits of the evaluation.
    pub(crate) const fn limits(&self) -> bray_checker::ConstantEvaluationLimits {
        self.limits
    }

    pub(crate) const fn target(&self) -> &TargetProfile {
        &self.target
    }
}

impl ConstantCallDependencyKey {
    pub(crate) const fn invocation(&self) -> &bray_checker::ConstantCallTarget {
        &self.invocation
    }

    pub(crate) const fn selected_implementation(&self) -> Option<ImplementationInstanceId> {
        self.selected_implementation
    }

    pub(crate) fn arguments(&self) -> &[ConstantValueId] {
        &self.arguments
    }

    pub(crate) const fn result_type(&self) -> TypeId {
        self.result_type
    }

    pub(crate) const fn target(&self) -> &TargetProfile {
        &self.target
    }
}

/// A compilation-fact identity used only for private dependency coordination.
///
/// The key preserves enough semantic identity to detect dependency cycles and coordinate
/// concurrent requests. Large payloads are shared so dependency records keep compact keys.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(crate) enum CompilationFactKey {
    /// The selected product and target result for one source module contribution.
    ModuleContributionGate(ModulePartId),
    /// Source-backed directives attached to one callable type occurrence.
    CallableTypeDirectives(CallableTypeDirectiveKey),
    /// One canonical immutable bound unit selected by its exact stable key.
    BoundUnit(BoundUnitKey),
    /// Diagnostics for the current whole-compilation check boundary.
    CheckDiagnostics,
    /// One concrete constant value for an exact semantic instance and target profile.
    ConstantInstance(Arc<ConstantInstanceQueryKey>),
    /// One selected constant-call evaluation for exact arguments, target, and limits.
    ConstantCall(Arc<ConstantCallQueryKey>),
    /// The semantic identity shared by nested evaluations of one selected constant call.
    ConstantCallCycle(Arc<ConstantCallDependencyKey>),
    /// Checked pattern compatibility, binding types, and match coverage for one bound unit.
    CheckedPatterns(BoundUnitKey),
    /// Persistent storage identities and occurrence-specific access plans for one bound unit.
    StoragePlan(BoundUnitKey),
    /// What each storage identity and each ended type of one bound unit needs for cleanup.
    StorageCleanup(BoundUnitKey),
    /// Checked compiler-provided memory operations for one bound unit.
    MemoryOperations(BoundUnitKey),
    /// The lowered body of a `const` function or a default value, and what its callers know about it.
    VisibleBody(BoundUnitKey),
    /// Selected calls and local effects before correlated body flow.
    SelectedBodyBehavior(BoundUnitKey),
    ConstantBodyTemplate(BoundUnitKey),
    /// The normalized entries of one contract clause, with their assertions.
    ContractClauseEntries(BoundUnitKey),
    /// Reachable normalized behavior of one checked semantic body.
    CheckedBodyBehavior(BoundUnitKey),
    /// The lowering result for one exact checked semantic unit.
    LoweredUnit(BoundUnitKey),
    /// Completed source checks and raw MIR required by an output consumer.
    SourceOutputUnit(BoundUnitKey),
    /// One exact backend artifact contribution requested from a code generation unit.
    CodegenArtifact(Arc<CodegenArtifactQueryKey>),
    /// One optimized concrete MIR body for exact instance and generation policy.
    OptimizedMir(Arc<OptimizedMirQueryKey>),
    /// Generated execution and local requirements for an exact lifecycle specialization.
    GeneratedLifecycle(CodegenInstanceKey, bray_ir::MirUnitId),
    /// Checked receiver cleanup and concrete substitutions shared by its consuming call sites.
    DestructionBody(CodegenInstanceKey),
    /// The complete native product for exact product and host selections.
    NativeProduct(Arc<NativeProductQueryKey>),
    /// Source-declared value type templates and equality constraints for one bound unit.
    DeclaredValueTypeTemplates(BoundUnitKey),
    /// The private fixed-point computation shared by expression types and semantic selections.
    ExpressionSemantics(BoundUnitKey),
    /// The checked symbolic term produced for one constant definition template.
    SymbolicConstantTerm(BoundUnitKey),
    /// The value of one closed constant expression that is not a declaration of its own.
    EmbeddedConstantValue(BoundUnitKey),
    /// Declaration discovery for one source unit.
    DeclarationChunk(SourceId),
    /// The deterministically merged declaration table.
    DeclarationTable,
    /// Enabled declaration contributions for the selected product and target.
    ProductSourceGraph,
    /// Selected product roots and validated public semantic surface.
    ProductSemantics,
    /// Canonical metadata discovery for one exact test package product.
    TestDiscovery(ProductIdentity),
    /// The complete source identity skeleton used while selecting contributions.
    DiscoverySymbolGraph,
    /// Structural validation and identity decoding for one compiled dependency interface.
    DependencyInterface(ImportedInterfaceId),
    /// The implementation payload companion for one compiled dependency interface.
    DependencyImplementation(ImportedInterfaceId),
    /// Diagnostics owned by all selected compiled dependency interfaces.
    ImportedDiagnostics,
    /// The immutable index over available implementation declaration headers.
    ImplementationHeaderIndex,
    /// Uncommitted implementation candidates for one exact requirement.
    ImplementationCandidateSet(ImplementationRequirementKey),
    /// Checked member fulfillment validity for one trait implementation.
    TraitImplementationConformance(ImplementationSymbolId),
    /// Static constraints for one exact generic declaration instance.
    GenericConstraintSatisfaction(GenericConstraintObligationKey),
    /// The selected implementation witness for one exact requirement.
    ImplementationSelection(ImplementationRequirementKey),
    /// The exact protocol operations selected for one iteration source occurrence.
    IterationSource(IterationSourceQueryKey),
    /// Decoded and remapped semantics for one compiled dependency interface.
    ImportedSemanticGraph(ImportedInterfaceId),
    /// One exact decoded and remapped imported symbol-owned semantic record.
    ImportedSemanticRecord(ImportedSemanticRecordKey),
    /// The checked body or requirement of one imported const callable, selected from an implementation artifact.
    ImportedConstantCallableBody(ImportedConstantCodeAddress),
    /// One imported executable template selected from an implementation artifact.
    ImportedExecutableTemplate(ImportedExecutableTemplateAddress),
    /// Implementations participating in one package coherence domain.
    ImplementationParticipation(ImplementationCoherenceDomainKey),
    /// Declaration-level coherence and overload-family validity for the source package.
    ImplementationCoherence,
    /// Declaration-level callable overload-family validity for the source package.
    CallableOverloadValidation,
    /// The validated native boundary contract of one source function.
    ForeignCallableContract(FunctionSymbolId),
    /// The validated native boundary contract of one source static.
    ForeignStaticContract(bray_symbols::StaticSymbolId),
    /// Whole-package native symbol identity validity.
    ForeignCallableValidation,
    /// The complete declaration-level member surface of one named type.
    TypeAssociatedSurface(NamedTypeSymbolId),
    /// The checked source-level representation contract of one named type.
    DeclaredTypeRepresentation(NamedTypeSymbolId),
    /// What one type or trait requires of every value.
    DeclaredTypeRequirements(AnySymbolId),
    /// Inherent implementations grouped by their exact named subject.
    TypeAssociatedImplementationIndex,
    /// The deterministic compilation-local imported symbol identity skeleton.
    ImportedSymbolSkeleton,
    /// Imported standard-library implementation hooks for the selected target.
    ImportedStandardLibraryRecognition,
    /// The current library product's complete immutable interface export bundle.
    PackageInterfaceExportBundle,
    /// Binding and semantic-analysis diagnostics for the source package.
    SemanticDiagnostics,
    /// Whole-package execution-guarantee diagnostics for this immutable compilation.
    ExecutionGuaranteeDiagnostics,
    /// Parsed syntax for one source unit.
    SourceUnitSyntax(SourceId),
    /// Syntax of one source unit with every body hidden.
    SurfaceSyntax(SourceId),
    /// The units that the surface of one source unit declares.
    DeclaredUnits(SourceId),
    /// The units and the trusted lambdas in the bodies of one source unit.
    SourceBodies(SourceId),
    /// Syntax of the body in one region of a source unit.
    BodySyntax(SourceId, u32),
    /// Semantic source references grouped by target for one source unit.
    SourceReferenceIndex(SourceId),
    /// The deterministic compilation-wide symbol identity graph.
    SymbolGraph,
    /// One symbol-owned semantic query.
    Symbol(SymbolQueryKey),
    /// The syntax tree composed from every loaded source unit.
    SyntaxTree,
}

impl CompilationFactKey {
    /// Snapshot-frozen roots that use compact ready-path dependency tracking.
    pub(super) const FROZEN: [Self; 4] = [
        Self::SyntaxTree,
        Self::ProductSourceGraph,
        Self::DiscoverySymbolGraph,
        Self::SymbolGraph,
    ];

    pub(super) const fn frozen_bit(&self) -> Option<u8> {
        let index = match self {
            Self::SyntaxTree => 0,
            Self::ProductSourceGraph => 1,
            Self::DiscoverySymbolGraph => 2,
            Self::SymbolGraph => 3,
            _ => return None,
        };

        Some(1 << index)
    }

    pub(crate) const fn has_stable_snapshot_identity(&self) -> bool {
        !matches!(
            self,
            Self::ModuleContributionGate(_)
                | Self::CallableTypeDirectives(_)
                | Self::ConstantInstance(_)
                | Self::ConstantCall(_)
                | Self::ConstantCallCycle(_)
                | Self::ImplementationCandidateSet(_)
                | Self::TraitImplementationConformance(_)
                | Self::GenericConstraintSatisfaction(_)
                | Self::ImplementationSelection(_)
                | Self::ImplementationParticipation(_)
                | Self::ForeignCallableContract(_)
                | Self::ForeignStaticContract(_)
                | Self::TypeAssociatedSurface(_)
                | Self::DeclaredTypeRepresentation(_)
                | Self::DeclaredTypeRequirements(_)
                | Self::Symbol(_)
        )
    }

    pub(crate) const fn bound_unit_key(&self) -> Option<&BoundUnitKey> {
        match self {
            Self::BoundUnit(key)
            | Self::CheckedPatterns(key)
            | Self::StoragePlan(key)
            | Self::StorageCleanup(key)
            | Self::MemoryOperations(key)
            | Self::VisibleBody(key)
            | Self::ConstantBodyTemplate(key)
            | Self::ContractClauseEntries(key)
            | Self::SelectedBodyBehavior(key)
            | Self::CheckedBodyBehavior(key)
            | Self::LoweredUnit(key)
            | Self::SourceOutputUnit(key)
            | Self::DeclaredValueTypeTemplates(key)
            | Self::ExpressionSemantics(key)
            | Self::SymbolicConstantTerm(key)
            | Self::EmbeddedConstantValue(key) => Some(key),
            Self::IterationSource(key) => Some(key.unit()),
            Self::ModuleContributionGate(_)
            | Self::CallableTypeDirectives(_)
            | Self::CheckDiagnostics
            | Self::NativeProduct(_)
            | Self::ConstantInstance(_)
            | Self::ConstantCall(_)
            | Self::ConstantCallCycle(_)
            | Self::CodegenArtifact(_)
            | Self::OptimizedMir(_)
            | Self::GeneratedLifecycle(..)
            | Self::DestructionBody(..)
            | Self::DeclarationChunk(_)
            | Self::DeclarationTable
            | Self::ProductSourceGraph
            | Self::ProductSemantics
            | Self::TestDiscovery(_)
            | Self::DiscoverySymbolGraph
            | Self::DependencyInterface(_)
            | Self::DependencyImplementation(_)
            | Self::ImportedDiagnostics
            | Self::ImplementationHeaderIndex
            | Self::ImplementationCandidateSet(_)
            | Self::TraitImplementationConformance(_)
            | Self::GenericConstraintSatisfaction(_)
            | Self::ImplementationSelection(_)
            | Self::ImportedSemanticGraph(_)
            | Self::ImportedSemanticRecord(_)
            | Self::ImportedConstantCallableBody(_)
            | Self::ImportedExecutableTemplate(_)
            | Self::ImplementationParticipation(_)
            | Self::ImplementationCoherence
            | Self::CallableOverloadValidation
            | Self::ForeignCallableContract(_)
            | Self::ForeignStaticContract(_)
            | Self::ForeignCallableValidation
            | Self::TypeAssociatedSurface(_)
            | Self::DeclaredTypeRepresentation(_)
            | Self::DeclaredTypeRequirements(_)
            | Self::TypeAssociatedImplementationIndex
            | Self::ImportedSymbolSkeleton
            | Self::ImportedStandardLibraryRecognition
            | Self::PackageInterfaceExportBundle
            | Self::SemanticDiagnostics
            | Self::ExecutionGuaranteeDiagnostics
            | Self::SourceUnitSyntax(_)
            | Self::SurfaceSyntax(_)
            | Self::BodySyntax(..)
            | Self::DeclaredUnits(_)
            | Self::SourceBodies(_)
            | Self::SourceReferenceIndex(_)
            | Self::SymbolGraph
            | Self::Symbol(_)
            | Self::SyntaxTree => None,
        }
    }
}

impl From<SymbolQueryKey> for CompilationFactKey {
    fn from(key: SymbolQueryKey) -> Self {
        Self::Symbol(key)
    }
}

#[cfg(test)]
mod tests {
    use bray_symbols::{AnySymbolId, FunctionSymbolId, SymbolId, SymbolQueryKind};

    use super::{
        CompilationFactKey, ConstantCallDependencyKey, ConstantCallQueryKey, ConstantInstanceQueryKey,
        ImportedSemanticRecordKey, SymbolQueryKey,
    };

    #[test]
    fn symbol_semantic_keys_keep_exact_identity_and_category() {
        let symbol = AnySymbolId::from(FunctionSymbolId::from_symbol_id(SymbolId::new(7)));
        let key = SymbolQueryKey::new(symbol, SymbolQueryKind::CallableSignature);

        assert_eq!(key.symbol(), symbol);
        assert_eq!(key.kind(), SymbolQueryKind::CallableSignature);

        assert_eq!(CompilationFactKey::from(key), CompilationFactKey::Symbol(key));
    }

    #[test]
    fn compilation_dependency_keys_remain_compact() {
        assert!(
            size_of::<CompilationFactKey>() <= 64,
            "large query payloads must not enlarge every dependency key"
        );
    }

    #[test]
    fn compilation_semantic_keys_are_send_and_sync() {
        fn assert_send_sync<T: Send + Sync>() {}

        assert_send_sync::<CompilationFactKey>();
        assert_send_sync::<ConstantCallDependencyKey>();
        assert_send_sync::<ConstantCallQueryKey>();
        assert_send_sync::<ConstantInstanceQueryKey>();
        assert_send_sync::<ImportedSemanticRecordKey>();
        assert_send_sync::<SymbolQueryKey>();
    }

    #[test]
    fn frozen_fact_bits_follow_the_declared_fact_order() {
        for (index, fact) in CompilationFactKey::FROZEN.iter().enumerate() {
            assert_eq!(fact.frozen_bit(), Some(1 << index));
        }

        assert_eq!(CompilationFactKey::CheckDiagnostics.frozen_bit(), None);
    }
}
