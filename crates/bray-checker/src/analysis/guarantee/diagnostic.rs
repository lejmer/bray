use bray_bound_tree::{BoundExpressionId, BoundReferenceTarget, StorageProjection};
use bray_diagnostics::{
    DiagnosticCondition as Condition, DiagnosticConditionProjection as Projection, DiagnosticTypeArgument,
};
use bray_symbols::{AnyLocalSymbolId, AnySymbolId, ConstantValueKind, GenericArgument};

use crate::analysis::guarantee::flow::ExecutionFlowDomain;
use crate::diagnostic::declaration_path;
use crate::{
    CheckerQueryResult, CheckerRequestContext, ExecutionCondition, ExecutionPlace, PlaceRoot, ValueName, ValueOrigin,
};

type Outcome<C> = CheckerQueryResult<Condition, <C as CheckerRequestContext>::UpstreamError>;

/// What a described condition can name.
enum Scope<'s, 'a, 'view, C: CheckerRequestContext + ?Sized> {
    /// The checked body that states the condition, with its locals and expressions.
    Body(&'s ExecutionFlowDomain<'a, 'view, C>),
    /// A portable condition over callable arguments, receiver first, and then the result.
    Portable {
        context: &'s C,
        arguments: &'s [Condition],
    },
}

impl<'s, 'a, 'view, C: CheckerRequestContext + ?Sized> Scope<'s, 'a, 'view, C> {
    fn context(&self) -> &C {
        match self {
            Self::Body(domain) => domain.request.context(),
            Self::Portable { context, .. } => context,
        }
    }

    fn body(&self) -> &'s ExecutionFlowDomain<'a, 'view, C> {
        match self {
            Self::Body(domain) => domain,
            Self::Portable { .. } => panic!("a portable condition reads only callable arguments and the result"),
        }
    }

    fn argument(&self, ordinal: u32) -> Condition {
        let argument = match self {
            Self::Body(_) => None,
            Self::Portable { arguments, .. } => {
                arguments.get(usize::try_from(ordinal).expect("argument ordinal fits host"))
            }
        };

        argument.cloned().unwrap_or(Condition::Argument(ordinal))
    }
}

/// Describes the portable contract condition `term` as a diagnostic or a failure report shows it.
/// `arguments` names the callable inputs, receiver first, where they have names. The input after
/// them is the result.
pub fn portable_condition<C: CheckerRequestContext + ?Sized>(
    context: &C,
    term: bray_symbols::ConstantTermId,
    arguments: &[Option<bray_diagnostics::DiagnosticName>],
) -> Outcome<C> {
    let arguments = arguments
        .iter()
        .zip(0..)
        .map(|(name, ordinal)| match name {
            Some(name) => Condition::Named(vec![name.clone()]),
            None => Condition::Argument(ordinal),
        })
        .collect::<Vec<_>>();

    condition_over(context, term, &arguments)
}

/// Describes the portable contract condition `term` over the described callable inputs, receiver first.
pub(crate) fn condition_over<C: CheckerRequestContext + ?Sized>(
    context: &C,
    term: bray_symbols::ConstantTermId,
    arguments: &[Condition],
) -> Outcome<C> {
    let value = crate::execution_condition_from_type_term(context.semantic_values(), term, arguments.len())
        .expect("portable condition belongs to the semantic store");

    condition(&Scope::Portable { context, arguments }, &value, &mut 128)
}

pub(super) fn witness_transfer<C: CheckerRequestContext + ?Sized>(
    domain: &ExecutionFlowDomain<'_, '_, C>,
    kind: bray_diagnostics::DiagnosticWitnessTransferKind,
    carrier: &ExecutionCondition,
    guarantee: &ExecutionCondition,
) -> CheckerQueryResult<bray_diagnostics::DiagnosticWitnessTransfer, C::UpstreamError> {
    Ok(bray_diagnostics::DiagnosticWitnessTransfer {
        kind,
        carrier: condition(&Scope::Body(domain), carrier, &mut 128)?,
        guarantee: condition(&Scope::Body(domain), guarantee, &mut 128)?,
    })
}

