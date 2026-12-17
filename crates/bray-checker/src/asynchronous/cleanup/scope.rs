use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use bray_bound_tree::{
    AsyncStorageCleanupRequirement, AsyncStorageExitRecoveryCause, AsyncStorageRequirement, StorageAccessId,
    StorageIdentityId, StoragePlan, StorageScope, storage_identity_transfers_at_unit_exit,
};

use super::super::parts::CleanupExpansion;
use super::shape::{CleanupShape, CleanupShapeResolver, cleanup_requirement};
use crate::{CheckerQueryError, CheckerRequestContext, CheckerUnitView};

#[derive(Debug, Default, Eq, Hash, PartialEq)]
pub(crate) struct StorageCleanupRequirements {
    entries: Arc<[AsyncStorageRequirement]>,
    early_retirement: BTreeSet<StorageIdentityId>,
    replacements: BTreeMap<StorageAccessId, AsyncStorageCleanupRequirement>,
    scopes: BTreeMap<StorageScope, ScopeStorage>,
}

#[derive(Debug, Default, Eq, Hash, PartialEq)]
struct ScopeStorage {
    retiring: Vec<StorageIdentityId>,
    cleanup: Vec<StorageIdentityId>,
}

impl StorageCleanupRequirements {
    fn new(
        entries: Vec<AsyncStorageRequirement>,
        early_retirement: BTreeSet<StorageIdentityId>,
        replacements: BTreeMap<StorageAccessId, AsyncStorageCleanupRequirement>,
    ) -> Self {
        let mut scopes = BTreeMap::<_, ScopeStorage>::new();

        for requirement in &entries {
            let Some(scope) = requirement.owner().filter(|_| !requirement.transfers()) else {
                continue;
            };

            let scope = scopes.entry(scope).or_default();

            scope.retiring.push(requirement.identity());

            if requirement.cleanup() != AsyncStorageCleanupRequirement::None {
                scope.cleanup.push(requirement.identity());
            }
        }

        Self {
            entries: entries.into(),
            early_retirement,
            replacements,
            scopes,
        }
    }

    pub(crate) fn get(&self, identity: StorageIdentityId) -> Option<&AsyncStorageRequirement> {
        self.entries
            .get(usize::try_from(identity.ordinal()).ok()?)
            .filter(|requirement| requirement.identity() == identity)
    }

    pub(crate) fn scope_candidates(
        &self,
        scope: StorageScope,
    ) -> impl DoubleEndedIterator<Item = StorageIdentityId> + '_ {
        let abandoned = match scope {
            StorageScope::AbandonedTransfer { value, .. }
                if self
                    .get(value)
                    .is_some_and(|owner| owner.cleanup() != AsyncStorageCleanupRequirement::None) =>
            {
                Some(value)
            }
            _ => None,
        };

        self.scopes
            .get(&scope)
            .into_iter()
            .flat_map(|scope| scope.cleanup.iter().copied())
            .chain(abandoned)
    }
}

/// The cleanup that a storage control-flow graph models.
pub(crate) struct GraphCleanup {
    pub(crate) requirements: Arc<StorageCleanupRequirements>,
    /// Temporaries and replacements that need no cleanup.
    pub(crate) cleanup_free_operations: BTreeSet<bray_bound_tree::BoundExpressionId>,
    /// Constructions whose owner admits cleanup capacity before publication.
    pub(crate) admitting_operations: BTreeSet<bray_bound_tree::BoundExpressionId>,
}

