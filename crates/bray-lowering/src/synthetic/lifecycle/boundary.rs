use bray_bound_tree::LifecycleAction;
use bray_compiler_known::RepresentationRole;
use bray_ir::{
    MirBlockId, MirEdge, MirOperand, MirOperationKind, MirOutgoingOwner, MirPatternPredicate, MirPlace,
    MirProjectionKind, MirReverseLoop, MirRuntimeReference, MirSourceAnchor,
    MirTerminatorKind, MirUnit, MirUnitBuilder,
};
use bray_mir_construction::MirConstructionCapability;
use bray_symbols::{SymbolOrdinal, TypeId, UnionVariantSymbolId};

use super::super::{SyntheticLoweringContext, SyntheticLoweringError};

/// Which part of the capacity for everything that a value can contain is discharged.
#[derive(Clone, Copy)]
enum Discharged {
    /// What the value contains now.
    Held,
    /// What only the inactive variants of its unions contain.
    Unused,
}

/// Expands the discharges of values that cross a foreign boundary into discharges that name only types.
///
/// Only a union needs code for this, because its active variant is known at run time. Returns `None` when the unit has no
/// such discharge.
pub fn expand_boundary_owners<C: SyntheticLoweringContext + ?Sized>(
    context: &C,
    unit: &MirUnit,
) -> Result<Option<MirUnit>, C::Error> {
    let sites = unit
        .blocks_with_ids()
        .flat_map(|(block, data)| {
            // Expanding the last one first leaves the earlier ones in their block.
            data.operations().iter().rev().map(move |operation| (block, *operation))
        })
        .filter(|(_, operation)| {
            let operation = unit.operation(*operation).expect("a block lists operations of its body");

            matches!(
                operation.kind(),
                MirOperationKind::DischargeOutgoing {
                    owner: MirOutgoingOwner::Held(_) | MirOutgoingOwner::Unused(_),
                    ..
                }
            )
        })
        .collect::<Vec<_>>();

    if sites.is_empty() {
        return Ok(None);
    }

    let mut builder = MirUnitBuilder::for_expansion(MirConstructionCapability::obtain(), unit);

    for (block, operation) in sites {
        let (operation, next) = builder
            .replace_operation(block, operation)
            .map_err(SyntheticLoweringError::Capacity)?;

        let MirOperationKind::DischargeOutgoing { owner, runtime } = operation.kind() else {
            unreachable!("only discharges were selected");
        };

        let (discharged, value) = match owner {
            MirOutgoingOwner::Held(value) => (Discharged::Held, value),
            MirOutgoingOwner::Unused(value) => (Discharged::Unused, value),
            _ => unreachable!("only discharges of evaluated values were selected"),
        };

        let MirOperand::Copy(place) = value else {
            panic!("a value that crosses a foreign boundary is discharged in its storage, got {value:?}");
        };

        let mut expansion = BoundaryExpansion {
            context,
            builder: &mut builder,
            source: operation.source(),
            runtime: *runtime,
        };

        let end = expansion.discharge(block, discharged, place)?;

        builder.set_terminator(end, operation.source().clone(), MirTerminatorKind::Goto(MirEdge::new(next, [])));
    }

    if let Some(frame) = unit.frame_descriptor() {
        builder.set_frame_descriptor(frame.clone());
    }

    Ok(Some(builder.finish(unit.entry())))
}

struct BoundaryExpansion<'expansion, C: ?Sized> {
    context: &'expansion C,
    builder: &'expansion mut MirUnitBuilder,
    source: &'expansion MirSourceAnchor,
    runtime: MirRuntimeReference,
}

