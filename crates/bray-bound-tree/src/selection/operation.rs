use std::sync::Arc;

use bray_base::{shared_slice, sorted_unique_shared_slice};
use bray_symbols::{
    AnySymbolId, BorrowKind, CallableInstanceData, CallableParameterDefaultProviderSymbolId,
    CallableParameterSymbolId, CallableSignature, DefaultValueProvider,
    ImplementationRequirementKey, ReceiverParameterSignature, StructFieldSymbolId, StructSymbolId,
    TypeId, UnionPayloadFieldSymbolId, UnionVariantSymbolId,
};

use crate::{
    BoundExpression, BoundExpressionId, BoundOperator, BoundStructuredExpressionKind,
    CallableDeclarationTemplate, SelectedImplementationWitness,
};

/// The semantic operation category retained by a checked selection.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum SelectionKind {
    /// An ordinary callable, method, or overload arm.
    Callable,
    /// A receiver-associated member.
    Member,
    /// A unary or binary operator implementation.
    Operator,
    /// An element or slice indexing contract.
    Index,
    /// A struct, variant, or type-form construction operation.
    Construction,
    /// An explicit conversion operation.
    Conversion,
    /// A trait implementation witness.
    Implementation,
}

impl SelectionKind {
    /// Returns this selection kind's stable machine-readable name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Callable => "callable",
            Self::Member => "member",
            Self::Operator => "operator",
            Self::Index => "index",
            Self::Construction => "construction",
            Self::Conversion => "conversion",
            Self::Implementation => "implementation",
        }
    }
}

/// The exact semantic target of a member selection.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct MemberTarget {
    member: AnySymbolId,
    result_type: TypeId,
    payload_variant: Option<UnionVariantSymbolId>,
    callable_instance: Option<CallableInstanceData>,
    constant_reference: Option<bray_symbols::ConstantTermId>,
    callable_signature: Option<CallableSignature>,
    callable_template: Option<CallableDeclarationTemplate>,
    callable_defaults: Arc<
        [(
            CallableParameterSymbolId,
            CallableParameterDefaultProviderSymbolId,
        )],
    >,
    trait_dispatch: Option<bray_symbols::TraitConstraintDispatch>,
    trait_view_dispatch: Option<(bray_symbols::SymbolOrdinal, bray_symbols::SymbolOrdinal)>,
    witnesses: Arc<[SelectedImplementationWitness]>,
}

impl MemberTarget {
    /// Creates one exact member target and its selected implementation witnesses.
    pub fn new(
        member: AnySymbolId,
        result_type: TypeId,
        witnesses: impl IntoIterator<Item = SelectedImplementationWitness>,
    ) -> Self {
        Self {
            member,
            result_type,
            payload_variant: None,
            callable_instance: None,
            constant_reference: None,
            callable_signature: None,
            callable_template: None,
            callable_defaults: Arc::new([]),
            trait_dispatch: None,
            trait_view_dispatch: None,
            witnesses: sorted_unique_shared_slice(witnesses),
        }
    }

    /// Retains the variant that declares the selected payload field.
    pub const fn with_payload_variant(mut self, variant: UnionVariantSymbolId) -> Self {
        self.payload_variant = Some(variant);

        self
    }

    /// Returns the component that this member selects, if it is a stored field.
    pub fn projection(&self) -> Option<crate::StorageProjection> {
        match self.member {
            AnySymbolId::StructField(field) => Some(crate::StorageProjection::ProductField(field)),
            AnySymbolId::UnionPayloadField(field) => {
                Some(crate::StorageProjection::ActiveUnionPayloadField {
                    variant: self
                        .payload_variant
                        .expect("selected payload field retains its variant"),
                    field,
                })
            }
            _ => None,
        }
    }

    /// Retains the applied constant or deferred trait constant selected by this member.
    pub const fn with_constant_reference(mut self, term: bray_symbols::ConstantTermId) -> Self {
        self.constant_reference = Some(term);

        self
    }

