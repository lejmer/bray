use std::sync::Arc;

use bray_base::shared_slice;
use bray_declarations::SyntaxAnchor;

use crate::{
    AnySymbolId, BorrowKind, CallableAbi, CallableConstness, CallableExecution, CallableParameterMode,
    CallableParameterName, CallablePhaseBehaviors, CallablePosition, CallableTrust, GenericArgument,
    GenericConstParameterSymbolId, GenericParameterSymbolId, GenericSubstitutionId, InherentTypeMemberSymbolId,
    NamedTypeSymbolId, TraitSymbolId, TraitTypeMemberSymbolId, TypeId,
};

/// Stable identity for one source constant expression embedded in a type expression.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct ConstantExpressionOccurrenceKey {
    owner: AnySymbolId,
    syntax: SyntaxAnchor,
}

impl ConstantExpressionOccurrenceKey {
    /// Creates an occurrence owned by one exact declaration surface.
    pub const fn new(owner: AnySymbolId, syntax: SyntaxAnchor) -> Self {
        Self { owner, syntax }
    }

    /// Returns the declaration surface whose lexical context contains the expression.
    pub const fn owner(self) -> AnySymbolId {
        self.owner
    }

    /// Returns the exact expression syntax anchor.
    pub const fn syntax(self) -> SyntaxAnchor {
        self.syntax
    }
}

/// The type expectation applied when an embedded constant expression is checked.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum ConstantExpressionExpectedType {
    /// A canonical type fixes the expectation directly.
    Resolved(TypeId),
    /// The declared type of the exact const parameter supplies the expectation.
    GenericParameter(GenericConstParameterSymbolId),
}

/// One source constant expression retained for later semantic checking.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct ConstantExpressionOccurrence {
    key: ConstantExpressionOccurrenceKey,
    expected_type: ConstantExpressionExpectedType,
}

impl ConstantExpressionOccurrence {
    /// Creates an embedded constant-expression occurrence.
    pub const fn new(key: ConstantExpressionOccurrenceKey, expected_type: ConstantExpressionExpectedType) -> Self {
        Self { key, expected_type }
    }

    /// Returns the stable source occurrence key.
    pub const fn key(self) -> ConstantExpressionOccurrenceKey {
        self.key
    }

    /// Returns the expected type source used during checking.
    pub const fn expected_type(self) -> ConstantExpressionExpectedType {
        self.expected_type
    }
}

/// One generic argument in a type-expression template.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum GenericArgumentTemplate {
    /// An imported or otherwise checked argument is already a semantic value.
    Resolved(GenericArgument),
    /// A type argument retains its recursively bound type template.
    Type(TypeExpressionTemplate),
    /// A const argument retains its source occurrence and expected type.
    Constant(ConstantExpressionOccurrence),
}

impl GenericArgumentTemplate {
    /// Returns the checked generic argument when no checking remains.
    pub const fn resolved_argument(&self) -> Option<GenericArgument> {
        match self {
            Self::Resolved(argument) => Some(*argument),
            Self::Type(ty) => match ty.resolved_type() {
                Some(ty) => Some(GenericArgument::Type(ty)),
                None => None,
            },
            Self::Constant(_) => None,
        }
    }
}

/// An applied trait whose constant-bearing arguments are not checked yet.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct TraitApplicationTemplate {
    definition: TraitSymbolId,
    parameters: Arc<[GenericParameterSymbolId]>,
    arguments: Arc<[GenericArgumentTemplate]>,
}

impl TraitApplicationTemplate {
    /// Creates a trait application template in generic parameter order.
    pub fn new(
        definition: TraitSymbolId,
        parameters: impl IntoIterator<Item = GenericParameterSymbolId>,
        arguments: impl IntoIterator<Item = GenericArgumentTemplate>,
    ) -> Self {
        Self {
            definition,
            parameters: shared_slice(parameters),
            arguments: shared_slice(arguments),
        }
    }

    /// Returns the applied trait definition.
    pub const fn definition(&self) -> TraitSymbolId {
        self.definition
    }

    /// Returns generic parameters in declaration order.
    pub fn parameters(&self) -> &[GenericParameterSymbolId] {
        &self.parameters
    }

    /// Returns generic arguments in declaration order.
    pub fn arguments(&self) -> &[GenericArgumentTemplate] {
        &self.arguments
    }

