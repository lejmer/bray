use std::collections::BTreeMap;

use crate::{IdMap, SemanticDecoder, SemanticFamily, SemanticIds, SemanticValue, SemanticVisitor};

/// Ordinary inline data and descriptors preserved by an identity transfer, with child overrides.
/// Actual-type replay keeps protected and reached contents separate.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct DependencyValuePreservation<Projection> {
    preserved: bool,
    children: BTreeMap<Projection, Self>,
}

/// The preservation masks of selected semantic values, over the selector projections.
type SemanticPreservation<I> = DependencyValuePreservation<crate::ConstantProjectionKind<I>>;

impl<I: SemanticIds> SemanticValue<I> for SemanticPreservation<I> {
    const RECURSIVE: bool = true;
    const FAMILY: Option<SemanticFamily> = Some(SemanticFamily::Dependency);

    type Mapped<J: SemanticIds> = SemanticPreservation<J>;

    fn map_ids<J: SemanticIds, M: IdMap<I, J> + ?Sized>(&self, map: &mut M) -> Result<Self::Mapped<J>, M::Error> {
        self.try_map_projections(&mut |projection| projection.map_ids(map))
    }

    fn visit<V: SemanticVisitor<I> + ?Sized>(&self, visitor: &mut V) -> Result<(), V::Error> {
        self.preserved.visit(visitor)?;

        visitor.set(
            &self
                .children
                .iter()
                .map(|(projection, child)| (projection.clone(), child.clone()))
                .collect::<Vec<_>>(),
        )
    }

    /// Accepts only the canonical form: ordered selectors and no child equal to its default.
    fn decode<D: SemanticDecoder<I> + ?Sized>(decoder: &mut D) -> Result<Self, D::Error> {
        let preserved = decoder.value()?;
        let children = decoder.sequence(|decoder| decoder.value::<(crate::ConstantProjectionKind<I>, Self)>())?;

        if !children.windows(2).all(|pair| pair[0].0 < pair[1].0) {
            return Err(decoder.invalid(bray_diagnostics::DiagnosticSemanticValueDefect::PreservationSelectorOrder));
        }

        if !children
            .iter()
            .all(|(_, child)| child.preserved != preserved || !child.children.is_empty())
        {
            return Err(decoder.invalid(bray_diagnostics::DiagnosticSemanticValueDefect::PreservationRedundantEntry));
        }

        Ok(Self {
            preserved,
            children: children.into_iter().collect(),
        })
    }
}

impl<Projection> Default for DependencyValuePreservation<Projection> {
    fn default() -> Self {
        Self::none()
    }
}

impl<Projection> DependencyValuePreservation<Projection> {
    /// Records preservation of ordinary inline data and descriptors throughout the subtree.
    pub fn all() -> Self {
        Self { preserved: true, children: BTreeMap::new() }
    }

    /// Records identity alone, with no preserved contents.
    pub fn none() -> Self {
        Self { preserved: false, children: BTreeMap::new() }
    }

    /// Returns the default preservation of this subtree.
    pub fn preserves_value(&self) -> bool {
        self.preserved
    }

    /// Returns child overrides relative to the transferred input.
    pub fn children(&self) -> &BTreeMap<Projection, Self> {
        &self.children
    }
}

impl<Projection: Clone + Ord> DependencyValuePreservation<Projection> {
    /// Selects a subtree without copying explicit child overrides. Missing children inherit only the default.
    pub fn subtree(&self, path: &[Projection]) -> std::borrow::Cow<'_, Self> {
        let mut node = self;

        for projection in path {
            let Some(child) = node.children.get(projection) else {
                return std::borrow::Cow::Owned(Self {
                    preserved: node.preserved,
                    children: BTreeMap::new(),
                });
            };

            node = child;
        }

        std::borrow::Cow::Borrowed(node)
    }

    /// Selects a child subtree, inheriting this node's default when absent.
    pub fn projected(&self, projection: &Projection) -> Self {
        self.subtree(std::slice::from_ref(projection)).into_owned()
    }

    /// Creates a canonical subtree mask, omitting redundant default leaves.
    pub fn new(preserved: bool, mut children: BTreeMap<Projection, Self>) -> Self {
        children.retain(|_, child| child.preserved != preserved || !child.children.is_empty());

        Self { preserved, children }
    }

    /// Retains only preservation established by both transfers.
    pub fn intersection(&self, other: &Self) -> Self {
        let mut children = BTreeMap::new();

        let left_default = Self {
            preserved: self.preserved,
            children: BTreeMap::new(),
        };

        let right_default = Self {
            preserved: other.preserved,
            children: BTreeMap::new(),
        };

        for projection in self.children.keys().chain(other.children.keys()) {
            if children.contains_key(projection) {
                continue;
            }

            let left = self.children.get(projection).unwrap_or(&left_default);
            let right = other.children.get(projection).unwrap_or(&right_default);

            children.insert(projection.clone(), left.intersection(right));
        }

        Self::new(self.preserved && other.preserved, children)
    }

    /// Translates selectors while conservatively combining coincident children.
    pub fn try_map_projections<Other: Clone + Ord, Error>(
        &self,
        map: &mut impl FnMut(&Projection) -> Result<Other, Error>,
    ) -> Result<DependencyValuePreservation<Other>, Error> {
        let mut children: BTreeMap<Other, DependencyValuePreservation<Other>> = BTreeMap::new();

        for (projection, child) in &self.children {
            let projection = map(projection)?;
            let child = child.try_map_projections(map)?;

            children
                .entry(projection)
                .and_modify(|previous| *previous = previous.intersection(&child))
                .or_insert(child);
        }

        Ok(DependencyValuePreservation::new(self.preserved, children))
    }
}

#[cfg(test)]
mod tests {
    use super::DependencyValuePreservation as Mask;

    #[test]
    fn child_defaults_intersect_and_redundant_overrides_disappear() {
        let partial = Mask::new(true, [(0_u8, Mask::none()), (2, Mask::all())].into());
        let sparse = Mask::new(false, [(1, Mask::all())].into());

        assert_eq!(partial.children().len(), 1);
        assert_eq!(partial.projected(&1), Mask::all());
        assert_eq!(partial.projected(&0), Mask::none());

        assert_eq!(
            partial.subtree(&[3, 0]).as_ref(),
            &Mask::all(),
            "after selecting an implicit child, sibling overrides cannot reappear deeper in its subtree"
        );

        assert_eq!(partial.intersection(&sparse), sparse);
        assert_eq!(partial.intersection(&Mask::none()), Mask::none());
    }

    #[test]
    fn selector_mapping_intersects_colliding_overrides() {
        let mask = Mask::new(
            true,
            [
                (0_u8, Mask::none()),
                (1, Mask::new(false, [(2, Mask::all())].into())),
            ]
            .into(),
        );

        let mapped = mask
            .try_map_projections(&mut |_| Ok::<_, ()>(0_u8))
            .expect("test projection map succeeds");

        assert_eq!(mapped, Mask::new(true, [(0, Mask::none())].into()));
    }
}