    /// Returns whether this member denotes a type used as a qualifier.
    pub const fn is_type_qualifier(&self) -> bool {
        matches!(
            self.member,
            AnySymbolId::InherentTypeMember(_)
                | AnySymbolId::TraitTypeMember(_)
                | AnySymbolId::TraitTypeFulfillment(_)
        )
    }

    /// Returns the selected constant reference, including its generic context.
    pub const fn constant_reference(&self) -> Option<bray_symbols::ConstantTermId> {
        self.constant_reference
    }

    /// Returns a member target with its exact substituted callable instance and signature.
    pub fn with_callable(
        mut self,
        callable: CallableInstanceData,
        signature: CallableSignature,
        defaults: impl IntoIterator<
            Item = (
                CallableParameterSymbolId,
                CallableParameterDefaultProviderSymbolId,
            ),
        >,
    ) -> Self {
        self.callable_instance = Some(callable);
        self.callable_signature = Some(signature);
        self.callable_defaults = sorted_unique_shared_slice(defaults);

        self
    }

    /// Returns a member target with its unresolved generic callable declaration.
    pub fn with_callable_template(mut self, template: CallableDeclarationTemplate) -> Self {
        self.callable_template = Some(template);

        self
    }

    /// Returns a member target dispatched through one surrounding generic constraint.
    pub const fn with_trait_dispatch(
        mut self,
        dispatch: bray_symbols::TraitConstraintDispatch,
    ) -> Self {
        self.trait_dispatch = Some(dispatch);

        self
    }

    /// Retains the method slot and first parameter-default slot in the view table.
    pub const fn with_trait_view_dispatch(
        mut self,
        method: bray_symbols::SymbolOrdinal,
        defaults: bray_symbols::SymbolOrdinal,
    ) -> Self {
        self.trait_view_dispatch = Some((method, defaults));

        self
    }

    /// Returns the method slot and first parameter-default slot for runtime dispatch.
    pub const fn trait_view_dispatch(
        &self,
    ) -> Option<(bray_symbols::SymbolOrdinal, bray_symbols::SymbolOrdinal)> {
        self.trait_view_dispatch
    }

    /// Returns the exact selected member.
    pub const fn member(&self) -> AnySymbolId {
        self.member
    }

    /// Returns the member access result type.
    pub const fn result_type(&self) -> TypeId {
        self.result_type
    }

    /// Whether the member names a callable declaration, rather than a stored callable value.
    pub fn is_callable_declaration(&self) -> bool {
        bray_symbols::CallableDefinitionId::try_new(self.member).is_some()
            || self.member.kind() == bray_symbols::SymbolKind::CallableOverload
    }

    /// Returns the exact substituted callable when this member can be invoked.
    pub const fn callable_instance(&self) -> Option<CallableInstanceData> {
        self.callable_instance
    }

    /// Returns the resolved callable signature when this target is callable.
    pub const fn callable_signature(&self) -> Option<&CallableSignature> {
        self.callable_signature.as_ref()
    }

    /// Returns the generic callable declaration selected for this member access.
    pub const fn callable_template(&self) -> Option<&CallableDeclarationTemplate> {
        self.callable_template.as_ref()
    }

    /// Returns the declaration defaults available when this member is invoked directly.
    pub fn callable_defaults(
        &self,
    ) -> &[(
        CallableParameterSymbolId,
        CallableParameterDefaultProviderSymbolId,
    )] {
        &self.callable_defaults
    }

    /// Returns the resolved implicit receiver when this target is callable.
    pub const fn receiver(&self) -> Option<ReceiverParameterSignature> {
        match &self.callable_signature {
            Some(signature) => signature.receiver(),
            None => None,
        }
    }

    /// Returns the surrounding generic constraint that supplies dispatch.
    pub const fn trait_dispatch(&self) -> Option<bray_symbols::TraitConstraintDispatch> {
        self.trait_dispatch
    }

    /// Returns implementation requirements and witnesses in canonical order.
    pub fn witnesses(&self) -> &[SelectedImplementationWitness] {
        &self.witnesses
    }
}

