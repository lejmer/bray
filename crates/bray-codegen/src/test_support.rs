use std::num::{NonZeroU16, NonZeroU32, NonZeroU64};

use bray_base::Cancellation;
use bray_ir::MirTargetContract;
use bray_runtime_interface::{BinarySymbolName, EXECUTION_ABI_VERSION, PanicAbiIdentity};
use bray_symbols::{CallableAbi, PackageIdentity};
use bray_target::test_support::test_target_profile;
use bray_target::{
    CodeModel, NativeTarget, RelocationModel, TargetLayoutContract, TargetProfile,
    TargetValueLayout,
};
use bray_testing::{test_mir_type, test_mir_unit_for_target};

use crate::mapping::demanded_debug_sources;
use crate::{
    ArtifactContent, BackendArtifactContribution, BackendArtifactId, BackendArtifactKind,
    BackendArtifactRequest, BackendArtifactRequestEntry, BackendArtifactRequirement,
    BackendCapabilities, BackendCapabilityRevision, BackendIdentity,
    BackendOptimizationCapabilities, BackendOutputCapabilities, BackendRuntimeCapabilities,
    BackendSerializationOptions, BackendTargetCapabilities, BackendTargetConfiguration,
    CallableAbiMapping, CodegenCallableSignature, CodegenDebugLocation,
    CodegenDefinitionVisibility, CodegenLinkage, CodegenMappings, CodegenOptions,
    CodegenPartitionCompatibility, CodegenPartitionPolicy, CodegenRequest, CodegenResultMapping,
    CodegenSourceFile, CodegenSymbolKey, CodegenSymbolMapping, CodegenTarget, CodegenTypeKind,
    CodegenTypeMapping, CodegenUnit, CodegenUnitKey, DebugInformationMode,
    DebugInformationOutputMode, LinkableArtifactKind, LinkableArtifactRequirement,
    OptimizationLevel, ReproducibilityLevel, SizePreference, TargetAbi, TargetAddressSpace,
    TargetAddressSpaceKind, TargetCallingConvention, TargetCompatibility, TargetContract,
    TargetDataLayout, TargetMachineSelection, TargetScalarKind, TargetScalarLayout,
    TargetSymbolConvention,
};

/// Complete validated code generation request fixture.
pub struct CodegenRequestFixture {
    unit: CodegenUnit,
    backend: BackendIdentity,
    capability_revision: BackendCapabilityRevision,
    target: CodegenTarget,
    mappings: CodegenMappings,
    options: CodegenOptions,
    artifacts: BackendArtifactRequest,
    required_artifact: BackendArtifactId,
    optional_artifact: BackendArtifactId,
    cancellation: NeverCancelled,
}

