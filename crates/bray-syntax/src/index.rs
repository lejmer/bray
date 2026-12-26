use std::slice;
use std::sync::OnceLock;

use bray_source::{TextRange, TextSize};

use crate::SyntaxKind;
use crate::green::{GreenElement, GreenNode, checked_add};
use crate::layout::is_body;

/// Finds the nodes of one source unit by their position.
///
/// It lists the nodes in a body when something looks for one of them, so reading one body visits no other.
#[derive(Debug)]
pub(crate) struct NodeIndex {
    /// The nodes outside the bodies, and the root of each body.
    surface: Box<[IndexedNode]>,
    /// The bodies in source order. None contains another.
    bodies: Box<[IndexedBody]>,
}

/// One node with its place in the source unit.
#[derive(Debug)]
pub(crate) struct IndexedNode {
    pub(crate) node: GreenNode,
    pub(crate) start: TextSize,
    /// The number of nodes before this one. A node comes before the nodes in it.
    pub(crate) ordinal: u32,
}

#[derive(Debug)]
struct IndexedBody {
    /// The position of the root among the surface nodes.
    root: usize,
    /// The nodes below the root.
    nodes: OnceLock<Box<[IndexedNode]>>,
}

impl NodeIndex {
    pub(crate) fn new(root: &GreenNode) -> Self {
        let mut bodies = Vec::new();

        let mut surface = vec![IndexedNode {
            // The index shares the immutable subtrees.
            node: root.clone(),
            start: TextSize::ZERO,
            ordinal: 0,
        }];

        list_nodes_below(root, TextSize::ZERO, 0, &mut surface, |parent, node, position| {
            let is_body = is_body(parent, node);

            if is_body {
                bodies.push(IndexedBody { root: position, nodes: OnceLock::new() });
            }

            !is_body
        });

        Self {
            surface: surface.into_boxed_slice(),
            bodies: bodies.into_boxed_slice(),
        }
    }

    /// Returns the outermost node with these properties.
    pub(crate) fn find(&self, kind: SyntaxKind, full_range: TextRange, is_recovered: bool) -> Option<&IndexedNode> {
        find_node(&self.surface, kind, full_range, is_recovered).or_else(|| {
            let after = self
                .bodies
                .partition_point(|body| self.surface[body.root].start <= full_range.start());

            let body = &self.bodies[after.checked_sub(1)?];
            let root = &self.surface[body.root];

            if checked_add(root.start, root.node.full_width(), "body end") < full_range.end() {
                return None;
            }

            let nodes = body.nodes.get_or_init(|| {
                let mut nodes = Vec::with_capacity(root.node.node_count() as usize - 1);

                list_nodes_below(&root.node, root.start, root.ordinal, &mut nodes, |_, _, _| true);

                nodes.into_boxed_slice()
            });

            find_node(nodes, kind, full_range, is_recovered)
        })
    }
}

/// Appends the nodes below `root` in source order.
///
/// `enters` gets the kind of the parent, the node and its position in the list. It returns whether to list the nodes
/// below that node.
fn list_nodes_below(
    root: &GreenNode,
    start: TextSize,
    ordinal: u32,
    nodes: &mut Vec<IndexedNode>,
    mut enters: impl FnMut(SyntaxKind, &GreenNode, usize) -> bool,
) {
    let mut offset = start;
    let mut ordinal = ordinal + 1;
    let mut pending = vec![(root.kind(), root.children().iter())];

    while let Some((parent, children)) = pending.last_mut() {
        let (parent, child) = (*parent, slice::Iter::next(children));

        match child {
            None => {
                pending.pop();
            }
            Some(GreenElement::Token(token)) => offset = checked_add(offset, token.full_width(), "indexed token end"),
            Some(GreenElement::Node(node)) => {
                let position = nodes.len();

                // The index shares the immutable subtrees.
                nodes.push(IndexedNode { node: node.clone(), start: offset, ordinal });

                if enters(parent, node, position) {
                    ordinal += 1;
                    pending.push((node.kind(), node.children().iter()));
                } else {
                    ordinal += node.node_count();
                    offset = checked_add(offset, node.full_width(), "indexed node end");
                }
            }
        }
    }
}

/// Returns the first of `nodes` with these properties. Their starts ascend.
fn find_node(
    nodes: &[IndexedNode],
    kind: SyntaxKind,
    full_range: TextRange,
    is_recovered: bool,
) -> Option<&IndexedNode> {
    let first = nodes.partition_point(|node| node.start < full_range.start());

    nodes[first..]
        .iter()
        .take_while(|node| node.start == full_range.start())
        .find(|node| {
            node.node.kind() == kind
                && node.node.full_width() == full_range.len()
                && node.node.is_recovered() == is_recovered
        })
}

#[cfg(test)]
mod tests {
    use super::IndexedNode;

    #[test]
    fn indexed_nodes_are_small() {
        assert!(std::mem::size_of::<IndexedNode>() <= 2 * std::mem::size_of::<usize>());
    }
}
