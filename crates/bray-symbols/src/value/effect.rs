use std::sync::Arc;

use bray_diagnostics::DiagnosticSemanticValueDefect;

use super::{DependencyFailureKind, DependencyProjection, DependencySubject};

/// Possible transitions and the prefixes that can reach each completion channel.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct DependencyEffectOutcomes<Effect> {
    possible: Arc<[Effect]>,
    normal: Arc<[Effect]>,
    abnormal: Option<Arc<[Effect]>>,
    failures: [Option<Arc<[Effect]>>; 2],
}

impl<Effect: Ord + Clone> DependencyEffectOutcomes<Effect> {
    /// Creates a conservative contract in which every transition can occur on either outcome.
    pub fn new(effects: impl IntoIterator<Item = Effect>) -> Self {
        Self::from_envelope(bray_base::sorted_unique_shared_slice(effects))
    }

    fn from_envelope(possible: Arc<[Effect]>) -> Self {
        Self {
            normal: Arc::clone(&possible),
            possible,
            abnormal: None,
            failures: [None, None],
        }
    }

    pub(super) fn with_unselected_outcomes(&self) -> Self {
        Self::from_envelope(Arc::clone(&self.possible))
    }

    /// Records normal transitions, retaining them among all possible transitions.
    pub fn with_normal(mut self, effects: impl IntoIterator<Item = Effect>) -> Self {
        self.normal = bray_base::sorted_unique_shared_slice(effects);

        if self.normal == self.possible {
            self.normal = Arc::clone(&self.possible);
        } else if self.normal.iter().any(|effect| self.possible.binary_search(effect).is_err()) {
            // The outcomes own descriptors and share their immutable identities and paths.
            self.possible =
                bray_base::sorted_unique_shared_slice(self.possible.iter().chain(self.normal.iter()).cloned());
        }

        self
    }

    /// Records a bound for the prefix that can reach abnormal completion.
    pub fn with_abnormal(mut self, effects: impl IntoIterator<Item = Effect>) -> Self {
        let effects = bray_base::sorted_unique_shared_slice(effects);

        if effects.iter().any(|effect| self.possible.binary_search(effect).is_err()) {
            self.possible = bray_base::sorted_unique_shared_slice(self.possible.iter().chain(&*effects).cloned());
        }

        self.abnormal = Some(effects);
        self.failures = [None, None];

        self
    }

    /// Installs distinct resolved prefixes and derives their common envelope.
    pub fn with_failure_prefixes(self, failures: [Arc<[Effect]>; 2]) -> Self {
        let combined = failures.iter().flat_map(|effects| effects.iter().cloned());
        let mut outcomes = self.with_abnormal(combined);

        outcomes.failures = failures.map(Some);

        outcomes
    }

    /// Joins possible execution paths without changing their outcome guards.
    pub fn merge(&mut self, incoming: &Self) -> bool {
        if self == incoming {
            return false;
        }

        let mut merged = Self::new(self.possible.iter().chain(incoming.possible.iter()).cloned())
            .with_normal(self.normal.iter().chain(incoming.normal.iter()).cloned());

        if let (Some(left), Some(right)) = (&self.abnormal, &incoming.abnormal) {
            merged = merged.with_abnormal(left.iter().chain(&**right).cloned());
        }

        if self.failures.iter().chain(&incoming.failures).any(Option::is_some) {
            merged = merged.with_failure_prefixes(DependencyFailureKind::ALL.map(|kind| {
                bray_base::sorted_unique_shared_slice(self.failure(kind).iter().chain(incoming.failure(kind)).cloned())
            }));
        }

        let changed = *self != merged;

        *self = merged;

        changed
    }

    /// Translates identities while preserving the outcome of every transition.
    pub fn try_map<Mapped: Ord + Clone, Error>(
        &self,
        mut map: impl FnMut(&Effect) -> Result<Mapped, Error>,
    ) -> Result<DependencyEffectOutcomes<Mapped>, Error> {
        self.try_flat_map(|effect| map(effect).map(std::iter::once))
    }

    /// Binds each transition once, retaining its outcome guards on every resolved alternative.
    pub fn try_flat_map<Mapped: Ord + Clone, Produced: IntoIterator<Item = Mapped>, Error>(
        &self,
        mut map: impl FnMut(&Effect) -> Result<Produced, Error>,
    ) -> Result<DependencyEffectOutcomes<Mapped>, Error> {
        self.try_flat_map_selected(false, std::iter::empty(), |effect, _| Ok((true, [false; 2], map(effect)?)))
    }

