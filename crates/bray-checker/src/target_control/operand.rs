use bray_bound_tree::{
    BoundExpression, BoundExpressionId, BoundStructuredExpressionKind, CheckedLiteralValues, InlineAssemblyConstraint,
    InlineAssemblyOperand, InlineAssemblyOperandKind as Kind, MAX_INLINE_ASSEMBLY_OPERANDS,
};
use bray_compiler_known::RepresentationRole;
use bray_diagnostics::{
    DiagnosticBag, DiagnosticInlineAssemblyGroup as Group, DiagnosticSnippet,
    DiagnosticTargetControlProblem as Problem, DiagnosticTargetControlRequirement as Requirement,
};
use bray_symbols::{CallableExecution, CallableSignatureQuery, ConstantValueId, ConstantValueKind, TypeData, TypeId};
use bray_target::TargetControlSupport;

use super::contract::{ConstraintRejection, RegisterTypeMismatch, check_register_type, parse_constraint};
use super::operation::{Checked, LiteralText, Rejection};
use crate::diagnostic::expression_span;
use crate::{CheckerRequestContext, CheckerSemanticQueryProvider, CheckerSource, CheckerUnitView};

pub(super) type CheckedAssemblyOperands = ([Option<InlineAssemblyOperand>; MAX_INLINE_ASSEMBLY_OPERANDS], u8);

/// The structural type arguments of one assembly call with the arguments that carry them.
pub(super) struct AssemblyGroups {
    /// The call, which carries the output type.
    pub(super) call: BoundExpressionId,
    pub(super) inputs: (TypeId, BoundExpressionId),
    pub(super) outputs: Option<TypeId>,
    pub(super) labels: Option<(TypeId, BoundExpressionId)>,
}

/// The next unused element of each group, in constraint order.
#[derive(Default)]
struct Ordinals {
    input: usize,
    runtime_input: usize,
    output: usize,
    label: usize,
}

