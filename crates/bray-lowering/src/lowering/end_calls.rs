use std::collections::BTreeMap;
use std::sync::Arc;

use bray_bound_tree::LifecycleCallable;
use bray_ir::{
    MirBlockId, MirCallableReference, MirCapacityError, MirEdge, MirOperand, MirOperationKind, MirPatternPredicate,
    MirPlace, MirProjection, MirProjectionKind, MirSourceAnchor, MirStorageKind, MirStoreKind, MirTerminatorKind,
    MirUnitBuilder,
};
use bray_symbols::{BorrowKind, CallablePhaseBehaviors, TypeId};

use crate::lifecycle_call::lower_lifecycle_call;

/// How many elements of an array end by calls of their own. The calls for a longer array name no element.
const NAMED_ELEMENTS: u64 = 64;

/// What the ends of values run that their callers have to prove something for, or learn something from. Types whose ends
/// run no such code have no entry.
pub type EndCalls = BTreeMap<TypeId, TypeEndCalls>;

/// What the end of a value of one type runs, in this order.
#[derive(Clone, Debug, Default)]
pub struct TypeEndCalls {
    /// The type's own finalizer.
    pub finalizer: Option<EndCall>,
    /// The type's own destructor. Its body ends the parts of the value.
    pub destructor: Option<EndCall>,
    /// The parts that end after these calls.
    pub parts: Vec<EndedPart>,
}

/// One finalizer or destructor.
#[derive(Clone, Debug)]
pub struct EndCall {
    /// The finalizer or destructor, which makes no promise that its caller can't rely on.
    pub callable: LifecycleCallable,
    /// The type and the kind of the borrow of the value that the call gets.
    pub receiver: (TypeId, BorrowKind),
}

/// A part of a value that ends with it.
#[derive(Clone, Debug)]
pub enum EndedPart {
    /// A part that the value holds itself, at least where it matches a pattern.
    Projection(MirProjection),
    /// The elements of an array, and how many there are when that is known.
    Elements {
        /// The type of the elements.
        element: TypeId,
        /// The number of the elements.
        length: Option<u64>,
    },
    /// The target of an owned indirection.
    Target {
        /// The type of the target.
        target: TypeId,
        /// The type of a mutable borrow of the target.
        pointer: TypeId,
    },
}

impl EndedPart {
    /// Returns the type of the part.
    pub const fn ty(&self) -> TypeId {
        match self {
            Self::Projection(projection) => projection.result_type(),
            Self::Elements { element, .. } => *element,
            Self::Target { target, .. } => *target,
        }
    }

    const fn required_pattern(&self) -> Option<MirPatternPredicate> {
        match self {
            Self::Projection(projection) => projection.kind().required_pattern(),
            Self::Elements { .. } | Self::Target { .. } => None,
        }
    }
}

/// Writes the calls that the end of a value makes.
pub(super) struct EndCallWriter<'context> {
    pub(super) types: &'context EndCalls,
    pub(super) source: &'context MirSourceAnchor,
}