    /// Binds the possible envelope once while selecting each transition's reached channels.
    ///
    /// When the caller has a complete failure table, its two selections replace the
    /// template's unfiltered failure channels. An opaque body uses those channels directly.
    pub fn try_flat_map_selected<'effect, Mapped: Ord + Clone, Produced: IntoIterator<Item = Mapped>, Error>(
        &'effect self,
        select_failures: bool,
        additional_failure_effects: impl IntoIterator<Item = &'effect Effect>,
        mut bind: impl FnMut(&Effect, bool) -> Result<(bool, [bool; 2], Produced), Error>,
    ) -> Result<DependencyEffectOutcomes<Mapped>, Error> {
        let mut possible = Vec::with_capacity(self.possible.len());
        let mut normal = Vec::with_capacity(self.normal.len());
        let mut abnormal = (select_failures || self.abnormal.is_some()).then(Vec::new);

        let mut failures = self
            .failures
            .each_ref()
            .map(|effects| (select_failures || effects.is_some()).then(Vec::new));

        let selected_effects = self.possible.iter().map(|effect| (effect, true)).chain(
            additional_failure_effects
                .into_iter()
                .filter(|effect| self.possible.binary_search(effect).is_err())
                .map(|effect| (effect, false)),
        );

        for (effect, in_envelope) in selected_effects {
            let (admitted_normal, admitted_failures, resolved) = bind(effect, in_envelope)?;

            let on_normal_path = admitted_normal
                && in_envelope
                && (Arc::ptr_eq(&self.normal, &self.possible) || self.normal.binary_search(effect).is_ok());

            let on_failure_paths = if select_failures {
                admitted_failures
            } else {
                self.failures
                    .each_ref()
                    .map(|effects| effects.as_ref().is_some_and(|effects| effects.binary_search(effect).is_ok()))
            };

            let on_abnormal_path = if select_failures {
                on_failure_paths.into_iter().any(|selected| selected)
            } else {
                self.abnormal
                    .as_ref()
                    .is_some_and(|effects| effects.binary_search(effect).is_ok())
            };

            for mapped in resolved {
                if on_normal_path {
                    normal.push(mapped.clone());
                }

                if on_abnormal_path {
                    abnormal
                        .as_mut()
                        .expect("a selected failure has an abnormal envelope")
                        .push(mapped.clone());
                }

                for (selected, output) in on_failure_paths.into_iter().zip(&mut failures) {
                    if selected {
                        output.as_mut().expect("a selected failure has a channel").push(mapped.clone());
                    }
                }

                possible.push(mapped);
            }
        }

        let possible = bray_base::sorted_unique_shared_slice(possible);
        let normal = bray_base::sorted_unique_shared_slice(normal);

        let normal = if normal == possible {
            Arc::clone(&possible)
        } else {
            normal
        };

        Ok(DependencyEffectOutcomes {
            possible,
            normal,
            abnormal: abnormal.map(bray_base::sorted_unique_shared_slice),
            failures: failures.map(|effects| effects.map(bray_base::sorted_unique_shared_slice)),
        })
    }
}

/// Only the possible effects belong to the value. The containing contract derives the effects of
/// each completion channel from its outcomes.
impl<I: crate::SemanticIds, Effect: crate::SemanticValue<I>> crate::SemanticValue<I>
    for DependencyEffectOutcomes<Effect>
{
    type Mapped<J: crate::SemanticIds> = DependencyEffectOutcomes<Effect::Mapped<J>>;

    fn map_ids<J: crate::SemanticIds, M: crate::IdMap<I, J> + ?Sized>(
        &self,
        map: &mut M,
    ) -> Result<Self::Mapped<J>, M::Error> {
        map.set(&self.possible).map(DependencyEffectOutcomes::from_envelope)
    }

    fn visit<V: crate::SemanticVisitor<I> + ?Sized>(&self, visitor: &mut V) -> Result<(), V::Error> {
        visitor.set(&self.possible)
    }

    fn decode<D: crate::SemanticDecoder<I> + ?Sized>(decoder: &mut D) -> Result<Self, D::Error> {
        decoder.set().map(Self::from_envelope)
    }
}

impl<Effect> DependencyEffectOutcomes<Effect> {
    /// Transitions that may occur before any completion, including a failing prefix.
    pub fn possible(&self) -> &[Effect] {
        &self.possible
    }

    /// Transitions that may occur on a path reaching normal completion.
    pub fn normal(&self) -> &[Effect] {
        &self.normal
    }

    /// Transitions that may have executed before failure, using the envelope for an opaque body.
    pub fn abnormal(&self) -> &[Effect] {
        self.abnormal.as_deref().unwrap_or(&self.possible)
    }

