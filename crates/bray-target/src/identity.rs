use std::borrow::Cow;
use std::sync::Arc;

use bray_base::NonEmptySharedStr;
use bray_diagnostics::DiagnosticNameSource;

/// Stable compiler-facing identity of one validated compilation target.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct TargetIdentity(NonEmptySharedStr);

impl TargetIdentity {
    /// Creates a target identity unless its canonical representation is empty.
    pub fn try_new(value: impl Into<Arc<str>>) -> Option<Self> {
        NonEmptySharedStr::try_new(value).map(Self)
    }

    /// Returns the canonical target identity.
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

impl AsRef<str> for TargetIdentity {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl DiagnosticNameSource for TargetIdentity {
    fn diagnostic_name(&self) -> Cow<'_, str> {
        Cow::Borrowed(self.as_str())
    }
}
