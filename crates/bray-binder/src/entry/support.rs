use bray_bound_tree::{BoundReferenceTarget, BoundUnitId, BoundUnitKey};
use bray_declarations::SyntaxAnchor;
use bray_source::TextRange;
use bray_symbols::{
    AnySymbolId, CallableExecution, CallableSignatureQuery, CallableSignatureTemplate, CallableSignatureTemplateError,
    CallableSymbolId, LocalScopeId, LocalSymbolRegionId, SelfTypeContext, SymbolName, SymbolQueryRequest, TypeData,
};
use bray_syntax::{BlockExpressionSyntax, SourceSyntaxNode, SyntaxWalkControl, SyntaxWalkEvent, walk_syntax_node};

use super::BoundUnitBindingError;
use crate::binder::Binder;
use crate::binding::{BindingError, symbol_name};
use crate::lookup::{NameAccess, PathBindingContext};
use crate::unit::BoundUnitLocalBuilder;
use crate::{BindingQueryContext, SymbolQueryProvider};

pub(super) fn missing_syntax<Upstream>(key: &BoundUnitKey) -> BoundUnitBindingError<Upstream> {
    BoundUnitBindingError::MissingSyntax { source: key.source() }
}

pub(super) fn missing_owner<Upstream>(
    key: &BoundUnitKey,
    symbol: Option<AnySymbolId>,
) -> BoundUnitBindingError<Upstream> {
    // Unit keys and symbol keys are Arc-backed stable identities.
    BoundUnitBindingError::MissingOwner {
        source: key.source(),
        owner: key.declared_owner().clone(),
        symbol,
    }
}

pub(super) fn create_binder<C>(
    binding_context: &C,
    unit: BoundUnitId,
    key: BoundUnitKey,
) -> Result<Binder<'_, C>, BoundUnitBindingError<C::UpstreamError>>
where
    C: BindingQueryContext + ?Sized,
{
    let region = LocalSymbolRegionId::new(unit.raw());
    let start = key.source().syntax().full_range().start();

    let unit = BoundUnitLocalBuilder::new(unit, key, region, start).map_err(BoundUnitBindingError::Construction)?;

    Ok(Binder::new(binding_context, unit))
}

