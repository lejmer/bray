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
        Some(SemanticFamily::Behavior) => InterfaceValidationField::Dependency,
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

/// Reads semantic values within the artifact's count and allocation limits.
struct WireValueDecoder<'a, 'bytes> {
    reader: &'a mut WireReader<'bytes>,
    limits: InterfaceValidationLimits,
    context: &'a mut SemanticDecodeContext,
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
        let family = self.family;

        self.family = T::FAMILY.or(family);

        let value = T::decode(self);

        self.family = family;

        value
    }
}

#[cfg(test)]
mod tests {
    use bray_diagnostics::DiagnosticSemanticValueDefect as Defect;
    use bray_symbols::{BorrowKind, InterfaceSymbolId, StaticInstanceKey, StaticStorageDuration, SymbolOrdinal};

    use super::{decode_value, encode_value};
    use crate::semantic::codec::common::SemanticDecodeContext;
    use crate::wire::{WireEncoder, WireReader};
    use crate::{
        InterfaceCallableInstanceId, InterfaceConstantTermId, InterfaceGenericSubstitutionId, InterfaceIds,
        InterfaceImplementationInstanceId, InterfaceStaticReference, InterfaceSymbolReference,
        InterfaceTraitApplicationId, InterfaceTypeId, InterfaceValidationError, InterfaceValidationLimits,
    };

    fn symbol(raw: u32) -> InterfaceSymbolReference {
        InterfaceSymbolReference::Local(InterfaceSymbolId::new(raw))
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
        let tags = |values: Vec<Vec<u32>>| values.iter().map(|words| words[0]).collect::<Vec<_>>();

        assert_eq!(
            tags([BorrowKind::Shared, BorrowKind::Mutable].iter().map(words).collect()),
            [1, 2]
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
            CallImplementation, ConstantBinaryOperation as Binary, ConstantCallable, ConstantCode, ConstantProjection,
            ConstantUnaryOperation as Unary, IntegerConstant, IntegerSign, PredicateInstanceData, RealConstantBits,
            TargetSizedIntegerType,
        };

        let ty = InterfaceTypeId::new(1);
        let application = InterfaceTraitApplicationId::new(2);
        let substitution = InterfaceGenericSubstitutionId::new(3);
        let term = InterfaceConstantTermId::new(4);
        let value = crate::InterfaceConstantValueId::new(5);
        let integer = IntegerConstant::new(IntegerSign::Negative, [1, 2, 3, 4]);
        let real = RealConstantBits::Binary32(0x8000_0001);
        let tags = |values: Vec<Vec<u32>>| values.iter().map(|words| words[0]).collect::<Vec<_>>();

        let code = ConstantCode {
            owner: symbol(23),
            ordinal: 24,
            ty,
            substitution,
            subject: Some(ty),
        };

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
            Value::Callable(ConstantCallable::Declaration {
                callable: InterfaceCallableInstanceId::new(9),
                implementation: Some(InterfaceImplementationInstanceId::new(10)),
            }),
            Value::Callable(ConstantCallable::Code(code.clone())),
        ];

        assert_eq!(
            tags(values.iter().map(words).collect()),
            [2, 3, 4, 5, 6, 7, 10, 11, 12, 13, 14, 15, 16, 18, 18]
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
            Term::DefaultValue {
                provider: symbol(22),
                substitution,
                implementation: None,
                implementation_witnesses: [].into(),
                arguments: [term].into(),
            },
            Term::Every {
                position: SymbolOrdinal::new(23),
                ty,
                start: term,
                end: term,
                condition: term,
            },
            Term::Position { position: SymbolOrdinal::new(24), ty },
            Term::Code(code),
        ];

        assert_eq!(tags(terms.iter().map(words).collect()), (1..=26).collect::<Vec<_>>());

        let on_a_type = PredicateInstanceData::new(symbol(20), substitution).with_requirement(Some((ty, application)));

        assert_eq!(decode_words(&words(&on_a_type)), Ok(on_a_type));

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
            CallableContractClauseKind, CallableContractClauseValue, CheckedConstraintKind, ExecutionProperty,
            PredicateDomain, PredicateSemanticSummary,
        };

        type Constraint = CheckedConstraintKind<InterfaceIds>;
        type Clause = CallableContractClauseValue<InterfaceIds>;

        let ty = InterfaceTypeId::new(1);
        let application = InterfaceTraitApplicationId::new(2);
        let predicate = PredicateSemanticSummary::new();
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
                    PredicateDomain::Storage,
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
    }

    #[test]
    fn inconsistent_callable_contracts_are_rejected() {
        use bray_symbols::{
            CallableContractClause, CallableContractClauseKind, CallableContractSet, CallablePhaseBehavior,
            PredicateSemanticSummary,
        };

        let clause = CallableContractClause::new(
            SymbolOrdinal::new(0),
            CallableContractClauseKind::Requires,
            PredicateSemanticSummary::new(),
        );

        let contract = CallableContractSet::new([clause], CallablePhaseBehavior::empty(), None);
        let valid = words(&contract);

        assert_eq!(decode_words(&valid), Ok(contract));

        // No execution domains, no contracts under static guards and no calls through constraints, then one clause of
        // ordinal, kind, tag and the predicate's absent condition and domain.
        assert_eq!(valid[..9], [0, 0, 0, 1, 0, 1, 1, 0, 1]);

        for (word, value, defect) in [
            // A postcondition among the preconditions.
            (5, 2, Defect::ContractClauseRole),
            // A clause whose predicate the invocation phase does not retain.
            (8, 2, Defect::ContractPhasePredicates),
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
}
