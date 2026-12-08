use std::collections::BTreeMap;

use bray_bound_tree::{
    BoundExpressionId, CheckedLiteralValues, CheckedMemoryOperationKind, CheckedMemoryOperations,
    CheckedSemanticSelections, ConstructionTarget, MemoryOrder, MemoryReadKind, PointerAddressComparison,
    SelectedOperation, SemanticSelection, VolatileAddressSpace,
};
use bray_compiler_known::ImplementationHook;
use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticBag, DiagnosticKind, DiagnosticLabel, DiagnosticLabelKind, DiagnosticName,
    DiagnosticTargetControlParameter as Parameter, DiagnosticTargetControlProblem as Problem,
    DiagnosticTargetControlRequirement as Requirement, SeverityKind,
};
use bray_source::SourceSpan;
use bray_symbols::{ConstantValueId, ConstantValueKind, TypeId};

use crate::diagnostic::{diagnostic_id, expression_span};
use crate::{
    CheckerOutcome, CheckerQueryError, CheckerRequestContext, CheckerSemanticQueryProvider, CheckerSource,
    CheckerUnitView,
};

pub(crate) enum TargetControlCheck {
    NotApplicable,
    Invalid,
    Valid(CheckedMemoryOperationKind),
}

/// One rule that a target-control call in source breaks, with the most specific source that shows it.
pub(super) enum Rejection {
    Problem(SourceSpan, Problem),
    Unsupported(SourceSpan, Requirement),
    /// The selected target has no inline assembly.
    InlineAssemblyUnavailable,
}

/// A rejection or a checked value, inside a result that carries query failures.
pub(super) type Checked<T, E> = Result<Result<T, Rejection>, CheckerQueryError<E>>;

pub(crate) fn classify_operation<C>(
    request: CheckerUnitView<'_, C>,
    hook: ImplementationHook,
    types: &[TypeId],
    read_kinds: &mut BTreeMap<TypeId, MemoryReadKind>,
    diagnostics: &mut DiagnosticBag,
) -> Result<Option<CheckedMemoryOperationKind>, CheckerOutcome<CheckedMemoryOperations, C::UpstreamError>>
where
    C: CheckerRequestContext + ?Sized,
{
    let one = || {
        let [ty] = types else {
            panic!(
                "Semantic-selection inputs do not describe the requested bound unit or operation category. in classify_operation"
            );
        };

        Ok(*ty)
    };

    let no_types = || {
        if !types.is_empty() {
            panic!(
                "Semantic-selection inputs do not describe the requested bound unit or operation category. in classify_operation"
            );
        }

        Ok(())
    };

    let kind = match hook {
        ImplementationHook::VolatileLoad | ImplementationHook::DeviceVolatileLoad => {
            let pointee = one()?;
            let kind = crate::memory::memory_read_kind(request, pointee, read_kinds, diagnostics)?;

            let address_space = if hook == ImplementationHook::DeviceVolatileLoad {
                VolatileAddressSpace::Device
            } else {
                VolatileAddressSpace::Host
            };

            CheckedMemoryOperationKind::VolatileRead { pointee, address_space, kind }
        }
        ImplementationHook::VolatileStore | ImplementationHook::DeviceVolatileStore => {
            let address_space = if hook == ImplementationHook::DeviceVolatileStore {
                VolatileAddressSpace::Device
            } else {
                VolatileAddressSpace::Host
            };

            CheckedMemoryOperationKind::VolatileWrite { pointee: one()?, address_space }
        }
        ImplementationHook::PointerExposeAddress => CheckedMemoryOperationKind::ExposeAddress { pointee: one()? },
        ImplementationHook::PointerFromExposedAddress => {
            CheckedMemoryOperationKind::FromExposedAddress { pointee: one()? }
        }
        ImplementationHook::PointerAddressEqual | ImplementationHook::PointerAddressLess => {
            let comparison = if hook == ImplementationHook::PointerAddressEqual {
                PointerAddressComparison::Equal
            } else {
                PointerAddressComparison::Less
            };

            CheckedMemoryOperationKind::CompareAddress { pointee: one()?, comparison }
        }
        ImplementationHook::CatastrophicAbort => {
            no_types()?;

            CheckedMemoryOperationKind::CatastrophicAbort
        }
        ImplementationHook::DebuggerTrap => {
            no_types()?;

            CheckedMemoryOperationKind::DebuggerTrap
        }
        ImplementationHook::UnreachableTermination => {
            no_types()?;

            CheckedMemoryOperationKind::UnreachableTermination
        }
        ImplementationHook::SpinLoopHint => {
            no_types()?;

            CheckedMemoryOperationKind::SpinLoopHint
        }
        _ => return Ok(None),
    };

    Ok(Some(kind))
}

