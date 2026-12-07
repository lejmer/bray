use std::sync::Arc;

use super::super::{ConstantTermId, DependencyProjection};

/// A value operation whose operands are evaluated snapshots, not possible regions.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, crate::SemanticValue)]
#[semantic(instance(Projection = crate::DependencyProjection<I>))]
#[semantic(family = Dependency)]
pub enum CapturedValueOperation<Projection = DependencyProjection> {
    /// Select current data from an already captured value.
    #[semantic(tag = 1)]
    Select(Projection),
    /// An initialized prefix owned through the checked descriptor field.
    #[semantic(tag = 2)]
    OwningStorage(Projection),
    /// Read current contents through an admitted reference at the execution boundary.
    #[semantic(tag = 3)]
    Read,
    /// A captured reference descriptor and its current reached observation.
    #[semantic(tag = 4)]
    Reference,
    /// Current data belonging to an actual owned value identity.
    #[semantic(tag = 5)]
    Owned,
    /// Copied data observed independently of ownership of its source.
    #[semantic(tag = 6)]
    Scalar,
    /// Retain ordinary inline data while reached and protected observations remain independent.
    #[semantic(tag = 7)]
    Inline,
    /// An explicitly present nullable containing the same captured payload value.
    #[semantic(tag = 8)]
    Present,
    /// Ordinary checked scalar addition.
    #[semantic(tag = 9)]
    Add,
    /// Ordinary checked scalar subtraction.
    #[semantic(tag = 10)]
    Subtract,
    /// An initialized prefix containing no values or cleanup duties.
    #[semantic(tag = 11)]
    EmptyPrefix,
    /// Transfer one complete value into the end of an initialized prefix.
    #[semantic(tag = 12)]
    Append,
    /// Transfer the last initialized value out of a nonempty prefix.
    #[semantic(tag = 13)]
    Last,
    /// Retain the prefix after its last value has been transferred out.
    #[semantic(tag = 14)]
    Remainder,
}

impl<Projection> CapturedValueOperation<Projection> {
    /// Number of actual evaluated operands required by this operation.
    pub const fn operand_count(&self) -> usize {
        match self {
            Self::EmptyPrefix => 0,
            Self::Append | Self::Reference | Self::Owned | Self::Scalar | Self::Add | Self::Subtract => 2,
            Self::Select(_)
            | Self::OwningStorage(_)
            | Self::Read
            | Self::Inline
            | Self::Present
            | Self::Last
            | Self::Remainder => 1,
        }
    }
}

/// The checked dispatch selection held by a deferred invocation, independent of its evaluated arguments.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, crate::SemanticValue)]
#[semantic(instance(Callable = I::CallableInstance, Type = I::Ty, Requirement = I::ImplementationRequirement, Witness = I::ImplementationInstance))]
#[semantic(family = Dependency)]
pub struct CapturedCallable<
    Callable = crate::CallableInstanceId,
    Type = crate::TypeId,
    Requirement = crate::ImplementationRequirementKey,
    Witness = crate::ImplementationInstanceId,
> {
    /// Selected declaration and generic substitution.
    pub instance: Callable,
    /// Instantiated callable signature of the selected declaration.
    pub signature: Type,
    /// The checked receiver type when capture zero holds a receiver.
    pub receiver: Option<Type>,
    /// Generic constraint providing dispatch, when applicable.
    pub requirement: Option<Requirement>,
    /// Implementation selected for this call.
    pub dispatch: Option<Witness>,
    /// Other implementations required by the substituted body.
    pub witnesses: Arc<[Witness]>,
}

/// An immutable portable expression for a whole value and its owning children.
/// Input nodes name actual entry values. They never denote may-dependency bounds.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, crate::SemanticValue)]
#[semantic(instance(Input = I::ConstantTerm, Projection = crate::DependencyProjection<I>, Static = crate::StaticReferenceSelection<I>, Callee = crate::CapturedCallable<I::CallableInstance, I::Ty, I::ImplementationRequirement, I::ImplementationInstance>, Variant = I::Symbol<crate::UnionVariantSymbolId>))]
#[semantic(family = Dependency, recursive)]
pub enum CapturedValueTemplate<
    Input = ConstantTermId,
    Projection = DependencyProjection,
    Static = crate::StaticReferenceSelection,
    Callee = CapturedCallable,
    Variant = crate::UnionVariantSymbolId,
