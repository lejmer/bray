use std::collections::BTreeSet;

use bray_bound_tree::CheckedTemplateNodeId;

use crate::semantic::codec::broken_template_rule;
use crate::semantic::model::{
    InterfaceCheckedTemplate, InterfaceCheckedTemplateNode, InterfaceCheckedTemplateOperation, InterfaceSemantics,
    InterfaceType,
};
use crate::{InterfaceValidationError, InterfaceValidationField as Field};
use bray_diagnostics::DiagnosticInterfaceSemanticSubject as Subject;
use bray_diagnostics::DiagnosticInterfaceTemplateRule as Rule;

use super::super::checked_index;

pub(super) fn validate_operation_type(
    semantics: &InterfaceSemantics,
    template: &InterfaceCheckedTemplate,
    node: &InterfaceCheckedTemplateNode,
    node_index: usize,
) -> Result<(), InterfaceValidationError> {
    let valid = match node.operation() {
        InterfaceCheckedTemplateOperation::Unreachable => true,
        InterfaceCheckedTemplateOperation::LoopValue { initial } => node_type(template, *initial) == Some(node.ty()),
        InterfaceCheckedTemplateOperation::Loop {
            start,
            bindings,
            condition,
            body,
            next,
            completed,
            outputs,
        } => {
            start.raw() < u32::try_from(node_index).expect("validated node fits ID")
                && bindings.len() == next.len()
                && bindings.len() == outputs.len()
                && bindings.iter().copied().collect::<BTreeSet<_>>().len() == bindings.len()
                && node_type(template, *completed) == Some(node.ty())
                && representation_type(
                    semantics,
                    node_type(template, *condition),
                    bray_compiler_known::RepresentationRole::ScalarBool,
                )
                && (!matches!(body, bray_bound_tree::CheckedTemplateLoopBody::Return(_))
                    || (node_type(template, body.node()) == Some(node.ty())
                        && matches!(type_at(semantics, node.ty()), Some(InterfaceType::Nullable(_)))))
                && bindings
                    .iter()
                    .zip(next.iter())
                    .zip(outputs.iter())
                    .all(|((binding, next), output)| {
                        binding.raw() >= start.raw()
                            && matches!(
                                template.nodes()[usize::try_from(binding.raw()).expect("validated binder fits host")]
                                    .operation(),
                                InterfaceCheckedTemplateOperation::LoopValue { .. }
                            )
                            && node_type(template, *binding) == node_type(template, *next)
                            && node_type(template, *binding) == node_type(template, *output)
                    })
        }
        InterfaceCheckedTemplateOperation::StateAfter { operation, ordinal } => {
            template
                .nodes()
                .get(usize::try_from(operation.raw()).expect("validated operation fits host"))
                .and_then(|operation| operation.operation().state_output_nodes(*ordinal))
                .and_then(|(left, right)| left.or(right))
                .and_then(|value| node_type(template, value))
                == Some(node.ty())
        }
        InterfaceCheckedTemplateOperation::Update { subject, base, component, value } => {
            node_type(template, *subject) == Some(node.ty())
                && node_type(template, *base) == Some(node.ty())
                && node_type(template, *component) == node_type(template, *value)
                && InterfaceCheckedTemplateOperation::is_inline_component(*base, *component, |id| {
                    let node = template.nodes().get(usize::try_from(id.raw()).ok()?)?;
                    let operation = node.operation();
                    let parent = operation.inline_projection_subject()?;

                    if matches!(
                        type_at(semantics, node_type(template, parent)?),
                        Some(InterfaceType::Borrow { .. } | InterfaceType::Slice(_))
                    ) {
                        return None;
                    }

                    Some(operation)
                })
        }
        InterfaceCheckedTemplateOperation::Snapshot { value }
        | InterfaceCheckedTemplateOperation::Sequence { value, .. } => node_type(template, *value) == Some(node.ty()),
        InterfaceCheckedTemplateOperation::Input(input) => {
            let input_index = checked_index(Field::TemplateInput, input.raw(), template.inputs().len())?;

            template.inputs()[input_index].ty() == node.ty()
        }
        InterfaceCheckedTemplateOperation::Unary { operand, .. }
        | InterfaceCheckedTemplateOperation::MachineUnary { operand, .. } => {
            node_type(template, *operand) == Some(node.ty())
        }
        InterfaceCheckedTemplateOperation::Binary { .. }
        | InterfaceCheckedTemplateOperation::MachineBinary { .. }
        | InterfaceCheckedTemplateOperation::VariantTest { .. } => true,
        InterfaceCheckedTemplateOperation::Borrow { kind, operand } => {
            borrow_fits(semantics, template, node, *kind, *operand)?
        }
        InterfaceCheckedTemplateOperation::Convert { target, .. } => *target == node.ty(),
        InterfaceCheckedTemplateOperation::Tuple(elements) => {
            let types = tuple_elements(semantics, node.ty());

            types.is_some_and(|types| {
                elements.len() == types.len()
                    && elements
                        .iter()
                        .zip(types.iter())
                        .all(|(element, ty)| node_type(template, *element) == Some(*ty))
            })
        }
        InterfaceCheckedTemplateOperation::ArrayElement { subject } => {
            matches!(node_type(template, *subject).and_then(|ty| unborrowed_type(semantics, ty)),
                Some(InterfaceType::Array { element, .. }) if *element == node.ty())
        }
        InterfaceCheckedTemplateOperation::ArrayTransform { subject, element, value } => {
            let source = node_type(template, *subject).and_then(|ty| unborrowed_type(semantics, ty));

            let target = type_at(semantics, node.ty());

            let binding =
                &template.nodes()[usize::try_from(element.raw()).expect("validated transform element fits host")];

            matches!((source, target),
                (Some(InterfaceType::Array { length: source, .. }),
                 Some(InterfaceType::Array { element: target, length }))
                    if source == length && node_type(template, *value) == Some(*target))
                && matches!(binding.operation(), InterfaceCheckedTemplateOperation::ArrayElement { subject: input }
                    if input == subject)
                && element.raw() <= value.raw()
        }
        InterfaceCheckedTemplateOperation::RepeatedArray { value } => {
            matches!(type_at(semantics, node.ty()),
                Some(InterfaceType::Array { element, .. })
                    if node_type(template, *value) == Some(*element))
        }
        InterfaceCheckedTemplateOperation::Array(elements) => {
            let Some(InterfaceType::Array { element, .. }) = type_at(semantics, node.ty()) else {
                return Err(broken_template_rule(
                    Rule::ArrayTypeNotArray,
                    Some(Subject::Type(node.ty().raw())),
                ));
            };

            elements.iter().all(|node| node_type(template, *node) == Some(*element))
        }
        InterfaceCheckedTemplateOperation::Construct { .. } => {
            matches!(type_at(semantics, node.ty()), Some(InterfaceType::Named { .. }))
        }
        InterfaceCheckedTemplateOperation::Index { subject, call: None, .. } => {
            indexed_element_type(semantics, template, *subject) == Some(node.ty())
        }
        InterfaceCheckedTemplateOperation::Slice { subject, call: None, .. } => {
            matches!(type_at(semantics, node.ty()), Some(InterfaceType::Slice(element))
                if indexed_element_type(semantics, template, *subject) == Some(*element))
        }
        InterfaceCheckedTemplateOperation::Conditional { condition, when_true, when_false, state_outputs } => {
            representation_type(
                semantics,
                node_type(template, *condition),
                bray_compiler_known::RepresentationRole::ScalarBool,
            ) && node_type(template, *when_true) == Some(node.ty())
                && node_type(template, *when_false) == Some(node.ty())
                && state_outputs.iter().all(|(left, right)| {
                    let Some(source) = left.or(*right) else {
                        return false;
                    };

                    let expected = node_type(template, source);

                    expected.is_some()
                        && [*left, *right]
                            .into_iter()
                            .flatten()
                            .all(|source| node_type(template, source) == expected)
                })
        }
        InterfaceCheckedTemplateOperation::PostconditionCheck { value, condition, .. } => {
            representation_type(
                semantics,
                node_type(template, *condition),
                bray_compiler_known::RepresentationRole::ScalarBool,
            ) && node_type(template, *value) == Some(node.ty())
        }
        InterfaceCheckedTemplateOperation::ShortCircuit { left, right, .. } => {
            representation_type(semantics, Some(node.ty()), bray_compiler_known::RepresentationRole::ScalarBool)
                && node_type(template, *left) == Some(node.ty())
                && node_type(template, *right) == Some(node.ty())
        }
        InterfaceCheckedTemplateOperation::NullableValue { subject } => {
            matches!(node_type(template, *subject).and_then(|ty| unborrowed_type(semantics, ty)),
                Some(InterfaceType::Nullable(value)) if *value == node.ty())
        }
        InterfaceCheckedTemplateOperation::TupleElement { subject, index } => {
            let mut subject_type = node_type(template, *subject);

            let mut matches_element = false;

            for _ in 0..=semantics.types.len() {
                match subject_type.and_then(|ty| unborrowed_type(semantics, ty)) {
                    Some(InterfaceType::OwnedIndirection { target, .. }) => {
                        subject_type = Some(*target);
                    }
                    _ => {
                        matches_element =
                            subject_type
                                .and_then(|ty| tuple_elements(semantics, ty))
                                .is_some_and(|elements| {
                                    index.to_index().and_then(|index| elements.get(index)) == Some(&node.ty())
                                });

                        break;
                    }
                }
            }

            matches_element
        }
        InterfaceCheckedTemplateOperation::Temporary(temporary) => {
            let index = checked_index(Field::TemplateTemporary, temporary.raw(), template.temporaries().len())?;

            template.temporaries()[index].ty() == node.ty()
        }
        InterfaceCheckedTemplateOperation::Index { call: Some(_), .. }
        | InterfaceCheckedTemplateOperation::Slice { call: Some(_), .. }
        | InterfaceCheckedTemplateOperation::Constant { .. }
        | InterfaceCheckedTemplateOperation::Declaration { .. }
        | InterfaceCheckedTemplateOperation::Call { .. }
        | InterfaceCheckedTemplateOperation::Project { .. } => true,
    };

    if !valid {
        return Err(broken_template_rule(operation_type_rule(node.operation()), None));
    }

    Ok(())
}