/// The exact implementation of a source unary or binary operator.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum OperatorTarget {
    /// Compiler-defined behavior for a non-overloadable operator.
    BuiltIn(BoundOperator),
    /// A selected compiler-known operator trait member and implementation witness.
    Trait {
        /// The exact source operator contract being implemented.
        operator: BoundOperator,
        /// The exact substituted trait member selected for the operation.
        member: CallableInstanceData,
        /// The exact substituted implementation callable that executes the operation.
        fulfillment: CallableInstanceData,
        /// The exact trait requirement selected for the operands.
        requirement: ImplementationRequirementKey,
        /// The exact implementation witness.
        witness: bray_symbols::ImplementationInstanceId,
    },
    /// A compiler-known operator supplied by a surrounding generic constraint.
    TraitConstraint {
        /// The exact source operator contract being implemented.
        operator: BoundOperator,
        /// The exact substituted trait member selected for the operation.
        member: CallableInstanceData,
        /// The exact trait requirement supplied by the constraint.
        requirement: ImplementationRequirementKey,
        /// The surrounding generic constraint that supplies dispatch.
        dispatch: bray_symbols::TraitConstraintDispatch,
    },
}

impl OperatorTarget {
    /// Returns the exact source operator implemented by this target.
    pub const fn operator(self) -> BoundOperator {
        match self {
            Self::BuiltIn(operator)
            | Self::Trait { operator, .. }
            | Self::TraitConstraint { operator, .. } => operator,
        }
    }
}

/// The exact implementation of element or slice access.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum IndexTarget {
    /// Built-in fixed-array element projection.
    ArrayElement,
    /// Built-in slice element projection.
    SliceElement,
    /// Built-in fixed-array slice projection.
    ArraySlice,
    /// Built-in slice projection.
    Slice,
    /// A selected custom indexing contract callable and witness.
    Custom {
        /// The receiver and result-borrow capability selected for this access.
        borrow_kind: BorrowKind,
        /// The exact substituted trait member selected for indexing.
        member: CallableInstanceData,
        /// The exact substituted implementation callable that executes indexing.
        fulfillment: CallableInstanceData,
        /// The exact trait requirement selected for the subject and selectors.
        requirement: ImplementationRequirementKey,
        /// The exact implementation witness.
        witness: bray_symbols::ImplementationInstanceId,
    },
    /// A custom indexing operation supplied by a surrounding generic constraint.
    TraitConstraint {
        /// The receiver and result-borrow capability selected for this access.
        borrow_kind: BorrowKind,
        /// The exact substituted trait member selected for indexing.
        member: CallableInstanceData,
        /// The exact trait requirement supplied by the constraint.
        requirement: ImplementationRequirementKey,
        /// The surrounding generic constraint that supplies dispatch.
        dispatch: bray_symbols::TraitConstraintDispatch,
    },
}

impl IndexTarget {
    /// Returns the borrow capability required by a custom indexing contract.
    pub const fn custom_borrow_kind(self) -> Option<BorrowKind> {
        match self {
            Self::Custom { borrow_kind, .. } | Self::TraitConstraint { borrow_kind, .. } => {
                Some(borrow_kind)
            }
            Self::ArrayElement | Self::SliceElement | Self::ArraySlice | Self::Slice => None,
        }
    }
}

/// The exact declaration or type-form behavior used for construction.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum ConstructionTarget {
    /// A named struct and its field surface.
    Struct(StructSymbolId),
    /// A union variant and its payload surface.
    UnionVariant(UnionVariantSymbolId),
    /// A selected type-form construction callable and implementation witness.
    TypeForm {
        /// The exact callable that performs construction.
        callable: CallableInstanceData,
        /// The exact implementation requirement selected for the type form.
        requirement: ImplementationRequirementKey,
        /// The exact implementation witness.
        witness: bray_symbols::ImplementationInstanceId,
    },
}