    /// Transitions that can reach the selected abnormal exit.
    pub fn failure(&self, kind: DependencyFailureKind) -> &[Effect] {
        self.failure_transitions(kind).as_ref()
    }

    /// Shares the resolved prefix with a consumer that keeps it through the failure edge.
    pub fn shared_failure(&self, kind: DependencyFailureKind) -> Arc<[Effect]> {
        Arc::clone(self.failure_transitions(kind))
    }

    fn failure_transitions(&self, kind: DependencyFailureKind) -> &Arc<[Effect]> {
        self.failures[kind.index()]
            .as_ref()
            .or(self.abnormal.as_ref())
            .unwrap_or(&self.possible)
    }
}

impl<Subject, Projection, Type, Callable, Requirement>
    DependencyEffectOutcomes<DependencyStorageEffect<Subject, Projection, Type, Callable, Requirement>>
{
    /// Whether normal execution changes no storage beyond admitted input ownership.
    pub fn preserves_storage_on_normal_return(&self) -> bool {
        self.normal.iter().all(DependencyStorageEffect::preserves_storage)
    }
}

/// The storage transition a callable may perform at an invocation or deferred phase.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, crate::SemanticValue)]
#[semantic(instance(Type = I::Ty))]
#[semantic(family = Dependency)]
pub enum DependencyMutationKind<Type = super::TypeId> {
    /// Mutate protected atomic payload without replacing any containing value.
    #[semantic(tag = 1)]
    Atomic,
    /// Publish an address or references reachable through the named storage.
    #[semantic(tag = 2)]
    Escape,
    /// Replace contents while retaining the storage's initialized lifetime.
    #[semantic(tag = 3)]
    Write,
    /// Install a value of the stated type, including its owned graceful-cleanup obligations.
    #[semantic(tag = 4)]
    Replace(Type),
    /// Install an absent payload while retaining initialized containing storage.
    #[semantic(tag = 5)]
    Clear,
    /// Dispose a value at this location, whose layout is the stated type.
    #[semantic(tag = 6)]
    Dispose(Type),
    /// Conditional effects of disposing this type on a region with no corresponding layout claim.
    #[semantic(tag = 7)]
    Cleanup(Type),
    /// Cleanup at a typed captured route with no definite mutation operand.
    #[semantic(tag = 8)]
    DisposeCaptured {
        /// Type of the selected cleanup value.
        ty: Type,
        /// An in-place child reached through the capture can change its own inline storage.
        include_inline: bool,
    },
    /// Remove initialized contents without retiring the storage.
    #[semantic(tag = 9)]
    Consume,
    /// A selected cell update has transferred the complete stored value of this type.
    #[semantic(tag = 10)]
    Discharge(Type),
    /// End the storage lifetime and revoke dependencies on that lifetime.
    #[semantic(tag = 11)]
    Retire,
}

impl<Type> DependencyMutationKind<Type> {
    /// The type whose lifecycle determines the effects of this operation.
    pub const fn cleanup_type(&self) -> Option<&Type> {
        match self {
            Self::Dispose(ty) | Self::Cleanup(ty) | Self::DisposeCaptured { ty, .. } => Some(ty),
            _ => None,
        }
    }

    /// These transitions cannot install a new initialized value in the cell.
    pub fn preserves_discharge(&self) -> bool {
        matches!(
            self,
            Self::Atomic | Self::Escape | Self::Consume | Self::Discharge(_) | Self::Retire
        )
    }

    /// Removes the layout claim of a mutation known only through its footprint.
    pub fn region_kind(self) -> Self {
        match self {
            Self::Dispose(ty) => Self::Cleanup(ty),
            Self::Discharge(_) => Self::Consume,
            other => other,
        }
    }

    /// Removes transitions that require a typed route when no route is available.
    pub fn unlocated_kind(self) -> Self {
        match self {
            Self::DisposeCaptured { ty, .. } => Self::Cleanup(ty),
            Self::Discharge(_) => Self::Consume,
            other => other,
        }
    }
}

/// A possible mutation expressed over entry values, separately from their reference targets.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, crate::SemanticValue)]
#[semantic(instance(Subject = crate::DependencySubject<I>, Projection = crate::DependencyProjection<I>, Type = I::Ty, Callable = I::CallableInstance, Requirement = I::ImplementationRequirement))]
#[semantic(family = Dependency, recursive)]
pub enum DependencyStorageEffect<
    Subject = DependencySubject,
    Projection = DependencyProjection,
    Type = super::TypeId,
    Callable = crate::CallableInstanceId,
    Requirement = crate::ImplementationRequirementKey,