/// Checks that a borrow node has the borrow kind of its type and that its operand reaches the borrowed target.
fn borrow_fits(
    semantics: &InterfaceSemantics,
    template: &InterfaceCheckedTemplate,
    node: &InterfaceCheckedTemplateNode,
    kind: bray_symbols::BorrowKind,
    operand: CheckedTemplateNodeId,
) -> Result<bool, InterfaceValidationError> {
    let Some(InterfaceType::Borrow { kind: ty_kind, target }) = type_at(semantics, node.ty()) else {
        return Err(broken_template_rule(
            Rule::BorrowTypeNotBorrow,
            Some(Subject::Type(node.ty().raw())),
        ));
    };

    let mut operand_type = node_type(template, operand);
    let mut reaches_target = false;

    for _ in 0..=semantics.types.len() {
        if operand_type == Some(*target) {
            reaches_target = true;
            break;
        }

        match operand_type.and_then(|ty| type_at(semantics, ty)) {
            Some(InterfaceType::Borrow { kind: source_kind, target: source_target })
                if kind == bray_symbols::BorrowKind::Shared || *source_kind == bray_symbols::BorrowKind::Mutable =>
            {
                operand_type = Some(*source_target);
            }
            _ => break,
        }
    }

    Ok(*ty_kind == kind && reaches_target)
}

