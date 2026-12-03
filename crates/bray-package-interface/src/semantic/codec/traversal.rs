use std::convert::Infallible;

use bray_symbols::{SemanticDecoder, SemanticValue, SemanticVisitor};

use super::captured::{decode_static_reference, encode_static_reference};
use super::common::{
    SemanticDecodeContext, invalid_discriminant, invalid_value, read_count, read_symbol_reference,
    read_u32, write_count, write_symbol_reference,
};
use crate::wire::{WireEncoder, WireReader};
use crate::{
    InterfaceCallableInstanceId, InterfaceConstantTermId, InterfaceGenericSubstitutionId,
    InterfaceIds, InterfaceImplementationInstanceId, InterfaceLimit, InterfaceStaticReference,
    InterfaceSymbolReference, InterfaceTraitApplicationId, InterfaceTypeId,
    InterfaceValidationError, InterfaceValidationField, InterfaceValidationLimits,
};

type Ids = InterfaceIds;

/// Writes one semantic value in its traversal order.
pub(super) fn encode_value<T: SemanticValue<Ids>>(encoder: &mut WireEncoder, value: &T) {
    let Ok(()) = value.visit(&mut WireValueEncoder(encoder));
}

/// Writes a counted sequence of semantic values.
pub(super) fn encode_values<T: SemanticValue<Ids>>(encoder: &mut WireEncoder, values: &[T]) {
    write_count(encoder, values.len());

    for value in values {
        encode_value(encoder, value);
    }
}

/// Writes a sequence of semantic values that may be absent.
pub(super) fn encode_optional_values<T: SemanticValue<Ids>>(encoder: &mut WireEncoder, values: Option<&[T]>) {
    encoder.write_u32(u32::from(values.is_some()));

    if let Some(values) = values {
        encode_values(encoder, values);
    }
}

/// Reads one semantic value written by [`encode_value`].
pub(super) fn decode_value<T: SemanticValue<Ids>>(
    reader: &mut WireReader<'_>,
    limits: InterfaceValidationLimits,
    context: &mut SemanticDecodeContext,
) -> Result<T, InterfaceValidationError> {
    WireValueDecoder { reader, limits, context, depth: 0 }.value()
}

/// Reads a counted sequence written by [`encode_values`].
pub(super) fn decode_values<T: SemanticValue<Ids>>(
    reader: &mut WireReader<'_>,
    limits: InterfaceValidationLimits,
    context: &mut SemanticDecodeContext,
) -> Result<Vec<T>, InterfaceValidationError> {
    WireValueDecoder { reader, limits, context, depth: 0 }.sequence(|decoder| decoder.value())
}

/// Reads a sequence written by [`encode_optional_values`].
pub(super) fn decode_optional_values<T: SemanticValue<Ids>>(
    reader: &mut WireReader<'_>,
    limits: InterfaceValidationLimits,
    context: &mut SemanticDecodeContext,
) -> Result<Option<Vec<T>>, InterfaceValidationError> {
    match read_u32(reader)? {
        0 => Ok(None),
        1 => decode_values(reader, limits, context).map(Some),
        raw => Err(invalid_discriminant(InterfaceValidationField::Discriminant, raw)),
    }
}

struct WireValueEncoder<'a>(&'a mut WireEncoder);

