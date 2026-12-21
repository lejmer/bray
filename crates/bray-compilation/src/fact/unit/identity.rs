use std::collections::{BTreeMap, btree_map::Entry};
use std::sync::Mutex;

use bray_bound_tree::{BoundSourceAnchor, BoundUnitId, BoundUnitKey, BoundUnitKind};
use bray_declarations::SyntaxAnchor;
use bray_syntax::{SyntaxTree, SyntaxWalkEvent, walk_syntax_tree};

use super::super::{FactQueryError, FactRuntimeFailure};

#[derive(Debug)]
pub(crate) struct BoundUnitIdentityMap {
    source_ordinals: BTreeMap<BoundSourceAnchor, u32>,
    generated: std::sync::Arc<bray_syntax::GeneratedSyntax>,
    claimed_units: Mutex<BTreeMap<BoundUnitId, BoundUnitKey>>,
}

impl BoundUnitIdentityMap {
    pub(crate) fn from_syntax(syntax: &SyntaxTree) -> Result<Self, FactQueryError> {
        let mut source_ordinals = BTreeMap::new();
        let mut overflowed = None;

        walk_syntax_tree(syntax, |event| {
            let SyntaxWalkEvent::EnterNode(node) = event else {
                return bray_syntax::SyntaxWalkControl::Continue;
            };

            let source = BoundSourceAnchor::new(SyntaxAnchor::from_node(&node), node.source().version());

            let Ok(ordinal) = u32::try_from(source_ordinals.len()) else {
                overflowed = Some(source_ordinals.len());

                return bray_syntax::SyntaxWalkControl::Stop;
            };

            if let Entry::Vacant(entry) = source_ordinals.entry(source) {
                entry.insert(ordinal);
            }

            bray_syntax::SyntaxWalkControl::Continue
        });

        if let Some(source_count) = overflowed {
            return Err(FactRuntimeFailure::UnitSourceCapacityExhausted { source_count }.into());
        }

        Ok(Self {
            source_ordinals,
            generated: std::sync::Arc::clone(syntax.generated_shared()),
            claimed_units: Mutex::new(BTreeMap::new()),
        })
    }

    pub(crate) fn unit_id(&self, key: &BoundUnitKey) -> Result<BoundUnitId, FactQueryError> {
        let syntax = key.source().syntax();

        // Generated syntax, such as a built-in declaration, lies outside the package's source units. Its fixed node
        // ordinal names it, in identities above those of package syntax.
        let (base, source_ordinal) = if syntax.source_id().is_generated() {
            let Some(ordinal) = self.generated.node_ordinal(
                syntax.source_id(),
                syntax.syntax_kind(),
                syntax.full_range(),
                syntax.is_recovered(),
            ) else {
                panic!("query runtime UnknownUnitSource contract failed: unit={:?}", key);
            };

            (GENERATED_UNIT_BASE, ordinal)
        } else {
            // Identity failures escape this borrowed lookup and therefore own their exact unit keys.
            let Some(source_ordinal) = self.source_ordinals.get(&key.source()).copied() else {
                panic!("query runtime UnknownUnitSource contract failed: unit={:?}", key);
            };

            (0, source_ordinal)
        };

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

    use super::BoundUnitIdentityMap;
    use crate::fact::{FactQueryError, FactRuntimeFailure};
    use crate::test_support::callable_body_key;

    #[test]
    fn unknown_unit_source_retains_the_unit_key() {
        let key = callable_body_key(0);

        let identities = BoundUnitIdentityMap {
            source_ordinals: BTreeMap::new(),
            generated: std::sync::Arc::default(),
            claimed_units: Mutex::new(BTreeMap::new()),
        };

        let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| identities.unit_id(&key)))
            .expect_err("compiler invariant must panic");

        let message = bray_testing::panic_payload_text(panic.as_ref());

        assert!(message.contains("UnknownUnitSource"));
    }

    #[test]
    fn unit_identity_capacity_retains_source_ordinal_and_key() {
        let key = callable_body_key(1);

        let identities = BoundUnitIdentityMap {
            source_ordinals: BTreeMap::from([(key.source(), u32::MAX)]),
            generated: std::sync::Arc::default(),
            claimed_units: Mutex::new(BTreeMap::new()),
        };

        let error = match identities.unit_id(&key) {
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
            source_ordinals: BTreeMap::from([(requested.source(), 0)]),
            generated: std::sync::Arc::default(),
            claimed_units: Mutex::new(BTreeMap::from([(BoundUnitId::new(0), existing.clone())])),
        };

        let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| identities.unit_id(&requested)))
            .expect_err("compiler invariant must panic");

        let message = bray_testing::panic_payload_text(panic.as_ref());

        assert!(message.contains("UnitIdentityCollision"));
    }

    #[test]
    fn poisoned_unit_identity_state_retains_the_requested_key() {
        let key = callable_body_key(4);

        let identities = BoundUnitIdentityMap {
            source_ordinals: BTreeMap::from([(key.source(), 0)]),
            generated: std::sync::Arc::default(),
            claimed_units: Mutex::new(BTreeMap::new()),
        };

        let _ = catch_unwind(AssertUnwindSafe(|| {
            let _claimed = identities
                .claimed_units
                .lock()
                .unwrap_or_else(|_| panic!("test identity map should begin available"));

            panic!("poison unit identity state");
        }));

        let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| identities.unit_id(&key)))
            .expect_err("compiler invariant must panic");

        let message = bray_testing::panic_payload_text(panic.as_ref());

        assert!(message.contains("UnitIdentityStatePoisoned"));
    }
}
