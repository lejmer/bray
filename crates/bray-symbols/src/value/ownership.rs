use std::sync::Arc;

use bray_base::{shared_slice, sorted_unique_shared_slice};
use bray_diagnostics::DiagnosticSemanticValueDefect;

use super::{ConstantTermId, DependencyValuePreservation};

/// One owned input embedded wherever its result condition holds.
/// This records identity rather than equality, borrowing, or a new trusted guarantee.
/// Contents preservation is separate. The owner's identity alone does not retain
/// its previous descendants.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, crate::SemanticValue)]
#[semantic(instance(Projection = crate::ConstantProjectionKind<I>, Input = I::ConstantTerm))]
#[semantic(family = Dependency)]
pub struct DependencyOwnedTransfer<Projection = super::ConstantProjectionKind, Input = ConstantTermId> {
    input: Input,
    output: Arc<[Projection]>,
    condition: Option<Input>,
    preservation: DependencyValuePreservation<Projection>,
}

impl<Projection, Input: Clone> DependencyOwnedTransfer<Projection, Input> {
    /// Records the exact input and its owning path within the returned value.
    pub fn new(input: Input, output: impl IntoIterator<Item = Projection>) -> Self {
        Self {
            input,
            output: shared_slice(output),
            condition: None,
            preservation: DependencyValuePreservation::none(),
        }
    }

    /// Limits the identity transfer to the ordinary active-result condition.
    pub fn with_condition(mut self, condition: Option<Input>) -> Self {
        self.condition = condition;

        self
    }

    /// Returns the ordinary result condition, or None for unconditional ownership.
    pub fn condition(&self) -> Option<Input> {
        self.condition.clone()
    }

    /// Returns the formal input or owned input projection.
    pub fn input(&self) -> Input {
        self.input.clone()
    }

    /// Returns the owning path relative to the complete result.
    pub fn output(&self) -> &[Projection] {
        &self.output
    }

    /// Records which input contents survive the identity transfer.
    pub fn with_preservation(mut self, preservation: DependencyValuePreservation<Projection>) -> Self {
        self.preservation = preservation;

        self
    }

    /// Returns the contents-preservation mask relative to the input.
    pub fn preservation(&self) -> &DependencyValuePreservation<Projection> {
        &self.preservation
    }

    /// Compares the identity mapping independently of preserved contents.
    pub fn same_identity(&self, other: &Self) -> bool
    where
        Projection: PartialEq,
        Input: PartialEq,
    {
        self.input == other.input && self.output == other.output && self.condition == other.condition
    }
}

