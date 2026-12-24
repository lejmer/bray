use std::hash::Hash;
use std::sync::Arc;

use bray_base::StableDigestHasher;
use bray_declarations::SyntaxAnchor;

use bray_bound_tree::BoundUnitKey;
use bray_ir::{MirBlockKind, MirOperationKind, MirSourceAnchor, MirStorageKind, MirUnit, MirUnitKind, MirValueOrigin};
use bray_source::{SourceVersion, TextSpan};
use bray_symbols::{
    AnySymbolId, ConstantTermId, ConstantValueId, GenericSubstitutionId, ImplementationInstanceId, TraitApplicationId,
    TypeId,
};

#[cfg(test)]
use bray_ir::MirProjectionKind;
#[cfg(test)]
use bray_symbols::CallablePhaseBehaviors;

use crate::wire::WireEncoder;
use crate::{
    InterfaceConstantTermId, InterfaceConstantValueId, InterfaceGenericSubstitutionId,
    InterfaceImplementationInstanceId, InterfaceSymbolReference, InterfaceTraitApplicationId, InterfaceTypeId,
};

use super::super::support::{ExecutableTemplateReferences, FORMAT_VERSION, TemplateTable, write_count, write_optional};

/// Maps compilation-local semantic identities into one package interface's tables.
pub trait ExecutableTemplateEncodeContext {
    /// Error reported while completing a required interface semantic record.
    type Error;

    /// Maps one semantic type.
    fn type_id(&mut self, id: TypeId) -> Result<InterfaceTypeId, Self::Error>;

    /// Maps one canonical constant value.
    fn constant_value_id(&mut self, id: ConstantValueId) -> Result<InterfaceConstantValueId, Self::Error>;

    /// Maps one open or closed constant term.
    fn constant_term_id(&mut self, id: ConstantTermId) -> Result<InterfaceConstantTermId, Self::Error>;

    /// Maps one generic substitution.
    fn substitution_id(&mut self, id: GenericSubstitutionId) -> Result<InterfaceGenericSubstitutionId, Self::Error>;

    /// Maps one applied trait.
    fn trait_application_id(&mut self, id: TraitApplicationId) -> Result<InterfaceTraitApplicationId, Self::Error>;

    /// Maps one selected implementation instance.
    fn implementation_instance_id(
        &mut self,
        id: ImplementationInstanceId,
    ) -> Result<InterfaceImplementationInstanceId, Self::Error>;

    /// Maps one declaration identity.
    fn symbol_reference(&mut self, id: AnySymbolId) -> Result<InterfaceSymbolReference, Self::Error>;

    /// Maps one source-owned nested executable unit into its artifact-local identity.
    fn nested_executable_id(&mut self, key: &BoundUnitKey) -> Result<bray_ir::MirExecutableTemplateId, Self::Error>;

    /// Returns the text of one source anchor and the version of its source.
    fn source_text(&self, source: SyntaxAnchor) -> (TextSpan, SourceVersion);
}

/// Failure while encoding one checked executable template.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ExecutableTemplateEncodeError<E> {
    /// Completing one referenced semantic record failed.
    Semantic(E),
    /// Compiler-generated product-host MIR cannot be exported as a callable template.
    InvalidUnitKind,
}

/// Encodes one checked generic MIR unit using package-interface semantic references.
pub fn encode_executable_template<C: ExecutableTemplateEncodeContext>(
    unit: &MirUnit,
    source_namespace: [u8; 32],
    context: &mut C,
) -> Result<Arc<[u8]>, ExecutableTemplateEncodeError<C::Error>> {
    encode_unit(unit, source_namespace, context, EncodingPurpose::InterfaceTemplate)
}

