use std::collections::BTreeSet;

use bray_bound_tree::CheckedTemplateKind;
use bray_ir::MirExecutableTemplateId;
use bray_symbols::InterfaceSymbolId;

use crate::implementation::{
    CURRENT_MIR_SCHEMA_REVISION, CURRENT_TEMPLATE_SCHEMA_REVISION, InterfaceConstantCallableBody,
    InterfaceConstantCode, InterfaceExecutableTemplate, InterfaceNativeBinding, InterfaceNativeBoundary,
    InterfaceNativeBoundaryKind, InterfacePreSpecializedMir, PackageImplementationArtifactBuildError,
    PackageImplementationConfiguration, PackageImplementationIdentity, invalid_executable_template_family,
};
use crate::{
    InterfaceArtifact, InterfaceCheckedTemplate, InterfaceSemantics, InterfaceValidationLimits,
    InterfaceValidationPolicy, PackageInterfaceExportBundle, PackageInterfaceSurface, ValidatedPackageInterface,
};

use super::PackageImplementationArtifact;
use super::encoding::{encode_artifact, encode_with_native_variants};

impl PackageImplementationArtifact {
    /// Adds native object or bitcode routes to an existing package implementation container.
    pub fn try_with_native_variants(
        &self,
        indexes: &[(bray_native_artifact::NativeUnitKind, &[u8])],
        units: &[([u8; 32], std::sync::Arc<[u8]>)],
    ) -> Result<Self, PackageImplementationArtifactBuildError> {
        let bytes = encode_with_native_variants(self.identity.language_revision(), self, indexes, units)?;

        Self::try_from_bytes(bytes, self.limits).map_err(PackageImplementationArtifactBuildError::InvalidArtifact)
    }

    /// Encodes another native representation under the same package identity.
    pub fn try_native_only_artifact(
        &self,
        indexes: &[(bray_native_artifact::NativeUnitKind, &[u8])],
        units: &[([u8; 32], std::sync::Arc<[u8]>)],
    ) -> Result<Self, PackageImplementationArtifactBuildError> {
        let base = encode_artifact(&self.identity, &[], &[], &[], &[], None, &[], &[])?;

        let base = Self::try_from_bytes(base, self.limits)
            .map_err(PackageImplementationArtifactBuildError::InvalidArtifact)?;

        base.try_with_native_variants(indexes, units)
    }

    /// Encodes the implementation payloads associated with one interface export.
    pub fn try_from_export_bundle(
        interface: &InterfaceArtifact,
        bundle: &PackageInterfaceExportBundle,
        limits: InterfaceValidationLimits,
    ) -> Result<Self, PackageImplementationArtifactBuildError> {
        let validated = ValidatedPackageInterface::try_new(
            interface.shared_bytes(),
            InterfaceValidationPolicy::new(bundle.language_revision()).with_limits(limits),
        )
        .map_err(PackageImplementationArtifactBuildError::InvalidArtifact)?;

        Self::try_new(
            &validated,
            bundle.surface(),
            bundle.semantics(),
            bundle.implementation_configuration().clone(),
            bundle.constant_callable_bodies().iter().cloned(),
            bundle.executable_templates().iter().cloned(),
            bundle.native_boundaries().iter().cloned(),
            [],
            limits,
        )
    }

    /// Encodes semantic and native payloads in one atomic implementation artifact.
    pub fn try_from_export_bundle_with_native(
        interface: &InterfaceArtifact,
        bundle: &PackageInterfaceExportBundle,
        native_index: &[u8],
        native_units: &[([u8; 32], std::sync::Arc<[u8]>)],
        native_bindings: &[InterfaceNativeBinding],
        limits: InterfaceValidationLimits,
    ) -> Result<Self, PackageImplementationArtifactBuildError> {
        let validated = ValidatedPackageInterface::try_new(
            interface.shared_bytes(),
            InterfaceValidationPolicy::new(bundle.language_revision()).with_limits(limits),
        )
        .map_err(PackageImplementationArtifactBuildError::InvalidArtifact)?;

        Self::try_new_internal(
            &validated,
            bundle.surface(),
            bundle.semantics(),
            bundle.implementation_configuration().clone(),
            bundle.constant_callable_bodies().iter().cloned(),
            bundle.executable_templates().iter().cloned(),
            bundle.native_boundaries().iter().cloned(),
            [],
            Some(native_index),
            native_units,
            native_bindings,
            limits,
        )
    }

