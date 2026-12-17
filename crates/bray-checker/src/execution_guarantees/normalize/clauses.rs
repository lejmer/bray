use std::collections::BTreeMap;

use bray_bound_tree::{BoundExpression, BoundExpressionId, BoundUnit, BoundUnitRoot, CheckedExpressionSemantics};
use bray_symbols::SemanticValueStore;

use crate::ExecutionCondition;

use super::{Normalization, condition_literals, expression_condition};

/// The normalized meaning of one predicate entry of a clause.
#[derive(Clone, Debug)]
pub struct PredicateEntry {
    /// The checked condition expression, inside any trust or assertion wrapper.
    pub expression: BoundExpressionId,
    /// The normalized condition.
    pub condition: ExecutionCondition,
    /// The checking authority of the condition.
    pub domain: bray_symbols::PredicateDomain,
    /// The assertion expression when the whole entry is a contract assertion.
    pub assertion: Option<BoundExpressionId>,
}

/// Normalizes contract type clauses using exact declaration-local input placeholders.
#[expect(
    clippy::too_many_arguments,
    reason = "the cross-crate entry takes each checked artifact of one declaration as its callers in bray-compilation hold them"
)]
pub fn predicate_conditions_with_inputs(
    unit: &BoundUnit,
    semantics: &CheckedExpressionSemantics,
    patterns: &bray_bound_tree::CheckedPatterns,
    values: &SemanticValueStore,
    known: &bray_symbols::AvailableCompilerKnownSymbols,
    inputs: &BTreeMap<crate::ExecutionPlace, ExecutionCondition>,
    storage: Option<&bray_bound_tree::StoragePlan>,
    predicates: Option<&BTreeMap<bray_symbols::PredicateInstanceData, crate::PredicateConditionInput>>,
) -> Result<Vec<PredicateEntry>, bray_symbols::SemanticValueStoreError> {
    let roots = match unit.root() {
        BoundUnitRoot::Expression(expression) => vec![expression],
        BoundUnitRoot::ExpressionSequence(block) => unit
            .view()
            .block(block)
            .map(|block| block.items().iter().filter_map(|item| item.expression()).collect())
            .unwrap_or_default(),
        _ => Vec::new(),
    };

    let literals = condition_literals(semantics, values);
    let patterns = super::pattern_conditions(unit, patterns, values);

    let references = storage.map_or_else(BTreeMap::new, reference_conditions);
    let evaluated = |expression| references.get(&expression).cloned();

    let normalization = Normalization {
        unit,
        semantics,
        values,
        known,
        storage,
        literals: &literals,
        patterns: &patterns,
        current: inputs,
        evaluated: &evaluated,
        predicates,
    };

    // An assertion that forms a whole entry asks for a runtime check of its condition.
    let mut pending = roots
        .into_iter()
        .rev()
        .map(|root| match unit.view().expression(root) {
            Some(BoundExpression::Structured(structured))
                if structured.kind() == bray_bound_tree::BoundStructuredExpressionKind::Assertion =>
            {
                let condition = *structured.operands().first().expect("checked assertion retains its condition");

                (condition, false, Some(root))
            }
            _ => (root, false, None),
        })
        .collect::<Vec<_>>();

    let mut conditions = Vec::new();

    while let Some((root, trusted, assertion)) = pending.pop() {
        match unit.view().expression(root) {
            Some(BoundExpression::Structured(structured))
                if matches!(
                    structured.kind(),
                    bray_bound_tree::BoundStructuredExpressionKind::TrustBoundary
                        | bray_bound_tree::BoundStructuredExpressionKind::Condition
                ) =>
            {
                if let [operand] = structured.operands() {
                    pending.push((
                        *operand,
                        trusted || structured.kind() == bray_bound_tree::BoundStructuredExpressionKind::TrustBoundary,
                        assertion,
                    ));

                    continue;
                }
            }
            _ => {}
        }

        let mut condition = expression_condition(&normalization, root);

        let domain = predicate_domain(unit, semantics, root, predicates).max(if trusted {
            bray_symbols::PredicateDomain::Trusted
        } else {
            bray_symbols::PredicateDomain::Value
        });

        if trusted {
            condition = condition.requiring_trusted_predicates();
        }

        conditions.push(PredicateEntry { expression: root, condition, domain, assertion });
    }

    Ok(conditions)
}

