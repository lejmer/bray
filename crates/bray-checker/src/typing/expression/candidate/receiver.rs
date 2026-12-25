use std::collections::BTreeMap;

use bray_bound_tree::{
    BoundExpression, BoundExpressionId, BoundMemberSelector, BoundReferenceTarget, BoundStructuredExpressionKind,
};
use bray_symbols::{
    AnySymbolId, CallableParameterMode, CallableSignatureQuery, ReceiverMode, SemanticValueStore, SymbolQueryRequest,
    TypeData, TypeExpressionTemplate, TypeId,
};

use crate::{CheckerQueryResult, CheckerRequestContext, CheckerSemanticQueryProvider, CheckerUnitView};

use super::prepare::invalid_selection_input;

/// Returns the authority over the value of the receiver expression itself. A borrow is such a value too, so its kind
/// only counts for what the receiver reaches through it.
pub(super) fn receiver_capability<C>(
    request: CheckerUnitView<'_, C>,
    types: &bray_bound_tree::CheckedExpressionTypes,
    member_targets: &BTreeMap<BoundExpressionId, bray_bound_tree::MemberTarget>,
    receiver: BoundExpressionId,
) -> CheckerQueryResult<crate::ReceiverCapability, C::UpstreamError>
where
    C: CheckerRequestContext + CheckerSemanticQueryProvider<CallableSignatureQuery> + ?Sized,
{
    let mut expression = receiver;
    let mut mutable_projection = true;

    loop {
        let ty = types.expression(expression).ok_or_else(invalid_selection_input)?;

        if expression != receiver
            && let TypeData::Borrow { kind, .. } = request.semantic_values().type_data(ty.ty())
        {
            return Ok(borrow_receiver_capability(*kind, mutable_projection));
        }

        match request.view().expression(expression) {
            // A type or a module doesn't hold its members, so each of them is a value of its own, such as a union variant.
            Some(BoundExpression::MemberAccess(member)) if is_qualifier(request, member_targets, member.receiver()) => {
                return Ok(crate::ReceiverCapability::Owned);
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
                let capability = name_receiver_capability(request, name.target())?;

                return Ok(projected_receiver_capability(capability, mutable_projection));
            }
            Some(BoundExpression::PatternReference(reference)) => {
                let target = BoundReferenceTarget::Local(reference.binding().into());
                let capability = name_receiver_capability(request, target)?;

                return Ok(projected_receiver_capability(capability, mutable_projection));
            }
            // A part of an array or a slice can change when the array or the slice can. The index of another type
            // selects a method that gives its own access.
            Some(BoundExpression::Structured(index))
                if matches!(
                    index.kind(),
                    BoundStructuredExpressionKind::ElementIndex | BoundStructuredExpressionKind::SliceIndex
                ) =>
            {
                let &[subject, ..] = index.operands() else {
                    return Err(invalid_selection_input());
                };

                let subject_type = types.expression(subject).ok_or_else(invalid_selection_input)?.ty();

                if !is_sequence(request.semantic_values(), subject_type) {
                    return Ok(crate::ReceiverCapability::Owned);
                }

                expression = subject;
            }
            // The call owns the temporary value of any other expression.
            Some(_) => {
                return Ok(projected_receiver_capability(
                    crate::ReceiverCapability::OwnedMutable,
                    mutable_projection,
                ));
            }
            None => {
                panic!(
                    "Semantic-selection inputs do not describe the requested bound unit or operation category. in receiver_capability"
                );
            }
        }
    }
}

/// Returns whether a type is an array or a slice, or reaches one through borrows and boxes.
pub(crate) fn is_sequence(values: &SemanticValueStore, mut ty: TypeId) -> bool {
    loop {
        match values.type_data(ty) {
            TypeData::Array { .. } | TypeData::Slice(_) => return true,
            TypeData::Borrow { target, .. } | TypeData::OwnedIndirection { target, .. } => ty = *target,
            _ => return false,
        }
    }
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

const fn borrow_receiver_capability(
    kind: bray_symbols::BorrowKind,
    mutable_projection: bool,
) -> crate::ReceiverCapability {
    match kind {
        bray_symbols::BorrowKind::Shared => crate::ReceiverCapability::Owned,
        bray_symbols::BorrowKind::Mutable if mutable_projection => crate::ReceiverCapability::OwnedMutable,
        bray_symbols::BorrowKind::Mutable => crate::ReceiverCapability::Owned,
    }
}

fn name_receiver_capability<C>(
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
        BoundReferenceTarget::Local(_) | BoundReferenceTarget::Surface(_) | BoundReferenceTarget::Entry(_) => {
            Ok(crate::ReceiverCapability::Owned)
        }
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

const fn projected_receiver_capability(
    capability: crate::ReceiverCapability,
    allows_mutation: bool,
) -> crate::ReceiverCapability {
    match (capability, allows_mutation) {
        (crate::ReceiverCapability::Mutable, false) => crate::ReceiverCapability::Shared,
        (crate::ReceiverCapability::OwnedMutable, false) => crate::ReceiverCapability::Owned,
        (capability, _) => capability,
    }
}

#[cfg(test)]
mod tests {
    use bray_symbols::BorrowKind;

    use super::borrow_receiver_capability;
    use crate::ReceiverCapability;

    #[test]
    fn borrow_receivers_retain_ownership_of_the_borrow_value() {
        assert_eq!(borrow_receiver_capability(BorrowKind::Shared, true), ReceiverCapability::Owned);

        assert_eq!(
            borrow_receiver_capability(BorrowKind::Mutable, true),
            ReceiverCapability::OwnedMutable
        );

        assert_eq!(
            borrow_receiver_capability(BorrowKind::Mutable, false),
            ReceiverCapability::Owned
        );
    }
}
