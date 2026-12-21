//! Checks that a borrow of a part of a packed value is aligned for its type.

use bray_bound_tree::BoundUnitKey;
use bray_checker::{MisalignedBorrow, misaligned_borrow_diagnostics};
use bray_diagnostics::DiagnosticBag;
use bray_ir::{MirOperationKind, MirPlace, MirProjection, MirProjectionKind, MirUnit};
use bray_symbols::{NamedTypeSymbolId, TargetInput, TargetInputs, TypeData, TypeId};

use super::super::Compilation;
use crate::fact::{CancellationToken, FactQueryError};

/// Where a part of a packed value is.
struct PackedPart {
    /// What the address of the value that the offset counts from is a multiple of, reduced to what an unknown number of
    /// steps through an array leaves of it.
    alignment: u64,
    offset: u64,
}

impl Compilation {
    /// Returns the errors for the borrows of packed fields and payload components that the layout for the selected target
    /// doesn't align for their types, and the layouts that the accepted borrows rely on.
    pub(super) fn misaligned_borrow_errors(
        &self,
        mir: &MirUnit,
        key: &BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<(DiagnosticBag, TargetInputs), FactQueryError> {
        let mut layouts = Vec::new();
        let mut misaligned = Vec::new();
        let addresses = mir.address_values();

        for operation in mir.operations() {
            let MirOperationKind::Borrow { place, .. } = operation.kind() else {
                continue;
            };

            if operation.result().is_some_and(|result| addresses.contains(&result)) {
                continue;
            }

            if !self.borrow_is_aligned(place, &mut layouts, cancellation)? {
                misaligned.push(MisalignedBorrow { source: operation.source(), ty: place.ty() });
            }
        }

        if misaligned.is_empty() {
            return Ok((
                DiagnosticBag::new(),
                TargetInputs::new(layouts.into_iter().map(TargetInput::Layout)),
            ));
        }

        let errors =
            self.check_unit(key, cancellation, |request| misaligned_borrow_diagnostics(request, &misaligned))?;

        Ok((errors, TargetInputs::EMPTY))
    }

    /// Whether the address of a place is a multiple of the alignment of its type. Adds the types whose layouts decide it
    /// to `layouts`.
    fn borrow_is_aligned(
        &self,
        place: &MirPlace,
        layouts: &mut Vec<TypeId>,
        cancellation: &CancellationToken,
    ) -> Result<bool, FactQueryError> {
        let Some(packed) = self.innermost_packed_path(place, cancellation)? else {
            return Ok(true);
        };

        let values = self.semantic_value_store()?;

        // A slice is aligned like its elements.
        let borrowed = match values.type_data(place.ty()) {
            TypeData::Slice(element) => *element,
            _ => place.ty(),
        };

        let Some(required) = self.known_alignment(borrowed, layouts, cancellation)? else {
            return Ok(false);
        };

        if required == 1 {
            return Ok(true);
        }

        let Some(alignment) = self.known_alignment(packed[0].source_type(), layouts, cancellation)? else {
            return Ok(false);
        };

        let mut part = PackedPart { alignment, offset: 0 };

        for step in packed {
            if !values.type_is_concrete(step.source_type()) {
                return Ok(false);
            }

            let Some(moved) = self.projected_offset(step, cancellation)? else {
                return Ok(false);
            };

            part.offset += moved.fixed;

            if let Some(stride) = moved.stride {
                part.alignment = greatest_common_divisor(part.alignment, stride);
            }

            layouts.push(step.source_type());
            layouts.extend(moved.parts);
        }

        Ok(part.alignment.is_multiple_of(required) && part.offset.is_multiple_of(required))
    }

    /// Returns the steps of a place from the last value that no packed field or payload component leads to, when a packed
    /// field or payload component follows.
    fn innermost_packed_path<'place>(
        &self,
        place: &'place MirPlace,
        cancellation: &CancellationToken,
    ) -> Result<Option<&'place [MirProjection]>, FactQueryError> {
        let steps = place.projections();

        // What an indirection leads to is a value of its own.
        let start = steps
            .iter()
            .rposition(|step| {
                matches!(
                    step.kind(),
                    MirProjectionKind::Dereference | MirProjectionKind::OwnedStorage | MirProjectionKind::OwnedTarget
                )
            })
            .map_or(0, |last| last + 1);

        for (index, step) in steps.iter().enumerate().skip(start) {
            let is_component = matches!(
                step.kind(),
                MirProjectionKind::Field(_)
                    | MirProjectionKind::ActiveUnionPayloadField { .. }
                    | MirProjectionKind::ActiveUnionPayloadElement { .. }
            );

            if is_component && self.is_packed(step.source_type(), cancellation)? {
                return Ok(Some(&steps[index..]));
            }
        }

        Ok(None)
    }

    fn is_packed(&self, ty: TypeId, cancellation: &CancellationToken) -> Result<bool, FactQueryError> {
        let TypeData::Named { definition, .. } = self.semantic_value_store()?.type_data(ty) else {
            return Ok(false);
        };

        let definition: NamedTypeSymbolId = *definition;

        Ok(self
            .declared_type_representation_with_cancellation(definition, cancellation)?
            .value()
            .packing()
            .is_some())
    }

    /// Returns the alignment of a type for the selected target, when it doesn't depend on generic arguments.
    fn known_alignment(
        &self,
        ty: TypeId,
        layouts: &mut Vec<TypeId>,
        cancellation: &CancellationToken,
    ) -> Result<Option<u64>, FactQueryError> {
        if !self.semantic_value_store()?.type_is_concrete(ty) {
            return Ok(None);
        }

        layouts.push(ty);

        let layout = self.constant_memory_layout(ty, cancellation)?;

        Ok(layout.value().map(|(layout, _)| layout.alignment().get()))
    }
}

const fn greatest_common_divisor(mut left: u64, mut right: u64) -> u64 {
    while right != 0 {
        (left, right) = (right, left % right);
    }

    left
}
