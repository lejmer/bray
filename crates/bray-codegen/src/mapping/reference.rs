use std::sync::Arc;

use bray_base::shared_slice;
use bray_ir::{MirBlockId, MirCallableReference, MirHelperReference, MirOperationId};
use bray_runtime_abi::NativeReportFormat;
use bray_source::{SourceVersion, TextSpan};
use bray_symbols::{CallableExecution, ConstantValueId, TypeId};

use crate::{CodegenCallableSignature, CodegenInstanceKey, CodegenSymbolKey};

/// Maps one semantic callable reference in MIR to its concrete generated definition.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct CodegenCallableMapping {
    owner: CodegenInstanceKey,
    site: CodegenCallSite,
    reference: MirCallableReference,
    target: CodegenCallableTarget,
}

/// One direct-call occurrence within a concrete MIR instance.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum CodegenCallSite {
    /// A call stored as one MIR operation.
    Operation(MirOperationId),
    /// An iterator call stored by one block terminator.
    Terminator(MirBlockId),
    /// A callable symbol operand retained by one assembly operation.
    InlineAssemblyOperation {
        /// Containing MIR operation.
        operation: MirOperationId,
        /// Symbol ordinal among the operation's assembly symbol operands.
        symbol: usize,
    },
    /// A callable symbol operand retained by one assembly terminator.
    InlineAssemblyTerminator {
        /// Containing MIR block.
        block: MirBlockId,
        /// Symbol ordinal among the terminator's assembly symbol operands.
        symbol: usize,
    },
}

/// The concrete realization selected for one direct MIR call.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum CodegenCallableTarget {
    /// A generated or imported callable definition.
    Instance(CodegenInstanceKey),
    /// A built-in conversion emitted directly by the backend.
    Conversion(bray_ir::SelectedConversion),
}

impl CodegenCallableMapping {
    /// Creates an exact callable-reference mapping.
    pub const fn new(
        owner: CodegenInstanceKey,
        site: CodegenCallSite,
        reference: MirCallableReference,
        instance: CodegenInstanceKey,
    ) -> Self {
        Self {
            owner,
            site,
            reference,
            target: CodegenCallableTarget::Instance(instance),
        }
    }

    /// Creates a mapping to a built-in conversion emitted directly by the backend.
    pub const fn for_conversion(
        owner: CodegenInstanceKey,
        site: CodegenCallSite,
        reference: MirCallableReference,
        conversion: bray_ir::SelectedConversion,
    ) -> Self {
        Self {
            owner,
            site,
            reference,
            target: CodegenCallableTarget::Conversion(conversion),
        }
    }

    /// Returns the concrete definition containing the reference occurrence.
    pub const fn owner(&self) -> &CodegenInstanceKey {
        &self.owner
    }

    /// Returns the exact MIR occurrence containing the call.
    pub const fn site(&self) -> CodegenCallSite {
        self.site
    }

    /// Returns the callable reference retained by MIR.
    pub const fn reference(&self) -> MirCallableReference {
        self.reference
    }

    /// Returns the concrete generated definition selected for the reference.
    pub const fn target(&self) -> &CodegenCallableTarget {
        &self.target
    }

    /// Returns the generated callable definition when this call isn't a built-in conversion.
    pub const fn instance(&self) -> Option<&CodegenInstanceKey> {
        match &self.target {
            CodegenCallableTarget::Instance(instance) => Some(instance),
            CodegenCallableTarget::Conversion(_) => None,
        }
    }

    /// Returns the built-in conversion emitted for this call.
    pub const fn conversion(&self) -> Option<&bray_ir::SelectedConversion> {
        match &self.target {
            CodegenCallableTarget::Conversion(conversion) => Some(conversion),
            CodegenCallableTarget::Instance(_) => None,
        }
    }
}

/// One selected local cleanup invocation with concrete completion and callable identity.
/// Repeated entries represent distinct obligations, even when they have the same layout.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct CodegenCleanupRequirement {
    identity: [u8; 32],
    callable: CodegenInstanceKey,
    completion: TypeId,
    execution: CallableExecution,
}

