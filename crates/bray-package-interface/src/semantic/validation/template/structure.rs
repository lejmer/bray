use std::collections::BTreeSet;

use bray_bound_tree::CheckedTemplateNodeId;
use bray_symbols::SymbolKind;

use crate::semantic::model::{
    InterfaceCheckedTemplate, InterfaceCheckedTemplateInputKind, InterfaceCheckedTemplateNode,
    InterfaceCheckedTemplateOperation, InterfaceSemantics, InterfaceType,
};
use crate::validation::is_strictly_sorted;
use crate::{
    InterfaceLimit, InterfaceSymbolReference, InterfaceValidationError, InterfaceValidationLimits,
    PackageInterfaceSurface,
    semantic::validation::surface::{reference_key, validate_index, validate_symbol, validate_symbol_kind},
};

use super::super::checked_index;
use super::super::declaration::validate_predicate_templates;
use super::typing::{compact_index, node_type, type_at, type_representation, unborrowed_type, validate_operation_type};

#[derive(Clone, Copy)]
struct TemplateValidationContext<'semantics> {
    semantics: &'semantics InterfaceSemantics,
    template: &'semantics InterfaceCheckedTemplate,
    surface: &'semantics PackageInterfaceSurface,
    symbol_count: usize,
    dependency_count: usize,
}

impl InterfaceSemantics {
    pub(in crate::semantic::validation) fn validate_template_semantics(
        &self,
        surface: &PackageInterfaceSurface,
        limits: InterfaceValidationLimits,
    ) -> Result<(), InterfaceValidationError> {
        validate_declaration_order(self)?;

        for declaration in &*self.declaration_templates {
            let symbol = declaration.owner();

            validate_symbol(symbol, surface.symbols().symbols().len(), surface.dependencies().len())?;

            if !declaration.kind().accepts_owner(validate_symbol_kind(symbol, surface)?) {
                return Err(crate::semantic::codec::invalid_value(crate::InterfaceValidationField::Template));
            }

            self.validate_checked_template(surface, declaration.template(), limits)?;
        }

        validate_predicate_templates(self)?;

        Ok(())
    }

    pub(crate) fn validate_checked_template(
        &self,
        surface: &PackageInterfaceSurface,
        template: &InterfaceCheckedTemplate,
        limits: InterfaceValidationLimits,
    ) -> Result<(), InterfaceValidationError> {
        let graph_size = template
            .inputs()
            .len()
            .saturating_add(template.nodes().len())
            .saturating_add(template.temporaries().len());

        limits.check(InterfaceLimit::TemplateGraphSize, u64::try_from(graph_size).unwrap_or(u64::MAX))?;

        validate_template(
            self,
            template,
            surface,
            surface.symbols().symbols().len(),
            surface.dependencies().len(),
        )
    }
}

pub(crate) fn validate_constraint_templates(semantics: &InterfaceSemantics) -> Result<(), InterfaceValidationError> {
    let constraints = semantics.constraints.iter().filter_map(|constraint| {
        let ordinal = constraint.constraint.ordinal();

        constraint.constraint.predicate().map(|_| (&constraint.owner, ordinal))
    });

    let templates = semantics
        .declaration_templates
        .iter()
        .filter(|template| template.kind() == bray_bound_tree::CheckedTemplateKind::GenericConstraint)
        .map(|template| (template.owner(), template.ordinal()));

    if !constraints.eq(templates) {
        return Err(crate::semantic::codec::invalid_value(crate::InterfaceValidationField::Template));
    }

    Ok(())
}

fn validate_declaration_order(semantics: &InterfaceSemantics) -> Result<(), InterfaceValidationError> {
    if !semantics.declaration_templates.windows(2).all(|pair| {
        (pair[0].owner(), pair[0].kind(), pair[0].ordinal()) < (pair[1].owner(), pair[1].kind(), pair[1].ordinal())
    }) {
        return Err(crate::semantic::codec::invalid_value(crate::InterfaceValidationField::Template));
    }

    Ok(())
}