/// Checks the literal contract of one target-control call and reports the rule it breaks.
#[expect(
    clippy::too_many_arguments,
    reason = "the contract check joins the call, its typed inputs and the unit's checked tables"
)]
pub(crate) fn check_contract<C>(
    request: CheckerUnitView<'_, C>,
    hook: ImplementationHook,
    call: BoundExpressionId,
    types: &[TypeId],
    arguments: &[BoundExpressionId],
    literals: &CheckedLiteralValues,
    selections: &CheckedSemanticSelections,
    diagnostics: &mut DiagnosticBag,
) -> Result<TargetControlCheck, CheckerQueryError<C::UpstreamError>>
where
    C: CheckerRequestContext + CheckerSemanticQueryProvider<bray_symbols::CallableSignatureQuery> + ?Sized,
{
    let checked = match hook {
        ImplementationHook::TargetFeatureEnabled => {
            let ([], [feature]) = (types, arguments) else {
                panic!("feature_enabled takes one feature argument and no type arguments, got {types:?} {arguments:?}");
            };

            LiteralText::new(request, literals, *feature, Parameter::Feature)
                .map(|feature| CheckedMemoryOperationKind::TargetFeatureEnabled { feature: feature.value() })
        }
        ImplementationHook::CompilerFence | ImplementationHook::HardwareFence => {
            let ([], [order]) = (types, arguments) else {
                panic!("fences take one order argument and no type arguments, got {types:?} {arguments:?}");
            };

            fence_order(request, selections, *order)?.map(|order| CheckedMemoryOperationKind::Fence {
                compiler_only: hook == ImplementationHook::CompilerFence,
                order,
            })
        }
        ImplementationHook::InlineAssembly
        | ImplementationHook::DivergingInlineAssembly
        | ImplementationHook::BranchingInlineAssembly => {
            super::assembly::checked_assembly(request, hook, call, types, arguments, literals)?
        }
        _ => return Ok(TargetControlCheck::NotApplicable),
    };

    Ok(match checked {
        Ok(kind) => TargetControlCheck::Valid(kind),
        Err(rejection) => {
            report(request, hook, call, rejection, diagnostics);

            TargetControlCheck::Invalid
        }
    })
}

fn report<C>(
    request: CheckerUnitView<'_, C>,
    hook: ImplementationHook,
    call: BoundExpressionId,
    rejection: Rejection,
    diagnostics: &mut DiagnosticBag,
) where
    C: CheckerRequestContext + ?Sized,
{
    let target = DiagnosticName::of(request.selected_target().identity());

    let diagnostic = match rejection {
        Rejection::InlineAssemblyUnavailable => {
            let operation = crate::memory_diagnostics::diagnostic_memory_operation(hook)
                .unwrap_or_else(|| panic!("inline assembly hook {hook:?} must name a memory operation"));

            crate::memory_diagnostics::add_target_memory_operation_unavailable(
                expression_span(request, call),
                request.selected_target().identity(),
                operation,
                diagnostics,
            );

            return;
        }
        Rejection::Problem(span, problem) => Diagnostic::new(
            diagnostic_id(diagnostics.len()),
            DiagnosticKind::CheckingInvalidTargetControlContract,
            SeverityKind::Error,
        )
        .with_primary_span(span)
        .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::TargetControlContractBreak, span))
        .with_arg(DiagnosticArg::target_control_problem(problem)),
        Rejection::Unsupported(span, requirement) => Diagnostic::new(
            diagnostic_id(diagnostics.len()),
            DiagnosticKind::CheckingTargetControlUnsupported,
            SeverityKind::Error,
        )
        .with_primary_span(span)
        .with_label(DiagnosticLabel::primary(
            DiagnosticLabelKind::UnsupportedTargetRequirement,
            span,
        ))
        .with_arg(DiagnosticArg::target_triple(target))
        .with_arg(DiagnosticArg::target_control_requirement(requirement)),
    };

    diagnostics.add(diagnostic);
}

/// One string literal argument of a target-control call, with its decoded text and its source.
pub(super) struct LiteralText<'request> {
    value: ConstantValueId,
    text: String,
    source: CheckerSource<'request>,
}