    /// Returns embedded constant expressions in deterministic argument order.
    pub fn constant_expressions(&self) -> Vec<ConstantExpressionOccurrence> {
        let mut occurrences = Vec::new();

        visit_arguments(&self.arguments, &mut |part| part.add_constant(&mut occurrences));

        occurrences
    }
}

/// One callable parameter whose type can contain embedded constant expressions.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct CallableParameterTypeTemplate {
    name: CallableParameterName,
    position: CallablePosition,
    mode: CallableParameterMode,
    ty: TypeExpressionTemplate,
}

impl CallableParameterTypeTemplate {
    /// Creates one callable parameter type template.
    pub const fn new(
        name: CallableParameterName,
        position: CallablePosition,
        mode: CallableParameterMode,
        ty: TypeExpressionTemplate,
    ) -> Self {
        Self { name, position, mode, ty }
    }

    /// Returns the caller-visible parameter name.
    pub const fn name(&self) -> &CallableParameterName {
        &self.name
    }

    /// Returns the caller-visible argument position policy.
    pub const fn position(&self) -> CallablePosition {
        self.position
    }

    /// Returns the parameter mutation mode.
    pub const fn mode(&self) -> CallableParameterMode {
        self.mode
    }

    /// Returns the parameter type template.
    pub const fn ty(&self) -> &TypeExpressionTemplate {
        &self.ty
    }

    /// Separates the parameter surface from its type template.
    pub fn into_parts(
        self,
    ) -> (
        CallableParameterName,
        CallablePosition,
        CallableParameterMode,
        TypeExpressionTemplate,
    ) {
        (self.name, self.position, self.mode, self.ty)
    }
}

/// A callable type whose component types can contain embedded constant expressions.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct CallableTypeTemplate {
    parameters: Arc<[CallableParameterTypeTemplate]>,
    variadic: bool,
    result: Arc<TypeExpressionTemplate>,
    constness: CallableConstness,
    trust: CallableTrust,
    abi: CallableAbi,
    phase_behaviors: CallablePhaseBehaviors,
}

impl CallableTypeTemplate {
    /// Creates one callable type template.
    pub fn new(
        parameters: impl IntoIterator<Item = CallableParameterTypeTemplate>,
        result: TypeExpressionTemplate,
        constness: CallableConstness,
        trust: CallableTrust,
        abi: CallableAbi,
        execution: CallableExecution,
    ) -> Self {
        Self {
            parameters: shared_slice(parameters),
            variadic: false,
            result: Arc::new(result),
            constness,
            trust,
            abi,
            phase_behaviors: CallablePhaseBehaviors::empty(execution),
        }
    }

    /// Returns this callable template with its trailing variadic argument contract.
    pub const fn with_variadic(mut self, variadic: bool) -> Self {
        self.variadic = variadic;

        self
    }

    /// Returns this callable template with complete caller-visible phase behavior.
    pub fn with_phase_behaviors(mut self, phase_behaviors: CallablePhaseBehaviors) -> Self {
        self.phase_behaviors = phase_behaviors;

        self
    }

    /// Returns parameters in declaration order.
    pub fn parameters(&self) -> &[CallableParameterTypeTemplate] {
        &self.parameters
    }

    /// Returns whether calls may supply promoted trailing positional arguments.
    pub const fn is_variadic(&self) -> bool {
        self.variadic
    }

    /// Returns the callable result type template.
    pub fn result(&self) -> &TypeExpressionTemplate {
        &self.result
    }

    /// Returns whether calls are allowed in constant contexts.
    pub const fn constness(&self) -> CallableConstness {
        self.constness
    }

    /// Returns whether calls execute synchronously or asynchronously.
    pub const fn execution(&self) -> CallableExecution {
        self.phase_behaviors.execution()
    }

    /// Returns the callable trust boundary.
    pub const fn trust(&self) -> CallableTrust {
        self.trust
    }

    /// Returns the caller-visible ABI.
    pub const fn abi(&self) -> CallableAbi {
        self.abi
    }

    /// Returns behavior for every callable execution phase.
    pub const fn phase_behaviors(&self) -> &CallablePhaseBehaviors {
        &self.phase_behaviors
    }
}

