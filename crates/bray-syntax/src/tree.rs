use std::collections::{BTreeMap, HashMap};
use std::fmt::{self, Write};
use std::hash::{Hash, Hasher};
use std::sync::{Arc, OnceLock};

use bray_source::{SourceId, StableRange, TextRange, TextSize};

use crate::green::GreenNode;
use crate::{
    CompilationUnitSyntax, PreparsedSyntaxFragment, SourceSyntaxNode, SourceUnitSyntax, SyntaxKind, SyntaxNodeView,
    SyntaxText, SyntaxWalkControl, SyntaxWalkEvent, walk_syntax_node,
};

/// Pre-parsed syntax fragments that a compilation reads besides its source units, each with its own generated source
/// ID. It numbers their nodes in a fixed order, so a node has the same ordinal in every compilation.
///
/// It builds a fragment when something reads it, because a compilation reads only a few of them.
#[derive(Debug, Default)]
pub struct GeneratedSyntax {
    fragments: BTreeMap<SourceId, GeneratedFragment>,
}

#[derive(Debug)]
struct GeneratedFragment {
    first_ordinal: usize,
    build: fn(SourceId) -> PreparsedSyntaxFragment,
    syntax: OnceLock<PreparsedSyntaxFragment>,
}

impl GeneratedSyntax {
    /// Describes fragments by their source IDs and their numbers of nodes. Each fragment has to have its own generated
    /// source ID, for which `build` returns its syntax.
    pub fn new(
        fragments: impl IntoIterator<Item = (SourceId, usize)>,
        build: fn(SourceId) -> PreparsedSyntaxFragment,
    ) -> Self {
        let node_counts = fragments.into_iter().fold(BTreeMap::new(), |mut counts, (source_id, nodes)| {
            assert!(
                source_id.is_generated(),
                "generated syntax has a generated source ID: {source_id:?}"
            );

            let previous = counts.insert(source_id, nodes);

            assert!(
                previous.is_none(),
                "each generated fragment has its own source ID: {source_id:?}"
            );

            counts
        });

        let mut node_count = 0;

        let fragments = node_counts
            .into_iter()
            .map(|(source_id, nodes)| {
                let first_ordinal = node_count;

                node_count += nodes;

                (source_id, GeneratedFragment { first_ordinal, build, syntax: OnceLock::new() })
            })
            .collect();

        Self { fragments }
    }

    /// Returns the fragment with one generated source ID.
    pub fn fragment(&self, source_id: SourceId) -> Option<&PreparsedSyntaxFragment> {
        let fragment = self.fragments.get(&source_id)?;

        Some(fragment.syntax.get_or_init(|| (fragment.build)(source_id)))
    }

    /// Returns the fragments in source ID order.
    pub fn fragments(&self) -> impl Iterator<Item = &PreparsedSyntaxFragment> {
        self.fragments.keys().filter_map(|source_id| self.fragment(*source_id))
    }

    /// Returns the ordinal of one node among the nodes of every fragment, in source ID order and then in source order.
    pub fn node_ordinal(
        &self,
        source_id: SourceId,
        kind: SyntaxKind,
        full_range: StableRange,
        is_recovered: bool,
    ) -> Option<usize> {
        let (_, offset) = self.numbered_node(source_id, kind, full_range, is_recovered)?;

        Some(self.fragments.get(&source_id)?.first_ordinal + offset)
    }

    fn find_node(
        &self,
        source_id: SourceId,
        kind: SyntaxKind,
        full_range: StableRange,
        is_recovered: bool,
    ) -> Option<SyntaxNodeView<'_>> {
        self.numbered_node(source_id, kind, full_range, is_recovered)
            .map(|(node, _)| node)
    }

    /// Returns one node with its position among the nodes of its fragment.
    fn numbered_node(
        &self,
        source_id: SourceId,
        kind: SyntaxKind,
        full_range: StableRange,
        is_recovered: bool,
    ) -> Option<(SyntaxNodeView<'_>, usize)> {
        let fragment = self.fragment(source_id)?;
        let full_range = fragment.source().layout().full_text_range(full_range);

        let mut found = None;
        let mut offset = 0;

        // Fragments are small, so this walks the one fragment instead of indexing views.
        crate::walk::walk_node(fragment.root(), &mut |event| {
            let SyntaxWalkEvent::EnterNode(node) = event else {
                return SyntaxWalkControl::Continue;
            };

            if node.kind() == kind && node.full_range() == full_range && node.is_recovered() == is_recovered {
                found = Some((node, offset));

                return SyntaxWalkControl::Stop;
            }

            offset += 1;

            SyntaxWalkControl::Continue
        });

        found
    }
}

impl PartialEq for GeneratedSyntax {
    fn eq(&self, other: &Self) -> bool {
        self.fragments().eq(other.fragments())
    }
}