/// Matches each constraint to its tuple element and checks the element against the constraint.
pub(super) fn checked_operands<C>(
    request: CheckerUnitView<'_, C>,
    literals: &CheckedLiteralValues,
    control: TargetControlSupport,
    constraints: &LiteralText<'_>,
    ranges: &[(usize, usize)],
    groups: AssemblyGroups,
    diagnostics: &mut DiagnosticBag,
) -> Checked<CheckedAssemblyOperands, C::UpstreamError>
where
    C: CheckerRequestContext + CheckerSemanticQueryProvider<CallableSignatureQuery> + ?Sized,
{
    let (inputs_type, inputs_expression) = groups.inputs;

    let group = |ty, group, expression| {
        if is_recovered_type(request, ty) {
            return Err(Rejection::Recovered);
        }

        tuple_elements(request, ty)
            .ok_or_else(|| Rejection::Problem(expression_span(request, expression), Problem::GroupNotTuple { group }))
    };

    let elements = (
        group(inputs_type, Group::Inputs, inputs_expression),
        groups
            .outputs
            .map_or(Ok(Vec::new()), |ty| group(ty, Group::Outputs, groups.call)),
        groups
            .labels
            .map_or(Ok(Vec::new()), |(ty, labels)| group(ty, Group::Labels, labels)),
    );

    let (inputs, outputs, labels) = match elements {
        (Ok(inputs), Ok(outputs), Ok(labels)) => (inputs, outputs, labels),
        (Err(rejection), _, _) | (_, Err(rejection), _) | (_, _, Err(rejection)) => return Ok(Err(rejection)),
    };

    let input_expressions = tuple_expression_elements(request, inputs_expression);

    // The argument check reports a tuple written with another number of elements than `Inputs`.
    if input_expressions
        .as_ref()
        .is_some_and(|expressions| expressions.len() != inputs.len())
    {
        return Ok(Err(Rejection::Recovered));
    }

    let pointer_width = request.selected_target().machine().pointer_width_bits().get();
    let mut descriptors = [None; MAX_INLINE_ASSEMBLY_OPERANDS];
    let mut next = Ordinals::default();

    for (descriptor, &(start, length)) in ranges.iter().enumerate() {
        let source = constraints.part((start, length));

        let parsed = match parse_constraint(control, &constraints.text()[start..start + length]) {
            Ok(parsed) => parsed,
            Err(rejection) => return Ok(Err(constraint_rejection(constraints, start, source, rejection))),
        };

        let element = |elements: &[TypeId], ordinal: usize, group| {
            elements.get(ordinal).copied().ok_or_else(|| {
                Rejection::Problem(
                    source.span(),
                    Problem::ConstraintWithoutElement { constraint: source.snippet(), group },
                )
            })
        };

        let element = match parsed.kind() {
            Kind::Input | Kind::Immediate | Kind::Symbol | Kind::Memory => {
                element(&inputs, next.input, Group::Inputs).map(|ty| (Some(next.input), None, ty))
            }
            Kind::Output | Kind::LateOutput => {
                element(&outputs, next.output, Group::Outputs).map(|ty| (None, Some(next.output), ty))
            }
            Kind::InOut | Kind::EarlyInOut => element(&inputs, next.input, Group::Inputs).and_then(|input| {
                let output = element(&outputs, next.output, Group::Outputs)?;

                if is_recovered_type(request, input) || is_recovered_type(request, output) {
                    Err(Rejection::Recovered)
                } else if input == output {
                    Ok((Some(next.input), Some(next.output), input))
                } else {
                    Err(constraint_problem(source, |constraint| Problem::InOutTypeMismatch {
                        constraint,
                    }))
                }
            }),
            Kind::Label => element(&labels, next.label, Group::Labels).map(|ty| (None, None, ty)),
        };

        let (input, output, ty) = match element {
            Ok(element) => element,
            Err(rejection) => return Ok(Err(rejection)),
        };

        // A recovered element type comes with the diagnostic that explains it.
        if is_recovered_type(request, ty) {
            return Ok(Err(Rejection::Recovered));
        }

        if let Err(rejection) = check_operand_type(request, parsed, ty, source, pointer_width) {
            return Ok(Err(rejection));
        }

        // Only input operands have an element in the inputs tuple, and `element` found it.
        let input_expression = input
            .zip(input_expressions.as_ref())
            .map(|(ordinal, expressions)| expressions[ordinal]);

        // Immediate and symbol operands are compile-time values, read from the inputs tuple as written.
        let compile_time_expression = match (parsed.kind(), input_expression) {
            (Kind::Immediate | Kind::Symbol, None) => {
                return Ok(Err(constraint_problem(source, |constraint| Problem::InputsNotWrittenInPlace {
                    constraint,
                })));
            }
            (Kind::Immediate | Kind::Symbol, Some(expression)) => Some(expression),
            _ => None,
        };

        let constant = match (parsed.kind(), compile_time_expression) {
            (Kind::Immediate, Some(expression)) => match immediate(request, literals, expression, source) {
                Ok(constant) => Some(constant),
                Err(rejection) => return Ok(Err(rejection)),
            },
            _ => None,
        };

        let symbol = match (parsed.kind(), compile_time_expression) {
            (Kind::Symbol, Some(expression)) => {
                match super::symbol::callable_symbol(request, expression, ty, source, diagnostics)? {
                    Ok(symbol) => Some(symbol),
                    Err(rejection) => return Ok(Err(rejection)),
                }
            }
            _ => None,
        };

        let runtime_input = input
            .filter(|_| !matches!(parsed.kind(), Kind::Immediate | Kind::Symbol))
            .map(|_| next.runtime_input);

        descriptors[descriptor] = Some(InlineAssemblyOperand::new(
            parsed.kind(),
            ty,
            input.map(ordinal),
            runtime_input.map(ordinal),
            output.map(ordinal),
            constant,
            symbol,
            u16::try_from(start).expect("the checked constraint list fits 16-bit ranges"),
            u16::try_from(length).expect("the checked constraint list fits 16-bit ranges"),
        ));

        next.input += usize::from(input.is_some());
        next.runtime_input += usize::from(runtime_input.is_some());
        next.output += usize::from(output.is_some());
        next.label += usize::from(parsed.kind() == Kind::Label);
    }

    for (group, elements, constraints_used) in [
        (Group::Inputs, inputs.len(), next.input),
        (Group::Outputs, outputs.len(), next.output),
        (Group::Labels, labels.len(), next.label),
    ] {
        if elements != constraints_used {
            return Ok(Err(Rejection::Problem(
                constraints.source().span(),
                Problem::ElementsWithoutConstraint {
                    group,
                    elements: elements as u64,
                    constraints: constraints_used as u64,
                },
            )));
        }
    }

    let count = u8::try_from(ranges.len()).expect("the checked constraint list has at most the operand maximum");

    Ok(Ok((descriptors, count)))
}

