use std::sync::Arc;

use bray_base::{shared_slice, shared_str};

use bray_symbols_derive::SemanticValue;

use crate::{
    AnyConstantDefinitionId, ConstantSymbolId, GenericConstParameterSymbolId, SemanticIds, StructFieldSymbolId,
    SymbolIds, SymbolOrdinal, TraitConstantMemberSymbolId, UnionPayloadFieldSymbolId, UnionVariantSymbolId,
};

use super::{CallableInstanceId, ConstantTermId, ConstantValueId, ImplementationInstanceId, TypeId};

/// Sign retained by an arbitrary-width normalized integer constant.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum IntegerSign {
    /// Zero or a positive integer.
    NonNegative,
    /// A negative non-zero integer.
    Negative,
}

/// A language-defined integer type whose width comes from the selected target.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
pub enum TargetSizedIntegerType {
    /// The signed machine-sized integer type.
    #[semantic(tag = 1)]
    Isize,
    /// The unsigned machine-sized integer type.
    #[semantic(tag = 2)]
    Usize,
}

/// A host-independent arbitrary-width normalized integer constant.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct IntegerConstant {
    sign: IntegerSign,
    magnitude: Arc<[u8]>,
}

impl IntegerConstant {
    /// Returns the number of significant bits in the unsigned magnitude, or zero for zero.
    pub fn magnitude_bits(&self) -> usize {
        self.magnitude.first().map_or(0, |first| {
            self.magnitude.len() * 8
                - usize::try_from(first.leading_zeros()).expect("one byte's bit count fits the host")
        })
    }

    /// Creates a nonnegative integer from an unsigned 64-bit value.
    pub fn from_u64(value: u64) -> Self {
        Self::new(IntegerSign::NonNegative, value.to_be_bytes())
    }

    /// Creates a canonical integer from a sign and big-endian unsigned magnitude.
    pub fn new(sign: IntegerSign, magnitude: impl IntoIterator<Item = u8>) -> Self {
        let magnitude: Vec<_> = magnitude.into_iter().skip_while(|byte| *byte == 0).collect();

        let sign = if magnitude.is_empty() {
            IntegerSign::NonNegative
        } else {
            sign
        };

        Self { sign, magnitude: shared_slice(magnitude) }
    }

    /// Reads a canonical sign and magnitude, rejecting leading zero bytes and negative zero.
    pub(super) fn from_canonical(
        negative: bool,
        magnitude: Arc<[u8]>,
    ) -> Result<Self, bray_diagnostics::DiagnosticSemanticValueDefect> {
        match magnitude.first() {
            Some(0) => return Err(bray_diagnostics::DiagnosticSemanticValueDefect::IntegerLeadingZero),
            None if negative => return Err(bray_diagnostics::DiagnosticSemanticValueDefect::IntegerNegativeZero),
            Some(_) | None => {}
        }

        Ok(Self {
            sign: if negative {
                IntegerSign::Negative
            } else {
                IntegerSign::NonNegative
            },
            magnitude,
        })
    }

    /// Returns the exact additive inverse, preserving canonical zero.
    pub fn negated(&self) -> Self {
        let sign = if self.is_zero() || self.sign == IntegerSign::Negative {
            IntegerSign::NonNegative
        } else {
            IntegerSign::Negative
        };

        Self { sign, magnitude: Arc::clone(&self.magnitude) }
    }

    /// Returns this integer's canonical sign.
    pub const fn sign(&self) -> IntegerSign {
        self.sign
    }

    /// Returns the canonical big-endian unsigned magnitude without leading zero bytes.
    pub fn magnitude(&self) -> &[u8] {
        &self.magnitude
    }

    /// Returns whether this integer is zero.
    pub fn is_zero(&self) -> bool {
        self.magnitude.is_empty()
    }

    /// Returns whether this integer is greater than zero.
    pub fn is_positive(&self) -> bool {
        self.sign == IntegerSign::NonNegative && !self.is_zero()
    }

    /// Converts this value to an unsigned 64-bit integer when representable.
    pub fn to_u64(&self) -> Option<u64> {
        self.to_u128().and_then(|value| u64::try_from(value).ok())
    }

