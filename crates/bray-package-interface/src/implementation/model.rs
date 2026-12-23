use std::sync::Arc;

use bray_runtime_interface::ExecutionLaneRequirement;
use bray_symbols::{
    ForeignCallableDirection, InterfaceSymbolId, NativeLinkRequirement, NativeSymbolContract, StaticStorageDuration,
};

use crate::{InterfaceCheckedTemplate, InterfaceValidationError};

/// Tells the code apart that constant evaluation can run in one declaration.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum InterfaceConstantCode {
    /// The body of the declaration, which is a callable.
    #[default]
    Body,
    /// A lambda expression or a constant expression in the declaration, by its number there.
    Nested(u32),
    /// A condition that a lambda expression requires from its callers.
    NestedRequirement {
        /// The number of the lambda expression in the declaration.
        code: u32,
        /// The position among the conditions of the lambda expression.
        index: u32,
    },
}

/// One checked const-callable body, or a requirement of one, addressed by its public interface identity.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct InterfaceConstantCallableBody {
    owner: InterfaceSymbolId,
    code: InterfaceConstantCode,
    template: InterfaceCheckedTemplate,
}

impl InterfaceConstantCallableBody {
    /// Creates one source-independent payload for some constant code of a declaration.
    pub const fn new(
        owner: InterfaceSymbolId,
        code: InterfaceConstantCode,
        template: InterfaceCheckedTemplate,
    ) -> Self {
        Self { owner, code, template }
    }

    /// Returns the declaration that contains this code.
    pub const fn owner(&self) -> InterfaceSymbolId {
        self.owner
    }

    /// Returns which code of the declaration this is.
    pub const fn code(&self) -> InterfaceConstantCode {
        self.code
    }

    /// Returns the checked body template.
    pub const fn template(&self) -> &InterfaceCheckedTemplate {
        &self.template
    }
}

/// One source-independent executable body addressed by interface identity.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct InterfaceExecutableTemplate {
    owner: InterfaceSymbolId,
    identity: bray_ir::MirExecutableTemplateId,
    family_size: u32,
    platform_service: Option<bray_runtime_interface::PlatformServiceRole>,
    payload: Arc<[u8]>,
}

impl InterfaceExecutableTemplate {
    /// Creates one encoded executable template for a declaration.
    pub fn new(
        owner: InterfaceSymbolId,
        identity: bray_ir::MirExecutableTemplateId,
        family_size: u32,
        payload: impl Into<Arc<[u8]>>,
    ) -> Option<Self> {
        let payload = payload.into();

        (!payload.is_empty() && family_size > 0).then_some(Self {
            owner,
            identity,
            family_size,
            platform_service: None,
            payload,
        })
    }

    /// Returns a template associated with one private platform-service implementation.
    pub const fn with_platform_service(mut self, role: Option<bray_runtime_interface::PlatformServiceRole>) -> Self {
        self.platform_service = role;

        self
    }

    /// Returns the declaration that owns this template.
    pub const fn owner(&self) -> InterfaceSymbolId {
        self.owner
    }

    /// Returns the declaration-local executable-template identity.
    pub const fn identity(&self) -> bray_ir::MirExecutableTemplateId {
        self.identity
    }

    /// Returns the number of independently addressable templates in this declaration's family.
    pub const fn family_size(&self) -> u32 {
        self.family_size
    }

    /// Returns the private platform-service role implemented by this template.
    pub const fn platform_service(&self) -> Option<bray_runtime_interface::PlatformServiceRole> {
        self.platform_service
    }

    /// Returns the canonical source-independent executable payload.
    pub fn payload(&self) -> &[u8] {
        &self.payload
    }
}

/// One native symbol boundary retained by an executable package implementation.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct InterfaceNativeBoundary {
    owner: InterfaceSymbolId,
    direction: ForeignCallableDirection,
    kind: InterfaceNativeBoundaryKind,
    symbol: NativeSymbolContract,
    links: Arc<[NativeLinkRequirement]>,
}

/// The declaration category represented by one native boundary.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum InterfaceNativeBoundaryKind {
    /// A native callable declaration.
    Callable,
    /// A native data declaration with its storage owner domain and mutation contract.
    Static {
        /// Product-wide or exact-thread storage.
        duration: StaticStorageDuration,
        /// Whether the native contract permits mutation.
        mutable: bool,
    },
}

impl InterfaceNativeBoundary {
    /// Creates the native boundary of one interface declaration.
    pub fn new(
        owner: InterfaceSymbolId,
        direction: ForeignCallableDirection,
        kind: InterfaceNativeBoundaryKind,
        symbol: NativeSymbolContract,
    ) -> Self {
        Self {
            owner,
            direction,
            kind,
            symbol,
            links: Arc::from([]),
        }
    }