    /// Validates and encodes implementation payloads for one exact package interface.
    #[expect(
        clippy::too_many_arguments,
        reason = "implementation artifacts join their semantic interface and distinct checked payload families under validation limits"
    )]
    pub fn try_new(
        interface: &ValidatedPackageInterface,
        surface: &PackageInterfaceSurface,
        semantics: &InterfaceSemantics,
        configuration: PackageImplementationConfiguration,
        constant_callable_bodies: impl IntoIterator<Item = InterfaceConstantCallableBody>,
        executable_templates: impl IntoIterator<Item = InterfaceExecutableTemplate>,
        native_boundaries: impl IntoIterator<Item = InterfaceNativeBoundary>,
        pre_specialized_mir: impl IntoIterator<Item = InterfacePreSpecializedMir>,
        limits: InterfaceValidationLimits,
    ) -> Result<Self, PackageImplementationArtifactBuildError> {
        Self::try_new_internal(
            interface,
            surface,
            semantics,
            configuration,
            constant_callable_bodies,
            executable_templates,
            native_boundaries,
            pre_specialized_mir,
            None,
            &[],
            &[],
            limits,
        )
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "artifact encoding retains each independently validated payload family"
    )]
    fn try_new_internal(
        interface: &ValidatedPackageInterface,
        surface: &PackageInterfaceSurface,
        semantics: &InterfaceSemantics,
        configuration: PackageImplementationConfiguration,
        constant_callable_bodies: impl IntoIterator<Item = InterfaceConstantCallableBody>,
        executable_templates: impl IntoIterator<Item = InterfaceExecutableTemplate>,
        native_boundaries: impl IntoIterator<Item = InterfaceNativeBoundary>,
        pre_specialized_mir: impl IntoIterator<Item = InterfacePreSpecializedMir>,
        native_index: Option<&[u8]>,
        native_units: &[([u8; 32], std::sync::Arc<[u8]>)],
        native_bindings: &[InterfaceNativeBinding],
        limits: InterfaceValidationLimits,
    ) -> Result<Self, PackageImplementationArtifactBuildError> {
        let mut bodies = constant_callable_bodies.into_iter().collect::<Vec<_>>();

        bodies.sort_by_key(|body| (body.owner(), body.code()));

        for pair in bodies.windows(2) {
            if (pair[0].owner(), pair[0].code()) == (pair[1].owner(), pair[1].code()) {
                return Err(PackageImplementationArtifactBuildError::DuplicateCallableBody(pair[0].owner()));
            }
        }

        for body in &bodies {
            check_body_owner(surface, body.owner(), body.code(), body.template())
                .map_err(|cause| PackageImplementationArtifactBuildError::InvalidCallableOwner(body.owner(), cause))?;

            semantics
                .validate_checked_template(surface, body.template(), limits)
                .map_err(PackageImplementationArtifactBuildError::InvalidBody)?;
        }

        let mut templates = executable_templates.into_iter().collect::<Vec<_>>();

        templates.sort_by_key(|template| (template.owner(), template.identity()));

        for pair in templates.windows(2) {
            if (pair[0].owner(), pair[0].identity()) == (pair[1].owner(), pair[1].identity()) {
                return Err(PackageImplementationArtifactBuildError::DuplicateExecutableTemplate(
                    pair[0].owner(),
                ));
            }
        }

        for template in &templates {
            validate_executable_owner(surface, template.owner())?;
        }

        validate_executable_template_families(&templates)?;

        let mut boundaries = native_boundaries.into_iter().collect::<Vec<_>>();

        boundaries.sort_by_key(InterfaceNativeBoundary::owner);

        for pair in boundaries.windows(2) {
            if pair[0].owner() == pair[1].owner() {
                return Err(PackageImplementationArtifactBuildError::DuplicateNativeBoundary(
                    pair[0].owner(),
                ));
            }
        }

        for boundary in &boundaries {
            validate_native_boundary_owner(surface, boundary)?;
        }

        let mut pre_specialized_mir = pre_specialized_mir.into_iter().collect::<Vec<_>>();

        pre_specialized_mir.sort_by_key(|mir| mir.key().cache_identity());

        for pair in pre_specialized_mir.windows(2) {
            if pair[0].key() == pair[1].key() {
                return Err(PackageImplementationArtifactBuildError::DuplicateSpecialization);
            }
        }

        if pre_specialized_mir.iter().any(|mir| {
            mir.key().configuration() != &configuration
                || mir.key().template_schema_revision() != CURRENT_TEMPLATE_SCHEMA_REVISION
                || mir.key().dependencies() != surface.dependencies()
                || mir.mir_schema_revision() != CURRENT_MIR_SCHEMA_REVISION
        }) {
            return Err(PackageImplementationArtifactBuildError::SpecializationIdentityMismatch);
        }

        let mut binding_keys = BTreeSet::new();

        for binding in native_bindings {
            if !binding_keys.insert((binding.owner(), binding.key().cache_identity())) {
                return Err(PackageImplementationArtifactBuildError::DuplicateNativeBinding(binding.owner()));
            }

            if binding.owner().raw() == 0
                || surface
                    .symbols()
                    .symbol(binding.owner())
                    .is_none_or(|symbol| symbol.key() != binding.key().declaration().key())
                || binding.key().configuration() != &configuration
                || binding.key().template_schema_revision() != CURRENT_TEMPLATE_SCHEMA_REVISION
                || binding.key().dependencies() != surface.dependencies()
                || !native_units.iter().any(|(digest, _)| *digest == binding.unit())
            {
                return Err(PackageImplementationArtifactBuildError::InvalidNativeBinding(binding.owner()));
            }
        }

        let identity = implementation_identity(interface, surface, semantics, configuration);

        let bytes = encode_artifact(
            &identity,
            &bodies,
            &templates,
            &boundaries,
            &pre_specialized_mir,
            native_index,
            native_units,
            native_bindings,
        )?;

        Self::try_from_bytes(bytes, limits).map_err(PackageImplementationArtifactBuildError::InvalidArtifact)
    }
}