impl SemanticVisitor<Ids> for WireValueEncoder<'_> {
    type Error = Infallible;

    fn variant(&mut self, index: u32) -> Result<(), Infallible> {
        self.word(index)
    }

    fn word(&mut self, value: u32) -> Result<(), Infallible> {
        self.0.write_u32(value);

        Ok(())
    }

    fn count(&mut self, count: usize) -> Result<(), Infallible> {
        write_count(self.0, count);

        Ok(())
    }

    fn ty(&mut self, id: &InterfaceTypeId) -> Result<(), Infallible> {
        self.word(id.raw())
    }

    fn constant_term(&mut self, id: &InterfaceConstantTermId) -> Result<(), Infallible> {
        self.word(id.raw())
    }

    fn substitution(&mut self, id: &InterfaceGenericSubstitutionId) -> Result<(), Infallible> {
        self.word(id.raw())
    }

    fn callable_instance(&mut self, id: &InterfaceCallableInstanceId) -> Result<(), Infallible> {
        self.word(id.raw())
    }

    fn implementation_instance(
        &mut self,
        id: &InterfaceImplementationInstanceId,
    ) -> Result<(), Infallible> {
        self.word(id.raw())
    }

    fn implementation_requirement(
        &mut self,
        (subject, application): &(InterfaceTypeId, InterfaceTraitApplicationId),
    ) -> Result<(), Infallible> {
        self.word(subject.raw())?;

        self.word(application.raw())
    }

    fn static_declaration(&mut self, id: &InterfaceSymbolReference) -> Result<(), Infallible> {
        self.symbol(id)
    }

    fn static_reference(&mut self, id: &InterfaceStaticReference) -> Result<(), Infallible> {
        encode_static_reference(self.0, id);

        Ok(())
    }

    fn struct_field(&mut self, id: &InterfaceSymbolReference) -> Result<(), Infallible> {
        self.symbol(id)
    }

    fn union_payload_field(&mut self, id: &InterfaceSymbolReference) -> Result<(), Infallible> {
        self.symbol(id)
    }

    fn union_variant(&mut self, id: &InterfaceSymbolReference) -> Result<(), Infallible> {
        self.symbol(id)
    }

    fn default_provider(&mut self, id: &InterfaceSymbolReference) -> Result<(), Infallible> {
        self.symbol(id)
    }

    fn self_context(&mut self, id: &InterfaceSymbolReference) -> Result<(), Infallible> {
        self.symbol(id)
    }
}

impl WireValueEncoder<'_> {
    fn symbol(&mut self, reference: &InterfaceSymbolReference) -> Result<(), Infallible> {
        write_symbol_reference(self.0, reference);

        Ok(())
    }
}

/// Reads semantic values within the artifact's count, allocation and nesting limits.
struct WireValueDecoder<'a, 'bytes> {
    reader: &'a mut WireReader<'bytes>,
    limits: InterfaceValidationLimits,
    context: &'a mut SemanticDecodeContext,
    depth: u64,
}

impl SemanticDecoder<Ids> for WireValueDecoder<'_, '_> {
    type Error = InterfaceValidationError;

    fn variant(&mut self, variants: u32) -> Result<u32, InterfaceValidationError> {
        let index = self.word()?;

        if index < variants {
            Ok(index)
        } else {
            Err(invalid_discriminant(InterfaceValidationField::Discriminant, index))
        }
    }

    fn word(&mut self) -> Result<u32, InterfaceValidationError> {
        read_u32(self.reader)
    }

    fn sequence<T>(
        &mut self,
        mut item: impl FnMut(&mut Self) -> Result<T, InterfaceValidationError>,
    ) -> Result<Vec<T>, InterfaceValidationError> {
        let count = read_count(self.reader, self.limits, InterfaceLimit::RecordCount)?;
        let mut items = self.context.allocate_items(self.reader, count)?;

        for _ in 0..count {
            items.push(item(self)?);
        }

        Ok(items)
    }

    fn invalid(&mut self) -> InterfaceValidationError {
        invalid_value(InterfaceValidationField::Value)
    }

    fn ty(&mut self) -> Result<InterfaceTypeId, InterfaceValidationError> {
        self.word().map(InterfaceTypeId::new)
    }

    fn constant_term(&mut self) -> Result<InterfaceConstantTermId, InterfaceValidationError> {
        self.word().map(InterfaceConstantTermId::new)
    }

    fn substitution(&mut self) -> Result<InterfaceGenericSubstitutionId, InterfaceValidationError> {
        self.word().map(InterfaceGenericSubstitutionId::new)
    }

    fn callable_instance(&mut self) -> Result<InterfaceCallableInstanceId, InterfaceValidationError> {
        self.word().map(InterfaceCallableInstanceId::new)
    }

    fn implementation_instance(
        &mut self,
    ) -> Result<InterfaceImplementationInstanceId, InterfaceValidationError> {
        self.word().map(InterfaceImplementationInstanceId::new)
    }

    fn implementation_requirement(
        &mut self,
    ) -> Result<(InterfaceTypeId, InterfaceTraitApplicationId), InterfaceValidationError> {
        Ok((self.ty()?, InterfaceTraitApplicationId::new(self.word()?)))
    }

