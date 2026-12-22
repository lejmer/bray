use bray_bound_tree::{BoundExpression, BoundStructuredExpressionKind, BoundUnit};
use bray_checker::contract_argument_names;
use bray_lowering::BoundsReports;
use bray_symbols::{CallableParameterName, ConstantBinaryOperation, ConstantTermData, SymbolOrdinal};

use crate::compilation::Compilation;
use crate::fact::{CancellationToken, FactQueryError};

impl Compilation {
    /// Returns what failed checks of the indexes and slice ranges of a unit report, or `None` if the unit has no such
    /// checks.
    pub(super) fn lowering_bounds_reports(
        &self,
        unit: &BoundUnit,
        cancellation: &CancellationToken,
    ) -> Result<Option<BoundsReports>, FactQueryError> {
        // Only a unit that runs can check something.
        let runs = unit.key().kind().uses_machine_arithmetic() || unit.key().is_static_initializer();

        let selects = |expression: &BoundExpression| {
            matches!(
                expression,
                BoundExpression::Structured(selected) if matches!(
                    selected.kind(),
                    BoundStructuredExpressionKind::ElementIndex | BoundStructuredExpressionKind::SliceIndex
                )
            )
        };

        if !runs || !unit.tree().expressions().any(|(_, expression)| selects(expression)) {
            return Ok(None);
        }

        Ok(Some(BoundsReports {
            index: self.bounds_report(ConstantBinaryOperation::Less, ["index", "length"], cancellation)?,
            start: self.bounds_report(ConstantBinaryOperation::LessOrEqual, ["start", "end"], cancellation)?,
            end: self.bounds_report(ConstantBinaryOperation::LessOrEqual, ["end", "length"], cancellation)?,
        }))
    }

    /// Returns the report that a comparison of two named numbers doesn't hold.
    fn bounds_report(
        &self,
        operation: ConstantBinaryOperation,
        names: [&str; 2],
        cancellation: &CancellationToken,
    ) -> Result<bray_symbols::ConstantValueId, FactQueryError> {
        let values = self.semantic_value_store()?;
        let input = |position| ConstantTermData::CallableArgument(SymbolOrdinal::new(position));

        let left = values.intern_constant_term(input(0))?;
        let right = values.intern_constant_term(input(1))?;
        let condition = values.intern_constant_term(ConstantTermData::Binary { operation, left, right })?;

        let names = names.map(|name| CallableParameterName::try_new(name).expect("a report names its numbers"));

        self.condition_report(condition, &contract_argument_names(false, &names), cancellation)
    }
}