> {
    /// The transitions of a trait member whose implementation is selected only by the
    /// caller's types. Selection replaces it with that member's effects through these routes.
    #[semantic(tag = 1)]
    Invocation(Arc<DependencyEffectInvocation<Subject, Projection, Type, Callable, Requirement>>),
    /// A retirement and the typed discharges that precede it.
    #[semantic(tag = 2)]
    OrderedRetirement {
        /// Actual captured operand, using the same route as other effects.
        retirement: Box<Self>,
        /// Exact typed cell discharges performed before this retirement.
        #[semantic(set)]
        discharged: Arc<[Self]>,
    },
    /// Protected atomic payloads may change through unresolved aliases.
    #[semantic(tag = 3)]
    Atomic,
    /// Mutate externally reachable storage without exposing invocation-local inputs.
    #[semantic(tag = 4)]
    Ambient,
    /// No finite target set has been established.
    #[semantic(tag = 5)]
    Unknown,
    /// Addresses reachable through any invocation input may be retained externally.
    #[semantic(tag = 6)]
    Escape,
    /// A known transition whose affected region has no finite entry-relative description.
    #[semantic(tag = 7)]
    UnboundedMutation {
        /// Possible transition.
        kind: DependencyMutationKind<Type>,
        /// Original checked access type, independent of the unknown region.
        access_type: Option<Type>,
        /// Only externally reachable storage can be affected.
        ambient: bool,
    },
    /// Mutate the value slot named by the formal subject.
    #[semantic(tag = 8)]
    Direct {
        /// Whether the complete route supplies the evaluated operand as well as its footprint.
        addressed: bool,
        /// Entry value slot.
        subject: Subject,
        /// Original checked access type, independent of the region that bounds aliases.
        /// Forwarding a raw access through a borrowed owner preserves this type.
        access_type: Option<Type>,
        /// Possible transition.
        kind: DependencyMutationKind<Type>,
    },
    /// Mutate storage reached by the reference value held in an entry slot.
    #[semantic(tag = 9)]
    Indirect {
        /// Whether the complete route supplies the evaluated operand as well as its footprint.
        addressed: bool,
        /// Slot containing the entry reference. Reassigning this slot does not change that identity.
        reference: Subject,
        /// Projection positions at which execution reads another stored descriptor.
        /// Equal positions denote successive pointers without an intervening component.
        reads: Arc<[u32]>,
        /// Checked components selected between reads and after the final read.
        projections: Arc<[Projection]>,
        /// Original checked access type, independent of the region that bounds aliases.
        /// Forwarding a raw access through a borrowed owner preserves this type.
        access_type: Option<Type>,
        /// Possible transition.
        kind: DependencyMutationKind<Type>,
    },
}

/// A trait member call retained until the caller's types select its implementation.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, crate::SemanticValue)]
#[semantic(instance(Subject = crate::DependencySubject<I>, Projection = crate::DependencyProjection<I>, Type = I::Ty, Callable = I::CallableInstance, Requirement = I::ImplementationRequirement))]
#[semantic(family = Dependency)]
pub struct DependencyEffectInvocation<
    Subject = DependencySubject,
    Projection = DependencyProjection,
    Type = super::TypeId,
    Callable = crate::CallableInstanceId,
    Requirement = crate::ImplementationRequirementKey,
> {
    /// The trait member and its generic substitution.
    pub callable: Callable,
    /// The implemented subject and trait application that select the member.
    pub requirement: Requirement,
    /// Each callee input root with the routes through which entry values reach its referent.
    /// A route is the indirect write that a write through the whole referent would perform.
    #[expect(
        clippy::type_complexity,
        reason = "the SemanticValue derive reads the structure of this field from its spelled type, so an alias would hide it"
    )]
    #[semantic(set)]
    pub inputs: Arc<
        [(
            Subject,
            Arc<[DependencyStorageEffect<Subject, Projection, Type, Callable, Requirement>]>,
        )],
    >,
}

