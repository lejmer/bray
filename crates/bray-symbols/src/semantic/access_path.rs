use std::sync::Arc;

use bray_base::shared_slice;

use crate::{SemanticIds, SemanticValue, StaticSymbolId, StructFieldSymbolId, SymbolIds, SymbolOrdinal};

/// The storage that an entry of a `borrows(...)` or `writes(...)` clause starts from.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
pub enum AccessPathRoot<I: SemanticIds = SymbolIds> {
    /// `self`.
    #[semantic(tag = 1)]
    Receiver,
    /// The parameter at this position of the declaration.
    #[semantic(tag = 2)]
    Parameter(SymbolOrdinal),
    /// `external`, the storage outside the program.
    #[semantic(tag = 3)]
    External,
    /// A static, or the raw pointer that a reference to native storage gives. A static with generic parameters has its
    /// arguments, because each list of arguments names storage of its own.
    #[semantic(tag = 4)]
    Static(I::Symbol<StaticSymbolId>, Option<I::Substitution>),
}

/// A step of an access path in a `borrows(...)` or `writes(...)` entry, after its root.
///
/// A field step selects on the target of a borrow, as in an expression.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
pub enum AccessPathStep<I: SemanticIds = SymbolIds> {
    /// A field of a struct.
    #[semantic(tag = 1)]
    Field(I::Symbol<StructFieldSymbolId>),
    /// An element of a tuple.
    #[semantic(tag = 2)]
    TupleElement(SymbolOrdinal),
    /// `.*`, the target of a borrow, a box or a raw pointer.
    #[semantic(tag = 3)]
    Target,
    /// `[i]`, one element of an array, a slice or a raw pointer. The step doesn't keep which one.
    #[semantic(tag = 4)]
    Element,
    /// `[a..b]`, a range of elements of an array, a slice or a raw pointer. The step doesn't keep which one.
    #[semantic(tag = 5)]
    Range,
}

/// An entry of a `borrows(...)` or `writes(...)` clause: a root and the steps after it.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
pub struct AccessPath<I: SemanticIds = SymbolIds> {
    root: AccessPathRoot<I>,
    steps: Arc<[AccessPathStep<I>]>,
    /// The kind of an entry of a `borrows(...)` clause written as a borrow of the path, such as `&item.name`.
    borrow: Option<crate::BorrowKind>,
}

impl<I: SemanticIds> AccessPath<I> {
    /// Creates a path from its root and the steps after it.
    pub fn new(root: AccessPathRoot<I>, steps: impl IntoIterator<Item = AccessPathStep<I>>) -> Self {
        Self { root, steps: shared_slice(steps), borrow: None }
    }

    /// Returns the entry that borrows this path with a borrow of the given kind.
    #[must_use]
    pub fn borrowed(mut self, kind: crate::BorrowKind) -> Self {
        self.borrow = Some(kind);

        self
    }

    /// Returns the kind of the borrow that the entry writes, or none for an entry that names the value of the path.
    pub const fn borrow(&self) -> Option<crate::BorrowKind> {
        self.borrow
    }

    /// Returns the storage that the path starts from.
    pub const fn root(&self) -> &AccessPathRoot<I> {
        &self.root
    }

    /// Whether the path starts from storage that no input of a call leads to.
    pub const fn is_outside(&self) -> bool {
        matches!(self.root, AccessPathRoot::External | AccessPathRoot::Static(..))
    }

    /// Returns the steps of the path after its root, in order.
    pub fn steps(&self) -> &[AccessPathStep<I>] {
        &self.steps
    }

    /// Whether what another entry names lies within what this one names. An element or a range covers every element or
    /// range of the same storage, because the steps don't keep which one they select.
    pub fn covers(&self, other: &Self) -> bool {
        self.root == other.root && Self::covers_kind(self.borrow, other.borrow) && other.steps.starts_with(&self.steps)
    }

