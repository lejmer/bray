use std::collections::BTreeMap;

use bray_bound_tree::{
    BoundExpressionId, CheckedLiteralValues, CheckedMemoryOperationKind, CheckedMemoryOperations,
    CheckedSemanticSelections, ConstructionTarget, MemoryOrder, MemoryReadKind, PointerAddressComparison,
    SelectedOperation, SemanticSelection, VolatileAddressSpace,
};
use bray_compiler_known::ImplementationHook;
use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticBag, DiagnosticKind, DiagnosticLabel, DiagnosticLabelKind, DiagnosticName,
    DiagnosticNote, DiagnosticNoteKind, DiagnosticTargetControlParameter as Parameter,
    DiagnosticTargetControlProblem as Problem, DiagnosticTargetControlRequirement as Requirement, SeverityKind,
};
use bray_source::SourceSpan;
use bray_symbols::{ConstantValueId, ConstantValueKind, TypeId};
use bray_target::TargetCpu;

use crate::diagnostic::expression_span;
use crate::{
    CheckerOutcome, CheckerQueryError, CheckerRequestContext, CheckerSemanticQueryProvider, CheckerSource,
    CheckerUnitView,
};

pub(crate) enum TargetControlCheck {
    NotApplicable,
    /// The call breaks a rule, and a diagnostic names it.
    Invalid,
    /// An earlier pass rejected a value the call needs, so the call is left unchecked.
    Recovered,
    Valid(CheckedMemoryOperationKind),
}

/// One rule that a target-control call in source breaks, with the most specific source that shows it.
pub(super) enum Rejection {
    Problem(SourceSpan, Problem),
    /// The selected CPU lacks a requirement. The last field is the oldest CPU of the target that has it.
    Unsupported(SourceSpan, Requirement, Option<TargetCpu>),
    /// The selected target has no inline assembly.
    InlineAssemblyUnavailable,
    /// An earlier pass rejected a value the call needs and reported why, so the call is not checked further.
    Recovered,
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
        ImplementationHook::SingleThreadFence | ImplementationHook::HardwareFence => {
            let ([], [order]) = (types, arguments) else {
                panic!("fences take one order argument and no type arguments, got {types:?} {arguments:?}");
            };

            fence_order(request, selections, *order)?.map(|order| CheckedMemoryOperationKind::Fence {
                compiler_only: hook == ImplementationHook::SingleThreadFence,
                order,
            })
        }
        ImplementationHook::InlineAssembly
        | ImplementationHook::DivergingInlineAssembly
        | ImplementationHook::BranchingInlineAssembly => {
            super::assembly::checked_assembly(request, hook, call, types, arguments, literals, selections)
        }
        _ => return Ok(TargetControlCheck::NotApplicable),
    };

    Ok(match checked {
        Ok(kind) => TargetControlCheck::Valid(kind),
        Err(Rejection::Recovered) => TargetControlCheck::Recovered,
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
        Rejection::Recovered => unreachable!("a recovered call reports nothing"),
        Rejection::InlineAssemblyUnavailable => {
            let operation = crate::memory::diagnostics::diagnostic_memory_operation(hook)
                .unwrap_or_else(|| panic!("inline assembly hook {hook:?} must name a memory operation"));

            crate::memory::diagnostics::add_target_memory_operation_unavailable(
                expression_span(request, call),
                request.selected_target().identity(),
                operation,
                diagnostics,
            );

            return;
        }
        Rejection::Problem(span, problem) => {
            Diagnostic::new(DiagnosticKind::CheckingInvalidTargetControlContract, SeverityKind::Error)
                .with_primary_span(span)
                .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::TargetControlContractBreak, span))
                .with_arg(DiagnosticArg::target_control_problem(problem))
        }
        Rejection::Unsupported(span, requirement, cpu) => {
            let diagnostic = Diagnostic::new(DiagnosticKind::CheckingTargetControlUnsupported, SeverityKind::Error)
                .with_primary_span(span)
                .with_label(DiagnosticLabel::primary(
                    DiagnosticLabelKind::UnsupportedTargetRequirement,
                    span,
                ))
                .with_arg(DiagnosticArg::target_triple(target))
                .with_arg(DiagnosticArg::target_control_requirement(requirement));

            match cpu {
                Some(cpu) => diagnostic.with_note(
                    DiagnosticNote::new(DiagnosticNoteKind::SelectNewerCpu)
                        .with_arg(DiagnosticArg::referenced_name(DiagnosticName::of(&cpu))),
                ),
                None => diagnostic,
            }
        }
    };

    diagnostics.add(diagnostic);
}

/// One string literal argument of a target-control call, with its decoded text and its source.
pub(super) struct LiteralText<'request> {
    value: ConstantValueId,
    text: String,
    source: CheckerSource<'request>,
    map: crate::constant::StringLiteralSourceMap,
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

        // The literal pass reports a literal it cannot read as a string, and the argument check reports a literal of
        // another type.
        let ConstantValueKind::String(text) = request.semantic_values().constant_value_data(value).kind() else {
            return Err(Rejection::Recovered);
        };

        let source = expression_source(request, expression);

        Ok(Self {
            value,
            text: text.to_string(),
            map: crate::constant::StringLiteralSourceMap::new(source.text()),
            source,
        })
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
    pub(super) fn part(&self, decoded: (usize, usize)) -> CheckerSource<'request> {
        let (start, length) = self.map.range(decoded);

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

    // The literal pass reports an integer that does not fit its `u32` parameter, and the argument check reports a
    // literal of another type.
    match request.semantic_values().constant_value_data(value).kind() {
        ConstantValueKind::Integer(integer) => {
            integer.to_u64().map(|integer| (value, integer)).ok_or(Rejection::Recovered)
        }
        _ => Err(Rejection::Recovered),
    }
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
        return Ok(Err(Rejection::Problem(span, Problem::FenceOrderNotWrittenInPlace)));
    };

    // The argument check against `MemoryOrder`, whose variants carry no payload, reports any construction other
    // than a payload-free `MemoryOrder` variant.
    let ConstructionTarget::UnionVariant(variant) = construction.target() else {
        return Ok(Err(Rejection::Recovered));
    };

    if !construction.inputs().is_empty() {
        return Ok(Err(Rejection::Recovered));
    }

    let Some(name) = request.member_name(variant.into())? else {
        return Ok(Err(Rejection::Recovered));
    };

    let order = match name.as_str() {
        "Relaxed" => return Ok(Err(Rejection::Problem(span, Problem::RelaxedFence))),
        "Acquire" => MemoryOrder::Acquire,
        "Release" => MemoryOrder::Release,
        "AcquireRelease" => MemoryOrder::AcquireRelease,
        "SequentiallyConsistent" => MemoryOrder::SequentiallyConsistent,
        _ => return Ok(Err(Rejection::Recovered)),
    };

    Ok(Ok(order))
}
