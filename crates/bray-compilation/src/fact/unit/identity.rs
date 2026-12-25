use std::collections::{BTreeSet, HashMap};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use bray_base::ContentHashBuilder;
use bray_bound_tree::{BoundUnitId, BoundUnitKey, BoundUnitKind};
use bray_declarations::SyntaxAnchor;
use bray_syntax::{GeneratedSyntax, SyntaxTree};

use super::super::{FactQueryError, FactRuntimeFailure};

/// The identities that a snapshot has given to units.
///
/// The first snapshot takes an identity from the position of the unit's node, so it does not depend on which unit is
/// asked for first. A revised snapshot inherits identities, because the results it keeps contain them. Its other units
/// get identities that no snapshot before it has used.
#[derive(Debug)]
pub(crate) struct BoundUnitIdentityMap {
    claimed: Mutex<ClaimedUnits>,
    /// The syntax that gives the first snapshot its identities.
    first_syntax: Option<OnceLock<SyntaxTree>>,
    /// The next identity for a unit of a revised snapshot. All revisions of one first snapshot share it.
    next: Arc<AtomicU32>,
}

#[derive(Debug, Default)]
struct ClaimedUnits {
    identities: HashMap<BoundUnitKey, BoundUnitId, ContentHashBuilder>,
    used: BTreeSet<BoundUnitId>,
}

impl Default for BoundUnitIdentityMap {
    fn default() -> Self {
        Self {
            claimed: Mutex::default(),
            first_syntax: Some(OnceLock::new()),
            next: Arc::new(AtomicU32::new(REVISED_UNIT_BASE)),
        }
    }
}

impl BoundUnitIdentityMap {
    /// Returns the map of a revised snapshot, which keeps the units whose node satisfies `is_kept`.
    pub(crate) fn updated(&self, is_kept: impl Fn(SyntaxAnchor) -> bool) -> Self {
        let claimed = self.claimed.lock().expect("no claim of a unit identity panics");

        if claimed.identities.is_empty() && self.first_syntax.is_some() {
            return Self::default();
        }

        let identities = claimed
            .identities
            .iter()
            .filter(|(key, _)| is_kept(key.source()))
            // The snapshots share the Arc-backed keys.
            .map(|(key, unit)| (key.clone(), *unit))
            .collect::<HashMap<_, _, _>>();

        Self {
            claimed: Mutex::new(ClaimedUnits {
                used: identities.values().copied().collect(),
                identities,
            }),
            first_syntax: None,
            next: Arc::clone(&self.next),
        }
    }

    /// Returns the identity of a unit. `syntax` returns the syntax of every package source, for a first snapshot.
    pub(crate) fn unit_id(
        &self,
        generated: &GeneratedSyntax,
        syntax: impl FnOnce() -> SyntaxTree,
        key: &BoundUnitKey,
    ) -> Result<BoundUnitId, FactQueryError> {
        let source = key.source();

        let node = (
            source.source_id(),
            source.syntax_kind(),
            source.full_range(),
            source.is_recovered(),
        );

        // Generated syntax, such as a built-in declaration, lies outside the package's source units. Its fixed node
        // ordinal names it, in identities above those of package syntax.
        let (base, ordinal) = if source.source_id().is_generated() {
            let ordinal = generated.node_ordinal(node.0, node.1, node.2, node.3);

            (GENERATED_UNIT_BASE, ordinal)
        } else if let Some(first_syntax) = &self.first_syntax {
            let ordinal = first_syntax.get_or_init(syntax).node_ordinal(node.0, node.1, node.2, node.3);

            (0, ordinal)
        } else {
            return self.claim(key, || self.next_unit(key));
        };

        let Some(ordinal) = ordinal else {
            panic!("query runtime UnknownUnitSource contract failed: unit={:?}", key);
        };

        let ordinal = u32::try_from(ordinal)
            .map_err(|_| FactRuntimeFailure::UnitSourceCapacityExhausted { source_count: ordinal })?;

        self.claim(key, || positioned_unit(key, base, ordinal))
    }

    fn next_unit(&self, key: &BoundUnitKey) -> Result<BoundUnitId, FactQueryError> {
        self.next
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |next| {
                (next < GENERATED_UNIT_BASE).then_some(next + 1)
            })
            .map(BoundUnitId::new)
            .map_err(|next| {
                FactRuntimeFailure::UnitIdentityCapacityExhausted { unit: key.clone(), source_ordinal: next }.into()
            })
    }

    fn claim(
        &self,
        key: &BoundUnitKey,
        identity: impl FnOnce() -> Result<BoundUnitId, FactQueryError>,
    ) -> Result<BoundUnitId, FactQueryError> {
        let mut claimed = self
            .claimed
            .lock()
            .unwrap_or_else(|_| panic!("query runtime UnitIdentityStatePoisoned contract failed: unit={:?}", key));

        if let Some(unit) = claimed.identities.get(key) {
            return Ok(*unit);
        }

        let unit = identity()?;

        if !claimed.used.insert(unit) {
            panic!(
                "query runtime UnitIdentityCollision contract failed: identity={:?}, expected={:?}, actual={:?}",
                unit,
                claimed.identities.iter().find(|(_, used)| **used == unit),
                key
            );
        }

        // The registry shares the key's Arc-backed immutable identity.
        claimed.identities.insert(key.clone(), unit);

        Ok(unit)
    }
}

