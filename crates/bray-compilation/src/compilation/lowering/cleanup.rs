use std::collections::{BTreeMap, BTreeSet};

use bray_bound_tree::BoundUnitKey;
use bray_checker::flow::{BodyOwnership, CleanupTypes, Obligations, UnfinishedEnd, cleanup_plan};
use bray_compiler_known::RepresentationRole;
use bray_ir::{MirCleanupPlan, MirCleanupScalars, MirOperand, MirProjection};
use bray_symbols::{
    BorrowKind, ConstantValueData, ConstantValueKind, IntegerConstant, SemanticValueStore, SemanticValueStoreError,
    TypeData, TypeId,
};

use super::super::Compilation;
use super::elaboration::BodyAnalysis;
use super::ended::may_need_cleanup;
use super::proofs::BodyProofs;
use crate::fact::{CancellationToken, FactQueryError};

impl Compilation {
    /// Returns the constants and the type that the cleanup of a body is elaborated with.
    pub(super) fn cleanup_scalars(&self) -> Result<MirCleanupScalars, FactQueryError> {
        let constants = self.semantic_value_store()?;
        let length = self.scalar_type(RepresentationRole::ScalarUsize)?;

        let integer = |value| {
            constants
                .intern_constant_value(ConstantValueData::new(
                    length,
                    ConstantValueKind::Integer(IntegerConstant::from_u64(value)),
                ))
                .map(|value| MirOperand::Constant { value, ty: length })
                .map_err(FactQueryError::SemanticValueStore)
        };

        Ok(MirCleanupScalars {
            flag: self.scalar_type(RepresentationRole::ScalarBool)?,
            zero: integer(0)?,
            one: integer(1)?,
        })
    }

    /// Decides which values end where a body leaves their scopes, with the values that can't end on a successful exit
    /// where they do. A body without such values has no plan.
    pub(super) fn planned_cleanup(
        &self,
        key: &BoundUnitKey,
        analysis: &BodyAnalysis<'_>,
        proofs: &BodyProofs<'_>,
        cancellation: &CancellationToken,
    ) -> Result<Option<(MirCleanupPlan, Vec<UnfinishedEnd>)>, FactQueryError> {
        let mir = analysis.mir;

        if mir.cleanup_candidates().is_empty() {
            return Ok(None);
        }

        let constants = self.semantic_value_store()?;
        let known = self.available_compiler_known_symbols();
        let premises = self.stated_type_conditions(key, analysis.scope.guards(), cancellation)?;

        let can_wait = self.can_wait(key, cancellation)?;
        let scope_known = analysis.scope.known(key);

        // The parts of each value that ends whose end can fail, as a whole and, after a finalizer step that is complete or
        // returns no error, by its parts alone.
        let unfinished = proofs
            .ended
            .owners
            .iter()
            .map(|ty| {
                let whole = self.unfinished_parts(*ty, true, &premises, can_wait, cancellation)?;

                let parts = match proofs.ended.finalizers.contains_key(ty) {
                    true => Some(self.unfinished_parts(*ty, false, &premises, can_wait, cancellation)?),
                    false => None,
                };

                Ok((*ty, (whole, parts)))
            })
            .collect::<Result<BTreeMap<_, _>, FactQueryError>>()?;

        // A part that can end unfinished is finished when its own finalizer is known to complete or to return no error.
        let mut finalizers = proofs.ended.finalizers.clone();

        let unfinished_types = unfinished
            .values()
            .flat_map(|(whole, parts)| whole.iter().chain(parts.iter().flatten()))
            .filter_map(|path| path.last().map(MirProjection::result_type))
            .collect::<BTreeSet<_>>();

        for ty in &unfinished_types {
            if !finalizers.contains_key(ty)
                && let Some(finalizer) = self.completable_finalizer(*ty, can_wait, &scope_known, cancellation)?
            {
                finalizers.insert(*ty, finalizer);
            }
        }

        let mut waiting = BTreeSet::new();

        if !can_wait {
            let ended = unfinished.iter().filter(|(_, (whole, _))| !whole.is_empty()).map(|(ty, _)| ty);

            for ty in ended.chain(&unfinished_types) {
                if self.end_may_wait(*ty, cancellation)? {
                    waiting.insert(*ty);
                }
            }
        }

        let waits = |ty: TypeId| waiting.contains(&ty);

        let unfinished_parts = |ty: TypeId, whole: bool| {
            let (whole_parts, parts) = unfinished.get(&ty).unwrap_or_else(|| {
                panic!("the flow checker asks what of a value can end unfinished only for values that end, not {ty:?}")
            });

            match whole {
                true => whole_parts.clone(),
                false => parts
                    .clone()
                    .expect("only a finalizer with a promise can leave the parts alone"),
            }
        };

        let error_variant = |ty: TypeId| {
            (known.type_representation(constants, ty) == Some(RepresentationRole::Result))
                .then(|| known.result_representation().expect("a Result type has its representation"))
                .map(|result| result.error_variant())
        };

        let parts = |ty: TypeId| -> Vec<MirProjection> {
            proofs.ended.parts.get(&ty).cloned().unwrap_or_else(|| {
                panic!("the flow checker asks for the parts of {ty:?} only when the body moves parts out of it")
            })
        };

        let needs_cleanup = |ty: TypeId| may_need_cleanup(constants, self.available_compiler_known_symbols(), ty);
        let borrow = |target: TypeId| constants.intern_type(TypeData::Borrow { kind: BorrowKind::Shared, target });

        let finalizer = |ty: TypeId| {
            assert!(
                proofs.ended.owners.contains(&ty) || unfinished_types.contains(&ty),
                "the flow checker asks only for finalizers of values that end and of parts that can end unfinished"
            );

            finalizers.get(&ty).cloned()
        };

        let waitless_futures = match can_wait {
            true => Vec::new(),
            false => self.waitless_futures(mir, &premises, cancellation)?,
        };

        let types = CleanupTypes {
            finalizer: &finalizer,
            parts: &parts,
            needs_cleanup: &needs_cleanup,
            unfinished_parts: &unfinished_parts,
            waits: &waits,
            waitless_futures: &waitless_futures,
            error_variant: &error_variant,
            flag: self.scalar_type(RepresentationRole::ScalarBool)?,
            flags: &|array, entry| element_flags(constants, array, entry),
            borrow: &borrow,
            finished: self.compiler_known_predicate("Finished"),
        };

        cleanup_plan(proofs.ownership, proofs.obligations, &types, self.cleanup_receiver(key, mir)?)
            .map(Some)
            .map_err(FactQueryError::SemanticValueStore)
    }