    /// Whether an entry of the kind `kind` covers one of the kind `other` within its path. A borrow covers the borrows
    /// held in the storage that it reaches, and a mutable borrow covers a shared one. A value covers only values.
    pub const fn covers_kind(kind: Option<crate::BorrowKind>, other: Option<crate::BorrowKind>) -> bool {
        matches!(
            (kind, other),
            (Some(crate::BorrowKind::Mutable), _)
                | (Some(crate::BorrowKind::Shared), None | Some(crate::BorrowKind::Shared))
                | (None, None)
        )
    }
}

/// An `isolated(storage = ..., from = ...)` condition of a declaration: nothing that `from` reaches holds an indirection
/// whose target lies in the storage that `storage` names. Both paths have a step for each target that they go through,
/// also where the source doesn't write `.*`.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
pub struct Isolation<I: SemanticIds = SymbolIds> {
    storage: AccessPath<I>,
    from: AccessPath<I>,
}

impl<I: SemanticIds> Isolation<I> {
    /// Creates the condition from the storage that nothing points into and the path that it is isolated from.
    pub const fn new(storage: AccessPath<I>, from: AccessPath<I>) -> Self {
        Self { storage, from }
    }

    /// Returns the storage that nothing points into.
    pub const fn storage(&self) -> &AccessPath<I> {
        &self.storage
    }

    /// Returns the path, or `external`, that the storage is isolated from.
    pub const fn from(&self) -> &AccessPath<I> {
        &self.from
    }
}

/// What the `borrows(...)` and `writes(...)` clauses of a declaration, a lambda or a callable type name, and the
/// `isolated(...)` conditions of its `requires(...)` and `ensures(...)` clauses, for every call or in a `when(...)` group.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
pub struct AccessClauses<I: SemanticIds = SymbolIds> {
    borrows: Option<Arc<[AccessPath<I>]>>,
    writes: Option<Arc<[AccessPath<I>]>>,
    required: Arc<[Isolation<I>]>,
    isolated: Arc<[Isolation<I>]>,
    /// Whether the declaration is a foreign one. Its result can then lead outside the program unless a `borrows(...)`
    /// clause says something else.
    foreign: bool,
}

impl<I: SemanticIds> Default for AccessClauses<I> {
    fn default() -> Self {
        Self::new(None, None, [], [])
    }
}

impl<I: SemanticIds> AccessClauses<I> {
    /// Creates the clauses from the entries of each kind, or none for a clause that isn't there.
    pub fn new(
        borrows: Option<Arc<[AccessPath<I>]>>,
        writes: Option<Arc<[AccessPath<I>]>>,
        required: impl IntoIterator<Item = Isolation<I>>,
        isolated: impl IntoIterator<Item = Isolation<I>>,
    ) -> Self {
        Self {
            borrows,
            writes,
            required: shared_slice(required),
            isolated: shared_slice(isolated),
            foreign: false,
        }
    }

    /// Records whether these are the clauses of a foreign declaration.
    #[must_use]
    pub fn with_foreign(self, foreign: bool) -> Self {
        Self { foreign, ..self }
    }

    /// Returns the clauses of the same declaration with other entries.
    #[must_use]
    pub fn with_entries(
        &self,
        borrows: Option<Arc<[AccessPath<I>]>>,
        writes: Option<Arc<[AccessPath<I>]>>,
        required: impl IntoIterator<Item = Isolation<I>>,
        isolated: impl IntoIterator<Item = Isolation<I>>,
    ) -> Self {
        Self::new(borrows, writes, required, isolated).with_foreign(self.foreign)
    }

    /// Returns what the `borrows(...)` clause names, when there is one.
    pub fn borrows(&self) -> Option<&[AccessPath<I>]> {
        self.borrows.as_deref()
    }

    /// Returns the entries for storage that no input leads to, through which the result can lead there: a static or
    /// `external`. The result of a foreign declaration without a `borrows(...)` clause can lead outside the program.
    pub fn outside_borrows(&self) -> impl Iterator<Item = AccessPath<I>> {
        let external = (self.foreign && self.borrows.is_none()).then(|| AccessPath::new(AccessPathRoot::External, []));

        self.borrows()
            .unwrap_or_default()
            .iter()
            .filter(|entry| entry.is_outside())
            .cloned()
            .chain(external)
    }

