use std::sync::Arc;

use bray_symbols::{CallableInstanceData, ImplementationRequirementKey, TypeId};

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

    /// Returns the type and the trait that select the implementation of a conversion for a generic type.
    pub const fn constrained_requirement(&self) -> Option<ImplementationRequirementKey> {
        match self {
            Self::TraitConstraint { requirement, .. } => Some(*requirement),
            _ => None,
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
                ConversionTarget::Composite(conversions) => pending.extend(conversions.iter().rev()),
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
        Self { source_type, target_type, target }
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
