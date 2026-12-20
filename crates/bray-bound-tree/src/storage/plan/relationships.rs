use super::StoragePlan;
use crate::{StorageAccessId, StorageIdentity, StorageIdentityId, StoragePath, StorageProjection, StorageRelationship};

impl StorageProjection {
    /// Compares two projection paths within the same physical storage root.
    pub fn relationship(left: &[StorageProjection], right: &[StorageProjection]) -> StorageRelationship {
        for (left, right) in left.iter().zip(right) {
            if left == right {
                continue;
            }

            return if projections_are_disjoint(*left, *right) {
                StorageRelationship::Disjoint
            } else {
                StorageRelationship::PotentiallyOverlapping
            };
        }

        if left == right {
            StorageRelationship::Identical
        } else {
            StorageRelationship::PotentiallyOverlapping
        }
    }
}

fn projections_are_disjoint(left: StorageProjection, right: StorageProjection) -> bool {
    match (left, right) {
        (StorageProjection::ProductField(left), StorageProjection::ProductField(right)) => left != right,
        (StorageProjection::TupleElement(left), StorageProjection::TupleElement(right))
        | (StorageProjection::ElementFromStart(left), StorageProjection::ElementFromStart(right))
        | (StorageProjection::ElementFromEnd(left), StorageProjection::ElementFromEnd(right)) => left != right,
        (
            StorageProjection::ActiveUnionPayloadField { variant: left_variant, field: left_field },
            StorageProjection::ActiveUnionPayloadField { variant: right_variant, field: right_field },
        ) => left_variant != right_variant || left_field != right_field,
        _ => false,
    }
}

impl StoragePlan {
    /// Returns the proven overlap relationship between two evaluated accesses.
    pub fn relationship(&self, left: StorageAccessId, right: StorageAccessId) -> StorageRelationship {
        let (Some(left), Some(right)) = (self.resolved_access(left), self.resolved_access(right)) else {
            return StorageRelationship::Error;
        };

        if left == right {
            return StorageRelationship::Identical;
        }

        // A retained borrow can cover broad source storage while its own fields remain disjoint.
        if left.logical.root == right.logical.root
            && StorageProjection::relationship(&left.logical.projections, &right.logical.projections)
                == StorageRelationship::Disjoint
        {
            return StorageRelationship::Disjoint;
        }

        let mut relationship = None;

        for left in left.paths.iter() {
            for right in right.paths.iter() {
                let current = self.path_relationship(left, right);

                relationship = Some(match relationship {
                    None => current,
                    Some(previous) if previous == current => previous,
                    Some(_) => StorageRelationship::PotentiallyOverlapping,
                });
            }
        }

        relationship.unwrap_or(StorageRelationship::Error)
    }

    /// Compares stored values without following the source dependencies of retained borrows.
    pub fn value_relationship(&self, left: StorageAccessId, right: StorageAccessId) -> StorageRelationship {
        let (Some(left), Some(right)) = (self.resolved_access(left), self.resolved_access(right)) else {
            return StorageRelationship::Error;
        };

        if matches!(self.identity(left.logical.root), Some(StorageIdentity::Static(_)))
            && matches!(self.identity(right.logical.root), Some(StorageIdentity::Static(_)))
        {
            self.path_relationship(&left.logical, &right.logical)
        } else {
            left.logical.relationship(&right.logical)
        }
    }

    fn roots_are_proven_disjoint(&self, left: StorageIdentityId, right: StorageIdentityId) -> bool {
        let (Some(left), Some(right)) = (self.identity(left), self.identity(right)) else {
            return false;
        };

        if let (StorageIdentity::Static(left), StorageIdentity::Static(right)) = (&left, &right) {
            return !left.may_share_instance(right);
        }

        left.owns_slot() || right.owns_slot()
    }

    /// Compares an evaluated access with a separately resolved physical path.
    pub fn relationship_to_path(&self, access: StorageAccessId, path: &StoragePath) -> StorageRelationship {
        let Some(resolved) = self.resolved_access(access) else {
            return StorageRelationship::Error;
        };

        if resolved.logical.root == path.root {
            return StorageProjection::relationship(&resolved.logical.projections, &path.projections);
        }

        // An unresolved source alias retains its conservative overlap set. This
        // relationship does not establish a physical target or initialization.
        if let Some(source) = path.access_id(self) {
            return self.relationship(access, source);
        }

        let mut relationships = resolved.paths.iter().map(|candidate| self.path_relationship(candidate, path));

        let Some(first) = relationships.next() else {
            return StorageRelationship::Error;
        };

        if relationships.all(|relationship| relationship == first) {
            first
        } else {
            StorageRelationship::PotentiallyOverlapping
        }
    }

    /// Compares physical paths, retaining possible overlap between external roots.
    pub fn path_relationship(&self, left: &StoragePath, right: &StoragePath) -> StorageRelationship {
        if left.root != right.root {
            return if self.roots_are_proven_disjoint(left.root, right.root) {
                StorageRelationship::Disjoint
            } else {
                StorageRelationship::PotentiallyOverlapping
            };
        }

        StorageProjection::relationship(&left.projections, &right.projections)
    }
}
