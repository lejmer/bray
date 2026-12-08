use bray_bound_tree::{
    BoundExpressionId, CheckedLiteralValues, CheckedMemoryOperationKind, InlineAssemblyContract,
    InlineAssemblyContractError, MAX_INLINE_ASSEMBLY_OPERANDS,
};
use bray_compiler_known::ImplementationHook;
use bray_diagnostics::DiagnosticBag;
use bray_diagnostics::{
    DiagnosticTargetControlParameter as Parameter, DiagnosticTargetControlProblem as Problem,
    DiagnosticTargetControlRequirement as Requirement,
};
use bray_symbols::{CallableSignatureQuery, ConstantValueId, TypeId};
use bray_target::{InlineAssemblyOptions, TargetControlSupport};

use super::contract::{ClobberRejection, check_clobber, feature_name_valid};
use super::operand::{AssemblyGroups, checked_operands};
use super::operation::{Checked, LiteralText, Rejection, literal_integer};
use crate::diagnostic::expression_span;
use crate::{CheckerRequestContext, CheckerSemanticQueryProvider, CheckerUnitView};

/// The longest constraint list whose operand ranges fit their 16-bit encoding.
const MAX_CONSTRAINT_LIST_BYTES: usize = u16::MAX as usize;

/// The literal arguments of one assembly call after their own rules are checked.
struct AssemblyLiterals<'request> {
    template: LiteralText<'request>,
    constraints: LiteralText<'request>,
    constraint_ranges: Vec<(usize, usize)>,
    clobbers: ConstantValueId,
    features: ConstantValueId,
    options: ConstantValueId,
}

pub(super) fn checked_assembly<C>(
    request: CheckerUnitView<'_, C>,
    hook: ImplementationHook,
    call: BoundExpressionId,
    types: &[TypeId],
    arguments: &[BoundExpressionId],
    literals: &CheckedLiteralValues,
    diagnostics: &mut DiagnosticBag,
) -> Checked<CheckedMemoryOperationKind, C::UpstreamError>
where
    C: CheckerRequestContext + CheckerSemanticQueryProvider<CallableSignatureQuery> + ?Sized,
{
    let (inputs, output, labels) = match (hook, types) {
        (ImplementationHook::InlineAssembly, [inputs, output]) => (*inputs, Some(*output), None),
        (ImplementationHook::DivergingInlineAssembly, [inputs]) => (*inputs, None, None),
        (ImplementationHook::BranchingInlineAssembly, [inputs, output, labels]) => {
            (*inputs, Some(*output), Some(*labels))
        }
        _ => panic!("assembly hook {hook:?} does not take the type arguments {types:?}"),
    };

    let (literal_arguments, inputs_expression, labels_expression) = match (arguments, labels) {
        ([literal_arguments @ .., inputs], None) => (literal_arguments, *inputs, None),
        ([literal_arguments @ .., inputs, labels], Some(_)) => (literal_arguments, *inputs, Some(*labels)),
        _ => panic!("assembly hook {hook:?} does not take the arguments {arguments:?}"),
    };

    let control = TargetControlSupport::for_profile(request.selected_target());

    if !control.inline_assembly() {
        return Ok(Err(Rejection::InlineAssemblyUnavailable));
    }

    let assembly = match assembly_literals(
        request,
        literals,
        control,
        hook == ImplementationHook::DivergingInlineAssembly,
        literal_arguments,
    ) {
        Ok(assembly) => assembly,
        Err(rejection) => return Ok(Err(rejection)),
    };

    let groups = AssemblyGroups {
        call,
        inputs: (inputs, inputs_expression),
        outputs: output,
        labels: labels.zip(labels_expression),
    };

    let (operands, operand_count) = match checked_operands(
        request,
        literals,
        control,
        &assembly.constraints,
        &assembly.constraint_ranges,
        groups,
        diagnostics,
    )? {
        Ok(operands) => operands,
        Err(rejection) => return Ok(Err(rejection)),
    };

    let contract = InlineAssemblyContract::try_new(
        assembly.template.value(),
        assembly.constraints.value(),
        assembly.clobbers,
        assembly.features,
        assembly.options,
        operands,
        operand_count,
        assembly.template.text(),
        assembly.constraints.text(),
    )
    .map_err(|error| contract_rejection(error, &assembly));

    Ok(contract.map(|contract| CheckedMemoryOperationKind::InlineAssembly {
        inputs,
        output,
        labels,
        contract: contract.into(),
    }))
}

