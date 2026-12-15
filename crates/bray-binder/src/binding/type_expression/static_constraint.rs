use bray_diagnostics::DiagnosticResult;
use bray_symbols::{MemberLookupResult, TypeCondition, TypeData, TypeExpressionTemplate};
use bray_syntax::{ExpressionSyntax, StaticTypeOperandSyntax};

use super::core::TypeExpressionBinder;
use crate::BindingQueryResult;
use crate::lookup::ResolvedName;

impl<Upstream> TypeExpressionBinder<'_, Upstream> {
    /// Binds an operand that may denote a type in static constraint context.
    pub fn bind_static_type_operand(
        mut self,
        operand: &StaticTypeOperandSyntax,
    ) -> BindingQueryResult<Option<DiagnosticResult<TypeExpressionTemplate>>, Upstream> {
        let (syntax, is_type) = match operand {
            StaticTypeOperandSyntax::Type(syntax) => (syntax.clone(), true),
            StaticTypeOperandSyntax::Expression(expression) => {
                let Some(syntax) = expression.static_type_expression() else {
                    return Ok(None);
                };

                (syntax, false)
            }
        };

        self.check_cancellation()?;

        let ty = self.bind_type(&syntax)?;

        // What isn't a type after all can still be a value, unless its syntax says otherwise.
        if !is_type && let Some(ty) = ty.resolved_type() {
            let data = self.semantic_values.type_data(ty);

            if *data == TypeData::Error {
                return Ok(None);
            }
        }

        self.check_cancellation()?;

        Ok(Some(DiagnosticResult::new(ty, self.diagnostics)))
    }
}

impl<Upstream> TypeExpressionBinder<'_, Upstream> {
    /// Binds a whole item of a `with(...)` clause that states a type condition, such as `transferable<T>()`. Returns
    /// nothing for any other item.
    pub fn bind_type_condition(
        mut self,
        expression: &ExpressionSyntax,
    ) -> BindingQueryResult<Option<(TypeCondition, DiagnosticResult<TypeExpressionTemplate>)>, Upstream> {
        let Some((name, argument)) = expression.type_condition_constraint() else {
            return Ok(None);
        };

        let MemberLookupResult::Found(ResolvedName::Surface(symbol)) = self.bind_path(&name)? else {
            return Ok(None);
        };

        let Some(condition) = self
            .symbols
            .compiler_known_provider()
            .role_registry()
            .symbol_implementation(symbol)
            .and_then(TypeCondition::of_implementation)
        else {
            return Ok(None);
        };

        self.check_cancellation()?;

        let ty = self.bind_type(&argument)?;

        Ok(Some((condition, DiagnosticResult::new(ty, self.diagnostics))))
    }
}
