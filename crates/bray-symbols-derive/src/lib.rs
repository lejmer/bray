//! Derives the one ID traversal of a `bray-symbols` semantic value.

mod expand;

/// Derives `SemanticValue` for a semantic value type defined in `bray-symbols`.
///
/// A type may have one generic parameter, its ID space. Fields of the form `I::Kind` are
/// IDs of that kind. A field of `Arc<[T]>` marked `#[semantic(set)]` holds a sorted
/// deduplicated set. For nested slices, the attribute marks the innermost slice.
// rust-style: allow(non-thin-lib-root, reason = "Rust requires derive macros to be defined at the crate root")
#[proc_macro_derive(SemanticValue, attributes(semantic))]
pub fn derive_semantic_value(input: proc_macro::TokenStream) -> proc_macro::TokenStream {
    let input = syn::parse_macro_input!(input as syn::DeriveInput);

    expand::semantic_value(&input).unwrap_or_else(syn::Error::into_compile_error).into()
}
