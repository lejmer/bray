use std::collections::HashSet;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use crate::diagnostic::{Diagnostic, DiagnosticDuplicateKey};
use crate::kind::DiagnosticKind;
use crate::severity::SeverityKind;

/// Persistent ordered collection of stage-local diagnostics.
///
/// A bag preserves insertion order. Merging retains immutable references to the
/// source collections, so dependent results do not copy diagnostic records.
/// Callers that need global deterministic ordering should merge bags in stable
/// source-and-stage order.
///
/// A bag yields each diagnostic once, however often it was added or merged. Two
/// diagnostics are the same if their structured content is: severity, kind, primary
/// span, labels, notes, related locations, suggestions, and typed arguments.
///
/// Shared access is thread-safe. Mutation requires exclusive `&mut self` access
/// or caller-owned synchronization.
#[derive(Clone)]
pub struct DiagnosticBag {
    /// Most bags stay empty, and an empty bag has no collection.
    root: Option<Arc<DiagnosticCollection>>,
}

#[derive(Debug)]
struct DiagnosticCollection {
    sources: Box<[Arc<Self>]>,
    local: Vec<Diagnostic>,
}

impl DiagnosticBag {
    /// Creates an empty diagnostic bag.
    pub const fn new() -> Self {
        Self { root: None }
    }

    /// Creates a diagnostic bag containing one diagnostic.
    pub fn single(diagnostic: Diagnostic) -> Self {
        Self::from(vec![diagnostic])
    }

    /// Adds one diagnostic to the end of the bag.
    pub fn add(&mut self, diagnostic: Diagnostic) {
        if let Some(root) = self.root.as_mut().and_then(Arc::get_mut) {
            root.local.push(diagnostic);

            return;
        }

        self.root = Some(Arc::new(DiagnosticCollection {
            sources: self.root.take().into_iter().collect(),
            local: vec![diagnostic],
        }));
    }

    /// Adds diagnostics to the end of the bag, preserving iterator order.
    pub fn add_range(&mut self, diagnostics: impl IntoIterator<Item = Diagnostic>) {
        for diagnostic in diagnostics {
            self.add(diagnostic);
        }
    }

    /// Returns a new bag containing diagnostics from both bags without duplicates.
    ///
    /// The merged bag preserves the first occurrence order from `self`, then
    /// appends diagnostics from `other` that were not already present.
    pub fn merged(&self, other: &Self) -> Self {
        Self::merged_all([self, other])
    }

    /// Returns a new bag containing diagnostics from all bags without duplicates.
    ///
    /// The merged bag preserves the first occurrence order of the input bags
    /// and of diagnostics within each bag.
    pub fn merged_all<'diagnostic>(bags: impl IntoIterator<Item = &'diagnostic Self>) -> Self {
        let mut seen = HashSet::new();

        let sources = bags
            .into_iter()
            .filter_map(|bag| bag.root.as_ref())
            .filter(|root| seen.insert(Arc::as_ptr(root)))
            .map(Arc::clone)
            .collect::<Vec<_>>();

        match sources.as_slice() {
            [] => Self::new(),
            [source] => Self { root: Some(Arc::clone(source)) },
            [_, _, ..] => Self {
                root: Some(Arc::new(DiagnosticCollection {
                    sources: sources.into_boxed_slice(),
                    local: Vec::new(),
                })),
            },
        }
    }

    /// Returns an iterator over diagnostics in insertion order.
    pub fn iter(&self) -> DiagnosticIter<'_> {
        DiagnosticIter::new(self.root.as_deref())
    }

    /// Returns diagnostics with the requested stable category.
    pub fn by_kind(&self, kind: DiagnosticKind) -> impl Iterator<Item = &Diagnostic> {
        self.iter().filter(move |diagnostic| diagnostic.kind() == kind)
    }

    /// Returns diagnostics with the requested severity.
    pub fn by_severity(&self, severity: SeverityKind) -> impl Iterator<Item = &Diagnostic> {
        self.iter().filter(move |diagnostic| diagnostic.severity() == severity)
    }

    /// Returns diagnostics with error severity.
    pub fn errors(&self) -> impl Iterator<Item = &Diagnostic> {
        self.by_severity(SeverityKind::Error)
    }

    /// Returns diagnostics with warning severity.
    pub fn warnings(&self) -> impl Iterator<Item = &Diagnostic> {
        self.by_severity(SeverityKind::Warning)
    }

    /// Returns whether the bag contains at least one error.
    pub fn has_errors(&self) -> bool {
        self.errors().next().is_some()
    }

    /// Returns the number of diagnostics in the bag.
    pub fn len(&self) -> usize {
        self.iter().count()
    }

    /// Returns whether the bag contains no diagnostics.
    pub fn is_empty(&self) -> bool {
        self.root.is_none()
    }

    /// Converts the bag into its ordered diagnostics.
    pub fn into_vec(self) -> Vec<Diagnostic> {
        // The collections can be shared with other bags, so their diagnostics can't move out.
        self.iter().cloned().collect()
    }
}