/// A target-independent bound type expression awaiting embedded constant checking.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum TypeExpressionTemplate {
    /// A constant-free type is already a canonical semantic type.
    Resolved(TypeId),
    /// A named type retains generic arguments in parameter order.
    Named {
        /// The exact named type definition.
        definition: NamedTypeSymbolId,
        /// Generic parameters in declaration order.
        parameters: Arc<[GenericParameterSymbolId]>,
        /// Generic arguments in parameter order.
        arguments: Arc<[GenericArgumentTemplate]>,
    },
    /// A named callable contract retains its declaration type and applied generic arguments.
    CallableContract {
        /// The exact callable-contract declaration.
        definition: crate::CallableContractSymbolId,
        /// The declared callable type before generic substitution.
        target: Arc<TypeExpressionTemplate>,
        /// Generic parameters in declaration order.
        parameters: Arc<[GenericParameterSymbolId]>,
        /// Generic arguments in parameter order.
        arguments: Arc<[GenericArgumentTemplate]>,
    },
    /// A type member of an inherent implementation is its declared type for the written subject.
    InherentTypeMember {
        /// The exact type member declaration.
        member: InherentTypeMemberSymbolId,
        /// The generic arguments that the written subject gives the member's implementation.
        implementation: GenericSubstitutionId,
        /// The declared type after generic substitution.
        ty: TypeId,
    },
    /// A type-valued member projection retains its applied trait and exact member.
    TypeValuedMemberProjection {
        subject: Arc<TypeExpressionTemplate>,
        application: TraitApplicationTemplate,
        member: TraitTypeMemberSymbolId,
    },
    /// A tuple retains element templates in source order.
    Tuple(Arc<[TypeExpressionTemplate]>),
    /// A fixed array retains its element template and length expression occurrence.
    Array {
        element: Arc<TypeExpressionTemplate>,
        length: ConstantExpressionOccurrence,
    },
    /// A flexible trailing array retains its element type template.
    FlexibleArray(Arc<TypeExpressionTemplate>),
    /// A slice retains its element type template.
    Slice(Arc<TypeExpressionTemplate>),
    /// A nullable type retains its target type template.
    Nullable(Arc<TypeExpressionTemplate>),
    /// A borrow retains its kind and target type template.
    Borrow {
        kind: BorrowKind,
        target: Arc<TypeExpressionTemplate>,
    },
    /// A trait view retains the applied trait template.
    TraitView(TraitApplicationTemplate),
    /// An owned indirection retains storage and target type templates.
    OwnedIndirection {
        storage: Arc<TypeExpressionTemplate>,
        target: Arc<TypeExpressionTemplate>,
    },
    /// A callable retains its complete caller-visible type template.
    Callable(CallableTypeTemplate),
}

impl TypeExpressionTemplate {
    /// Replaces the promises of body execution in a callable type.
    ///
    /// # Panics
    ///
    /// Panics when this is no callable type.
    pub fn with_body_execution_properties(
        self,
        semantic_values: &crate::SemanticValueStore,
        properties: Vec<crate::ExecutionProperty>,
    ) -> Result<Self, crate::SemanticValueStoreError> {
        match self {
            Self::Callable(callable) => {
                let phases = callable.phase_behaviors().clone().with_execution_properties(properties);

                Ok(Self::Callable(callable.with_phase_behaviors(phases)))
            }
            Self::Resolved(ty) => {
                let crate::TypeData::Callable(callable) = semantic_values.type_data(ty) else {
                    panic!("promises about execution belong to a callable type");
                };

                let phases = callable.phase_behaviors().clone().with_execution_properties(properties);
                let callable = callable.clone().with_phase_behaviors(phases);

                semantic_values
                    .intern_type(crate::TypeData::Callable(callable))
                    .map(Self::Resolved)
            }
            other => panic!("promises about execution belong to a callable type, not {other:?}"),
        }
    }

