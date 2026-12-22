use bray_symbols::{CallableInstanceData, ImplementationInstanceId, ImplementationRequirementKey, TypeId};

use crate::{BoundExpressionId, BoundIterationSource, IterationSourceMode};

/// The checked types participating in one selected iteration.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct SelectedIterationTypes {
    source: TypeId,
    cursor: TypeId,
    element: TypeId,
}

impl SelectedIterationTypes {
    /// Creates one source, cursor, and element type relationship.
    pub const fn new(source: TypeId, cursor: TypeId, element: TypeId) -> Self {
        Self { source, cursor, element }
    }

    /// Returns the checked source type.
    pub const fn source(self) -> TypeId {
        self.source
    }

    /// Returns the selected cursor type.
    pub const fn cursor(self) -> TypeId {
        self.cursor
    }

    /// Returns the selected element type.
    pub const fn element(self) -> TypeId {
        self.element
    }
}

/// One operation of an iteration protocol, with the implementation that provides it.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct SelectedIterationProtocolOperation {
    requirement: ImplementationRequirementKey,
    witness: Option<ImplementationInstanceId>,
    member: CallableInstanceData,
    callable: CallableInstanceData,
}

impl SelectedIterationProtocolOperation {
    /// Creates an operation that `fulfillment` of the implementation `witness` provides.
    pub const fn implemented(
        requirement: ImplementationRequirementKey,
        witness: ImplementationInstanceId,
        member: CallableInstanceData,
        fulfillment: CallableInstanceData,
    ) -> Self {
        Self {
            requirement,
            witness: Some(witness),
            member,
            callable: fulfillment,
        }
    }

    /// Creates an operation of a generic type, whose implementation the generic arguments select.
    pub const fn constrained(requirement: ImplementationRequirementKey, member: CallableInstanceData) -> Self {
        Self {
            requirement,
            witness: None,
            member,
            callable: member,
        }
    }

    /// Returns the type and the trait that select the implementation.
    pub const fn requirement(&self) -> ImplementationRequirementKey {
        self.requirement
    }

    /// Returns the implementation, or nothing when the generic arguments select it.
    pub const fn witness(&self) -> Option<ImplementationInstanceId> {
        self.witness
    }

    /// Returns the member of the trait.
    pub const fn member(&self) -> CallableInstanceData {
        self.member
    }

    /// Returns the function that a call names: the one of the implementation, or the member of the trait when the
    /// generic arguments select the implementation.
    pub const fn callable(&self) -> CallableInstanceData {
        self.callable
    }
}

/// The exact protocols and operations selected for one iteration source occurrence.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct SelectedIterationSource {
    expression: BoundExpressionId,
    source: BoundIterationSource,
    types: SelectedIterationTypes,
    iterable: SelectedIterationProtocolOperation,
    iterator: SelectedIterationProtocolOperation,
    is_finite: bool,
}

impl SelectedIterationSource {
    /// Creates one complete selected iteration source.
    pub const fn new(
        expression: BoundExpressionId,
        source: BoundIterationSource,
        types: SelectedIterationTypes,
        iterable: SelectedIterationProtocolOperation,
        iterator: SelectedIterationProtocolOperation,
    ) -> Self {
        Self {
            expression,
            source,
            types,
            iterable,
            iterator,
            is_finite: false,
        }
    }

    /// Returns this selection with a cursor that implements `FiniteIterator`.
    pub const fn finite(mut self) -> Self {
        self.is_finite = true;

        self
    }

    /// Whether the cursor implements `FiniteIterator`, so that it returns `none` after a limited number of elements.
    pub const fn is_finite(&self) -> bool {
        self.is_finite
    }

    /// Returns the iteration expression owning this selection.
    pub const fn expression(&self) -> BoundExpressionId {
        self.expression
    }

    /// Returns the iteration source expression.
    pub const fn source(&self) -> BoundExpressionId {
        self.source.expression()
    }

    /// Returns how the source is accessed.
    pub const fn mode(&self) -> IterationSourceMode {
        self.source.mode()
    }

    /// Returns the checked source type.
    pub const fn source_type(&self) -> TypeId {
        self.types.source()
    }

    /// Returns the selected cursor type.
    pub const fn cursor_type(&self) -> TypeId {
        self.types.cursor()
    }

    /// Returns the selected element type.
    pub const fn element_type(&self) -> TypeId {
        self.types.element()
    }

    /// Returns the operation that makes the cursor from the source.
    pub const fn iterable(&self) -> SelectedIterationProtocolOperation {
        self.iterable
    }

    /// Returns the operation that takes the next element from the cursor.
    pub const fn iterator(&self) -> SelectedIterationProtocolOperation {
        self.iterator
    }

    /// Returns the function that makes the cursor from the source.
    pub const fn iterate(&self) -> CallableInstanceData {
        self.iterable.callable()
    }

    /// Returns the function that takes the next element from the cursor.
    pub const fn next(&self) -> CallableInstanceData {
        self.iterator.callable()
    }
}
