use crate::DiagnosticName;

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
    package: DiagnosticName,
    version: DiagnosticName,
    product: DiagnosticName,
    product_kind: DiagnosticInterfaceProductKind,
    public_surface: DiagnosticName,
}

impl DiagnosticPackageInterfaceIdentity {
    /// Creates an exact package-interface identity.
    pub const fn new(
        package: DiagnosticName,
        version: DiagnosticName,
        product: DiagnosticName,
        product_kind: DiagnosticInterfaceProductKind,
        public_surface: DiagnosticName,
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
    pub const fn package(&self) -> &DiagnosticName {
        &self.package
    }

    /// Returns the package version.
    pub const fn version(&self) -> &DiagnosticName {
        &self.version
    }

    /// Returns the package-local product identity.
    pub const fn product(&self) -> &DiagnosticName {
        &self.product
    }

    /// Returns the product category.
    pub const fn product_kind(&self) -> DiagnosticInterfaceProductKind {
        self.product_kind
    }

    /// Returns the public-surface identity.
    pub const fn public_surface(&self) -> &DiagnosticName {
        &self.public_surface
    }
}

/// Exact dependency identity retained by implementation validation.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct DiagnosticInterfaceDependency {
    package: DiagnosticName,
    product: DiagnosticName,
    content: [u8; 32],
}

impl DiagnosticInterfaceDependency {
    /// Creates an exact dependency identity.
    pub const fn new(
        package: DiagnosticName,
        product: DiagnosticName,
        content: [u8; 32],
    ) -> Self {
        Self {
            package,
            product,
            content,
        }
    }

    /// Returns the dependency package identity.
    pub const fn package(&self) -> &DiagnosticName {
        &self.package
    }

    /// Returns the package-local dependency product identity.
    pub const fn product(&self) -> &DiagnosticName {
        &self.product
    }

    /// Returns the dependency semantic-content digest.
    pub const fn content(&self) -> &[u8; 32] {
        &self.content
    }
}