pub(super) fn panic_requirement<C: CheckerRequestContext + ?Sized>(
    flow: &super::flow::ExecutionFlow<'_, '_, C>,
    node: bray_bound_tree::AnyBoundNodeId,
) -> CheckerQueryResult<Option<bray_diagnostics::DiagnosticContractObligation>, C::UpstreamError> {
    for edge in flow.domain.graph.edges() {
        let Some(crate::analysis::model::AnalysisRefinement::InvocationEntry { invocation, admitted: false }) =
            edge.refinement()
        else {
            continue;
        };

        if invocation.node() != node || flow.edge_outputs(edge).is_empty() {
            continue;
        }

        let Some(contract) = flow
            .domain
            .request
            .trusted_contracts()
            .and_then(|contracts| contracts.calls.get(&invocation))
        else {
            continue;
        };

        let state = flow.output(edge.source()).expect("reachable entry failure has a source state");

        let entry = state
            .entries
            .get(&invocation)
            .expect("entry failure retains its captured input values before retirement");

        if let Err(failed) = entry.prove_requirements_with_cache(
            &flow.domain.proofs,
            contract.preconditions.iter().map(|(condition, _)| condition),
        ) {
            return obligation(
                &flow.domain,
                bray_diagnostics::DiagnosticContractObligationKind::CallRequirement,
                &failed,
            )
            .map(Some);
        }
    }

    Ok(None)
}

pub(super) fn obligation<C: CheckerRequestContext + ?Sized>(
    domain: &ExecutionFlowDomain<'_, '_, C>,
    kind: bray_diagnostics::DiagnosticContractObligationKind,
    failed: &crate::UnprovenExecutionCondition,
) -> CheckerQueryResult<bray_diagnostics::DiagnosticContractObligation, C::UpstreamError> {
    Ok(bray_diagnostics::DiagnosticContractObligation {
        kind,
        required: condition(&Scope::Body(domain), failed.required(), &mut 128)?,
        actual: condition(&Scope::Body(domain), failed.actual(), &mut 128)?,
    })
}

fn condition<C: CheckerRequestContext + ?Sized>(
    scope: &Scope<'_, '_, '_, C>,
    value: &ExecutionCondition,
    budget: &mut usize,
) -> Outcome<C> {
    let Some(remaining) = budget.checked_sub(1) else {
        return Ok(Condition::Elided);
    };

    *budget = remaining;

    Ok(match value.kind() {
        crate::ExecutionConditionKind::CapturedValue { value, .. }
        | crate::ExecutionConditionKind::DeferredValue { value, .. } => condition(scope, value, budget)?,
        crate::ExecutionConditionKind::StorageValue(_, operands) => match operands.first() {
            Some(source) => condition(scope, source, budget)?,
            None => Condition::Unknown,
        },
        crate::ExecutionConditionKind::Boolean(value) => Condition::Boolean(*value),
        crate::ExecutionConditionKind::Literal(value) => literal(scope, value.kind(), budget)?,
        crate::ExecutionConditionKind::Input(value) => named_value(scope, value, budget)?,
        crate::ExecutionConditionKind::Joined(_, value) => named_value(scope, &ValueName::initial(value), budget)?,
        crate::ExecutionConditionKind::Result => Condition::Result,
        crate::ExecutionConditionKind::JoinPath(_) => Condition::Unknown,
        crate::ExecutionConditionKind::Expression(value) | crate::ExecutionConditionKind::ScopedCapability(value) => {
            expression(scope, *value, budget)?
        }
        crate::ExecutionConditionKind::Present(value) => Condition::Present(Box::new(condition(scope, value, budget)?)),
        crate::ExecutionConditionKind::Constructed(base, _)
        | crate::ExecutionConditionKind::ScalarValue(base)
        | crate::ExecutionConditionKind::PostState(_, base)
        | crate::ExecutionConditionKind::Trusted(base)
        | crate::ExecutionConditionKind::Borrowed(base)
        | crate::ExecutionConditionKind::Entry { condition: base, .. }
        | crate::ExecutionConditionKind::InitializedSnapshot(_, base, _) => condition(scope, base, budget)?,
        crate::ExecutionConditionKind::Observation { owner, .. } => condition(scope, owner, budget)?,
        crate::ExecutionConditionKind::Predicate(predicate, substitution, arguments) => {
            application(scope, predicate.into_any(), *substitution, arguments, budget)?
        }
        crate::ExecutionConditionKind::Call(callable, _, _, arguments, _) => application(
            scope,
            callable.definition().symbol(),
            callable.substitution(),
            arguments,
            budget,
        )?,
        crate::ExecutionConditionKind::Operation(operation, operands) => {
            // An equality of floating-point numbers is shown as it was written.
            let (operation, operands) = match value.floating_equality_operands() {
                Some(operands) => (bray_bound_tree::BoundOperator::Equal, operands),
                None => (*operation, operands),
            };

            Condition::Operation {
                operation: crate::constant::diagnostic_operation(operation),
                operands: operands
                    .iter()
                    .map(|value| condition(scope, value, budget))
                    .collect::<Result<_, _>>()?,
            }
        }
        crate::ExecutionConditionKind::Projection(projection, value) => Condition::Projection {
            value: Box::new(condition(scope, value, budget)?),
            projection: projection_value(scope, *projection)?,
        },
        crate::ExecutionConditionKind::Variant(variant) => {
            Condition::Named(declaration_path(scope.context(), (*variant).into())?)
        }
        crate::ExecutionConditionKind::Tagged(variant, value) => Condition::Application {
            path: declaration_path(scope.context(), (*variant).into())?,
            types: Vec::new(),
            arguments: vec![condition(scope, value, budget)?],
        },
        crate::ExecutionConditionKind::VariantTest(variant, value) => Condition::VariantTest {
            value: Box::new(condition(scope, value, budget)?),
            variant: bray_diagnostics::DiagnosticName::qualified(&declaration_path(
                scope.context(),
                (*variant).into(),
            )?),
        },
        crate::ExecutionConditionKind::BodyValue(..) | crate::ExecutionConditionKind::Unknown => Condition::Unknown,
        crate::ExecutionConditionKind::Discriminant(value) | crate::ExecutionConditionKind::Descriptor(_, value) => {
            condition(scope, value, budget)?
        }
        crate::ExecutionConditionKind::ValueAlias(_, _) => {
            panic!("internal data alias reached source diagnostic rendering: {value:?}")
        }
    })
}