    /// Converts this value to an unsigned 128-bit integer when representable.
    pub fn to_u128(&self) -> Option<u128> {
        if self.sign != IntegerSign::NonNegative {
            return None;
        }

        self.magnitude
            .iter()
            .try_fold(0_u128, |value, byte| value.checked_mul(256)?.checked_add(u128::from(*byte)))
    }
}

/// Exact selected runtime-format bits for a real constant.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum RealConstantBits {
    /// IEEE binary16 bits.
    Binary16(u16),
    /// IEEE binary32 bits.
    Binary32(u32),
    /// IEEE binary64 bits.
    Binary64(u64),
    /// IEEE binary128 bits in canonical big-endian byte order.
    Binary128([u8; 16]),
}

impl RealConstantBits {
    /// Returns the value with the other sign.
    pub fn negated(self) -> Self {
        match self {
            Self::Binary16(bits) => Self::Binary16(bits ^ (1 << 15)),
            Self::Binary32(bits) => Self::Binary32(bits ^ (1 << 31)),
            Self::Binary64(bits) => Self::Binary64(bits ^ (1 << 63)),
            Self::Binary128(mut bytes) => {
                bytes[0] ^= 1 << 7;

                Self::Binary128(bytes)
            }
        }
    }

    /// Returns the bits in big-endian byte order. Their length identifies the format.
    pub fn to_be_bytes(self) -> Vec<u8> {
        match self {
            Self::Binary16(bits) => bits.to_be_bytes().to_vec(),
            Self::Binary32(bits) => bits.to_be_bytes().to_vec(),
            Self::Binary64(bits) => bits.to_be_bytes().to_vec(),
            Self::Binary128(bits) => bits.to_vec(),
        }
    }

    /// Reads bits that [`Self::to_be_bytes`] wrote.
    pub(super) fn from_be_bytes(bytes: &[u8]) -> Option<Self> {
        if let Ok(bits) = bytes.try_into() {
            Some(Self::Binary16(u16::from_be_bytes(bits)))
        } else if let Ok(bits) = bytes.try_into() {
            Some(Self::Binary32(u32::from_be_bytes(bits)))
        } else if let Ok(bits) = bytes.try_into() {
            Some(Self::Binary64(u64::from_be_bytes(bits)))
        } else {
            bytes.try_into().ok().map(Self::Binary128)
        }
    }

    /// Encodes raw IEEE bits for the selected real representation, rejecting excess bits.
    pub fn from_bits(role: bray_compiler_known::RepresentationRole, bits: u128) -> Option<Self> {
        use bray_compiler_known::RepresentationRole;

        match role {
            RepresentationRole::ScalarR16 => u16::try_from(bits).ok().map(Self::Binary16),
            RepresentationRole::ScalarR32 => u32::try_from(bits).ok().map(Self::Binary32),
            RepresentationRole::ScalarR64 => u64::try_from(bits).ok().map(Self::Binary64),
            RepresentationRole::ScalarR128 => Some(Self::Binary128(bits.to_be_bytes())),
            _ => None,
        }
    }
}