/// Plans what each storage identity of a unit needs when it leaves its scope, and the cleanup of each type that
/// lowering ends, with its finalizer. It reads types, the storage plan and lexical scopes, and no flow.
pub fn plan_storage_cleanup<C>(
    request: CheckerUnitView<'_, C>,
    expressions: &bray_bound_tree::CheckedExpressionSemantics,
    storage: &StoragePlan,
) -> crate::CheckerOutcome<bray_bound_tree::CheckedStorageCleanup, C::UpstreamError>
where
    C: CheckerRequestContext + ?Sized,
{
    crate::unit::assert_unit_inputs(
        request,
        [
            ("expression semantics", (expressions.unit(), expressions.kind())),
            ("storage plan", (storage.unit(), storage.kind())),
        ],
    );

    let mut shapes = CleanupShapeResolver::new(request);

    let planned = shapes.storage_requirements(storage).and_then(|requirements| {
        shapes.prepare_lowering_types(expressions.selections(), expressions.types(), storage)?;

        if crate::asynchronous::context::is_synchronous(request) {
            check_scoped_quiescence(request, &mut shapes, expressions)?;
        }

        let mut types = Vec::with_capacity(shapes.cleanup_types.len());

        for ty in std::mem::take(&mut shapes.cleanup_types).into_values() {
            let finalizer = match ty.cleanup() {
                AsyncStorageCleanupRequirement::Cleanup(phases) if phases.includes_lifecycle() => request
                    .context()
                    .lifecycle_callable(ty.ty(), bray_symbols::TypeAssociatedLifecycleSlot::Finalizer)?
                    .value()
                    .as_ref()
                    .map(|(callable, signature)| {
                        bray_bound_tree::LifecycleCallable::from_signature(
                            request.semantic_values(),
                            request.available_compiler_known_symbols(),
                            *callable,
                            signature,
                        )
                        .expect("selected finalizer uses checked semantic terms")
                    }),
                _ => None,
            };

            types.push(ty.with_finalizer(finalizer));
        }

        Ok(bray_bound_tree::CheckedStorageCleanup::new(
            request.unit().unit(),
            request.unit().key().kind(),
            Arc::clone(&requirements.entries),
            types,
        ))
    });

    match planned {
        Ok(cleanup) => crate::CheckerOutcome::complete(cleanup, shapes.diagnostics),
        Err(error) => crate::CheckerOutcome::from_query_error(error),
    }
}

/// Reports each `with` in a synchronous callable whose failed exit has to wait for tasks or suspending cleanup. A
/// suspending exit call is already reported where it is selected.
fn check_scoped_quiescence<C>(
    request: CheckerUnitView<'_, C>,
    shapes: &mut CleanupShapeResolver<'_, C>,
    expressions: &bray_bound_tree::CheckedExpressionSemantics,
) -> Result<(), CheckerQueryError<C::UpstreamError>>
where
    C: CheckerRequestContext + ?Sized,
{
    let symbols = request.available_compiler_known_symbols();
    let values = request.semantic_values();

    for entry in expressions.selections().entries() {
        let bray_bound_tree::SemanticSelection::ScopedUse(scoped) = entry.selection() else {
            continue;
        };

        let exit = scoped.exit_result();

        if matches!(exit, bray_bound_tree::BoundCallResult::LazyFuture(_)) {
            continue;
        }

        let Some(([_, error], _)) = symbols.result_payloads(values, exit.completion_type()) else {
            continue;
        };

        let body_suspends = match expressions.types().expression(entry.expression()) {
            Some(ty) if !ty.is_recovered() => {
                let ([body, _], _) = symbols
                    .result_payloads(values, ty.ty())
                    .expect("a scope with a fallible exit retains its checked Result");

                shapes.requires_suspension(body)?
            }
            _ => false,
        };

        if body_suspends || shapes.quiescence_requires_suspension(error)? {
            crate::asynchronous::context::report_outside_async_callable(
                request,
                entry.expression(),
                bray_diagnostics::DiagnosticKind::CheckingAwaitOutsideAsyncCallable,
                &mut shapes.diagnostics,
            );
        }
    }

    Ok(())
}

