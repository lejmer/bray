use std::collections::BTreeMap;
use std::hash::Hash;

use bray_base::StableDigestHasher;
use bray_source::SourceId;
use bray_symbols::ImportedInterfaceId;

const COMPILER_SEMANTIC_REVISION: u32 = 1;

#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(crate) enum CompilationInputKey {
    PackageIdentity,
    PackageSourceAuthority,
    SourceSet,
    Source(SourceId),
    SourceDiagnostics,
    ProductKind,
    SelectedTarget,
    NativeLinkInputs,
    DependencySet,
    DependencyInterface(ImportedInterfaceId),
    DependencyImplementation(ImportedInterfaceId),
    PlatformServices,
    RuntimeRoles,
    PackageInterfaceExport,
    CodegenConfiguration,
    StandardLibrary,
    NativeImplementations,
}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(crate) struct InputFingerprint([u8; 32]);

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct CompilationInputs(BTreeMap<CompilationInputKey, InputFingerprint>);

impl CompilationInputs {
    pub(crate) fn insert<T>(&mut self, key: CompilationInputKey, value: &T)
    where
        T: Hash + ?Sized,
    {
        self.0.insert(key.clone(), fingerprint(&key, value));
    }

    pub(crate) fn get(&self, key: &CompilationInputKey) -> Option<InputFingerprint> {
        self.0.get(key).copied()
    }

    /// Returns whether the numbers of symbols and declarations mean the same with both inputs.
    ///
    /// They follow from the surfaces of the sources, so a source that keeps its surface keeps them.
    pub(super) fn has_same_identity_namespace(&self, other: &Self, keeps_surface: impl Fn(SourceId) -> bool) -> bool {
        let affects = |key: &CompilationInputKey| match key {
            CompilationInputKey::Source(source) => !keeps_surface(*source),
            key => key.affects_identity_namespace(),
        };

        self.0
            .iter()
            .filter(|(key, _)| affects(key))
            .eq(other.0.iter().filter(|(key, _)| affects(key)))
    }
}

impl CompilationInputKey {
    pub(super) const FIXED: [Self; 14] = [
        Self::PackageIdentity,
        Self::PackageSourceAuthority,
        Self::SourceSet,
        Self::SourceDiagnostics,
        Self::ProductKind,
        Self::SelectedTarget,
        Self::NativeLinkInputs,
        Self::DependencySet,
        Self::PlatformServices,
        Self::RuntimeRoles,
        Self::PackageInterfaceExport,
        Self::CodegenConfiguration,
        Self::StandardLibrary,
        Self::NativeImplementations,
    ];

    pub(super) const fn fixed_bit(&self) -> Option<u32> {
        let index = match self {
            Self::PackageIdentity => 0,
            Self::PackageSourceAuthority => 1,
            Self::SourceSet => 2,
            Self::SourceDiagnostics => 3,
            Self::ProductKind => 4,
            Self::SelectedTarget => 5,
            Self::NativeLinkInputs => 6,
            Self::DependencySet => 7,
            Self::PlatformServices => 8,
            Self::RuntimeRoles => 9,
            Self::PackageInterfaceExport => 10,
            Self::CodegenConfiguration => 11,
            Self::StandardLibrary => 12,
            Self::NativeImplementations => 13,
            Self::Source(_) | Self::DependencyInterface(_) | Self::DependencyImplementation(_) => {
                return None;
            }
        };

        Some(1 << index)
    }

    const fn affects_identity_namespace(&self) -> bool {
        matches!(
            self,
            Self::PackageIdentity
                | Self::SourceSet
                | Self::DependencySet
                | Self::DependencyInterface(_)
                | Self::DependencyImplementation(_)
                | Self::StandardLibrary
        )
    }
}

pub(crate) fn fingerprint<T>(key: &CompilationInputKey, value: &T) -> InputFingerprint
where
    T: Hash + ?Sized,
{
    let mut hasher = StableDigestHasher::new();

    COMPILER_SEMANTIC_REVISION.hash(&mut hasher);
    key.hash(&mut hasher);
    value.hash(&mut hasher);

    InputFingerprint(hasher.finalize())
}

#[cfg(test)]
mod tests {
    use bray_source::SourceId;

    use super::{CompilationInputKey, CompilationInputs};

    #[test]
    fn provider_artifacts_do_not_change_the_semantic_identity_namespace() {
        let mut first = CompilationInputs::default();

        first.insert(CompilationInputKey::NativeImplementations, &"providers-a");

        let mut second = CompilationInputs::default();

        second.insert(CompilationInputKey::NativeImplementations, &"providers-b");

        assert!(first.has_same_identity_namespace(&second, |_| false));

        first.insert(CompilationInputKey::StandardLibrary, &"semantics-a");
        second.insert(CompilationInputKey::StandardLibrary, &"semantics-b");

        assert!(!first.has_same_identity_namespace(&second, |_| false));
    }

    #[test]
    fn only_a_kept_surface_keeps_the_identity_namespace_of_an_edited_source() {
        let source = SourceId::new(0);

        let [first, second] = ["before", "after"].map(|text| {
            let mut inputs = CompilationInputs::default();

            inputs.insert(CompilationInputKey::Source(source), text);

            inputs
        });

        assert!(first.has_same_identity_namespace(&second, |edited| edited == source));
        assert!(!first.has_same_identity_namespace(&second, |_| false));
    }

    #[test]
    fn fixed_input_bits_follow_the_declared_input_order() {
        for (index, input) in CompilationInputKey::FIXED.iter().enumerate() {
            assert_eq!(input.fixed_bit(), Some(1 << index));
        }

        assert_eq!(CompilationInputKey::Source(bray_source::SourceId::new(0)).fixed_bit(), None);
    }
}
