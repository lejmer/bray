use super::model::{AnalysisOperationId, StorageFlow, StorageFlowBuildError};
use crate::{BoundExpressionId, StorageAccessPlan, StoragePlan};

/// An evaluated storage route whose exact origin is retained for functional state interpretation.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum StorageStateTarget {
    /// A planned access at its exact evaluation site.
    Access(StorageAccessPlan),
    /// A source assignment destination.
    Assignment(BoundExpressionId),
    /// The destination of a checked scalar or aggregate memory write.
    MemoryWrite(BoundExpressionId),
    /// The source of a checked move from initialized raw storage.
    MemoryRead(BoundExpressionId),
    /// The referent of an actual mutable formal input.
    Input {
        /// The exact selected invocation.
        invocation: crate::BoundExecutionSite,
        /// Its receiver-first input ordinal.
        ordinal: bray_symbols::SymbolOrdinal,
    },
}

impl StorageStateTarget {
    /// Returns the operation that established this destination.
    pub fn occurrence(self) -> crate::BoundExecutionSite {
        match self {
            Self::Assignment(expression) | Self::MemoryWrite(expression) | Self::MemoryRead(expression) => {
                expression.into()
            }
            Self::Access(plan) => plan.occurrence(),
            Self::Input { invocation, .. } => invocation,
        }
    }
}

impl StorageFlow {
    /// Publishes exact-operation origins, including reached operations without a definite target.
    pub fn with_state_targets(
        mut self,
        targets: std::collections::BTreeMap<
            ((StorageStateTarget, AnalysisOperationId), crate::StorageOutcomeRows),
            Option<crate::StorageTarget>,
        >,
    ) -> Result<Self, StorageFlowBuildError> {
        if targets.iter().any(|(((destination, operation), _), access)| {
            destination.occurrence().node().unit() != self.unit
                || operation.unit() != self.unit
                || access.as_ref().is_some_and(|access| !access.is_valid_for(self.unit))
        }) {
            return Err(StorageFlowBuildError::ForeignUnit);
        }

        self.state_targets = super::capture::OperationOutcomes::group(targets, |target, incoming| {
            if target != incoming {
                *target = None;
            }
        });

        Ok(self)
    }

    /// Returns the actual target agreed by the selected outcomes of this graph operation.
    pub fn operation_target(
        &self,
        operation: AnalysisOperationId,
        target: StorageStateTarget,
        selection: Option<&crate::StorageOutcomeRows>,
    ) -> Option<&crate::StorageTarget> {
        self.state_targets.get(&(target, operation))?.common_for(selection)?.as_ref()
    }

    fn common_target(&self, target: StorageStateTarget) -> Option<&crate::StorageTarget> {
        let first = (target, AnalysisOperationId::new(self.unit, 0));
        let last = (target, AnalysisOperationId::new(self.unit, u32::MAX));

        let mut reached = self
            .state_targets
            .range(first..=last)
            .map(|(_, value)| value.combined().as_ref());

        let target = reached.next().flatten()?;

        reached.all(|value| value == Some(target)).then_some(target)
    }

    /// Returns the resolved origin established for an assignment, including borrowed referents.
    pub fn assignment_target(&self, expression: BoundExpressionId) -> Option<&crate::StorageTarget> {
        self.common_target(StorageStateTarget::Assignment(expression))
    }

    /// Returns an access's actual storage origin agreed across all reachable evaluations.
    pub fn access_target(&self, plan: StorageAccessPlan) -> Option<&crate::StorageTarget> {
        self.common_target(StorageStateTarget::Access(plan))
    }

    /// Returns a mutable input's referent agreed by all reachable evaluations of the invocation.
    pub fn invocation_input_target(
        &self,
        invocation: crate::BoundExecutionSite,
        ordinal: bray_symbols::SymbolOrdinal,
    ) -> Option<&crate::StorageTarget> {
        self.common_target(StorageStateTarget::Input { invocation, ordinal })
    }

    /// Returns an invocation-owned inline component whose assignment cannot affect its caller.
    /// References, allocations, slices and protected payloads retain their separate authority.
    pub fn confined_assignment(
        &self,
        storage: &StoragePlan,
        expression: BoundExpressionId,
    ) -> Option<&crate::StoragePath> {
        let path = self.assignment_target(expression)?.storage_path()?;

        (storage.identity(path.root)?.is_invocation_owned(self.kind) && path.is_inline()).then_some(path)
    }
}

#[cfg(test)]
mod tests {
    use super::{StorageFlow, StorageFlowBuildError};
    use crate::{BoundExpressionId, BoundUnitId, BoundUnitKind, StorageIdentityId};

    #[test]
    fn derived_paths_reject_foreign_projection_occurrences() {
        let unit = BoundUnitId::new(6);
        let expression = BoundExpressionId::from_slot(unit, 0);

        let target = crate::StoragePath {
            root: StorageIdentityId::from_slot(unit, 0),
            projections: [crate::StorageProjection::Element(
                BoundExpressionId::from_slot(BoundUnitId::new(7), 0),
            )]
            .into(),
        };

        let flow = StorageFlow::try_new(unit, BoundUnitKind::CallableBody, [], [], [], [], false)
            .expect("fixture storage flow must be valid");

        assert_eq!(
            flow.with_state_targets(
                [(
                    (
                        (
                            super::StorageStateTarget::Assignment(expression),
                            super::AnalysisOperationId::new(unit, 0)
                        ),
                        Default::default()
                    ),
                    Some(crate::StorageTarget::storage(target)),
                )]
                .into()
            ),
            Err(StorageFlowBuildError::ForeignUnit)
        );
    }

    #[test]
    fn assignment_publication_retains_borrowed_origins_and_checks_their_selectors() {
        let unit = BoundUnitId::new(6);
        let expression = BoundExpressionId::from_slot(unit, 0);

        for selector_unit in [unit, BoundUnitId::new(7)] {
            let target = crate::StorageTarget {
                previous: false,
                origin: crate::StorageOrigin::Entry {
                    reference: crate::StoragePath::root(StorageIdentityId::from_slot(unit, 0)),
                    layer: 1,
                    projections: [crate::StorageProjection::Element(
                        BoundExpressionId::from_slot(selector_unit, 0),
                    )]
                    .into(),
                    kind: bray_symbols::DependencyReferenceKind::Address,
                },
            };

            let flow = StorageFlow::try_new(unit, BoundUnitKind::CallableBody, [], [], [], [], false)
                .expect("fixture storage flow must be valid");

            let access = super::StorageStateTarget::Assignment(expression);
            let selected = super::AnalysisOperationId::new(unit, 0);
            let copied = super::AnalysisOperationId::new(unit, 1);

            let rows = |row| crate::StorageOutcomeRows { rows: Some([row].into()), ..Default::default() };

            let published = flow.with_state_targets(
                [
                    (((access, selected), rows(0)), Some(target.clone())),
                    (((access, selected), rows(1)), None),
                    (((access, copied), Default::default()), None),
                ]
                .into(),
            );

            if selector_unit == unit {
                let published = published.expect("fixture assignment targets belong to the unit");

                assert_eq!(published.operation_target(selected, access, Some(&rows(0))), Some(&target));

                assert!(published.operation_target(selected, access, Some(&rows(1))).is_none());
                assert!(published.operation_target(selected, access, None).is_none());
                assert!(published.operation_target(copied, access, None).is_none());

                assert!(
                    published.assignment_target(expression).is_none(),
                    "one exact operation cannot establish the whole source site's target"
                );
            } else {
                assert_eq!(published, Err(StorageFlowBuildError::ForeignUnit));
            }
        }
    }
}
