//! What a body's checks need to know about the statics that it names.

use std::collections::{BTreeMap, BTreeSet};

use bray_bound_tree::BoundUnitKey;
use bray_ir::{MirStorageId, MirStorageKind, MirUnit};
use bray_symbols::{CallFacts, StaticStorageDuration, StaticSymbolId};

use super::super::Compilation;
use crate::fact::{CancellationToken, FactQueryError};

impl Compilation {
    /// Returns the statics of a body that have one instance for each thread, so that their borrows can't leave the body.
    /// The value of a static may keep such a borrow: a thread-local static may keep one of another instance on its own
    /// thread, and the check of a product static's declaration rejects one.
    pub(super) fn thread_bound_statics(
        &self,
        mir: &MirUnit,
        key: &BoundUnitKey,
    ) -> Result<BTreeSet<StaticSymbolId>, FactQueryError> {
        let mut statics = BTreeSet::new();

        if key.is_static_initializer() {
            return Ok(statics);
        }

        for storage in mir.storages() {
            let MirStorageKind::Static(selection) = storage.kind() else {
                continue;
            };

            let declaration = selection.template().declaration();

            if self.static_instance_template(declaration)?.value().duration() == StaticStorageDuration::ExactThread {
                statics.insert(declaration);
            }
        }

        Ok(statics)
    }

    /// Returns what the initializers of a body's statics say about them.
    pub(super) fn static_values(
        &self,
        mir: &MirUnit,
        cancellation: &CancellationToken,
    ) -> Result<BTreeMap<MirStorageId, CallFacts>, FactQueryError> {
        let constants = self.semantic_value_store()?;
        let mut statics = BTreeMap::new();

        for (id, storage) in mir.storages_with_ids() {
            let MirStorageKind::Static(selection) = storage.kind() else {
                continue;
            };

            let declaration = selection.template().declaration();

            let Some(facts) = self.known_call_facts(declaration.into(), cancellation)? else {
                continue;
            };

            let facts = facts
                .map_conditions(|condition| constants.substitute_constant_term(condition, selection.substitution()))
                .map_err(FactQueryError::SemanticValueStore)?;

            statics.insert(id, facts);
        }

        Ok(statics)
    }
}
