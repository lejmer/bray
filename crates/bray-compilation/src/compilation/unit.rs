mod behavior;
mod declaration;
mod memory;
mod query;
mod reference;
mod static_reference;
mod storage;
mod support;
mod syntax_index;
mod view;

pub(in crate::compilation) use declaration::DeclaredUnitIndex;
pub(in crate::compilation) use query::{ExpressionCheck, without_follow_on_type_errors};
pub(in crate::compilation) use support::{expression_candidates_in_syntax, map_binding_error};
pub(in crate::compilation) use syntax_index::SemanticSyntaxIndex;

pub use view::{ExpressionTypesView, LiteralValuesView, SemanticSelectionsView};