/// The closed payload of one typed constant-evaluation value.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
#[semantic(family = Constant, check = validate)]
pub enum ConstantValueKind<I: SemanticIds = SymbolIds> {
    /// The single canonical recovery value.
    #[semantic(tag = 1)]
    Error,
    /// A Boolean value.
    #[semantic(tag = 2)]
    Boolean(bool),
    /// A Unicode scalar value.
    #[semantic(tag = 3)]
    Character(char),
    /// A normalized arbitrary-width integer value.
    #[semantic(tag = 4)]
    Integer(IntegerConstant),
    /// A selected-format real value.
    #[semantic(tag = 5)]
    Real(RealConstantBits),
    /// A selected-format complex value.
    #[semantic(tag = 6)]
    Complex {
        /// Real component bits.
        real: RealConstantBits,
        /// Imaginary component bits.
        imaginary: RealConstantBits,
    },
    /// Canonical string content.
    #[semantic(tag = 7)]
    String(Arc<str>),
    /// A shared address of one selected static instance in a static initializer.
    #[semantic(tag = 8)]
    StaticAddress(crate::StaticReferenceSelection<I>),
    /// A shared immutable observation used during evaluation, never materialized as stored data.
    #[semantic(tag = 9)]
    Borrowed(I::ConstantValue),
    /// The unit value.
    #[semantic(tag = 10)]
    Unit,
    /// Nullable absence.
    #[semantic(tag = 11)]
    NullableAbsent,
    /// Nullable presence around a constant child value.
    #[semantic(tag = 12)]
    NullablePresent(I::ConstantValue),
    /// An ordered tuple value.
    #[semantic(tag = 13)]
    Tuple(Arc<[I::ConstantValue]>),
    /// An ordered array value.
    #[semantic(tag = 14)]
    Array(Arc<[I::ConstantValue]>),
    /// Ordered fields of a product value.
    #[expect(
        clippy::type_complexity,
        reason = "the SemanticValue derive reads the structure of this variant from its spelled type, so an alias would hide it"
    )]
    #[semantic(tag = 15)]
    Product(Arc<[(I::Symbol<StructFieldSymbolId>, I::ConstantValue)]>),
    /// An active union variant and its ordered payload values.
    #[semantic(tag = 16)]
    Union {
        /// Exact active variant.
        variant: I::Symbol<UnionVariantSymbolId>,
        /// Ordered payload values.
        #[expect(
            clippy::type_complexity,
            reason = "the SemanticValue derive reads the structure of this field from its spelled type, so an alias would hide it"
        )]
        fields: Arc<[(I::Symbol<UnionPayloadFieldSymbolId>, I::ConstantValue)]>,
    },
    /// The storage that a mutable borrow names while an evaluation runs, never materialized as stored data.
    #[semantic(tag = 17)]
    Place {
        /// The number of the variable in the memory of the evaluation.
        cell: u32,
        /// The way from the variable to the part that is borrowed.
        path: Arc<[ConstantPlaceStep<I>]>,
    },
    /// A raw pointer that addresses nothing.
    #[semantic(tag = 18)]
    NullPointer,
}

/// One step from a place to a part of it.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
pub enum ConstantPlaceStep<I: SemanticIds = SymbolIds> {
    /// A field of a struct.
    #[semantic(tag = 1)]
    StructField(I::Symbol<StructFieldSymbolId>),
    /// A payload field of the active variant of a union.
    #[semantic(tag = 2)]
    UnionPayloadField(I::Symbol<UnionPayloadFieldSymbolId>),
    /// An element of a tuple.
    #[semantic(tag = 3)]
    TupleElement(crate::SymbolOrdinal),
    /// The value of a nullable value that is present.
    #[semantic(tag = 4)]
    NullableValue,
    /// An element of an array.
    #[semantic(tag = 5)]
    Element(u64),
    /// Consecutive elements of an array. No other step follows it.
    #[semantic(tag = 6)]
    Elements {
        /// The first element.
        start: u64,
        /// How many elements there are.
        count: u64,
    },
}

impl<I: SemanticIds> ConstantValueKind<I> {
    /// Returns whether a package interface can hold this value. Recovery values, addresses, places and
    /// evaluation-time observations stay inside one compilation.
    pub const fn is_portable(&self) -> bool {
        !matches!(
            self,
            Self::Error | Self::StaticAddress(_) | Self::Borrowed(_) | Self::Place { .. }
        )
    }

    const fn validate(&self) -> Result<(), bray_diagnostics::DiagnosticSemanticValueDefect> {
        if self.is_portable() {
            Ok(())
        } else {
            Err(bray_diagnostics::DiagnosticSemanticValueDefect::ConstantValueNotPortable)
        }
    }
}

impl ConstantValueKind {
    /// Creates a canonical string constant payload.
    pub fn string(value: impl Into<Arc<str>>) -> Self {
        Self::String(shared_str(value))
    }

    /// Creates an ordered tuple constant payload.
    pub fn tuple(values: impl IntoIterator<Item = ConstantValueId>) -> Self {
        Self::Tuple(shared_slice(values))
    }

    /// Creates an ordered array constant payload.
    pub fn array(values: impl IntoIterator<Item = ConstantValueId>) -> Self {
        Self::Array(shared_slice(values))
    }

    /// Creates an ordered product constant payload.
    pub fn product(fields: impl IntoIterator<Item = (StructFieldSymbolId, ConstantValueId)>) -> Self {
        Self::Product(shared_slice(fields))
    }

