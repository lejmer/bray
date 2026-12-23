use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use crate::{
    BoundExpression, BoundExpressionId, BoundReferenceTarget, BoundStructuredExpressionKind, BoundUnit,
    CheckedExpressionTypes, ConstructionTarget, SelectedArgument, SelectedCall, SelectedCallableReference,
    SelectedConstructionInput, SelectedIterationSource, SelectedOperation, SelectedPropagation,
    SelectedTraitView,
};
use bray_symbols::StaticReferenceSelection;

/// The exact checked semantic choice attached to one expression occurrence.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum SemanticSelection {
    /// The exact value selected for a subject-dependent pattern reference.
    Reference(BoundReferenceTarget),
    /// The declared function that a name or a member path stands for as a value.
    CallableReference(SelectedCallableReference),
    /// The exact closed generic static instance selected for a source reference.
    StaticReference(StaticReferenceSelection),
    /// An exact callable, ABI, witness set, and argument mapping.
    Call(SelectedCall),
    /// An exact member, operator, index, construction, conversion, or implementation operation.
    Operation(SelectedOperation),
    /// Exact iteration protocols and operations.
    Iteration(SelectedIterationSource),
    /// An exact lexical or current-run propagation decision.
    Propagation(SelectedPropagation),
    /// The matching enter and exit declarations for a scoped-use expression.
    ScopedUse(crate::SelectedScopedUse),
}

impl SemanticSelection {
    /// Returns the selected expression result type when the selection determines one.
    pub fn result_type(&self) -> Option<bray_symbols::TypeId> {
        match self {
            Self::Reference(_) | Self::CallableReference(_) | Self::StaticReference(_) => None,
            Self::Call(call) => Some(call.resolution().result().ty()),
            Self::Operation(operation) => operation.result_type(),
            Self::Iteration(_) => None,
            Self::Propagation(_) => None,
            Self::ScopedUse(_) => None,
        }
    }

    /// Returns the predicate that the selection calls.
    pub fn predicate(&self) -> Option<bray_symbols::PredicateInstanceData> {
        match self {
            Self::Call(call) => call.target().predicate(),
            _ => None,
        }
    }
}

/// One source-correlated expression and its exact semantic selection.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct SemanticSelectionEntry {
    expression: BoundExpressionId,
    selection: SemanticSelection,
}

impl SemanticSelectionEntry {
    /// Creates one expression selection entry.
    pub const fn new(expression: BoundExpressionId, selection: SemanticSelection) -> Self {
        Self { expression, selection }
    }

    /// Returns the exact expression occurrence.
    pub const fn expression(&self) -> BoundExpressionId {
        self.expression
    }

    /// Returns the selected semantic operation.
    pub const fn selection(&self) -> &SemanticSelection {
        &self.selection
    }
}

/// A malformed checked semantic-selection table.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum SemanticSelectionTableBuildError {
    /// Expression types describe another bound unit.
    ForeignExpressionTypes {
        /// Bound unit requested by the selection table.
        expected_unit: crate::BoundUnitId,
        /// Bound unit category requested by the selection table.
        expected_kind: crate::BoundUnitKind,
        /// Bound unit described by the supplied expression types.
        actual_unit: crate::BoundUnitId,
        /// Bound unit category described by the supplied expression types.
        actual_kind: crate::BoundUnitKind,
    },
    /// A selection belongs to another bound unit or names no committed expression.
    InvalidExpression(BoundExpressionId),
    /// More than one selection was supplied for one expression occurrence.
    DuplicateExpression(BoundExpressionId),
    /// A selection category does not match its bound expression.
    SelectionKindMismatch(BoundExpressionId),
    /// A selected value result disagrees with the final checked expression type.
    ResultTypeMismatch(BoundExpressionId),
    /// A selected conversion source disagrees with its bound operand type.
    OperandTypeMismatch(BoundExpressionId),
    /// An implementation requirement disagrees with its bound subject type.
    SubjectTypeMismatch(BoundExpressionId),
}