    fn static_declaration(&mut self) -> Result<InterfaceSymbolReference, InterfaceValidationError> {
        self.symbol()
    }

    fn static_reference(&mut self) -> Result<InterfaceStaticReference, InterfaceValidationError> {
        decode_static_reference(self.reader, self.limits, self.context)
    }

    fn struct_field(&mut self) -> Result<InterfaceSymbolReference, InterfaceValidationError> {
        self.symbol()
    }

    fn union_payload_field(&mut self) -> Result<InterfaceSymbolReference, InterfaceValidationError> {
        self.symbol()
    }

    fn union_variant(&mut self) -> Result<InterfaceSymbolReference, InterfaceValidationError> {
        self.symbol()
    }

    fn default_provider(&mut self) -> Result<InterfaceSymbolReference, InterfaceValidationError> {
        self.symbol()
    }

    fn self_context(&mut self) -> Result<InterfaceSymbolReference, InterfaceValidationError> {
        self.symbol()
    }

    fn value<T: SemanticValue<Ids>>(&mut self) -> Result<T, InterfaceValidationError> {
        self.limits.check(InterfaceLimit::SemanticTypeDepth, self.depth)?;
        self.depth += 1;

        let value = T::decode(self);

        self.depth -= 1;

        value
    }
}

impl WireValueDecoder<'_, '_> {
    fn symbol(&mut self) -> Result<InterfaceSymbolReference, InterfaceValidationError> {
        read_symbol_reference(self.reader, self.context)
    }
}

#[cfg(test)]
mod tests {
    use bray_symbols::{
        BorrowKind, DependencyCallInput, DependencyCallOutput, DependencyGuard, DependencyProjection,
        DependencyRequirement, DependencyRequirementKind, DependencySubject, DependencySubjectRoot,
        InterfaceSymbolId, LifecycleObligationKind, StaticStorageDuration, SymbolOrdinal,
    };

    use super::{decode_values, encode_values};
    use crate::semantic::codec::common::{SemanticDecodeContext, map_wire_error};
    use crate::wire::{WireEncoder, WireReader};
    use crate::{
        InterfaceCallableInstanceId, InterfaceConstantTermId, InterfaceGenericSubstitutionId,
        InterfaceIds, InterfaceImplementationInstanceId, InterfaceLimit, InterfaceStaticReference,
        InterfaceSymbolReference, InterfaceTraitApplicationId, InterfaceTypeId,
        InterfaceValidationError, InterfaceValidationLimits,
    };

    type Requirement = DependencyRequirement<InterfaceIds>;

    fn symbol(raw: u32) -> InterfaceSymbolReference {
        InterfaceSymbolReference::Local(InterfaceSymbolId::new(raw))
    }

    fn subject(root: DependencySubjectRoot<InterfaceIds>) -> DependencySubject<InterfaceIds> {
        DependencySubject::root(root)
    }