fn application<C: CheckerRequestContext + ?Sized>(
    scope: &Scope<'_, '_, '_, C>,
    symbol: AnySymbolId,
    substitution: bray_symbols::GenericSubstitutionId,
    arguments: &[ExecutionCondition],
    budget: &mut usize,
) -> Outcome<C> {
    let selected = scope.context().semantic_values().generic_substitution_data(substitution);

    let types = selected
        .bindings()
        .iter()
        .map(|binding| match binding.argument() {
            GenericArgument::Type(ty) => {
                crate::diagnostic::diagnostic_type(scope.context(), ty).map(DiagnosticTypeArgument::Type)
            }
            GenericArgument::Constant(_) => Ok(DiagnosticTypeArgument::Constant),
        })
        .collect::<Result<_, _>>()?;

    Ok(Condition::Application {
        path: declaration_path(scope.context(), symbol)?,
        types,
        arguments: arguments
            .iter()
            .map(|value| condition(scope, value, budget))
            .collect::<Result<_, _>>()?,
    })
}

fn expression<C: CheckerRequestContext + ?Sized>(
    scope: &Scope<'_, '_, '_, C>,
    value: BoundExpressionId,
    budget: &mut usize,
) -> Outcome<C> {
    let Some(bound) = scope.body().request.view().expression(value) else {
        // The expression belongs to the contract, and the error already points at its clause.
        return Ok(Condition::Elided);
    };

    if let bray_bound_tree::BoundExpression::Name(name) = bound {
        return named_value(scope, &ValueName::from(name.target()), budget);
    }

    if let Some(selection @ bray_bound_tree::SemanticSelection::Call(call)) =
        scope.body().semantics.selections().expression(value)
        && let bray_bound_tree::BoundCallableTarget::Declaration(callable) = call.target()
    {
        let arguments = selection
            .inputs()
            .filter_map(|input| input.expression())
            .map(|expression| ExecutionCondition::new(crate::ExecutionConditionKind::Expression(expression)))
            .collect::<Vec<_>>();

        return application(
            scope,
            callable.definition().symbol(),
            callable.substitution(),
            &arguments,
            budget,
        );
    }

    Ok(Condition::Source(crate::diagnostic::expression_snippet(
        scope.body().request,
        value,
    )))
}

fn self_name() -> bray_diagnostics::DiagnosticName {
    bray_diagnostics::DiagnosticName::keyword(bray_syntax::SyntaxKind::SelfValueKeyword)
}

/// Returns the source name of a callable input of the checked body.
pub(super) fn input_name<C: CheckerRequestContext + ?Sized>(
    domain: &ExecutionFlowDomain<'_, '_, C>,
    input: BoundReferenceTarget,
) -> CheckerQueryResult<bray_diagnostics::DiagnosticName, C::UpstreamError> {
    Ok(match input {
        BoundReferenceTarget::Surface(AnySymbolId::ReceiverParameter(_)) => self_name(),
        BoundReferenceTarget::Surface(symbol) => bray_diagnostics::DiagnosticName::of(
            domain
                .request
                .context()
                .member_name(symbol)?
                .expect("a named callable input retains its source name"),
        ),
        BoundReferenceTarget::Local(AnyLocalSymbolId::AnonymousCallableParameter(id)) => {
            bray_diagnostics::DiagnosticName::of(
                &domain
                    .request
                    .unit()
                    .local_symbols()
                    .anonymous_parameter(id)
                    .expect("lambda input is installed")
                    .name(),
            )
        }
        BoundReferenceTarget::Local(local) => panic!("callable input {local:?} is not a parameter"),
    })
}