/// Complete immutable semantic selections for one checked bound unit.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct CheckedSemanticSelections {
    unit: crate::BoundUnitId,
    kind: crate::BoundUnitKind,
    entries: Arc<[SemanticSelectionEntry]>,
    box_views: Arc<BTreeMap<BoundExpressionId, SelectedTraitView>>,
}

impl CheckedSemanticSelections {
    /// Creates one validated table in canonical expression-ID order.
    pub fn try_new(
        unit: &BoundUnit,
        types: &CheckedExpressionTypes,
        entries: impl IntoIterator<Item = SemanticSelectionEntry>,
    ) -> Result<Self, SemanticSelectionTableBuildError> {
        if types.unit() != unit.unit() || types.kind() != unit.key().kind() {
            return Err(SemanticSelectionTableBuildError::ForeignExpressionTypes {
                expected_unit: unit.unit(),
                expected_kind: unit.key().kind(),
                actual_unit: types.unit(),
                actual_kind: types.kind(),
            });
        }

        let mut entries = entries.into_iter().collect::<Vec<_>>();

        entries.sort_unstable_by_key(SemanticSelectionEntry::expression);

        if let Some(pair) = entries.windows(2).find(|pair| pair[0].expression() == pair[1].expression()) {
            return Err(SemanticSelectionTableBuildError::DuplicateExpression(pair[0].expression()));
        }

        let mut selections = Self {
            unit: unit.unit(),
            kind: unit.key().kind(),
            entries: entries.into(),
            box_views: Arc::default(),
        };

        for entry in selections.entries() {
            validate_entry(unit, types, &selections, entry)?;
        }

        retain_callable_value_sources(unit, Arc::make_mut(&mut selections.entries), &selections.box_views);

        Ok(selections)
    }

    /// Returns these selections with what each box needs that becomes a box of a trait view in its place.
    pub fn with_box_views(mut self, unit: &BoundUnit, views: BTreeMap<BoundExpressionId, SelectedTraitView>) -> Self {
        if views.is_empty() {
            return self;
        }

        self.box_views = Arc::new(views);

        retain_callable_value_sources(unit, Arc::make_mut(&mut self.entries), &self.box_views);

        self
    }

    /// Returns what the box of an expression needs to become a box of a trait view in its place, when it does.
    pub fn box_view(&self, expression: BoundExpressionId) -> Option<&SelectedTraitView> {
        self.box_views.get(&expression)
    }

    /// Returns what each box needs that becomes a box of a trait view in its place.
    pub fn box_views(&self) -> impl Iterator<Item = (BoundExpressionId, &SelectedTraitView)> {
        self.box_views.iter().map(|(expression, view)| (*expression, view))
    }

    /// Returns the exact bound unit described by these selections.
    pub const fn unit(&self) -> crate::BoundUnitId {
        self.unit
    }

    /// Returns the semantic category of the selected bound unit.
    pub const fn kind(&self) -> crate::BoundUnitKind {
        self.kind
    }

    /// Returns selections in canonical expression-ID order.
    pub fn entries(&self) -> &[SemanticSelectionEntry] {
        &self.entries
    }

    /// Returns the invocation whose preconditions belong to this checked execution site.
    pub fn invoked_callable(&self, site: crate::BoundExecutionSite) -> Option<bray_symbols::CallableInstanceData> {
        let selection = self.expression(site.expression()?)?;

        match (site, selection) {
            (crate::BoundExecutionSite::Node(_), SemanticSelection::Call(call)) => match call.target() {
                crate::BoundCallableTarget::Declaration(callable)
                | crate::BoundCallableTarget::TraitView { member: callable, .. } => Some(callable),
                _ => None,
            },
            (crate::BoundExecutionSite::Node(_), SemanticSelection::Operation(operation)) => {
                operation.invoked_callable()
            }
            (crate::BoundExecutionSite::Iterate(_), SemanticSelection::Iteration(iteration)) => {
                Some(iteration.iterate())
            }
            (crate::BoundExecutionSite::Next(_), SemanticSelection::Iteration(iteration)) => Some(iteration.next()),
            (crate::BoundExecutionSite::ScopedEnter(_), SemanticSelection::ScopedUse(scoped)) => Some(scoped.enter().0),
            (crate::BoundExecutionSite::ScopedExit(_), SemanticSelection::ScopedUse(scoped)) => Some(scoped.exit().0),
            _ => None,
        }
    }