    /// Returns this template category's stable machine-readable name.
    pub const fn kind_name(&self) -> &'static str {
        match self {
            Self::Resolved(_) => "resolved",
            Self::Named { .. } => "named",
            Self::CallableContract { .. } => "callable_contract",
            Self::InherentTypeMember { .. } => "inherent_type_member",
            Self::TypeValuedMemberProjection { .. } => "type_valued_member_projection",
            Self::Tuple(_) => "tuple",
            Self::Array { .. } => "array",
            Self::FlexibleArray(_) => "flexible_array",
            Self::Slice(_) => "slice",
            Self::Nullable(_) => "nullable",
            Self::Borrow { .. } => "borrow",
            Self::TraitView(_) => "trait_view",
            Self::OwnedIndirection { .. } => "owned_indirection",
            Self::Callable(_) => "callable",
        }
    }

    /// Returns the canonical type if this template already stores one.
    pub const fn resolved_type(&self) -> Option<TypeId> {
        match self {
            Self::Resolved(ty) => Some(*ty),
            Self::Named { .. }
            | Self::CallableContract { .. }
            | Self::InherentTypeMember { .. }
            | Self::TypeValuedMemberProjection { .. }
            | Self::Tuple(_)
            | Self::Array { .. }
            | Self::FlexibleArray(_)
            | Self::Slice(_)
            | Self::Nullable(_)
            | Self::Borrow { .. }
            | Self::TraitView(_)
            | Self::OwnedIndirection { .. }
            | Self::Callable(_) => None,
        }
    }

    /// Returns embedded constant expressions in deterministic template order.
    pub fn constant_expressions(&self) -> Vec<ConstantExpressionOccurrence> {
        let mut occurrences = Vec::new();

        self.visit(&mut |part| part.add_constant(&mut occurrences));

        occurrences
    }

    /// Visits this template and every template and constant expression inside it, in deterministic template order.
    pub fn visit(&self, visitor: &mut impl FnMut(TypeExpressionTemplatePart<'_>)) {
        visitor(TypeExpressionTemplatePart::Type(self));

        match self {
            Self::Resolved(_) | Self::InherentTypeMember { .. } => {}
            Self::Named { arguments, .. } => visit_arguments(arguments, visitor),
            Self::CallableContract { target, arguments, .. } => {
                target.visit(visitor);
                visit_arguments(arguments, visitor);
            }
            Self::TypeValuedMemberProjection { subject, application, .. } => {
                subject.visit(visitor);
                visit_arguments(application.arguments(), visitor);
            }
            Self::Tuple(elements) => {
                for element in elements.iter() {
                    element.visit(visitor);
                }
            }
            Self::Array { element, length } => {
                element.visit(visitor);
                visitor(TypeExpressionTemplatePart::Constant(*length));
            }
            Self::FlexibleArray(part)
            | Self::Slice(part)
            | Self::Nullable(part)
            | Self::Borrow { target: part, .. } => part.visit(visitor),
            Self::TraitView(application) => visit_arguments(application.arguments(), visitor),
            Self::OwnedIndirection { storage, target } => {
                storage.visit(visitor);
                target.visit(visitor);
            }
            Self::Callable(callable) => {
                for parameter in callable.parameters() {
                    parameter.ty().visit(visitor);
                }

                callable.result().visit(visitor);
            }
        }
    }
}

/// One part that a walk over a type expression template visits.
#[derive(Clone, Copy, Debug)]
pub enum TypeExpressionTemplatePart<'template> {
    /// The template itself, or a type inside it.
    Type(&'template TypeExpressionTemplate),
    /// A constant expression, such as an array length.
    Constant(ConstantExpressionOccurrence),
}

impl TypeExpressionTemplatePart<'_> {
    fn add_constant(self, occurrences: &mut Vec<ConstantExpressionOccurrence>) {
        if let Self::Constant(occurrence) = self {
            occurrences.push(occurrence);
        }
    }
}

fn visit_arguments(arguments: &[GenericArgumentTemplate], visitor: &mut impl FnMut(TypeExpressionTemplatePart<'_>)) {
    for argument in arguments {
        match argument {
            GenericArgumentTemplate::Resolved(_) => {}
            GenericArgumentTemplate::Type(ty) => ty.visit(visitor),
            GenericArgumentTemplate::Constant(occurrence) => {
                visitor(TypeExpressionTemplatePart::Constant(*occurrence));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{ConstantExpressionOccurrence, TypeExpressionTemplate};

    #[test]
    fn template_values_are_send_and_sync() {
        fn assert_send_sync<T: Send + Sync>() {}

        assert_send_sync::<ConstantExpressionOccurrence>();
        assert_send_sync::<TypeExpressionTemplate>();
    }
}