fn storage_requirements<C>(
    request: CheckerUnitView<'_, C>,
    storage: &StoragePlan,
    owners: &bray_bound_tree::StorageScopeOwners,
    cleanup_shapes: &mut CleanupShapeResolver<'_, C>,
) -> Result<StorageCleanupRequirements, CheckerQueryError<C::UpstreamError>>
where
    C: CheckerRequestContext + ?Sized,
{
    let mut moved_by_identity = BTreeMap::<_, BTreeSet<_>>::new();
    let mut replacements = BTreeMap::new();

    for plan in storage.access_plans() {
        if plan.purpose() == bray_bound_tree::StorageAccessPurpose::Assignment {
            let ty = storage
                .access(plan.access())
                .expect("assignment retains its checked destination")
                .reached_type();

            if let std::collections::btree_map::Entry::Vacant(entry) = replacements.entry(plan.access()) {
                entry.insert(cleanup_shapes.requirement(ty)?);
            }
        }

        if storage.effective_purpose(*plan) == bray_bound_tree::StorageAccessPurpose::Move
            && !storage.is_root_access(plan.access())
            && let Some(identity) = storage.root_identity(plan.access())
        {
            moved_by_identity.entry(identity).or_default().insert(plan.access());
        }
    }

    let mut requirements = Vec::with_capacity(storage.identities().len());
    let mut early_retirement = BTreeSet::new();

    for (identity, slot) in storage.identity_entries() {
        if request.is_cancelled() {
            return Err(CheckerQueryError::Cancelled);
        }

        let root = storage.root_access(identity);
        let ty = storage.storage_type(identity);
        let owned = slot.is_invocation_owned(storage.kind());

        let mut cleanup = match (root, ty) {
            (None, _) => {
                AsyncStorageCleanupRequirement::Recovered(AsyncStorageExitRecoveryCause::UnavailableRootAccess)
            }
            (_, None) => {
                AsyncStorageCleanupRequirement::Recovered(AsyncStorageExitRecoveryCause::UnavailableCleanupShape)
            }
            (Some(_), Some(_)) if !owned => AsyncStorageCleanupRequirement::None,
            (Some(_), Some(ty)) => cleanup_shapes.requirement(ty)?,
        };

        if matches!(
            slot,
            bray_bound_tree::StorageIdentity::Temporary(_)
                | bray_bound_tree::StorageIdentity::Evaluated(_)
                | bray_bound_tree::StorageIdentity::InvocationInput { .. }
                | bray_bound_tree::StorageIdentity::LocalOwned(_)
                | bray_bound_tree::StorageIdentity::Parameter(_)
                | bray_bound_tree::StorageIdentity::Receiver(_)
                | bray_bound_tree::StorageIdentity::AnonymousParameter(_)
                | bray_bound_tree::StorageIdentity::PredicateParameter(_)
        ) && let Some(ty) = ty
        {
            let type_cleanup = if root.is_some() && owned {
                cleanup
            } else {
                cleanup_requirement(cleanup_shapes.resolve(ty)?)
            };

            if type_cleanup == AsyncStorageCleanupRequirement::None {
                early_retirement.insert(identity);
            }
        }

        let owner = owners.scope(Some(slot));
        let transfers = storage_identity_transfers_at_unit_exit(storage, identity);

        let moved = moved_by_identity
            .get(&identity)
            .into_iter()
            .flatten()
            .filter_map(|access| storage.resolved_projections(*access))
            .collect::<Vec<_>>();

        let destructor = bray_bound_tree::storage_identity_is_destructor_receiver(request.unit(), storage, identity);

        let parts = match (ty, root.and_then(|access| storage.access(access))) {
            (Some(ty), Some(root)) if destructor || !moved.is_empty() => cleanup_shapes.represented_parts(
                ty,
                &moved,
                if destructor {
                    CleanupExpansion::DestructorReceiver
                } else {
                    CleanupExpansion::MovedPaths
                },
                root.source(),
            )?,
            _ => None,
        };

        if destructor {
            cleanup = match &parts {
                Some(parts) => cleanup_requirement(CleanupShape {
                    cancellation: parts.iter().any(|part| part.phases().includes_cancellation()),
                    lifecycle: parts.iter().any(|part| part.phases().includes_lifecycle()),
                    ..CleanupShape::default()
                }),
                None => {
                    AsyncStorageCleanupRequirement::Recovered(AsyncStorageExitRecoveryCause::UnavailablePartialCleanup)
                }
            };
        }

        let mut requirement = AsyncStorageRequirement::new(identity, owner, transfers, cleanup);

        if let Some(parts) = parts {
            requirement = requirement.with_parts(parts);
        }

        requirements.push(requirement);
    }

    Ok(StorageCleanupRequirements::new(requirements, early_retirement, replacements))
}

impl<C: CheckerRequestContext + ?Sized> CleanupShapeResolver<'_, C> {
    pub(crate) fn storage_requirements(
        &mut self,
        storage: &StoragePlan,
    ) -> Result<Arc<StorageCleanupRequirements>, CheckerQueryError<C::UpstreamError>> {
        if let Some(requirements) = &self.requirements {
            return Ok(Arc::clone(requirements));
        }

        let owners = bray_bound_tree::StorageScopeOwners::collect(self.request.unit())
            .expect("checked bound unit has balanced lexical scopes");

        let requirements = Arc::new(storage_requirements(self.request, storage, &owners, self)?);

        self.requirements = Some(Arc::clone(&requirements));

        Ok(requirements)
    }
}