impl CodegenRequestFixture {
    /// Returns a request borrowing this fixture's immutable inputs.
    pub fn request(&self) -> CodegenRequest<'_> {
        self.request_with_cancellation(&self.cancellation)
    }

    /// Returns a request using a caller-provided cancellation observer.
    pub fn request_with_cancellation<'request>(
        &'request self,
        cancellation: &'request dyn Cancellation,
    ) -> CodegenRequest<'request> {
        CodegenRequest::new(
            &self.unit,
            &self.backend,
            self.capability_revision,
            bray_symbols::ProductKind::Executable,
            &self.target,
            &self.mappings,
            &self.options,
            &self.artifacts,
            cancellation,
        )
    }

    /// Returns the fixture's required artifact identity.
    pub const fn required_artifact(&self) -> &BackendArtifactId {
        &self.required_artifact
    }

    /// Returns the fixture's optional artifact identity.
    pub const fn optional_artifact(&self) -> &BackendArtifactId {
        &self.optional_artifact
    }

    /// Returns the fixture with the requested runtime observation mode.
    pub fn with_runtime_observations(mut self, mode: crate::RuntimeObservationMode) -> Self {
        self.options = CodegenOptions::new(
            self.options.optimization(),
            self.options.size_preference(),
            self.options.debug_information(),
            self.options.reproducibility(),
            mode,
        );

        self
    }

    /// Returns the fixture with the selected optimization level.
    pub fn with_optimization(mut self, optimization: OptimizationLevel) -> Self {
        self.options = CodegenOptions::new(
            optimization,
            self.options.size_preference(),
            self.options.debug_information(),
            self.options.reproducibility(),
            self.options.runtime_observations(),
        );

        self
    }

    /// Returns the fixture with optional inspection contributions beside its requested objects.
    pub fn with_inspections(mut self, kinds: &[BackendArtifactKind]) -> Self {
        let entries = self
            .artifacts
            .entries()
            .iter()
            .cloned()
            .chain(kinds.iter().map(|&kind| {
                BackendArtifactRequestEntry::new(
                    BackendArtifactId::new(self.unit.key().clone(), kind, 0),
                    BackendArtifactRequirement::Optional,
                )
            }))
            .collect::<Vec<_>>();

        self.artifacts = BackendArtifactRequest::new(
            self.unit.key().clone(),
            entries,
            self.artifacts.debug_information(),
            self.artifacts.linkable_artifact(),
            self.artifacts.serialization(),
        );

        self
    }

    /// Returns the fixture with one required and one optional summarized bitcode contribution.
    pub fn with_thin_lto_bitcode(mut self) -> Self {
        self.required_artifact = BackendArtifactId::new(
            self.unit.key().clone(),
            BackendArtifactKind::BackendBitcode,
            0,
        );

        self.optional_artifact = BackendArtifactId::new(
            self.unit.key().clone(),
            BackendArtifactKind::BackendBitcode,
            1,
        );

        let entries = [
            BackendArtifactRequestEntry::new(
                self.required_artifact.clone(),
                BackendArtifactRequirement::Required,
            ),
            BackendArtifactRequestEntry::new(
                self.optional_artifact.clone(),
                BackendArtifactRequirement::Optional,
            ),
        ];

        let serialization =
            BackendSerializationOptions::new(crate::AssemblySyntaxKind::TargetDefault)
                .with_bitcode_semantics(crate::BackendBitcodeSemantics::ThinLto);

        self.artifacts = BackendArtifactRequest::new(
            self.unit.key().clone(),
            entries,
            DebugInformationOutputMode::Omit,
            Some(LinkableArtifactRequirement::new(
                LinkableArtifactKind::BackendBitcode,
                BackendArtifactRequirement::Required,
            )),
            serialization,
        );

        self
    }
}

/// Creates a complete validated code generation request fixture.
pub fn codegen_request() -> CodegenRequestFixture {
    codegen_request_for_backend(backend_identity())
}

/// Creates a complete request fixture for the supplied backend identity.
pub fn codegen_request_for_backend(backend: BackendIdentity) -> CodegenRequestFixture {
    codegen_request_for_seed_and_backend(1, backend)
}

/// Creates a complete request fixture for one unit seed and backend identity.
pub fn codegen_request_for_seed_and_backend(
    seed: u8,
    backend: BackendIdentity,
) -> CodegenRequestFixture {
    let target = codegen_target();

    codegen_request_for_seed_target_and_backend(seed, target, backend)
}

/// Creates a complete request fixture for one native target and backend.
pub fn codegen_request_for_target_and_backend(
    target: NativeTarget,
    backend: BackendIdentity,
) -> CodegenRequestFixture {
    codegen_request_for_seed_target_and_backend(1, CodegenTarget::for_native(target), backend)
}

fn codegen_request_for_seed_target_and_backend(
    seed: u8,
    target: CodegenTarget,
    backend: BackendIdentity,
) -> CodegenRequestFixture {
    let unit = codegen_unit(seed, &target);
    let mappings = codegen_mappings(&unit, &target);

    codegen_request_for_unit(unit, target, mappings, backend)
}

/// Creates a complete request fixture from caller-supplied validated generation inputs.
pub fn codegen_request_for_unit(
    unit: CodegenUnit,
    target: CodegenTarget,
    mappings: CodegenMappings,
    backend: BackendIdentity,
) -> CodegenRequestFixture {
    codegen_request_for_unit_with_debug_information(
        unit,
        target,
        mappings,
        backend,
        DebugInformationMode::None,
    )
}