    /// Returns what the `writes(...)` clause names, when there is one.
    pub fn writes(&self) -> Option<&[AccessPath<I>]> {
        self.writes.as_deref()
    }

    /// Returns the `isolated(...)` conditions that a call requires.
    pub fn required(&self) -> &[Isolation<I>] {
        &self.required
    }

    /// Returns the `isolated(...)` postconditions.
    pub fn isolated(&self) -> &[Isolation<I>] {
        &self.isolated
    }

    /// Returns the clauses that allow only what these and `other` both allow. They require what these require and promise
    /// what either promises. The promises of `other` that these don't have come first.
    pub fn narrowed_by(&self, other: &Self) -> Self {
        let both = |left: &Option<Arc<[AccessPath<I>]>>, right: &Option<Arc<[AccessPath<I>]>>| {
            let (Some(left), Some(right)) = (left, right) else {
                return left.clone().or_else(|| right.clone());
            };

            let within =
                |path: &&AccessPath<I>, others: &[AccessPath<I>]| others.iter().any(|other| other.covers(path));

            Some(
                left.iter()
                    .filter(|path| within(path, right))
                    .chain(right.iter().filter(|path| within(path, left) && !left.contains(path)))
                    .cloned()
                    .collect(),
            )
        };

        Self {
            borrows: both(&self.borrows, &other.borrows),
            writes: both(&self.writes, &other.writes),
            required: Arc::clone(&self.required),
            isolated: other
                .isolated
                .iter()
                .filter(|isolation| !self.isolated.contains(isolation))
                .chain(self.isolated.iter())
                .cloned()
                .collect(),
            foreign: self.foreign,
        }
    }

    /// Whether an entry names a static with generic parameters. What it names then depends on the arguments of a call.
    pub fn names_generic_static(&self) -> bool {
        [self.borrows(), self.writes()]
            .into_iter()
            .flatten()
            .flatten()
            .any(|path| matches!(path.root(), AccessPathRoot::Static(_, Some(_))))
    }

    /// Returns the clauses with other arguments for the statics that `borrows(...)` and `writes(...)` name.
    pub fn try_map_static_arguments<E>(
        &self,
        mut map: impl FnMut(&I::Substitution) -> Result<I::Substitution, E>,
    ) -> Result<Self, E> {
        let mut mapped = |paths: &Option<Arc<[AccessPath<I>]>>| {
            let Some(paths) = paths else {
                return Ok(None);
            };

            let paths = paths
                .iter()
                .map(|path| {
                    let mut path = path.clone();

                    if let AccessPathRoot::Static(_, Some(arguments)) = &mut path.root {
                        *arguments = map(arguments)?;
                    }

                    Ok(path)
                })
                .collect::<Result<_, E>>()?;

            Ok(Some(paths))
        };

        Ok(Self {
            borrows: mapped(&self.borrows)?,
            writes: mapped(&self.writes)?,
            required: Arc::clone(&self.required),
            isolated: Arc::clone(&self.isolated),
            foreign: self.foreign,
        })
    }

    /// Returns the clauses of a call that follows both these and `other`, with the `isolated(...)` postconditions of both.
    /// The call requires only the conditions of these.
    #[must_use]
    pub fn joined_with(&self, other: &Self) -> Self {
        let added = other.isolated.iter().filter(|isolation| !self.isolated.contains(isolation));

        Self {
            isolated: self.isolated.iter().chain(added).cloned().collect(),
            ..self.narrowed_by(other)
        }
    }

    /// Returns whether there is no clause and no such condition.
    pub fn is_empty(&self) -> bool {
        self.borrows.is_none() && self.writes.is_none() && self.required.is_empty() && self.isolated.is_empty()
    }
}
