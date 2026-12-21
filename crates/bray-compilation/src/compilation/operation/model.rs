use std::sync::Arc;

use bray_bound_tree::{
    BoundExpressionId, BoundOperator, BoundUnit, BoundUnitKey, ConversionTarget, SelectedConversion, SelectedOperation,
    SemanticSelection, SemanticSelectionEntry,
};
use bray_checker::{
    CompilerKnownOperationEvidence, ImplementationSelectionEvidence, OperationCandidate, OperationCandidateState,
};
use bray_symbols::{SymbolKey, TypeId};

use crate::compilation::binder::CompilationBindingContext;
use crate::compilation::{SemanticDataKind, SemanticQueryViolation};
use crate::fact::FactQueryError;

use super::query::operation_contract_failure;

/// Identifies an operation within its source unit.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(in crate::compilation) struct OperationSubject {
    unit: BoundUnitKey,
    expression: BoundExpressionId,
}

impl OperationSubject {
    pub(in crate::compilation) const fn new(unit: BoundUnitKey, expression: BoundExpressionId) -> Self {
        Self { unit, expression }
    }

    pub(in crate::compilation) const fn unit(&self) -> &BoundUnitKey {
        &self.unit
    }

    pub(in crate::compilation) const fn expression(&self) -> BoundExpressionId {
        self.expression
    }
}

/// The bound expression whose operation is being resolved, with its unit and binding context.
pub(in crate::compilation::operation) struct OperationSite<'site, 'compilation> {
    pub(in crate::compilation::operation) binding_context: &'site CompilationBindingContext<'compilation>,
    pub(in crate::compilation::operation) unit: &'site BoundUnit,
    pub(in crate::compilation::operation) expression: BoundExpressionId,
}

impl<'site, 'compilation> OperationSite<'site, 'compilation> {
    pub(in crate::compilation::operation) const fn new(
        binding_context: &'site CompilationBindingContext<'compilation>,
        unit: &'site BoundUnit,
        expression: BoundExpressionId,
    ) -> Self {
        Self { binding_context, unit, expression }
    }
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(in crate::compilation) struct SemanticResolution {
    expression: BoundExpressionId,
    result_type: Option<TypeId>,
    expectations: Arc<[(BoundExpressionId, TypeId)]>,
    selection: Option<SemanticSelection>,
}

#[derive(Clone, Copy)]
pub(super) enum TraitOperation {
    Operator(BoundOperator),
    Index(bray_symbols::BorrowKind),
    Conversion(TypeId),
}

pub(super) struct TraitOperationCandidate {
    pub(super) key: SymbolKey,
    pub(super) operation: SelectedOperation,
    pub(super) operand_types: Vec<TypeId>,
    pub(super) implementation_selection: Option<ImplementationSelectionEvidence>,
    pub(super) compiler_known_operation: CompilerKnownOperationEvidence,
}

impl TraitOperationCandidate {
    pub(super) fn into_candidate(self) -> OperationCandidate {
        let candidate = OperationCandidate::symbol(
            self.key,
            self.operation,
            self.operand_types,
            OperationCandidateState::Available,
        )
        .with_compiler_known_operations([self.compiler_known_operation]);

        match self.implementation_selection {
            Some(selection) => candidate.with_implementation_selections([selection]),
            None => candidate,
        }
    }
}

pub(super) struct ConversionPlan {
    conversion: SelectedConversion,
    implementation_selections: Vec<ImplementationSelectionEvidence>,
    compiler_known_operations: Vec<CompilerKnownOperationEvidence>,
}

impl ConversionPlan {
    pub(super) fn built_in(conversion: SelectedConversion) -> Self {
        Self {
            conversion,
            implementation_selections: Vec::new(),
            compiler_known_operations: Vec::new(),
        }
    }