/// Iterator over the unique diagnostics referenced by a bag.
pub struct DiagnosticIter<'diagnostic> {
    frames: Vec<DiagnosticFrame<'diagnostic>>,
    visited: HashSet<*const DiagnosticCollection>,
    yielded: HashSet<DiagnosticDuplicateKey<'diagnostic>>,
}

struct DiagnosticFrame<'diagnostic> {
    collection: &'diagnostic DiagnosticCollection,
    source: usize,
    local: usize,
}

impl<'diagnostic> DiagnosticIter<'diagnostic> {
    fn new(root: Option<&'diagnostic DiagnosticCollection>) -> Self {
        Self {
            frames: root
                .map(|root| DiagnosticFrame { collection: root, source: 0, local: 0 })
                .into_iter()
                .collect(),
            visited: HashSet::new(),
            yielded: HashSet::new(),
        }
    }
}

impl<'diagnostic> Iterator for DiagnosticIter<'diagnostic> {
    type Item = &'diagnostic Diagnostic;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            let frame = self.frames.last_mut()?;

            if let Some(source) = frame.collection.sources.get(frame.source) {
                frame.source += 1;

                let source = source.as_ref();

                let identity = std::ptr::from_ref(source);

                if self.visited.insert(identity) {
                    self.frames.push(DiagnosticFrame { collection: source, source: 0, local: 0 });
                }

                continue;
            }

            if let Some(diagnostic) = frame.collection.local.get(frame.local) {
                frame.local += 1;

                if self.yielded.insert(diagnostic.duplicate_key()) {
                    return Some(diagnostic);
                }

                continue;
            }

            self.frames.pop();
        }
    }
}

impl Default for DiagnosticBag {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for DiagnosticBag {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_list().entries(self.iter()).finish()
    }
}

impl PartialEq for DiagnosticBag {
    fn eq(&self, other: &Self) -> bool {
        self.iter().eq(other.iter())
    }
}

impl Eq for DiagnosticBag {}

impl Hash for DiagnosticBag {
    fn hash<H: Hasher>(&self, state: &mut H) {
        for diagnostic in self {
            diagnostic.hash(state);
        }
    }
}

impl From<Diagnostic> for DiagnosticBag {
    fn from(diagnostic: Diagnostic) -> Self {
        Self::single(diagnostic)
    }
}

impl From<Vec<Diagnostic>> for DiagnosticBag {
    fn from(diagnostics: Vec<Diagnostic>) -> Self {
        if diagnostics.is_empty() {
            return Self::new();
        }

        Self {
            root: Some(Arc::new(DiagnosticCollection { sources: Box::new([]), local: diagnostics })),
        }
    }
}

impl From<DiagnosticBag> for Vec<Diagnostic> {
    fn from(bag: DiagnosticBag) -> Self {
        bag.into_vec()
    }
}

impl Extend<Diagnostic> for DiagnosticBag {
    fn extend<T: IntoIterator<Item = Diagnostic>>(&mut self, iter: T) {
        self.add_range(iter);
    }
}

impl FromIterator<Diagnostic> for DiagnosticBag {
    fn from_iter<T: IntoIterator<Item = Diagnostic>>(iter: T) -> Self {
        let mut bag = Self::new();

        bag.extend(iter);

        bag
    }
}

impl IntoIterator for DiagnosticBag {
    type Item = Diagnostic;
    type IntoIter = std::vec::IntoIter<Diagnostic>;

    fn into_iter(self) -> Self::IntoIter {
        self.into_vec().into_iter()
    }
}

impl<'a> IntoIterator for &'a DiagnosticBag {
    type Item = &'a Diagnostic;
    type IntoIter = DiagnosticIter<'a>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use bray_source::{SourceId, SourceSpan, TextRange, TextSize};

    use super::DiagnosticBag;
    use crate::{Diagnostic, DiagnosticArg, DiagnosticKind, SeverityKind};

