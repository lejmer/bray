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
    let ty = node.ty();

    let passes_on =
        |value: CheckedTemplateNodeId| ensure(node_type(template, value) == Some(ty), Rule::PassedValueType);

    let boolean = |value: Option<crate::InterfaceTypeId>| {
        representation_type(semantics, value, bray_compiler_known::RepresentationRole::ScalarBool)
    };

    let is_memory = |memory| node_type(template, memory).is_some_and(|ty| is_unit(semantics, ty));

    // A projection of a mutable borrow gives a mutable borrow of the part.
    let part = |subject: CheckedTemplateNodeId| {
        mutable_target(semantics, node_type(template, subject))
            .and_then(|_| mutable_target(semantics, Some(ty)))
            .unwrap_or(ty)
    };

    match node.operation() {
        InterfaceCheckedTemplateOperation::Unreachable
        | InterfaceCheckedTemplateOperation::Binary { .. }
        | InterfaceCheckedTemplateOperation::MachineBinary { .. }
        | InterfaceCheckedTemplateOperation::VariantTest { .. }
        | InterfaceCheckedTemplateOperation::Index { call: Some(_), .. }
        | InterfaceCheckedTemplateOperation::Slice { call: Some(_), .. }
        | InterfaceCheckedTemplateOperation::Constant { .. }
        | InterfaceCheckedTemplateOperation::Declaration { .. }
        | InterfaceCheckedTemplateOperation::Call { memory: None, .. }
        | InterfaceCheckedTemplateOperation::CallValue { memory: None, .. }
        | InterfaceCheckedTemplateOperation::Project { .. } => Ok(()),
        InterfaceCheckedTemplateOperation::Lambda(lambda) => ensure(lambda.ty == ty, Rule::PassedValueType),
        InterfaceCheckedTemplateOperation::Call { memory: Some(memory), .. }
        | InterfaceCheckedTemplateOperation::CallValue { memory: Some(memory), .. } => {
            ensure(is_memory(*memory), Rule::MemoryType)
        }
        InterfaceCheckedTemplateOperation::Memory { .. } => ensure(is_unit(semantics, ty), Rule::MemoryType),
        InterfaceCheckedTemplateOperation::Cell { .. } => {
            ensure(mutable_target(semantics, Some(ty)).is_some(), Rule::ProjectedValueType)
        }
        InterfaceCheckedTemplateOperation::Load { memory, place } => {
            ensure(is_memory(*memory), Rule::MemoryType)?;

            ensure(
                mutable_target(semantics, node_type(template, *place)) == Some(ty),
                Rule::ProjectedValueType,
            )
        }
        InterfaceCheckedTemplateOperation::Store { memory, place, value } => {
            ensure(is_memory(*memory) && is_unit(semantics, ty), Rule::MemoryType)?;

            ensure(
                mutable_target(semantics, node_type(template, *place)) == node_type(template, *value),
                Rule::ProjectedValueType,
            )
        }
        InterfaceCheckedTemplateOperation::LoopValue { initial: value }
        | InterfaceCheckedTemplateOperation::Snapshot { value }
        | InterfaceCheckedTemplateOperation::Sequence { value, .. }
        | InterfaceCheckedTemplateOperation::Unary { operand: value, .. }
        | InterfaceCheckedTemplateOperation::MachineUnary { operand: value, .. } => passes_on(*value),
        InterfaceCheckedTemplateOperation::Loop { .. } => validate_loop(semantics, template, node, node_index),
        InterfaceCheckedTemplateOperation::StateAfter { operation, ordinal } => {
            let source = template
                .nodes()
                .get(usize::try_from(operation.raw()).expect("validated operation fits host"))
                .expect("a state-after node reads a prior node")
                .operation();

            ensure(
                matches!(
                    source,
                    InterfaceCheckedTemplateOperation::Call { state_inputs: Some(_), .. }
                        | InterfaceCheckedTemplateOperation::Call { memory: Some(_), .. }
                        | InterfaceCheckedTemplateOperation::CallValue { memory: Some(_), .. }
                        | InterfaceCheckedTemplateOperation::Conditional { .. }
                        | InterfaceCheckedTemplateOperation::Loop { .. }
                ),
                Rule::StateAfterSource,
            )?;

            let Some((left, right)) = source.state_output_nodes(*ordinal) else {
                return Err(broken_template_rule(Rule::StateAfterOrdinal, None));
            };

            // A prior conditional already proved that each of its state outputs has a source.
            let value = left.or(right).expect("validated state outputs name a source");

            ensure(node_type(template, value) == Some(ty), Rule::PassedValueType)
        }
        InterfaceCheckedTemplateOperation::Update { subject, base, component, value } => {
            passes_on(*subject)?;
            passes_on(*base)?;

            ensure(
                node_type(template, *component) == node_type(template, *value),
                Rule::UpdateComponentType,
            )?;

            ensure(
                InterfaceCheckedTemplateOperation::is_inline_component(*base, *component, |id| {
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
                }),
                Rule::UpdateComponentPath,
            )
        }
        InterfaceCheckedTemplateOperation::Input(input) => {
            let input_index = checked_index(Field::TemplateInput, input.raw(), template.inputs().len())?;

            ensure(template.inputs()[input_index].ty() == ty, Rule::PassedValueType)
        }
        InterfaceCheckedTemplateOperation::Temporary(temporary) => {
            let index = checked_index(Field::TemplateTemporary, temporary.raw(), template.temporaries().len())?;

            ensure(template.temporaries()[index].ty() == ty, Rule::PassedValueType)
        }
        InterfaceCheckedTemplateOperation::Borrow { kind, operand } => {
            validate_borrow(semantics, template, node, *kind, *operand)
        }
        InterfaceCheckedTemplateOperation::Convert { target, .. } => ensure(*target == ty, Rule::ConvertType),
        InterfaceCheckedTemplateOperation::Tuple(elements) => {
            let Some(types) = tuple_elements(semantics, ty) else {
                return Err(broken_template_rule(Rule::TupleTypeShape, Some(Subject::Type(ty.raw()))));
            };

            ensure(elements.len() == types.len(), Rule::TupleArity)?;

            ensure(
                elements
                    .iter()
                    .zip(types.iter())
                    .all(|(element, ty)| node_type(template, *element) == Some(*ty)),
                Rule::ElementType,
            )
        }
        InterfaceCheckedTemplateOperation::RepeatedArray { value } => {
            let element = array_element(semantics, ty)?;

            ensure(node_type(template, *value) == Some(element), Rule::ElementType)
        }
        InterfaceCheckedTemplateOperation::Array(elements) => {
            let element = array_element(semantics, ty)?;

            ensure(
                elements.iter().all(|node| node_type(template, *node) == Some(element)),
                Rule::ElementType,
            )
        }
        InterfaceCheckedTemplateOperation::ArrayElement { subject } => ensure(
            matches!(node_type(template, *subject).and_then(|ty| unborrowed_type(semantics, ty)),
                Some(InterfaceType::Array { element, .. }) if *element == ty),
            Rule::ProjectedValueType,
        ),
        InterfaceCheckedTemplateOperation::ArrayTransform { subject, element, value } => {
            validate_array_transform(semantics, template, ty, *subject, *element, *value)
        }
        InterfaceCheckedTemplateOperation::Construct { .. } => ensure(
            matches!(type_at(semantics, ty), Some(InterfaceType::Named { .. })),
            Rule::ConstructTypeNotNamed,
        ),
        InterfaceCheckedTemplateOperation::Index { subject, call: None, .. } => ensure(
            indexed_element_type(semantics, template, *subject)
                .is_some_and(|element| element == ty || element == part(*subject)),
            Rule::ProjectedValueType,
        ),
        InterfaceCheckedTemplateOperation::Slice { subject, call: None, .. } => ensure(
            matches!(type_at(semantics, part(*subject)), Some(InterfaceType::Slice(element))
                if indexed_element_type(semantics, template, *subject) == Some(*element)),
            Rule::SliceType,
        ),
        InterfaceCheckedTemplateOperation::Conditional { condition, when_true, when_false, state_outputs } => {
            ensure(boolean(node_type(template, *condition)), Rule::ConditionNotBoolean)?;
            passes_on(*when_true)?;
            passes_on(*when_false)?;

            ensure(
                state_outputs.iter().all(|(left, right)| left.is_some() || right.is_some()),
                Rule::ConditionalStateOutputEmpty,
            )?;

            // Node references were checked first, so every source has a type.
            ensure(
                state_outputs.iter().all(|(left, right)| {
                    let types = [*left, *right].into_iter().flatten().map(|source| node_type(template, source));

                    types.collect::<BTreeSet<_>>().len() == 1
                }),
                Rule::ConditionalStateOutputType,
            )
        }
        InterfaceCheckedTemplateOperation::ShortCircuit { left, right, .. } => {
            ensure(boolean(Some(ty)), Rule::ShortCircuitNotBoolean)?;
            passes_on(*left)?;

            passes_on(*right)
        }
        InterfaceCheckedTemplateOperation::NullableValue { subject } => ensure(
            matches!(node_type(template, *subject).and_then(|ty| unborrowed_type(semantics, ty)),
                Some(InterfaceType::Nullable(value)) if *value == ty || *value == part(*subject)),
            Rule::ProjectedValueType,
        ),
        InterfaceCheckedTemplateOperation::TupleElement { subject, index } => ensure(
            tuple_element_type(semantics, template, *subject, *index)
                .is_some_and(|element| element == ty || element == part(*subject)),
            Rule::ProjectedValueType,
        ),
        InterfaceCheckedTemplateOperation::Target { subject } => ensure(
            matches!(node_type(template, *subject).and_then(|subject| type_at(semantics, subject)),
                Some(InterfaceType::Borrow { target, .. }) if *target == ty),
            Rule::ProjectedValueType,
        ),
    }
}