// Shared syntax compares by its address first, which needs a total equality.
impl Eq for GeneratedSyntax {}

/// Immutable syntax tree rooted at a compilation unit. It also resolves nodes of the generated syntax that the
/// compilation reads besides its source units, such as built-in declarations.
#[derive(Clone)]
pub struct SyntaxTree {
    root: CompilationUnitSyntax,
    generated: Arc<GeneratedSyntax>,
    index: OnceLock<Arc<SyntaxIndex>>,
}

impl SyntaxTree {
    /// Creates a syntax tree from a compilation-unit root node.
    pub fn new(root: CompilationUnitSyntax) -> Self {
        Self {
            root,
            generated: Arc::default(),
            index: OnceLock::new(),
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
        full_range: StableRange,
        is_recovered: bool,
    ) -> Option<SyntaxNodeView<'_>> {
        if source_id.is_generated() {
            return self.generated.find_node(source_id, kind, full_range, is_recovered);
        }

        self.indexed_node(source_id, kind, full_range, is_recovered)
            .map(|(node, _)| node)
    }

    /// Returns the ordinal of one node among the nodes of every source unit, in source order.
    ///
    /// Generated syntax numbers its own nodes with [`GeneratedSyntax::node_ordinal`].
    pub fn node_ordinal(
        &self,
        source_id: SourceId,
        kind: SyntaxKind,
        full_range: StableRange,
        is_recovered: bool,
    ) -> Option<usize> {
        self.indexed_node(source_id, kind, full_range, is_recovered)
            .map(|(_, ordinal)| ordinal)
    }

    /// Returns one node with its ordinal.
    fn indexed_node(
        &self,
        source_id: SourceId,
        kind: SyntaxKind,
        full_range: StableRange,
        is_recovered: bool,
    ) -> Option<(SyntaxNodeView<'_>, usize)> {
        let index = self.index.get_or_init(|| Arc::new(SyntaxIndex::new(&self.root)));
        let source_unit = index.source_units.get(&source_id)?;
        let source = self.root.source_units()[source_unit.position].source();
        let full_range = source.layout().full_text_range(full_range);

        let position = source_unit.find_node(kind, full_range, is_recovered)?;
        let node = &source_unit.nodes[position];

        Some((
            SyntaxNodeView::new(source, &node.node, node.start),
            source_unit.first_ordinal + position,
        ))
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

/// The nodes of every source unit by their positions.
struct SyntaxIndex {
    source_units: HashMap<SourceId, IndexedSourceUnit>,
}

struct IndexedSourceUnit {
    /// The position among the source units of the tree.
    position: usize,
    /// The number of nodes in the source units before this one.
    first_ordinal: usize,
    /// Every node in source order, so their starts ascend. A node comes before the nodes in it.
    nodes: Vec<IndexedSyntaxNode>,
}

struct IndexedSyntaxNode {
    node: GreenNode,
    start: TextSize,
}

impl SyntaxIndex {
    fn new(root: &CompilationUnitSyntax) -> Self {
        let mut source_units = HashMap::new();
        let mut first_ordinal = 0;

        for (position, source_unit) in root.source_units().iter().enumerate() {
            let mut nodes = Vec::new();

            walk_syntax_node(source_unit, |event| {
                if let SyntaxWalkEvent::EnterNode(node) = event {
                    // The root already owns each immutable source snapshot and its provenance.
                    nodes.push(IndexedSyntaxNode {
                        node: node.green_node().clone(),
                        start: node.start(),
                    });
                }

                SyntaxWalkControl::Continue
            });

            let node_count = nodes.len();

            nodes.shrink_to_fit();

            source_units.insert(
                source_unit.source().source_id(),
                IndexedSourceUnit { position, first_ordinal, nodes },
            );

            first_ordinal += node_count;
        }

        Self { source_units }
    }
}

impl IndexedSourceUnit {
    /// Returns the position of the outermost node with these properties.
    fn find_node(&self, kind: SyntaxKind, full_range: TextRange, is_recovered: bool) -> Option<usize> {
        let first = self.nodes.partition_point(|node| node.start < full_range.start());

        self.nodes[first..]
            .iter()
            .take_while(|node| node.start == full_range.start())
            .position(|node| {
                node.node.kind() == kind
                    && node.node.full_width() == full_range.len()
                    && node.node.is_recovered() == is_recovered
            })
            .map(|offset| first + offset)
    }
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
        let full_range = source_unit.source().layout().stable_full_range(source_unit.full_range());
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
                    source.layout().stable_full_range(source_unit.full_range()),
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
        assert!(std::mem::size_of::<super::IndexedSyntaxNode>() <= 2 * std::mem::size_of::<usize>());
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