    #[test]
    fn bags_collect_diagnostics_in_insertion_order() {
        let first = diagnostic(DiagnosticKind::SourceInvalidUtf8, SeverityKind::Error);

        let second = diagnostic(DiagnosticKind::LexicalInvalidCharacter, SeverityKind::Warning);

        let mut bag = DiagnosticBag::new();

        bag.add(first.clone());
        bag.add(second.clone());

        assert_eq!(bag.iter().cloned().collect::<Vec<_>>(), [first, second]);
        assert_eq!(bag.len(), 2);
        assert!(!bag.is_empty());
    }

    #[test]
    fn bags_merge_without_mutating_inputs_and_remove_duplicates() {
        let first = diagnostic(DiagnosticKind::SourceInvalidUtf8, SeverityKind::Error);

        let second = diagnostic(DiagnosticKind::LexicalInvalidCharacter, SeverityKind::Error);

        let left = DiagnosticBag::from(vec![first.clone(), second.clone()]);
        let right = DiagnosticBag::from(vec![second.clone(), first.clone()]);

        let merged = left.merged(&right);

        assert_eq!(merged.iter().cloned().collect::<Vec<_>>(), [first.clone(), second.clone()]);

        assert_eq!(left.iter().cloned().collect::<Vec<_>>(), [first.clone(), second.clone()]);

        assert_eq!(right.iter().cloned().collect::<Vec<_>>(), [second, first]);
    }

    #[test]
    fn cloned_and_merged_bags_reference_their_owning_collections() {
        let first = DiagnosticBag::single(diagnostic(DiagnosticKind::SourceInvalidUtf8, SeverityKind::Error));

        let second = DiagnosticBag::single(diagnostic(DiagnosticKind::LexicalInvalidCharacter, SeverityKind::Error));

        let cloned = first.clone();
        let merged = first.merged(&second);

        assert!(Arc::ptr_eq(collection(&first), collection(&cloned)));
        assert!(Arc::ptr_eq(collection(&first), &collection(&merged).sources[0]));
        assert!(Arc::ptr_eq(collection(&second), &collection(&merged).sources[1]));
    }

    #[test]
    fn adding_to_a_shared_bag_retains_the_original_collection() {
        let original = DiagnosticBag::single(diagnostic(DiagnosticKind::SourceInvalidUtf8, SeverityKind::Error));

        let mut extended = original.clone();

        extended.add(diagnostic(DiagnosticKind::LexicalInvalidCharacter, SeverityKind::Error));

        assert!(Arc::ptr_eq(collection(&original), &collection(&extended).sources[0]));
        assert_eq!(original.len(), 1);
        assert_eq!(extended.len(), 2);
    }

    #[test]
    fn bags_merge_many_without_duplicates() {
        let first = diagnostic(DiagnosticKind::SourceInvalidUtf8, SeverityKind::Error);

        let second = diagnostic(DiagnosticKind::LexicalInvalidCharacter, SeverityKind::Warning);

        let third = diagnostic(DiagnosticKind::LexicalUnterminatedBlockComment, SeverityKind::Error);

        let first_bag = DiagnosticBag::from(vec![first.clone(), second.clone()]);
        let second_bag = DiagnosticBag::from(vec![second, third.clone()]);
        let third_bag = DiagnosticBag::single(first.clone());

        let merged = DiagnosticBag::merged_all([&first_bag, &second_bag, &third_bag]);

        assert_eq!(
            merged.iter().cloned().collect::<Vec<_>>(),
            [
                first,
                diagnostic(DiagnosticKind::LexicalInvalidCharacter, SeverityKind::Warning),
                third
            ]
        );
    }

    #[test]
    fn bags_yield_an_added_duplicate_once() {
        let repeated = || diagnostic(DiagnosticKind::LexicalInvalidCharacter, SeverityKind::Error);

        let mut bag = DiagnosticBag::new();

        bag.add(repeated());
        bag.add(repeated());

        assert_eq!(bag.len(), 1);
        assert_eq!(bag.iter().count(), 1);
        assert_eq!(bag, DiagnosticBag::single(repeated()));
        assert_eq!(bag.into_vec().len(), 1);
    }

    #[test]
    fn bags_without_diagnostics_are_empty() {
        let mut extended = DiagnosticBag::new();

        extended.extend(Vec::new());

        for bag in [
            DiagnosticBag::new(),
            DiagnosticBag::from(Vec::new()),
            Vec::new().into_iter().collect(),
            DiagnosticBag::merged_all([&extended, &DiagnosticBag::new()]),
            extended,
        ] {
            assert!(bag.is_empty());
            assert_eq!(bag.len(), 0);
            assert!(!bag.has_errors());
        }
    }