impl ConstructionTarget {
    /// Returns whether this construction selects the provider's declaration category.
    pub const fn accepts_default(self, provider: DefaultValueProvider) -> bool {
        matches!(
            (self, provider),
            (Self::Struct(_), DefaultValueProvider::StructField(_))
                | (Self::UnionVariant(_), DefaultValueProvider::UnionPayload(_))
                | (
                    Self::TypeForm { .. },
                    DefaultValueProvider::CallableParameter(_)
                )
        )
    }

    /// Returns whether this target owns the supplied construction input category.
    pub const fn accepts_input(self, input: ConstructionInputId) -> bool {
        matches!(
            (self, input),
            (Self::Struct(_), ConstructionInputId::StructField(_))
                | (
                    Self::UnionVariant(_),
                    ConstructionInputId::UnionPayloadField(_)
                )
                | (
                    Self::TypeForm { .. },
                    ConstructionInputId::CallableParameter(_)
                )
        )
    }
}

/// One exact declaration input initialized by construction.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum ConstructionInputId {
    /// A struct field.
    StructField(StructFieldSymbolId),
    /// A union variant payload field.
    UnionPayloadField(UnionPayloadFieldSymbolId),
    /// A type-form construction parameter.
    CallableParameter(CallableParameterSymbolId),
}

impl ConstructionInputId {
    /// Returns the declaration symbol initialized by this input.
    pub const fn symbol(self) -> AnySymbolId {
        match self {
            Self::StructField(symbol) => AnySymbolId::StructField(symbol),
            Self::UnionPayloadField(symbol) => AnySymbolId::UnionPayloadField(symbol),
            Self::CallableParameter(symbol) => AnySymbolId::CallableParameter(symbol),
        }
    }

    /// Returns whether this input category owns the supplied default provider category.
    pub const fn accepts_default(self, provider: DefaultValueProvider) -> bool {
        matches!(
            (self, provider),
            (Self::StructField(_), DefaultValueProvider::StructField(_))
                | (
                    Self::UnionPayloadField(_),
                    DefaultValueProvider::UnionPayload(_)
                )
                | (
                    Self::CallableParameter(_),
                    DefaultValueProvider::CallableParameter(_)
                )
        )
    }
}

/// One supplied or defaulted construction value in evaluation order.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum SelectedConstructionInput {
    /// A source initializer mapped to its exact declaration input.
    Explicit {
        /// The source expression occurrence.
        expression: BoundExpressionId,
        /// The exact initialized field or parameter.
        input: ConstructionInputId,
        /// The checked adaptation from the supplied value to the declared input.
        conversion: SelectedConversion,
        /// The initialized input's declaration-order ordinal.
        ordinal: u32,
    },
    /// An omitted declaration input supplied by its runtime default.
    Default {
        /// The exact initialized field or parameter.
        input: ConstructionInputId,
        /// The declaration-owned provider evaluated by construction.
        provider: DefaultValueProvider,
        /// The exact expected input type.
        ty: TypeId,
        /// The initialized input's declaration-order ordinal.
        ordinal: u32,
    },
}

impl SelectedConstructionInput {
    /// Returns the declared input type after its checked adaptation.
    pub fn ty(&self) -> TypeId {
        match self {
            Self::Explicit { conversion, .. } => conversion.target_type(),
            Self::Default { ty, .. } => *ty,
        }
    }
}

/// One exact construction target and normalized initializer mapping.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct SelectedConstruction {
    target: ConstructionTarget,
    result_type: TypeId,
    inputs: Arc<[SelectedConstructionInput]>,
}

impl SelectedConstruction {
    /// Creates a complete construction selection.
    pub fn new(
        target: ConstructionTarget,
        result_type: TypeId,
        inputs: impl IntoIterator<Item = SelectedConstructionInput>,
    ) -> Self {
        Self {
            target,
            result_type,
            inputs: shared_slice(inputs),
        }
    }

    /// Returns the exact declaration or type-form construction target.
    pub const fn target(&self) -> ConstructionTarget {
        self.target
    }

