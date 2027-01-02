use std::collections::BTreeMap;

use bray_bound_tree::{
    BoundExpression, BoundExpressionId, BoundMemberSelector, BoundReferenceTarget, BoundStructuredExpressionKind,
};
use bray_symbols::{
    AnySymbolId, CallableParameterMode, CallableSignatureQuery, ReceiverMode, SymbolQueryRequest, TypeData,
    TypeExpressionTemplate,
};

use crate::{
    CheckerQueryResult, CheckerRequestContext, CheckerSemanticQueryProvider, CheckerUnitView, ReceiverSelection,
};

use super::prepare::invalid_selection_input;

/// Returns a receiver with the authority over the value of its expression. A borrow is such a value too, so its kind only
/// counts for what the receiver reaches through it.
pub(super) fn receiver_selection<C>(
    request: CheckerUnitView<'_, C>,
    types: &bray_bound_tree::CheckedExpressionTypes,
    member_targets: &BTreeMap<BoundExpressionId, bray_bound_tree::MemberTarget>,
    receiver: BoundExpressionId,
) -> CheckerQueryResult<ReceiverSelection, C::UpstreamError>
where
    C: CheckerRequestContext + CheckerSemanticQueryProvider<CallableSignatureQuery> + ?Sized,
{
    let mut expression = receiver;
    let mut mutable_projection = true;

    let capability = loop {
        let ty = types.expression(expression).ok_or_else(invalid_selection_input)?;

        if expression != receiver
            && let TypeData::Borrow { kind, .. } = request.semantic_values().type_data(ty.ty())
        {
            break borrow_receiver_capability(*kind);
        }

        match request.view().expression(expression) {
            // A type or a module doesn't hold its members, so each of them is a value of its own, such as a union variant.
            Some(BoundExpression::MemberAccess(member)) if is_qualifier(request, member_targets, member.receiver()) => {
                break crate::ReceiverCapability::Owned;
            }
            Some(BoundExpression::MemberAccess(member)) => {
                match member.selector() {
                    Some(BoundMemberSelector::Name(_)) => {
                        let target = member_targets.get(&expression).ok_or_else(invalid_selection_input)?;

                        mutable_projection &= request.member_allows_mutation(target.member())?;
                    }
                    Some(BoundMemberSelector::TupleElement(_) | BoundMemberSelector::Target) => {}
                    None => return Err(invalid_selection_input()),
                }

                expression = member.receiver();
            }
            Some(BoundExpression::Name(name)) => {
                break name_receiver_capability(request, name.target())?;
            }
            Some(BoundExpression::PatternReference(reference)) => {
                let target = BoundReferenceTarget::Local(reference.binding().into());

                break name_receiver_capability(request, target)?;
            }
            // What an index reaches can change when the indexed value can.
            Some(BoundExpression::Structured(index))
                if matches!(
                    index.kind(),
                    BoundStructuredExpressionKind::ElementIndex | BoundStructuredExpressionKind::SliceIndex
                ) =>
            {
                let &[subject, ..] = index.operands() else {
                    return Err(invalid_selection_input());
                };

                expression = subject;
            }
            // The call owns the temporary value of any other expression.
            Some(_) => break crate::ReceiverCapability::OwnedMutable,
            None => {
                panic!(
                    "Semantic-selection inputs do not describe the requested bound unit or operation category. in receiver_capability"
                );
            }
        }
    };

    Ok(if mutable_projection {
        ReceiverSelection::new(receiver, capability)
    } else {
        ReceiverSelection::in_fixed_field(receiver, capability)
    })
}

/// Whether an expression names a type or a module instead of a value.
pub(super) fn is_qualifier<C>(
    request: CheckerUnitView<'_, C>,
    member_targets: &BTreeMap<BoundExpressionId, bray_bound_tree::MemberTarget>,
    expression: BoundExpressionId,
) -> bool
where
    C: CheckerRequestContext + ?Sized,
{
    request.view().is_compile_time_qualifier(expression, None)
        || member_targets
            .get(&expression)
            .is_some_and(bray_bound_tree::MemberTarget::is_type_qualifier)
}

