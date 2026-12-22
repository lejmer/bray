use std::collections::{BTreeMap, HashMap};
use std::fmt::{self, Write};
use std::hash::{Hash, Hasher};
use std::sync::{Arc, OnceLock};

use bray_source::{SourceId, TextRange, TextSize};

use crate::green::GreenNode;
use crate::{
    CompilationUnitSyntax, PreparsedSyntaxFragment, SourceSyntaxNode, SourceUnitSyntax, SyntaxKind, SyntaxNodeView,
    SyntaxText, SyntaxWalkControl, SyntaxWalkEvent, walk_syntax_node,
};

/// Pre-parsed syntax fragments that a compilation reads besides its source units, each with its own generated source
/// ID. It numbers their nodes in a fixed order, so a node has the same ordinal in every compilation.
#[derive(Debug, Default)]
pub struct GeneratedSyntax {
    fragments: BTreeMap<SourceId, PreparsedSyntaxFragment>,
    ordinals: OnceLock<HashMap<SyntaxNodeKey, usize>>,
}

impl GeneratedSyntax {
    /// Collects fragments by their source IDs. Each fragment has to have its own generated source ID.
    pub fn new(fragments: impl IntoIterator<Item = PreparsedSyntaxFragment>) -> Self {
        let mut collected = BTreeMap::new();

        for fragment in fragments {
            let source_id = fragment.source().source_id();

            assert!(
                source_id.is_generated(),
                "generated syntax has a generated source ID: {source_id:?}"
            );

            let previous = collected.insert(source_id, fragment);

            assert!(
                previous.is_none(),
                "each generated fragment has its own source ID: {source_id:?}"
            );
        }

        Self { fragments: collected, ordinals: OnceLock::new() }
    }

    /// Returns the fragment with one generated source ID.
    pub fn fragment(&self, source_id: SourceId) -> Option<&PreparsedSyntaxFragment> {
        self.fragments.get(&source_id)
    }

    /// Returns the fragments in source ID order.
    pub fn fragments(&self) -> impl Iterator<Item = &PreparsedSyntaxFragment> {
        self.fragments.values()
    }

    /// Returns the ordinal of one node among the nodes of every fragment, in source ID order and then in source order.
    pub fn node_ordinal(
        &self,
        source_id: SourceId,
        kind: SyntaxKind,
        full_range: TextRange,
        is_recovered: bool,
    ) -> Option<usize> {
        self.ordinals
            .get_or_init(|| self.numbered_nodes())
            .get(&SyntaxNodeKey { source_id, kind, full_range, is_recovered })
            .copied()
    }

    fn numbered_nodes(&self) -> HashMap<SyntaxNodeKey, usize> {
        let mut ordinals = HashMap::new();

        for fragment in self.fragments.values() {
            walk_syntax_node(&fragment.root(), |event| {
                if let SyntaxWalkEvent::EnterNode(node) = event {
                    let ordinal = ordinals.len();

                    ordinals
                        .entry(SyntaxNodeKey {
                            source_id: node.source().source_id(),
                            kind: node.kind(),
                            full_range: node.full_range(),
                            is_recovered: node.is_recovered(),
                        })
                        .or_insert(ordinal);
                }

                SyntaxWalkControl::Continue
            });
        }

        ordinals
    }

    fn find_node(
        &self,
        source_id: SourceId,
        kind: SyntaxKind,
        full_range: TextRange,
        is_recovered: bool,
    ) -> Option<SyntaxNodeView<'_>> {
        let mut found = None;

        // Fragments are small, so this walks the one fragment instead of indexing views.
        crate::walk::walk_node(self.fragment(source_id)?.root(), &mut |event| {
            if let SyntaxWalkEvent::EnterNode(node) = event
                && node.kind() == kind
                && node.full_range() == full_range
                && node.is_recovered() == is_recovered
            {
                found = Some(node);

                return SyntaxWalkControl::Stop;
            }

            SyntaxWalkControl::Continue
        });

        found
    }
}

impl PartialEq for GeneratedSyntax {
    fn eq(&self, other: &Self) -> bool {
        self.fragments == other.fragments
    }
}