    /// Retains the foreign declaration's native libraries in source order.
    pub fn with_links(mut self, links: impl IntoIterator<Item = NativeLinkRequirement>) -> Self {
        self.links = links.into_iter().collect::<Vec<_>>().into();

        self
    }

    /// Returns the libraries required when this declaration is imported through MIR.
    pub fn links(&self) -> &[NativeLinkRequirement] {
        &self.links
    }

    /// Returns the declaration that owns this boundary.
    pub const fn owner(&self) -> InterfaceSymbolId {
        self.owner
    }

    /// Returns whether the native symbol enters or leaves the package implementation.
    pub const fn direction(&self) -> ForeignCallableDirection {
        self.direction
    }

    /// Returns whether this boundary provides callable or data storage.
    pub const fn kind(&self) -> InterfaceNativeBoundaryKind {
        self.kind
    }

    /// Returns the exact native symbol spelling.
    pub const fn symbol(&self) -> &NativeSymbolContract {
        &self.symbol
    }
}

/// One source specialization bound to a native unit, symbol, and producer policy.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct InterfaceNativeBinding {
    owner: InterfaceSymbolId,
    key: super::PackageImplementationSpecializationKey,
    producer_options: bray_codegen::CodegenOptions,
    unit: [u8; 32],
    symbol: bray_base::NonEmptySharedStr,
    lane_requirements: &'static [ExecutionLaneRequirement],
}

impl InterfaceNativeBinding {
    /// Creates a binding for one interface declaration and complete specialization key.
    pub fn new(
        owner: InterfaceSymbolId,
        key: super::PackageImplementationSpecializationKey,
        producer_options: bray_codegen::CodegenOptions,
        unit: [u8; 32],
        symbol: bray_base::NonEmptySharedStr,
    ) -> Self {
        Self {
            owner,
            key,
            producer_options,
            unit,
            symbol,
            lane_requirements: &[],
        }
    }

    /// Records the execution lanes that this callable's reachable code can require.
    pub fn with_lane_requirements(mut self, lanes: impl IntoIterator<Item = ExecutionLaneRequirement>) -> Self {
        self.lane_requirements = ExecutionLaneRequirement::set(lanes);

        self
    }

    /// Returns the execution lanes that this callable's reachable code can require, in
    /// canonical order.
    pub const fn lane_requirements(&self) -> &'static [ExecutionLaneRequirement] {
        self.lane_requirements
    }

    /// Returns the owning interface declaration.
    pub const fn owner(&self) -> InterfaceSymbolId {
        self.owner
    }

    /// Returns the complete semantic and target specialization identity.
    pub const fn key(&self) -> &super::PackageImplementationSpecializationKey {
        &self.key
    }

    /// Returns the exact code generation policy used to produce this native definition.
    pub const fn producer_options(&self) -> bray_codegen::CodegenOptions {
        self.producer_options
    }

    /// Returns the native unit content identity.
    pub const fn unit(&self) -> [u8; 32] {
        self.unit
    }

    /// Returns the exact target symbol spelling.
    pub fn symbol(&self) -> &str {
        self.symbol.as_str()
    }
}

/// Failure while assembling a package implementation artifact.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PackageImplementationArtifactBuildError {
    /// Two payloads claim the same callable identity.
    DuplicateCallableBody(InterfaceSymbolId),
    /// Two executable templates claim the same declaration identity.
    DuplicateExecutableTemplate(InterfaceSymbolId),
    /// Executable templates contain invalid family membership or role metadata.
    InvalidExecutableTemplateFamily(InterfaceSymbolId),
    /// Two native boundaries claim the same declaration identity.
    DuplicateNativeBoundary(InterfaceSymbolId),
    /// Two pre-specialized MIR payloads claim the same complete specialization identity.
    DuplicateSpecialization,
    /// Two native bindings claim the same owner and specialization.
    DuplicateNativeBinding(InterfaceSymbolId),
    /// Native binding identity differs from this implementation or names a missing unit.
    InvalidNativeBinding(InterfaceSymbolId),
    /// A pre-specialized payload does not belong to this bundle configuration and dependency graph.
    SpecializationIdentityMismatch,
    /// An executable template owner is missing or cannot own executable code.
    InvalidExecutableOwner(InterfaceSymbolId),
    /// A native boundary owner is missing or is not a function.
    InvalidNativeBoundaryOwner(InterfaceSymbolId),
    /// A payload owner is missing, is not callable, or disagrees with the body category, for the given cause.
    InvalidCallableOwner(InterfaceSymbolId, crate::InterfaceMalformedCause),
    /// A checked body does not form a valid source-independent template graph.
    InvalidBody(InterfaceValidationError),
    /// The encoded artifact does not form a canonical demand-addressable container.
    InvalidArtifact(InterfaceValidationError),
}