impl EndCallWriter<'_> {
    /// Adds the calls that the end of the value in `place` makes to the end of a block, and returns the block that
    /// follows them. `around` has the types of the values around it that end the same way.
    pub(super) fn end(
        &self,
        builder: &mut MirUnitBuilder,
        mut block: MirBlockId,
        place: &MirPlace,
        finalizes: bool,
        around: &mut Vec<TypeId>,
    ) -> Result<MirBlockId, MirCapacityError> {
        let Some(calls) = self.types.get(&place.ty()) else {
            return Ok(block);
        };

        // No place of the body names what lies any deeper in a type that contains itself.
        if around.contains(&place.ty()) {
            self.unnamed(builder, block, place, place.ty())?;

            return Ok(block);
        }

        around.push(place.ty());

        if let Some(finalizer) = calls.finalizer.as_ref().filter(|_| finalizes) {
            let result = self.call(
                builder,
                block,
                place,
                finalizer,
                Arc::clone(&finalizer.callable.phase_behaviors),
            )?;

            let ty = finalizer.callable.result.ty();

            if self.types.contains_key(&ty) {
                let held = builder.push_storage(self.source.clone(), MirStorageKind::Temporary, ty)?;
                let held = MirPlace::new(held, [], ty);

                let store = MirOperationKind::Store {
                    kind: MirStoreKind::Initialize,
                    destination: held.clone(),
                    value: result,
                };

                builder.push_operation(block, self.source.clone(), store, None)?;
                block = self.end(builder, block, &held, true, around)?;
            }
        }

        if let Some(destructor) = &calls.destructor {
            self.call(
                builder,
                block,
                place,
                destructor,
                Arc::clone(&destructor.callable.phase_behaviors),
            )?;
        }

        for group in calls
            .parts
            .chunk_by(|left, right| left.required_pattern() == right.required_pattern())
        {
            block = self.parts(builder, block, place, group, around)?;
        }

        around.pop();

        Ok(block)
    }

    /// Adds the calls of parts that a value holds under the same condition.
    fn parts(
        &self,
        builder: &mut MirUnitBuilder,
        block: MirBlockId,
        place: &MirPlace,
        parts: &[EndedPart],
        around: &mut Vec<TypeId>,
    ) -> Result<MirBlockId, MirCapacityError> {
        let Some(predicate) = parts[0].required_pattern() else {
            return parts
                .iter()
                .try_fold(block, |block, part| self.part(builder, block, place, part, around));
        };

        let kind = builder.block_kind(block);
        let inside = builder.push_block(self.source.clone(), kind)?;
        let after = builder.push_block(self.source.clone(), kind)?;

        let matches = MirTerminatorKind::PatternBranch {
            subject: MirOperand::Copy(place.clone()),
            predicate,
            matched: MirEdge::new(inside, []),
            unmatched: MirEdge::new(after, []),
        };

        builder.set_terminator(block, self.source.clone(), matches);

        let last = parts
            .iter()
            .try_fold(inside, |block, part| self.part(builder, block, place, part, around))?;

        builder.set_terminator(last, self.source.clone(), MirTerminatorKind::Goto(MirEdge::new(after, [])));

        Ok(after)
    }

    fn part(
        &self,
        builder: &mut MirUnitBuilder,
        block: MirBlockId,
        place: &MirPlace,
        part: &EndedPart,
        around: &mut Vec<TypeId>,
    ) -> Result<MirBlockId, MirCapacityError> {
        match part {
            EndedPart::Projection(projection) => {
                let part = place.project(projection.kind().clone(), projection.result_type());

                self.end(builder, block, &part, true, around)
            }
            EndedPart::Elements { element, length } => match length {
                Some(length) if *length <= NAMED_ELEMENTS => (0..*length).rev().try_fold(block, |block, index| {
                    let index = u32::try_from(index).expect("the number of named elements is small");
                    let element = place.project(MirProjectionKind::ElementFromStart(index), *element);

                    self.end(builder, block, &element, true, around)
                }),
                _ => {
                    self.unnamed(builder, block, place, *element)?;

                    Ok(block)
                }
            },
            EndedPart::Target { target, pointer } => {
                let target = owned_target(builder, self.source, place, *target, *pointer)?;

                self.end(builder, block, &target, true, around)
            }
        }
    }

    /// Adds calls that nothing proves the requirements of, for values of a type that no place of the body names.
    /// `place` holds them somewhere.
    fn unnamed(
        &self,
        builder: &mut MirUnitBuilder,
        block: MirBlockId,
        place: &MirPlace,
        ty: TypeId,
    ) -> Result<(), MirCapacityError> {
        let mut reached = vec![ty];
        let mut position = 0;

        while let Some(calls) = reached.get(position).and_then(|ty| self.types.get(ty)) {
            position += 1;

            for call in calls.finalizer.iter().chain(&calls.destructor) {
                self.call(
                    builder,
                    block,
                    place,
                    call,
                    Arc::new(without_conditions(&call.callable.phase_behaviors)),
                )?;
            }

            for part in &calls.parts {
                if !reached.contains(&part.ty()) {
                    reached.push(part.ty());
                }
            }
        }

        Ok(())
    }

    fn call(
        &self,
        builder: &mut MirUnitBuilder,
        block: MirBlockId,
        place: &MirPlace,
        EndCall { callable, receiver: (receiver, kind) }: &EndCall,
        behaviors: Arc<CallablePhaseBehaviors>,
    ) -> Result<MirOperand, MirCapacityError> {
        lower_lifecycle_call(
            MirCallableReference::new(callable.callable, callable.abi),
            None,
            *receiver,
            place.clone(),
            Some(*kind),
            callable.result,
            true,
            None,
            behaviors,
            |operation, ty| builder.push_operation(block, self.source.clone(), operation, ty),
        )
        .map(MirOperand::Value)
    }
}

/// Returns the place of the target that the owned indirection in a place owns.
pub(super) fn owned_target(
    builder: &mut MirUnitBuilder,
    source: &MirSourceAnchor,
    owner: &MirPlace,
    target: TypeId,
    pointer: TypeId,
) -> Result<MirPlace, MirCapacityError> {
    let addressed = owner.project(MirProjectionKind::OwnedTarget, target);
    let storage = builder.push_address_storage(source.clone(), pointer, addressed)?;

    Ok(MirPlace::new(storage, [], pointer).project(MirProjectionKind::Dereference, target))
}

/// Returns what a call declares when nothing says what its conditions speak of.
fn without_conditions(behaviors: &CallablePhaseBehaviors) -> CallablePhaseBehaviors {
    let requirements = behaviors
        .invocation()
        .predicate_requirements()
        .iter()
        .map(|requirement| requirement.with_condition(None, requirement.domain()))
        .collect::<Vec<_>>();

    behaviors.clone().with_predicates(requirements, [])
}