fn validate_template(
    semantics: &InterfaceSemantics,
    template: &InterfaceCheckedTemplate,
    surface: &PackageInterfaceSurface,
    symbol_count: usize,
    dependency_count: usize,
) -> Result<(), InterfaceValidationError> {
    if template.behavior().execution().may_unwind()
        && template
            .behavior()
            .execution()
            .properties()
            .contains(&bray_symbols::ExecutionProperty::Total)
    {
        return Err(crate::semantic::codec::invalid_value(crate::InterfaceValidationField::Template));
    }

    if template.behavior().execution().constant_eligible()
        && (!template.behavior().effects().is_empty()
            || !template.behavior().capabilities().is_empty()
            || !template.behavior().trusted_obligations().is_empty()
            || !template.behavior().execution_requirements().is_empty()
            || template.behavior().current_run_cancellation() != bray_symbols::CurrentRunCancellation::NotEntered
            || template.behavior().execution().properties()
                != [
                    bray_symbols::ExecutionProperty::Pure,
                    bray_symbols::ExecutionProperty::Total,
                ])
    {
        return Err(crate::semantic::codec::invalid_value(crate::InterfaceValidationField::Template));
    }

    if template.nodes().is_empty()
        || !is_strictly_sorted(template.behavior().execution().properties())
        || !is_strictly_sorted(template.behavior().effects())
        || !is_strictly_sorted(template.behavior().capabilities())
        || !is_strictly_sorted(template.behavior().trusted_obligations())
        || !is_strictly_sorted(template.behavior().execution_requirements())
        || !is_strictly_sorted(template.behavior().lifecycle_obligations())
        || !is_strictly_sorted(template.behavior().witnesses())
    {
        return Err(crate::semantic::codec::invalid_value(crate::InterfaceValidationField::Template));
    }

    let mut input_kinds = BTreeSet::new();

    for input in template.inputs() {
        if !input_kinds.insert(input.kind()) {
            return Err(crate::semantic::codec::invalid_value(crate::InterfaceValidationField::Template));
        }

        validate_index(input.ty().to_index(), semantics.types.len())?;

        if let Some(output) = input.state_output()
            && (template.kind() != bray_bound_tree::CheckedTemplateKind::ConstantCallableBody
                || !matches!(
                    input.kind(),
                    InterfaceCheckedTemplateInputKind::Receiver | InterfaceCheckedTemplateInputKind::Parameter(_)
                )
                || node_type(template, output) != Some(input.ty()))
        {
            return Err(crate::semantic::codec::invalid_value(crate::InterfaceValidationField::Template));
        }

        match input.kind() {
            InterfaceCheckedTemplateInputKind::GenericType(parameter) => {
                validate_symbol(parameter, symbol_count, dependency_count)?;

                if validate_symbol_kind(parameter, surface)? != SymbolKind::GenericTypeParameter {
                    return Err(crate::semantic::codec::invalid_value(crate::InterfaceValidationField::Template));
                }
            }
            InterfaceCheckedTemplateInputKind::GenericConstant(parameter) => {
                validate_symbol(parameter, symbol_count, dependency_count)?;

                if validate_symbol_kind(parameter, surface)? != SymbolKind::GenericConstParameter {
                    return Err(crate::semantic::codec::invalid_value(crate::InterfaceValidationField::Template));
                }
            }
            InterfaceCheckedTemplateInputKind::Receiver
            | InterfaceCheckedTemplateInputKind::Parameter(_)
            | InterfaceCheckedTemplateInputKind::PostconditionResult => {}
        }
    }

    let context = TemplateValidationContext {
        semantics,
        template,
        surface,
        symbol_count,
        dependency_count,
    };

    let mut unbound = None::<Vec<BTreeSet<bray_bound_tree::CheckedTemplateNodeId>>>;

    for (node_index, node) in template.nodes().iter().enumerate() {
        validate_node_type(semantics, node)?;
        validate_operation(context, node, node_index)?;

        if matches!(
            node.operation(),
            InterfaceCheckedTemplateOperation::ArrayElement { .. }
                | InterfaceCheckedTemplateOperation::LoopValue { .. }
        ) && unbound.is_none()
        {
            unbound = Some(vec![BTreeSet::new(); node_index]);
        }

        let Some(unbound) = &mut unbound else {
            continue;
        };

        let mut elements = BTreeSet::new();

        node.operation()
            .try_for_each_node_reference::<InterfaceValidationError>(|reference| {
                let index = checked_index(compact_index(reference.raw()), unbound.len())?;

                elements.extend(unbound[index].iter().copied());

                Ok(())
            })?;

        match node.operation() {
            InterfaceCheckedTemplateOperation::ArrayElement { .. }
            | InterfaceCheckedTemplateOperation::LoopValue { .. } => {
                elements.insert(bray_bound_tree::CheckedTemplateNodeId::new(
                    u32::try_from(node_index).expect("validated template node count fits its IDs"),
                ));
            }
            InterfaceCheckedTemplateOperation::ArrayTransform { element, .. } => {
                elements.remove(element);
            }
            InterfaceCheckedTemplateOperation::Loop { bindings, .. } => {
                for binding in bindings.iter() {
                    elements.remove(binding);
                }
            }
            InterfaceCheckedTemplateOperation::Temporary(temporary) => {
                let initializer = template.temporaries()
                    [usize::try_from(temporary.raw()).expect("validated temporary ID fits host")]
                .initializer();

                elements.extend(
                    unbound[usize::try_from(initializer.raw()).expect("validated initializer ID fits host")]
                        .iter()
                        .copied(),
                );
            }
            _ => {}
        }

        unbound.push(elements);
    }

    for temporary in template.temporaries() {
        let initializer = checked_index(compact_index(temporary.initializer().raw()), template.nodes().len())?;

        validate_index(temporary.ty().to_index(), semantics.types.len())?;

        if template.nodes()[initializer].ty() != temporary.ty() {
            return Err(crate::semantic::codec::invalid_value(crate::InterfaceValidationField::Template));
        }
    }

    let result = checked_index(compact_index(template.result().raw()), template.nodes().len())?;

    if unbound.is_some_and(|unbound| {
        !unbound[result].is_empty()
            || template.inputs().iter().filter_map(|input| input.state_output()).any(|output| {
                !unbound[usize::try_from(output.raw()).expect("validated state output fits host")].is_empty()
            })
    }) {
        return Err(crate::semantic::codec::invalid_value(crate::InterfaceValidationField::Template));
    }

    validate_index(
        template.behavior().dependency_contract().to_index(),
        semantics.dependency_contracts.len(),
    )?;

    validate_index(
        template.behavior().result_dependencies().to_index(),
        semantics.dependency_contracts.len(),
    )?;

    let result_dependencies = &semantics.dependency_contracts[template
        .behavior()
        .result_dependencies()
        .to_index()
        .expect("validated template result dependency index")];

    semantics.validate_captured_execution(result_dependencies, template.inputs().len(), surface)?;

    for condition in result_dependencies
        .captured_values()
        .iter()
        .flat_map(|row| row.ownership.conditions())
    {
        semantics.validate_execution_term(*condition, template.inputs().len(), true, surface)?;
    }

    for transfer in result_dependencies
        .captured_values()
        .iter()
        .flat_map(|row| row.ownership.transfers())
    {
        semantics.validate_owned_transfer(transfer, template.inputs().len(), surface)?;

        semantics.validate_owned_preservation(
            transfer,
            &template.inputs().iter().map(|input| input.ty()).collect::<Vec<_>>(),
            surface,
        )?;
    }

    for carrier in result_dependencies.captured_values().iter().flat_map(|row| row.carriers.iter()) {
        semantics.validate_execution_term(carrier.guarantee(), template.inputs().len(), true, surface)?;
    }

    let behavior = template.behavior();

    for symbol in behavior
        .effects()
        .iter()
        .map(|effect| effect.declaration())
        .chain(behavior.capabilities().iter().map(|capability| capability.declaration()))
        .chain(behavior.trusted_obligations().iter().map(|obligation| obligation.declaration()))
        .chain(
            behavior
                .execution_requirements()
                .iter()
                .map(|requirement| requirement.declaration()),
        )
    {
        validate_symbol(symbol, symbol_count, dependency_count)?;
    }

    for witness in behavior.witnesses() {
        validate_implementation_reference(context, witness.declaration())?;
    }

    Ok(())
}