pub(super) fn implementation_identity(
    interface: &ValidatedPackageInterface,
    surface: &PackageInterfaceSurface,
    semantics: &InterfaceSemantics,
    configuration: PackageImplementationConfiguration,
) -> PackageImplementationIdentity {
    let runtime_requirements = semantics
        .runtime_requirements()
        .iter()
        .map(crate::InterfaceRuntimeRequirement::requirements)
        .cloned();

    PackageImplementationIdentity::new(
        surface.identity().clone(),
        interface.header().content_hash(),
        interface.header().language_revision(),
        surface.dependencies().iter().cloned(),
        configuration,
        runtime_requirements,
    )
}

fn validate_executable_template_families(
    templates: &[InterfaceExecutableTemplate],
) -> Result<(), PackageImplementationArtifactBuildError> {
    if let Some(owner) = invalid_executable_template_family(templates) {
        return Err(PackageImplementationArtifactBuildError::InvalidExecutableTemplateFamily(owner));
    }

    let mut platform_services = BTreeSet::new();

    for template in templates {
        let Some(role) = template.platform_service() else {
            continue;
        };

        if template.identity() != MirExecutableTemplateId::ROOT {
            return Err(PackageImplementationArtifactBuildError::InvalidExecutableTemplateFamily(
                template.owner(),
            ));
        }

        if !platform_services.insert(role) {
            return Err(PackageImplementationArtifactBuildError::InvalidExecutableTemplateFamily(
                template.owner(),
            ));
        }
    }

    Ok(())
}

