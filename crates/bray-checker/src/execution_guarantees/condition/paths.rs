use super::{ExecutionCondition, ExecutionConditionKind as K};
use bray_bound_tree::{BoundOperator, PathGuard};

impl ExecutionCondition {
    /// The condition that a path guard states.
    pub(crate) fn from_path_guard(guard: &PathGuard) -> Self {
        let operation = |operator, guards: &[PathGuard]| {
            Self::operation(operator, guards.iter().map(Self::from_path_guard).collect())
        };

        match guard {
            PathGuard::Path(path) => Self::new(K::JoinPath(*path)),
            PathGuard::Not(guard) => operation(BoundOperator::LogicalNot, std::slice::from_ref(guard.as_ref())),
            PathGuard::All(guards) => operation(BoundOperator::LogicalAnd, guards),
            PathGuard::Any(guards) => operation(BoundOperator::LogicalOr, guards),
        }
    }

    /// The path guard that states this condition, when it combines only path names.
    pub(crate) fn path_guard(&self) -> Option<PathGuard> {
        match self.kind() {
            K::JoinPath(path) => Some(PathGuard::Path(*path)),
            K::Operation(BoundOperator::LogicalNot, operands) => {
                let [operand] = operands.as_ref() else {
                    return None;
                };

                Some(!operand.path_guard()?)
            }
            // A conjunction is guarded by its parts on path names alone, which hold wherever all of it does.
            K::Operation(BoundOperator::LogicalAnd, operands) => {
                PathGuard::combine(true, operands.iter().filter_map(Self::path_guard))
            }
            K::Operation(BoundOperator::LogicalOr, operands) => {
                PathGuard::combine(false, operands.iter().map(Self::path_guard).collect::<Option<Vec<_>>>()?)
            }
            _ => None,
        }
    }
}