/// Creates a complete generation fixture with explicit source debug information.
pub fn codegen_request_for_unit_with_debug_information(
    unit: CodegenUnit,
    target: CodegenTarget,
    mappings: CodegenMappings,
    backend: BackendIdentity,
    debug_information: DebugInformationMode,
) -> CodegenRequestFixture {
    let required_artifact = BackendArtifactId::new(
        unit.key().clone(),
        BackendArtifactKind::RelocatableObject,
        0,
    );

    let optional_artifact = BackendArtifactId::new(
        unit.key().clone(),
        BackendArtifactKind::RelocatableObject,
        1,
    );

    let entries = [
        BackendArtifactRequestEntry::new(
            required_artifact.clone(),
            BackendArtifactRequirement::Required,
        ),
        BackendArtifactRequestEntry::new(
            optional_artifact.clone(),
            BackendArtifactRequirement::Optional,
        ),
    ];

    let serialization = BackendSerializationOptions::new(crate::AssemblySyntaxKind::TargetDefault);

    let artifacts = BackendArtifactRequest::new(
        unit.key().clone(),
        entries,
        match debug_information {
            DebugInformationMode::None => DebugInformationOutputMode::Omit,
            DebugInformationMode::LineTables | DebugInformationMode::Full => {
                DebugInformationOutputMode::Embedded
            }
        },
        Some(LinkableArtifactRequirement::new(
            LinkableArtifactKind::RelocatableObject,
            BackendArtifactRequirement::Required,
        )),
        serialization,
    );

    CodegenRequestFixture {
        unit,
        backend,
        capability_revision: BackendCapabilityRevision::try_new(1)
            .unwrap_or_else(|| panic!("test capability revision must be valid")),
        target,
        mappings,
        options: CodegenOptions::new(
            OptimizationLevel::None,
            SizePreference::None,
            debug_information,
            crate::ReproducibilityLevel::ByteForByte,
            crate::RuntimeObservationMode::None,
        ),
        artifacts,
        required_artifact,
        optional_artifact,
        cancellation: NeverCancelled,
    }
}

fn codegen_mappings(unit: &CodegenUnit, target: &CodegenTarget) -> CodegenMappings {
    let mut types = unit
        .instances()
        .iter()
        .flat_map(|instance| instance.mir().referenced_types())
        .collect::<std::collections::BTreeSet<_>>();

    let alignment = NonZeroU64::new(4).unwrap_or(NonZeroU64::MIN);
    let width = NonZeroU16::new(32).unwrap_or(NonZeroU16::MIN);

    let has_mir_types = !types.is_empty();
    let result = types.first().copied().unwrap_or_else(test_mir_type);

    let signature_result = if has_mir_types {
        CodegenResultMapping::direct(result, None, [])
    } else {
        CodegenResultMapping::Void
    };

    types.insert(result);

    let types = types.into_iter().map(|ty| {
        if has_mir_types {
            CodegenTypeMapping::new(
                ty,
                TargetValueLayout::new(4, alignment, TargetLayoutContract::Default),
                CodegenTypeKind::SignedInteger(width),
            )
        } else {
            CodegenTypeMapping::new(
                ty,
                TargetValueLayout::new(0, NonZeroU64::MIN, TargetLayoutContract::Default),
                CodegenTypeKind::Unit,
            )
        }
    });

    let symbols = unit
        .instances()
        .iter()
        .map(|instance| {
            (
                CodegenSymbolKey::Instance(instance.key().clone()),
                CodegenLinkage::Internal,
            )
        })
        .chain(unit.external_instances().iter().map(|instance| {
            (
                CodegenSymbolKey::Instance(instance.clone()),
                CodegenLinkage::Import,
            )
        }))
        .enumerate()
        .map(|(ordinal, (key, linkage))| {
            instance_symbol(key, linkage, ordinal, signature_result.clone())
        });

    let Some(file) = CodegenSourceFile::try_new("test.bray") else {
        panic!("test source file must be valid");
    };

    let one = NonZeroU32::MIN;

    let debug_locations = demanded_debug_sources(unit)
        .into_iter()
        .map(|anchor| CodegenDebugLocation::new(anchor, file.clone(), one, one));

    CodegenMappings::new(
        unit,
        target,
        types,
        [],
        symbols,
        [],
        [],
        [],
        [],
        [],
        [],
        [],
        debug_locations,
    )
}

