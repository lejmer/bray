use std::sync::Arc;

use bray_base::shared_slice;

use crate::{SemanticIds, SemanticValue, StaticStorageDuration, SymbolIds, SymbolOrdinal};

/// A formal source-independent root referenced by a dependency contract.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
#[semantic(family = Dependency)]
pub enum DependencySubjectRoot<I: SemanticIds = SymbolIds> {
    /// The callable receiver.
    #[semantic(tag = 1)]
    Receiver,
    /// A callable parameter by stable declaration ordinal.
    #[semantic(tag = 2)]
    Parameter(SymbolOrdinal),
    /// The callable result.
    #[semantic(tag = 3)]
    Result,
    /// Storage owned by the evaluation whose returned contract is being inferred.
    #[semantic(tag = 4)]
    EvaluationStorage,
    /// A scoped declaration capability by stable ordinal.
    #[semantic(tag = 5)]
    ScopedCapability(SymbolOrdinal),
    /// A required selected implementation witness.
    #[semantic(tag = 6)]
    ImplementationWitness(I::ImplementationInstance),
    /// An implementation witness selected when its generic subject becomes concrete.
    #[semantic(tag = 7)]
    ImplementationRequirement(I::ImplementationRequirement),
    /// Declaration-wide region for a product static.
    #[semantic(tag = 8)]
    ProductStatic(I::Symbol<crate::StaticSymbolId>),
    /// Declaration-wide region for a native-thread static.
    #[semantic(tag = 9)]
    ExactThreadStatic(I::Symbol<crate::StaticSymbolId>),
    /// Exact selected storage in the product or thread domain.
    #[semantic(tag = 10)]
    StaticInstance(I::StaticReference, StaticStorageDuration),
}

impl Copy for DependencySubjectRoot {}

impl<I: SemanticIds> DependencySubjectRoot<I> {
    /// Whether this root names a static declaration region or an exact selection.
    pub const fn is_static(&self) -> bool {
        self.static_duration().is_some()
    }

    /// Returns the ownership domain of a static region or selection.
    pub const fn static_duration(&self) -> Option<StaticStorageDuration> {
        match self {
            Self::ProductStatic(_) => Some(StaticStorageDuration::Product),
            Self::ExactThreadStatic(_) => Some(StaticStorageDuration::ExactThread),
            Self::StaticInstance(_, duration) => Some(*duration),
            _ => None,
        }
    }

    /// Position of this formal among the evaluated receiver and arguments.
    pub fn input_ordinal(&self, has_receiver: bool) -> Option<SymbolOrdinal> {
        match self {
            Self::Receiver if has_receiver => Some(SymbolOrdinal::new(0)),
            Self::Parameter(ordinal) => Some(SymbolOrdinal::new(
                ordinal
                    .raw()
                    .checked_add(u32::from(has_receiver))
                    .expect("formal ordinal fits receiver-first order"),
            )),
            _ => None,
        }
    }
}

impl DependencySubjectRoot {
    /// Returns the declaration that can bound this static region.
    pub fn static_declaration(self, values: &crate::SemanticValueStore) -> Option<crate::StaticSymbolId> {
        match self {
            Self::ProductStatic(declaration) | Self::ExactThreadStatic(declaration) => Some(declaration),
            Self::StaticInstance(reference, _) => Some(values.static_reference(reference).template().declaration()),
            _ => None,
        }
    }
}

/// One source-independent projection from a formal dependency subject.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
#[semantic(family = Dependency)]
pub enum DependencyProjection<I: SemanticIds = SymbolIds> {
    /// A named product field.
    #[semantic(tag = 1)]
    ProductField(I::Symbol<crate::StructFieldSymbolId>),
    /// A tuple element by stable ordinal.
    #[semantic(tag = 2)]
    TupleElement(SymbolOrdinal),
    /// An array or slice element selected by a checked constant term.
    #[semantic(tag = 3)]
    Element(I::ConstantTerm),
    /// A region in an unspecified array or slice element, without an exact address.
    #[semantic(tag = 4)]
    AnyElement,
    /// The value reached through a raw data address. Establishes no access or ownership.
    #[semantic(tag = 5)]
    AddressTarget,
    /// The present value of a nullable subject.
    #[semantic(tag = 6)]
    NullableValue,
    /// A named payload field of one union variant.
    #[semantic(tag = 7)]
    UnionPayloadField {
        /// The variant that declares the field.
        variant: I::Symbol<crate::UnionVariantSymbolId>,
        /// The selected payload field.
        field: I::Symbol<crate::UnionPayloadFieldSymbolId>,
    },
    /// The target owned through an indirection layer.
    #[semantic(tag = 8)]
    OwnedTarget,
    /// Inline protected storage. This projection establishes neither initialization nor access authority.
    #[semantic(tag = 9)]
    UninitPayload,
}

impl Copy for DependencyProjection {}

/// A formal root plus its ordered source-independent projection path.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
#[semantic(family = Dependency, check = validate)]
pub struct DependencySubject<I: SemanticIds = SymbolIds> {
    root: DependencySubjectRoot<I>,
    projections: Arc<[DependencyProjection<I>]>,
}

impl<I: SemanticIds> DependencySubject<I> {
    /// Creates a formal dependency subject.
    pub fn new(root: DependencySubjectRoot<I>, projections: impl IntoIterator<Item = DependencyProjection<I>>) -> Self {
        Self { root, projections: shared_slice(projections) }
    }

    /// Creates a formal subject without projections.
    pub fn root(root: DependencySubjectRoot<I>) -> Self {
        Self::new(root, [])
    }

    /// Returns the formal root.
    pub fn subject_root(&self) -> DependencySubjectRoot<I> {
        // Compiler roots are `Copy`. Only artifact-local roots own a static reference record.
        self.root.clone()
    }

    /// Returns the ordered projection path.
    pub fn projections(&self) -> &[DependencyProjection<I>] {
        &self.projections
    }

    /// Checks that the projections can apply to the root. An implementation requirement names a
    /// selected witness, which has no storage to project.
    fn validate(&self) -> Result<(), bray_diagnostics::DiagnosticSemanticValueDefect> {
        if matches!(self.root, DependencySubjectRoot::ImplementationRequirement(_)) && !self.projections.is_empty() {
            return Err(bray_diagnostics::DiagnosticSemanticValueDefect::RequirementSubjectProjection);
        }

        Ok(())
    }

    /// Whether the other subject is the same subtree or a descendant with the same formal root.
    pub fn contains(&self, other: &Self) -> bool {
        self.root == other.root && other.projections.starts_with(&self.projections)
    }
}
