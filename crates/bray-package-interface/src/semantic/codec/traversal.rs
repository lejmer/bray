use std::convert::Infallible;
use std::sync::Arc;

use bray_symbols::{SemanticDecoder, SemanticFamily, SemanticValue, SemanticVisitor};

use super::common::{
    SemanticDecodeContext, invalid_discriminant, invalid_semantic_value, map_wire_error, read_count, read_string,
    read_symbol_reference, read_u32, write_count, write_symbol_reference,
};
use crate::validation::is_strictly_sorted;
use crate::wire::{WireEncoder, WireReader};
use crate::{
    InterfaceCallableInstanceId, InterfaceConstantTermId, InterfaceConstantValueId, InterfaceGenericSubstitutionId,
    InterfaceIds, InterfaceImplementationInstanceId, InterfaceLimit, InterfaceStaticReference,
    InterfaceSymbolReference, InterfaceTraitApplicationId, InterfaceTypeId, InterfaceValidationError,
    InterfaceValidationField, InterfaceValidationLimits,
};

type Ids = InterfaceIds;

/// Writes one semantic value in its traversal order.
pub(crate) fn encode_value<T: SemanticValue<Ids>>(encoder: &mut WireEncoder, value: &T) {
    let Ok(()) = value.visit(&mut WireValueEncoder(encoder));
}

/// Reads one semantic value written by [`encode_value`].
pub(super) fn decode_value<T: SemanticValue<Ids>>(
    reader: &mut WireReader<'_>,
    context: &mut SemanticDecodeContext,
) -> Result<T, InterfaceValidationError> {
    WireValueDecoder {
        reader,
        limits: context.limits(),
        context,
        depth: 0,
        family: None,
    }
    .value()
}

/// Reads a value without fields from its wire tag.
pub(crate) fn decode_variant<T: SemanticValue<Ids>>(tag: u32) -> Option<T> {
    decode_value(
        &mut WireReader::new(&tag.to_le_bytes()),
        &mut SemanticDecodeContext::new(InterfaceValidationLimits::default()),
    )
    .ok()
}