    /// Returns the exact semantic selection for one expression occurrence.
    pub fn expression(&self, expression: BoundExpressionId) -> Option<&SemanticSelection> {
        self.entries
            .binary_search_by_key(&expression, SemanticSelectionEntry::expression)
            .ok()
            .and_then(|index| self.entries.get(index))
            .map(SemanticSelectionEntry::selection)
    }
}

fn retain_callable_value_sources(
    unit: &BoundUnit,
    entries: &mut [SemanticSelectionEntry],
    box_views: &BTreeMap<BoundExpressionId, SelectedTraitView>,
) {
    let references = entries
        .iter()
        .filter_map(|entry| {
            let SemanticSelection::CallableReference(reference) = entry.selection() else {
                return None;
            };

            Some((entry.expression(), *reference))
        })
        .collect::<BTreeMap<_, _>>();

    // Each formation owns an immutable table shared by its aliases.
    let views = entries
        .iter()
        .filter_map(|entry| {
            let view = match entry.selection() {
                SemanticSelection::Operation(SelectedOperation::TraitView(view)) => view,
                SemanticSelection::Operation(SelectedOperation::Construction(construction)) => construction.view()?,
                _ => return None,
            };

            Some((entry.expression(), Arc::clone(&view.methods)))
        })
        .chain(
            box_views
                .iter()
                .map(|(expression, view)| (*expression, Arc::clone(&view.methods))),
        )
        .collect::<BTreeMap<_, _>>();

    if references.is_empty() && views.is_empty() {
        return;
    }

    let initializers = unit.tree().immutable_initializers();

    for entry in entries {
        let SemanticSelection::Call(call) = &mut entry.selection else {
            continue;
        };

        if let crate::BoundCallableTarget::TraitView { slot, .. } = call.target() {
            let mut origin = call.receiver().expect("view call retains its receiver").expression();

            loop {
                if let Some(methods) = views.get(&origin) {
                    if let Some(Some(method)) = methods.get(usize::try_from(slot.raw()).expect("view slot fits host"))
                        && !method.witnesses().is_empty()
                    {
                        let callable = method.callable_instance().expect("view entry retains its selected callable");

                        call.set_declaration_source(method.callable_reference(callable));
                    }

                    break;
                }

                match unit.tree().expression(origin) {
                    Some(BoundExpression::Name(name)) => {
                        let BoundReferenceTarget::Local(bray_symbols::AnyLocalSymbolId::Binding(binding)) =
                            name.target()
                        else {
                            break;
                        };

                        let Some(initializer) = initializers.get(&binding) else {
                            break;
                        };

                        origin = *initializer;
                    }
                    Some(BoundExpression::Structured(borrow))
                        if borrow.kind() == BoundStructuredExpressionKind::Borrow =>
                    {
                        origin = *borrow.operands().first().expect("reborrow retains its operand");
                    }
                    _ => break,
                }
            }

            continue;
        }

        if !matches!(call.target(), crate::BoundCallableTarget::Indirect(_)) {
            continue;
        }

        let BoundExpression::Call(source) = unit
            .tree()
            .expression(entry.expression)
            .expect("checked indirect call retains its bound expression")
        else {
            unreachable!()
        };

        let mut origin = source.callee();

        while let Some(BoundExpression::Name(name)) = unit.tree().expression(origin) {
            let BoundReferenceTarget::Local(bray_symbols::AnyLocalSymbolId::Binding(binding)) = name.target() else {
                break;
            };

            let Some(initializer) = initializers.get(&binding) else {
                break;
            };

            origin = *initializer;
        }

        if let Some(reference) = references.get(&origin) {
            call.set_declaration_source(*reference);
        }
    }
}

