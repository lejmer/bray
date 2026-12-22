use std::collections::BTreeMap;
use std::sync::Mutex;

use bray_bound_tree::{BoundUnitId, BoundUnitKey, BoundUnitKind};
use bray_syntax::SyntaxTree;

use super::super::{FactQueryError, FactRuntimeFailure};

/// The identities that a snapshot has given to units, with the unit of each.
#[derive(Debug, Default)]
pub(crate) struct BoundUnitIdentityMap {
    claimed_units: Mutex<BTreeMap<BoundUnitId, BoundUnitKey>>,
}

impl BoundUnitIdentityMap {
    /// Returns the identity of a unit, which follows from the position of its node in `syntax`.
    pub(crate) fn unit_id(&self, syntax: &SyntaxTree, key: &BoundUnitKey) -> Result<BoundUnitId, FactQueryError> {
        let source = key.source().syntax();

        let (source_id, kind) = (source.source_id(), source.syntax_kind());

        let (full_range, is_recovered) = (source.full_range(), source.is_recovered());

        // Generated syntax, such as a built-in declaration, lies outside the package's source units. Its fixed node
        // ordinal names it, in identities above those of package syntax.
        let (base, ordinal) = if source_id.is_generated() {
            let generated = syntax.generated_shared();

            (
                GENERATED_UNIT_BASE,
                generated.node_ordinal(source_id, kind, full_range, is_recovered),
            )
        } else {
            debug_assert!(
                syntax
                    .find_node(source_id, kind, full_range, is_recovered)
                    .is_none_or(|node| node.source().version() == key.source().source_version()),
                "unit {key:?} comes from another version of its source"
            );

            (0, syntax.node_ordinal(source_id, kind, full_range, is_recovered))
        };

        let Some(ordinal) = ordinal else {
            panic!("query runtime UnknownUnitSource contract failed: unit={:?}", key);
        };

        let ordinal = u32::try_from(ordinal)
            .map_err(|_| FactRuntimeFailure::UnitSourceCapacityExhausted { source_count: ordinal })?;

        self.claim(key, base, ordinal)
    }

    fn claim(&self, key: &BoundUnitKey, base: u32, source_ordinal: u32) -> Result<BoundUnitId, FactQueryError> {
        let Some(raw) = source_ordinal
            .checked_mul(UNIT_KIND_COUNT)
            .and_then(|identity| identity.checked_add(unit_kind_ordinal(key.kind())))
            .filter(|identity| *identity < GENERATED_UNIT_BASE)
            .map(|identity| base | identity)
        else {
            return Err(FactRuntimeFailure::UnitIdentityCapacityExhausted { unit: key.clone(), source_ordinal }.into());
        };

        let unit = BoundUnitId::new(raw);

        let mut claimed_units = self
            .claimed_units
            .lock()
            .unwrap_or_else(|_| panic!("query runtime UnitIdentityStatePoisoned contract failed: unit={:?}", key));

        if let Some(existing) = claimed_units.get(&unit) {
            return if existing == key {
                Ok(unit)
            } else {
                panic!(
                    "query runtime UnitIdentityCollision contract failed: identity={:?}, expected={:?}, actual={:?}",
                    unit, existing, key
                )
            };
        }

        // The collision registry shares the key's Arc-backed immutable identity.
        claimed_units.insert(unit, key.clone());

        Ok(unit)
    }
}

const UNIT_KIND_COUNT: u32 = 9;

/// The first identity of a unit in generated syntax. Package syntax uses the identities below it.
const GENERATED_UNIT_BASE: u32 = 1 << 31;

const fn unit_kind_ordinal(kind: BoundUnitKind) -> u32 {
    match kind {
        BoundUnitKind::CallableBody => 0,
        BoundUnitKind::AnonymousCallable => 1,
        BoundUnitKind::RuntimeDefault => 2,
        BoundUnitKind::ConstantTemplate => 3,
        BoundUnitKind::EmbeddedConstant => 4,
        BoundUnitKind::PredicateDefinition => 5,
        BoundUnitKind::Constraint => 6,
        BoundUnitKind::ContractClause => 7,
        BoundUnitKind::TargetGate => 8,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::sync::Mutex;

    use bray_bound_tree::BoundUnitId;
    use bray_syntax::SyntaxTree;

    use super::BoundUnitIdentityMap;
    use crate::fact::{FactQueryError, FactRuntimeFailure};
    use crate::test_support::callable_body_key;

    #[test]
    fn unknown_unit_source_retains_the_unit_key() {
        let key = callable_body_key(0);

        let identities = BoundUnitIdentityMap::default();

        let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            identities.unit_id(&SyntaxTree::compilation_unit([]), &key)
        }))
        .expect_err("compiler invariant must panic");

        let message = bray_testing::panic_payload_text(panic.as_ref());

        assert!(message.contains("UnknownUnitSource"));
    }

    #[test]
    fn unit_identity_capacity_retains_source_ordinal_and_key() {
        let key = callable_body_key(1);

        let identities = BoundUnitIdentityMap::default();

        let error = match identities.claim(&key, 0, u32::MAX) {
            Ok(_) => panic!("an overflowing source ordinal must not receive an identity"),
            Err(error) => error,
        };

        assert!(matches!(
            error,
            FactQueryError::Runtime(error)
                if matches!(
                    error.cause(),
                    FactRuntimeFailure::UnitIdentityCapacityExhausted {
                        unit,
                        source_ordinal: u32::MAX,
                    } if unit == &key
                )
        ));
    }

    #[test]
    fn unit_identity_collision_retains_both_unit_keys() {
        let requested = callable_body_key(2);
        let existing = callable_body_key(3);

        let identities = BoundUnitIdentityMap {
            claimed_units: Mutex::new(BTreeMap::from([(BoundUnitId::new(0), existing.clone())])),
        };

        let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| identities.claim(&requested, 0, 0)))
            .expect_err("compiler invariant must panic");

        let message = bray_testing::panic_payload_text(panic.as_ref());

        assert!(message.contains("UnitIdentityCollision"));
    }

    #[test]
    fn poisoned_unit_identity_state_retains_the_requested_key() {
        let key = callable_body_key(4);

        let identities = BoundUnitIdentityMap::default();

        let _ = catch_unwind(AssertUnwindSafe(|| {
            let _claimed = identities
                .claimed_units
                .lock()
                .unwrap_or_else(|_| panic!("test identity map should begin available"));

            panic!("poison unit identity state");
        }));

        let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| identities.claim(&key, 0, 0)))
            .expect_err("compiler invariant must panic");

        let message = bray_testing::panic_payload_text(panic.as_ref());

        assert!(message.contains("UnitIdentityStatePoisoned"));
    }
}