fn validate_node_type(
    semantics: &InterfaceSemantics,
    node: &InterfaceCheckedTemplateNode,
) -> Result<(), InterfaceValidationError> {
    validate_index(node.ty().to_index(), semantics.types.len())?;

    if node.unsigned_integer_bits().is_some()
        && unborrowed_type(semantics, node.ty())
            .and_then(type_representation)
            .and_then(bray_compiler_known::RepresentationRole::integer_representation)
            .is_none()
    {
        return Err(crate::semantic::codec::invalid_value(crate::InterfaceValidationField::Template));
    }

    Ok(())
}

fn validate_operation(
    context: TemplateValidationContext<'_>,
    node: &InterfaceCheckedTemplateNode,
    node_index: usize,
) -> Result<(), InterfaceValidationError> {
    validate_operation_references(context, node.operation(), node_index)?;

    validate_operation_type(context.semantics, context.template, node, node_index)
}

fn validate_operation_references(
    context: TemplateValidationContext<'_>,
    operation: &InterfaceCheckedTemplateOperation,
    node_index: usize,
) -> Result<(), InterfaceValidationError> {
    operation.try_for_each_node_reference(|node| validate_prior_node(node, node_index))?;

    match operation {
        InterfaceCheckedTemplateOperation::Input(input) => {
            checked_index(compact_index(input.raw()), context.template.inputs().len())?;
        }
        InterfaceCheckedTemplateOperation::Unreachable => {}
        InterfaceCheckedTemplateOperation::Constant { term, .. } => {
            validate_index(term.to_index(), context.semantics.constant_terms.len())?;
        }
        InterfaceCheckedTemplateOperation::Declaration { declaration, substitution } => {
            validate_reference(context, declaration)?;

            if let Some(substitution) = substitution {
                validate_index(substitution.to_index(), context.semantics.substitutions.len())?;
            }
        }
        InterfaceCheckedTemplateOperation::Call {
            callable,
            substitution,
            dispatch,
            implementation_witnesses,
            arguments,
            ordinals,
            state_inputs,
        } => {
            let mut ordered = ordinals.to_vec();

            ordered.sort_unstable();

            if ordered.len() != arguments.len()
                || ordered
                    .iter()
                    .enumerate()
                    .any(|(index, ordinal)| usize::try_from(*ordinal).ok() != Some(index))
            {
                return Err(crate::semantic::codec::invalid_value(crate::InterfaceValidationField::Template));
            }

            if state_inputs.as_ref().is_some_and(|inputs| {
                !is_strictly_sorted(inputs) || inputs.iter().any(|ordinal| operation.state_argument(*ordinal).is_none())
            }) {
                return Err(crate::semantic::codec::invalid_value(crate::InterfaceValidationField::Template));
            }

            validate_call_references(context, callable, *substitution, dispatch.as_ref())?;

            for (implementation, substitution) in implementation_witnesses.iter() {
                validate_implementation_reference(context, implementation)?;

                validate_index(substitution.to_index(), context.semantics.substitutions.len())?;
            }
        }
        InterfaceCheckedTemplateOperation::Index { call, .. }
        | InterfaceCheckedTemplateOperation::Slice { call, .. } => {
            if let Some(call) = call {
                validate_call_references(context, &call.callable, call.substitution, None)?;

                validate_template_dispatch(context, &call.dispatch)?;
            }
        }
        InterfaceCheckedTemplateOperation::Convert { target, .. } => {
            validate_index(target.to_index(), context.semantics.types.len())?;
        }
        InterfaceCheckedTemplateOperation::VariantTest { subject, variant } => {
            validate_variant_owner(
                context,
                variant,
                node_type(context.template, *subject).expect("prior checked subject retains its type"),
            )?;
        }
        InterfaceCheckedTemplateOperation::Project { member, .. } => {
            validate_reference(context, member)?;
        }
        InterfaceCheckedTemplateOperation::Construct { variant, fields } => {
            let ty = context.template.nodes()[node_index].ty();

            let (owner, kind) = if let Some(variant) = variant {
                validate_variant_owner(context, variant, ty)?;

                (reference_key(variant, context.surface)?, SymbolKind::UnionPayloadField)
            } else {
                let Some(InterfaceType::Named { definition, .. }) = type_at(context.semantics, ty) else {
                    return Err(crate::semantic::codec::invalid_value(crate::InterfaceValidationField::Template));
                };

                if validate_symbol_kind(definition, context.surface)? != SymbolKind::Struct {
                    return Err(crate::semantic::codec::invalid_value(crate::InterfaceValidationField::Template));
                }

                (reference_key(definition, context.surface)?, SymbolKind::StructField)
            };

            let mut seen = std::collections::BTreeSet::new();

            for field in fields.iter() {
                if validate_reference(context, &field.0)? != kind
                    || reference_key(&field.0, context.surface)?.owner() != Some(owner)
                    || !seen.insert(&field.0)
                {
                    return Err(crate::semantic::codec::invalid_value(crate::InterfaceValidationField::Template));
                }
            }
        }
        InterfaceCheckedTemplateOperation::StateAfter { .. }
        | InterfaceCheckedTemplateOperation::LoopValue { .. }
        | InterfaceCheckedTemplateOperation::Loop { .. }
        | InterfaceCheckedTemplateOperation::Update { .. }
        | InterfaceCheckedTemplateOperation::Snapshot { .. }
        | InterfaceCheckedTemplateOperation::Sequence { .. }
        | InterfaceCheckedTemplateOperation::ArrayElement { .. }
        | InterfaceCheckedTemplateOperation::ArrayTransform { .. }
        | InterfaceCheckedTemplateOperation::Unary { .. }
        | InterfaceCheckedTemplateOperation::MachineUnary { .. }
        | InterfaceCheckedTemplateOperation::Binary { .. }
        | InterfaceCheckedTemplateOperation::MachineBinary { .. }
        | InterfaceCheckedTemplateOperation::Borrow { .. }
        | InterfaceCheckedTemplateOperation::Tuple(_)
        | InterfaceCheckedTemplateOperation::Array(_)
        | InterfaceCheckedTemplateOperation::RepeatedArray { .. }
        | InterfaceCheckedTemplateOperation::TupleElement { .. }
        | InterfaceCheckedTemplateOperation::NullableValue { .. }
        | InterfaceCheckedTemplateOperation::Conditional { .. }
        | InterfaceCheckedTemplateOperation::ShortCircuit { .. }
        | InterfaceCheckedTemplateOperation::PostconditionCheck { .. } => {}
        InterfaceCheckedTemplateOperation::Temporary(temporary) => {
            let temporary_index = checked_index(compact_index(temporary.raw()), context.template.temporaries().len())?;

            let temporary = context.template.temporaries()[temporary_index];

            validate_prior_node(temporary.initializer(), node_index)?;
        }
    }

    Ok(())
}