const fn borrow_receiver_capability(kind: bray_symbols::BorrowKind) -> crate::ReceiverCapability {
    match kind {
        bray_symbols::BorrowKind::Shared => crate::ReceiverCapability::Owned,
        bray_symbols::BorrowKind::Mutable => crate::ReceiverCapability::OwnedMutable,
    }
}

/// Returns the authority that a name has over the value that it stands for.
pub(crate) fn name_receiver_capability<C>(
    request: CheckerUnitView<'_, C>,
    target: BoundReferenceTarget,
) -> CheckerQueryResult<crate::ReceiverCapability, C::UpstreamError>
where
    C: CheckerRequestContext + CheckerSemanticQueryProvider<CallableSignatureQuery> + ?Sized,
{
    match target.declared() {
        BoundReferenceTarget::Local(bray_symbols::AnyLocalSymbolId::Binding(binding)) => {
            // Whether the program can change storage that a pattern only observes is checked with the access to it.
            let is_mutable = request
                .unit()
                .tree()
                .patterns()
                .any(|(_, pattern)| pattern.bindings().contains(&binding) && pattern.is_mutable());

            Ok(if is_mutable {
                crate::ReceiverCapability::OwnedMutable
            } else {
                crate::ReceiverCapability::Owned
            })
        }
        BoundReferenceTarget::Surface(AnySymbolId::ReceiverParameter(parameter)) => {
            let receiver = request
                .symbols()
                .receiver_parameter(parameter)
                .ok_or_else(invalid_selection_input)?;

            let signature =
                request.resolve_symbol_query(SymbolQueryRequest::<CallableSignatureQuery>::new(receiver.owner()))?;

            let mode = signature
                .value()
                .receiver()
                .filter(|signature| signature.parameter() == parameter)
                .map(|signature| signature.mode())
                .ok_or_else(invalid_selection_input)?;

            Ok(receiver_mode_capability(mode))
        }
        BoundReferenceTarget::Surface(AnySymbolId::CallableParameter(parameter)) => {
            let parameter = request
                .symbols()
                .callable_parameter(parameter)
                .ok_or_else(invalid_selection_input)?;

            let signature =
                request.resolve_symbol_query(SymbolQueryRequest::<CallableSignatureQuery>::new(parameter.owner()))?;

            let ordinal = parameter.ordinal();

            let index = usize::try_from(ordinal).unwrap_or_else(|error| {
                panic!("name_receiver_capability must satisfy its checked construction contract: {error:?}")
            });

            let mode = match signature.value().callable_type() {
                TypeExpressionTemplate::Callable(callable) => callable
                    .parameters()
                    .get(index)
                    .map(bray_symbols::CallableParameterTypeTemplate::mode),
                TypeExpressionTemplate::Resolved(ty) => {
                    let data = request.semantic_values().type_data(*ty);

                    match data {
                        TypeData::Callable(callable) => {
                            callable.parameters().get(index).map(|parameter| parameter.mode())
                        }
                        _ => None,
                    }
                }
                _ => None,
            }
            .ok_or_else(invalid_selection_input)?;

            Ok(match mode {
                CallableParameterMode::Immutable => crate::ReceiverCapability::Owned,
                CallableParameterMode::Mutable => crate::ReceiverCapability::OwnedMutable,
            })
        }
        _ => Ok(crate::ReceiverCapability::Owned),
    }
}

const fn receiver_mode_capability(mode: ReceiverMode) -> crate::ReceiverCapability {
    match mode {
        ReceiverMode::Shared => crate::ReceiverCapability::Shared,
        ReceiverMode::Mutable => crate::ReceiverCapability::Mutable,
        ReceiverMode::Consuming => crate::ReceiverCapability::Owned,
        ReceiverMode::ConsumingMutable => crate::ReceiverCapability::OwnedMutable,
    }
}
