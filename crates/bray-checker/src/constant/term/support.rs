use bray_bound_tree::{BoundExpressionId, ExpressionTypeStatus};
use bray_compiler_known::IntegerRepresentation;
use bray_diagnostics::DiagnosticConstantOperation;
use bray_symbols::{
    ConstantTermData, ConstantTermId, ConstantValueData, ConstantValueId, ConstantValueKind, TypeData, TypeId,
};

use crate::CheckerRequestContext;
use crate::constant::diagnostic::ConstantDiagnostic;
use crate::constant::literal::ConstantLiteralError;
use crate::constant::operation::ConstantOperationError;

use super::engine::TermBuilder;

impl<'view, 'input, 'types, C> TermBuilder<'view, 'input, 'types, C>
where
    C: CheckerRequestContext + ?Sized,
{
    pub(super) fn expression_type(&self, expression: BoundExpressionId) -> Result<TypeId, TermFailure> {
        let Some(result) = self.input.expression_types().expression(expression) else {
            panic!(
                "The selected expression has no checked type. in expression_type, expression: {:?}",
                expression
            );
        };

        if result.status() == ExpressionTypeStatus::Recovered {
            return Err(TermFailure::invalid_expression(expression));
        }

        Ok(result.ty())
    }

    pub(super) fn recovery_value(&self, ty: TypeId) -> ConstantValueId {
        self.request
            .semantic_values()
            .intern_error_constant_value(ty)
            .unwrap_or_else(|error| panic!("recovery_value must satisfy its checked construction contract: {error:?}"))
    }

    pub(super) fn recovery_term(&self, ty: TypeId) -> ConstantTermId {
        let value = self.recovery_value(ty);

        self.request
            .semantic_values()
            .intern_constant_term(ConstantTermData::Value(value))
            .unwrap_or_else(|error| panic!("recovery_term must satisfy its checked construction contract: {error:?}"))
    }

    pub(super) fn intern_value(&self, ty: TypeId, kind: ConstantValueKind) -> ConstantValueId {
        self.request
            .semantic_values()
            .intern_constant_value(ConstantValueData::new(ty, kind))
            .unwrap_or_else(|error| panic!("intern_value must satisfy its checked construction contract: {error:?}"))
    }

    pub(super) fn intern_value_term(&self, ty: TypeId, kind: ConstantValueKind) -> ConstantTermId {
        let value = self.intern_value(ty, kind);

        self.intern_term(ConstantTermData::Value(value))
    }

    pub(super) fn intern_term(&self, data: ConstantTermData) -> ConstantTermId {
        self.request
            .semantic_values()
            .intern_constant_term(data)
            .unwrap_or_else(|error| panic!("intern_term must satisfy its checked construction contract: {error:?}"))
    }

    pub(super) fn adapt_nullable_present(
        &self,
        term: ConstantTermId,
        source_type: TypeId,
        target_type: TypeId,
    ) -> Result<ConstantTermId, TermFailure> {
        if source_type == target_type {
            return Ok(term);
        }

        if self.term_value(term).is_some_and(|value| {
            matches!(
                self.request.semantic_values().constant_value_data(value).kind(),
                ConstantValueKind::Error
            )
        }) {
            return Ok(self.recovery_term(target_type));
        }

        let target = self.request.semantic_values().type_data(target_type);

        if !matches!(target, TypeData::Nullable(contained) if *contained == source_type) {
            let values = self.request.semantic_values();

            let extent = |ty| match values.type_data(ty) {
                TypeData::Array { length, .. } => Some(values.constant_term_data(*length)),
                _ => None,
            };

            panic!(
                "nullable adaptation must contain source type {source_type:?} ({:?}), target type {target_type:?} ({target:?}), source extent: {:?}, target extent: {:?}",
                values.type_data(source_type),
                extent(source_type),
                extent(target_type)
            );
        }

        match self.term_value(term) {
            Some(value) => Ok(self.intern_value_term(target_type, ConstantValueKind::NullablePresent(value))),
            None => Ok(self.intern_term(ConstantTermData::NullablePresent(term))),
        }
    }

    pub(super) fn term_value(&self, term: ConstantTermId) -> Option<ConstantValueId> {
        let data = self.request.semantic_values().constant_term_data(term);

        match data {
            ConstantTermData::Typed { term, .. } => self.term_value(*term),
            ConstantTermData::Value(value) => Some(*value),
            ConstantTermData::IntegerLiteral { .. }
            | ConstantTermData::CallableArgument(_)
            | ConstantTermData::Parameter(_)
            | ConstantTermData::TargetProperty(_)
            | ConstantTermData::Unary { .. }
            | ConstantTermData::Binary { .. }
            | ConstantTermData::Conversion { .. }
            | ConstantTermData::VariantTest { .. }
            | ConstantTermData::NullablePresent(_)
            | ConstantTermData::Tuple(_)
            | ConstantTermData::RepeatedArray { .. }
            | ConstantTermData::Array(_)
            | ConstantTermData::Product(_)
            | ConstantTermData::Union { .. }
            | ConstantTermData::DefinitionApplication { .. }
            | ConstantTermData::TraitConstant { .. }
            | ConstantTermData::Call { .. }
            | ConstantTermData::DefaultValue { .. }
            | ConstantTermData::PredicateCall { .. }
            | ConstantTermData::Projection(_)
            | ConstantTermData::Unnamed { .. }
            | ConstantTermData::Every { .. }
            | ConstantTermData::Position { .. }
            | ConstantTermData::Code(_) => None,
        }
    }

    pub(super) fn closed_value(
        &self,
        term: ConstantTermId,
        expression: BoundExpressionId,
    ) -> Result<ConstantValueId, TermFailure> {
        self.term_value(term).ok_or_else(|| TermFailure::invalid_expression(expression))
    }

    /// Returns the target pointer width and records that the result depends on it.
    pub(super) fn pointer_width_bits(&self) -> std::num::NonZeroU16 {
        self.budget.pointer_width_bits(self.request.context())
    }

    pub(super) fn target_integer_width(
        &self,
        representation: Option<bray_compiler_known::RepresentationRole>,
    ) -> std::num::NonZeroU16 {
        if representation.is_some_and(|role| {
            matches!(
                role.integer_representation(),
                Some(IntegerRepresentation::TargetSigned | IntegerRepresentation::TargetUnsigned)
            )
        }) {
            return self.pointer_width_bits();
        }

        std::num::NonZeroU16::MIN
    }

    pub(super) fn observe_cancellation(&self) -> Result<(), TermFailure> {
        if self.request.is_cancelled() {
            Err(TermFailure::Cancelled)
        } else {
            Ok(())
        }
    }
}

pub(in crate::constant) enum TermFailure {
    Cancelled,
    Upstream,
    Source {
        expression: BoundExpressionId,
        diagnostic: ConstantDiagnostic,
    },
}

impl TermFailure {
    pub(super) const fn invalid_expression(expression: BoundExpressionId) -> Self {
        Self::Source {
            expression,
            diagnostic: ConstantDiagnostic::InvalidExpression(None),
        }
    }

    pub(super) const fn literal(expression: BoundExpressionId, error: ConstantLiteralError) -> Self {
        Self::Source {
            expression,
            diagnostic: ConstantDiagnostic::Literal(error),
        }
    }

    pub(super) const fn operation(
        expression: BoundExpressionId,
        operation: DiagnosticConstantOperation,
        error: ConstantOperationError,
    ) -> Self {
        Self::Source {
            expression,
            diagnostic: ConstantDiagnostic::operation(operation, error),
        }
    }
}