    /// Returns the constructed semantic type.
    pub const fn result_type(&self) -> TypeId {
        self.result_type
    }

    /// Returns supplied inputs in source order followed by defaults in declaration order.
    pub fn inputs(&self) -> &[SelectedConstructionInput] {
        &self.inputs
    }
}

/// The exact rule used by one level of an explicit conversion.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum ConversionTarget {
    /// Source and target are the same semantic type.
    Identity,
    /// A representation-preserving callable conversion that only forgets guarantees.
    CallableContract,
    /// A value initializes the present state of its nullable target type.
    NullablePresent,
    /// A compiler-defined total value-preserving scalar conversion.
    BuiltInScalar,
    /// A scalar promotion required for an argument in a C variadic tail.
    CVariadicPromotion,
    /// A compiler-defined structural conversion with exact nested conversion plans.
    Composite(Arc<[SelectedConversion]>),
    /// A selected `ConvertTo<Target>` member and implementation witness.
    Trait {
        /// The exact substituted trait member selected for conversion.
        member: CallableInstanceData,
        /// The exact substituted implementation callable that executes the conversion.
        fulfillment: CallableInstanceData,
        /// The exact conversion trait requirement.
        requirement: ImplementationRequirementKey,
        /// The exact implementation witness.
        witness: bray_symbols::ImplementationInstanceId,
    },
    /// A conversion supplied by a surrounding generic constraint.
    TraitConstraint {
        /// The exact substituted trait member selected for conversion.
        member: CallableInstanceData,
        /// The exact trait requirement supplied by the constraint.
        requirement: ImplementationRequirementKey,
        /// The surrounding generic constraint that supplies dispatch.
        dispatch: bray_symbols::TraitConstraintDispatch,
    },
}

impl ConversionTarget {
    /// Returns the directly invoked conversion declaration, if this is a source conversion.
    pub const fn invoked_callable(&self) -> Option<CallableInstanceData> {
        match self {
            Self::Trait { fulfillment, .. } => Some(*fulfillment),
            Self::TraitConstraint { member, .. } => Some(*member),
            Self::Identity
            | Self::CallableContract
            | Self::NullablePresent
            | Self::BuiltInScalar
            | Self::CVariadicPromotion
            | Self::Composite(_) => None,
        }
    }
}

/// One exact source-to-target conversion plan.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct SelectedConversion {
    source_type: TypeId,
    target_type: TypeId,
    target: ConversionTarget,
}

impl SelectedConversion {
    /// Visits leaf conversion targets in evaluation order without recursive traversal.
    pub fn visit_targets(&self, mut visit: impl FnMut(&ConversionTarget)) {
        let mut pending = vec![self];

        while let Some(conversion) = pending.pop() {
            match conversion.target() {
                ConversionTarget::Composite(conversions) => {
                    pending.extend(conversions.iter().rev())
                }
                target => visit(target),
            }
        }
    }

    /// Whether the conversion executes a selected source callable at any level.
    pub fn invokes_source(&self) -> bool {
        let mut invokes = false;

        self.visit_targets(|target| {
            invokes |= matches!(
                target,
                ConversionTarget::Trait { .. } | ConversionTarget::TraitConstraint { .. }
            );
        });

        invokes
    }

    /// Creates one explicit conversion plan.
    pub const fn new(source_type: TypeId, target_type: TypeId, target: ConversionTarget) -> Self {
        Self {
            source_type,
            target_type,
            target,
        }
    }

    /// Returns the converted source type.
    pub const fn source_type(&self) -> TypeId {
        self.source_type
    }

    /// Returns the explicit target type.
    pub const fn target_type(&self) -> TypeId {
        self.target_type
    }

    /// Returns the exact selected conversion rule.
    pub const fn target(&self) -> &ConversionTarget {
        &self.target
    }
}

/// The selected operation and value type used by one compound assignment.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct SelectedCompoundAssignment {
    target: OperatorTarget,
    value_type: TypeId,
    result_type: TypeId,
}