    /// One requirement of every kind, with every subject root and projection.
    fn every_requirement() -> Vec<Requirement> {
        let ty = InterfaceTypeId::new(1);
        let application = InterfaceTraitApplicationId::new(2);
        let substitution = InterfaceGenericSubstitutionId::new(3);

        let target = bray_target::TargetIdentity::try_new("x86_64-unknown-linux-gnu")
            .expect("the fixture names a known target");

        let static_reference = InterfaceStaticReference::new(
            symbol(4),
            substitution,
            [InterfaceImplementationInstanceId::new(5)],
            target,
            true,
        );

        let projected = DependencySubject::new(
            DependencySubjectRoot::Parameter(SymbolOrdinal::new(0)),
            [
                DependencyProjection::ProductField(symbol(6)),
                DependencyProjection::TupleElement(SymbolOrdinal::new(1)),
                DependencyProjection::Element(InterfaceConstantTermId::new(7)),
                DependencyProjection::AnyElement,
                DependencyProjection::AddressTarget,
                DependencyProjection::NullableValue,
                DependencyProjection::UnionPayloadField(symbol(8)),
                DependencyProjection::OwnedTarget,
                DependencyProjection::UninitPayload,
            ],
        );

        let roots = [
            DependencySubjectRoot::Receiver,
            DependencySubjectRoot::Result,
            DependencySubjectRoot::EvaluationStorage,
            DependencySubjectRoot::ScopedCapability(SymbolOrdinal::new(2)),
            DependencySubjectRoot::ImplementationWitness(InterfaceImplementationInstanceId::new(9)),
            DependencySubjectRoot::ImplementationRequirement((ty, application)),
            DependencySubjectRoot::ProductStatic(symbol(10)),
            DependencySubjectRoot::ExactThreadStatic(symbol(11)),
            DependencySubjectRoot::StaticInstance(static_reference, StaticStorageDuration::ExactThread),
        ];

        let kinds = [
            DependencyRequirementKind::ValueDependencies,
            DependencyRequirementKind::StorageAlive,
            DependencyRequirementKind::StorageInitialized,
            DependencyRequirementKind::BorrowCapabilityActive(BorrowKind::Mutable),
            DependencyRequirementKind::ExclusiveMutationAuthority,
            DependencyRequirementKind::ScopedCapabilityLive,
            DependencyRequirementKind::LifecycleObligation(LifecycleObligationKind::Joining),
        ];

        let direct = roots
            .into_iter()
            .zip(kinds.into_iter().cycle())
            .map(|(root, kind)| Requirement::direct(subject(root), kind))
            .collect::<Vec<_>>();

        let variable = Requirement::variable(0, SymbolOrdinal::new(0));

        let mut requirements = vec![
            Requirement::SynchronousCleanup(ty),
            Requirement::SynchronousInputCleanup { subject: projected.clone(), ty },
            Requirement::FinalizerBodyCleanup(ty),
            Requirement::cleanup_dependencies(ty, direct.iter().cloned()),
            Requirement::DefaultCleanup {
                provider: symbol(12),
                substitution,
                contextual_self: Some((symbol(13), ty)),
            },
            Requirement::fixed_point([[variable.clone()]], [variable]),
            Requirement::guarded(DependencyGuard::NullablePresent(projected.clone()), direct.iter().cloned()),
            Requirement::guarded(
                DependencyGuard::ActiveUnionVariant { subject: projected, variant: symbol(14) },
                [Requirement::SynchronousCleanup(ty)],
            ),
            Requirement::result_call(
                InterfaceCallableInstanceId::new(15),
                Some((ty, application)),
                [DependencyCallInput::new(DependencySubjectRoot::Receiver, direct.iter().cloned(), [])],
                DependencyCallOutput::AbnormalReport,
            ),
            Requirement::result_call(InterfaceCallableInstanceId::new(16), None, [], DependencyCallOutput::Value),
        ];

        requirements.extend(direct);

        requirements
    }

    fn decode(bytes: &[u8], limits: InterfaceValidationLimits) -> Result<Vec<Requirement>, InterfaceValidationError> {
        let mut reader = WireReader::new(bytes);
        let mut context = SemanticDecodeContext::new(limits);
        let values = decode_values(&mut reader, limits, &mut context)?;

        reader.finish().map_err(map_wire_error)?;

        Ok(values)
    }

    #[test]
    fn every_requirement_shape_round_trips_within_nesting_limits() {
        let requirements = every_requirement();
        let mut encoder = WireEncoder::new();

        encode_values(&mut encoder, &requirements);

        assert_eq!(decode(encoder.bytes(), InterfaceValidationLimits::default()), Ok(requirements));

        assert!(matches!(
            decode(encoder.bytes(), InterfaceValidationLimits::default().with_semantic_type_depth(2)),
            Err(InterfaceValidationError::ResourceLimitExceeded { limit: InterfaceLimit::SemanticTypeDepth, .. })
        ));
    }

    #[test]
    fn unknown_requirement_variants_are_rejected() {
        let mut encoder = WireEncoder::new();

        encode_values(&mut encoder, &[Requirement::SynchronousCleanup(InterfaceTypeId::new(0))]);

        let mut bytes = encoder.bytes().to_vec();

        // The first word is the count. The second selects the variant.
        bytes[4..8].copy_from_slice(&10_u32.to_le_bytes());

        assert!(decode(&bytes, InterfaceValidationLimits::default()).is_err());
    }
}