impl<Subject: Clone, Projection, Type, Callable: Clone, Requirement: Clone>
    DependencyEffectInvocation<Subject, Projection, Type, Callable, Requirement>
{
    /// Re-expresses each input route. An input with a route that is no longer indirect loses
    /// its binding, so the member's effects on that input remain possible on every input.
    pub fn map_routes(
        &self,
        mut route: impl FnMut(
            &DependencyStorageEffect<Subject, Projection, Type, Callable, Requirement>,
        ) -> DependencyStorageEffect<Subject, Projection, Type, Callable, Requirement>,
    ) -> DependencyStorageEffect<Subject, Projection, Type, Callable, Requirement> {
        let inputs = self
            .inputs
            .iter()
            .map(|(root, routes)| {
                let mapped = routes.iter().map(&mut route).collect::<Vec<_>>();

                let routes = if mapped
                    .iter()
                    .all(|route| matches!(route, DependencyStorageEffect::Indirect { .. }))
                {
                    mapped.into()
                } else {
                    Arc::from([])
                };

                (root.clone(), routes)
            })
            .collect();

        DependencyStorageEffect::Invocation(Arc::new(Self {
            callable: self.callable.clone(),
            requirement: self.requirement.clone(),
            inputs,
        }))
    }
}

impl<Subject, Projection, Type, Callable, Requirement>
    DependencyStorageEffect<Subject, Projection, Type, Callable, Requirement>
{
    /// Returns the actual mutation and any discharges established before it.
    pub fn retirement_parts(&self) -> (&Self, &[Self]) {
        match self {
            Self::OrderedRetirement { retirement, discharged } => (retirement, discharged),
            _ => (self, &[]),
        }
    }

    /// Whether the effect can carry ordered discharge facts.
    pub fn is_addressed_retirement(&self) -> bool {
        matches!(
            self,
            Self::Direct {
                addressed: true,
                kind: DependencyMutationKind::Retire,
                ..
            } | Self::Indirect {
                addressed: true,
                kind: DependencyMutationKind::Retire,
                ..
            }
        )
    }

    /// Attaches definite discharges to the exact retirement operand.
    pub fn with_retirement_discharges(self, discharged: Arc<[Self]>) -> Self {
        if discharged.is_empty() {
            return self;
        }

        assert!(
            self.is_addressed_retirement(),
            "a discharge prefix requires an addressed retirement"
        );

        assert!(
            discharged.iter().all(Self::is_addressed_discharge),
            "a discharge prefix requires exact typed discharges"
        );

        Self::OrderedRetirement { retirement: Box::new(self), discharged }
    }

    /// Keeps this route as a footprint after losing the actual operand.
    pub fn into_region(self) -> Self {
        match self {
            Self::OrderedRetirement { retirement, .. } => (*retirement).into_region(),
            Self::Direct { subject, kind, access_type, .. } => Self::Direct {
                subject,
                addressed: false,
                kind: kind.region_kind(),
                access_type,
            },
            Self::Indirect {
                reference, reads, projections, kind, access_type, ..
            } => Self::Indirect {
                reference,
                reads,
                projections,
                addressed: false,
                kind: kind.region_kind(),
                access_type,
            },
            Self::UnboundedMutation { kind, access_type, ambient } => Self::UnboundedMutation {
                kind: kind.region_kind().unlocated_kind(),
                access_type,
                ambient,
            },
            effect => effect,
        }
    }

    /// Whether the effect only transfers an admitted input value.
    pub fn preserves_storage(&self) -> bool {
        matches!(self, Self::Direct { kind: DependencyMutationKind::Consume, .. })
    }

    /// Whether this update records a definite typed discharge.
    pub fn is_discharge(&self) -> bool {
        matches!(
            self,
            Self::Direct { kind: DependencyMutationKind::Discharge(_), .. }
                | Self::Indirect { kind: DependencyMutationKind::Discharge(_), .. }
                | Self::UnboundedMutation { kind: DependencyMutationKind::Discharge(_), .. }
        )
    }

    /// Whether a definite discharge has a route to the actual typed cell.
    pub fn is_addressed_discharge(&self) -> bool {
        self.is_cell_change() && self.is_discharge()
    }

    /// Whether this update names a complete typed cell.
    pub fn is_cell_change(&self) -> bool {
        matches!(
            self,
            Self::Direct {
                addressed: true,
                kind: DependencyMutationKind::Replace(_) | DependencyMutationKind::Discharge(_),
                ..
            } | Self::Indirect {
                addressed: true,
                kind: DependencyMutationKind::Replace(_) | DependencyMutationKind::Discharge(_),
                ..
            }
        )
    }

    /// Checks that the route can be executed in order and its precision admits the requested layout.
    pub fn check_route(&self) -> Result<(), DiagnosticSemanticValueDefect> {
        type Kind<Type> = DependencyMutationKind<Type>;

        match self {
            Self::OrderedRetirement { retirement, discharged } => {
                if discharged.is_empty() {
                    return Err(DiagnosticSemanticValueDefect::RetirementWithoutDischarges);
                }

                if !retirement.is_addressed_retirement() {
                    return Err(DiagnosticSemanticValueDefect::RetirementNotAddressed);
                }

                retirement.check_route()?;

                for effect in discharged.iter() {
                    if !effect.is_addressed_discharge() {
                        return Err(DiagnosticSemanticValueDefect::RetiredDischargeNotAddressed);
                    }

                    effect.check_route()?;
                }

                Ok(())
            }
            Self::Direct { addressed: false, kind: Kind::Dispose(_), .. } => {
                Err(DiagnosticSemanticValueDefect::UnaddressedDirectDisposal)
            }
            Self::Indirect { addressed: false, kind: Kind::Dispose(_), .. } => {
                Err(DiagnosticSemanticValueDefect::UnaddressedIndirectDisposal)
            }
            Self::Direct { addressed: false, kind: Kind::Discharge(_), .. } => {
                Err(DiagnosticSemanticValueDefect::UnaddressedDirectDischarge)
            }
            Self::Indirect { addressed: false, kind: Kind::Discharge(_), .. } => {
                Err(DiagnosticSemanticValueDefect::UnaddressedIndirectDischarge)
            }
            Self::Direct {
                addressed: true,
                kind: Kind::DisposeCaptured { .. },
                ..
            } => Err(DiagnosticSemanticValueDefect::AddressedDirectCapturedDisposal),
            Self::Indirect {
                addressed: true,
                kind: Kind::DisposeCaptured { .. },
                ..
            } => Err(DiagnosticSemanticValueDefect::AddressedIndirectCapturedDisposal),
            Self::UnboundedMutation { kind: Kind::DisposeCaptured { .. }, .. } => {
                Err(DiagnosticSemanticValueDefect::UnboundedCapturedDisposal)
            }
            Self::UnboundedMutation { kind: Kind::Discharge(_), .. } => {
                Err(DiagnosticSemanticValueDefect::UnboundedDischarge)
            }
            Self::Indirect { reads, projections, .. } => {
                if !reads.is_sorted() {
                    return Err(DiagnosticSemanticValueDefect::IndirectReadOrder);
                }

                if reads.last().is_some_and(|index| (*index as usize) > projections.len()) {
                    return Err(DiagnosticSemanticValueDefect::IndirectReadPastProjections);
                }

                Ok(())
            }
            Self::Invocation(invocation) => {
                for route in invocation.inputs.iter().flat_map(|(_, routes)| routes.iter()) {
                    if !matches!(route, Self::Indirect { .. }) {
                        return Err(DiagnosticSemanticValueDefect::InvocationRouteNotIndirect);
                    }

                    route.check_route()?;
                }

                Ok(())
            }
            _ => Ok(()),
        }
    }

    /// The effect's route, any exact typed discharges carried with it, and the input
    /// routes of a pending invocation.
    pub fn routes(&self) -> impl Iterator<Item = &Self> {
        let (effect, discharged) = self.retirement_parts();

        let inputs = match effect {
            Self::Invocation(invocation) => invocation.inputs.as_ref(),
            _ => &[],
        };

        std::iter::once(effect)
            .chain(discharged)
            .chain(inputs.iter().flat_map(|(_, routes)| routes.iter()))
    }

    /// Entry slots needed to bind the effect and its definite discharges.
    pub fn subjects(&self) -> impl Iterator<Item = &Subject> {
        self.routes().filter_map(|effect| match effect {
            Self::Direct { subject, .. } => Some(subject),
            Self::Indirect { reference, .. } => Some(reference),
            _ => None,
        })
    }

    /// Projection routes carried by the mutation and its ordered discharges.
    pub fn projection_paths(&self) -> impl Iterator<Item = &[Projection]> {
        self.routes().filter_map(|effect| match effect {
            Self::Indirect { projections, .. } => Some(projections.as_ref()),
            _ => None,
        })
    }

    /// Conservative effects when the callable can have an unknown captured environment.
    pub const fn opaque_call() -> [Self; 2] {
        [Self::Unknown, Self::Escape]
    }

    /// Conservative effects when all inputs are explicit and no captured environment exists.
    pub const fn capture_free_call() -> [Self; 2] {
        [Self::Ambient, Self::Escape]
    }

    /// The broad fallback for a callable without checked normal effect rows, including a callee
    /// whose implementation is not yet selected.
    pub const fn is_opaque_call_fallback(&self) -> bool {
        matches!(self, Self::Unknown | Self::Ambient | Self::Escape | Self::Invocation(_))
    }

    /// Describes a transition whose particular storage target is unresolved.
    /// Atomic updates and address escape retain their distinct meanings.
    pub fn unresolved(kind: DependencyMutationKind<Type>, access_type: Option<Type>) -> Self {
        match kind {
            DependencyMutationKind::Atomic => Self::Atomic,
            DependencyMutationKind::Escape => Self::Escape,
            kind => Self::UnboundedMutation {
                kind: kind.unlocated_kind(),
                access_type,
                ambient: false,
            },
        }
    }
}