impl SelectedCompoundAssignment {
    /// Creates one checked compound-assignment operation.
    pub const fn new(target: OperatorTarget, value_type: TypeId, result_type: TypeId) -> Self {
        Self {
            target,
            value_type,
            result_type,
        }
    }

    /// Returns the selected operator implementation.
    pub const fn target(&self) -> OperatorTarget {
        self.target
    }

    /// Returns the value type produced before assignment to the destination.
    pub const fn value_type(&self) -> TypeId {
        self.value_type
    }

    /// Returns the type of the complete assignment expression.
    pub const fn result_type(&self) -> TypeId {
        self.result_type
    }
}

/// One exact operation whose operands have already been associated by binding and checking.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum SelectedOperation {
    /// A receiver-associated member.
    Member(MemberTarget),
    /// A unary or binary operator.
    Operator {
        /// The selected implementation.
        target: OperatorTarget,
        /// The expression result type.
        result_type: TypeId,
    },
    /// The operator selected for a compound assignment.
    CompoundAssignment(SelectedCompoundAssignment),
    /// Element or slice indexing.
    Index {
        /// The selected indexing contract.
        target: IndexTarget,
        /// The expression result type.
        result_type: TypeId,
    },
    /// Struct, union variant, or type-form construction.
    Construction(SelectedConstruction),
    /// An explicit conversion.
    Conversion(SelectedConversion),
    /// A trait implementation witness selected for an exact requirement.
    Implementation(SelectedImplementationWitness),
    /// Borrowed view formation with its proven exact implementation requirement.
    TraitView {
        /// The concrete or constrained subject and exact trait application.
        requirement: ImplementationRequirementKey,
        /// The shared or mutable borrowed view type.
        result_type: TypeId,
        /// Callable fulfillments in the trait's declaration order.
        methods: Arc<[Option<MemberTarget>]>,
        /// Declaration-owned parameter providers in method and parameter order.
        defaults: Arc<[Option<(MemberTarget, CallableParameterDefaultProviderSymbolId)>]>,
    },
}

impl SelectedOperation {
    /// Returns the directly invoked declaration, excluding builtins and composite children.
    pub fn invoked_callable(&self) -> Option<CallableInstanceData> {
        if let Some(target) = self.operator_target() {
            return match target {
                OperatorTarget::Trait { fulfillment, .. } => Some(fulfillment),
                OperatorTarget::TraitConstraint { member, .. } => Some(member),
                OperatorTarget::BuiltIn(_) => None,
            };
        }

        match self {
            Self::Construction(construction) => match construction.target() {
                ConstructionTarget::TypeForm { callable, .. } => Some(callable),
                ConstructionTarget::Struct(_) | ConstructionTarget::UnionVariant(_) => None,
            },
            Self::Conversion(conversion) => conversion.target().invoked_callable(),
            Self::Index { target, .. } => match target {
                IndexTarget::Custom { fulfillment, .. } => Some(*fulfillment),
                IndexTarget::TraitConstraint { member, .. } => Some(*member),
                IndexTarget::ArrayElement
                | IndexTarget::SliceElement
                | IndexTarget::ArraySlice
                | IndexTarget::Slice => None,
            },
            Self::Member(_) | Self::Implementation(_) | Self::TraitView { .. } => None,
            Self::Operator { .. } | Self::CompoundAssignment(_) => {
                unreachable!("operator selections retain their target")
            }
        }
    }

    /// Returns this operation's closed selection category.
    pub const fn kind(&self) -> SelectionKind {
        match self {
            Self::Member(_) => SelectionKind::Member,
            Self::Operator { .. } | Self::CompoundAssignment(_) => SelectionKind::Operator,
            Self::Index { .. } => SelectionKind::Index,
            Self::Construction(_) => SelectionKind::Construction,
            Self::Conversion(_) => SelectionKind::Conversion,
            Self::Implementation(_) | Self::TraitView { .. } => SelectionKind::Implementation,
        }
    }