pub(crate) fn path_context<C>(binder: &Binder<'_, C>, scope: LocalScopeId) -> PathBindingContext
where
    C: BindingQueryContext + ?Sized,
{
    let symbols = binder.binding_context().symbols();

    let symbol = symbols
        .symbol_for_key(binder.unit().key().declared_owner())
        .expect("committed bound unit retains its declared owner");

    if let Some(module) = symbols.containing_module(symbol) {
        return PathBindingContext::new(scope, module.id(), module.owner(), NameAccess::Local);
    }

    assert!(
        matches!(
            symbols.symbol_origin(symbol),
            Some(bray_symbols::SymbolOrigin::CompilerKnown | bray_symbols::SymbolOrigin::CompilerProvided)
        ),
        "source and imported bound owners retain their lexical module: {symbol:?}"
    );

    PathBindingContext::without_module(scope, symbols.compiler_known_environment().id().into(), NameAccess::Local)
}

pub(crate) fn push_callable_inputs<C>(
    binder: &mut Binder<'_, C>,
    scope: LocalScopeId,
) -> Result<CallableExecution, BoundUnitBindingError<C::UpstreamError>>
where
    C: BindingQueryContext + ?Sized,
    C::SymbolSemantics: SymbolQueryProvider<CallableSignatureQuery>,
{
    let callable = binder
        .binding_context()
        .symbols()
        .symbol_for_key(binder.unit().key().declared_owner())
        .and_then(CallableSymbolId::try_from_any)
        .ok_or_else(|| missing_owner(binder.unit().key(), None))?;

    push_callable_inputs_for(binder, scope, callable)
}

pub(crate) fn push_contract_parameter<C: BindingQueryContext + ?Sized>(
    binder: &mut Binder<'_, C>,
    scope: LocalScopeId,
    ordinal: usize,
    name: SymbolName,
    anchor: SyntaxAnchor,
) -> Result<BoundReferenceTarget, BindingError<C::UpstreamError>> {
    let ordinal = bray_symbols::SymbolOrdinal::new(
        u32::try_from(ordinal).expect("contract parameter ordinal fits compiler identity"),
    );

    let local = binder
        .unit_mut()
        .push_binding(scope, name, [anchor], Some(ordinal), anchor.is_recovered())
        .map_err(BindingError::Construction)?;

    binder.unit_mut().activate_local(scope, local);

    Ok(BoundReferenceTarget::Local(local.into()))
}

pub(crate) fn push_callable_input_names_for<C>(
    binder: &mut Binder<'_, C>,
    scope: LocalScopeId,
    callable: CallableSymbolId,
) where
    C: BindingQueryContext + ?Sized,
{
    let context = binder.binding_context();

    let (parameters, receiver) = context
        .symbols()
        .callable_parameters_and_receiver(callable)
        .expect("callable name scope retains its declared inputs");

    let mut names = Vec::new();

    if let Some(receiver) = receiver {
        names.push((receiver.into(), SymbolName::try_new("self").expect("receiver name is valid")));
    }

    for parameter in parameters {
        let symbol = (*parameter).into();

        let name = context.symbols().member_name(symbol).cloned().or_else(|| {
            let anchor = context.symbols().declaration_syntax_anchor(symbol)?;

            let parameter = anchor.find_descendant::<bray_syntax::ParameterSyntax>(context.syntax())?;

            let token = parameter.identifier_token();

            if token.is_missing() {
                return None;
            }

            let source = bray_syntax::SourceSyntaxNode::source(&parameter);

            token.text(source.text()).and_then(SymbolName::try_new)
        });

        if let Some(name) = name {
            names.push((symbol, name));
        }
    }

    for (symbol, name) in names {
        binder.unit_mut().insert_surface_name(scope, name, symbol);
    }
}

pub(crate) fn push_callable_inputs_for<C>(
    binder: &mut Binder<'_, C>,
    scope: LocalScopeId,
    callable: CallableSymbolId,
) -> Result<CallableExecution, BoundUnitBindingError<C::UpstreamError>>
where
    C: BindingQueryContext + ?Sized,
    C::SymbolSemantics: SymbolQueryProvider<CallableSignatureQuery>,
{
    let signature = binder
        .binding_context()
        .symbol_semantics()
        .resolve_symbol_query(SymbolQueryRequest::<CallableSignatureQuery>::new(callable))
        .map_err(map_query_error)?;

    insert_callable_inputs(binder, scope, signature.value(), signature.value().parameters().len())?;

    signature
        .value()
        .execution(binder.binding_context().semantic_values())
        .map_err(map_signature_error)
}

pub(super) fn insert_callable_inputs<C>(
    binder: &mut Binder<'_, C>,
    scope: LocalScopeId,
    signature: &CallableSignatureTemplate,
    parameter_count: usize,
) -> Result<(), BoundUnitBindingError<C::UpstreamError>>
where
    C: BindingQueryContext + ?Sized,
{
    if let Some(receiver) = signature.receiver() {
        let parameter = receiver.parameter().into();
        let ty = receiver_type(binder, receiver.ty())?;

        insert_named_surface(binder, scope, parameter, "self")?;

        binder.record_value_type(BoundReferenceTarget::Surface(parameter), ty);
    }

    if parameter_count == 0 {
        return Ok(());
    }

    let parameter_types = signature
        .parameter_type_templates(binder.binding_context().semantic_values())
        .map_err(map_signature_error)?;

    let parameter_names = signature
        .parameter_names(binder.binding_context().semantic_values())
        .map_err(map_signature_error)?;

    for ((parameter, name), ty) in signature
        .parameters()
        .iter()
        .zip(parameter_names)
        .zip(parameter_types)
        .take(parameter_count)
    {
        let parameter = (*parameter).into();

        insert_named_surface(binder, scope, parameter, name.as_str())?;

        if let Some(ty) = ty.resolved_type() {
            binder.record_value_type(BoundReferenceTarget::Surface(parameter), ty);
        }
    }

    Ok(())
}

fn receiver_type<C>(
    binder: &Binder<'_, C>,
    ty: bray_symbols::TypeId,
) -> Result<bray_symbols::TypeId, BoundUnitBindingError<C::UpstreamError>>
where
    C: BindingQueryContext + ?Sized,
{
    let values = binder.binding_context().semantic_values();

    let data = values.type_data(ty);

    let TypeData::ContextualSelf(SelfTypeContext::NamedType(definition)) = data else {
        return Ok(ty);
    };

    values
        .intern_open_named_type(binder.binding_context().symbols(), *definition)
        .map_err(BoundUnitBindingError::SemanticValue)?
        .ok_or(BoundUnitBindingError::Binding(BindingError::SymbolRecordUnavailable(
            (*definition).into_any(),
        )))
}

pub(super) fn insert_surface<C>(
    binder: &mut Binder<'_, C>,
    scope: LocalScopeId,
    symbol: AnySymbolId,
) -> Result<(), BoundUnitBindingError<C::UpstreamError>>
where
    C: BindingQueryContext + ?Sized,
{
    if let Some(name) = binder
        .binding_context()
        .symbols()
        .symbol_key(symbol)
        .and_then(bray_symbols::SymbolKey::source_declaration_id)
        .and_then(|declaration| binder.binding_context().declarations().declaration(declaration))
        .and_then(bray_declarations::DeclarationRecord::name)
        .and_then(bray_declarations::DeclarationName::as_identifier)
    {
        return insert_named_surface(binder, scope, symbol, name);
    }

    // Insertion mutates the binder after releasing the graph borrow. Symbol names are Arc-backed.
    let name = binder
        .binding_context()
        .symbols()
        .member_name(symbol)
        .cloned()
        .ok_or_else(|| missing_owner(binder.unit().key(), Some(symbol)))?;

    insert_named_surface(binder, scope, symbol, name.as_str())
}

pub(super) fn insert_named_surface<C>(
    binder: &mut Binder<'_, C>,
    scope: LocalScopeId,
    symbol: AnySymbolId,
    name: &str,
) -> Result<(), BoundUnitBindingError<C::UpstreamError>>
where
    C: BindingQueryContext + ?Sized,
{
    let name = SymbolName::try_new(name)
        .ok_or(BoundUnitBindingError::InvalidSurfaceName { source: binder.unit().key().source(), symbol })?;

    binder.unit_mut().insert_surface_name(scope, name, symbol);

    Ok(())
}

pub(super) fn error_type<C>(
    binding_context: &C,
) -> Result<bray_symbols::TypeId, BoundUnitBindingError<C::UpstreamError>>
where
    C: BindingQueryContext + ?Sized,
{
    binding_context
        .semantic_values()
        .intern_type(TypeData::Error)
        .map_err(BoundUnitBindingError::SemanticValue)
}

/// Makes the constants visible that the blocks around `position` declare before it. A lambda and a constant expression
/// are units of their own, but a constant has the same value for every use in its scope.
pub(super) fn push_enclosing_constants<C>(
    binder: &mut Binder<'_, C>,
    scope: LocalScopeId,
    position: SyntaxAnchor,
) -> Result<(), BoundUnitBindingError<C::UpstreamError>>
where
    C: BindingQueryContext + ?Sized,
{
    let context = binder.binding_context();

    let declaration = context
        .symbols()
        .symbol_for_key(binder.unit().key().declared_owner())
        .and_then(|owner| {
            // The provider of a default value has the syntax of the declaration that it belongs to.
            let declared = context.symbols().runtime_default_subject(owner).unwrap_or(owner);

            context.symbols().declaration_syntax_anchor(declared)
        })
        .filter(|declaration| declaration.source_id() == position.source_id())
        .and_then(|declaration| {
            context.syntax().find_node(
                declaration.source_id(),
                declaration.syntax_kind(),
                declaration.full_range(),
                declaration.is_recovered(),
            )
        });

    let Some(declaration) = declaration else {
        return Ok(());
    };

    let mut constants = Vec::new();

    walk_syntax_node(&declaration, |event| {
        let SyntaxWalkEvent::EnterNode(node) = event else {
            return SyntaxWalkControl::Continue;
        };

        if !encloses(node.full_range(), position.full_range()) {
            return SyntaxWalkControl::SkipChildren;
        }

        if let Some(block) = node.cast::<BlockExpressionSyntax>() {
            constants.extend(
                block
                    .block_items()
                    .filter_map(|item| item.constant_declaration())
                    .filter(|constant| constant.full_range().end() <= position.full_range().start()),
            );
        }

        SyntaxWalkControl::Continue
    });

    for constant in constants {
        let Some(name) = symbol_name(constant.source(), &constant.identifier_token()) else {
            continue;
        };

        // The unit that holds the block reports a name that is taken already.
        if !binder.unit().local_symbols_named(scope, name.as_str()).is_empty() {
            continue;
        }

        let symbol = binder
            .unit_mut()
            .push_constant(
                scope,
                name,
                [SyntaxAnchor::from_node(&constant)],
                Some(bray_symbols::SymbolOrdinal::new(0)),
                constant.is_recovered(),
            )
            .map_err(BoundUnitBindingError::Construction)?;

        binder.unit_mut().activate_local(scope, symbol);
    }

    Ok(())
}

fn encloses(outer: TextRange, inner: TextRange) -> bool {
    outer != inner && outer.contains_range(inner)
}

pub(super) fn anchored_descendant<C, T>(binding_context: &C, anchor: SyntaxAnchor) -> Option<T>
where
    C: BindingQueryContext + ?Sized,
    T: bray_syntax::SyntaxCast,
{
    anchor.find_descendant(binding_context.syntax())
}

pub(super) fn map_binding_error<Upstream>(error: BindingError<Upstream>) -> BoundUnitBindingError<Upstream> {
    match error {
        BindingError::Cancelled => BoundUnitBindingError::Cancelled,
        BindingError::SemanticValue(error) => BoundUnitBindingError::SemanticValue(error),
        BindingError::Upstream(error) => BoundUnitBindingError::Upstream(error),
        BindingError::Construction(error) => BoundUnitBindingError::Construction(error),
        error @ (BindingError::DependencyUnavailable
        | BindingError::MissingSyntax { .. }
        | BindingError::MissingOwner { .. }
        | BindingError::MissingModule { .. }
        | BindingError::InvalidSurfaceName { .. }
        | BindingError::IdentityCapacityExceeded
        | BindingError::RollbackFailed
        | BindingError::TransactionContextMismatch
        | BindingError::ControlTargetMismatch
        | BindingError::UnsupportedSyntax
        | BindingError::SyntaxContract(_)
        | BindingError::GenericOwnerUnavailable(_)
        | BindingError::CompilerKnownRepresentationUnavailable(_)
        | BindingError::SymbolRecordUnavailable(_)
        | BindingError::ModulePartRecordUnavailable(_)
        | BindingError::DeclarationRecordUnavailable(_)
        | BindingError::UnresolvedTypeTemplate
        | BindingError::InvalidUnitKey { .. }
        | BindingError::CallableParameterCountMismatch { .. }
        | BindingError::CallableParameterOwnerMismatch { .. }
        | BindingError::ReceiverParameterOwnerMismatch { .. }
        | BindingError::ReceiverContextMismatch { .. }
        | BindingError::CallableTypeExpected { .. }
        | BindingError::CallableTypeTemplateExpected(_)
        | BindingError::CompilerKnownHeapStoragePolicyUnavailable
        | BindingError::ImportedPackageUnavailable(_)
        | BindingError::ImportedPathUnavailable { .. }
        | BindingError::BoundWalkStopped(_)
        | BindingError::CallableSignature(_)
        | BindingError::GenericSubstitution(_)) => BoundUnitBindingError::Binding(error),
    }
}

fn map_signature_error<Upstream>(error: CallableSignatureTemplateError) -> BoundUnitBindingError<Upstream> {
    BoundUnitBindingError::Binding(BindingError::CallableSignature(error))
}

pub(super) fn map_query_error<Upstream>(error: crate::BindingQueryError<Upstream>) -> BoundUnitBindingError<Upstream> {
    match error {
        crate::BindingQueryError::Cancelled => BoundUnitBindingError::Cancelled,
        crate::BindingQueryError::SemanticValue(error) => BoundUnitBindingError::SemanticValue(error),
        crate::BindingQueryError::Upstream(error) => BoundUnitBindingError::Upstream(error),
        crate::BindingQueryError::DependencyUnavailable => {
            BoundUnitBindingError::Binding(BindingError::DependencyUnavailable)
        }
        crate::BindingQueryError::MissingSyntax { source } => BoundUnitBindingError::MissingSyntax { source },
        crate::BindingQueryError::MissingOwner { source, owner, symbol } => {
            BoundUnitBindingError::MissingOwner { source, owner, symbol }
        }
        crate::BindingQueryError::MissingModule { source, owner } => {
            BoundUnitBindingError::MissingModule { source, owner }
        }
        crate::BindingQueryError::InvalidSurfaceName { source, symbol } => {
            BoundUnitBindingError::InvalidSurfaceName { source, symbol }
        }
        crate::BindingQueryError::Construction(error) => BoundUnitBindingError::Construction(error),
        crate::BindingQueryError::Binding(error) => map_binding_error(error),
    }
}

#[cfg(test)]
mod tests {
    use bray_bound_tree::BoundTreeBuildError;

    use super::{map_binding_error, map_query_error};
    use crate::{BindingError, BindingQueryError, BoundUnitBindingError, BoundUnitConstructionError};

    #[test]
    fn unit_binding_mappers_preserve_exact_local_causes() {
        let construction = BoundUnitConstructionError::BoundTree(BoundTreeBuildError::ArenaCapacityExceeded(
            bray_bound_tree::BoundNodeKind::Pattern,
        ));

        assert_eq!(
            map_binding_error::<u8>(BindingError::Construction(construction)),
            BoundUnitBindingError::Construction(construction)
        );

        assert_eq!(
            map_binding_error::<u8>(BindingError::ControlTargetMismatch),
            BoundUnitBindingError::Binding(BindingError::ControlTargetMismatch)
        );

        assert_eq!(
            map_query_error::<u8>(BindingQueryError::Binding(BindingError::RollbackFailed)),
            BoundUnitBindingError::Binding(BindingError::RollbackFailed)
        );
    }
}