impl CodegenCleanupRequirement {
    /// Retains a specialized invocation before its backend frame layout is demanded.
    pub const fn new(
        identity: [u8; 32],
        callable: CodegenInstanceKey,
        completion: TypeId,
        execution: CallableExecution,
    ) -> Self {
        Self { identity, callable, completion, execution }
    }

    /// Returns the identity shared by admission and activation descriptors.
    pub const fn identity(&self) -> [u8; 32] {
        self.identity
    }

    /// Returns the selected concrete callable, including target and implementation witnesses.
    pub const fn callable(&self) -> &CodegenInstanceKey {
        &self.callable
    }

    /// Returns the completion payload type, including a fallible result's error alternative.
    pub const fn completion(&self) -> TypeId {
        self.completion
    }

    /// Returns whether activation needs a protected frame.
    pub const fn execution(&self) -> CallableExecution {
        self.execution
    }

    /// Returns whether synchronous code waits for this invocation when it ends the owner.
    pub fn waits(&self) -> bool {
        matches!(
            self.callable.template(),
            bray_ir::MirUnitKey::GeneratedLifecycle(lifecycle)
                if lifecycle.execution() == CallableExecution::Asynchronous
                    && lifecycle.role()
                        == bray_ir::MirGeneratedLifecycleRole::Cleanup(bray_ir::MirCleanupPhase::LifecycleResolution)
        )
    }
}

/// Ordered generated helpers required to realize one MIR operation.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct CodegenOperationMapping {
    owner: CodegenInstanceKey,
    operation: MirOperationId,
    helpers: Arc<[CodegenHelperMapping]>,
    outgoing_requirements: Option<Arc<[CodegenCleanupRequirement]>>,
    cleanup_report_format: Option<Arc<[u8]>>,
    source: Option<(TextSpan, SourceVersion)>,
    call_signature: Option<CodegenCallableSignature>,
}

/// Extra realization inputs required by one MIR terminator.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct CodegenTerminatorMapping {
    owner: CodegenInstanceKey,
    block: MirBlockId,
    constants: Arc<[ConstantValueId]>,
}

impl CodegenTerminatorMapping {
    /// Creates one terminator mapping from ordered constant references.
    pub fn new(
        owner: CodegenInstanceKey,
        block: MirBlockId,
        constants: impl IntoIterator<Item = ConstantValueId>,
    ) -> Self {
        Self { owner, block, constants: shared_slice(constants) }
    }

    /// Returns the concrete definition containing the terminator.
    pub const fn owner(&self) -> &CodegenInstanceKey {
        &self.owner
    }

    /// Returns the block whose terminator requires these requirements.
    pub const fn block(&self) -> MirBlockId {
        self.block
    }

    /// Returns materialized constants in semantic evaluation order.
    pub fn constants(&self) -> &[ConstantValueId] {
        &self.constants
    }
}

impl CodegenOperationMapping {
    /// Creates one operation mapping with helper symbols in semantic execution order.
    pub fn new(
        owner: CodegenInstanceKey,
        operation: MirOperationId,
        helpers: impl IntoIterator<Item = CodegenHelperMapping>,
    ) -> Self {
        Self {
            owner,
            operation,
            helpers: shared_slice(helpers),
            outgoing_requirements: None,
            cleanup_report_format: None,
            source: None,
            call_signature: None,
        }
    }

    /// Retains local requirements, with an empty slice representing a proven empty allowance.
    pub fn with_outgoing_requirements(mut self, requirements: Option<Vec<CodegenCleanupRequirement>>) -> Self {
        self.outgoing_requirements = requirements.map(Arc::from);

        self
    }

    /// Retains the encoded format of the report that a cleanup report operation writes.
    pub fn with_cleanup_report_format(mut self, format: Option<NativeReportFormat>) -> Self {
        self.cleanup_report_format = format.map(|format| Arc::from(format.into_bytes()));

        self
    }

    /// Retains the source text that the operation reports at run time.
    pub fn with_source(mut self, source: Option<(TextSpan, SourceVersion)>) -> Self {
        self.source = source;

        self
    }

    /// Retains how a call passes its arguments when it gives a variadic function more than the fixed ones.
    pub fn with_call_signature(mut self, signature: Option<CodegenCallableSignature>) -> Self {
        self.call_signature = signature;

        self
    }