    /// Creates an active union variant constant payload.
    pub fn union(
        variant: UnionVariantSymbolId,
        fields: impl IntoIterator<Item = (UnionPayloadFieldSymbolId, ConstantValueId)>,
    ) -> Self {
        Self::Union { variant, fields: shared_slice(fields) }
    }
}

/// One fully evaluated typed constant value, including nonmaterializable shared observations.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
#[semantic(family = Constant)]
pub struct ConstantValueData<I: SemanticIds = SymbolIds> {
    ty: I::Ty,
    kind: ConstantValueKind<I>,
}

impl<I: SemanticIds> ConstantValueData<I> {
    /// Creates a checked typed constant value.
    pub const fn new(ty: I::Ty, kind: ConstantValueKind<I>) -> Self {
        Self { ty, kind }
    }

    /// Returns the value's exact semantic type.
    pub const fn ty(&self) -> I::Ty {
        self.ty
    }

    /// Returns the category-specific constant payload.
    pub const fn kind(&self) -> &ConstantValueKind<I> {
        &self.kind
    }

    /// Separates the exact semantic type from the owned constant payload.
    pub fn into_parts(self) -> (I::Ty, ConstantValueKind<I>) {
        (self.ty, self.kind)
    }
}

/// A selected checked unary operation in an open constant term.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
pub enum ConstantUnaryOperation {
    /// Arithmetic identity.
    #[semantic(tag = 1)]
    Identity,
    /// Arithmetic negation.
    #[semantic(tag = 2)]
    Negate,
    /// Logical negation.
    #[semantic(tag = 3)]
    LogicalNot,
    /// Bitwise complement.
    #[semantic(tag = 4)]
    BitwiseNot,
    /// Retain a predicate's explicit requirement for trusted evidence without changing its Boolean value.
    #[semantic(tag = 5)]
    PredicateTrust,
    /// Observe the referent of a borrowed predicate argument.
    #[semantic(tag = 6)]
    BorrowObservation,
    /// Observe immutable descriptor data without observing reached storage.
    #[semantic(tag = 7)]
    DescriptorObservation,
    /// Read the current value through a view before observing its descriptor data.
    #[semantic(tag = 8)]
    ValueDescriptorObservation,
    /// Evaluate a conditional guarantee's guard in the callable entry state.
    #[semantic(tag = 9)]
    EntryCondition,
    /// Speak of the value itself with its owner, and not only of what it contains.
    #[semantic(tag = 10)]
    OwnerObservation,
}

/// A selected checked binary operation in an open constant term.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
pub enum ConstantBinaryOperation {
    /// Addition.
    #[semantic(tag = 1)]
    Add,
    /// Subtraction.
    #[semantic(tag = 2)]
    Subtract,
    /// Multiplication.
    #[semantic(tag = 3)]
    Multiply,
    /// Division.
    #[semantic(tag = 4)]
    Divide,
    /// Remainder.
    #[semantic(tag = 5)]
    Remainder,
    /// Exponentiation.
    #[semantic(tag = 6)]
    Exponentiate,
    /// Logical conjunction.
    #[semantic(tag = 7)]
    LogicalAnd,
    /// Logical disjunction.
    #[semantic(tag = 8)]
    LogicalOr,
    /// Bitwise conjunction.
    #[semantic(tag = 9)]
    BitwiseAnd,
    /// Bitwise disjunction.
    #[semantic(tag = 10)]
    BitwiseOr,
    /// Bitwise exclusive disjunction.
    #[semantic(tag = 11)]
    BitwiseXor,
    /// Left shift.
    #[semantic(tag = 12)]
    ShiftLeft,
    /// Right shift.
    #[semantic(tag = 13)]
    ShiftRight,
    /// Equality comparison.
    #[semantic(tag = 14)]
    Equal,
    /// Inequality comparison.
    #[semantic(tag = 15)]
    NotEqual,
    /// Less-than comparison.
    #[semantic(tag = 16)]
    Less,
    /// Less-than-or-equal comparison.
    #[semantic(tag = 17)]
    LessOrEqual,
    /// Greater-than comparison.
    #[semantic(tag = 18)]
    Greater,
    /// Greater-than-or-equal comparison.
    #[semantic(tag = 19)]
    GreaterOrEqual,
    /// Whether two values are the same, also for types without a built-in equality. Only proofs use it.
    #[semantic(tag = 20)]
    Same,
}