/// Names the rule that a node breaks when its operation does not fit its type.
fn operation_type_rule(operation: &InterfaceCheckedTemplateOperation) -> Rule {
    match operation {
        InterfaceCheckedTemplateOperation::LoopValue { .. } => Rule::LoopValueType,
        InterfaceCheckedTemplateOperation::Loop { .. } => Rule::LoopShape,
        InterfaceCheckedTemplateOperation::StateAfter { .. } => Rule::StateAfterType,
        InterfaceCheckedTemplateOperation::Update { .. } => Rule::UpdateShape,
        InterfaceCheckedTemplateOperation::Snapshot { .. } => Rule::SnapshotType,
        InterfaceCheckedTemplateOperation::Sequence { .. } => Rule::SequenceType,
        InterfaceCheckedTemplateOperation::Input(_) => Rule::InputType,
        InterfaceCheckedTemplateOperation::Unary { .. } => Rule::UnaryType,
        InterfaceCheckedTemplateOperation::MachineUnary { .. } => Rule::MachineUnaryType,
        InterfaceCheckedTemplateOperation::Borrow { .. } => Rule::BorrowType,
        InterfaceCheckedTemplateOperation::Convert { .. } => Rule::ConvertType,
        InterfaceCheckedTemplateOperation::Tuple(_) => Rule::TupleType,
        InterfaceCheckedTemplateOperation::ArrayElement { .. } => Rule::ArrayElementType,
        InterfaceCheckedTemplateOperation::ArrayTransform { .. } => Rule::ArrayTransformShape,
        InterfaceCheckedTemplateOperation::RepeatedArray { .. } => Rule::RepeatedArrayType,
        InterfaceCheckedTemplateOperation::Array(_) => Rule::ArrayType,
        InterfaceCheckedTemplateOperation::Construct { .. } => Rule::ConstructTypeNotNamed,
        InterfaceCheckedTemplateOperation::Index { call: None, .. } => Rule::IndexType,
        InterfaceCheckedTemplateOperation::Slice { call: None, .. } => Rule::SliceType,
        InterfaceCheckedTemplateOperation::Conditional { .. } => Rule::ConditionalType,
        InterfaceCheckedTemplateOperation::PostconditionCheck { .. } => Rule::PostconditionCheckType,
        InterfaceCheckedTemplateOperation::ShortCircuit { .. } => Rule::ShortCircuitType,
        InterfaceCheckedTemplateOperation::NullableValue { .. } => Rule::NullableValueType,
        InterfaceCheckedTemplateOperation::TupleElement { .. } => Rule::TupleElementType,
        InterfaceCheckedTemplateOperation::Temporary(_) => Rule::TemporaryType,
        InterfaceCheckedTemplateOperation::Unreachable
        | InterfaceCheckedTemplateOperation::Binary { .. }
        | InterfaceCheckedTemplateOperation::MachineBinary { .. }
        | InterfaceCheckedTemplateOperation::VariantTest { .. }
        | InterfaceCheckedTemplateOperation::Index { call: Some(_), .. }
        | InterfaceCheckedTemplateOperation::Slice { call: Some(_), .. }
        | InterfaceCheckedTemplateOperation::Constant { .. }
        | InterfaceCheckedTemplateOperation::Declaration { .. }
        | InterfaceCheckedTemplateOperation::Call { .. }
        | InterfaceCheckedTemplateOperation::Project { .. } => {
            unreachable!("operations whose type check always passes break no type rule")
        }
    }
}