/// Returns the type that a mutable borrow leads to.
fn mutable_target(
    semantics: &InterfaceSemantics,
    ty: Option<crate::InterfaceTypeId>,
) -> Option<crate::InterfaceTypeId> {
    match type_at(semantics, ty?)? {
        InterfaceType::Borrow { kind: bray_symbols::BorrowKind::Mutable, target } => Some(*target),
        _ => None,
    }
}

/// Returns whether a type is the unit type, which the memory of a template has.
pub(super) fn is_unit(semantics: &InterfaceSemantics, ty: crate::InterfaceTypeId) -> bool {
    matches!(type_at(semantics, ty), Some(InterfaceType::Tuple(elements)) if elements.is_empty())
}

/// Reports `rule` unless the checked condition holds.
fn ensure(holds: bool, rule: Rule) -> Result<(), InterfaceValidationError> {
    if holds {
        Ok(())
    } else {
        Err(broken_template_rule(rule, None))
    }
}

/// Returns the element type of an array node's type.
fn array_element(
    semantics: &InterfaceSemantics,
    ty: crate::InterfaceTypeId,
) -> Result<crate::InterfaceTypeId, InterfaceValidationError> {
    match type_at(semantics, ty) {
        Some(InterfaceType::Array { element, .. }) => Ok(*element),
        _ => Err(broken_template_rule(Rule::ArrayTypeNotArray, Some(Subject::Type(ty.raw())))),
    }
}