/// Immutable syntax tree rooted at a compilation unit. It also resolves nodes of the generated syntax that the
/// compilation reads besides its source units, such as built-in declarations.
#[derive(Clone)]
pub struct SyntaxTree {
    root: CompilationUnitSyntax,
    generated: Arc<GeneratedSyntax>,
    nodes: OnceLock<Arc<HashMap<SyntaxNodeKey, IndexedSyntaxNode>>>,
}

impl SyntaxTree {
    /// Creates a syntax tree from a compilation-unit root node.
    pub fn new(root: CompilationUnitSyntax) -> Self {
        Self {
            root,
            generated: Arc::default(),
            nodes: OnceLock::new(),
        }
    }

    /// Returns this tree with generated syntax that it resolves besides its source units.
    #[must_use]
    pub fn with_generated(self, generated: Arc<GeneratedSyntax>) -> Self {
        Self { generated, ..self }
    }

    /// Returns the generated syntax that this tree resolves besides its source units.
    pub const fn generated_shared(&self) -> &Arc<GeneratedSyntax> {
        &self.generated
    }

    /// Creates a syntax tree from source-unit child nodes.
    pub fn compilation_unit(source_units: impl IntoIterator<Item = SourceUnitSyntax>) -> Self {
        let root = CompilationUnitSyntax::builder().source_units(source_units).build();

        Self::new(root)
    }

    /// Returns the root compilation-unit node.
    pub const fn root(&self) -> &CompilationUnitSyntax {
        &self.root
    }

    /// Returns the source-unit children in source ID order.
    pub fn source_units(&self) -> &[SourceUnitSyntax] {
        self.root.source_units()
    }

    /// Resolves one exact immutable node handle without traversing the tree.
    pub fn find_node(
        &self,
        source_id: SourceId,
        kind: SyntaxKind,
        full_range: TextRange,
        is_recovered: bool,
    ) -> Option<SyntaxNodeView<'_>> {
        if source_id.is_generated() {
            return self.generated.find_node(source_id, kind, full_range, is_recovered);
        }

        self.indexed_node(SyntaxNodeKey { source_id, kind, full_range, is_recovered })
            .map(|node| node.view(self.root.source_units()))
    }

    /// Returns the ordinal of one node among the nodes of every source unit, in source order.
    ///
    /// Generated syntax numbers its own nodes with [`GeneratedSyntax::node_ordinal`].
    pub fn node_ordinal(
        &self,
        source_id: SourceId,
        kind: SyntaxKind,
        full_range: TextRange,
        is_recovered: bool,
    ) -> Option<usize> {
        self.indexed_node(SyntaxNodeKey { source_id, kind, full_range, is_recovered })
            .map(|node| node.ordinal)
    }

    fn indexed_node(&self, key: SyntaxNodeKey) -> Option<&IndexedSyntaxNode> {
        self.nodes.get_or_init(|| Arc::new(indexed_nodes(&self.root))).get(&key)
    }
}

impl fmt::Debug for SyntaxTree {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("SyntaxTree").field("root", &self.root).finish()
    }
}

impl PartialEq for SyntaxTree {
    fn eq(&self, other: &Self) -> bool {
        self.root == other.root && self.generated == other.generated
    }
}

impl Eq for SyntaxTree {}

impl Hash for SyntaxTree {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.root.hash(state);
    }
}