fn validate_entry(
    unit: &BoundUnit,
    types: &CheckedExpressionTypes,
    selections: &CheckedSemanticSelections,
    entry: &SemanticSelectionEntry,
) -> Result<(), SemanticSelectionTableBuildError> {
    let expression_id = entry.expression();

    let Some(expression) = unit.view().expression(expression_id) else {
        return Err(SemanticSelectionTableBuildError::InvalidExpression(expression_id));
    };

    if !selection_matches_expression(unit, selections, expression_id, entry.selection(), expression) {
        return Err(SemanticSelectionTableBuildError::SelectionKindMismatch(expression_id));
    }

    validate_operation_subject(types, expression_id, expression, entry.selection())?;

    let selected_type = entry.selection().result_type();

    if let Some(selected_type) = selected_type {
        let Some(expression_type) = types.expression(expression_id) else {
            return Err(SemanticSelectionTableBuildError::InvalidExpression(expression_id));
        };

        if !expression_type.is_recovered() && expression_type.ty() != selected_type {
            return Err(SemanticSelectionTableBuildError::ResultTypeMismatch(expression_id));
        }
    }

    Ok(())
}

fn selection_matches_expression(
    unit: &BoundUnit,
    selections: &CheckedSemanticSelections,
    expression_id: BoundExpressionId,
    selection: &SemanticSelection,
    expression: &BoundExpression,
) -> bool {
    match (selection, expression) {
        (SemanticSelection::Reference(target), BoundExpression::PatternReference(source)) => {
            *target == BoundReferenceTarget::Local(source.binding().into())
        }
        (SemanticSelection::CallableReference(reference), BoundExpression::Name(source)) => {
            matches!(
                source.target(),
                BoundReferenceTarget::Surface(symbol)
                    if reference.callable().definition().symbol() == symbol
            )
        }
        (
            SemanticSelection::CallableReference(_),
            BoundExpression::MemberAccess(_) | BoundExpression::TraitQualifiedMember(_),
        ) => true,
        (SemanticSelection::StaticReference(instance), BoundExpression::Name(source)) => {
            matches!(
                source.target(),
                BoundReferenceTarget::Surface(bray_symbols::AnySymbolId::Static(declaration))
                    if instance.template().declaration() == declaration
            )
        }
        (SemanticSelection::Call(call), BoundExpression::Call(source)) => {
            call_matches_expression(unit, selections, call, source)
        }
        (SemanticSelection::Operation(operation), expression) if operation.matches_expression(expression) => {
            match operation {
                SelectedOperation::Construction(construction) => construction_matches(construction, expression),
                _ => true,
            }
        }
        (SemanticSelection::Iteration(selection), expression) => {
            expression.iteration_source().is_some_and(|(source, mode)| {
                selection.expression() == expression_id && selection.source() == source && selection.mode() == mode
            })
        }
        (SemanticSelection::ScopedUse(selection), BoundExpression::Structured(expression)) => {
            expression.kind() == BoundStructuredExpressionKind::With
                && selection.expression() == expression_id
                && expression.operands() == [selection.initializer()]
        }
        (SemanticSelection::Propagation(selection), BoundExpression::Structured(expression)) => {
            matches!(
                (selection, expression.kind()),
                (
                    SelectedPropagation::Nullable { .. },
                    BoundStructuredExpressionKind::NullablePropagation
                ) | (
                    SelectedPropagation::Result { .. } | SelectedPropagation::CurrentRun { .. },
                    BoundStructuredExpressionKind::ResultPropagation
                )
            )
        }
        _ => false,
    }
}