fn named_value<C: CheckerRequestContext + ?Sized>(
    scope: &Scope<'_, '_, '_, C>,
    value: &ValueName,
    budget: &mut usize,
) -> Outcome<C> {
    let mut result = match &value.root {
        ValueOrigin::Initial(PlaceRoot::Binding(BoundReferenceTarget::Surface(AnySymbolId::ReceiverParameter(_)))) => {
            Condition::Named(vec![self_name()])
        }
        ValueOrigin::Initial(PlaceRoot::Binding(BoundReferenceTarget::Surface(symbol))) => {
            let context = scope.context();
            let name = context.member_name(*symbol)?;

            match (symbol, name) {
                (AnySymbolId::CallableParameter(parameter), None) => {
                    let parameter = context
                        .callable_parameter(*parameter)?
                        .expect("checked unnamed input retains its source/imported parameter record");

                    Condition::Argument(parameter.ordinal())
                }
                (_, None) => panic!("checked condition input {value:?} has no source/imported name"),
                (symbol, Some(name)) => match symbol {
                    AnySymbolId::CallableParameter(_) | AnySymbolId::GenericConstParameter(_) => {
                        Condition::Named(vec![bray_diagnostics::DiagnosticName::of(&name)])
                    }
                    AnySymbolId::StructField(_) | AnySymbolId::UnionPayloadField(_) => Condition::Projection {
                        value: Box::new(Condition::Named(vec![self_name()])),
                        projection: bray_diagnostics::DiagnosticConditionProjection::Field(
                            bray_diagnostics::DiagnosticName::of(&name),
                        ),
                    },
                    _ => Condition::Named(declaration_path(scope.context(), *symbol)?),
                },
            }
        }
        ValueOrigin::Initial(PlaceRoot::Binding(BoundReferenceTarget::Local(local))) => {
            let locals = scope.body().request.unit().local_symbols();

            match local {
                AnyLocalSymbolId::Binding(id) => Condition::Named(vec![bray_diagnostics::DiagnosticName::of(
                    &locals.binding(*id).expect("condition binding is installed").name(),
                )]),
                AnyLocalSymbolId::AnonymousCallableParameter(id) => {
                    Condition::Named(vec![bray_diagnostics::DiagnosticName::of(
                        &locals
                            .anonymous_parameter(*id)
                            .expect("condition parameter is installed")
                            .name(),
                    )])
                }
                AnyLocalSymbolId::Constant(id) => Condition::Named(vec![bray_diagnostics::DiagnosticName::of(
                    &locals.constant(*id).expect("condition constant is installed").name(),
                )]),
                AnyLocalSymbolId::PostconditionResult(_) => Condition::Result,
                AnyLocalSymbolId::AnonymousCallable(_) => {
                    let anchor = locals.syntax_anchor(*local).expect("condition callable has its source anchor");

                    Condition::Source(scope.body().request.source_syntax(anchor).snippet())
                }
            }
        }
        ValueOrigin::Argument(ordinal) => scope.argument(ordinal.raw()),
        ValueOrigin::FrameInput { source, .. } => condition(scope, source, budget)?,
        ValueOrigin::Initial(PlaceRoot::Constant(term)) => term_value(scope, *term, budget)?,
        ValueOrigin::Initial(PlaceRoot::Static(selection)) => {
            Condition::Named(declaration_path(scope.context(), selection.template().declaration().into())?)
        }
        ValueOrigin::Initial(PlaceRoot::Pointee { producer, .. }) => match producer {
            Some(producer) => occurrence(scope, *producer, budget)?,
            None => Condition::Unknown,
        },
        ValueOrigin::Initial(PlaceRoot::Storage(storage)) => {
            let identity = scope.body().storage.identity(*storage).expect("condition storage is planned");

            if let Some(rebound) = ExecutionPlace::storage_identity(scope.body().storage, *storage)
                .map(|place| ValueName::initial(&place))
                .filter(|other| other.root != value.root)
            {
                named_value(scope, &rebound, budget)?
            } else if let Some(producer) = identity.definition_occurrence() {
                occurrence(scope, producer, budget)?
            } else {
                Condition::Unknown
            }
        }
    };

    for projection in value.projections.iter().copied() {
        result = Condition::Projection {
            value: Box::new(result),
            projection: projection_value(scope, projection)?,
        };
    }

    Ok(result)
}