fn ordinal(value: usize) -> u16 {
    u16::try_from(value).expect("an operand ordinal is below the operand maximum")
}

/// Builds a problem about one constraint, quoting it.
pub(super) fn constraint_problem(
    constraint: CheckerSource<'_>,
    problem: impl FnOnce(DiagnosticSnippet) -> Problem,
) -> Rejection {
    Rejection::Problem(constraint.span(), problem(constraint.snippet()))
}

/// Names the rule a constraint breaks. `start` is where the constraint starts in the decoded constraint list.
fn constraint_rejection(
    constraints: &LiteralText<'_>,
    start: usize,
    source: CheckerSource<'_>,
    rejection: ConstraintRejection,
) -> Rejection {
    use bray_bound_tree::InlineAssemblyConstraintError as Error;

    let problem = |problem: fn(DiagnosticSnippet) -> Problem| constraint_problem(source, problem);

    match rejection {
        ConstraintRejection::Structure(Error::MissingClass) => {
            problem(|constraint| Problem::ConstraintMissingClass { constraint })
        }
        ConstraintRejection::Structure(Error::ModifierInClass) => {
            problem(|constraint| Problem::ConstraintModifierInClass { constraint })
        }
        ConstraintRejection::Structure(Error::Nul) => problem(|constraint| Problem::ConstraintNul { constraint }),
        ConstraintRejection::Structure(Error::UnclosedRegister) => {
            problem(|constraint| Problem::ConstraintUnclosedRegister { constraint })
        }
        ConstraintRejection::Structure(Error::UnopenedRegister) => {
            problem(|constraint| Problem::ConstraintUnopenedRegister { constraint })
        }
        ConstraintRejection::Structure(Error::EmptyRegister) => {
            problem(|constraint| Problem::ConstraintEmptyRegister { constraint })
        }
        ConstraintRejection::Structure(Error::BraceInClass) => {
            problem(|constraint| Problem::ConstraintBraceInClass { constraint })
        }
        ConstraintRejection::Structure(Error::ReservedClassOutput) => {
            problem(|constraint| Problem::ConstraintReservedClassOutput { constraint })
        }
        ConstraintRejection::RegisterClass { class } => {
            let class = constraints.part((start + class.0, class.1));

            Rejection::Unsupported(class.span(), Requirement::RegisterClass { class: class.snippet() })
        }
        ConstraintRejection::PhysicalRegister { register } => {
            let register = constraints.part((start + register.0, register.1));

            Rejection::Unsupported(register.span(), Requirement::PhysicalRegister { register: register.snippet() })
        }
    }
}

fn check_operand_type<C>(
    request: CheckerUnitView<'_, C>,
    constraint: InlineAssemblyConstraint<'_>,
    ty: TypeId,
    source: CheckerSource<'_>,
    pointer_width: u16,
) -> Result<(), Rejection>
where
    C: CheckerRequestContext + ?Sized,
{
    let representation = crate::representation::type_representation(request, ty);
    let fail = |problem: fn(DiagnosticSnippet) -> Problem| Err(constraint_problem(source, problem));

    match constraint.kind() {
        Kind::Immediate if !representation.is_some_and(|role| role.integer_representation().is_some()) => {
            fail(|constraint| Problem::ImmediateNotInteger { constraint })
        }
        Kind::Symbol if !matches!(request.semantic_values().type_data(ty), TypeData::Callable(_)) => {
            fail(|constraint| Problem::SymbolNotCallable { constraint })
        }
        Kind::Memory
            if !matches!(
                representation,
                Some(RepresentationRole::RawPointer | RepresentationRole::DevicePointer)
            ) =>
        {
            fail(|constraint| Problem::MemoryNotPointer { constraint })
        }
        Kind::Label => check_label_type(request, ty).map_err(|problem| constraint_problem(source, problem)),
        Kind::Input | Kind::Output | Kind::LateOutput | Kind::InOut | Kind::EarlyInOut => {
            check_register_type(representation, constraint.class(), pointer_width).map_err(|mismatch| {
                constraint_problem(source, |constraint| match mismatch {
                    RegisterTypeMismatch::NoRepresentation => Problem::RegisterTypeNoRepresentation { constraint },
                    RegisterTypeMismatch::NotScalar => Problem::RegisterTypeNotScalar { constraint },
                    RegisterTypeMismatch::IntegerInFloatingClass => {
                        Problem::RegisterIntegerInFloatingClass { constraint }
                    }
                    RegisterTypeMismatch::PointerInFloatingClass => {
                        Problem::RegisterPointerInFloatingClass { constraint }
                    }
                    RegisterTypeMismatch::FloatingInIntegerClass => {
                        Problem::RegisterFloatingInIntegerClass { constraint }
                    }
                    RegisterTypeMismatch::TooWide { width, limit } => Problem::RegisterTooWide {
                        constraint,
                        width: u64::from(width),
                        limit: u64::from(limit),
                    },
                })
            })
        }
        Kind::Immediate | Kind::Symbol | Kind::Memory => Ok(()),
    }
}