/// The exact projection applied to an open constant subject.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
#[semantic(family = Constant)]
pub enum ConstantProjectionKind<I: SemanticIds = SymbolIds> {
    /// A tuple element by stable ordinal.
    #[semantic(tag = 1)]
    TupleElement(SymbolOrdinal),
    /// An array element selected by a checked constant term.
    #[semantic(tag = 2)]
    ArrayElement(I::ConstantTerm),
    /// An array element by its statically checked storage ordinal.
    #[semantic(tag = 3)]
    ArrayElementOrdinal(SymbolOrdinal),
    /// A half-open array slice with checked optional bounds.
    #[semantic(tag = 4)]
    ArraySlice {
        /// Inclusive start. Absence means zero.
        lower: Option<I::ConstantTerm>,
        /// Exclusive end. Absence means the subject length.
        upper: Option<I::ConstantTerm>,
    },
    /// A named product field.
    #[semantic(tag = 5)]
    ProductField(I::Symbol<StructFieldSymbolId>),
    /// A named payload field of one union variant.
    #[semantic(tag = 6)]
    UnionPayloadField {
        /// The variant that declares the field.
        variant: I::Symbol<UnionVariantSymbolId>,
        /// The selected payload field.
        field: I::Symbol<UnionPayloadFieldSymbolId>,
    },
    /// The present value of a nullable subject.
    #[semantic(tag = 7)]
    NullableValue,
}

impl Copy for ConstantProjectionKind {}

/// A checked projection from one open constant term.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
#[semantic(family = Constant)]
pub struct ConstantProjection<I: SemanticIds = SymbolIds> {
    subject: I::ConstantTerm,
    kind: ConstantProjectionKind<I>,
}

impl Copy for ConstantProjection {}

impl<I: SemanticIds> ConstantProjection<I> {
    /// Creates a checked constant projection.
    pub const fn new(subject: I::ConstantTerm, kind: ConstantProjectionKind<I>) -> Self {
        Self { subject, kind }
    }

    /// Returns the projected subject.
    pub const fn subject(&self) -> I::ConstantTerm {
        self.subject
    }

    /// Returns the exact projection operation.
    pub fn kind(&self) -> ConstantProjectionKind<I> {
        self.kind.clone()
    }
}

