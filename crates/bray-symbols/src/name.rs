use std::borrow::Borrow;
use std::sync::Arc;

use bray_base::NonEmptySharedStr;

/// A semantic symbol name, spelled as a Bray identifier.
///
/// Every name follows the identifier spelling that `bray_syntax::is_identifier` defines, whether
/// it comes from source, from the compiler or from a decoded package interface. Missing or
/// recovered names remain absent instead of being represented by an invalid name.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct SymbolName(NonEmptySharedStr);

impl SymbolName {
    /// Creates a name when `name` is spelled as an identifier.
    pub fn try_new(name: impl Into<Arc<str>>) -> Option<Self> {
        let name = name.into();

        if !bray_syntax::is_identifier(&name) {
            return None;
        }

        NonEmptySharedStr::try_new(name).map(Self)
    }

    /// Returns the canonical name text.
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

impl AsRef<str> for SymbolName {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl Borrow<str> for SymbolName {
    fn borrow(&self) -> &str {
        self.as_str()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::SymbolName;

    #[test]
    fn names_accept_only_identifier_spellings_and_reuse_shared_storage() {
        for invalid in [
            "",
            "two words",
            "line\nbreak",
            "bell\u{7}",
            "tick`",
            "_hidden",
            "a.b",
        ] {
            assert_eq!(SymbolName::try_new(invalid), None, "{invalid:?}");
        }

        let text: Arc<str> = Arc::from("item");

        let Some(name) = SymbolName::try_new(Arc::clone(&text)) else {
            panic!("an identifier is a valid symbol name");
        };

        assert_eq!(name.as_str(), "item");
    }

    /// The compiler-known catalog is the source of the names that the compiler makes itself.
    #[test]
    fn compiler_known_catalog_names_are_symbol_names() {
        use bray_compiler_known::{
            COMPILER_KNOWN_CATALOG, CatalogSurfaceElement, RecognizedStandardLibraryDeclarationIdentity,
        };

        for scope in COMPILER_KNOWN_CATALOG.recognized_standard_library_scopes() {
            let path = crate::ModulePathKey::try_new(scope.path().segments());

            assert!(path.is_ok(), "{:?}: {path:?}", scope.key());
        }

        for declaration in COMPILER_KNOWN_CATALOG.recognized_standard_library_declarations() {
            if let RecognizedStandardLibraryDeclarationIdentity::Name(name) = declaration.identity() {
                assert!(SymbolName::try_new(name.as_ref()).is_some(), "{:?}", declaration.key());
            }
        }

        for surface in COMPILER_KNOWN_CATALOG.declaration_surfaces() {
            for element in surface.elements() {
                if let CatalogSurfaceElement::Token(token) = element
                    && token.is_identifier()
                {
                    assert!(SymbolName::try_new(token.spelling()).is_some(), "{:?}", surface.surface());
                }
            }
        }
    }
}