fn assembly_literals<'request, C>(
    request: CheckerUnitView<'request, C>,
    literals: &CheckedLiteralValues,
    control: TargetControlSupport,
    diverging: bool,
    arguments: &[BoundExpressionId],
) -> Result<AssemblyLiterals<'request>, Rejection>
where
    C: CheckerRequestContext + ?Sized,
{
    let [template, constraints, clobbers, features, options] = arguments else {
        panic!("assembly takes five literal arguments before its operands, got {arguments:?}");
    };

    let template = LiteralText::new(request, literals, *template, Parameter::Template)?;
    let constraints = LiteralText::new(request, literals, *constraints, Parameter::Constraints)?;
    let clobbers = LiteralText::new(request, literals, *clobbers, Parameter::Clobbers)?;
    let features = LiteralText::new(request, literals, *features, Parameter::Features)?;
    let options_span = expression_span(request, *options);

    let (options, bits) = literal_integer(request, literals, *options, Parameter::Options)?;

    let option_set = InlineAssemblyOptions::try_new(bits).map_err(|unknown| {
        Rejection::Problem(options_span, Problem::UnknownOptionBits { bits: unknown.unknown_bits() })
    })?;

    if option_set.may_unwind() {
        return Err(Rejection::Problem(options_span, Problem::UnwindOption));
    }

    if diverging && option_set.pure() {
        return Err(Rejection::Problem(options_span, Problem::PureDivergingAssembly));
    }

    if option_set.intel_dialect() && !control.intel_assembly_dialect() {
        return Err(Rejection::Unsupported(options_span, Requirement::IntelDialect));
    }

    let constraint_ranges = constraint_ranges(&constraints)?;

    check_clobbers(control, &clobbers, option_set)?;
    check_features(control, &features)?;

    Ok(AssemblyLiterals {
        template,
        constraints,
        constraint_ranges,
        clobbers: clobbers.value(),
        features: features.value(),
        options,
    })
}

fn constraint_ranges(constraints: &LiteralText<'_>) -> Result<Vec<(usize, usize)>, Rejection> {
    let whole = constraints.source().span();
    let length = constraints.text().len();

    if length > MAX_CONSTRAINT_LIST_BYTES {
        return Err(Rejection::Problem(
            whole,
            Problem::ConstraintListTooLong {
                length: length as u64,
                maximum: MAX_CONSTRAINT_LIST_BYTES as u64,
            },
        ));
    }

    let ranges = list_ranges(constraints, Parameter::Constraints)?;

    if ranges.len() > MAX_INLINE_ASSEMBLY_OPERANDS {
        return Err(Rejection::Problem(
            whole,
            Problem::TooManyOperands {
                count: ranges.len() as u64,
                maximum: MAX_INLINE_ASSEMBLY_OPERANDS as u64,
            },
        ));
    }

    Ok(ranges)
}

fn check_clobbers(
    control: TargetControlSupport,
    clobbers: &LiteralText<'_>,
    options: InlineAssemblyOptions,
) -> Result<(), Rejection> {
    for (start, length) in list_ranges(clobbers, Parameter::Clobbers)? {
        let source = clobbers.part((start, length));

        let rejection = match check_clobber(control, &clobbers.text()[start..start + length], options) {
            Ok(()) => continue,
            Err(ClobberRejection::PureMemory) => {
                Rejection::Problem(source.span(), Problem::PureMemoryClobber { clobber: source.snippet() })
            }
            Err(ClobberRejection::EmptyAbi) => {
                Rejection::Problem(source.span(), Problem::EmptyClobberAbi { clobber: source.snippet() })
            }
            Err(ClobberRejection::Abi) => {
                let prefix = "abi:".len();
                let abi = clobbers.part((start + prefix, length - prefix));

                Rejection::Unsupported(abi.span(), Requirement::ClobberAbi { abi: abi.snippet() })
            }
            Err(ClobberRejection::Unknown) => {
                Rejection::Unsupported(source.span(), Requirement::Clobber { clobber: source.snippet() })
            }
        };

        return Err(rejection);
    }

    Ok(())
}

