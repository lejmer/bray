#[cfg(test)]
mod declaration;
mod publication;
mod recursion;
mod source;

// rust-style: allow(separate-test-module, reason = "the tests compile whole programs to check source, unit and unused diagnostics together")
#[cfg(test)]
mod tests;
mod unit;
mod unread;
mod unused;

pub(super) use publication::SemanticDiagnosticPublication;
pub(super) use source::{
    diagnostic_interface_symbol_reference, diagnostic_product_kind, labeled_source_diagnostic, source_diagnostic,
    symbol_diagnostic_identity,
};
pub(super) use unit::UnitDiagnosticOrder;