/// The restricted canonical representation of a checked open constant expression.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
#[semantic(family = Constant)]
pub enum ConstantTermData<I: SemanticIds = SymbolIds> {
    /// A term retained with its exact checked result type.
    #[semantic(tag = 1)]
    Typed {
        /// Retained term.
        term: I::ConstantTerm,
        /// Exact checked result type.
        ty: I::Ty,
    },
    /// A fully evaluated closed value.
    #[semantic(tag = 2)]
    Value(I::ConstantValue),
    /// A typed integer literal awaiting selected-target representability checking.
    #[semantic(tag = 3)]
    IntegerLiteral {
        /// The literal's established target-sized integer type.
        ty: TargetSizedIntegerType,
        /// The normalized source value.
        value: IntegerConstant,
    },
    /// A generic constant parameter.
    #[semantic(tag = 4)]
    Parameter(I::Symbol<GenericConstParameterSymbolId>),
    /// A const-callable argument addressed in receiver-first call order.
    #[semantic(tag = 5)]
    CallableArgument(SymbolOrdinal),
    /// A compiler-known target property represented by its exact constant declaration.
    #[semantic(tag = 6)]
    TargetProperty(I::Symbol<ConstantSymbolId>),
    /// A selected unary operation.
    #[semantic(tag = 7)]
    Unary {
        /// Exact checked operation.
        operation: ConstantUnaryOperation,
        /// Operand term.
        operand: I::ConstantTerm,
    },
    /// A selected ordered binary operation.
    #[semantic(tag = 8)]
    Binary {
        /// Exact checked operation.
        operation: ConstantBinaryOperation,
        /// Left operand.
        left: I::ConstantTerm,
        /// Right operand.
        right: I::ConstantTerm,
    },
    /// A selected compiler-defined conversion.
    #[semantic(tag = 9)]
    Conversion {
        /// Converted operand.
        operand: I::ConstantTerm,
        /// Exact conversion target type.
        target: I::Ty,
    },
    /// Tests the active variant without observing its payload.
    #[semantic(tag = 10)]
    VariantTest {
        /// Union value being tested.
        subject: I::ConstantTerm,
        /// Checked variant identity.
        variant: I::Symbol<UnionVariantSymbolId>,
    },
    /// Nullable presence around an open or closed child term.
    #[semantic(tag = 11)]
    NullablePresent(I::ConstantTerm),
    /// An ordered tuple whose elements may remain open.
    #[semantic(tag = 12)]
    Tuple(Arc<[I::ConstantTerm]>),
    /// An ordered array whose elements may remain open.
    #[semantic(tag = 13)]
    Array(Arc<[I::ConstantTerm]>),
    /// Copies one element across a checked constant extent without expanding open terms.
    #[semantic(tag = 14)]
    RepeatedArray {
        /// Element evaluated once.
        value: I::ConstantTerm,
        /// Checked compile-time extent.
        count: I::ConstantTerm,
    },
    /// Ordered product fields whose values may remain open.
    #[expect(
        clippy::type_complexity,
        reason = "the SemanticValue derive reads the structure of this variant from its spelled type, so an alias would hide it"
    )]
    #[semantic(tag = 15)]
    Product(Arc<[(I::Symbol<StructFieldSymbolId>, I::ConstantTerm)]>),
    /// An active union variant whose payload values may remain open.
    #[semantic(tag = 16)]
    Union {
        /// Exact active variant.
        variant: I::Symbol<UnionVariantSymbolId>,
        /// Ordered payload fields.
        #[expect(
            clippy::type_complexity,
            reason = "the SemanticValue derive reads the structure of this field from its spelled type, so an alias would hide it"
        )]
        fields: Arc<[(I::Symbol<UnionPayloadFieldSymbolId>, I::ConstantTerm)]>,
    },
    /// A trait constant whose implementation is selected after its subject is instantiated.
    #[semantic(tag = 17)]
    TraitConstant {
        /// Exact subject and applied trait requirement.
        requirement: I::ImplementationRequirement,
        /// Constant declared by the trait.
        member: I::Symbol<TraitConstantMemberSymbolId>,
    },
    /// An applied constant definition that can remain open.
    #[semantic(tag = 18)]
    DefinitionApplication {
        /// Exact constant definition category.
        definition: I::Symbol<AnyConstantDefinitionId>,
        /// Ordered generic substitution.
        substitution: I::Substitution,
        /// Selected implementation witness when trait lookup participates.
        selected_implementation: Option<I::ImplementationInstance>,
    },
    /// A checked constant-call operation.
    #[semantic(tag = 19)]
    Call {
        /// Exact substituted callable.
        callable: I::CallableInstance,
        /// The implementation that supplies the body, when the callable belongs to a trait.
        implementation: Option<crate::CallImplementation<I>>,
        /// Saved implementation choices in lookup priority order.
        implementation_witnesses: Arc<[I::ImplementationInstance]>,
        /// Ordered argument terms.
        arguments: Arc<[I::ConstantTerm]>,
    },
    /// A checked predicate application that can remain open.
    #[semantic(tag = 20)]
    PredicateCall {
        /// Exact substituted predicate.
        predicate: crate::PredicateInstanceData<I>,
        /// Ordered argument terms.
        arguments: Arc<[I::ConstantTerm]>,
    },
    /// A checked projection from another term.
    #[semantic(tag = 21)]
    Projection(ConstantProjection<I>),
    /// A value inside the body of a `const` function that no expression names, such as what a variable holds after a
    /// loop. Only what the body establishes speaks of it.
    #[semantic(tag = 22)]
    Unnamed {
        /// Tells the values of one body apart.
        ordinal: SymbolOrdinal,
        /// The type of the value.
        ty: I::Ty,
    },
    /// The value that a call uses for an argument it omits.
    #[semantic(tag = 23)]
    DefaultValue {
        /// The declaration of the default.
        provider: I::Symbol<crate::DefaultValueProvider>,
        /// The generic arguments of the declaration that the default belongs to.
        substitution: I::Substitution,
        /// The implementation that a call to a trait's function selects.
        implementation: Option<crate::CallImplementation<I>>,
        /// Saved implementation choices in lookup priority order.
        implementation_witnesses: Arc<[I::ImplementationInstance]>,
        /// The receiver and the arguments before the omitted one, which the default can read.
        arguments: Arc<[I::ConstantTerm]>,
    },
}

