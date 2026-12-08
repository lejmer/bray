use std::sync::Arc;

use bray_base::{shared_slice, sorted_unique_shared_slice};
use bray_target::TargetIdentity;

use crate::{
    DependencyContractTemplateId, GenericSubstitutionId, IdMap, ImplementationInstanceId, LifecycleObligationKind,
    SemanticDecoder, SemanticIds, SemanticValue, SemanticVisitor, StaticSymbolId, SymbolIds, SymbolKey,
    TypeExpressionTemplate,
};

/// The owner domain of one static declaration instance.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
pub enum StaticStorageDuration {
    /// One instance belongs to each exact product instance.
    #[semantic(tag = 1)]
    Product,
    /// One instance belongs to each exact native-thread attachment.
    #[semantic(tag = 2)]
    ExactThread,
}

/// One selected static reference before or after its substitution becomes fully closed.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct StaticReferenceSelection<I: SemanticIds = SymbolIds> {
    instance: StaticInstanceKey<I>,
    closed: bool,
}

impl<I: SemanticIds> StaticReferenceSelection<I> {
    /// Selects a fully closed instance.
    pub const fn closed(instance: StaticInstanceKey<I>) -> Self {
        Self { instance, closed: true }
    }

    /// Selects an open template reference retained for later generic instantiation.
    pub const fn open(instance: StaticInstanceKey<I>) -> Self {
        Self { instance, closed: false }
    }

    /// Returns the selected identity, whether or not its substitution is closed.
    pub const fn instance(&self) -> &StaticInstanceKey<I> {
        &self.instance
    }

    /// Returns the closed instance when all arguments are concrete.
    pub const fn closed_instance(&self) -> Option<&StaticInstanceKey<I>> {
        if self.closed {
            Some(&self.instance)
        } else {
            None
        }
    }

    pub(crate) fn map_parts<J: SemanticIds, M: IdMap<I, J> + ?Sized>(
        &self,
        map: &mut M,
    ) -> Result<StaticReferenceSelection<J>, M::Error> {
        Ok(StaticReferenceSelection {
            instance: self.instance.map_ids(map)?,
            closed: self.closed,
        })
    }
}

impl StaticReferenceSelection {
    /// Returns the selected declaration template.
    pub const fn template(&self) -> StaticInstanceTemplateId {
        self.instance.template()
    }

    /// Returns the exact open or closed substitution.
    pub const fn substitution(&self) -> GenericSubstitutionId {
        self.instance.substitution
    }

    /// Returns the implementation choices retained by this exact selected reference.
    pub fn selected_witnesses(&self) -> &[ImplementationInstanceId] {
        &self.instance.selected_witnesses
    }

    /// Whether these references can select the same closed instance.
    pub fn may_share_instance(&self, other: &Self) -> bool {
        self == other
            || (self.template() == other.template()
                && self.target() == other.target()
                && (self.closed_instance().is_none() || other.closed_instance().is_none()))
    }

    /// Returns the selected target profile for this static reference.
    pub const fn target(&self) -> &TargetIdentity {
        &self.instance.target
    }
}

impl<I: SemanticIds> SemanticValue<I> for StaticReferenceSelection<I> {
    type Mapped<J: SemanticIds> = StaticReferenceSelection<J>;

    fn map_ids<J: SemanticIds, M: IdMap<I, J> + ?Sized>(&self, map: &mut M) -> Result<Self::Mapped<J>, M::Error> {
        map.static_selection(self)
    }

    fn visit<V: SemanticVisitor<I> + ?Sized>(&self, visitor: &mut V) -> Result<(), V::Error> {
        self.instance.visit(visitor)?;

        visitor.word(u32::from(self.closed))
    }

    fn decode<D: SemanticDecoder<I> + ?Sized>(decoder: &mut D) -> Result<Self, D::Error> {
        Ok(Self {
            instance: decoder.value()?,
            closed: decoder.value()?,
        })
    }
}

/// Stable identity of one open static-instance template.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct StaticInstanceTemplateId(StaticSymbolId);

impl StaticInstanceTemplateId {
    /// Creates the unique template identity for one static declaration.
    pub const fn new(declaration: StaticSymbolId) -> Self {
        Self(declaration)
    }

    /// Returns the declaration that uniquely owns this template.
    pub const fn declaration(self) -> StaticSymbolId {
        self.0
    }
}