fn validate_operation_subject(
    types: &CheckedExpressionTypes,
    expression_id: BoundExpressionId,
    expression: &BoundExpression,
    selection: &SemanticSelection,
) -> Result<(), SemanticSelectionTableBuildError> {
    match (selection, expression) {
        (SemanticSelection::Call(call), BoundExpression::Call(_)) => validate_call_inputs(types, expression_id, call),
        (
            SemanticSelection::Operation(SelectedOperation::Conversion(conversion)),
            BoundExpression::Conversion(source),
        ) => validate_subject_type(
            types,
            source.operand(),
            conversion.source_type(),
            expression_id,
            SemanticSelectionTableBuildError::OperandTypeMismatch,
        ),
        (SemanticSelection::Operation(SelectedOperation::Implementation(witness)), _) => validate_subject_type(
            types,
            expression_id,
            witness.requirement().subject(),
            expression_id,
            SemanticSelectionTableBuildError::SubjectTypeMismatch,
        ),
        (SemanticSelection::Iteration(selection), _) => validate_subject_type(
            types,
            selection.source(),
            selection.source_type(),
            expression_id,
            SemanticSelectionTableBuildError::OperandTypeMismatch,
        ),
        (SemanticSelection::ScopedUse(selection), _) => validate_subject_type(
            types,
            selection.initializer(),
            selection.source_type(),
            expression_id,
            SemanticSelectionTableBuildError::OperandTypeMismatch,
        ),
        _ => Ok(()),
    }
}

fn validate_call_inputs(
    types: &CheckedExpressionTypes,
    selection: BoundExpressionId,
    call: &SelectedCall,
) -> Result<(), SemanticSelectionTableBuildError> {
    if let Some(receiver) = call.receiver() {
        validate_subject_type(
            types,
            receiver.expression(),
            receiver.source_type(),
            selection,
            SemanticSelectionTableBuildError::OperandTypeMismatch,
        )?;
    }

    for argument in call.arguments() {
        let SelectedArgument::Explicit { expression, conversion, .. } = argument else {
            continue;
        };

        let Some(given) = types.given_value(*expression) else {
            return Err(SemanticSelectionTableBuildError::InvalidExpression(*expression));
        };

        if !given.is_recovered() && given.ty() != conversion.source_type() {
            return Err(SemanticSelectionTableBuildError::OperandTypeMismatch(selection));
        }
    }

    Ok(())
}

fn validate_subject_type(
    types: &CheckedExpressionTypes,
    subject: BoundExpressionId,
    expected: bray_symbols::TypeId,
    selection: BoundExpressionId,
    mismatch: fn(BoundExpressionId) -> SemanticSelectionTableBuildError,
) -> Result<(), SemanticSelectionTableBuildError> {
    let Some(actual) = types.expression(subject) else {
        return Err(SemanticSelectionTableBuildError::InvalidExpression(subject));
    };

    if !actual.is_recovered() && actual.ty() != expected {
        return Err(mismatch(selection));
    }

    Ok(())
}

fn construction_matches(construction: &crate::SelectedConstruction, expression: &BoundExpression) -> bool {
    let target_matches = matches!(
        (construction.target(), expression),
        (ConstructionTarget::Struct(_), BoundExpression::StructConstruction(_))
            | (
                ConstructionTarget::UnionVariant(_),
                BoundExpression::LeadingDotVariant(_)
                    | BoundExpression::UnqualifiedVariant(_)
                    | BoundExpression::MemberAccess(_)
                    | BoundExpression::Call(_),
            )
            | (ConstructionTarget::TypeForm { .. }, BoundExpression::BoxConstruction(_))
    );

    if !target_matches || !construction_inputs_are_valid(construction) {
        return false;
    }

    construction
        .inputs()
        .iter()
        .filter_map(|input| match input {
            SelectedConstructionInput::Explicit { expression, .. } => Some(*expression),
            SelectedConstructionInput::Default { .. } => None,
        })
        .eq(construction_source_inputs(expression))
}