> {
    /// The actual value bound to a receiver-first formal term.
    #[semantic(tag = 1)]
    Input(Input),
    /// Ordinary scalar data, with no ownership or cleanup duty from its inputs.
    #[semantic(tag = 2)]
    Data(Input),
    /// The exact selected static instance, including its substitution, witnesses and target.
    #[semantic(tag = 3)]
    Static(Static),
    /// Feasible lazy invocations, each retaining its own guard and actual environment.
    #[semantic(tag = 4)]
    Deferred {
        /// Complete selected environments. Callees do not supply runtime allocation identity.
        #[expect(
            clippy::type_complexity,
            reason = "the SemanticValue derive reads the structure of this field from its spelled type, so an alias would hide it"
        )]
        alternatives: Arc<[CapturedDeferredInvocation<Input, Projection, Static, Callee, Variant>]>,
        /// An opaque producer is also feasible. This does not assert an empty capture set.
        unknown: bool,
    },
    /// An independently produced value with no asserted relation to an input.
    /// Unknown contents do not mean an empty initialized prefix.
    #[semantic(tag = 5)]
    Unknown,
    /// Evaluated whole-value storage operation.
    #[semantic(tag = 6)]
    Operation(CapturedValueOperation<Projection>, Arc<[Self]>),
    /// A constructed union carries its actual discriminant with its payload.
    #[semantic(tag = 7)]
    Tagged(Variant, Arc<Self>),
    /// Replace actual children while retaining the rest of the captured base.
    #[semantic(tag = 8)]
    Aggregate {
        /// The evaluated base value, or explicit unknown for a fresh aggregate.
        base: Arc<Self>,
        /// Actual replacement children, one per distinct projection.
        #[semantic(set)]
        fields: Arc<[(Projection, Self)]>,
    },
}

/// One guarded latent invocation over the complete values captured at formation.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, crate::SemanticValue)]
#[semantic(instance(Input = I::ConstantTerm, Projection = crate::DependencyProjection<I>, Static = crate::StaticReferenceSelection<I>, Callee = crate::CapturedCallable<I::CallableInstance, I::Ty, I::ImplementationRequirement, I::ImplementationInstance>, Variant = I::Symbol<crate::UnionVariantSymbolId>))]
#[semantic(family = Dependency)]
pub struct CapturedDeferredInvocation<
    Input = ConstantTermId,
    Projection = DependencyProjection,
    Static = crate::StaticReferenceSelection,
    Callee = CapturedCallable,
    Variant = crate::UnionVariantSymbolId,
> {
    /// Ordinary selection facts in the containing value's entry scope.
    pub guard: Option<Input>,
    /// Exact semantic callee and witnesses. Formal arguments index this environment.
    pub call: Option<Arc<Callee>>,
    /// Complete captured inputs in receiver-first order.
    #[expect(
        clippy::type_complexity,
        reason = "the SemanticValue derive reads the structure of this field from its spelled type, so an alias would hide it"
    )]
    pub captures: Arc<[CapturedValueTemplate<Input, Projection, Static, Callee, Variant>]>,
    /// Captures whose ownership and cleanup duties belong to this frame.
    pub owned_inputs: Arc<[crate::SymbolOrdinal]>,
}

impl<Input, Projection, Static, Callee, Variant> CapturedValueTemplate<Input, Projection, Static, Callee, Variant> {
    /// Visits shared expression structure in deterministic operand order.
    pub fn nodes(&self) -> impl Iterator<Item = &Self> {
        let mut pending = vec![self];

        std::iter::from_fn(move || {
            let node = pending.pop()?;

            match node {
                Self::Operation(_, values) => pending.extend(values.iter().rev()),
                Self::Tagged(_, value) => pending.push(value),
                Self::Aggregate { base, fields } => {
                    pending.extend(fields.iter().rev().map(|(_, value)| value));
                    pending.push(base);
                }
                Self::Deferred { alternatives, .. } => pending.extend(
                    alternatives
                        .iter()
                        .rev()
                        .flat_map(|alternative| alternative.captures.iter().rev()),
                ),
                Self::Input(_) | Self::Data(_) | Self::Static(_) | Self::Unknown => {}
            }

            Some(node)
        })
    }

    /// Visits selectors retained by this actual value expression.
    pub fn projections(&self) -> impl Iterator<Item = &Projection> {
        self.nodes().flat_map(|node| {
            let (selected, fields) = match node {
                Self::Operation(
                    CapturedValueOperation::Select(field) | CapturedValueOperation::OwningStorage(field),
                    _,
                ) => (Some(field), &[][..]),
                Self::Aggregate { fields, .. } => (None, fields.as_ref()),
                _ => (None, &[][..]),
            };

            selected.into_iter().chain(fields.iter().map(|(field, _)| field))
        })
    }

