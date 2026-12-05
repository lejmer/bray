use crate::DiagnosticSnippet;

/// Product category retained by a package-interface identity.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum DiagnosticInterfaceProductKind {
    /// Reusable library product.
    Library,
    /// Executable product.
    Executable,
    /// Test product.
    Test,
}

impl DiagnosticInterfaceProductKind {
    /// Returns the stable machine key for this product category.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Library => "library",
            Self::Executable => "executable",
            Self::Test => "test",
        }
    }
}

/// Exact package-interface identity retained by implementation validation.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct DiagnosticPackageInterfaceIdentity {
    package: DiagnosticSnippet,
    version: DiagnosticSnippet,
    product: DiagnosticSnippet,
    product_kind: DiagnosticInterfaceProductKind,
    public_surface: DiagnosticSnippet,
}

impl DiagnosticPackageInterfaceIdentity {
    /// Creates an exact package-interface identity.
    pub const fn new(
        package: DiagnosticSnippet,
        version: DiagnosticSnippet,
        product: DiagnosticSnippet,
        product_kind: DiagnosticInterfaceProductKind,
        public_surface: DiagnosticSnippet,
    ) -> Self {
        Self {
            package,
            version,
            product,
            product_kind,
            public_surface,
        }
    }

    /// Returns the package identity.
    pub const fn package(&self) -> &DiagnosticSnippet {
        &self.package
    }

    /// Returns the package version.
    pub const fn version(&self) -> &DiagnosticSnippet {
        &self.version
    }

    /// Returns the package-local product identity.
    pub const fn product(&self) -> &DiagnosticSnippet {
        &self.product
    }

    /// Returns the product category.
    pub const fn product_kind(&self) -> DiagnosticInterfaceProductKind {
        self.product_kind
    }

    /// Returns the public-surface identity.
    pub const fn public_surface(&self) -> &DiagnosticSnippet {
        &self.public_surface
    }
}

/// Exact dependency identity retained by implementation validation.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct DiagnosticInterfaceDependency {
    package: DiagnosticSnippet,
    product: DiagnosticSnippet,
    content: [u8; 32],
}

impl DiagnosticInterfaceDependency {
    /// Creates an exact dependency identity.
    pub const fn new(
        package: DiagnosticSnippet,
        product: DiagnosticSnippet,
        content: [u8; 32],
    ) -> Self {
        Self {
            package,
            product,
            content,
        }
    }

    /// Returns the dependency package identity.
    pub const fn package(&self) -> &DiagnosticSnippet {
        &self.package
    }

    /// Returns the package-local dependency product identity.
    pub const fn product(&self) -> &DiagnosticSnippet {
        &self.product
    }

    /// Returns the dependency semantic-content digest.
    pub const fn content(&self) -> &[u8; 32] {
        &self.content
    }
}