fn indexed_element_type(
    semantics: &InterfaceSemantics,
    template: &InterfaceCheckedTemplate,
    subject: CheckedTemplateNodeId,
) -> Option<super::super::super::model::InterfaceTypeId> {
    let mut ty = node_type(template, subject)?;

    loop {
        match unborrowed_type(semantics, ty)? {
            InterfaceType::OwnedIndirection { target, .. } => ty = *target,
            InterfaceType::Array { element, .. } | InterfaceType::Slice(element) => {
                return Some(*element);
            }
            _ => return None,
        }
    }
}

pub(super) fn node_type(
    template: &InterfaceCheckedTemplate,
    node: CheckedTemplateNodeId,
) -> Option<crate::InterfaceTypeId> {
    template.nodes().get(compact_index(node.raw())?).map(|node| node.ty())
}

pub(super) fn unborrowed_type(
    semantics: &InterfaceSemantics,
    mut ty: crate::InterfaceTypeId,
) -> Option<&InterfaceType> {
    for _ in 0..=semantics.types.len() {
        match type_at(semantics, ty)? {
            InterfaceType::Borrow { target, .. } => ty = *target,
            value => return Some(value),
        }
    }

    None
}

pub(in crate::semantic::validation) fn representation_type(
    semantics: &InterfaceSemantics,
    ty: Option<crate::InterfaceTypeId>,
    expected: bray_compiler_known::RepresentationRole,
) -> bool {
    ty.and_then(|ty| type_at(semantics, ty)).and_then(type_representation) == Some(expected)
}

pub(super) fn type_representation(ty: &InterfaceType) -> Option<bray_compiler_known::RepresentationRole> {
    let InterfaceType::Named {
        definition: crate::InterfaceSymbolReference::CompilerKnown(key),
        ..
    } = ty
    else {
        return None;
    };

    let bray_symbols::SymbolKeyData::CompilerKnownDeclaration { key, .. } = key.key().data() else {
        return None;
    };

    bray_compiler_known::COMPILER_KNOWN_CATALOG
        .compiler_known_declaration_by_key(key)
        .and_then(|declaration| declaration.representation_role())
}

pub(super) fn type_at(semantics: &InterfaceSemantics, ty: crate::InterfaceTypeId) -> Option<&InterfaceType> {
    semantics.types.get(ty.to_index()?)
}

pub(super) fn compact_index(raw: u32) -> Option<usize> {
    usize::try_from(raw).ok()
}

fn tuple_elements(
    semantics: &InterfaceSemantics,
    ty: crate::InterfaceTypeId,
) -> Option<std::borrow::Cow<'_, [crate::InterfaceTypeId]>> {
    match unborrowed_type(semantics, ty)? {
        InterfaceType::Tuple(elements) => Some(std::borrow::Cow::Borrowed(elements)),
        InterfaceType::Named { substitution, .. }
            if representation_type(semantics, Some(ty), bray_compiler_known::RepresentationRole::Range) =>
        {
            let substitution = semantics.substitutions.get(substitution.to_index()?)?;

            let [binding] = substitution.bindings() else {
                return None;
            };

            let crate::InterfaceGenericArgument::Type(element) = binding.argument() else {
                return None;
            };

            Some(std::borrow::Cow::Owned(vec![element, element]))
        }
        _ => None,
    }
}