    #[test]
    fn bags_deduplicate_structural_duplicates_with_different_ids() {
        let first = diagnostic(DiagnosticKind::SourceInvalidUtf8, SeverityKind::Error)
            .with_arg(DiagnosticArg::text_offset(TextSize::new(4)));

        let duplicate = diagnostic(DiagnosticKind::SourceInvalidUtf8, SeverityKind::Error)
            .with_arg(DiagnosticArg::text_offset(TextSize::new(4)));

        let left = DiagnosticBag::single(first.clone());
        let right = DiagnosticBag::single(duplicate);

        let merged = left.merged(&right);

        assert_eq!(merged.iter().cloned().collect::<Vec<_>>(), [first]);
    }

    #[test]
    fn bags_preserve_similarly_rendered_distinct_source_diagnostics() {
        let first_span = SourceSpan::from_text(SourceId::new(0), TextRange::new(TextSize::new(1), TextSize::new(2)));

        let second_span = SourceSpan::from_text(SourceId::new(0), TextRange::new(TextSize::new(3), TextSize::new(4)));

        let first =
            diagnostic(DiagnosticKind::LexicalInvalidCharacter, SeverityKind::Error).with_primary_span(first_span);

        let second =
            diagnostic(DiagnosticKind::LexicalInvalidCharacter, SeverityKind::Error).with_primary_span(second_span);

        let left = DiagnosticBag::single(first.clone());
        let right = DiagnosticBag::single(second.clone());

        let merged = left.merged(&right);

        assert_eq!(merged.iter().cloned().collect::<Vec<_>>(), [first, second]);
    }

    #[test]
    fn bags_filter_by_kind_and_severity() {
        let error = diagnostic(DiagnosticKind::SourceInvalidUtf8, SeverityKind::Error);

        let warning = diagnostic(DiagnosticKind::LexicalInvalidCharacter, SeverityKind::Warning);

        let mut bag = DiagnosticBag::new();

        bag.add_range([error.clone(), warning.clone()]);

        assert_eq!(bag.by_kind(DiagnosticKind::SourceInvalidUtf8).collect::<Vec<_>>(), vec![&error]);

        assert_eq!(bag.errors().collect::<Vec<_>>(), vec![&error]);
        assert_eq!(bag.warnings().collect::<Vec<_>>(), vec![&warning]);
        assert!(bag.has_errors());
    }

    #[test]
    fn bags_convert_to_and_from_owned_diagnostics() {
        let first = diagnostic(DiagnosticKind::SourceInvalidUtf8, SeverityKind::Error);

        let second = diagnostic(DiagnosticKind::LexicalInvalidCharacter, SeverityKind::Warning);

        let bag = DiagnosticBag::from(vec![first.clone(), second.clone()]);

        assert_eq!(bag.clone().into_vec(), vec![first.clone(), second.clone()]);
        assert_eq!(bag.into_iter().collect::<Vec<_>>(), vec![first, second]);
    }

    #[test]
    fn bags_work_with_standard_collection_traits() {
        let first = diagnostic(DiagnosticKind::SourceInvalidUtf8, SeverityKind::Error);

        let second = diagnostic(DiagnosticKind::LexicalInvalidCharacter, SeverityKind::Warning);

        let bag = [first.clone(), second.clone()].into_iter().collect::<DiagnosticBag>();

        assert_eq!(bag.iter().collect::<Vec<_>>(), vec![&first, &second]);

        assert_eq!((&bag).into_iter().collect::<Vec<_>>(), vec![&first, &second]);
    }

    #[test]
    fn bags_are_send_and_sync() {
        assert_send_sync::<DiagnosticBag>();
    }

    #[test]
    fn bags_allow_concurrent_shared_reads() {
        let error = diagnostic(DiagnosticKind::SourceInvalidUtf8, SeverityKind::Error);

        let warning = diagnostic(DiagnosticKind::LexicalInvalidCharacter, SeverityKind::Warning);

        let bag = DiagnosticBag::from(vec![error, warning]);

        std::thread::scope(|scope| {
            scope.spawn(|| {
                assert!(bag.has_errors());
            });

            scope.spawn(|| {
                assert_eq!(bag.warnings().count(), 1);
            });

            scope.spawn(|| {
                assert_eq!(bag.by_kind(DiagnosticKind::SourceInvalidUtf8).count(), 1);
            });
        });
    }

    fn collection(bag: &DiagnosticBag) -> &Arc<super::DiagnosticCollection> {
        bag.root
            .as_ref()
            .unwrap_or_else(|| panic!("a bag with diagnostics must have a collection"))
    }

    fn diagnostic(kind: DiagnosticKind, severity: SeverityKind) -> Diagnostic {
        Diagnostic::new(kind, severity)
    }

    fn assert_send_sync<T: Send + Sync>() {}
}
