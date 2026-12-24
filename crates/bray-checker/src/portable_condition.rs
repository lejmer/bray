use bray_bound_tree::{BoundReferenceTarget, StorageProjection};
use bray_diagnostics::{
    DiagnosticCondition as Condition, DiagnosticConditionProjection as Projection, DiagnosticName, DiagnosticType,
};
use bray_symbols::{AnySymbolId, ConstantTermData, ConstantValueKind, SymbolName};

use crate::diagnostic::{declaration_path, diagnostic_type_within};
use crate::execution_guarantees::ExecutionCallee;
use crate::{CheckerQueryResult, CheckerRequestContext, ExecutionCondition, PlaceRoot, ValueName, ValueOrigin};

type Outcome<C> = CheckerQueryResult<Condition, <C as CheckerRequestContext>::UpstreamError>;

/// A portable condition over callable arguments, receiver first, and then the result.
struct Scope<'s, C: CheckerRequestContext + ?Sized> {
    context: &'s C,
    arguments: &'s [Condition],
}

impl<C: CheckerRequestContext + ?Sized> Scope<'_, C> {
    fn context(&self) -> &C {
        self.context
    }

    fn argument(&self, ordinal: u32) -> Condition {
        self.arguments
            .get(usize::try_from(ordinal).expect("argument ordinal fits host"))
            .cloned()
            .unwrap_or(Condition::Argument(ordinal))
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

    condition(&Scope { context, arguments }, &value, &mut 128)
}

/// Describes a condition that a body knows. What only the body names, such as its values, has no description.
pub(crate) fn body_condition<C: CheckerRequestContext + ?Sized>(context: &C, value: &ExecutionCondition) -> Outcome<C> {
    condition(&Scope { context, arguments: &[] }, value, &mut 128)
}