impl From<crate::ConstantInstanceKey> for ConstantTermData {
    fn from(instance: crate::ConstantInstanceKey) -> Self {
        Self::DefinitionApplication {
            definition: instance.definition(),
            substitution: instance.substitution(),
            selected_implementation: instance.selected_implementation(),
        }
    }
}

impl ConstantTermData {
    /// Retains a term with its exact checked result type.
    pub const fn typed(term: ConstantTermId, ty: TypeId) -> Self {
        Self::Typed { term, ty }
    }

    /// Creates an ordered tuple constant term.
    pub fn tuple(values: impl IntoIterator<Item = ConstantTermId>) -> Self {
        Self::Tuple(shared_slice(values))
    }

    /// Creates an ordered array constant term.
    pub fn array(values: impl IntoIterator<Item = ConstantTermId>) -> Self {
        Self::Array(shared_slice(values))
    }

    /// Creates an ordered product constant term.
    pub fn product(fields: impl IntoIterator<Item = (StructFieldSymbolId, ConstantTermId)>) -> Self {
        Self::Product(shared_slice(fields))
    }

    /// Creates an active union variant constant term.
    pub fn union(
        variant: UnionVariantSymbolId,
        fields: impl IntoIterator<Item = (UnionPayloadFieldSymbolId, ConstantTermId)>,
    ) -> Self {
        Self::Union { variant, fields: shared_slice(fields) }
    }

    /// Creates a checked constant-call term.
    pub fn call(
        callable: CallableInstanceId,
        implementation: Option<crate::CallImplementation>,
        implementation_witnesses: impl IntoIterator<Item = ImplementationInstanceId>,
        arguments: impl IntoIterator<Item = ConstantTermId>,
    ) -> Self {
        Self::Call {
            callable,
            implementation,
            implementation_witnesses: shared_slice(implementation_witnesses),
            arguments: shared_slice(arguments),
        }
    }

    /// Creates a checked predicate application.
    pub fn predicate_call(
        predicate: crate::PredicateInstanceData,
        arguments: impl IntoIterator<Item = ConstantTermId>,
    ) -> Self {
        Self::PredicateCall { predicate, arguments: shared_slice(arguments) }
    }
}

#[cfg(test)]
mod tests {
    use super::{IntegerConstant, IntegerSign};

    #[test]
    fn integer_constants_normalize_leading_zeroes_and_negative_zero() {
        let zero = IntegerConstant::new(IntegerSign::Negative, [0, 0]);

        let positive = IntegerConstant::new(IntegerSign::NonNegative, [0, 0, 5]);

        assert_eq!(zero.sign(), IntegerSign::NonNegative);
        assert!(zero.is_zero());

        assert_eq!(positive.magnitude(), &[5]);
        assert_eq!(zero.negated(), zero);
        assert_eq!(positive.negated().negated(), positive);
        assert_eq!(positive.negated().sign(), IntegerSign::Negative);
    }

    #[test]
    fn integer_constants_convert_to_u64_only_when_representable() {
        let maximum = IntegerConstant::new(IntegerSign::NonNegative, [0xff; 8]);
        let overflow = IntegerConstant::new(IntegerSign::NonNegative, [1, 0, 0, 0, 0, 0, 0, 0, 0]);
        let maximum_u128 = IntegerConstant::new(IntegerSign::NonNegative, [0xff; 16]);

        let overflow_u128 =
            IntegerConstant::new(IntegerSign::NonNegative, [1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);

        let negative = IntegerConstant::new(IntegerSign::Negative, [1]);

        assert_eq!(maximum.to_u64(), Some(u64::MAX));
        assert_eq!(overflow.to_u64(), None);
        assert_eq!(maximum_u128.to_u128(), Some(u128::MAX));
        assert_eq!(overflow_u128.to_u128(), None);
        assert_eq!(negative.to_u64(), None);
        assert_eq!(negative.to_u128(), None);
    }

    #[test]
    fn integer_constants_construct_from_unsigned_values() {
        assert!(IntegerConstant::from_u64(0).magnitude().is_empty());
        assert_eq!(IntegerConstant::from_u64(256).magnitude(), [1, 0]);
    }
}
