use super::flow::{ExecutionFlow, ExecutionFlowDomain};
use super::state::ExecutionState;
use crate::{CheckerRequestContext, ExecutionCondition};

pub(super) fn unproven_postcondition<C: CheckerRequestContext + ?Sized>(
    flow: &ExecutionFlow<'_, '_, C>,
    postconditions: &[(ExecutionCondition, bray_source::SourceSpan)],
) -> Option<(bray_source::SourceSpan, crate::UnprovenExecutionCondition)> {
    if postconditions.is_empty() {
        return None;
    }

    let mut failed = vec![None; postconditions.len()];

    for exit in flow.domain.graph.completion_exits() {
        for state in flow.output_states(exit.block()) {
            check_postconditions(&flow.domain, state, postconditions, &mut failed);
        }
    }

    postconditions
        .iter()
        .zip(failed)
        .find_map(|((_, span), failed)| failed.map(|failed| (*span, failed)))
}

pub(in crate::analysis::guarantee) fn check_postconditions<C: CheckerRequestContext + ?Sized>(
    domain: &ExecutionFlowDomain<'_, '_, C>,
    state: &ExecutionState,
    postconditions: &[(ExecutionCondition, bray_source::SourceSpan)],
    failed: &mut [Option<crate::UnprovenExecutionCondition>],
) {
    let proof = state.proof();

    for ((required, _), failed) in postconditions.iter().zip(failed) {
        if failed.is_some() {
            continue;
        }

        let condition = domain.completion_condition(
            state,
            required,
            &domain.returned_value(state),
        );

        if !proof.satisfies(&condition) {
            let result = domain.returned_value(state);

            *failed = Some(crate::UnprovenExecutionCondition::new(required.clone(), &condition, [&result]));
        }
    }
}