fn condition<C: CheckerRequestContext + ?Sized>(
    scope: &Scope<'_, C>,
    value: &ExecutionCondition,
    budget: &mut usize,
) -> Outcome<C> {
    let Some(remaining) = budget.checked_sub(1) else {
        return Ok(Condition::Elided);
    };

    *budget = remaining;

    Ok(match value.kind() {
        crate::ExecutionConditionKind::Boolean(value) => Condition::Boolean(*value),
        crate::ExecutionConditionKind::Literal(value) => literal(scope, value.kind(), budget)?,
        crate::ExecutionConditionKind::Input(value) => named_value(scope, value, budget)?,
        crate::ExecutionConditionKind::Result => Condition::Result,
        crate::ExecutionConditionKind::JoinPath(_) => Condition::Unknown,
        crate::ExecutionConditionKind::Expression(_) => {
            panic!("a portable condition reads only callable arguments and the result: {value:?}")
        }
        crate::ExecutionConditionKind::Present(value) => Condition::Present(Box::new(condition(scope, value, budget)?)),
        crate::ExecutionConditionKind::Constructed(base, _)
        | crate::ExecutionConditionKind::Trusted(base)
        | crate::ExecutionConditionKind::Borrowed(base) => condition(scope, base, budget)?,
        // The part speaks of the inputs as they were when the declaration started, which `old` names.
        crate::ExecutionConditionKind::Entry { condition: base, .. } => {
            let old = SymbolName::try_new("old").expect("`old` is a name");

            let arguments = scope
                .arguments
                .iter()
                .map(|argument| match argument {
                    Condition::Named(path) => {
                        let old = DiagnosticName::of(&old);

                        Condition::Named(std::iter::once(old).chain(path.iter().cloned()).collect())
                    }
                    argument => argument.clone(),
                })
                .collect::<Vec<_>>();

            condition(&Scope { context: scope.context, arguments: &arguments }, base, budget)?
        }
        crate::ExecutionConditionKind::Observation { owner, .. } => condition(scope, owner, budget)?,
        crate::ExecutionConditionKind::Predicate(predicate, arguments) => {
            let context = scope.context();
            let definition = predicate.definition().into_any();

            let (subject, path) = match predicate.requirement() {
                Some(requirement) => {
                    let application = context
                        .semantic_values()
                        .trait_application_data(requirement.trait_application());

                    let mut path = declaration_path(context, application.definition().into())?;

                    path.extend(context.member_name(definition)?.map(DiagnosticName::of));

                    (Some(diagnostic_type_within(context, requirement.subject(), budget)?), path)
                }
                None => (None, declaration_path(context, definition)?),
            };

            application(scope, subject, path, predicate.substitution(), arguments, budget)?
        }
        crate::ExecutionConditionKind::Call(ExecutionCallee::Default(provider, _), ..) => {
            default_value(scope, *provider)?
        }
        crate::ExecutionConditionKind::Call(callable, _, _, arguments, _) => {
            let path = declaration_path(scope.context(), callable.symbol())?;

            application(scope, None, path, callable.substitution(), arguments, budget)?
        }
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
        // No expression names what a box holds.
        crate::ExecutionConditionKind::Projection(StorageProjection::OwnedTarget, _) => Condition::Unknown,
        crate::ExecutionConditionKind::Projection(projection, value) => Condition::Projection {
            value: Box::new(condition(scope, value, budget)?),
            projection: projection_value(scope, *projection)?,
        },
        crate::ExecutionConditionKind::Element(sequence, index) => Condition::Projection {
            value: Box::new(condition(scope, sequence, budget)?),
            projection: Projection::Element(Box::new(condition(scope, index, budget)?)),
        },
        crate::ExecutionConditionKind::Slice { sequence, start, end } => {
            let value = Box::new(condition(scope, sequence, budget)?);

            let mut bound = |bound: &Option<std::sync::Arc<ExecutionCondition>>| {
                bound
                    .as_deref()
                    .map(|bound| condition(scope, bound, budget).map(Box::new))
                    .transpose()
            };

            Condition::Projection {
                value,
                projection: Projection::Slice { start: bound(start)?, end: bound(end)? },
            }
        }
        crate::ExecutionConditionKind::Every { position, start, end, condition: holds } => {
            let (start, end, holds) = position.without_subtraction(start, end, holds);

            let mut part = |part| condition(scope, &part, budget).map(Box::new);

            Condition::Every {
                position: position.level,
                start: part(start)?,
                end: part(end)?,
                condition: part(holds)?,
            }
        }
        crate::ExecutionConditionKind::Position(position) => Condition::Position(position.level),
        crate::ExecutionConditionKind::Variant(variant) => {
            Condition::Named(declaration_path(scope.context(), (*variant).into())?)
        }
        crate::ExecutionConditionKind::Tagged(variant, value) => Condition::Application {
            subject: None,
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
        crate::ExecutionConditionKind::BodyValue(..)
        | crate::ExecutionConditionKind::BodyOwner(..)
        | crate::ExecutionConditionKind::Updated { .. }
        | crate::ExecutionConditionKind::Offset(..)
        | crate::ExecutionConditionKind::Repeated(_)
        | crate::ExecutionConditionKind::Unknown => Condition::Unknown,
        crate::ExecutionConditionKind::Discriminant(value) | crate::ExecutionConditionKind::Descriptor(_, value) => {
            condition(scope, value, budget)?
        }
        crate::ExecutionConditionKind::ValueAlias(_, _) => {
            panic!("internal data alias reached source diagnostic rendering: {value:?}")
        }
    })
}

fn application<C: CheckerRequestContext + ?Sized>(
    scope: &Scope<'_, C>,
    subject: Option<DiagnosticType>,
    path: Vec<DiagnosticName>,
    substitution: bray_symbols::GenericSubstitutionId,
    arguments: &[ExecutionCondition],
    budget: &mut usize,
) -> Outcome<C> {
    let types = crate::diagnostic::diagnostic_generic_arguments(scope.context(), substitution, budget)?;

    // A call is shown as it was written, without the arguments that it omits.
    let written = arguments
        .iter()
        .rposition(|argument| !is_omitted(argument))
        .map_or(0, |last| last + 1);

    let arguments = arguments[..written]
        .iter()
        .map(|argument| {
            if is_omitted(argument) {
                return Ok(Condition::Elided);
            }

            condition(scope, argument, budget)
        })
        .collect::<Result<_, _>>()?;

    Ok(Condition::Application { subject, path, types, arguments })
}

/// Whether a call uses a default value for an argument.
fn is_omitted(argument: &ExecutionCondition) -> bool {
    matches!(
        argument.kind(),
        crate::ExecutionConditionKind::Call(ExecutionCallee::Default(..), ..)
    )
}

/// Describes a default value by the name of its parameter, as the conditions of the function use it.
fn default_value<C: CheckerRequestContext + ?Sized>(
    scope: &Scope<'_, C>,
    provider: bray_symbols::DefaultValueProvider,
) -> Outcome<C> {
    let context = scope.context();

    let name = match context.default_subject(provider)? {
        Some(subject) => context.member_name(subject)?,
        None => panic!("a default value belongs to a parameter: {provider:?}"),
    };

    Ok(match name {
        Some(name) => Condition::Named(vec![bray_diagnostics::DiagnosticName::of(name)]),
        None => Condition::Unknown,
    })
}

fn self_name() -> bray_diagnostics::DiagnosticName {
    bray_diagnostics::DiagnosticName::keyword(bray_syntax::SyntaxKind::SelfValueKeyword)
}

fn named_value<C: CheckerRequestContext + ?Sized>(
    scope: &Scope<'_, C>,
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
                (AnySymbolId::GenericConstParameter(parameter), None) => {
                    let parameter = context
                        .generic_const_parameter(*parameter)?
                        .expect("a checked generic constant has a source or imported parameter record");

                    Condition::GenericArgument(parameter.ordinal())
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
        ValueOrigin::Argument(ordinal) => scope.argument(ordinal.raw()),
        ValueOrigin::Initial(PlaceRoot::Constant(term)) => {
            match scope.context().semantic_values().constant_term_data(*term) {
                ConstantTermData::DefinitionApplication { definition, .. } => {
                    Condition::Named(declaration_path(scope.context(), definition.into_any())?)
                }
                ConstantTermData::TraitConstant { member, .. } => {
                    Condition::Named(declaration_path(scope.context(), (*member).into())?)
                }
                ConstantTermData::Code(_) => Condition::Elided,
                _ => term_value(scope, *term, budget)?,
            }
        }
        ValueOrigin::Initial(PlaceRoot::Static(selection)) => {
            Condition::Named(declaration_path(scope.context(), selection.template().declaration().into())?)
        }
        ValueOrigin::Initial(
            PlaceRoot::Binding(BoundReferenceTarget::Local(_) | BoundReferenceTarget::Entry(_)) | PlaceRoot::Storage(_),
        ) => {
            panic!("a portable condition reads only callable arguments and the result: {value:?}")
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

fn projection_value<C: CheckerRequestContext + ?Sized>(
    scope: &Scope<'_, C>,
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
        StorageProjection::ElementFromStart(index) => Projection::Element(Box::new(Condition::Literal(
            bray_diagnostics::DiagnosticSnippet::of(&crate::constant::ConstantSpelling(&ConstantValueKind::Integer(
                bray_symbols::IntegerConstant::from_u64(index.raw().into()),
            ))),
        ))),
        StorageProjection::NullableValue => Projection::NullableValue,
        _ => unreachable!("a value's component has a name of its own: {value:?}"),
    })
}

/// Describes a constant that a type contains, in at most as many parts as `budget` has left.
pub(crate) fn constant_value<C: CheckerRequestContext + ?Sized>(
    context: &C,
    term: bray_symbols::ConstantTermId,
    budget: &mut usize,
) -> Outcome<C> {
    term_value(&Scope { context, arguments: &[] }, term, budget)
}

fn term_value<C: CheckerRequestContext + ?Sized>(
    scope: &Scope<'_, C>,
    term: bray_symbols::ConstantTermId,
    budget: &mut usize,
) -> Outcome<C> {
    let value = crate::execution_condition_from_term(scope.context().semantic_values(), term, &[])
        .expect("diagnostic constant term belongs to the checked semantic store");

    condition(scope, &value, budget)
}

fn literal<C: CheckerRequestContext + ?Sized>(
    scope: &Scope<'_, C>,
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
        ConstantValueKind::NullPointer => Condition::NullPointer,
        ConstantValueKind::Place { .. } | ConstantValueKind::Callable(_) => Condition::Elided,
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