fn instance_symbol(
    key: CodegenSymbolKey,
    linkage: CodegenLinkage,
    ordinal: usize,
    result: CodegenResultMapping,
) -> CodegenSymbolMapping {
    let Some(name) = BinarySymbolName::try_new(format!("bray_test_{ordinal}")) else {
        panic!("test binary symbol name must be valid");
    };

    CodegenSymbolMapping::new(
        key,
        name,
        linkage,
        CodegenCallableSignature::new([], result, CallableAbi::Bray, false),
    )
}

struct NeverCancelled;

impl Cancellation for NeverCancelled {
    fn is_cancelled(&self) -> bool {
        false
    }
}

/// Creates a deterministic test code generation unit identity.
pub fn codegen_unit_key(seed: u8) -> CodegenUnitKey {
    codegen_unit(seed, &codegen_target()).key().clone()
}

/// Creates non-empty in-memory test artifact content.
pub fn artifact_content() -> ArtifactContent {
    let Ok(content) = ArtifactContent::try_memory([1_u8, 2, 3].as_slice()) else {
        panic!("test artifact content must be valid");
    };

    content
}

/// Creates a contribution for one logical backend artifact.
pub fn contribution(id: BackendArtifactId) -> BackendArtifactContribution {
    BackendArtifactContribution::new(id, artifact_content(), None)
}

fn codegen_unit(seed: u8, target: &CodegenTarget) -> CodegenUnit {
    let mir_target = MirTargetContract::new(target.profile().clone(), EXECUTION_ABI_VERSION);

    let Ok(unit) = CodegenUnit::try_new(
        CodegenPartitionPolicy::NATIVE_BALANCED,
        codegen_partition_compatibility(),
        [test_mir_unit_for_target(u32::from(seed), mir_target)],
        bray_testing::test_mir_content_identity,
    ) else {
        panic!("test codegen unit must be valid");
    };

    unit
}

/// Creates the ordinary compatibility identity used by code generation fixtures.
pub fn codegen_partition_compatibility() -> CodegenPartitionCompatibility {
    let package = PackageIdentity::try_new("test.package")
        .unwrap_or_else(|| panic!("test package identity must be valid"));

    CodegenPartitionCompatibility::new(
        package,
        [0; 32],
        CodegenLinkage::Internal,
        CodegenDefinitionVisibility::Product,
    )
}

/// Creates complete capabilities for test code generation targets and requests.
pub fn codegen_backend_capabilities() -> BackendCapabilities {
    let target = codegen_target();

    let revision = BackendCapabilityRevision::try_new(1)
        .unwrap_or_else(|| panic!("test capability revision must be valid"));

    BackendCapabilities::new(
        revision,
        [
            bray_symbols::ProductKind::Executable,
            bray_symbols::ProductKind::Library,
            bray_symbols::ProductKind::Test,
        ],
        BackendTargetCapabilities::new([BackendTargetConfiguration::new(
            target.machine().clone(),
            target.relocation_model(),
            target.code_model(),
        )]),
        BackendRuntimeCapabilities::new([EXECUTION_ABI_VERSION], true, true),
        BackendOptimizationCapabilities::new(
            [
                OptimizationLevel::None,
                OptimizationLevel::Basic,
                OptimizationLevel::Full,
            ],
            [
                SizePreference::None,
                SizePreference::Size,
                SizePreference::MinimumSize,
            ],
        ),
        BackendOutputCapabilities::new(
            [
                BackendArtifactKind::RelocatableObject,
                BackendArtifactKind::Assembly,
                BackendArtifactKind::BackendIr,
                BackendArtifactKind::BackendBitcode,
                BackendArtifactKind::ExecutableModule,
                BackendArtifactKind::DebugCompanion,
            ],
            [
                DebugInformationMode::None,
                DebugInformationMode::LineTables,
                DebugInformationMode::Full,
            ],
            [
                DebugInformationOutputMode::Omit,
                DebugInformationOutputMode::Embedded,
                DebugInformationOutputMode::Separate,
            ],
            [
                crate::AssemblySyntaxKind::TargetDefault,
                crate::AssemblySyntaxKind::Intel,
                crate::AssemblySyntaxKind::Att,
            ],
            [
                crate::BackendBitcodeSemantics::Plain,
                crate::BackendBitcodeSemantics::ThinLto,
            ],
        ),
        ReproducibilityLevel::ByteForByte,
    )
}