/// The complete owning layouts possible at a callable's normal return.
/// Alternatives preserve complete-carrier boundaries and simultaneous field mappings.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, crate::SemanticValue)]
#[semantic(instance(Projection = crate::ConstantProjectionKind<I>, Input = I::ConstantTerm))]
#[semantic(family = Dependency, recursive)]
pub enum DependencyOwnedResult<Projection = super::ConstantProjectionKind, Input = ConstantTermId> {
    /// One complete input moves into a result subvalue.
    #[semantic(tag = 1)]
    Transfer(DependencyOwnedTransfer<Projection, Input>),
    /// All mappings occur together. An empty collection transports no caller input.
    #[semantic(tag = 2)]
    All(#[semantic(set)] Arc<[Self]>),
    /// One of these complete owning layouts occurs.
    #[semantic(tag = 3)]
    Choice(#[semantic(set)] Arc<[Self]>),
    /// This layout occurs only under the ordinary normal-result condition.
    #[semantic(tag = 4)]
    Case {
        condition: Input,
        result: Arc<Self>,
    },
}

impl<Projection, Input> Default for DependencyOwnedResult<Projection, Input> {
    fn default() -> Self {
        Self::All(Arc::new([]))
    }
}

impl<Projection: Clone + Ord, Input: Clone + Ord> DependencyOwnedResult<Projection, Input> {
    /// Selects only this complete owner's mappings, retaining empty alternatives.
    /// Guards on discarded descendant mappings do not constrain the owner.
    /// Actual child mappings must be selected from the current contents separately.
    pub fn root_layout(&self) -> Self {
        match self {
            Self::Transfer(transfer) if transfer.output().is_empty() => self.clone(),
            Self::Transfer(_) => Self::default(),
            Self::All(values) => Self::all(values.iter().map(Self::root_layout)),
            Self::Choice(values) => Self::choice(values.iter().map(Self::root_layout)),
            Self::Case { condition, result } => {
                let result = result.root_layout();

                if result.is_empty() {
                    Self::default()
                } else {
                    Self::case(condition.clone(), result)
                }
            }
        }
    }

    /// Retains a complete alternative's ordinary shape, including empty layouts.
    /// Distributes guards over choices and orders them so repeated joins remain canonical.
    pub fn case(condition: Input, result: Self) -> Self {
        match result {
            Self::Choice(values) => {
                Self::choice(values.iter().map(|value| Self::case(condition.clone(), value.clone())))
            }
            Self::Case { condition: previous, result } if previous < condition => {
                Self::case(previous, Self::case(condition, result.as_ref().clone()))
            }
            Self::Case { condition: previous, result } if previous == condition => {
                Self::Case { condition: previous, result }
            }
            result => Self::Case { condition, result: Arc::new(result) },
        }
    }

    /// Rebuilds the layout through its canonicalizing constructors.
    pub fn canonical(&self) -> Self {
        match self {
            Self::Transfer(_) => self.clone(),
            Self::All(values) => Self::all(values.iter().map(Self::canonical)),
            Self::Choice(values) => Self::choice(values.iter().map(Self::canonical)),
            Self::Case { condition, result } => Self::case(condition.clone(), result.canonical()),
        }
    }

    /// Checks that the layout is already in the form [`Self::canonical`] builds. Each node is
    /// checked against its children's shapes only, so one walk names the first condition that
    /// rebuilding would change.
    pub fn check_canonical(&self) -> Result<(), DiagnosticSemanticValueDefect> {
        let mut pending = vec![self];

        while let Some(value) = pending.pop() {
            match value {
                Self::Transfer(_) => {}
                Self::All(values) => {
                    if values.iter().any(|value| matches!(value, Self::All(_))) {
                        return Err(DiagnosticSemanticValueDefect::OwnershipAllNested);
                    }

                    if values.len() == 1 {
                        return Err(DiagnosticSemanticValueDefect::OwnershipAllSingle);
                    }

                    if !values.is_sorted_by(|left, right| left < right) {
                        return Err(DiagnosticSemanticValueDefect::SetOrder);
                    }

                    pending.extend(values.iter());
                }
                Self::Choice(values) => {
                    if values.iter().any(|value| matches!(value, Self::Choice(_))) {
                        return Err(DiagnosticSemanticValueDefect::OwnershipChoiceNested);
                    }

                    match values.len() {
                        0 => return Err(DiagnosticSemanticValueDefect::OwnershipChoiceEmpty),
                        1 => return Err(DiagnosticSemanticValueDefect::OwnershipChoiceSingle),
                        _ => {}
                    }

                    if !values.is_sorted_by(|left, right| left < right) {
                        return Err(DiagnosticSemanticValueDefect::SetOrder);
                    }

                    pending.extend(values.iter());
                }
                Self::Case { condition, result } => {
                    match result.as_ref() {
                        Self::Choice(_) => return Err(DiagnosticSemanticValueDefect::OwnershipCaseOverChoice),
                        Self::Case { condition: inner, .. } if inner < condition => {
                            return Err(DiagnosticSemanticValueDefect::OwnershipCaseOrder);
                        }
                        Self::Case { condition: inner, .. } if inner == condition => {
                            return Err(DiagnosticSemanticValueDefect::OwnershipCaseRepeated);
                        }
                        _ => {}
                    }

                    pending.push(result);
                }
            }
        }

        Ok(())
    }

    /// Combines simultaneous mappings without retaining redundant nested conjunctions.
    pub fn all(values: impl IntoIterator<Item = Self>) -> Self {
        let mut flattened = Vec::new();

        for value in values {
            match value {
                Self::All(values) => flattened.extend(values.iter().cloned()),
                value => flattened.push(value),
            }
        }

        let values = sorted_unique_shared_slice(flattened);

        if let [value] = values.as_ref() {
            value.clone()
        } else {
            Self::All(values)
        }
    }

    /// Combines possible layouts while preserving alternatives with no transferred input.
    pub fn choice(values: impl IntoIterator<Item = Self>) -> Self {
        let mut flattened = Vec::new();

        for value in values {
            match value {
                Self::Choice(values) => flattened.extend(values.iter().cloned()),
                value => flattened.push(value),
            }
        }

        let values = sorted_unique_shared_slice(flattened);

        match values.as_ref() {
            [] => Self::default(),
            [value] => value.clone(),
            _ => Self::Choice(values),
        }
    }
}

impl<Projection, Input> DependencyOwnedResult<Projection, Input> {
    /// Whether no caller-owned input is transported.
    pub fn is_empty(&self) -> bool {
        match self {
            Self::Transfer(_) => false,
            Self::All(values) | Self::Choice(values) => values.iter().all(Self::is_empty),
            Self::Case { result, .. } => result.is_empty(),
        }
    }

    /// Visits ordinary layout and exact-move conditions.
    pub fn conditions(&self) -> impl Iterator<Item = &Input> {
        let mut pending = vec![self];

        std::iter::from_fn(move || {
            while let Some(value) = pending.pop() {
                match value {
                    Self::Transfer(transfer) => {
                        if let Some(condition) = &transfer.condition {
                            return Some(condition);
                        }
                    }
                    Self::All(values) | Self::Choice(values) => pending.extend(values.iter().rev()),
                    Self::Case { condition, result } => {
                        pending.push(result);

                        return Some(condition);
                    }
                }
            }

            None
        })
    }

    /// Returns input identities transferred in every normal owning alternative.
    /// A conditional transfer alone does not establish unconditional ownership.
    /// Contents are retained only according to each transfer's preservation mask.
    pub fn guaranteed_transfers(&self) -> std::collections::BTreeSet<DependencyOwnedTransfer<Projection, Input>>
    where
        Projection: Clone + Ord,
        Input: Clone + Ord,
    {
        self.guaranteed_transfers_under(&[])
    }

    /// Returns mappings guaranteed when the supplied ordinary conditions hold.
    /// Unknown guards and possible empty alternatives cannot establish a transfer.
    pub fn guaranteed_transfers_under(
        &self,
        conditions: &[Input],
    ) -> std::collections::BTreeSet<DependencyOwnedTransfer<Projection, Input>>
    where
        Projection: Clone + Ord,
        Input: Clone + Ord,
    {
        match self {
            Self::Transfer(transfer)
                if transfer
                    .condition
                    .as_ref()
                    .is_none_or(|condition| conditions.contains(condition)) =>
            {
                [transfer.clone().with_condition(None)].into()
            }
            Self::Case { condition, result } if conditions.contains(condition) => {
                result.guaranteed_transfers_under(conditions)
            }
            Self::Transfer(_) | Self::Case { .. } => Default::default(),
            Self::All(values) => {
                let mut shared = std::collections::BTreeMap::<_, DependencyOwnedTransfer<Projection, Input>>::new();

                for transfer in values.iter().flat_map(|value| value.guaranteed_transfers_under(conditions)) {
                    shared
                        .entry((transfer.input.clone(), transfer.output.clone(), transfer.condition.clone()))
                        .and_modify(|previous| {
                            previous.preservation = previous.preservation.intersection(&transfer.preservation);
                        })
                        .or_insert(transfer);
                }

                shared.into_values().collect()
            }
            Self::Choice(values) => Self::common_transfers(values.iter(), conditions),
        }
    }

    /// Reads the guaranteed transfers shared by every admitted ownership alternative.
    pub fn common_transfers<'a>(
        layouts: impl IntoIterator<Item = &'a Self>,
        conditions: &[Input],
    ) -> std::collections::BTreeSet<DependencyOwnedTransfer<Projection, Input>>
    where
        Self: 'a,
        Projection: Clone + Ord,
        Input: Clone + Ord,
    {
        let mut layouts = layouts.into_iter();

        let Some(first) = layouts.next() else {
            return Default::default();
        };

        let mut shared = first.guaranteed_transfers_under(conditions);

        for layout in layouts {
            if shared.is_empty() {
                break;
            }

            let incoming = layout.guaranteed_transfers_under(conditions);

            shared = shared
                .into_iter()
                .filter_map(|mut transfer| {
                    let other = incoming.iter().find(|other| transfer.same_identity(other))?;

                    transfer.preservation = transfer.preservation.intersection(&other.preservation);

                    Some(transfer)
                })
                .collect();
        }

        shared
    }

    /// Returns mappings guaranteed whenever one visited transfer occurs under the supplied conditions.
    /// Only simultaneous layouts on that transfer's own path qualify. Another alternative cannot.
    pub fn transfers_with(
        &self,
        occurrence: &DependencyOwnedTransfer<Projection, Input>,
        conditions: &[Input],
    ) -> std::collections::BTreeSet<DependencyOwnedTransfer<Projection, Input>>
    where
        Projection: Clone + Ord,
        Input: Clone + Ord,
    {
        let mut companions = std::collections::BTreeSet::new();

        let found = self.collect_transfers_with(occurrence, conditions, &mut companions);

        assert!(found, "a visited transfer belongs to the layout that produced it");

        companions
    }

    fn collect_transfers_with(
        &self,
        occurrence: &DependencyOwnedTransfer<Projection, Input>,
        conditions: &[Input],
        companions: &mut std::collections::BTreeSet<DependencyOwnedTransfer<Projection, Input>>,
    ) -> bool
    where
        Projection: Clone + Ord,
        Input: Clone + Ord,
    {
        let values = match self {
            // The visited reference identifies one occurrence even when equal moves repeat.
            Self::Transfer(transfer) => return std::ptr::eq(transfer, occurrence),
            Self::Case { result, .. } => return result.collect_transfers_with(occurrence, conditions, companions),
            Self::Choice(values) => {
                return values
                    .iter()
                    .any(|value| value.collect_transfers_with(occurrence, conditions, companions));
            }
            Self::All(values) => values,
        };

        if !values
            .iter()
            .any(|value| value.collect_transfers_with(occurrence, conditions, companions))
        {
            return false;
        }

        companions.extend(self.guaranteed_transfers_under(conditions));

        true
    }

    /// Visits exact moves with the ordinary conditions of their complete alternatives.
    pub fn guarded_transfers(
        &self,
    ) -> impl Iterator<Item = (&DependencyOwnedTransfer<Projection, Input>, Vec<&Input>)> {
        let mut pending = vec![(self, Vec::new())];

        std::iter::from_fn(move || {
            while let Some((value, mut conditions)) = pending.pop() {
                match value {
                    Self::Transfer(transfer) => return Some((transfer, conditions)),
                    Self::All(values) | Self::Choice(values) => {
                        pending.extend(values.iter().rev().map(|value| (value, conditions.clone())))
                    }
                    Self::Case { condition, result } => {
                        conditions.push(condition);
                        pending.push((result, conditions));
                    }
                }
            }

            None
        })
    }

    /// Visits exact moves in every possible owning layout.
    pub fn transfers(&self) -> impl Iterator<Item = &DependencyOwnedTransfer<Projection, Input>> {
        let mut pending = vec![self];

        std::iter::from_fn(move || {
            while let Some(value) = pending.pop() {
                match value {
                    Self::Transfer(transfer) => return Some(transfer),
                    Self::All(values) | Self::Choice(values) => pending.extend(values.iter().rev()),
                    Self::Case { result, .. } => pending.push(result),
                }
            }

            None
        })
    }
}

impl<Projection, Input> DependencyOwnedResult<Projection, Input> {
    /// Rewrites exact mappings while retaining simultaneous and alternative layouts.
    /// Omitting an inexpressible ordinary condition conservatively retains its possible layout.
    pub fn try_map<OtherProjection: Clone + Ord, OtherInput: Clone + Ord, Error>(
        &self,
        map: &mut impl FnMut(
            &DependencyOwnedTransfer<Projection, Input>,
        ) -> Result<DependencyOwnedResult<OtherProjection, OtherInput>, Error>,
        condition: &mut impl FnMut(&Input) -> Result<Option<OtherInput>, Error>,
    ) -> Result<DependencyOwnedResult<OtherProjection, OtherInput>, Error> {
        match self {
            Self::Transfer(transfer) => map(transfer),
            Self::Case { condition: guard, result } => {
                let guard = condition(guard)?;
                let result = result.try_map(map, condition)?;

                Ok(match guard {
                    Some(guard) => DependencyOwnedResult::case(guard, result),
                    None => result,
                })
            }
            Self::All(values) => values
                .iter()
                .map(|value| value.try_map(map, condition))
                .collect::<Result<Vec<_>, _>>()
                .map(DependencyOwnedResult::all),
            Self::Choice(values) => values
                .iter()
                .map(|value| value.try_map(map, condition))
                .collect::<Result<Vec<_>, _>>()
                .map(DependencyOwnedResult::choice),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{DependencyOwnedResult, DependencyOwnedTransfer};

    type Layout = DependencyOwnedResult<u8, u8>;

    #[test]
    fn canonical_checks_name_the_condition_that_rebuilding_changes() {
        use bray_diagnostics::DiagnosticSemanticValueDefect as Defect;
        use std::sync::Arc;

        let first = Layout::Transfer(DependencyOwnedTransfer::new(1, []));
        let second = Layout::Transfer(DependencyOwnedTransfer::new(2, []));
        let raw_all = |values: &[Layout]| Layout::All(Arc::from(values));
        let raw_choice = |values: &[Layout]| Layout::Choice(Arc::from(values));
        let raw_case = |condition, result: Layout| Layout::Case { condition, result: Arc::new(result) };

        for (layout, expected) in [
            (first.clone(), Ok(())),
            (Layout::default(), Ok(())),
            (Layout::all([first.clone(), second.clone()]), Ok(())),
            (Layout::choice([first.clone(), second.clone()]), Ok(())),
            (Layout::case(3, Layout::case(4, first.clone())), Ok(())),
            (Layout::case(3, Layout::choice([first.clone(), second.clone()])), Ok(())),
            (
                raw_all(&[raw_all(&[first.clone(), second.clone()]), Layout::default()]),
                Err(Defect::OwnershipAllNested),
            ),
            (raw_all(std::slice::from_ref(&first)), Err(Defect::OwnershipAllSingle)),
            (raw_all(&[second.clone(), first.clone()]), Err(Defect::SetOrder)),
            (raw_all(&[first.clone(), first.clone()]), Err(Defect::SetOrder)),
            (
                raw_choice(&[
                    raw_choice(&[first.clone(), second.clone()]),
                    Layout::default(),
                ]),
                Err(Defect::OwnershipChoiceNested),
            ),
            (raw_choice(&[]), Err(Defect::OwnershipChoiceEmpty)),
            (raw_choice(std::slice::from_ref(&first)), Err(Defect::OwnershipChoiceSingle)),
            (raw_choice(&[second.clone(), first.clone()]), Err(Defect::SetOrder)),
            (
                raw_case(3, raw_choice(&[first.clone(), second.clone()])),
                Err(Defect::OwnershipCaseOverChoice),
            ),
            (raw_case(4, raw_case(3, first.clone())), Err(Defect::OwnershipCaseOrder)),
            (raw_case(3, raw_case(3, first.clone())), Err(Defect::OwnershipCaseRepeated)),
            (raw_all(&[first.clone(), raw_choice(&[])]), Err(Defect::OwnershipChoiceEmpty)),
        ] {
            let result = layout.check_canonical();

            assert_eq!(result, expected, "{layout:?}");
            assert_eq!(result.is_ok(), layout == layout.canonical(), "{layout:?}");
        }
    }

    #[test]
    fn root_layout_drops_discarded_child_guards_and_keeps_empty_choices() {
        let root = Layout::Transfer(DependencyOwnedTransfer::new(1, []));
        let child = Layout::Transfer(DependencyOwnedTransfer::new(2, [0]));
        let layout = Layout::all([root.clone(), Layout::case(3, child.clone())]);

        assert_eq!(layout.root_layout(), root);
        assert_eq!(Layout::case(3, child).root_layout(), Layout::default());

        assert_eq!(
            Layout::choice([layout, Layout::default()]).root_layout(),
            Layout::choice([root.clone(), Layout::default()]),
        );

        assert_eq!(Layout::case(4, root.clone()).root_layout(), Layout::case(4, root));
    }

    #[test]
    fn guaranteed_identity_intersects_contents_in_choices_and_duplicate_mappings() {
        use super::DependencyValuePreservation;

        let partial = DependencyValuePreservation::new(true, [(0, DependencyValuePreservation::none())].into());
        let complete = DependencyOwnedTransfer::new(5, [0]).with_preservation(DependencyValuePreservation::all());
        let changed = complete.clone().with_preservation(partial);

        assert!(complete.same_identity(&changed));

        for layout in [
            Layout::choice([
                Layout::Transfer(complete.clone()),
                Layout::Transfer(changed.clone()),
            ]),
            Layout::all([
                Layout::Transfer(complete),
                Layout::Transfer(changed.clone()),
            ]),
        ] {
            assert_eq!(layout.guaranteed_transfers(), [changed.clone()].into());
        }
    }

    #[test]
    fn guaranteed_transfers_require_the_same_move_in_every_alternative() {
        let common = DependencyOwnedTransfer::new(5, [0]);
        let other = DependencyOwnedTransfer::new(7, [1]);

        let simultaneous = Layout::all([
            Layout::Transfer(common.clone()),
            Layout::Transfer(other.clone()),
        ]);

        let choice = Layout::choice([simultaneous.clone(), Layout::Transfer(common.clone())]);

        assert_eq!(choice.guaranteed_transfers(), [common.clone()].into());
        assert_eq!(simultaneous.guaranteed_transfers(), [common.clone(), other].into());
        assert!(Layout::case(2, simultaneous).guaranteed_transfers().is_empty());
        assert!(Layout::choice([choice, Layout::default()]).guaranteed_transfers().is_empty());

        let conditional = Layout::Transfer(common.clone().with_condition(Some(2)));

        assert!(conditional.guaranteed_transfers().is_empty());
        assert!(conditional.guaranteed_transfers_under(&[3]).is_empty());
        assert_eq!(conditional.guaranteed_transfers_under(&[2]), [common.clone()].into());

        assert_eq!(
            Layout::case(2, conditional.clone()).guaranteed_transfers_under(&[2]),
            [common.clone()].into()
        );

        assert!(
            Layout::choice([conditional.clone(), Layout::default()])
                .guaranteed_transfers_under(&[2])
                .is_empty()
        );

        assert!(
            Layout::choice([
                conditional,
                Layout::Transfer(common.with_condition(Some(3)))
            ])
            .guaranteed_transfers_under(&[2])
            .is_empty()
        );
    }

    #[test]
    fn simultaneous_transfers_follow_only_the_visited_alternative() {
        let owner = DependencyOwnedTransfer::new(5, []);
        let child = DependencyOwnedTransfer::new(7, [0]);

        let layout = Layout::choice([
            Layout::case(
                2,
                Layout::all([
                    Layout::Transfer(owner.clone()),
                    Layout::Transfer(child.clone()),
                ]),
            ),
            Layout::case(3, Layout::Transfer(owner.clone())),
        ]);

        let (visited, guards) = layout
            .guarded_transfers()
            .find(|(transfer, _)| **transfer == child)
            .expect("the child transfer is visited");

        assert_eq!(guards, vec![&2]);
        assert!(layout.guaranteed_transfers_under(&[2]).is_empty());
        assert_eq!(layout.transfers_with(visited, &[2]), [owner.clone(), child.clone()].into());

        let separate = Layout::choice([
            Layout::Transfer(owner),
            Layout::case(2, Layout::Transfer(child.clone())),
        ]);

        let (visited, _) = separate
            .guarded_transfers()
            .find(|(transfer, _)| **transfer == child)
            .expect("the child transfer is visited");

        assert!(separate.transfers_with(visited, &[2]).is_empty());
    }

    #[test]
    fn guarded_loop_alternatives_reach_a_fixed_point() {
        let original = Layout::choice([
            Layout::Transfer(DependencyOwnedTransfer::new(7, [])),
            Layout::default(),
        ]);

        let expected = Layout::choice([
            original.clone(),
            Layout::case(2, original.clone()),
            Layout::case(3, original.clone()),
            Layout::case(2, Layout::case(3, original.clone())),
        ]);

        let mut current = original;

        for _ in 0..32 {
            current = Layout::choice([
                current.clone(),
                Layout::case(2, current.clone()),
                Layout::case(3, current),
            ]);
        }

        assert_eq!(current, expected);

        assert_eq!(Layout::case(2, current.clone()), Layout::case(2, Layout::case(2, current)));
    }

    #[test]
    fn guarded_layouts_keep_complete_alternatives_and_empty_cases() {
        let layout = Layout::all([
            Layout::Transfer(DependencyOwnedTransfer::new(5, [0])),
            Layout::Transfer(DependencyOwnedTransfer::new(7, [1])),
        ]);

        let forward = Layout::case(2, Layout::case(3, layout.clone()));
        let reverse = Layout::case(3, Layout::case(2, layout.clone()));

        assert_eq!(forward, reverse);
        assert_eq!(forward.guarded_transfers().count(), 2);

        assert!(forward.guarded_transfers().all(|(_, guards)| guards == vec![&2, &3]));

        assert_eq!(
            Layout::case(2, Layout::default()),
            Layout::Case {
                condition: 2,
                result: std::sync::Arc::new(Layout::default()),
            }
        );

        assert_eq!(layout.transfers().count(), 2);
    }
}
