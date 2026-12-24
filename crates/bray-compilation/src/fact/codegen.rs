use std::hash::{Hash, Hasher};

use bray_codegen::{
    BackendArtifactRequest, BackendCapabilityRevision, BackendIdentity, CodegenInstanceKey, CodegenMappings,
    CodegenOptions, CodegenTarget, CodegenUnitKey,
};
use bray_ir::MirUnitId;
use bray_symbols::ProductKind;

/// Complete identity of one independently requested code generation contribution.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) struct CodegenArtifactQueryKey {
    unit: CodegenUnitKey,
    mappings: CodegenMappings,
    target: CodegenTarget,
    backend: BackendIdentity,
    capability_revision: BackendCapabilityRevision,
    product: ProductKind,
    options: CodegenOptions,
    artifacts: BackendArtifactRequest,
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
        product: ProductKind,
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

    pub(crate) const fn product(&self) -> ProductKind {
        self.product
    }

    pub(crate) const fn options(&self) -> CodegenOptions {
        self.options
    }

    pub(crate) const fn artifacts(&self) -> &BackendArtifactRequest {
        &self.artifacts
    }
}

/// One concrete body under the exact effective pass policy and raw template content.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(crate) struct OptimizedMirQueryKey {
    instance: CodegenInstanceKey,
    unit: MirUnitId,
    options: CodegenOptions,
    raw_content: [u8; 32],
}

impl OptimizedMirQueryKey {
    pub(crate) fn new(
        instance: CodegenInstanceKey,
        unit: MirUnitId,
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