impl<Type> DependencyMutationKind<Type> {
    /// Whether contents change without ending the containing storage lifetime.
    pub const fn is_write(&self) -> bool {
        matches!(self, Self::Write | Self::Replace(_) | Self::Clear)
    }
}

impl<Subject: Ord, Projection: Ord, Type: Ord, Callable: Ord, Requirement: Ord>
    DependencyStorageEffect<Subject, Projection, Type, Callable, Requirement>
{
    /// Normalizes possible effects while retaining known transitions beside opaque effects.
    pub fn normalize(effects: impl IntoIterator<Item = Self>) -> Arc<[Self]> {
        let mut effects = effects.into_iter().collect::<Vec<_>>();

        if effects.iter().any(|effect| matches!(effect, Self::Atomic)) {
            effects.retain(|effect| {
                !matches!(
                    effect,
                    Self::Direct { kind: DependencyMutationKind::Atomic, .. }
                        | Self::Indirect { kind: DependencyMutationKind::Atomic, .. }
                )
            });
        }

        bray_base::sorted_unique_shared_slice(effects)
    }
}

#[cfg(test)]
mod tests {
    use super::{DependencyMutationKind, DependencyStorageEffect, DependencySubject};

    #[test]
    fn mapping_and_joining_transitions_preserves_normal_and_abnormal_outcomes() {
        let left = super::DependencyEffectOutcomes::new([1, 2]).with_normal([1]);
        let right = super::DependencyEffectOutcomes::new([2, 3]).with_normal([3]);

        let mut next = 10;

        let mut joined = left
            .try_map(|_| {
                next += 1;

                Ok::<_, std::convert::Infallible>(next)
            })
            .expect("fixture translation is total");

        let right = right
            .try_map(|effect| Ok::<_, std::convert::Infallible>(effect + 10))
            .expect("fixture translation is total");

        assert!(joined.merge(&right));
        assert_eq!(joined, super::DependencyEffectOutcomes::new([11, 12, 13]).with_normal([11, 13]));
        assert!(!joined.merge(&right), "revisiting the same program point must stabilize");
    }
    #[test]
    fn unresolved_atomic_effect_absorbs_only_narrower_atomic_effects() {
        let subject = DependencySubject::root(super::super::DependencySubjectRoot::Receiver);

        let write: DependencyStorageEffect = DependencyStorageEffect::Direct {
            addressed: true,
            subject: subject.clone(),
            kind: DependencyMutationKind::Write,
            access_type: None,
        };

        let atomic = DependencyStorageEffect::Direct {
            addressed: true,
            subject,
            kind: DependencyMutationKind::Atomic,
            access_type: None,
        };

        assert_eq!(
            DependencyStorageEffect::normalize([atomic, write.clone(), DependencyStorageEffect::Atomic,]).as_ref(),
            &[DependencyStorageEffect::Atomic, write]
        );
    }