fn validate_variant_owner(
    context: TemplateValidationContext<'_>,
    variant: &InterfaceSymbolReference,
    subject_type: crate::InterfaceTypeId,
) -> Result<(), InterfaceValidationError> {
    if validate_reference(context, variant)? != SymbolKind::UnionVariant {
        return Err(crate::semantic::codec::invalid_value(crate::InterfaceValidationField::Template));
    }

    let owner = match unborrowed_type(context.semantics, subject_type) {
        Some(InterfaceType::Named { definition, .. }) => Some(definition),
        _ => None,
    };

    let owned = match owner {
        Some(owner) => super::super::surface::reference_has_owner(variant, owner, context.surface)?,
        None => false,
    };

    if !owned {
        return Err(crate::semantic::codec::invalid_value(crate::InterfaceValidationField::Template));
    }

    Ok(())
}

fn validate_template_dispatch(
    context: TemplateValidationContext<'_>,
    dispatch: &crate::InterfaceCheckedTemplateDispatch,
) -> Result<(), InterfaceValidationError> {
    match dispatch {
        bray_bound_tree::CheckedTemplateDispatch::Implementation(implementation, substitution) => {
            validate_implementation_reference(context, implementation)?;

            validate_index(substitution.to_index(), context.semantics.substitutions.len())?;
        }
        bray_bound_tree::CheckedTemplateDispatch::Constraint { owner, .. } => {
            if !validate_reference(context, owner)?.supports_generic_substitutions() {
                return Err(crate::semantic::codec::invalid_value(crate::InterfaceValidationField::Template));
            }
        }
        bray_bound_tree::CheckedTemplateDispatch::TraitDefault { subject, substitution } => {
            validate_index(subject.to_index(), context.semantics.types.len())?;

            let index = checked_index(compact_index(substitution.raw()), context.semantics.substitutions.len())?;

            if validate_symbol_kind(&context.semantics.substitutions[index].owner(), context.surface)?
                != SymbolKind::Trait
            {
                return Err(crate::semantic::codec::invalid_value(crate::InterfaceValidationField::Template));
            }
        }
    }

    Ok(())
}

