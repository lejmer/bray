use std::sync::Arc;


use bray_base::sorted_unique_shared_slice;



use super::subject::{DependencySubject};

/// A formal stored-value subtree and terminal borrow layers after its projections.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, crate::SemanticValue)]
#[semantic(instance(Subject = crate::DependencySubject<I>))]
#[semantic(family = Dependency)]
pub struct DependencyStoredValuePath<Subject = DependencySubject> {
    subject: Subject,
    dereferences: u32,
}

impl<Subject> DependencyStoredValuePath<Subject> {
    /// Creates a subtree endpoint with its terminal borrow depth.
    pub const fn new(subject: Subject, dereferences: u32) -> Self {
        Self { subject, dereferences }
    }

    /// Returns the formal subject before terminal dereferences.
    pub const fn subject(&self) -> &Subject {
        &self.subject
    }

    /// Returns the number of terminal borrow layers.
    pub const fn dereferences(&self) -> u32 {
        self.dereferences
    }
}

/// Possible input-derived values retained within one normal-output subtree.
/// This describes physical dependencies, not equality or authority.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, crate::SemanticValue)]
#[semantic(instance(Subject = crate::DependencySubject<I>))]
#[semantic(family = Dependency)]
pub struct DependencyStoredValue<Subject = DependencySubject> {
    destination: DependencyStoredValuePath<Subject>,
    #[semantic(set)]
    sources: Arc<[DependencyStoredValuePath<Subject>]>,
    complete: bool,
}

impl<Subject: Ord> DependencyStoredValue<Subject> {
    /// Creates a canonical possible-source bound for one output subtree.
    pub fn new(
        destination: DependencyStoredValuePath<Subject>,
        sources: impl IntoIterator<Item = DependencyStoredValuePath<Subject>>,
        complete: bool,
    ) -> Self {
        Self {
            destination,
            sources: sorted_unique_shared_slice(sources),
            complete,
        }
    }
}

impl<Subject: Clone + Ord> DependencyStoredValue<Subject> {
    /// Merges alternative summaries by destination.
    pub fn normalize(values: impl IntoIterator<Item = Self>) -> Arc<[Self]> {
        let mut destinations = std::collections::BTreeMap::<
            DependencyStoredValuePath<Subject>,
            (std::collections::BTreeSet<DependencyStoredValuePath<Subject>>, bool),
        >::new();

        for value in values {
            let entry = destinations
                .entry(value.destination)
                .or_insert_with(|| (Default::default(), true));

            entry.0.extend(value.sources.iter().cloned());
            entry.1 &= value.complete;
        }

        destinations
            .into_iter()
            .map(|(destination, (sources, complete))| Self::new(destination, sources, complete))
            .collect::<Vec<_>>()
            .into()
    }
}

impl<Subject> DependencyStoredValue<Subject> {
    /// Returns the output subtree.
    pub const fn destination(&self) -> &DependencyStoredValuePath<Subject> {
        &self.destination
    }

    /// Returns the possible captured input sources.
    pub fn sources(&self) -> &[DependencyStoredValuePath<Subject>] {
        &self.sources
    }

    /// Whether the listed sources and separate reference relations cover the subtree.
    pub const fn is_complete(&self) -> bool {
        self.complete
    }

    /// Retains known sources when another possible outcome has unknown contents.
    pub fn incomplete(mut self) -> Self {
        self.complete = false;

        self
    }
}