    #[test]
    fn absent_summary_is_not_a_proof_of_no_mutation() {
        let missing = <super::super::DependencyContractTemplateData>::new([]);
        let unchanged = missing.clone().with_possible_effects([]);

        assert_eq!(missing.effects(), &super::DependencyStorageEffect::opaque_call());

        assert!(unchanged.effects().is_empty());

        let write: DependencyStorageEffect = DependencyStorageEffect::Direct {
            addressed: true,
            subject: DependencySubject::root(super::super::DependencySubjectRoot::Receiver),
            kind: DependencyMutationKind::Write,
            access_type: None,
        };

        assert_eq!(
            DependencyStorageEffect::normalize([write.clone(), write.clone()]).as_ref(),
            std::slice::from_ref(&write)
        );

        assert_eq!(
            DependencyStorageEffect::normalize([write.clone(), DependencyStorageEffect::Unknown]).as_ref(),
            &[DependencyStorageEffect::Unknown, write]
        );
    }
    #[test]
    fn unresolved_targets_preserve_known_transitions() {
        type Effect = DependencyStorageEffect<(), (), ()>;

        for kind in [
            DependencyMutationKind::Atomic,
            DependencyMutationKind::Escape,
            DependencyMutationKind::Write,
            DependencyMutationKind::Replace(()),
            DependencyMutationKind::Dispose(()),
            DependencyMutationKind::Cleanup(()),
            DependencyMutationKind::Clear,
            DependencyMutationKind::Consume,
            DependencyMutationKind::Retire,
        ] {
            let expected = match kind {
                DependencyMutationKind::Atomic => Effect::Atomic,
                DependencyMutationKind::Escape => Effect::Escape,
                _ => Effect::UnboundedMutation { kind, access_type: Some(()), ambient: false },
            };

            assert_eq!(Effect::unresolved(kind, Some(())), expected);
        }
    }