impl<'request> LiteralText<'request> {
    /// Reads a string argument, which the call contract requires to be a literal.
    pub(super) fn new<C>(
        request: CheckerUnitView<'request, C>,
        literals: &CheckedLiteralValues,
        expression: BoundExpressionId,
        parameter: Parameter,
    ) -> Result<Self, Rejection>
    where
        C: CheckerRequestContext + ?Sized,
    {
        let value = literal_value(request, literals, expression, parameter)?;
        let source = expression_source(request, expression);

        let ConstantValueKind::String(text) = request.semantic_values().constant_value_data(value).kind() else {
            panic!("string literal argument {expression:?} must hold a string constant");
        };

        Ok(Self { value, text: text.to_string(), source })
    }

    pub(super) const fn value(&self) -> ConstantValueId {
        self.value
    }

    pub(super) fn text(&self) -> &str {
        &self.text
    }

    /// Returns the whole literal.
    pub(super) const fn source(&self) -> CheckerSource<'request> {
        self.source
    }

    /// Returns the source that spells the decoded bytes `start..start + length`.
    pub(super) fn part(&self, (start, length): (usize, usize)) -> CheckerSource<'request> {
        let (start, length) = crate::constant::string_literal_source_range(self.source.text(), (start, length));

        self.source.part(start, length)
    }
}

/// Reads an integer argument, which the call contract requires to be a literal.
pub(super) fn literal_integer<C>(
    request: CheckerUnitView<'_, C>,
    literals: &CheckedLiteralValues,
    expression: BoundExpressionId,
    parameter: Parameter,
) -> Result<(ConstantValueId, u64), Rejection>
where
    C: CheckerRequestContext + ?Sized,
{
    let value = literal_value(request, literals, expression, parameter)?;

    let ConstantValueKind::Integer(integer) = request.semantic_values().constant_value_data(value).kind() else {
        panic!("integer literal argument {expression:?} must hold an integer constant");
    };

    let integer = integer
        .to_u64()
        .unwrap_or_else(|| panic!("the u32 literal argument {expression:?} must fit in u64"));

    Ok((value, integer))
}

fn literal_value<C>(
    request: CheckerUnitView<'_, C>,
    literals: &CheckedLiteralValues,
    expression: BoundExpressionId,
    parameter: Parameter,
) -> Result<ConstantValueId, Rejection>
where
    C: CheckerRequestContext + ?Sized,
{
    literals
        .expression(expression)
        .ok_or_else(|| Rejection::Problem(expression_span(request, expression), Problem::NotLiteral { parameter }))
}

/// Returns the source of one bound expression.
pub(super) fn expression_source<'request, C>(
    request: CheckerUnitView<'request, C>,
    expression: BoundExpressionId,
) -> CheckerSource<'request>
where
    C: CheckerRequestContext + ?Sized,
{
    let Some(bound) = request.view().expression(expression) else {
        panic!("expression {expression:?} must belong to the checked unit");
    };

    request.source(bound.origin().source_anchor())
}

/// Reads a fence order, which must be a variant of `MemoryOrder` written in place.
fn fence_order<C>(
    request: CheckerUnitView<'_, C>,
    selections: &CheckedSemanticSelections,
    expression: BoundExpressionId,
) -> Checked<MemoryOrder, C::UpstreamError>
where
    C: CheckerRequestContext + ?Sized,
{
    let span = expression_span(request, expression);

    let Some(SemanticSelection::Operation(SelectedOperation::Construction(construction))) =
        selections.expression(expression)
    else {
        return Ok(Err(Rejection::Problem(
            span,
            Problem::NotLiteral { parameter: Parameter::Order },
        )));
    };

    let ConstructionTarget::UnionVariant(variant) = construction.target() else {
        return Ok(Err(Rejection::Problem(
            span,
            Problem::NotLiteral { parameter: Parameter::Order },
        )));
    };

    assert!(
        construction.inputs().is_empty(),
        "a MemoryOrder variant construction {expression:?} takes no inputs"
    );

    let name = request
        .member_name(variant.into())?
        .unwrap_or_else(|| panic!("MemoryOrder variant {variant:?} must have a name"));

    let order = match name.as_str() {
        "Relaxed" => return Ok(Err(Rejection::Problem(span, Problem::RelaxedFence))),
        "Acquire" => MemoryOrder::Acquire,
        "Release" => MemoryOrder::Release,
        "AcquireRelease" => MemoryOrder::AcquireRelease,
        "SequentiallyConsistent" => MemoryOrder::SequentiallyConsistent,
        other => panic!("MemoryOrder has no variant {other:?}"),
    };

    Ok(Ok(order))
}
