use std::collections::BTreeMap;
use std::sync::Arc;

use bray_bound_tree::{BoundCallableBodyKind, BoundUnitRoot, StorageIdentityId, StorageScope};
use bray_ir::{MirBlockId, MirScopeEnd};

use super::control::CleanupDestination;
use crate::input::LoweringInput;
use crate::lowering::inputs::InputExit;
use crate::lowering::lowerer::Lowerer;

/// The points where control leaves the inner scopes of a body.
///
/// The scope of the whole body needs none. What leaves it is the result, which the flow checker looks at on its own.
pub(in crate::lowering) struct ScopeEnds {
    /// The storage of each inner scope, in declaration order.
    storage: BTreeMap<StorageScope, Vec<StorageIdentityId>>,
    /// Each point, as the number of operations in front of it in its block, with the scope that ends there.
    points: Vec<(MirBlockId, usize, StorageScope)>,
}

impl ScopeEnds {
    pub(in crate::lowering) fn new(input: &LoweringInput<'_>) -> Self {
        let unit = input.unit();

        let whole = match unit.root() {
            BoundUnitRoot::CallableBody { body, .. } | BoundUnitRoot::AnonymousCallable { body, .. } => {
                unit.view().callable_body(body).and_then(|body| match body.kind() {
                    BoundCallableBodyKind::Block(block) => Some(StorageScope::Block(block)),
                    BoundCallableBodyKind::Error(_) => None,
                })
            }
            BoundUnitRoot::ExpressionSequence(block) => Some(StorageScope::Block(block)),
            BoundUnitRoot::Expression(expression) => Some(StorageScope::Unit(expression)),
        };

        let mut storage = input.scope_storage();

        if let Some(whole) = whole {
            storage.remove(&whole);
        }

        Self { storage, points: Vec::new() }
    }

    /// Whether a scope has storage that nothing may reach once control leaves it.
    pub(super) fn has_storage(&self, scope: StorageScope) -> bool {
        self.storage.contains_key(&scope)
    }
}

impl Lowerer<'_> {
    /// Marks the point that lowering reached in a block as the end of these scopes.
    pub(super) fn end_scopes(&mut self, block: MirBlockId, scopes: &[StorageScope]) {
        for scope in scopes {
            if self.scope_ends.has_storage(*scope) {
                let position = self.builder.operation_count(block);

                self.scope_ends.points.push((block, position, *scope));
            }
        }
    }

    /// Whether the body goes on after a failure that leaves for this destination.
    pub(super) fn is_caught(&self, destination: CleanupDestination) -> bool {
        matches!(self.abnormal_input_exit(destination), InputExit::Catch(_))
    }

    /// Records the scope ends in the MIR, now that lowering knows every storage of the body.
    pub(in crate::lowering) fn record_scope_ends(&mut self) {
        let points = std::mem::take(&mut self.scope_ends.points);

        let storages = self
            .scope_ends
            .storage
            .iter()
            .map(|(scope, identities)| {
                let storages = identities
                    .iter()
                    .filter_map(|identity| self.storages.get(identity).copied())
                    .collect::<Arc<[_]>>();

                (*scope, storages)
            })
            .collect::<BTreeMap<_, _>>();

        let ends = points
            .into_iter()
            .filter(|(_, _, scope)| !storages[scope].is_empty())
            .map(|(block, position, scope)| MirScopeEnd::new(block, position, Arc::clone(&storages[&scope])))
            .collect();

        self.builder.set_scope_ends(ends);
    }
}