fn check_features(control: TargetControlSupport, features: &LiteralText<'_>) -> Result<(), Rejection> {
    for (start, length) in list_ranges(features, Parameter::Features)? {
        let feature = &features.text()[start..start + length];
        let source = features.part((start, length));

        if !feature_name_valid(feature) {
            return Err(Rejection::Problem(
                source.span(),
                Problem::FeatureNameCharacter { feature: source.snippet() },
            ));
        }

        if !control.supports_feature(feature) {
            return Err(Rejection::Unsupported(
                source.span(),
                Requirement::Feature { feature: source.snippet() },
            ));
        }
    }

    Ok(())
}

fn list_ranges(list: &LiteralText<'_>, parameter: Parameter) -> Result<Vec<(usize, usize)>, Rejection> {
    InlineAssemblyContract::list_ranges(list.text()).map_err(|entry| {
        Rejection::Problem(
            list.part((entry.offset(), 0)).span(),
            Problem::EmptyListEntry { list: parameter },
        )
    })
}

/// Names the source rule behind a structural contract error.
///
/// The checker builds every operand descriptor from the constraint list it has checked, so only the template and
/// the operand order come from source unchecked. The other errors are compiler bugs.
fn contract_rejection(error: InlineAssemblyContractError, assembly: &AssemblyLiterals<'_>) -> Rejection {
    let template = |placeholder| assembly.template.part(placeholder);

    match error {
        InlineAssemblyContractError::TemplateNul { offset } => {
            Rejection::Problem(template((offset, 1)).span(), Problem::TemplateNul)
        }
        InlineAssemblyContractError::TemplatePlaceholderNumber { placeholder } => {
            let source = template(placeholder);

            Rejection::Problem(
                source.span(),
                Problem::TemplatePlaceholderNumber { placeholder: source.snippet() },
            )
        }
        InlineAssemblyContractError::TemplatePlaceholderUnclosed { placeholder } => {
            let source = template(placeholder);

            Rejection::Problem(
                source.span(),
                Problem::TemplatePlaceholderUnclosed { placeholder: source.snippet() },
            )
        }
        InlineAssemblyContractError::TemplateOperand { placeholder, count } => {
            let source = template(placeholder);

            Rejection::Problem(
                source.span(),
                Problem::TemplateOperand { placeholder: source.snippet(), count: count as u64 },
            )
        }
        InlineAssemblyContractError::OutputAfterNonOutput { operand } => {
            let source = assembly.constraints.part(assembly.constraint_ranges[operand]);

            Rejection::Problem(source.span(), Problem::OutputAfterNonOutput { constraint: source.snippet() })
        }
        // `checked_operands` fills exactly one slot per range of the constraint list, gives each the range it was
        // parsed from with the parsed kind, sets the parts that kind requires and numbers each sequence densely.
        // `constraint_ranges` rejected empty entries, more than the maximum operands and lists too long for 16-bit
        // ranges.
        InlineAssemblyContractError::OperandSlots
        | InlineAssemblyContractError::ConstraintEmpty { .. }
        | InlineAssemblyContractError::ConstraintCount { .. }
        | InlineAssemblyContractError::ConstraintLength { .. }
        | InlineAssemblyContractError::OperandPartMissing { .. }
        | InlineAssemblyContractError::OperandPartUnexpected { .. }
        | InlineAssemblyContractError::ConstraintSpan { .. }
        | InlineAssemblyContractError::ConstraintUnknown { .. }
        | InlineAssemblyContractError::ConstraintKind { .. }
        | InlineAssemblyContractError::DuplicateOrdinal { .. }
        | InlineAssemblyContractError::OrdinalRange { .. } => {
            panic!("checked inline assembly descriptors break their structural contract: {error:?}")
        }
    }
}
