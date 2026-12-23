use std::collections::BTreeSet;

use bray_bound_tree::{
    AnyBoundNodeId, BoundExpressionId, BoundWalkControl, BoundWalkEvent, BoundWalkOutcome, walk_bound_unit_view,
};

use crate::{CheckerRequestContext, CheckerUnitView};

/// The expressions in one call whose type is still open.
struct OpenCall {
    expression: BoundExpressionId,
    contents: Vec<BoundExpressionId>,
    takes_default: bool,
    contains_selected_call: bool,
}

/// Returns the expressions in the innermost open calls that contain an expression without a type of its own.
///
/// The arguments of such a call can decide its result type, and the result type can decide the types of the
/// expressions around the call. So these expressions take their default types before the ones around the call do.
pub(super) fn innermost_open_call_contents<C>(
    request: CheckerUnitView<'_, C>,
    root: AnyBoundNodeId,
    open_calls: &BTreeSet<BoundExpressionId>,
    defaults: &BTreeSet<BoundExpressionId>,
) -> Option<Vec<BoundExpressionId>>
where
    C: CheckerRequestContext + ?Sized,
{
    let mut calls: Vec<OpenCall> = Vec::new();
    let mut selected = Vec::new();

    let outcome = walk_bound_unit_view(request.view(), root, |event| {
        if request.is_cancelled() {
            return BoundWalkControl::Stop;
        }

        match event {
            BoundWalkEvent::Enter(AnyBoundNodeId::Expression(expression)) => {
                if let Some(call) = calls.last_mut() {
                    call.contents.push(expression);
                    call.takes_default |= defaults.contains(&expression);
                }

                if open_calls.contains(&expression) {
                    calls.push(OpenCall {
                        expression,
                        contents: Vec::new(),
                        takes_default: false,
                        contains_selected_call: false,
                    });
                }
            }
            BoundWalkEvent::Exit(AnyBoundNodeId::Expression(expression)) => {
                if let Some(call) = calls.pop_if(|call| call.expression == expression) {
                    let is_selected = call.takes_default && !call.contains_selected_call;

                    if is_selected {
                        selected.extend(call.contents);
                    }

                    if let Some(outer) = calls.last_mut() {
                        outer.contains_selected_call |= is_selected || call.contains_selected_call;
                    }
                }
            }
            BoundWalkEvent::Enter(_) | BoundWalkEvent::Exit(_) => {}
        }

        BoundWalkControl::Continue
    });

    match outcome {
        BoundWalkOutcome::Completed => Some(selected),
        BoundWalkOutcome::Stopped => None,
        BoundWalkOutcome::MissingNode(node) => {
            panic!("bound node {node:?} must belong to the committed tree and checked inputs")
        }
    }
}