    /// Visits the formal terms needed to bind this immutable expression.
    pub fn inputs(&self) -> impl Iterator<Item = &Input> {
        self.nodes().filter_map(|node| match node {
            Self::Input(input) => Some(input),
            _ => None,
        })
    }

    /// Visits selected deferred callables independently from the captured argument terms.
    pub fn callees(&self) -> impl Iterator<Item = &Callee> {
        self.nodes()
            .flat_map(|node| match node {
                Self::Deferred { alternatives, .. } => alternatives.as_ref(),
                _ => &[],
            })
            .filter_map(|alternative| alternative.call.as_deref())
    }

    /// Visits the actual union discriminants carried by this value expression.
    pub fn variants(&self) -> impl Iterator<Item = &Variant> {
        self.nodes().filter_map(|node| match node {
            Self::Tagged(variant, _) => Some(variant),
            _ => None,
        })
    }

    /// Remaps portable identities while preserving the complete value expression.
    pub fn try_map<E, OtherInput, OtherProjection, OtherStatic, OtherCallee, OtherVariant>(
        &self,
        input: &mut impl FnMut(&Input) -> Result<OtherInput, E>,
        projection: &mut impl FnMut(&Projection) -> Result<OtherProjection, E>,
        static_root: &mut impl FnMut(&Static) -> Result<OtherStatic, E>,
        callee: &mut impl FnMut(&Callee) -> Result<OtherCallee, E>,
        variant: &mut impl FnMut(&Variant) -> Result<OtherVariant, E>,
    ) -> Result<CapturedValueTemplate<OtherInput, OtherProjection, OtherStatic, OtherCallee, OtherVariant>, E> {
        use CapturedValueTemplate as Value;

        Ok(match self {
            Self::Input(value) => Value::Input(input(value)?),
            Self::Data(value) => Value::Data(input(value)?),
            Self::Static(value) => Value::Static(static_root(value)?),
            Self::Deferred { alternatives, unknown } => Value::Deferred {
                alternatives: alternatives
                    .iter()
                    .map(|alternative| {
                        Ok(CapturedDeferredInvocation {
                            guard: alternative.guard.as_ref().map(&mut *input).transpose()?,
                            call: alternative.call.as_deref().map(&mut *callee).transpose()?.map(Arc::new),
                            captures: alternative
                                .captures
                                .iter()
                                .map(|value| value.try_map(input, projection, static_root, callee, variant))
                                .collect::<Result<_, E>>()?,
                            owned_inputs: Arc::clone(&alternative.owned_inputs),
                        })
                    })
                    .collect::<Result<_, E>>()?,
                unknown: *unknown,
            },
            Self::Unknown => Value::Unknown,
            Self::Tagged(tag, value) => Value::Tagged(
                variant(tag)?,
                Arc::new(value.try_map(input, projection, static_root, callee, variant)?),
            ),
            Self::Operation(operation, values) => Value::Operation(
                match operation {
                    CapturedValueOperation::Select(field) => CapturedValueOperation::Select(projection(field)?),
                    CapturedValueOperation::OwningStorage(field) => {
                        CapturedValueOperation::OwningStorage(projection(field)?)
                    }
                    CapturedValueOperation::Read => CapturedValueOperation::Read,
                    CapturedValueOperation::Reference => CapturedValueOperation::Reference,
                    CapturedValueOperation::Owned => CapturedValueOperation::Owned,
                    CapturedValueOperation::Scalar => CapturedValueOperation::Scalar,
                    CapturedValueOperation::Inline => CapturedValueOperation::Inline,
                    CapturedValueOperation::Present => CapturedValueOperation::Present,
                    CapturedValueOperation::Add => CapturedValueOperation::Add,
                    CapturedValueOperation::Subtract => CapturedValueOperation::Subtract,
                    CapturedValueOperation::EmptyPrefix => CapturedValueOperation::EmptyPrefix,
                    CapturedValueOperation::Append => CapturedValueOperation::Append,
                    CapturedValueOperation::Last => CapturedValueOperation::Last,
                    CapturedValueOperation::Remainder => CapturedValueOperation::Remainder,
                },
                values
                    .iter()
                    .map(|value| value.try_map(input, projection, static_root, callee, variant))
                    .collect::<Result<_, _>>()?,
            ),
            Self::Aggregate { base, fields } => Value::Aggregate {
                base: Arc::new(base.try_map(input, projection, static_root, callee, variant)?),
                fields: fields
                    .iter()
                    .map(|(field, value)| {
                        Ok((
                            projection(field)?,
                            value.try_map(input, projection, static_root, callee, variant)?,
                        ))
                    })
                    .collect::<Result<_, E>>()?,
            },
        })
    }
}