fn call_matches_expression(
    unit: &BoundUnit,
    selections: &CheckedSemanticSelections,
    call: &SelectedCall,
    source: &crate::BoundCallExpression,
) -> bool {
    if source
        .resolution()
        .resolved()
        .is_some_and(|resolution| resolution != call.resolution())
    {
        return false;
    }

    let declaration_backed = matches!(
        call.target(),
        crate::BoundCallableTarget::Declaration(_) | crate::BoundCallableTarget::TraitView { .. }
    );

    let mut source_receiver = declaration_backed
        .then(|| source_call_receiver(unit, selections, source.callee()))
        .flatten();

    let selected_receiver = call.receiver().map(crate::SelectedReceiver::expression);

    // A call that consumes the value of a box can take the whole box, which `job` gives in `job.*.run()`.
    while source_receiver != selected_receiver
        && let Some(BoundExpression::MemberAccess(access)) =
            source_receiver.and_then(|receiver| unit.view().expression(receiver))
        && access.selector() == Some(&crate::BoundMemberSelector::Target)
    {
        source_receiver = Some(access.receiver());
    }

    if selected_receiver != source_receiver {
        return false;
    }

    let mut parameters = BTreeSet::new();
    let mut ordinals = BTreeSet::new();
    let mut saw_default = false;

    if !call.arguments().iter().all(|argument| match argument {
        SelectedArgument::Explicit { parameter, ordinal, .. }
            if !saw_default
                && parameter.is_none_or(|_| declaration_backed)
                && (parameter.is_some()
                    || usize::try_from(*ordinal).is_ok_and(|ordinal| ordinal < source.arguments().len())) =>
        {
            ordinals.insert(*ordinal) && parameter.is_none_or(|parameter| parameters.insert(parameter))
        }
        SelectedArgument::Default { parameter, .. } => {
            saw_default = true;

            declaration_backed && parameters.insert(*parameter)
        }
        SelectedArgument::Explicit { .. } => false,
    }) {
        return false;
    }

    let mut selected_witnesses = call.witnesses().iter().map(|witness| witness.witness()).collect::<Vec<_>>();

    selected_witnesses.sort_unstable();
    selected_witnesses.dedup();

    selected_witnesses == call.resolution().implementation_witnesses()
        && call
            .arguments()
            .iter()
            .filter_map(|argument| match argument {
                SelectedArgument::Explicit { expression, .. } => Some(*expression),
                SelectedArgument::Default { .. } => None,
            })
            .eq(source.arguments().iter().map(crate::BoundArgument::expression))
}

fn source_call_receiver(
    unit: &BoundUnit,
    selections: &CheckedSemanticSelections,
    callee: BoundExpressionId,
) -> Option<BoundExpressionId> {
    let receiver = match unit.view().expression(callee) {
        Some(BoundExpression::MemberAccess(member)) => member.receiver(),
        Some(BoundExpression::TraitQualifiedMember(member)) => member.receiver(),
        _ => return None,
    };

    (!unit.view().is_compile_time_qualifier(receiver, Some(selections))).then_some(receiver)
}

fn construction_inputs_are_valid(construction: &crate::SelectedConstruction) -> bool {
    let mut inputs = BTreeSet::new();
    let mut ordinals = BTreeSet::new();
    let mut saw_default = false;

    construction.inputs().iter().all(|input| match input {
        SelectedConstructionInput::Explicit { input, ordinal, .. } if !saw_default => {
            inputs.insert(*input) && ordinals.insert(*ordinal) && construction.target().accepts_input(*input)
        }
        SelectedConstructionInput::Default { input, provider, ordinal, .. } => {
            saw_default = true;

            inputs.insert(*input)
                && ordinals.insert(*ordinal)
                && construction.target().accepts_input(*input)
                && input.accepts_default(*provider)
        }
        SelectedConstructionInput::Explicit { .. } => false,
    })
}