fn validate_call_references(
    context: TemplateValidationContext<'_>,
    callable: &InterfaceSymbolReference,
    substitution: crate::InterfaceGenericSubstitutionId,
    dispatch: Option<&crate::InterfaceCheckedTemplateDispatch>,
) -> Result<(), InterfaceValidationError> {
    let declaration_kind = validate_reference(context, callable)?;

    if !declaration_kind.is_callable()
        && !matches!(
            declaration_kind,
            SymbolKind::Predicate
                | SymbolKind::TraitPredicateMember
                | SymbolKind::TraitPredicateFulfillment
                | SymbolKind::CallableParameterDefaultProvider
        )
    {
        return Err(crate::semantic::codec::invalid_value(crate::InterfaceValidationField::Template));
    }

    validate_index(substitution.to_index(), context.semantics.substitutions.len())?;

    if let Some(dispatch) = dispatch {
        validate_template_dispatch(context, dispatch)?;
    }

    Ok(())
}

fn validate_reference(
    context: TemplateValidationContext<'_>,
    reference: &InterfaceSymbolReference,
) -> Result<SymbolKind, InterfaceValidationError> {
    validate_symbol(reference, context.symbol_count, context.dependency_count)?;

    validate_symbol_kind(reference, context.surface)
}

fn validate_implementation_reference(
    context: TemplateValidationContext<'_>,
    reference: &InterfaceSymbolReference,
) -> Result<(), InterfaceValidationError> {
    if !validate_reference(context, reference)?.is_implementation() {
        return Err(crate::semantic::codec::invalid_value(crate::InterfaceValidationField::Template));
    }

    Ok(())
}

fn validate_prior_node(node: CheckedTemplateNodeId, current: usize) -> Result<(), InterfaceValidationError> {
    if compact_index(node.raw()).is_none_or(|index| index >= current) {
        return Err(crate::semantic::codec::invalid_value(crate::InterfaceValidationField::Template));
    }

    Ok(())
}