    #[test]
    fn route_checks_name_the_rejected_combination() {
        use bray_diagnostics::DiagnosticSemanticValueDefect as Defect;
        use std::sync::Arc;

        type Effect = DependencyStorageEffect<(), (), (), (), ()>;
        type Kind = DependencyMutationKind<()>;

        let direct = |addressed, kind| Effect::Direct { addressed, subject: (), access_type: None, kind };

        let indirect = |addressed, kind, reads: &[u32], projections: usize| Effect::Indirect {
            addressed,
            reference: (),
            reads: Arc::from(reads),
            projections: std::iter::repeat_n((), projections).collect(),
            access_type: None,
            kind,
        };

        let unbounded = |kind| Effect::UnboundedMutation { kind, access_type: None, ambient: false };

        let retirement = |retirement, discharged: &[Effect]| Effect::OrderedRetirement {
            retirement: Box::new(retirement),
            discharged: Arc::from(discharged),
        };

        let invocation = |routes: &[Effect]| {
            Effect::Invocation(Arc::new(super::DependencyEffectInvocation {
                callable: (),
                requirement: (),
                inputs: Arc::from([((), Arc::from(routes))]),
            }))
        };

        let captured = Kind::DisposeCaptured { ty: (), include_inline: false };
        let discharge = direct(true, Kind::Discharge(()));

        for (effect, expected) in [
            (direct(false, Kind::Write), Ok(())),
            (indirect(false, Kind::Write, &[0, 1, 1], 1), Ok(())),
            (retirement(direct(true, Kind::Retire), std::slice::from_ref(&discharge)), Ok(())),
            (invocation(&[indirect(false, Kind::Write, &[], 0)]), Ok(())),
            (
                retirement(direct(true, Kind::Retire), &[]),
                Err(Defect::RetirementWithoutDischarges),
            ),
            (
                retirement(direct(false, Kind::Retire), std::slice::from_ref(&discharge)),
                Err(Defect::RetirementNotAddressed),
            ),
            (
                retirement(direct(true, Kind::Retire), &[direct(true, Kind::Replace(()))]),
                Err(Defect::RetiredDischargeNotAddressed),
            ),
            (direct(false, Kind::Dispose(())), Err(Defect::UnaddressedDirectDisposal)),
            (
                indirect(false, Kind::Dispose(()), &[], 0),
                Err(Defect::UnaddressedIndirectDisposal),
            ),
            (direct(false, Kind::Discharge(())), Err(Defect::UnaddressedDirectDischarge)),
            (
                indirect(false, Kind::Discharge(()), &[], 0),
                Err(Defect::UnaddressedIndirectDischarge),
            ),
            (direct(true, captured), Err(Defect::AddressedDirectCapturedDisposal)),
            (indirect(true, captured, &[], 0), Err(Defect::AddressedIndirectCapturedDisposal)),
            (unbounded(captured), Err(Defect::UnboundedCapturedDisposal)),
            (unbounded(Kind::Discharge(())), Err(Defect::UnboundedDischarge)),
            (indirect(false, Kind::Write, &[1, 0], 1), Err(Defect::IndirectReadOrder)),
            (indirect(false, Kind::Write, &[2], 1), Err(Defect::IndirectReadPastProjections)),
            (
                invocation(&[direct(false, Kind::Write)]),
                Err(Defect::InvocationRouteNotIndirect),
            ),
            (
                invocation(&[indirect(false, Kind::Write, &[1], 0)]),
                Err(Defect::IndirectReadPastProjections),
            ),
        ] {
            assert_eq!(effect.check_route(), expected, "{effect:?}");
        }
    }

    #[test]
    fn an_unbounded_cleanup_region_cannot_publish_a_typed_discharge() {
        type Effect = DependencyStorageEffect<(), (), ()>;

        let scope = Effect::UnboundedMutation {
            kind: DependencyMutationKind::Discharge(()),
            access_type: Some(()),
            ambient: true,
        }
        .into_region();

        assert_eq!(
            scope,
            Effect::UnboundedMutation {
                kind: DependencyMutationKind::Consume,
                access_type: Some(()),
                ambient: true,
            }
        );

        assert_eq!(scope.check_route(), Ok(()));
    }
}
