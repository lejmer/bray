mod context;
mod error;
mod provider;

pub use context::{BindingQueryContext, InherentTypeMemberLookup};
pub use error::{BindingQueryError, BindingQueryResult};
pub use provider::{BindingSymbolQueryEvaluator, SymbolQueryErrorProvider, SymbolQueryProvider};

#[cfg(test)]
pub(crate) mod test_support;
