pub(in crate::compilation) use diagnostics::without_follow_on_type_errors;
pub(in crate::compilation) use expression::ExpressionCheck;

mod diagnostics;
mod evaluation;
mod expression;

#[cfg(test)]
mod tests;