/// Returns the field that reports a failure inside a value of `family`.
fn family_field(family: Option<SemanticFamily>, fallback: InterfaceValidationField) -> InterfaceValidationField {
    match family {
        Some(SemanticFamily::Dependency) => InterfaceValidationField::Dependency,
        Some(SemanticFamily::Constant) => InterfaceValidationField::Constant,
        Some(SemanticFamily::Declaration) => InterfaceValidationField::Declaration,
        Some(SemanticFamily::Type) => InterfaceValidationField::Type,
        Some(SemanticFamily::Argument) => InterfaceValidationField::Argument,
        Some(SemanticFamily::Template) => InterfaceValidationField::Template,
        None => fallback,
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

    fn bytes(&mut self, bytes: &[u8]) -> Result<(), Infallible> {
        write_count(self.0, bytes.len());
        self.0.write_bytes(bytes);

        Ok(())
    }

    fn ty(&mut self, id: &InterfaceTypeId) -> Result<(), Infallible> {
        self.word(id.raw())
    }

    fn constant_value(&mut self, id: &InterfaceConstantValueId) -> Result<(), Infallible> {
        self.word(id.raw())
    }

    fn constant_term(&mut self, id: &InterfaceConstantTermId) -> Result<(), Infallible> {
        self.word(id.raw())
    }

    fn substitution(&mut self, id: &InterfaceGenericSubstitutionId) -> Result<(), Infallible> {
        self.word(id.raw())
    }

    fn trait_application(&mut self, id: &InterfaceTraitApplicationId) -> Result<(), Self::Error> {
        self.word(id.raw())
    }

    fn dependency_contract(&mut self, id: &crate::InterfaceDependencyContractId) -> Result<(), Self::Error> {
        self.word(id.raw())
    }

    fn callable_instance(&mut self, id: &InterfaceCallableInstanceId) -> Result<(), Infallible> {
        self.word(id.raw())
    }

    fn implementation_instance(&mut self, id: &InterfaceImplementationInstanceId) -> Result<(), Infallible> {
        self.word(id.raw())
    }

    fn implementation_requirement(
        &mut self,
        (subject, application): &(InterfaceTypeId, InterfaceTraitApplicationId),
    ) -> Result<(), Infallible> {
        self.word(subject.raw())?;

        self.word(application.raw())
    }

    fn symbol<S: bray_symbols::SemanticSymbol>(&mut self, id: &InterfaceSymbolReference) -> Result<(), Infallible> {
        write_symbol_reference(self.0, id);

        Ok(())
    }

    fn static_reference(&mut self, id: &InterfaceStaticReference) -> Result<(), Infallible> {
        id.visit(self)
    }
}

/// Reads semantic values within the artifact's count, allocation and nesting limits.
struct WireValueDecoder<'a, 'bytes> {
    reader: &'a mut WireReader<'bytes>,
    limits: InterfaceValidationLimits,
    context: &'a mut SemanticDecodeContext,
    /// Nesting of recursive values, as validation counts it.
    depth: u64,
    /// The family of the innermost value being read that names one.
    family: Option<SemanticFamily>,
}

impl SemanticDecoder<Ids> for WireValueDecoder<'_, '_> {
    type Error = InterfaceValidationError;

    fn variant(&mut self) -> Result<u32, InterfaceValidationError> {
        self.word()
    }

    fn unknown_variant(&mut self, tag: u32) -> InterfaceValidationError {
        invalid_discriminant(family_field(self.family, InterfaceValidationField::SemanticValueVariant), tag)
    }

    fn word(&mut self) -> Result<u32, InterfaceValidationError> {
        read_u32(self.reader, family_field(self.family, InterfaceValidationField::Value))
    }

    fn text(&mut self) -> Result<Arc<str>, InterfaceValidationError> {
        read_string(self.reader, self.context)
    }

    fn bytes(&mut self) -> Result<Arc<[u8]>, InterfaceValidationError> {
        let length = read_count(
            self.reader,
            self.limits,
            InterfaceLimit::BlobLength,
            family_field(self.family, InterfaceValidationField::Value),
        )?;

        let bytes = self.reader.read_bytes(length).map_err(map_wire_error)?;

        self.context.charge(length)?;

        Ok(bytes.into())
    }

    fn sequence<T>(
        &mut self,
        mut item: impl FnMut(&mut Self) -> Result<T, InterfaceValidationError>,
    ) -> Result<Vec<T>, InterfaceValidationError> {
        let count = read_count(
            self.reader,
            self.limits,
            InterfaceLimit::RecordCount,
            InterfaceValidationField::RecordCount,
        )?;

        let mut items = self.context.allocate_items(self.reader, count)?;

        for _ in 0..count {
            items.push(item(self)?);
        }

        Ok(items)
    }

    fn allocate(&mut self, bytes: usize) -> Result<(), InterfaceValidationError> {
        self.context.charge(bytes)
    }

    fn invalid(&mut self, defect: bray_diagnostics::DiagnosticSemanticValueDefect) -> InterfaceValidationError {
        invalid_semantic_value(family_field(self.family, InterfaceValidationField::Value), defect)
    }

    fn ty(&mut self) -> Result<InterfaceTypeId, InterfaceValidationError> {
        self.word().map(InterfaceTypeId::new)
    }

    fn constant_value(&mut self) -> Result<InterfaceConstantValueId, InterfaceValidationError> {
        self.word().map(InterfaceConstantValueId::new)
    }

    fn constant_term(&mut self) -> Result<InterfaceConstantTermId, InterfaceValidationError> {
        self.word().map(InterfaceConstantTermId::new)
    }

    fn substitution(&mut self) -> Result<InterfaceGenericSubstitutionId, InterfaceValidationError> {
        self.word().map(InterfaceGenericSubstitutionId::new)
    }

    fn trait_application(&mut self) -> Result<InterfaceTraitApplicationId, InterfaceValidationError> {
        self.word().map(InterfaceTraitApplicationId::new)
    }

    fn dependency_contract(&mut self) -> Result<crate::InterfaceDependencyContractId, InterfaceValidationError> {
        self.word().map(crate::InterfaceDependencyContractId::new)
    }

    fn callable_instance(&mut self) -> Result<InterfaceCallableInstanceId, InterfaceValidationError> {
        self.word().map(InterfaceCallableInstanceId::new)
    }

    fn implementation_instance(&mut self) -> Result<InterfaceImplementationInstanceId, InterfaceValidationError> {
        self.word().map(InterfaceImplementationInstanceId::new)
    }

    fn implementation_requirement(
        &mut self,
    ) -> Result<(InterfaceTypeId, InterfaceTraitApplicationId), InterfaceValidationError> {
        Ok((self.ty()?, InterfaceTraitApplicationId::new(self.word()?)))
    }

    fn symbol<S: bray_symbols::SemanticSymbol>(
        &mut self,
    ) -> Result<InterfaceSymbolReference, InterfaceValidationError> {
        read_symbol_reference(self.reader, self.context)
    }

    fn static_reference(&mut self) -> Result<InterfaceStaticReference, InterfaceValidationError> {
        self.value()
    }

    fn set<T: SemanticValue<Ids>>(&mut self) -> Result<Arc<[T]>, InterfaceValidationError> {
        let items = self.sequence(|decoder| decoder.value())?;

        if !is_strictly_sorted(&items) {
            return Err(self.invalid(bray_diagnostics::DiagnosticSemanticValueDefect::SetOrder));
        }

        Ok(items.into())
    }

    fn value<T: SemanticValue<Ids>>(&mut self) -> Result<T, InterfaceValidationError> {
        let (depth, family) = (self.depth, self.family);

        if T::RECURSIVE {
            self.limits.check(InterfaceLimit::SemanticTypeDepth, depth)?;
            self.depth += 1;
        }

        self.family = T::FAMILY.or(family);

        let value = T::decode(self);

        (self.depth, self.family) = (depth, family);

        value
    }
}

#[cfg(test)]
mod tests {
    use bray_diagnostics::DiagnosticSemanticValueDefect as Defect;
    use bray_symbols::{
        BorrowKind, DependencyCallInput, DependencyCallOutput, DependencyGuard, DependencyProjection,
        DependencyRequirement, DependencyRequirementKind, DependencySubject, DependencySubjectRoot, InterfaceSymbolId,
        LifecycleObligationKind, StaticInstanceKey, StaticStorageDuration, SymbolOrdinal,
    };

    use super::{decode_value, encode_value};
    use crate::semantic::codec::common::{SemanticDecodeContext, map_wire_error};
    use crate::wire::{WireEncoder, WireReader};
    use crate::{
        InterfaceCallableInstanceId, InterfaceConstantTermId, InterfaceGenericSubstitutionId, InterfaceIds,
        InterfaceImplementationInstanceId, InterfaceLimit, InterfaceStaticReference, InterfaceSymbolReference,
        InterfaceTraitApplicationId, InterfaceTypeId, InterfaceValidationError, InterfaceValidationLimits,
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

        let target =
            bray_target::TargetIdentity::try_new("x86_64-unknown-linux-gnu").expect("the fixture names a known target");

        let static_reference = InterfaceStaticReference::closed(StaticInstanceKey::new(
            symbol(4),
            substitution,
            [InterfaceImplementationInstanceId::new(5)],
            target,
        ));

        let projected = DependencySubject::new(
            DependencySubjectRoot::Parameter(SymbolOrdinal::new(0)),
            [
                DependencyProjection::ProductField(symbol(6)),
                DependencyProjection::TupleElement(SymbolOrdinal::new(1)),
                DependencyProjection::Element(InterfaceConstantTermId::new(7)),
                DependencyProjection::AnyElement,
                DependencyProjection::AddressTarget,
                DependencyProjection::NullableValue,
                DependencyProjection::UnionPayloadField { variant: symbol(12), field: symbol(8) },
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
                [DependencyCallInput::new(
                    DependencySubjectRoot::Receiver,
                    direct.iter().cloned(),
                    [],
                )],
                DependencyCallOutput::AbnormalReport,
            ),
            Requirement::result_call(InterfaceCallableInstanceId::new(16), None, [], DependencyCallOutput::Value),
        ];

        requirements.extend(direct);

        requirements
    }

    fn encode(requirements: &[Requirement]) -> WireEncoder {
        let mut encoder = WireEncoder::new();

        for requirement in requirements {
            encode_value(&mut encoder, requirement);
        }

        encoder
    }

    fn decode(bytes: &[u8], limits: InterfaceValidationLimits) -> Result<Vec<Requirement>, InterfaceValidationError> {
        let mut reader = WireReader::new(bytes);
        let mut context = SemanticDecodeContext::new(limits);
        let mut values = Vec::new();

        while reader.remaining() > 0 {
            values.push(decode_value(&mut reader, &mut context)?);
        }

        reader.finish().map_err(map_wire_error)?;

        Ok(values)
    }

    #[test]
    fn every_requirement_shape_round_trips_within_nesting_limits() {
        let requirements = every_requirement();
        let encoder = encode(&requirements);

        assert_eq!(decode(encoder.bytes(), InterfaceValidationLimits::default()), Ok(requirements));

        // Only nested requirements count toward the limit, as validation counts them.
        assert!(
            decode(
                encoder.bytes(),
                InterfaceValidationLimits::default().with_semantic_type_depth(1)
            )
            .is_ok()
        );

        assert!(matches!(
            decode(
                encoder.bytes(),
                InterfaceValidationLimits::default().with_semantic_type_depth(0)
            ),
            Err(InterfaceValidationError::ResourceLimitExceeded { limit: InterfaceLimit::SemanticTypeDepth, .. })
        ));
    }

    #[test]
    fn requirement_nesting_decodes_up_to_the_validation_limit() {
        let nested = |levels: u32| {
            (0..levels).fold(Requirement::SynchronousCleanup(InterfaceTypeId::new(0)), |requirement, _| {
                Requirement::guarded(
                    DependencyGuard::NullablePresent(subject(DependencySubjectRoot::Receiver)),
                    [requirement],
                )
            })
        };

        let limits = InterfaceValidationLimits::default().with_semantic_type_depth(200);

        for (levels, accepted) in [(200, true), (201, false)] {
            let encoder = encode(&[nested(levels)]);

            assert_eq!(decode(encoder.bytes(), limits).is_ok(), accepted, "{levels} nested levels");
        }
    }

    #[test]
    fn unknown_requirement_variants_report_the_dependency_field() {
        let encoder = encode(&[Requirement::SynchronousCleanup(InterfaceTypeId::new(0))]);

        for tag in [0, 11] {
            let mut bytes = encoder.bytes().to_vec();

            bytes[..4].copy_from_slice(&u32::to_le_bytes(tag));

            assert_eq!(
                decode(&bytes, InterfaceValidationLimits::default()),
                Err(crate::semantic::codec::invalid_discriminant(
                    crate::InterfaceValidationField::Dependency,
                    tag
                )),
            );
        }
    }

    fn words<T: bray_symbols::SemanticValue<InterfaceIds>>(value: &T) -> Vec<u32> {
        let mut encoder = WireEncoder::new();

        encode_value(&mut encoder, value);

        encoder
            .bytes()
            .as_chunks::<4>()
            .0
            .iter()
            .map(|word| u32::from_le_bytes(*word))
            .collect()
    }

    /// Wire tags define the format, so each one is pinned here. Changing one needs a format revision.
    #[test]
    fn every_variant_keeps_its_wire_tag() {
        let ty = InterfaceTypeId::new(1);
        let receiver = subject(DependencySubjectRoot::Receiver);

        let tags = |values: Vec<Vec<u32>>| values.iter().map(|words| words[0]).collect::<Vec<_>>();

        let roots = every_requirement()
            .into_iter()
            .filter_map(|requirement| match requirement {
                Requirement::Direct { subject, .. } => Some(words(&subject.subject_root())),
                _ => None,
            })
            .collect::<Vec<_>>();

        assert_eq!(tags(roots), [1, 3, 4, 5, 6, 7, 8, 9, 10]);

        assert_eq!(
            words(&DependencySubjectRoot::<InterfaceIds>::Parameter(SymbolOrdinal::new(4))),
            [2, 4]
        );

        let Requirement::SynchronousInputCleanup { subject: projected, .. } = &every_requirement()[1] else {
            unreachable!("the fixture's second requirement is an input cleanup")
        };

        assert_eq!(
            tags(projected.projections().iter().map(words).collect()),
            [1, 2, 3, 4, 5, 6, 7, 8, 9]
        );

        assert_eq!(
            tags(every_requirement().iter().take(10).map(words).collect()),
            [1, 2, 3, 4, 5, 6, 9, 9, 10, 10]
        );

        assert_eq!(words(&Requirement::variable(1, SymbolOrdinal::new(2))), [7, 1, 2]);

        assert_eq!(
            words(&Requirement::direct(receiver.clone(), DependencyRequirementKind::StorageAlive))[0],
            8
        );

        assert_eq!(
            tags(
                [
                    DependencyRequirementKind::ValueDependencies,
                    DependencyRequirementKind::StorageAlive,
                    DependencyRequirementKind::StorageInitialized,
                    DependencyRequirementKind::BorrowCapabilityActive(BorrowKind::Shared),
                    DependencyRequirementKind::ExclusiveMutationAuthority,
                    DependencyRequirementKind::ScopedCapabilityLive,
                    DependencyRequirementKind::LifecycleObligation(LifecycleObligationKind::Destruction),
                ]
                .iter()
                .map(words)
                .collect()
            ),
            [1, 2, 3, 4, 5, 6, 7]
        );

        assert_eq!(words(&DependencyGuard::NullablePresent(receiver.clone()))[0], 1);

        assert_eq!(
            words(&DependencyGuard::ActiveUnionVariant { subject: receiver, variant: symbol(0) })[0],
            2
        );

        assert_eq!(
            tags(
                [
                    DependencyCallOutput::Value,
                    DependencyCallOutput::CompletionReport,
                    DependencyCallOutput::AbnormalReport,
                    DependencyCallOutput::SynchronousCleanup,
                ]
                .iter()
                .map(words)
                .collect()
            ),
            [1, 2, 3, 4]
        );

        assert_eq!(
            tags([BorrowKind::Shared, BorrowKind::Mutable].iter().map(words).collect()),
            [1, 2]
        );

        assert_eq!(
            tags(
                [
                    LifecycleObligationKind::Destruction,
                    LifecycleObligationKind::Finalization,
                    LifecycleObligationKind::Cancellation,
                    LifecycleObligationKind::Joining,
                ]
                .iter()
                .map(words)
                .collect()
            ),
            [1, 2, 3, 4]
        );

        assert_eq!(
            tags(
                [
                    StaticStorageDuration::Product,
                    StaticStorageDuration::ExactThread
                ]
                .iter()
                .map(words)
                .collect()
            ),
            [1, 2]
        );

        assert_eq!(words(&Requirement::SynchronousCleanup(ty)), [1, 1]);
    }

    fn decode_words<T: bray_symbols::SemanticValue<InterfaceIds>>(
        words: &[u32],
    ) -> Result<T, InterfaceValidationError> {
        let bytes = words.iter().flat_map(|word| word.to_le_bytes()).collect::<Vec<_>>();
        let limits = InterfaceValidationLimits::default();

        decode_value(&mut WireReader::new(&bytes), &mut SemanticDecodeContext::new(limits))
    }

    /// The type family's tags, pinned for the same reason.
    #[test]
    fn every_type_variant_keeps_its_wire_tag() {
        use crate::InterfaceGenericArgument as Argument;
        use crate::InterfaceType as Type;

        use bray_symbols::{
            CallableAbi, CallableConstness, CallableParameterMode, CallablePhaseBehaviors, CallablePosition,
            CallableTrust,
        };

        let ty = InterfaceTypeId::new(1);
        let application = InterfaceTraitApplicationId::new(2);
        let substitution = InterfaceGenericSubstitutionId::new(3);
        let term = InterfaceConstantTermId::new(4);
        let behaviors = CallablePhaseBehaviors::synchronous(crate::test_support::callable_phase_behavior());
        let tags = |values: Vec<Vec<u32>>| values.iter().map(|words| words[0]).collect::<Vec<_>>();

        let types = [
            Type::Named { definition: symbol(5), substitution },
            Type::TypeParameter(symbol(6)),
            Type::ContextualSelf(symbol(7)),
            Type::TypeValuedMemberProjection { subject: ty, application, member: symbol(8) },
            Type::tuple([ty, ty]),
            Type::Array { element: ty, length: term },
            Type::FlexibleArray(ty),
            Type::Slice(ty),
            Type::Generator(ty),
            Type::Nullable(ty),
            Type::Borrow { kind: BorrowKind::Mutable, target: ty },
            Type::TraitView(application),
            Type::OwnedIndirection { storage: ty, target: ty },
            crate::test_support::callable_type([], ty, behaviors),
        ];

        assert_eq!(tags(types.iter().map(words).collect()), (3..=16).collect::<Vec<_>>());

        for ty in types {
            assert_eq!(decode_words(&words(&ty)), Ok(ty));
        }

        assert_eq!(
            tags([Argument::Type(ty), Argument::Constant(term)].iter().map(words).collect()),
            [1, 2]
        );

        assert_eq!(
            tags(
                [CallableAbi::Bray, CallableAbi::C, CallableAbi::System]
                    .iter()
                    .map(words)
                    .collect()
            ),
            [1, 2, 3]
        );

        assert_eq!(
            tags(
                [CallableConstness::Runtime, CallableConstness::Constant]
                    .iter()
                    .map(words)
                    .collect()
            ),
            [1, 2]
        );

        assert_eq!(
            tags([CallableTrust::Safe, CallableTrust::Trusted].iter().map(words).collect()),
            [1, 2]
        );

        assert_eq!(
            tags(
                [
                    CallablePosition::NamedOnly,
                    CallablePosition::PositionalOrNamed
                ]
                .iter()
                .map(words)
                .collect()
            ),
            [1, 2]
        );

        assert_eq!(
            tags(
                [
                    CallableParameterMode::Immutable,
                    CallableParameterMode::Mutable
                ]
                .iter()
                .map(words)
                .collect()
            ),
            [1, 2]
        );
    }

    #[test]
    fn types_that_no_interface_can_hold_are_rejected() {
        use bray_symbols::CallableParameterName;

        let malformed = Err(crate::semantic::codec::common::invalid_semantic_value(
            crate::InterfaceValidationField::Type,
            Defect::TypeNotPortable,
        ));

        for ty in [
            crate::InterfaceType::Error,
            crate::InterfaceType::ExactInteger { bits: std::num::NonZeroU16::MIN, signed: true },
        ] {
            assert_eq!(decode_words::<crate::InterfaceType>(&words(&ty)), malformed);
        }

        // The length of an empty name.
        assert_eq!(
            decode_words::<CallableParameterName>(&[0]),
            Err(crate::semantic::codec::common::invalid_semantic_value(
                crate::InterfaceValidationField::Value,
                Defect::EmptySymbolName
            ))
        );
    }

    /// The constant family's tags, pinned for the same reason.
    #[test]
    fn every_constant_variant_keeps_its_wire_tag() {
        use crate::{InterfaceConstantTerm as Term, InterfaceConstantValueKind as Value};

        use bray_symbols::{
            CallImplementation, ConstantBinaryOperation as Binary, ConstantProjection, ConstantUnaryOperation as Unary,
            IntegerConstant, IntegerSign, PredicateInstanceData, RealConstantBits, TargetSizedIntegerType,
        };

        let ty = InterfaceTypeId::new(1);
        let application = InterfaceTraitApplicationId::new(2);
        let substitution = InterfaceGenericSubstitutionId::new(3);
        let term = InterfaceConstantTermId::new(4);
        let value = crate::InterfaceConstantValueId::new(5);
        let integer = IntegerConstant::new(IntegerSign::Negative, [1, 2, 3, 4]);
        let real = RealConstantBits::Binary32(0x8000_0001);
        let tags = |values: Vec<Vec<u32>>| values.iter().map(|words| words[0]).collect::<Vec<_>>();

        let values = [
            Value::Boolean(true),
            Value::Character('b'),
            Value::Integer(integer.clone()),
            Value::Real(real),
            Value::Complex { real, imaginary: real },
            Value::String("bray".into()),
            Value::Unit,
            Value::NullableAbsent,
            Value::NullablePresent(value),
            Value::Tuple([value].into()),
            Value::Array([value].into()),
            Value::Product([(symbol(6), value)].into()),
            Value::Union {
                variant: symbol(7),
                fields: [(symbol(8), value)].into(),
            },
        ];

        assert_eq!(
            tags(values.iter().map(words).collect()),
            [2, 3, 4, 5, 6, 7, 10, 11, 12, 13, 14, 15, 16]
        );

        for value in values {
            assert_eq!(decode_words(&words(&value)), Ok(value));
        }

        let terms = [
            Term::Typed { term, ty },
            Term::Value(value),
            Term::IntegerLiteral { ty: TargetSizedIntegerType::Usize, value: integer },
            Term::Parameter(symbol(9)),
            Term::CallableArgument(SymbolOrdinal::new(10)),
            Term::TargetProperty(symbol(11)),
            Term::Unary { operation: Unary::Negate, operand: term },
            Term::Binary { operation: Binary::Add, left: term, right: term },
            Term::Conversion { operand: term, target: ty },
            Term::VariantTest { subject: term, variant: symbol(12) },
            Term::NullablePresent(term),
            Term::Tuple([term].into()),
            Term::Array([term].into()),
            Term::RepeatedArray { value: term, count: term },
            Term::Product([(symbol(13), term)].into()),
            Term::Union {
                variant: symbol(14),
                fields: [(symbol(15), term)].into(),
            },
            Term::TraitConstant { requirement: (ty, application), member: symbol(16) },
            Term::DefinitionApplication {
                definition: symbol(17),
                substitution,
                selected_implementation: None,
            },
            Term::Call {
                callable: InterfaceCallableInstanceId::new(18),
                implementation: Some(CallImplementation::Selected(InterfaceImplementationInstanceId::new(19))),
                implementation_witnesses: [].into(),
                arguments: [term].into(),
            },
            Term::PredicateCall {
                predicate: PredicateInstanceData::new(symbol(20), substitution),
                arguments: [term].into(),
            },
            Term::Projection(ConstantProjection::new(term, crate::InterfaceConstantProjection::NullableValue)),
            Term::Unnamed { ordinal: SymbolOrdinal::new(21), ty },
        ];

        assert_eq!(tags(terms.iter().map(words).collect()), (1..=22).collect::<Vec<_>>());

        let implementations: [CallImplementation<InterfaceIds>; 2] = [
            CallImplementation::Selected(InterfaceImplementationInstanceId::new(19)),
            CallImplementation::Required((ty, application)),
        ];

        assert_eq!(tags(implementations.iter().map(words).collect()), [1, 2]);

        for implementation in implementations {
            assert_eq!(decode_words(&words(&implementation)), Ok(implementation));
        }

        for term in terms {
            assert_eq!(decode_words(&words(&term)), Ok(term));
        }

        assert_eq!(
            tags(
                [TargetSizedIntegerType::Isize, TargetSizedIntegerType::Usize]
                    .iter()
                    .map(words)
                    .collect()
            ),
            [1, 2]
        );

        assert_eq!(
            tags(
                [
                    Unary::Identity,
                    Unary::Negate,
                    Unary::LogicalNot,
                    Unary::BitwiseNot,
                    Unary::PredicateTrust,
                    Unary::BorrowObservation,
                    Unary::DescriptorObservation,
                    Unary::ValueDescriptorObservation,
                    Unary::EntryCondition,
                    Unary::OwnerObservation,
                ]
                .iter()
                .map(words)
                .collect()
            ),
            (1..=10).collect::<Vec<_>>()
        );

        assert_eq!(
            tags(
                [
                    Binary::Add,
                    Binary::Subtract,
                    Binary::Multiply,
                    Binary::Divide,
                    Binary::Remainder,
                    Binary::Exponentiate,
                    Binary::LogicalAnd,
                    Binary::LogicalOr,
                    Binary::BitwiseAnd,
                    Binary::BitwiseOr,
                    Binary::BitwiseXor,
                    Binary::ShiftLeft,
                    Binary::ShiftRight,
                    Binary::Equal,
                    Binary::NotEqual,
                    Binary::Less,
                    Binary::LessOrEqual,
                    Binary::Greater,
                    Binary::GreaterOrEqual,
                    Binary::Same,
                ]
                .iter()
                .map(words)
                .collect()
            ),
            (1..=20).collect::<Vec<_>>()
        );
    }

    #[test]
    fn malformed_union_tags_report_the_constant_field() {
        let field = crate::InterfaceValidationField::Constant;

        // The sign is neither positive nor negative.
        assert_eq!(
            decode_words::<bray_symbols::IntegerConstant>(&[2, 0]),
            Err(crate::semantic::codec::invalid_discriminant(field, 2)),
        );

        // A negative zero.
        assert_eq!(
            decode_words::<bray_symbols::IntegerConstant>(&[1, 0]),
            Err(crate::semantic::codec::common::invalid_semantic_value(
                field,
                Defect::IntegerNegativeZero
            )),
        );
    }

    #[test]
    fn constants_that_no_interface_can_hold_are_rejected() {
        type Value = crate::InterfaceConstantValueKind;

        let static_reference = InterfaceStaticReference::closed(StaticInstanceKey::new(
            symbol(4),
            InterfaceGenericSubstitutionId::new(3),
            [],
            bray_target::TargetIdentity::try_new("x86_64-unknown-linux-gnu").expect("the fixture names a known target"),
        ));

        for (words, defect) in [
            (words(&Value::Error), Defect::ConstantValueNotPortable),
            (words(&Value::StaticAddress(static_reference)), Defect::ConstantValueNotPortable),
            (
                words(&Value::Borrowed(crate::InterfaceConstantValueId::new(5))),
                Defect::ConstantValueNotPortable,
            ),
            // A negative zero.
            (vec![4, 1, 0], Defect::IntegerNegativeZero),
            // An integer with a leading zero byte.
            (vec![4, 0, 4, 0x0101_0100], Defect::IntegerLeadingZero),
            // A real number whose length matches no format.
            (vec![5, 3, 0], Defect::RealConstantWidth),
        ] {
            assert_eq!(
                decode_words::<Value>(&words),
                Err(crate::semantic::codec::common::invalid_semantic_value(
                    crate::InterfaceValidationField::Constant,
                    defect
                )),
            );
        }
    }

    /// The callable contract family's tags, pinned for the same reason.
    #[test]
    fn every_contract_variant_keeps_its_wire_tag() {
        use bray_symbols::{
            CallableContractClauseKind, CallableContractClauseValue, CallableExecutionObligation,
            CallableExecutionOrigin, CallableExecutionTarget, CheckedConstraintKind, CurrentRunCancellation,
            ExecutionProperty, PredicateDomain, PredicateSemanticSummary,
        };

        type Obligation = CallableExecutionObligation<SymbolOrdinal>;
        type Constraint = CheckedConstraintKind<InterfaceIds>;
        type Clause = CallableContractClauseValue<InterfaceIds>;
        type Target = CallableExecutionTarget<InterfaceIds>;

        let ty = InterfaceTypeId::new(1);
        let application = InterfaceTraitApplicationId::new(2);
        let callable = InterfaceCallableInstanceId::new(3);
        let predicate = PredicateSemanticSummary::new(crate::InterfaceDependencyContractId::new(4));
        let ordinal = SymbolOrdinal::new(5);
        let tags = |values: Vec<Vec<u32>>| values.iter().map(|words| words[0]).collect::<Vec<_>>();

        assert_eq!(
            tags([ExecutionProperty::Pure, ExecutionProperty::Total].iter().map(words).collect()),
            [1, 2]
        );

        assert_eq!(
            tags(
                [
                    PredicateDomain::Value,
                    PredicateDomain::Trusted,
                    PredicateDomain::Execution,
                ]
                .iter()
                .map(words)
                .collect()
            ),
            [1, 2, 3]
        );

        assert_eq!(
            tags(
                [
                    CallableContractClauseKind::Requires,
                    CallableContractClauseKind::Ensures,
                    CallableContractClauseKind::Static,
                ]
                .iter()
                .map(words)
                .collect()
            ),
            [1, 2, 3]
        );

        assert_eq!(
            tags(
                [
                    Clause::Predicate(predicate),
                    Clause::TraitSatisfaction { subject: ty, application },
                ]
                .iter()
                .map(words)
                .collect()
            ),
            [1, 2]
        );

        assert_eq!(
            tags(
                [
                    Constraint::Predicate(predicate),
                    Constraint::TraitSatisfaction { subject: ty, application },
                    Constraint::TypeEquality { left: ty, right: ty },
                ]
                .iter()
                .map(words)
                .collect()
            ),
            [1, 2, 3]
        );

        assert_eq!(
            tags(
                [
                    CurrentRunCancellation::NotEntered,
                    CurrentRunCancellation::MayEnter,
                ]
                .iter()
                .map(words)
                .collect()
            ),
            [1, 2]
        );

        assert_eq!(
            tags(
                [
                    Obligation::Property(ExecutionProperty::Pure, None),
                    Obligation::Observation,
                    Obligation::Termination,
                    Obligation::FiniteIteration,
                    Obligation::Postcondition(ordinal),
                ]
                .iter()
                .map(words)
                .collect()
            ),
            [1, 2, 3, 4, 5]
        );

        assert_eq!(
            tags(
                [
                    CallableExecutionOrigin::CheckedBody,
                    CallableExecutionOrigin::ForeignAssertion,
                    CallableExecutionOrigin::Requirement,
                    CallableExecutionOrigin::CompilerIntrinsic,
                ]
                .iter()
                .map(words)
                .collect()
            ),
            [1, 2, 3, 4]
        );

        assert_eq!(
            tags(
                [
                    Target::Callable(callable),
                    Target::Requirement { callable, requirement: (ty, application) },
                    Target::Indirect(ty),
                ]
                .iter()
                .map(words)
                .collect()
            ),
            [1, 2, 3]
        );
    }

    #[test]
    fn inconsistent_callable_contracts_are_rejected() {
        use bray_symbols::{
            CallableContractClause, CallableContractClauseKind, CallableContractSet, CallablePhaseBehavior,
            PredicateSemanticSummary,
        };

        let dependency = crate::InterfaceDependencyContractId::new(4);

        let clause = CallableContractClause::new(
            SymbolOrdinal::new(0),
            CallableContractClauseKind::Requires,
            PredicateSemanticSummary::new(dependency),
        );

        let contract = CallableContractSet::new([clause], CallablePhaseBehavior::empty(dependency), None);
        let valid = words(&contract);

        assert_eq!(decode_words(&valid), Ok(contract));

        // No execution domains or evidence, then one clause of ordinal, kind, tag and predicate.
        assert_eq!(valid[..7], [0, 0, 1, 0, 1, 1, 4]);

        for (word, value, defect) in [
            // A postcondition among the preconditions.
            (4, 2, Defect::ContractClauseRole),
            // A clause whose predicate the invocation phase does not retain.
            (6, 5, Defect::ContractPhasePredicates),
        ] {
            let mut words = valid.clone();

            words[word] = value;

            assert_eq!(
                decode_words::<CallableContractSet<InterfaceIds>>(&words),
                Err(crate::semantic::codec::common::invalid_semantic_value(
                    crate::InterfaceValidationField::Dependency,
                    defect
                ))
            );
        }
    }

    /// The contract outcome family's tags, pinned for the same reason.
    #[test]
    fn every_outcome_variant_keeps_its_wire_tag() {
        use bray_symbols::{
            CapturedValueOperation, CapturedValueTemplate, DependencyBorrowRelation, DependencyFailureKind,
            DependencyMutationKind, DependencyOwnedResult, DependencyOwnedTransfer, DependencyReferenceKind,
            DependencyReferenceProvenance,
        };

        type Template =
            <CapturedValueTemplate as bray_symbols::SemanticValue<bray_symbols::SymbolIds>>::Mapped<InterfaceIds>;

        type Effect = crate::InterfaceStorageEffect;
        type Mutation = DependencyMutationKind<InterfaceTypeId>;
        type Owned = DependencyOwnedResult<crate::InterfaceConstantProjection, InterfaceConstantTermId>;
        type Constant = crate::InterfaceConstantProjection;

        let ty = InterfaceTypeId::new(1);
        let term = InterfaceConstantTermId::new(2);
        let receiver = subject(DependencySubjectRoot::Receiver);
        let field = DependencyProjection::NullableValue;

        let tags = |values: Vec<Vec<u32>>| values.iter().map(|words| words[0]).collect::<Vec<_>>();

        assert_eq!(
            tags(
                [
                    CapturedValueOperation::Select(field.clone()),
                    CapturedValueOperation::OwningStorage(field.clone()),
                    CapturedValueOperation::Read,
                    CapturedValueOperation::Reference,
                    CapturedValueOperation::Owned,
                    CapturedValueOperation::Scalar,
                    CapturedValueOperation::Inline,
                    CapturedValueOperation::Present,
                    CapturedValueOperation::Add,
                    CapturedValueOperation::Subtract,
                    CapturedValueOperation::EmptyPrefix,
                    CapturedValueOperation::Append,
                    CapturedValueOperation::Last,
                    CapturedValueOperation::Remainder,
                ]
                .iter()
                .map(words)
                .collect()
            ),
            (1..=14).collect::<Vec<_>>()
        );

        let static_reference = InterfaceStaticReference::closed(StaticInstanceKey::new(
            symbol(4),
            InterfaceGenericSubstitutionId::new(3),
            [],
            bray_target::TargetIdentity::try_new("x86_64-unknown-linux-gnu").expect("the fixture names a known target"),
        ));

        assert_eq!(
            tags(
                [
                    Template::Input(term),
                    Template::Data(term),
                    Template::Static(static_reference),
                    Template::Deferred { alternatives: [].into(), unknown: true },
                    Template::Unknown,
                    Template::Operation(CapturedValueOperation::Read, [Template::Unknown].into()),
                    Template::Tagged(symbol(5), Template::Unknown.into()),
                    Template::Aggregate { base: Template::Unknown.into(), fields: [].into() },
                ]
                .iter()
                .map(words)
                .collect()
            ),
            [1, 2, 3, 4, 5, 6, 7, 8]
        );

        assert_eq!(
            tags(
                [
                    DependencyFailureKind::Panic,
                    DependencyFailureKind::Cancellation
                ]
                .iter()
                .map(words)
                .collect()
            ),
            [1, 2]
        );

        assert_eq!(
            tags(
                [
                    Mutation::Atomic,
                    Mutation::Escape,
                    Mutation::Write,
                    Mutation::Replace(ty),
                    Mutation::Clear,
                    Mutation::Dispose(ty),
                    Mutation::Cleanup(ty),
                    Mutation::DisposeCaptured { ty, include_inline: false },
                    Mutation::Consume,
                    Mutation::Discharge(ty),
                    Mutation::Retire,
                ]
                .iter()
                .map(words)
                .collect()
            ),
            (1..=11).collect::<Vec<_>>()
        );

        let direct = Effect::Direct {
            addressed: true,
            subject: receiver.clone(),
            access_type: None,
            kind: Mutation::Retire,
        };

        let invocation = bray_symbols::DependencyEffectInvocation {
            callable: InterfaceCallableInstanceId::new(6),
            requirement: (ty, InterfaceTraitApplicationId::new(7)),
            inputs: [].into(),
        };

        assert_eq!(
            tags(
                [
                    Effect::Invocation(invocation.into()),
                    Effect::OrderedRetirement {
                        retirement: direct.clone().into(),
                        discharged: [].into()
                    },
                    Effect::Atomic,
                    Effect::Ambient,
                    Effect::Unknown,
                    Effect::Escape,
                    Effect::UnboundedMutation {
                        kind: Mutation::Write,
                        access_type: None,
                        ambient: false
                    },
                    direct,
                    Effect::Indirect {
                        addressed: false,
                        reference: receiver.clone(),
                        reads: [].into(),
                        projections: [].into(),
                        access_type: None,
                        kind: Mutation::Write,
                    },
                ]
                .iter()
                .map(words)
                .collect()
            ),
            [1, 2, 3, 4, 5, 6, 7, 8, 9]
        );

        let transfer = Owned::Transfer(DependencyOwnedTransfer::new(term, []));

        assert_eq!(
            tags(
                [
                    transfer.clone(),
                    Owned::All([].into()),
                    Owned::Choice([].into()),
                    Owned::case(term, transfer),
                ]
                .iter()
                .map(words)
                .collect()
            ),
            [1, 2, 3, 4]
        );

        assert_eq!(
            tags(
                [
                    Constant::TupleElement(SymbolOrdinal::new(0)),
                    Constant::ArrayElement(term),
                    Constant::ArrayElementOrdinal(SymbolOrdinal::new(0)),
                    Constant::ArraySlice { lower: None, upper: None },
                    Constant::ProductField(symbol(8)),
                    Constant::UnionPayloadField { variant: symbol(12), field: symbol(9) },
                    Constant::NullableValue,
                ]
                .iter()
                .map(words)
                .collect()
            ),
            [1, 2, 3, 4, 5, 6, 7]
        );

        let kind = DependencyReferenceKind::Borrow;

        assert_eq!(
            tags(
                [
                    DependencyReferenceKind::Borrow,
                    DependencyReferenceKind::Address
                ]
                .iter()
                .map(words)
                .collect()
            ),
            [1, 2]
        );

        assert_eq!(
            tags(
                [
                    DependencyReferenceProvenance::Exact,
                    DependencyReferenceProvenance::Alternatives,
                    DependencyReferenceProvenance::InputRegions,
                ]
                .iter()
                .map(words)
                .collect()
            ),
            [1, 2, 3]
        );

        // The reference source leads each relation's encoding.
        assert_eq!(
            tags(
                [
                    DependencyBorrowRelation::new(Some(receiver.clone()), receiver.clone(), kind),
                    DependencyBorrowRelation::new(None, receiver.clone(), kind),
                    DependencyBorrowRelation::new_backing_region(receiver.clone(), kind),
                    DependencyBorrowRelation::new_allocation(
                        receiver.clone(),
                        receiver.clone(),
                        DependencyReferenceKind::Address
                    ),
                    DependencyBorrowRelation::new_empty(receiver.clone(), kind),
                    DependencyBorrowRelation::new_no_payload(receiver, kind),
                ]
                .iter()
                .map(words)
                .collect()
            ),
            [1, 2, 3, 4, 5, 6]
        );
    }
}