fn construction_source_inputs(expression: &BoundExpression) -> Vec<BoundExpressionId> {
    match expression {
        BoundExpression::StructConstruction(source) => source
            .fields()
            .iter()
            .map(crate::BoundStructFieldInitializer::expression)
            .collect(),
        BoundExpression::Call(source) => source.arguments().iter().map(crate::BoundArgument::expression).collect(),
        BoundExpression::BoxConstruction(source) => {
            source.arguments().iter().map(crate::BoundArgument::expression).collect()
        }
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use bray_symbols::testing::{implementation_instance, implementation_requirement, intern_type};
    use bray_symbols::{FunctionSymbolId, SymbolId, TraitSymbolId, TypeData};

    use super::{
        CheckedSemanticSelections, SemanticSelection, SemanticSelectionEntry, SemanticSelectionTableBuildError,
    };
    use crate::test_support::{expression_unit, push_expression, semantic_values};
    use crate::testing::{checked_expression_types, checked_expression_types_from_entries};
    use crate::{
        BoundConversionExpression, BoundErrorExpression, BoundExpression, BoundExpressionId,
        BoundMemberAccessExpression, BoundMemberSelector, BoundOperator, BoundUnit, BoundUnitId,
        CheckedExpressionTypes, ConversionTarget, ExpressionTypeResult, ExpressionTypeStatus, MemberTarget,
        OperatorTarget, SelectedConversion, SelectedImplementationWitness, SelectedOperation,
    };

    #[test]
    fn semantic_selection_tables_validate_and_index_committed_expressions() {
        let fixture = member_fixture(BoundUnitId::new(70));
        let entry = fixture.entry(fixture.value_type);

        let table = match CheckedSemanticSelections::try_new(&fixture.unit, &fixture.types, [entry.clone()]) {
            Ok(table) => table,
            Err(error) => panic!("valid semantic selection must publish: {error:?}"),
        };

        assert_eq!(table.expression(fixture.member), Some(entry.selection()));
    }

    #[test]
    fn semantic_selection_tables_reject_nonexistent_same_unit_expressions() {
        let fixture = member_fixture(BoundUnitId::new(71));
        let missing = BoundExpressionId::from_slot(fixture.unit.unit(), 99);

        let result = CheckedSemanticSelections::try_new(
            &fixture.unit,
            &fixture.types,
            [SemanticSelectionEntry::new(
                missing,
                fixture.entry(fixture.value_type).selection().clone(),
            )],
        );

        assert_eq!(result, Err(SemanticSelectionTableBuildError::InvalidExpression(missing)));
    }

    #[test]
    fn semantic_selection_tables_reject_wrong_categories_and_result_types() {
        let fixture = member_fixture(BoundUnitId::new(72));

        let wrong_category = SemanticSelectionEntry::new(
            fixture.member,
            SemanticSelection::Operation(SelectedOperation::Operator {
                target: OperatorTarget::BuiltIn(BoundOperator::Add),
                result_type: fixture.value_type,
            }),
        );

        assert_eq!(
            CheckedSemanticSelections::try_new(&fixture.unit, &fixture.types, [wrong_category]),
            Err(SemanticSelectionTableBuildError::SelectionKindMismatch(fixture.member))
        );

        let result =
            CheckedSemanticSelections::try_new(&fixture.unit, &fixture.types, [fixture.entry(fixture.other_type)]);

        assert_eq!(
            result,
            Err(SemanticSelectionTableBuildError::ResultTypeMismatch(fixture.member))
        );
    }

    #[test]
    fn semantic_selection_tables_reject_duplicate_expression_entries() {
        let fixture = member_fixture(BoundUnitId::new(73));
        let entry = fixture.entry(fixture.value_type);

        let result = CheckedSemanticSelections::try_new(&fixture.unit, &fixture.types, [entry.clone(), entry]);

        assert_eq!(
            result,
            Err(SemanticSelectionTableBuildError::DuplicateExpression(fixture.member))
        );
    }

    #[test]
    fn semantic_selection_tables_reject_conversion_operand_type_mismatches() {
        let values = semantic_values();
        let source_type = intern_type(&values, TypeData::tuple([]));
        let target_type = intern_type(&values, TypeData::tuple([source_type]));

        let (unit, expressions) = expression_unit(BoundUnitId::new(74), |tree, origin| {
            let operand = push_expression(tree, BoundExpression::Error(BoundErrorExpression::new(origin, source_type)));

            let conversion = push_expression(
                tree,
                BoundExpression::Conversion(BoundConversionExpression::new(
                    origin,
                    operand,
                    origin.source_anchor().syntax(),
                    Some(target_type),
                    Some(target_type),
                    false,
                )),
            );

            vec![operand, conversion]
        });

        let types = checked_expression_types_from_entries(
            &unit,
            [
                (
                    expressions[0],
                    ExpressionTypeResult::new(source_type, ExpressionTypeStatus::Valid),
                ),
                (
                    expressions[1],
                    ExpressionTypeResult::new(target_type, ExpressionTypeStatus::Valid),
                ),
            ],
        );

        let selection = SelectedOperation::Conversion(SelectedConversion::new(
            target_type,
            target_type,
            ConversionTarget::Identity,
        ));

        let entry = SemanticSelectionEntry::new(expressions[1], SemanticSelection::Operation(selection));

        assert_eq!(
            CheckedSemanticSelections::try_new(&unit, &types, [entry]),
            Err(SemanticSelectionTableBuildError::OperandTypeMismatch(expressions[1]))
        );
    }

    #[test]
    fn semantic_selection_tables_reject_implementation_subject_type_mismatches() {
        let values = semantic_values();
        let subject_type = intern_type(&values, TypeData::tuple([]));
        let other_type = intern_type(&values, TypeData::tuple([subject_type]));
        let trait_definition = TraitSymbolId::from_symbol_id(SymbolId::new(20));

        let requirement = implementation_requirement(&values, trait_definition, other_type, subject_type);

        let witness = implementation_instance(&values, 21);

        let (unit, expressions) = expression_unit(BoundUnitId::new(75), |tree, origin| {
            let expression =
                push_expression(tree, BoundExpression::Error(BoundErrorExpression::new(origin, subject_type)));

            vec![expression]
        });

        let result = ExpressionTypeResult::new(subject_type, ExpressionTypeStatus::Valid);
        let types = checked_expression_types(&unit, expressions.iter().copied(), result);

        let entry = SemanticSelectionEntry::new(
            expressions[0],
            SemanticSelection::Operation(SelectedOperation::Implementation(SelectedImplementationWitness::new(
                requirement,
                witness,
            ))),
        );

        assert_eq!(
            CheckedSemanticSelections::try_new(&unit, &types, [entry]),
            Err(SemanticSelectionTableBuildError::SubjectTypeMismatch(expressions[0]))
        );
    }

    struct MemberFixture {
        unit: BoundUnit,
        types: CheckedExpressionTypes,
        member: BoundExpressionId,
        value_type: bray_symbols::TypeId,
        other_type: bray_symbols::TypeId,
    }

    impl MemberFixture {
        fn entry(&self, result_type: bray_symbols::TypeId) -> SemanticSelectionEntry {
            let member = FunctionSymbolId::from_symbol_id(SymbolId::new(4));

            SemanticSelectionEntry::new(
                self.member,
                SemanticSelection::Operation(SelectedOperation::Member(MemberTarget::new(
                    member.into(),
                    result_type,
                    [],
                ))),
            )
        }
    }

    fn member_fixture(unit: BoundUnitId) -> MemberFixture {
        let values = semantic_values();

        let value_type = match values.intern_type(TypeData::tuple([])) {
            Ok(ty) => ty,
            Err(error) => panic!("test value type must be valid: {error:?}"),
        };

        let other_type = match values.intern_type(TypeData::tuple([value_type])) {
            Ok(ty) => ty,
            Err(error) => panic!("test alternate type must be valid: {error:?}"),
        };

        let (unit, expressions) = expression_unit(unit, |tree, origin| {
            let receiver = push_expression(tree, BoundExpression::Error(BoundErrorExpression::new(origin, value_type)));

            let member = push_expression(
                tree,
                BoundExpression::MemberAccess(BoundMemberAccessExpression::new(
                    origin,
                    receiver,
                    Some(BoundMemberSelector::Name(test_name())),
                    None,
                    false,
                    bray_symbols::NameAccess::Local,
                )),
            );

            vec![receiver, member]
        });

        let result = ExpressionTypeResult::new(value_type, ExpressionTypeStatus::Valid);
        let types = checked_expression_types(&unit, expressions.iter().copied(), result);

        MemberFixture {
            member: expressions[1],
            unit,
            types,
            value_type,
            other_type,
        }
    }

    fn test_name() -> bray_symbols::SymbolName {
        let Some(name) = bray_symbols::SymbolName::try_new("value") else {
            panic!("test member name must be valid");
        };

        name
    }
}
