use bray_compiler_known::RepresentationRole;
use bray_ir::MirStandardLibraryHelper;
use bray_symbols::{
    AvailableCompilerKnownSymbols, CallableInstanceData, ConstantTermId, NamedTypeSymbolId,
    SemanticValueStore, TypeId,
};

use super::SyntheticLoweringError;

/// A checked source or imported destructor and its concrete receiver-tail substitution.
/// The shared source body remains a separate callable. Only its selected cleanup graph is appended.
#[derive(Debug, Hash)]
pub struct DestructionBody {
    /// Source-correlated checked executable template.
    pub unit: bray_ir::MirUnit,
    /// Concrete semantic types in this specialization.
    pub types: std::collections::BTreeMap<TypeId, TypeId>,
    /// Concrete protocol targets retained by the receiver tail.
    pub callables:
        std::collections::BTreeMap<bray_ir::MirCallableReference, bray_ir::MirCallableReference>,
}

/// Demanded semantic inputs for compiler-generated bodies. Implementations resolve queries only.
pub trait SyntheticLoweringContext {
    /// Query failures retain their original cause alongside synthetic lowering failures.
    type Error: From<SyntheticLoweringError>;

    /// Returns the semantic values shared with the selected compilation.
    fn semantic_values(&self) -> &SemanticValueStore;

    /// Returns exact compiler-known identities and representation contracts.
    fn compiler_known_symbols(&self) -> &AvailableCompilerKnownSymbols;

    /// Returns the checker-selected local lifecycle action after substitution.
    fn lifecycle_action(
        &self,
        ty: TypeId,
        phase: bray_bound_tree::LifecyclePhase,
    ) -> Result<bray_bound_tree::LifecycleAction, Self::Error>;

    /// Returns whether an indirect owner's selected cleanup needs an admitted frame boundary.
    fn lifecycle_requires_frame(
        &self,
        ty: TypeId,
        role: bray_ir::MirGeneratedLifecycleRole,
    ) -> Result<bool, Self::Error>;

    /// Returns the exact representation role of a source or imported type.
    fn representation_role(&self, definition: NamedTypeSymbolId) -> Option<RepresentationRole>;

    /// Resolves the semantic type assigned to a compiler-known representation role.
    fn representation_type(&self, role: RepresentationRole) -> Result<TypeId, Self::Error>;

    /// Resolves a checked array extent before constructing element projections.
    fn array_length(&self, length: ConstantTermId) -> Result<u64, Self::Error>;

    /// Resolves one recognized standard-library helper under its existing authority checks.
    fn standard_library_callable(
        &self,
        helper: MirStandardLibraryHelper,
    ) -> Result<CallableInstanceData, Self::Error>;

    /// Returns whether the standard deallocation is total, so generated backing
    /// releases complete without an outcome.
    fn standard_deallocation_completes(&self) -> Result<bool, Self::Error>;

    /// Returns whether this selected callable can transfer a normal owned report.
    fn callable_completion_reports(
        &self,
        callable: CallableInstanceData,
    ) -> Result<bool, Self::Error>;

    /// Demands the checked body and substitutions for a selected consuming source destructor.
    fn destruction_body(
        &self,
        callable: CallableInstanceData,
    ) -> Result<std::sync::Arc<DestructionBody>, Self::Error>;
}

pub(crate) struct SyntheticLowerer<'context, C: SyntheticLoweringContext + ?Sized> {
    pub(crate) context: &'context C,
    // The current generated destructor's explicit invocation argument.
    pub(crate) abandoned: Option<bray_ir::MirOperand>,
    pub(crate) collection: Option<crate::cleanup_outcome::CleanupOutcome>,
    pub(crate) pending_reports: Option<crate::cleanup_outcome::CleanupOutcome>,
    pub(crate) frame: Option<bray_runtime_interface::ProtectedAsyncFrameId>,
    pub(crate) frame_states: Vec<bray_ir::MirFrameState>,
    pub(crate) continuation: Option<bray_ir::MirBlockId>,
    pub(crate) owner_retirement: Option<bray_ir::MirOperationKind>,
}