    /// Returns how the call passes all arguments when it gives a variadic function more than the fixed ones.
    pub const fn call_signature(&self) -> Option<&CodegenCallableSignature> {
        self.call_signature.as_ref()
    }

    /// Returns the source text that the operation reports at run time and the version of its source.
    pub const fn source(&self) -> Option<(TextSpan, SourceVersion)> {
        self.source
    }

    /// Returns the encoded format of the report that this cleanup report operation writes.
    pub fn cleanup_report_format(&self) -> Option<&[u8]> {
        self.cleanup_report_format.as_deref()
    }

    /// Returns the selected local requirements in execution order, preserving multiplicity.
    pub fn outgoing_requirements(&self) -> Option<&[CodegenCleanupRequirement]> {
        self.outgoing_requirements.as_deref()
    }

    /// Returns the concrete definition containing the operation.
    pub const fn owner(&self) -> &CodegenInstanceKey {
        &self.owner
    }

    /// Returns the exact MIR operation.
    pub const fn operation(&self) -> MirOperationId {
        self.operation
    }

    /// Returns helper symbols in semantic execution order.
    pub fn helpers(&self) -> &[CodegenHelperMapping] {
        &self.helpers
    }
}

/// One helper symbol selected for an exact semantic MIR helper role.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct CodegenHelperMapping {
    reference: MirHelperReference,
    symbol: Option<CodegenSymbolKey>,
    execution_requirements: Option<&'static [bray_runtime_interface::ExecutionLaneRequirement]>,
    cancellation_free: bool,
    hidden: bool,
}

impl CodegenHelperMapping {
    /// Creates one symbol-backed helper realization.
    pub const fn new(reference: MirHelperReference, symbol: CodegenSymbolKey) -> Self {
        Self {
            reference,
            symbol: Some(symbol),
            execution_requirements: None,
            cancellation_free: false,
            hidden: false,
        }
    }

    /// Creates the destruction or the storage release that a box of a trait view selects at run time from what it keeps
    /// about its value.
    pub const fn hidden(reference: MirHelperReference) -> Self {
        Self {
            reference,
            symbol: None,
            execution_requirements: None,
            cancellation_free: false,
            hidden: true,
        }
    }

    /// Creates one helper realization performed directly by the selected backend.
    pub const fn lowered(reference: MirHelperReference) -> Self {
        Self {
            reference,
            symbol: None,
            execution_requirements: Some(&[]),
            cancellation_free: false,
            hidden: false,
        }
    }

    /// Returns whether a box of a trait view selects the helper at run time.
    pub const fn is_hidden(&self) -> bool {
        self.hidden
    }

    /// Returns whether the operation that names the helper runs nothing, because its type has nothing to clean up.
    pub const fn runs_nothing(&self) -> bool {
        self.symbol.is_none() && !self.hidden
    }

    /// Publishes requirements established by the concrete lifecycle analysis.
    pub const fn with_execution_requirements(
        mut self,
        requirements: Option<&'static [bray_runtime_interface::ExecutionLaneRequirement]>,
    ) -> Self {
        self.execution_requirements = requirements;

        self
    }

    /// Publishes that the selected helper can never enter current-run cancellation.
    pub const fn with_cancellation_free(mut self, cancellation_free: bool) -> Self {
        self.cancellation_free = cancellation_free;

        self
    }

    /// Returns whether the concrete lifecycle analysis proved the helper cannot enter
    /// current-run cancellation, so a cleanup shield around it is unobservable.
    pub const fn cancellation_free(&self) -> bool {
        self.cancellation_free
    }

    /// Returns checked requirements, distinguishing absent analysis from no effects.
    pub const fn execution_requirements(&self) -> Option<&'static [bray_runtime_interface::ExecutionLaneRequirement]> {
        self.execution_requirements
    }

    /// Returns the semantic helper role retained by MIR.
    pub const fn reference(&self) -> &MirHelperReference {
        &self.reference
    }

    /// Returns the selected binary symbol when the helper requires one.
    pub const fn symbol(&self) -> Option<&CodegenSymbolKey> {
        self.symbol.as_ref()
    }
}
