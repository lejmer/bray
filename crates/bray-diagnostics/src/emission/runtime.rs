/// One locale-neutral field retained by a compiler query-runtime failure.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct DiagnosticFailureField {
    name: &'static str,
    value: DiagnosticFailureValue,
}

impl DiagnosticFailureField {
    /// Creates one named locale-neutral field for a structured compiler failure.
    pub fn new(name: &'static str, value: DiagnosticFailureValue) -> Self {
        Self { name, value }
    }

    /// Returns the stable machine-readable field name.
    pub const fn name(&self) -> &'static str {
        self.name
    }

    /// Returns the typed field value retained from the leaf failure.
    pub const fn value(&self) -> &DiagnosticFailureValue {
        &self.value
    }
}

/// Locale-neutral value retained by a compiler query-runtime failure.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum DiagnosticFailureValue {
    ArtifactDigest(crate::DiagnosticArtifactDigest),
    Boolean(bool),
    Count(u64),
    Identity([u8; 32]),
    IdentityList(Box<[[u8; 32]]>),
    /// Exact nested evaluation failure retained without hashing its payload.
    Evaluation(Box<super::DiagnosticEmissionEvaluationFailure>),
    ExternalToolExit(crate::DiagnosticExternalToolExit),
    /// Exact package-interface declaration identity.
    InterfaceSymbolIdentity(crate::DiagnosticInterfaceSymbolIdentity),
    /// Exact package-interface symbol graph problem.
    InterfaceSymbolGraphProblem(crate::DiagnosticInterfaceSymbolGraphProblem),
    /// Exact package-interface validation failure.
    InterfaceValidationFailure(crate::DiagnosticInterfaceValidationFailure),
    IoErrorKind(crate::DiagnosticIoErrorKind),
    /// Exact message reported by the host or an external library.
    Foreign(crate::DiagnosticForeignText),
    /// Stable compiler-defined machine key.
    Key(&'static str),
    /// Ordered stable compiler-defined machine keys.
    KeyList(Box<[&'static str]>),
    /// Source name or project identity.
    Name(crate::DiagnosticName),
    /// Ordered source names or project identities.
    NameList(Box<[crate::DiagnosticName]>),
    Natural(u128),
    /// Ordered natural numbers.
    NaturalList(Box<[u128]>),
    Path(std::path::PathBuf),
    Signed(i64),
}

/// Exact compiler query-runtime failure exposed at a diagnostic boundary.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct DiagnosticFactRuntimeFailure {
    reason: &'static str,
    context: Box<[DiagnosticFailureField]>,
}

impl DiagnosticFactRuntimeFailure {
    /// Creates one exact query-runtime failure with its stable reason and typed context.
    pub fn new(reason: &'static str, context: impl Into<Box<[DiagnosticFailureField]>>) -> Self {
        Self {
            reason,
            context: context.into(),
        }
    }

    /// Returns the stable machine-readable leaf reason.
    pub const fn reason(&self) -> &'static str {
        self.reason
    }

    /// Returns the ordered locale-neutral fields retained from the runtime failure.
    pub const fn context(&self) -> &[DiagnosticFailureField] {
        &self.context
    }
}