fn backend_identity() -> BackendIdentity {
    let Some(identity) = BackendIdentity::try_new("llvm", "bray-1", "llvm-22") else {
        panic!("test backend identity must be valid");
    };

    identity
}

/// Creates a validated x86-64 ELF code generation target.
pub fn codegen_target() -> CodegenTarget {
    codegen_target_with_profile(test_target_profile(), "x86_64-unknown-linux-gnu")
}

/// Creates a test code generation target from the supplied profile and triple.
pub fn codegen_target_with_profile(profile: TargetProfile, triple: &str) -> CodegenTarget {
    let contract = target_contract();

    let Ok(selection) = TargetMachineSelection::try_new(
        RelocationModel::PositionIndependent,
        CodeModel::Small,
        "x86-64-v3",
        ["avx", "sse4.2"],
    ) else {
        panic!("test target machine selection must be valid");
    };

    let Ok(target) = CodegenTarget::try_new(profile, triple, contract, selection) else {
        panic!("test target must be valid");
    };

    target
}

fn target_contract() -> TargetContract {
    let Some(panic_abi) = PanicAbiIdentity::try_new("bray.panic.test") else {
        panic!("test panic ABI identity must be valid");
    };

    TargetContract::new(
        target_data_layout(),
        target_abi(),
        panic_abi,
        target_symbols(),
        target_compatibility(),
    )
}

fn target_data_layout() -> TargetDataLayout {
    let byte = NonZeroU16::new(1).unwrap_or(NonZeroU16::MIN);
    let four_bytes = NonZeroU16::new(4).unwrap_or(NonZeroU16::MIN);
    let aggregate_alignment = NonZeroU32::new(8).unwrap_or(NonZeroU32::MIN);
    let integer_width = NonZeroU16::new(32).unwrap_or(NonZeroU16::MIN);

    let scalar_inputs = [
        (TargetScalarKind::Boolean, byte, byte),
        (
            TargetScalarKind::Integer(integer_width),
            four_bytes,
            four_bytes,
        ),
    ];

    let scalars = scalar_inputs.into_iter().map(|(kind, size, alignment)| {
        let Ok(layout) = TargetScalarLayout::try_new(kind, size, alignment) else {
            panic!("test scalar layout must be valid");
        };

        layout
    });

    let address_spaces = [
        TargetAddressSpace::new(TargetAddressSpaceKind::Default, 0),
        TargetAddressSpace::new(TargetAddressSpaceKind::Function, 0),
        TargetAddressSpace::new(TargetAddressSpaceKind::Device, 5),
    ];

    let Ok(layout) = TargetDataLayout::try_new(scalars, aggregate_alignment, address_spaces) else {
        panic!("test target data layout must be valid");
    };

    layout
}

fn target_abi() -> TargetAbi {
    let conventions = [
        (CallableAbi::Bray, "bray-x86_64"),
        (CallableAbi::C, "sysv64"),
        (CallableAbi::System, "sysv64"),
    ];

    let mappings = conventions.into_iter().map(|(abi, name)| {
        let Some(convention) = TargetCallingConvention::try_new(name) else {
            panic!("test calling convention must be valid");
        };

        CallableAbiMapping::new(abi, convention)
    });

    let Ok(abi) = TargetAbi::try_new(mappings) else {
        panic!("test target ABI must be valid");
    };

    abi
}

fn target_symbols() -> TargetSymbolConvention {
    let Ok(symbols) = TargetSymbolConvention::try_new(
        "",
        ".Lbray.",
        [
            CodegenLinkage::Private,
            CodegenLinkage::Internal,
            CodegenLinkage::External,
            CodegenLinkage::Weak,
            CodegenLinkage::Fallback,
            CodegenLinkage::LinkOnce,
            CodegenLinkage::Common,
            CodegenLinkage::Import,
            CodegenLinkage::Export,
        ],
    ) else {
        panic!("test target symbol convention must be valid");
    };

    symbols
}

fn target_compatibility() -> TargetCompatibility {
    let Some(compatibility) = TargetCompatibility::try_new("bray-target-v1", 1, ["elf"]) else {
        panic!("test target compatibility must be valid");
    };

    compatibility
}