fn positioned_unit(key: &BoundUnitKey, base: u32, source_ordinal: u32) -> Result<BoundUnitId, FactQueryError> {
    source_ordinal
        .checked_mul(UNIT_KIND_COUNT)
        .and_then(|identity| identity.checked_add(unit_kind_ordinal(key.kind())))
        .filter(|identity| *identity < REVISED_UNIT_BASE)
        .map(|identity| BoundUnitId::new(base | identity))
        .ok_or_else(|| FactRuntimeFailure::UnitIdentityCapacityExhausted { unit: key.clone(), source_ordinal }.into())
}

const UNIT_KIND_COUNT: u32 = 9;

/// The first identity for a unit that a revised snapshot adds. The first snapshot uses the identities below it.
const REVISED_UNIT_BASE: u32 = 1 << 30;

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
    use std::collections::{BTreeSet, HashMap};
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::sync::Mutex;

    use bray_bound_tree::{BoundUnitId, BoundUnitKey};
    use bray_syntax::{GeneratedSyntax, SyntaxTree};

    use super::{BoundUnitIdentityMap, ClaimedUnits, REVISED_UNIT_BASE, positioned_unit};
    use crate::fact::{FactQueryError, FactRuntimeFailure};
    use crate::test_support::callable_body_key;

    #[test]
    fn unknown_unit_source_retains_the_unit_key() {
        let key = callable_body_key(0);

        let identities = BoundUnitIdentityMap::default();

        let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unit_id(&identities, &key)))
            .expect_err("compiler invariant must panic");

        let message = bray_testing::panic_payload_text(panic.as_ref());

        assert!(message.contains("UnknownUnitSource"));
    }

    #[test]
    fn unit_identity_capacity_retains_source_ordinal_and_key() {
        let key = callable_body_key(1);

        let error = match positioned_unit(&key, 0, u32::MAX) {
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
            claimed: Mutex::new(ClaimedUnits {
                identities: HashMap::from_iter([(existing, BoundUnitId::new(0))]),
                used: BTreeSet::from([BoundUnitId::new(0)]),
            }),
            ..BoundUnitIdentityMap::default()
        };

        let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            identities.claim(&requested, || Ok(BoundUnitId::new(0)))
        }))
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
                .claimed
                .lock()
                .unwrap_or_else(|_| panic!("test identity map should begin available"));

            panic!("poison unit identity state");
        }));

        let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            identities.claim(&key, || Ok(BoundUnitId::new(0)))
        }))
        .expect_err("compiler invariant must panic");

        let message = bray_testing::panic_payload_text(panic.as_ref());

        assert!(message.contains("UnitIdentityStatePoisoned"));
    }

    #[test]
    fn a_revised_snapshot_keeps_the_identity_of_a_kept_unit() {
        let key = callable_body_key(5);
        let identities = claimed_units([(key.clone(), 7)]);

        assert_eq!(unit_id(&identities.updated(|_| true), &key), Ok(BoundUnitId::new(7)));
    }

    #[test]
    fn a_revised_snapshot_gives_other_units_an_identity_that_no_earlier_snapshot_used() {
        let key = callable_body_key(6);
        let first = claimed_units([(key.clone(), 7)]).updated(|_| false);

        assert_eq!(unit_id(&first, &key), Ok(BoundUnitId::new(REVISED_UNIT_BASE)));

        assert_eq!(
            unit_id(&first.updated(|_| false), &key),
            Ok(BoundUnitId::new(REVISED_UNIT_BASE + 1))
        );
    }

    fn claimed_units<const N: usize>(units: [(BoundUnitKey, u32); N]) -> BoundUnitIdentityMap {
        BoundUnitIdentityMap {
            claimed: Mutex::new(ClaimedUnits {
                used: units.iter().map(|(_, unit)| BoundUnitId::new(*unit)).collect(),
                identities: units.into_iter().map(|(key, unit)| (key, BoundUnitId::new(unit))).collect(),
            }),
            ..BoundUnitIdentityMap::default()
        }
    }

    fn unit_id(identities: &BoundUnitIdentityMap, key: &BoundUnitKey) -> Result<BoundUnitId, FactQueryError> {
        identities.unit_id(
            &GeneratedSyntax::new([], |_| unreachable!("no fragment exists")),
            || SyntaxTree::compilation_unit([]),
            key,
        )
    }
}