/// Checks a loop node against its bindings, condition, body and result, in a fixed order.
fn validate_loop(
    semantics: &InterfaceSemantics,
    template: &InterfaceCheckedTemplate,
    node: &InterfaceCheckedTemplateNode,
    node_index: usize,
) -> Result<(), InterfaceValidationError> {
    let InterfaceCheckedTemplateOperation::Loop {
        start,
        bindings,
        condition,
        body,
        next,
        completed,
        outputs,
    } = node.operation()
    else {
        unreachable!("loop validation receives a loop node");
    };

    ensure(
        start.raw() < u32::try_from(node_index).expect("validated node fits ID"),
        Rule::LoopStartOrder,
    )?;

    ensure(
        bindings.len() == next.len() && bindings.len() == outputs.len(),
        Rule::LoopBindingCount,
    )?;

    ensure(
        bindings.iter().copied().collect::<BTreeSet<_>>().len() == bindings.len(),
        Rule::LoopBindingDuplicate,
    )?;

    ensure(node_type(template, *completed) == Some(node.ty()), Rule::LoopResultType)?;

    ensure(
        representation_type(
            semantics,
            node_type(template, *condition),
            bray_compiler_known::RepresentationRole::ScalarBool,
        ),
        Rule::ConditionNotBoolean,
    )?;

    ensure(
        !matches!(body, bray_bound_tree::CheckedTemplateLoopBody::Return(_))
            || (node_type(template, body.node()) == Some(node.ty())
                && matches!(type_at(semantics, node.ty()), Some(InterfaceType::Nullable(_)))),
        Rule::LoopReturnType,
    )?;

    for ((binding, next), output) in bindings.iter().zip(next.iter()).zip(outputs.iter()) {
        ensure(
            binding.raw() >= start.raw()
                && matches!(
                    template.nodes()[usize::try_from(binding.raw()).expect("validated binder fits host")].operation(),
                    InterfaceCheckedTemplateOperation::LoopValue { .. }
                ),
            Rule::LoopBinding,
        )?;

        ensure(
            node_type(template, *binding) == node_type(template, *next)
                && node_type(template, *binding) == node_type(template, *output),
            Rule::LoopBindingType,
        )?;
    }

    Ok(())
}

