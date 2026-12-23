//! Finds values that the body stores in memory that they own themselves.

use bray_bound_tree::CheckedMemoryOperationKind;
use bray_ir::{MirOperand, MirOperationKind};
use bray_symbols::{SemanticValueStoreError, TypeId};

use super::model::TrustedConditions;
use crate::ExecutionCondition;
use crate::flow::accesses::source;
use crate::flow::dataflow::BodyLocation;
use crate::flow::known::changes::{MemoryChange, MemoryChangeKind};
use crate::flow::known::origins::{Origin, Origins};
use crate::flow::unproven::UnprovenValue;
use crate::execution_guarantees::Dependence;
use crate::execution_guarantees::parts::follow;

impl TrustedConditions<'_, '_> {
    /// Returns what the types of values require of memory that no value in there needs cleanup, where the body stores the
    /// value itself in that memory. The body doesn't have the value afterwards, so no later use of it needs the proof.
    pub(super) fn stored_in_own_memory(&self) -> Result<Vec<UnprovenValue>, SemanticValueStoreError> {
        let mut found: Vec<UnprovenValue> = Vec::new();

        let mut steps = self.steps.iter().collect::<Vec<_>>();

        steps.sort_unstable_by_key(|(location, _)| **location);

        for (location, step) in steps {
            for change in &step.changes {
                let Some((value, ty)) = self.stored_value(*location, change) else {
                    continue;
                };

                for unproven in self.broken_by_storing(*location, change, &value, ty)? {
                    if !unproven.adds_to(&mut found) {
                        found.push(unproven);
                    }
                }
            }
        }

        Ok(found)
    }

    /// Returns the value that a change stores through a pointer, unless its type needs no cleanup.
    fn stored_value(&self, location: BodyLocation, change: &MemoryChange) -> Option<(ExecutionCondition, TypeId)> {
        let MemoryChangeKind::Store(ty) = change.kind else {
            return None;
        };

        if self.premises.trusted.plain.contains(&ty) {
            return None;
        }

        let BodyLocation::Operation(operation) = location else {
            return None;
        };

        let MirOperationKind::Memory(memory) = self.premises.operation(operation).kind() else {
            return None;
        };

        // A copy only names the memory that its values come from.
        let stored: &MirOperand = match memory.kind() {
            CheckedMemoryOperationKind::Write { .. }
            | CheckedMemoryOperationKind::VolatileWrite { .. }
            | CheckedMemoryOperationKind::UninitWrite { .. } => memory.operands().get(1)?,
            _ => return None,
        };

        Some((self.premises.terms.operand_at(location, stored), ty))
    }

    /// Returns what the parts of a stored value require of the memory that a change stores it in. A pointer that has
    /// nothing to do with the value could lead there too, but only one that the body got from where it got the value's
    /// own pointer says so.
    fn broken_by_storing(
        &self,
        location: BodyLocation,
        change: &MemoryChange,
        value: &ExecutionCondition,
        ty: TypeId,
    ) -> Result<Vec<UnprovenValue>, SemanticValueStoreError> {
        let mut found = Vec::new();

        for (path, ty) in self.premises.required_parts(ty) {
            let part = follow(value, &path);
            let requirement = &self.premises.clauses.types[&ty];

            for condition in requirement.known_trusted() {
                let is_broken = self.required_of(condition, &part)?.iter().any(|required| {
                    self.requirement_claims(&part, required).iter().any(|claim| {
                        claim.dependence == Dependence::Cleanup
                            && claim
                                .memory
                                .intersection(&change.changed)
                                .any(|origin| !matches!(origin, Origin::Outside | Origin::Anywhere))
                            && claim.ends_at(change, &Origins::new(), &[], &self.premises.trusted.plain)
                    })
                });

                if is_broken {
                    found.push(UnprovenValue {
                        change: source(self.premises.unit, location),
                        required_at: None,
                        declaration: requirement.declaration,
                        condition: Some(condition),
                        trusted: true,
                        is_only_reached: false,
                    });
                }
            }
        }

        Ok(found)
    }
}
