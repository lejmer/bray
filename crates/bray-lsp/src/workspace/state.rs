use super::WorkspaceError;
use super::sources::WorkspaceSource;
use super::tokens::DocumentTokens;
use bray_compilation::{Compilation, WorkerBudget};
use bray_package_interface::PackageImplementationArtifact;
use bray_project::ProjectGraph;
use bray_source::{SourceId, SourceIdentity, SourceSnapshot};
use bray_standard_library::StandardLibraryRoot;
use bray_symbols::ProductIdentity;
use bray_target::TargetIdentity;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

#[derive(Clone)]
pub(crate) struct DocumentSnapshot {
    pub(crate) compilation: Arc<Compilation>,
    pub(crate) source_id: SourceId,
    pub(crate) uri: String,
    pub(crate) revision: u64,
    pub(crate) compilation_revision: CompilationRevision,
    pub(crate) tokens: Arc<DocumentTokens>,
}

#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(crate) struct CompilationRevision {
    pub(crate) product: ProductIdentity,
    pub(crate) target: TargetIdentity,
    pub(crate) generation: u64,
}

/// The project's open documents and the compilations of the products they belong to.
///
/// A clone shares the compilations, so an update can run on a clone while requests use the original.
#[derive(Clone)]
pub(crate) struct Workspace {
    pub(super) root: PathBuf,
    pub(super) graph: Arc<ProjectGraph>,
    pub(super) target: TargetIdentity,
    pub(super) standard_library: Option<StandardLibraryRoot>,
    pub(super) worker_budget: WorkerBudget,
    pub(super) products: BTreeMap<ProductIdentity, ProductState>,
    pub(super) documents: BTreeMap<String, DocumentOwner>,
    pub(super) next_generation: u64,
}

#[derive(Clone)]
pub(super) struct ProductState {
    pub(super) compilation: Arc<Compilation>,
    pub(super) sources: Vec<WorkspaceSource>,
    pub(super) generation: u64,
    /// What `compilation` gives to other products, once one of them has needed it.
    pub(super) encoded: OnceLock<EncodedProduct>,
}

/// The encoded form of a product that the products depending on it read.
#[derive(Clone)]
pub(super) struct EncodedProduct {
    pub(super) interface: Arc<[u8]>,
    /// The bodies of the product's declarations. A constant or a static needs those of the `const` functions it calls.
    pub(super) implementation: Arc<PackageImplementationArtifact>,
}

#[derive(Clone, Debug)]
pub(super) struct DocumentOwner {
    pub(super) product: ProductIdentity,
    pub(super) identity: SourceIdentity,
    tokens: Arc<DocumentTokens>,
}

impl DocumentOwner {
    pub(super) fn new(product: ProductIdentity, identity: SourceIdentity) -> Self {
        Self { product, identity, tokens: Arc::default() }
    }
}

impl ProductState {
    pub(super) fn source(&self, owner: &DocumentOwner) -> Option<&WorkspaceSource> {
        self.sources.iter().find(|source| source.identity == owner.identity)
    }
}

impl Workspace {
    pub(crate) fn new(
        root: impl Into<PathBuf>,
        graph: Arc<ProjectGraph>,
        target: TargetIdentity,
        standard_library: Option<StandardLibraryRoot>,
        worker_budget: WorkerBudget,
    ) -> Self {
        Self {
            root: root.into(),
            graph,
            target,
            standard_library,
            worker_budget,
            products: BTreeMap::new(),
            documents: BTreeMap::new(),
            next_generation: 0,
        }
    }

    pub(crate) fn document(&self, uri: &str) -> Option<DocumentSnapshot> {
        let owner = self.documents.get(uri)?;
        let state = self.products.get(&owner.product)?;

        let source = state.source(owner)?;

        document_snapshot(
            state,
            owner,
            uri.to_owned(),
            source.version.raw(),
            CompilationRevision {
                product: owner.product.clone(),
                target: self.target.clone(),
                generation: state.generation,
            },
        )
        .ok()
    }

    pub(crate) fn is_current(&self, revision: &CompilationRevision) -> bool {
        self.target == revision.target
            && self
                .products
                .get(&revision.product)
                .is_some_and(|state| state.generation == revision.generation)
    }

    pub(super) fn next_generation(&mut self) -> Result<u64, WorkspaceError> {
        self.next_generation = self
            .next_generation
            .checked_add(1)
            .ok_or(WorkspaceError::GenerationExhausted { current: self.next_generation })?;

        Ok(self.next_generation)
    }
}

fn document_snapshot(
    state: &ProductState,
    owner: &DocumentOwner,
    uri: String,
    revision: u64,
    compilation_revision: CompilationRevision,
) -> Result<DocumentSnapshot, WorkspaceError> {
    let source_id = state
        .compilation
        .sources()
        .latest_for_identity(owner.identity)
        .map(SourceSnapshot::source_id)
        .ok_or(WorkspaceError::DocumentNotFound)?;

    Ok(DocumentSnapshot {
        compilation: Arc::clone(&state.compilation),
        source_id,
        uri,
        revision,
        compilation_revision,
        tokens: Arc::clone(&owner.tokens),
    })
}