    pub(super) fn composite(source: TypeId, target: TypeId, children: impl IntoIterator<Item = Self>) -> Self {
        let mut conversions = Vec::new();
        let mut implementation_selections = Vec::new();
        let mut compiler_known_operations = Vec::new();

        for child in children {
            conversions.push(child.conversion);
            implementation_selections.extend(child.implementation_selections);
            compiler_known_operations.extend(child.compiler_known_operations);
        }

        Self {
            conversion: SelectedConversion::new(source, target, ConversionTarget::Composite(conversions.into())),
            implementation_selections: unique_conversion_evidence(
                implementation_selections,
                ImplementationSelectionEvidence::requirement,
            ),
            compiler_known_operations: unique_conversion_evidence(
                compiler_known_operations,
                CompilerKnownOperationEvidence::requirement,
            ),
        }
    }

    pub(super) fn trait_backed(
        candidate: TraitOperationCandidate,
        key: &OperationSubject,
    ) -> Result<Self, FactQueryError> {
        let SelectedOperation::Conversion(conversion) = candidate.operation else {
            return Err(operation_contract_failure(
                key,
                SemanticQueryViolation::Unsupported(SemanticDataKind::OperationSelection),
            ));
        };

        Ok(Self {
            conversion,
            implementation_selections: candidate.implementation_selection.into_iter().collect(),
            compiler_known_operations: vec![candidate.compiler_known_operation],
        })
    }

    pub(super) fn into_candidate(self, source: TypeId) -> OperationCandidate {
        OperationCandidate::built_in(
            SelectedOperation::Conversion(self.conversion),
            [source],
            OperationCandidateState::Available,
        )
        .with_implementation_selections(self.implementation_selections)
        .with_compiler_known_operations(self.compiler_known_operations)
    }
}

fn unique_conversion_evidence<T: Eq + std::fmt::Debug>(
    mut evidence: Vec<T>,
    requirement: impl Fn(&T) -> bray_symbols::ImplementationRequirementKey,
) -> Vec<T> {
    evidence.sort_unstable_by_key(&requirement);

    evidence.dedup_by(|first, second| {
        if requirement(first) != requirement(second) {
            return false;
        }

        assert_eq!(
            first, second,
            "composite conversion repeats conflicting evidence for one implementation requirement"
        );

        true
    });

    evidence
}

impl SemanticResolution {
    pub(super) fn scoped_use(selection: bray_bound_tree::SelectedScopedUse) -> Self {
        Self {
            expression: selection.expression(),
            result_type: None,
            expectations: Arc::from([]),
            selection: Some(SemanticSelection::ScopedUse(selection)),
        }
    }

    pub(in crate::compilation) fn new(
        expression: BoundExpressionId,
        result_type: impl Into<Option<TypeId>>,
        expectations: impl IntoIterator<Item = (BoundExpressionId, TypeId)>,
        selection: Option<SelectedOperation>,
    ) -> Self {
        Self {
            expression,
            result_type: result_type.into(),
            expectations: expectations.into_iter().collect(),
            selection: selection.map(SemanticSelection::Operation),
        }
    }

    pub(in crate::compilation) const fn expression(&self) -> BoundExpressionId {
        self.expression
    }

    pub(in crate::compilation) const fn result_type(&self) -> Option<TypeId> {
        self.result_type
    }

    pub(super) fn with_expectations(mut self, expectations: Vec<(BoundExpressionId, TypeId)>) -> Self {
        self.expectations = expectations.into();

        self
    }

    pub(in crate::compilation) fn expectations(&self) -> &[(BoundExpressionId, TypeId)] {
        &self.expectations
    }

    pub(in crate::compilation) const fn selection(&self) -> Option<&SemanticSelection> {
        self.selection.as_ref()
    }

    pub(in crate::compilation) fn selection_entry(&self) -> Option<SemanticSelectionEntry> {
        // The operation selection retains its result while the type input owns the table entry.
        self.selection
            .clone()
            .map(|selection| SemanticSelectionEntry::new(self.expression, selection))
    }
}