fn predicate_domain(
    unit: &BoundUnit,
    semantics: &CheckedExpressionSemantics,
    root: BoundExpressionId,
    predicates: Option<&BTreeMap<bray_symbols::PredicateInstanceData, crate::PredicateConditionInput>>,
) -> bray_symbols::PredicateDomain {
    use bray_bound_tree::{AnyBoundNodeId, BoundWalkControl, BoundWalkEvent, SemanticSelection};
    use bray_symbols::PredicateDomain;

    let mut domain = PredicateDomain::Value;

    let outcome = bray_bound_tree::walk_bound_unit_view(unit.view(), root, |event| {
        let BoundWalkEvent::Enter(AnyBoundNodeId::Expression(expression)) = event else {
            return BoundWalkControl::Continue;
        };

        if matches!(unit.view().expression(expression), Some(BoundExpression::Structured(operation))
            if operation.kind() == bray_bound_tree::BoundStructuredExpressionKind::TrustBoundary)
        {
            domain = domain.max(PredicateDomain::Trusted);
        }

        let predicate = match semantics.selections().expression(expression) {
            Some(SemanticSelection::Call(call)) => {
                if call
                    .implementation_hook()
                    .is_some_and(bray_compiler_known::ImplementationHook::is_execution_requirement)
                {
                    domain = PredicateDomain::Execution;

                    return BoundWalkControl::Stop;
                }

                match call.target() {
                    bray_bound_tree::BoundCallableTarget::Predicate(predicate) => Some(predicate),
                    _ => None,
                }
            }
            Some(SemanticSelection::Predicate(predicate)) => Some(bray_symbols::PredicateInstanceData::new(
                predicate.predicate(),
                predicate.substitution(),
            )),
            _ => None,
        };

        if let Some(semantic) =
            predicate.and_then(|predicate| predicates.and_then(|predicates| predicates.get(&predicate)))
        {
            domain = domain.max(semantic.domain());
        }

        if domain == PredicateDomain::Execution {
            BoundWalkControl::Stop
        } else {
            BoundWalkControl::Continue
        }
    });

    assert!(
        matches!(
            outcome,
            bray_bound_tree::BoundWalkOutcome::Completed | bray_bound_tree::BoundWalkOutcome::Stopped
        ),
        "checked predicate domain retains its complete source graph: {outcome:?}"
    );

    domain
}

/// Returns the input place that each borrow in a clause reaches, as its storage plan resolves the borrow. A borrow of a
/// part of an input stands for that part.
fn reference_conditions(storage: &bray_bound_tree::StoragePlan) -> BTreeMap<BoundExpressionId, ExecutionCondition> {
    let mut references = BTreeMap::new();

    for (_, capability) in storage.borrow_capability_entries() {
        let Some(expression) = capability
            .expression()
            .filter(|expression| storage.temporary(*expression).is_some())
        else {
            continue;
        };

        let Some(place) = storage
            .logical_path(capability.access())
            .and_then(|path| crate::ExecutionPlace::storage_path(storage, path))
        else {
            continue;
        };

        let mut condition = match place.reference() {
            Some(bray_bound_tree::BoundReferenceTarget::Local(
                bray_symbols::AnyLocalSymbolId::PostconditionResult(_),
            )) => ExecutionCondition::result(),
            Some(reference) => ExecutionCondition::new(crate::ExecutionConditionKind::Input(reference.into())),
            None => continue,
        };

        for projection in place.projections.iter() {
            condition = condition.project(*projection);
        }

        references.insert(expression, condition);
    }

    references
}