impl SyntaxText for SyntaxTree {
    /// Appends the exact source text represented by the tree to `writer`.
    fn write_full_text(&self, writer: &mut dyn Write) -> fmt::Result {
        self.root.write_full_text(writer)
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
struct SyntaxNodeKey {
    source_id: SourceId,
    kind: SyntaxKind,
    full_range: TextRange,
    is_recovered: bool,
}

#[derive(Clone)]
struct IndexedSyntaxNode {
    source_unit: usize,
    node: GreenNode,
    start: TextSize,
    ordinal: usize,
}

impl IndexedSyntaxNode {
    fn view<'a>(&'a self, source_units: &'a [SourceUnitSyntax]) -> SyntaxNodeView<'a> {
        SyntaxNodeView::new(source_units[self.source_unit].source(), &self.node, self.start)
    }
}

fn indexed_nodes(root: &CompilationUnitSyntax) -> HashMap<SyntaxNodeKey, IndexedSyntaxNode> {
    let mut nodes = HashMap::new();

    for (source_index, source_unit) in root.source_units().iter().enumerate() {
        walk_syntax_node(source_unit, |event| {
            let SyntaxWalkEvent::EnterNode(node) = event else {
                return SyntaxWalkControl::Continue;
            };

            let key = SyntaxNodeKey {
                source_id: node.source().source_id(),
                kind: node.kind(),
                full_range: node.full_range(),
                is_recovered: node.is_recovered(),
            };

            let ordinal = nodes.len();

            // The root already owns each immutable source snapshot and its provenance.
            nodes.entry(key).or_insert_with(|| IndexedSyntaxNode {
                source_unit: source_index,
                node: node.green_node().clone(),
                start: node.start(),
                ordinal,
            });

            SyntaxWalkControl::Continue
        });
    }

    nodes
}

#[cfg(test)]
mod tests {
    use bray_source::{SourceId, SourceIdentity, SourceOrigin, SourceSnapshot, SourceVersion};

    use super::SyntaxTree;
    use crate::{SourceSyntaxNode, SourceUnitSyntax, SyntaxKind, SyntaxToken};

    #[test]
    fn syntax_trees_store_a_compilation_unit_root() {
        let source_unit = SourceUnitSyntax::builder(snapshot(""))
            .tokens([SyntaxToken::end_of_file(bray_source::TextSize::ZERO)])
            .build();

        let tree = SyntaxTree::compilation_unit([source_unit]);

        assert_eq!(tree.root().kind(), SyntaxKind::CompilationUnit);
        assert_eq!(tree.source_units().len(), 1);
    }

    #[test]
    fn syntax_trees_are_send_and_sync() {
        assert_send_sync::<SyntaxTree>();
    }

    #[test]
    fn syntax_trees_resolve_exact_node_handles_repeatably() {
        let source_unit = SourceUnitSyntax::builder(snapshot(""))
            .tokens([SyntaxToken::end_of_file(bray_source::TextSize::ZERO)])
            .build();

        let source_id = source_unit.source().source_id();
        let full_range = source_unit.full_range();
        let is_recovered = source_unit.is_recovered();

        let tree = SyntaxTree::compilation_unit([source_unit]);

        let first = tree.find_node(source_id, SyntaxKind::SourceUnit, full_range, is_recovered);
        let second = tree.find_node(source_id, SyntaxKind::SourceUnit, full_range, is_recovered);

        assert_eq!(first, second);
        assert_eq!(first.map(|node| node.kind()), Some(SyntaxKind::SourceUnit));
    }

    #[test]
    fn indexed_nodes_borrow_provenance_for_unsorted_sparse_source_ids() {
        let source_units = [91, 7].map(|id| {
            let snapshot = SourceSnapshot::new(
                SourceId::new(id),
                SourceIdentity::new(id),
                SourceOrigin::file(format!("source-{id}.bray")),
                SourceVersion::new(3),
                "",
            )
            .expect("empty source must fit in TextSize");

            SourceUnitSyntax::builder(snapshot)
                .tokens([SyntaxToken::end_of_file(bray_source::TextSize::ZERO)])
                .build()
        });

        let tree = SyntaxTree::compilation_unit(source_units);

        for source_unit in tree.source_units() {
            let source = source_unit.source();

            let node = tree
                .find_node(
                    source.source_id(),
                    SyntaxKind::SourceUnit,
                    source_unit.full_range(),
                    source_unit.is_recovered(),
                )
                .expect("indexed source unit must resolve exactly");

            assert!(std::ptr::eq(node.source(), source));
            assert_eq!(node.source().origin(), source.origin());
            assert_eq!(node.source().version(), source.version());
        }
    }

    #[test]
    fn indexed_node_storage_excludes_source_snapshot_payloads() {
        assert!(std::mem::size_of::<super::IndexedSyntaxNode>() <= 4 * std::mem::size_of::<usize>());
    }

    fn assert_send_sync<T: Send + Sync>() {}

    fn snapshot(text: &str) -> SourceSnapshot {
        match SourceSnapshot::new(
            SourceId::new(0),
            SourceIdentity::new(0),
            SourceOrigin::virtual_source("syntax-tree-test"),
            SourceVersion::new(0),
            text,
        ) {
            Ok(snapshot) => snapshot,
            Err(error) => panic!("test source should fit in TextSize: {error:?}"),
        }
    }
}