/// Reads the literal integer of an immediate operand, written in place in the inputs tuple.
fn immediate<C>(
    request: CheckerUnitView<'_, C>,
    literals: &CheckedLiteralValues,
    expression: BoundExpressionId,
    source: CheckerSource<'_>,
) -> Result<ConstantValueId, Rejection>
where
    C: CheckerRequestContext + ?Sized,
{
    let Some(constant) = literals.expression(expression) else {
        return Err(constraint_problem(source, |constraint| Problem::ImmediateNotLiteral {
            constraint,
        }));
    };

    match request.semantic_values().constant_value_data(constant).kind() {
        ConstantValueKind::Integer(integer) if integer.to_u64().is_none() => {
            Err(constraint_problem(source, |constraint| Problem::ImmediateTooLarge {
                constraint,
            }))
        }
        ConstantValueKind::Integer(_) => Ok(constant),
        // The literal pass reports an integer that does not fit its operand type.
        _ => Err(Rejection::Recovered),
    }
}

/// Checks that a label is a synchronous callable without parameters that never returns, and names the first part
/// it lacks.
fn check_label_type<C>(request: CheckerUnitView<'_, C>, ty: TypeId) -> Result<(), fn(DiagnosticSnippet) -> Problem>
where
    C: CheckerRequestContext + ?Sized,
{
    let TypeData::Callable(callable) = request.semantic_values().type_data(ty) else {
        return Err(|constraint| Problem::LabelNotCallable { constraint });
    };

    if !callable.parameters().is_empty() {
        return Err(|constraint| Problem::LabelHasParameters { constraint });
    }

    if callable.execution() != CallableExecution::Synchronous {
        return Err(|constraint| Problem::LabelNotSynchronous { constraint });
    }

    if crate::representation::type_representation(request, callable.result()) != Some(RepresentationRole::Never) {
        return Err(|constraint| Problem::LabelReturns { constraint });
    }

    Ok(())
}

/// Returns whether `ty` is the type that recovery gives a value an earlier pass rejected with a diagnostic.
fn is_recovered_type<C>(request: CheckerUnitView<'_, C>, ty: TypeId) -> bool
where
    C: CheckerRequestContext + ?Sized,
{
    matches!(request.semantic_values().type_data(ty), TypeData::Error)
}

fn tuple_elements<C>(request: CheckerUnitView<'_, C>, ty: TypeId) -> Option<Vec<TypeId>>
where
    C: CheckerRequestContext + ?Sized,
{
    match request.semantic_values().type_data(ty) {
        TypeData::Tuple(elements) => Some(elements.to_vec()),
        _ if crate::representation::type_representation(request, ty) == Some(RepresentationRole::Unit) => {
            Some(Vec::new())
        }
        _ => None,
    }
}

fn tuple_expression_elements<C>(
    request: CheckerUnitView<'_, C>,
    expression: BoundExpressionId,
) -> Option<Vec<BoundExpressionId>>
where
    C: CheckerRequestContext + ?Sized,
{
    let BoundExpression::Structured(tuple) = request.view().expression(expression)? else {
        return None;
    };

    (tuple.kind() == BoundStructuredExpressionKind::Tuple).then(|| tuple.operands().to_vec())
}