impl<C: SyntheticLoweringContext + ?Sized> BoundaryExpansion<'_, C> {
    fn discharge(
        &mut self,
        block: MirBlockId,
        discharged: Discharged,
        place: &MirPlace,
    ) -> Result<MirBlockId, C::Error> {
        if !self.contains_union(place.ty())? {
            if matches!(discharged, Discharged::Held) {
                self.discharge_owner(block, MirOutgoingOwner::Contents(place.ty()))?;
            }

            return Ok(block);
        }

        if matches!(discharged, Discharged::Held) {
            self.discharge_owner(block, MirOutgoingOwner::Value(place.ty()))?;
        }

        match self.context.contained_owners(place.ty())? {
            LifecycleAction::Members(members) => self.discharge_members(block, discharged, place, &members),
            LifecycleAction::Alternatives(variants) => self.discharge_variants(block, discharged, place, &variants),
            LifecycleAction::Array { element, length } => {
                let length = self.context.array_length(length)?;

                self.discharge_elements(block, discharged, place, element, length)
            }
            LifecycleAction::Nullable(target) => {
                let [present, absent, next] = self.branches()?;

                self.branch(block, place, MirPatternPredicate::NullablePresent, present, absent);

                let child = place.project(MirProjectionKind::NullableValue, target);
                let present = self.discharge(present, discharged, &child)?;

                if matches!(discharged, Discharged::Unused) {
                    self.discharge_owner(absent, MirOutgoingOwner::Contents(target))?;
                }

                self.join([present, absent], next);

                Ok(next)
            }
            action => panic!("only a structural owner contains a union, got {action:?}"),
        }
    }

    fn discharge_members(
        &mut self,
        mut block: MirBlockId,
        discharged: Discharged,
        place: &MirPlace,
        members: &[TypeId],
    ) -> Result<MirBlockId, C::Error> {
        for (index, ty) in members.iter().enumerate() {
            let index = u32::try_from(index).map_err(|_| SyntheticLoweringError::LayoutOverflow(place.ty()))?;

            block = self.discharge(block, discharged, &place.project(MirProjectionKind::TupleField(index), *ty))?;
        }

        Ok(block)
    }

    fn discharge_variants(
        &mut self,
        mut block: MirBlockId,
        discharged: Discharged,
        place: &MirPlace,
        variants: &[(UnionVariantSymbolId, std::sync::Arc<[TypeId]>)],
    ) -> Result<MirBlockId, C::Error> {
        let end = self.block()?;

        for (variant, members) in variants {
            let [active, inactive] = [self.block()?, self.block()?];

            self.branch(
                block,
                place,
                MirPatternPredicate::ActiveUnionVariant(*variant),
                active,
                inactive,
            );

            let mut current = active;

            for (index, ty) in members.iter().enumerate() {
                let index = u32::try_from(index).map_err(|_| SyntheticLoweringError::LayoutOverflow(place.ty()))?;

                let projection = MirProjectionKind::ActiveUnionPayloadElement {
                    variant: *variant,
                    ordinal: SymbolOrdinal::new(index),
                };

                current = self.discharge(current, discharged, &place.project(projection, *ty))?;
            }

            if matches!(discharged, Discharged::Unused) {
                for (_, members) in variants.iter().filter(|(other, _)| other != variant) {
                    for ty in members.iter() {
                        self.discharge_owner(current, MirOutgoingOwner::Contents(*ty))?;
                    }
                }
            }

            self.join([current], end);

            block = inactive;
        }

        self.builder
            .set_terminator(block, self.source.clone(), MirTerminatorKind::Unreachable);

        Ok(end)
    }

    fn discharge_elements(
        &mut self,
        block: MirBlockId,
        discharged: Discharged,
        place: &MirPlace,
        element: TypeId,
        length: u64,
    ) -> Result<MirBlockId, C::Error> {
        let integer = self.context.representation_type(RepresentationRole::ScalarUsize)?;
        let boolean = self.context.representation_type(RepresentationRole::ScalarBool)?;

        let constant = |value| {
            crate::operand::integer_constant(self.context.semantic_values(), integer, value)
                .map_err(SyntheticLoweringError::SemanticValue)
        };

        let elements = MirReverseLoop::new(
            self.builder,
            block,
            self.source,
            constant(length)?,
            boolean,
            [constant(0)?, constant(1)?],
            None,
        )
        .map_err(SyntheticLoweringError::Capacity)?;

        let index = MirOperand::Copy(elements.counter.clone());
        let child = place.project(MirProjectionKind::Index(index), element);
        let end = self.discharge(elements.body, discharged, &child)?;

        let next = elements.continuation;

        elements.close(self.builder, end, self.source, None);

        Ok(next)
    }

    /// Whether the capacity of a value depends on the active variant of a union that it contains.
    fn contains_union(&self, ty: TypeId) -> Result<bool, C::Error> {
        Ok(match self.context.contained_owners(ty)? {
            LifecycleAction::Alternatives(_) | LifecycleAction::Nullable(_) => true,
            LifecycleAction::Members(members) => {
                for member in members.iter() {
                    if self.contains_union(*member)? {
                        return Ok(true);
                    }
                }

                false
            }
            LifecycleAction::Array { element, .. } => self.contains_union(element)?,
            _ => false,
        })
    }

    fn discharge_owner(&mut self, block: MirBlockId, owner: MirOutgoingOwner) -> Result<(), C::Error> {
        let operation = MirOperationKind::DischargeOutgoing { owner, runtime: self.runtime };

        self.builder
            .push_operation(block, self.source.clone(), operation, None)
            .map_err(SyntheticLoweringError::Capacity)?;

        Ok(())
    }

    fn block(&mut self) -> Result<MirBlockId, C::Error> {
        Ok(self
            .builder
            .push_block(self.source.clone(), bray_ir::MirBlockKind::Ordinary)
            .map_err(SyntheticLoweringError::Capacity)?)
    }

    fn branches(&mut self) -> Result<[MirBlockId; 3], C::Error> {
        Ok([self.block()?, self.block()?, self.block()?])
    }

    fn branch(
        &mut self,
        block: MirBlockId,
        place: &MirPlace,
        predicate: MirPatternPredicate,
        matched: MirBlockId,
        unmatched: MirBlockId,
    ) {
        self.builder.set_terminator(
            block,
            self.source.clone(),
            MirTerminatorKind::PatternBranch {
                subject: MirOperand::Copy(place.clone()),
                predicate,
                matched: MirEdge::new(matched, []),
                unmatched: MirEdge::new(unmatched, []),
            },
        );
    }

    fn join<const COUNT: usize>(&mut self, ends: [MirBlockId; COUNT], next: MirBlockId) {
        for end in ends {
            self.builder
                .set_terminator(end, self.source.clone(), MirTerminatorKind::Goto(MirEdge::new(next, [])));
        }
    }
}
