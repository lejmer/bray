use std::sync::Arc;

use bray_bound_tree::StorageProjection;
use bray_symbols::{TypeData, TypeId};

use super::analysis::TermAnalysis;
use crate::ExecutionCondition;
use crate::execution_guarantees::ValueTypes;
use crate::execution_guarantees::parts::{ELEMENTS, overlay, part_of};

impl TermAnalysis<'_> {
    /// Returns the term of a place that gets a value, where terms name storage: the place keeps its name, and only the
    /// parts of the value that lead to other storage come from the value. In the other readings the place holds the
    /// value.
    pub(super) fn placed(
        &self,
        ty: TypeId,
        place: &ExecutionCondition,
        value: ExecutionCondition,
    ) -> ExecutionCondition {
        match &self.types {
            Some(types) if !matches!(self.constants.type_data(ty), TypeData::Borrow { .. }) => {
                self.in_storage(types, ty, overlay(place).0, &value)
            }
            _ => value,
        }
    }

    /// Returns what a value says apart from the storage that it lies in, where terms name storage.
    pub(super) fn without_storage(&self, ty: TypeId, value: ExecutionCondition) -> ExecutionCondition {
        self.placed(ty, &ExecutionCondition::unknown(), value)
    }

    fn in_storage(
        &self,
        types: &ValueTypes,
        ty: TypeId,
        place: &ExecutionCondition,
        value: &ExecutionCondition,
    ) -> ExecutionCondition {
        let mut parts = Vec::new();

        for (part, part_type) in types.parts_of(ty) {
            if part == ELEMENTS {
                // No term tells which element leads where.
                if types.is_reference(ty, part) || leads_elsewhere(types, part_type) {
                    parts.push((part, ExecutionCondition::unknown()));
                }
            } else if types.is_reference(ty, part) || is_indirect(part) {
                parts.push((part, part_of(value, part)));
            } else {
                let place = part_of(place, part);
                let held = self.in_storage(types, part_type, &place, &part_of(value, part));

                if held != place {
                    parts.push((part, held));
                }
            }
        }

        ExecutionCondition::constructed(place.clone(), Arc::from(parts))
    }
}

/// Whether a part of a value lies in other storage than the value.
fn is_indirect(part: StorageProjection) -> bool {
    part == StorageProjection::OwnedTarget || part.is_raw_place()
}

/// Whether a value of a type has a part that lies in other storage.
fn leads_elsewhere(types: &ValueTypes, ty: TypeId) -> bool {
    types
        .parts_of(ty)
        .any(|(part, part_type)| types.is_reference(ty, part) || is_indirect(part) || leads_elsewhere(types, part_type))
}