fn validate_executable_owner(
    surface: &PackageInterfaceSurface,
    owner: InterfaceSymbolId,
) -> Result<(), PackageImplementationArtifactBuildError> {
    let Some(owner_symbol) = surface.symbols().symbol(owner) else {
        return Err(PackageImplementationArtifactBuildError::InvalidExecutableOwner(owner));
    };

    if !owner_symbol.kind().is_callable()
        && !matches!(
            owner_symbol.kind(),
            bray_symbols::SymbolKind::Static
                | bray_symbols::SymbolKind::Constant
                | bray_symbols::SymbolKind::TraitConstantMember
                | bray_symbols::SymbolKind::TraitConstantFulfillment
                | bray_symbols::SymbolKind::CallableParameterDefaultProvider
                | bray_symbols::SymbolKind::StructFieldDefaultProvider
                | bray_symbols::SymbolKind::UnionPayloadDefaultProvider
        )
    {
        return Err(PackageImplementationArtifactBuildError::InvalidExecutableOwner(owner));
    }

    Ok(())
}

fn validate_native_boundary_owner(
    surface: &PackageInterfaceSurface,
    boundary: &InterfaceNativeBoundary,
) -> Result<(), PackageImplementationArtifactBuildError> {
    let owner = boundary.owner();

    let Some(owner_symbol) = surface.symbols().symbol(owner) else {
        return Err(PackageImplementationArtifactBuildError::InvalidNativeBoundaryOwner(owner));
    };

    let expected = match boundary.kind() {
        InterfaceNativeBoundaryKind::Callable => bray_symbols::SymbolKind::Function,
        InterfaceNativeBoundaryKind::Static { .. } => bray_symbols::SymbolKind::Static,
    };

    if owner_symbol.kind() != expected {
        return Err(PackageImplementationArtifactBuildError::InvalidNativeBoundaryOwner(owner));
    }

    Ok(())
}

/// Returns whether the owner is a symbol of the surface that can have the code, and the template has the right kind.
/// Checks that a constant callable body belongs to a callable and holds a constant callable body template.
pub(super) fn check_body_owner(
    surface: &PackageInterfaceSurface,
    owner: InterfaceSymbolId,
    code: InterfaceConstantCode,
    template: &InterfaceCheckedTemplate,
) -> Result<(), crate::InterfaceMalformedCause> {
    let symbols = surface.symbols().symbols();

    let Some(symbol) = surface.symbols().symbol(owner) else {
        return Err(crate::InterfaceMalformedCause::InvalidReference {
            field: crate::InterfaceValidationField::Owner,
            index: u64::from(owner.raw()),
            available: symbols.len() as u64,
        });
    };

    // Nested code can stand in any declaration.
    if code == InterfaceConstantCode::Body && !symbol.kind().is_callable() {
        return Err(crate::InterfaceMalformedCause::DeclarationRule {
            rule: bray_diagnostics::DiagnosticInterfaceDeclarationRule::ConstantBodyOwnerNotCallable,
            subject: Some(bray_diagnostics::DiagnosticInterfaceSemanticSubject::Declaration(owner.raw())),
        });
    }

    let has_expected_kind = match code {
        InterfaceConstantCode::Body => template.kind() == CheckedTemplateKind::ConstantCallableBody,
        InterfaceConstantCode::Nested(_) => matches!(
            template.kind(),
            CheckedTemplateKind::ConstantCallableBody | CheckedTemplateKind::ConstantDefinition
        ),
        InterfaceConstantCode::NestedRequirement { .. } => template.kind() == CheckedTemplateKind::CallableContract,
    };

    if !has_expected_kind {
        return Err(crate::InterfaceMalformedCause::TemplateRule {
            rule: bray_diagnostics::DiagnosticInterfaceTemplateRule::ConstantBodyTemplateKind,
            subject: None,
        });
    }

    Ok(())
}
