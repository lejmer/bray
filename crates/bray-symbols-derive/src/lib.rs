//! Derives the one ID traversal of a `bray-symbols` semantic value.

mod expand;

/// Derives `SemanticValue` for a semantic value type defined in `bray-symbols`.
///
/// A type may have one generic parameter, its ID space. Fields of the form `I::Kind` are
/// IDs of that kind. A field of `Arc<[T]>` marked `#[semantic(set)]` holds a sorted
/// deduplicated set. For nested slices, including slices inside tuple elements, the attribute
/// marks the innermost slice.
///
/// Each enum variant names its wire tag with `#[semantic(tag = N)]`, starting at 1. The tags
/// define the encoding, so variants may be reordered or added without changing existing values.
///
/// On the type, `#[semantic(family = Name)]` names the `SemanticFamily` whose field reports a
/// decoding failure inside the value, and `#[semantic(recursive)]` marks a type that nests
/// values of its own type, so a bounded decoder counts its nesting depth.
/// `#[semantic(check = method)]` names a `fn(&self) -> Result<(), DiagnosticSemanticValueDefect>`
/// that every decoded value must pass. Decoding reports the returned defect, so later stages can
/// rely on the value.
///
/// A type whose parameters are roles rather than one ID space, such as a type the checker also
/// instantiates with its own storage types, names its semantic instantiation with
/// `#[semantic(instance(Param = Type, ...))]`. The arguments refer to the ID space as `I`, and
/// only that instantiation is a semantic value.
// rust-style: allow(non-thin-lib-root, reason = "Rust requires derive macros to be defined at the crate root")
#[proc_macro_derive(SemanticValue, attributes(semantic))]
pub fn derive_semantic_value(input: proc_macro::TokenStream) -> proc_macro::TokenStream {
    let input = syn::parse_macro_input!(input as syn::DeriveInput);

    expand::semantic_value(&input)
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}