    /// Returns whether this built-in operation is only defined for some of its operands' values.
    pub const fn has_restricted_domain(&self) -> bool {
        match self {
            Self::Operator { target, .. }
            | Self::CompoundAssignment(SelectedCompoundAssignment { target, .. }) => {
                matches!(target, OperatorTarget::BuiltIn(operator) if operator.builtin_may_panic())
            }
            Self::Index { target, .. } => matches!(
                target,
                IndexTarget::ArrayElement
                    | IndexTarget::SliceElement
                    | IndexTarget::ArraySlice
                    | IndexTarget::Slice
            ),
            _ => false,
        }
    }

    /// Returns whether this operation can panic directly or through a selected implementation.
    pub fn may_propagate_synchronous_panic(&self, expression: &BoundExpression) -> bool {
        match self {
            Self::Operator { target, .. }
            | Self::CompoundAssignment(SelectedCompoundAssignment { target, .. }) => match target {
                OperatorTarget::BuiltIn(operator) => operator.builtin_may_panic(),
                OperatorTarget::Trait { .. } | OperatorTarget::TraitConstraint { .. } => true,
            },
            Self::Index { target, .. } => matches!(
                target,
                IndexTarget::Custom { .. } | IndexTarget::TraitConstraint { .. }
            ),
            Self::Conversion(conversion) => conversion.invokes_source(),
            Self::Construction(construction) => matches!(construction.target(), ConstructionTarget::TypeForm { .. })
                || matches!(expression, BoundExpression::BoxConstruction(_)),
            Self::Member(_) => false,
            Self::Implementation(_) | Self::TraitView { .. } => false,
        }
    }

    /// Returns the selected operation's result type when it produces a value.
    pub const fn result_type(&self) -> Option<TypeId> {
        match self {
            Self::Member(target) => Some(target.result_type()),
            Self::Operator { result_type, .. }
            | Self::Index { result_type, .. }
            | Self::TraitView { result_type, .. } => Some(*result_type),
            Self::CompoundAssignment(selection) => Some(selection.result_type()),
            Self::Construction(construction) => Some(construction.result_type()),
            Self::Conversion(conversion) => Some(conversion.target_type()),
            Self::Implementation(_) => None,
        }
    }

    /// Returns the selected operator implementation, when this is an operator selection.
    pub const fn operator_target(&self) -> Option<OperatorTarget> {
        match self {
            Self::Operator { target, .. } => Some(*target),
            Self::CompoundAssignment(selection) => Some(selection.target()),
            _ => None,
        }
    }

    /// Returns the value type produced by an operator implementation.
    pub const fn operator_value_type(&self) -> Option<TypeId> {
        match self {
            Self::Operator { result_type, .. } => Some(*result_type),
            Self::CompoundAssignment(selection) => Some(selection.value_type()),
            _ => None,
        }
    }

    /// Returns whether this operation can describe the supplied bound expression category.
    pub fn matches_expression(&self, expression: &BoundExpression) -> bool {
        match (self, expression) {
            (Self::Member(_), BoundExpression::MemberAccess(_))
            | (Self::Member(_), BoundExpression::TraitQualifiedMember(_)) => true,
            (Self::Operator { target, .. }, BoundExpression::Unary(source)) => {
                target.operator() == source.operator()
            }
            (Self::Operator { target, .. }, BoundExpression::Binary(source)) => {
                target.operator() == source.operator()
            }
            (Self::Operator { target, .. }, BoundExpression::Assignment(source)) => {
                source.operator().binary_operator() == Some(target.operator())
            }
            (Self::CompoundAssignment(selection), BoundExpression::Assignment(source)) => {
                source.operator().binary_operator() == Some(selection.target().operator())
            }
            (Self::Index { target, .. }, BoundExpression::Structured(source)) => {
                index_target_matches(*target, source.kind())
            }
            (Self::Construction(construction), BoundExpression::StructConstruction(_)) => {
                matches!(construction.target(), ConstructionTarget::Struct(_))
            }
            (Self::Construction(construction), BoundExpression::BoxConstruction(_)) => {
                matches!(construction.target(), ConstructionTarget::TypeForm { .. })
            }
            (
                Self::Construction(construction),
                BoundExpression::LeadingDotVariant(_)
                | BoundExpression::UnqualifiedVariant(_)
                | BoundExpression::MemberAccess(_)
                | BoundExpression::Call(_),
            ) => matches!(construction.target(), ConstructionTarget::UnionVariant(_)),
            (Self::Conversion(conversion), BoundExpression::Conversion(source)) => source
                .target_type()
                .is_none_or(|target| target == conversion.target_type()),
            (Self::Implementation(_), _) => true,
            (Self::TraitView { .. }, BoundExpression::Structured(source)) => {
                source.kind() == BoundStructuredExpressionKind::Borrow
            }
            _ => false,
        }
    }