fn occurrence<C: CheckerRequestContext + ?Sized>(
    scope: &Scope<'_, '_, '_, C>,
    site: bray_bound_tree::BoundExecutionSite,
    budget: &mut usize,
) -> Outcome<C> {
    let source = match site {
        bray_bound_tree::BoundExecutionSite::CallInput { expression, ordinal } => {
            let input = scope
                .body()
                .semantics
                .selections()
                .expression(expression)
                .expect("diagnostic invocation retains its checked selection")
                .input(ordinal)
                .expect("diagnostic input retains its selected ordinal");

            match input.expression() {
                Some(source) => source,
                None => {
                    let bray_symbols::DependencySubjectRoot::Parameter(ordinal) = input.root() else {
                        panic!("a declaration-owned default belongs to a formal parameter");
                    };

                    return Ok(Condition::Argument(ordinal.raw()));
                }
            }
        }
        _ => match site.expression() {
            Some(source) => source,
            None => return Ok(Condition::Unknown),
        },
    };

    expression(scope, source, budget)
}

fn projection_value<C: CheckerRequestContext + ?Sized>(
    scope: &Scope<'_, '_, '_, C>,
    value: StorageProjection,
) -> CheckerQueryResult<Projection, C::UpstreamError> {
    Ok(match value {
        StorageProjection::ProductField(field) => Projection::Field(bray_diagnostics::DiagnosticName::of(
            &scope.context().member_name(field.into())?.expect("checked field has a name"),
        )),
        StorageProjection::ActiveUnionPayloadField { field, .. } => {
            Projection::Field(bray_diagnostics::DiagnosticName::of(
                &scope
                    .context()
                    .member_name(field.into())?
                    .expect("checked union field has a name"),
            ))
        }
        StorageProjection::TupleElement(index) => Projection::TupleElement(index.raw()),
        StorageProjection::ElementFromStart(index) => Projection::ArrayElement(index.raw()),
        StorageProjection::NullableValue => Projection::NullableValue,
        _ => unreachable!("a value's component has a name of its own: {value:?}"),
    })
}

fn term_value<C: CheckerRequestContext + ?Sized>(
    scope: &Scope<'_, '_, '_, C>,
    term: bray_symbols::ConstantTermId,
    budget: &mut usize,
) -> Outcome<C> {
    let inputs = match scope {
        Scope::Body(domain) => domain
            .request
            .trusted_contracts()
            .map_or(&[][..], |contracts| &contracts.inputs),
        Scope::Portable { .. } => &[],
    };

    let value = crate::execution_condition_from_term(scope.context().semantic_values(), term, inputs)
        .expect("diagnostic constant term belongs to the checked semantic store");

    condition(scope, &value, budget)
}

fn literal<C: CheckerRequestContext + ?Sized>(
    scope: &Scope<'_, '_, '_, C>,
    value: &ConstantValueKind,
    budget: &mut usize,
) -> Outcome<C> {
    let Some(remaining) = budget.checked_sub(1) else {
        return Ok(Condition::Elided);
    };

    *budget = remaining;

    Ok(match value {
        ConstantValueKind::Unit => Condition::Unit,
        ConstantValueKind::StaticAddress(selection) => {
            Condition::StaticAddress(declaration_path(scope.context(), selection.template().declaration().into())?)
        }
        ConstantValueKind::Borrowed(value) => {
            let value = scope.context().semantic_values().constant_value_data(*value);

            literal(scope, value.kind(), budget)?
        }
        ConstantValueKind::Boolean(value) => Condition::Boolean(*value),
        ConstantValueKind::Integer(_) => Condition::Literal(bray_diagnostics::DiagnosticSnippet::of(
            &crate::constant::ConstantSpelling(value),
        )),
        ConstantValueKind::Character(value) => Condition::Character(*value),
        ConstantValueKind::String(_) => Condition::String(bray_diagnostics::DiagnosticSnippet::of(
            &crate::constant::ConstantSpelling(value),
        )),
        ConstantValueKind::NullableAbsent => Condition::Absent,
        ConstantValueKind::NullablePresent(value) => {
            let value = scope.context().semantic_values().constant_value_data(*value);

            Condition::Present(Box::new(literal(scope, value.kind(), budget)?))
        }
        ConstantValueKind::Error => Condition::Unknown,
        ConstantValueKind::Real(_)
        | ConstantValueKind::Complex { .. }
        | ConstantValueKind::Tuple(_)
        | ConstantValueKind::Array(_)
        | ConstantValueKind::Product(_)
        | ConstantValueKind::Union { .. } => Condition::Elided,
    })
}