    /// Decides which values can end where a default value leaves their scopes. Every finalizer counts as one that runs,
    /// because what a finalizer promises can depend on default values.
    pub(super) fn default_cleanup(
        &self,
        analysis: &BodyAnalysis<'_>,
        obligations: &Obligations<'_>,
    ) -> Result<Option<MirCleanupPlan>, FactQueryError> {
        let BodyAnalysis { mir, facts, loans, .. } = *analysis;

        if mir.cleanup_candidates().is_empty() {
            return Ok(None);
        }

        let constants = self.semantic_value_store()?;
        let parts = self.parts_of_ended_values(mir, facts)?;

        let types = CleanupTypes {
            finalizer: &|_| None,
            parts: &|ty| {
                parts
                    .get(&ty)
                    .cloned()
                    .expect("only a value that lacks a part ends by its parts")
            },
            needs_cleanup: &|ty| may_need_cleanup(constants, self.available_compiler_known_symbols(), ty),
            unfinished_parts: &|_, _| Vec::new(),
            waits: &|_| false,
            waitless_futures: &[],
            error_variant: &|_| None,
            flag: self.scalar_type(RepresentationRole::ScalarBool)?,
            flags: &|array, entry| element_flags(constants, array, entry),
            borrow: &|target| constants.intern_type(TypeData::Borrow { kind: BorrowKind::Shared, target }),
            finished: None,
        };

        let (plan, _) = cleanup_plan(&BodyOwnership::new(mir, facts, loans), obligations, &types, None)
            .map_err(FactQueryError::SemanticValueStore)?;

        Ok(Some(plan))
    }
}

/// Returns the type of an array with one flag for each element of another array.
fn element_flags(
    constants: &SemanticValueStore,
    array: TypeId,
    entry: TypeId,
) -> Result<TypeId, SemanticValueStoreError> {
    let TypeData::Array { length, .. } = constants.type_data(array) else {
        panic!("a body names the elements of a fixed array only, not of {array:?}");
    };

    constants.intern_type(TypeData::Array { element: entry, length: *length })
}
