//! Types that own themselves through a shared owner.
//!
//! Other values can put values into what a shared owner owns, when that can change behind a shared borrow. A value of
//! such a type could end up inside its own content, and nothing would end it.

use bray_compiler_known::RepresentationRole;
use bray_symbols::{TypeData, TypeId, TypeWalk};

use super::super::Compilation;
use super::super::memory_fields::MemoryField;
use super::check::{CycleEnd, TELLING_VERSIONS};
use crate::fact::{CancellationToken, FactQueryError};

impl Compilation {
    /// Whether a type contains a shared owner of the end of a cycle whose content can change.
    pub(super) fn has_shared_owner_of(
        &self,
        end: CycleEnd,
        ty: TypeId,
        cancellation: &CancellationToken,
    ) -> Result<bool, FactQueryError> {
        let mut walk = TypeWalk::new(self.semantic_value_store()?, [ty]);

        while let Some(ty) = walk.next_type() {
            cancellation.check()?;

            if let Some(content) = self.changing_shared_content(ty, cancellation)?
                && self.leads_to(end, [content], Self::owned_types, cancellation)?
            {
                return Ok(true);
            }

            if !walk.repeats(TELLING_VERSIONS) {
                walk.add_parts(self.owned_types(ty, cancellation)?);
            }
        }

        Ok(false)
    }

    /// Returns what a type owns as a shared owner, when that can change behind a shared borrow. A task owns its result
    /// that way.
    fn changing_shared_content(
        &self,
        ty: TypeId,
        cancellation: &CancellationToken,
    ) -> Result<Option<TypeId>, FactQueryError> {
        let values = self.semantic_value_store()?;

        let TypeData::Named { definition, substitution } = values.type_data(ty) else {
            return Ok(None);
        };

        if let Some((MemoryField::SharedOwner, content)) = self.memory_field(*definition, *substitution)? {
            return Ok(self.can_change_behind_shared_borrow(content, cancellation)?.then_some(content));
        }

        Ok(self
            .available_compiler_known_symbols()
            .unary_representation_argument(values, RepresentationRole::Task, ty))
    }

    /// Whether a value of a type owns storage that can change behind a shared borrow.
    fn can_change_behind_shared_borrow(
        &self,
        ty: TypeId,
        cancellation: &CancellationToken,
    ) -> Result<bool, FactQueryError> {
        let values = self.semantic_value_store()?;
        let mut walk = TypeWalk::new(values, [ty]);

        while let Some(ty) = walk.next_type() {
            cancellation.check()?;

            if self.is_memory_field(ty, MemoryField::Guarded)?
                || self.available_compiler_known_symbols().type_representation(values, ty)
                    == Some(RepresentationRole::Atomic)
            {
                return Ok(true);
            }

            if !walk.repeats(TELLING_VERSIONS) {
                walk.add_parts(self.owned_types(ty, cancellation)?);
            }
        }

        Ok(false)
    }

    /// Returns the types of the parts that a value owns.
    fn owned_types(&self, ty: TypeId, cancellation: &CancellationToken) -> Result<Vec<TypeId>, FactQueryError> {
        if self.is_memory_field(ty, MemoryField::SharedPointer)? {
            return Ok(Vec::new());
        }

        self.part_types(ty, cancellation)
    }

    fn is_memory_field(&self, ty: TypeId, field: MemoryField) -> Result<bool, FactQueryError> {
        Ok(match self.semantic_value_store()?.type_data(ty) {
            TypeData::Named { definition, .. } => self.memory_field_kind(*definition) == Some(field),
            _ => false,
        })
    }
}