/// Checks that a borrow node has the borrow kind of its type and that its operand reaches the borrowed target.
fn validate_borrow(
    semantics: &InterfaceSemantics,
    template: &InterfaceCheckedTemplate,
    node: &InterfaceCheckedTemplateNode,
    kind: bray_symbols::BorrowKind,
    operand: CheckedTemplateNodeId,
) -> Result<(), InterfaceValidationError> {
    let Some(InterfaceType::Borrow { kind: ty_kind, target }) = type_at(semantics, node.ty()) else {
        return Err(broken_template_rule(
            Rule::BorrowTypeNotBorrow,
            Some(Subject::Type(node.ty().raw())),
        ));
    };

    ensure(*ty_kind == kind, Rule::BorrowKind)?;

    let mut operand_type = node_type(template, operand);

    for _ in 0..=semantics.types.len() {
        if operand_type == Some(*target) {
            return Ok(());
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

    Err(broken_template_rule(Rule::BorrowTarget, None))
}

/// Checks an array transform against its subject, element binding and value, in a fixed order.
fn validate_array_transform(
    semantics: &InterfaceSemantics,
    template: &InterfaceCheckedTemplate,
    ty: crate::InterfaceTypeId,
    subject: CheckedTemplateNodeId,
    element: CheckedTemplateNodeId,
    value: CheckedTemplateNodeId,
) -> Result<(), InterfaceValidationError> {
    let Some(InterfaceType::Array { length: source, .. }) =
        node_type(template, subject).and_then(|ty| unborrowed_type(semantics, ty))
    else {
        return Err(broken_template_rule(Rule::ArrayTransformSubjectNotArray, None));
    };

    ensure(
        matches!(type_at(semantics, ty), Some(InterfaceType::Array { element: target, length })
            if source == length && node_type(template, value) == Some(*target)),
        Rule::ArrayTransformType,
    )?;

    let binding = &template.nodes()[usize::try_from(element.raw()).expect("validated transform element fits host")];

    ensure(
        matches!(binding.operation(), InterfaceCheckedTemplateOperation::ArrayElement { subject: input }
            if *input == subject),
        Rule::ArrayTransformBinding,
    )?;

    ensure(element.raw() <= value.raw(), Rule::ArrayTransformBindingOrder)
}

/// Returns the type of the tuple element a node selects, looking through owned indirections.
fn tuple_element_type(
    semantics: &InterfaceSemantics,
    template: &InterfaceCheckedTemplate,
    subject: CheckedTemplateNodeId,
    index: bray_symbols::SymbolOrdinal,
) -> Option<crate::InterfaceTypeId> {
    let mut subject_type = node_type(template, subject);

    for _ in 0..=semantics.types.len() {
        match subject_type.and_then(|ty| unborrowed_type(semantics, ty)) {
            Some(InterfaceType::OwnedIndirection { target, .. }) => {
                subject_type = Some(*target);
            }
            _ => {
                return subject_type
                    .and_then(|ty| tuple_elements(semantics, ty))
                    .and_then(|elements| index.to_index().and_then(|index| elements.get(index)).copied());
            }
        }
    }

    None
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
