//! Types that own themselves through storage that others can reach too.
//!
//! When such storage can change behind a shared borrow, others can put values into it. A value could then end up inside its
//! own content, and nothing would end it.

use bray_symbols::{TypeId, TypeWalk};

use super::super::Compilation;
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

    /// Returns what a type ends although others can reach it too, when it can change behind a shared borrow.
    fn changing_shared_content(
        &self,
        ty: TypeId,
        cancellation: &CancellationToken,
    ) -> Result<Option<TypeId>, FactQueryError> {
        let Some((basic, content)) = self.basic_content(ty)? else {
            return Ok(None);
        };

        let changes = basic.ends_content
            && basic.shares_content
            && (basic.is_open || self.can_change_behind_shared_borrow(content, cancellation)?);

        Ok(changes.then_some(content))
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

            if self.basic_content(ty)?.is_some_and(|(basic, _)| basic.has_open_storage()) {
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
        if self.basic_content(ty)?.is_some_and(|(basic, _)| !basic.ends_content) {
            return Ok(Vec::new());
        }

        self.part_types(ty, cancellation)
    }
}