/// Checked open semantics published for one static declaration.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct StaticInstanceTemplate {
    id: StaticInstanceTemplateId,
    duration: StaticStorageDuration,
    declared_type: TypeExpressionTemplate,
    dependency_contract: DependencyContractTemplateId,
    lifecycle_dependencies: Arc<[StaticSymbolId]>,
    lifecycle_obligations: Arc<[LifecycleObligationKind]>,
    witness_requirements: Arc<[SymbolKey]>,
}

impl StaticInstanceTemplate {
    /// Creates a checked open static-instance template.
    pub fn new(
        id: StaticInstanceTemplateId,
        duration: StaticStorageDuration,
        declared_type: TypeExpressionTemplate,
        dependency_contract: DependencyContractTemplateId,
        lifecycle_dependencies: impl IntoIterator<Item = StaticSymbolId>,
        lifecycle_obligations: impl IntoIterator<Item = LifecycleObligationKind>,
        witness_requirements: impl IntoIterator<Item = SymbolKey>,
    ) -> Self {
        Self {
            id,
            duration,
            declared_type,
            dependency_contract,
            lifecycle_dependencies: sorted_unique_shared_slice(lifecycle_dependencies),
            lifecycle_obligations: sorted_unique_shared_slice(lifecycle_obligations),
            witness_requirements: sorted_unique_shared_slice(witness_requirements),
        }
    }

    /// Returns this declaration-owned template's stable identity.
    pub const fn id(&self) -> StaticInstanceTemplateId {
        self.id
    }

    /// Returns the owner domain selected by the declaration surface.
    pub const fn duration(&self) -> StaticStorageDuration {
        self.duration
    }

    /// Returns the checked declared type template.
    pub const fn declared_type(&self) -> &TypeExpressionTemplate {
        &self.declared_type
    }

    /// Returns dependencies retained by the initialized value.
    pub const fn dependency_contract(&self) -> DependencyContractTemplateId {
        self.dependency_contract
    }

    /// Returns static instances that must remain alive until this instance completes cleanup.
    pub fn lifecycle_dependencies(&self) -> &[StaticSymbolId] {
        &self.lifecycle_dependencies
    }

    /// Returns lifecycle obligations attached after materialization.
    pub fn lifecycle_obligations(&self) -> &[LifecycleObligationKind] {
        &self.lifecycle_obligations
    }

    /// Returns selected-witness requirements in canonical declaration order.
    pub fn witness_requirements(&self) -> &[SymbolKey] {
        &self.witness_requirements
    }
}

/// Semantic identity of one selected static instance. The compiler materializes only closed ones.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
pub struct StaticInstanceKey<I: SemanticIds = SymbolIds> {
    declaration: I::Symbol<StaticSymbolId>,
    substitution: I::Substitution,
    selected_witnesses: Arc<[I::ImplementationInstance]>,
    target: TargetIdentity,
}

impl<I: SemanticIds> StaticInstanceKey<I> {
    /// Creates an identity from its exact semantic inputs, with witnesses in requirement order.
    pub fn new(
        declaration: I::Symbol<StaticSymbolId>,
        substitution: I::Substitution,
        selected_witnesses: impl IntoIterator<Item = I::ImplementationInstance>,
        target: TargetIdentity,
    ) -> Self {
        Self {
            declaration,
            substitution,
            selected_witnesses: shared_slice(selected_witnesses),
            target,
        }
    }

    /// Returns the instantiated static declaration.
    pub const fn declaration(&self) -> &I::Symbol<StaticSymbolId> {
        &self.declaration
    }
}

impl StaticInstanceKey {
    /// Returns the open template being instantiated.
    pub const fn template(&self) -> StaticInstanceTemplateId {
        StaticInstanceTemplateId::new(self.declaration)
    }

    /// Returns the exact normalized substitution.
    pub const fn substitution(&self) -> GenericSubstitutionId {
        self.substitution
    }

    /// Returns the exact selected implementations in requirement order.
    pub fn selected_witnesses(&self) -> &[ImplementationInstanceId] {
        &self.selected_witnesses
    }

    /// Returns the selected target-profile identity.
    pub const fn target(&self) -> &TargetIdentity {
        &self.target
    }
}

#[cfg(test)]
mod tests {
    use super::{StaticInstanceKey, StaticInstanceTemplate};

    #[test]
    fn static_semantics_are_send_and_sync() {
        fn assert_send_sync<T: Send + Sync>() {}

        assert_send_sync::<StaticInstanceTemplate>();
        assert_send_sync::<StaticInstanceKey>();
    }
}