/// Encodes complete MIR structure using caller-supplied semantic reference identities.
pub fn encode_codegen_mir<C: ExecutableTemplateEncodeContext>(
    unit: &MirUnit,
    context: &mut C,
) -> Result<Arc<[u8]>, ExecutableTemplateEncodeError<C::Error>> {
    encode_unit(unit, [0; 32], context, EncodingPurpose::CodegenContent)
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum EncodingPurpose {
    InterfaceTemplate,
    CodegenContent,
}

fn encode_unit<C: ExecutableTemplateEncodeContext>(
    unit: &MirUnit,
    source_namespace: [u8; 32],
    context: &mut C,
    purpose: EncodingPurpose,
) -> Result<Arc<[u8]>, ExecutableTemplateEncodeError<C::Error>> {
    if purpose == EncodingPurpose::InterfaceTemplate
        && matches!(unit.source(), bray_ir::MirSourceOrigin::GeneratedHelper(_))
    {
        return Err(ExecutableTemplateEncodeError::InvalidUnitKind);
    }

    let mut encoder = Encoder {
        wire: WireEncoder::new(),
        context,
        purpose,
        references: Default::default(),
    };

    encoder.target(unit.target());
    encoder.unit_kind(unit.kind())?;
    encoder.wire.write_u32(unit.entry().slot());

    write_count(&mut encoder.wire, unit.blocks().len());

    for block in unit.blocks() {
        encoder.block_kind(block.kind());
        write_count(&mut encoder.wire, block.parameters().len());

        for parameter in block.parameters() {
            encoder.wire.write_u32(parameter.slot());
        }

        write_count(&mut encoder.wire, block.operations().len());

        for operation in block.operations() {
            encoder.wire.write_u32(operation.slot());
        }
    }

    write_count(&mut encoder.wire, unit.storages().len());

    for storage in unit.storages() {
        encoder.storage_kind(storage.kind())?;
        encoder.ty(storage.ty())?;
    }

    write_count(&mut encoder.wire, unit.values().len());

    for value in unit.values() {
        encoder.ty(value.ty())?;

        match value.origin() {
            MirValueOrigin::BlockParameter(block) => {
                encoder.wire.write_u32(0);
                encoder.wire.write_u32(block.slot());
            }
            MirValueOrigin::Operation(operation) => {
                encoder.wire.write_u32(1);
                encoder.wire.write_u32(operation.slot());
            }
        }
    }

    write_count(&mut encoder.wire, unit.operations().len());

    for operation in unit.operations() {
        write_optional(&mut encoder.wire, operation.result(), |wire, result| {
            wire.write_u32(result.slot());
        });

        encoder.operation(operation.kind())?;

        // The mappings of a code generation unit hold the position of a report.
        if purpose == EncodingPurpose::InterfaceTemplate && matches!(operation.kind(), MirOperationKind::PanicReport(_))
        {
            let source = match operation.source() {
                MirSourceAnchor::Source(origin) => {
                    let (span, version) = encoder.context.source_text(origin.source_anchor());

                    Some((source_namespace, span, version))
                }
                MirSourceAnchor::ImportedSource { namespace, span, version, .. } => Some((*namespace, *span, *version)),
                _ => None,
            };

            write_optional(&mut encoder.wire, source, |wire, (namespace, span, version)| {
                wire.write_bytes(&namespace);
                wire.write_u32(span.source_id().raw());
                wire.write_u32(span.start().bytes());
                wire.write_u32(span.end().bytes());
                wire.write_u64(version.raw());
            });
        }
    }

    for block in unit.blocks() {
        encoder.terminator(block.terminator().kind())?;
    }

    encoder.frame_descriptor(unit)?;
    encoder.cleanup_continuation(unit);

    write_count(&mut encoder.wire, unit.entry_checks().len());

    for block in unit.entry_checks() {
        encoder.wire.write_u32(block.slot());
    }

    // Codegen content is only hashed, so it needs no reference header.
    if purpose == EncodingPurpose::CodegenContent {
        return Ok(Arc::from(encoder.wire.into_bytes()));
    }

    // The reference header lets a consumer decode only the interface values that the body uses.
    let mut wire = WireEncoder::new();

    wire.write_u32(FORMAT_VERSION);

    ExecutableTemplateReferences {
        tables: encoder.references.map(|table| table.into_iter().collect()),
    }
    .write(&mut wire);

    wire.write_bytes(encoder.wire.bytes());

    Ok(Arc::from(wire.into_bytes()))
}

#[cfg(test)]
pub(in crate::implementation::executable) fn encode_projection_for_test<C: ExecutableTemplateEncodeContext>(
    projection: &MirProjectionKind,
    context: &mut C,
) -> Result<Vec<u8>, ExecutableTemplateEncodeError<C::Error>> {
    encode_for_test(context, |encoder| encoder.projection_kind(projection))
}

#[cfg(test)]
pub(in crate::implementation::executable) fn encode_phases_for_test<C: ExecutableTemplateEncodeContext>(
    phases: &CallablePhaseBehaviors,
    context: &mut C,
) -> Result<Vec<u8>, ExecutableTemplateEncodeError<C::Error>> {
    encode_for_test(context, |encoder| encoder.phase_behaviors(Some(phases)))
}

#[cfg(test)]
fn encode_for_test<C: ExecutableTemplateEncodeContext>(
    context: &mut C,
    encode: impl FnOnce(&mut Encoder<'_, C>) -> Result<(), ExecutableTemplateEncodeError<C::Error>>,
) -> Result<Vec<u8>, ExecutableTemplateEncodeError<C::Error>> {
    let mut encoder = Encoder {
        wire: WireEncoder::new(),
        context,
        purpose: EncodingPurpose::InterfaceTemplate,
        references: Default::default(),
    };

    encode(&mut encoder)?;

    Ok(encoder.wire.into_bytes())
}

/// Encodes one validated MIR unit under its complete specialization identity.
pub fn encode_pre_specialized_mir<C: ExecutableTemplateEncodeContext>(
    key: crate::PackageImplementationSpecializationKey,
    unit: &MirUnit,
    source_namespace: [u8; 32],
    context: &mut C,
) -> Result<crate::InterfacePreSpecializedMir, ExecutableTemplateEncodeError<C::Error>> {
    let payload = encode_executable_template(unit, source_namespace, context)?;

    Ok(
        crate::InterfacePreSpecializedMir::new(key, crate::CURRENT_MIR_SCHEMA_REVISION, payload)
            .unwrap_or_else(|| unreachable!("the executable MIR codec always emits a header")),
    )
}

pub(super) struct Encoder<'context, C> {
    pub(super) wire: WireEncoder,
    pub(super) context: &'context mut C,
    pub(super) purpose: EncodingPurpose,
    pub(super) references: [std::collections::BTreeSet<u32>; TemplateTable::COUNT],
}

impl<C: ExecutableTemplateEncodeContext> Encoder<'_, C> {
    fn target(&mut self, target: &bray_ir::MirTargetContract) {
        self.wire.write_bytes(&target.compatibility_digest());
    }

    fn unit_kind(&mut self, kind: &MirUnitKind) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        match kind {
            MirUnitKind::Synchronous => self.wire.write_u32(0),
            MirUnitKind::ProtectedAsyncFrame(frame) => {
                self.wire.write_u32(1);
                self.wire.write_bytes(&frame.digest());
            }
            MirUnitKind::ExecutableHost(_) if self.purpose == EncodingPurpose::CodegenContent => {
                self.wire.write_u32(2);
            }
            MirUnitKind::ExecutableHost(_) => {
                return Err(ExecutableTemplateEncodeError::InvalidUnitKind);
            }
        }

        Ok(())
    }

    fn block_kind(&mut self, kind: MirBlockKind) {
        self.wire.write_u32(match kind {
            MirBlockKind::Ordinary => 0,
            MirBlockKind::CleanupBroadcast => 1,
            MirBlockKind::LifecycleResolution => 2,
        });
    }

    fn storage_kind(&mut self, kind: &MirStorageKind) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        let (tag, ordinal) = match kind {
            MirStorageKind::Parameter(ordinal) => (0, Some(*ordinal)),
            MirStorageKind::BorrowedParameter(ordinal) => (10, Some(*ordinal)),
            MirStorageKind::Local => (1, None),
            MirStorageKind::Temporary => (2, None),
            MirStorageKind::BroadcastLocal => (11, None),
            MirStorageKind::FrameCompletion => (12, None),
            MirStorageKind::Return => (3, None),
            MirStorageKind::InactiveFrame => (4, None),
            MirStorageKind::CurrentFrame => (5, None),
            MirStorageKind::CurrentTask => (6, None),
            MirStorageKind::ChildTask => (7, None),
            MirStorageKind::Static(_) => (8, None),
            MirStorageKind::NativeStatic(_) => (9, None),
        };

        self.wire.write_u32(tag);

        if let Some(ordinal) = ordinal {
            self.wire.write_u32(ordinal);
        }

        if let MirStorageKind::Static(reference) | MirStorageKind::NativeStatic(reference) = kind {
            self.symbol(reference.template().declaration().into())?;
            self.substitution(reference.substitution())?;

            if self.purpose == EncodingPurpose::CodegenContent {
                let mut target_identity = StableDigestHasher::new();

                reference.target().hash(&mut target_identity);

                self.wire.write_bytes(&target_identity.finalize());
            }

            let witnesses = reference.selected_witnesses();

            write_count(&mut self.wire, witnesses.len());

            for witness in witnesses {
                self.implementation(*witness)?;
            }
        }

        Ok(())
    }
}