    /// Returns every exact implementation requirement and witness used by this operation.
    pub fn witnesses(&self) -> Vec<SelectedImplementationWitness> {
        let mut witnesses = match self {
            Self::Member(target) => target.witnesses().to_vec(),
            Self::Operator {
                target:
                    OperatorTarget::Trait {
                        requirement,
                        witness,
                        ..
                    },
                ..
            }
            | Self::CompoundAssignment(SelectedCompoundAssignment {
                target:
                    OperatorTarget::Trait {
                        requirement,
                        witness,
                        ..
                    },
                ..
            })
            | Self::Index {
                target:
                    IndexTarget::Custom {
                        requirement,
                        witness,
                        ..
                    },
                ..
            } => vec![SelectedImplementationWitness::new(*requirement, *witness)],
            Self::Conversion(conversion) => conversion_witnesses(conversion),
            Self::Implementation(witness) => vec![*witness],
            Self::Construction(construction) => match construction.target() {
                ConstructionTarget::TypeForm {
                    requirement,
                    witness,
                    ..
                } => vec![SelectedImplementationWitness::new(requirement, witness)],
                ConstructionTarget::Struct(_) | ConstructionTarget::UnionVariant(_) => Vec::new(),
            },
            Self::TraitView { methods, .. } => methods
                .iter()
                .flatten()
                .flat_map(MemberTarget::witnesses)
                .copied()
                .collect(),
            Self::Operator { .. } | Self::CompoundAssignment(_) | Self::Index { .. } => Vec::new(),
        };

        witnesses.sort_unstable();
        witnesses.dedup();

        witnesses
    }
}

fn conversion_witnesses(conversion: &SelectedConversion) -> Vec<SelectedImplementationWitness> {
    let mut witnesses = Vec::new();

    conversion.visit_targets(|target| match target {
        ConversionTarget::Trait {
            requirement,
            witness,
            ..
        } => witnesses.push(SelectedImplementationWitness::new(*requirement, *witness)),
        ConversionTarget::Composite(_) => {}
        ConversionTarget::Identity
        | ConversionTarget::CallableContract
        | ConversionTarget::NullablePresent
        | ConversionTarget::BuiltInScalar
        | ConversionTarget::CVariadicPromotion
        | ConversionTarget::TraitConstraint { .. } => {}
    });

    witnesses.sort_unstable();
    witnesses.dedup();

    witnesses
}

const fn index_target_matches(target: IndexTarget, source: BoundStructuredExpressionKind) -> bool {
    match source {
        BoundStructuredExpressionKind::ElementIndex => matches!(
            target,
            IndexTarget::ArrayElement
                | IndexTarget::SliceElement
                | IndexTarget::Custom { .. }
                | IndexTarget::TraitConstraint { .. }
        ),
        BoundStructuredExpressionKind::SliceIndex => matches!(
            target,
            IndexTarget::ArraySlice
                | IndexTarget::Slice
                | IndexTarget::Custom { .. }
                | IndexTarget::TraitConstraint { .. }
        ),
        _ => false,
    }
}
