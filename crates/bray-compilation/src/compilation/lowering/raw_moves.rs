use bray_bound_tree::BoundUnitKey;
use bray_checker::flow::{MovedTypes, unrestored_moves};
use bray_checker::{type_is_copyable_in_context, unrestored_move_diagnostics};
use bray_diagnostics::DiagnosticBag;
use bray_symbols::{SelfTypeContext, TypeData, TypeId, TypeWalk};

use super::super::Compilation;
use super::elaboration::BodyAnalysis;
use super::ended::may_need_cleanup;
use super::proofs::BodyProofs;
use crate::compilation::checker::checker_result;
use crate::compilation::type_cycles::TELLING_VERSIONS;
use crate::fact::{CancellationToken, FactQueryError};

impl Compilation {
    /// Returns the errors for the values that a body moves out through raw pointers and doesn't put back in time.
    pub(super) fn unrestored_move_errors(
        &self,
        key: &BoundUnitKey,
        analysis: &BodyAnalysis<'_>,
        proofs: &BodyProofs<'_>,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticBag, FactQueryError> {
        let values = self.semantic_value_store()?;
        let known = self.available_compiler_known_symbols();

        let types = MovedTypes {
            is_copyable: &|ty| {
                let context = self.checker_context_for(key, cancellation)?;

                checker_result(type_is_copyable_in_context(&context, analysis.context, ty))
                    .map(|result| *result.value())
            },
            may_store: &|storage, value| self.may_store(storage, value, cancellation),
            needs_cleanup: &|ty| may_need_cleanup(values, known, ty),
        };

        let unrestored = unrestored_moves(proofs.ownership, proofs.obligations, analysis.terms, &types)?;

        if unrestored.is_empty() {
            return Ok(DiagnosticBag::new());
        }

        self.check_unit(key, cancellation, |request| unrestored_move_diagnostics(request, &unrestored))
    }

    /// Whether storage of a type may hold a value of another type, or be a part of such a value.
    fn may_store(
        &self,
        storage: TypeId,
        value: TypeId,
        cancellation: &CancellationToken,
    ) -> Result<bool, FactQueryError> {
        let storage = match self.semantic_value_store()?.type_data(storage) {
            TypeData::Slice(element) => *element,
            _ => storage,
        };

        // A type parameter of the storage may stand for the type of the value. The other way around, the pointer to a
        // value of a type parameter would lead to every storage.
        Ok(self.stores(storage, value, true, cancellation)? || self.stores(value, storage, false, cancellation)?)
    }

    /// Whether a value of a type stores a value of another type in itself. `hidden` answers for a type that doesn't show
    /// what it stores.
    fn stores(
        &self,
        whole: TypeId,
        part: TypeId,
        hidden: bool,
        cancellation: &CancellationToken,
    ) -> Result<bool, FactQueryError> {
        let values = self.semantic_value_store()?;
        let mut walk = TypeWalk::new(values, [whole]);

        while let Some(ty) = walk.next_type() {
            cancellation.check()?;

            let is_hidden = matches!(
                values.type_data(ty),
                TypeData::TypeParameter(_)
                    | TypeData::TypeValuedMemberProjection { .. }
                    | TypeData::ContextualSelf(SelfTypeContext::Trait(_))
            );

            if ty == part || hidden && is_hidden {
                return Ok(true);
            }

            // The contracts around such storage say when it holds a value.
            let may_be_empty = self.basic_content(ty)?.is_some_and(|(basic, _)| basic.may_be_empty);

            if !may_be_empty && !walk.repeats(TELLING_VERSIONS) {
                walk.add_parts(self.stored_types(ty, cancellation)?);
            }
        }

        Ok(false)
    }
}
