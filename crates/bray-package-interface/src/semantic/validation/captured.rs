use bray_symbols::{CapturedValueOperation as Op, CapturedValueTemplate as Value};
use bray_symbols::{DependencyProjection, DependencySubject, DependencySubjectRoot};

use crate::{
    InterfaceConstantTerm, InterfaceConstantTermId, InterfaceConstantValueKind, InterfaceDependencyContract,
    InterfaceLimit, InterfaceSemantics, InterfaceValidationError, InterfaceValidationField, InterfaceValidationLimits,
    PackageInterfaceSurface,
};

fn invalid() -> InterfaceValidationError {
    crate::semantic::codec::invalid_value(InterfaceValidationField::Dependency)
}

impl InterfaceSemantics {
    pub(super) fn validate_captured_value_graph(
        &self,
        contract: &InterfaceDependencyContract,
        limits: InterfaceValidationLimits,
    ) -> Result<(), InterfaceValidationError> {
        if !contract.normal_completion() && !contract.captured_values().is_empty() {
            return Err(invalid());
        }

        let mut count = 0u64;

        for outcome in contract.captured_values() {
            if !outcome.bindings.windows(2).all(|pair| pair[0].0 < pair[1].0)
                || !outcome
                    .report_payloads
                    .windows(2)
                    .all(|pair| pair[0].destination < pair[1].destination)
                || outcome
                    .report_payloads
                    .iter()
                    .any(|payload| payload.destination.subject_root() != DependencySubjectRoot::Result)
            {
                return Err(invalid());
            }

            for carrier in &*outcome.carriers {
                self.validate_returned_carrier(carrier)?;
            }
        }

        let failures = contract.failure_outcomes().into_iter().flatten();

        for row in failures.clone() {
            if !row.writes.windows(2).all(|pair| pair[0].0 < pair[1].0)
                || row.writes.iter().any(|(destination, _)| {
                    !matches!(
                        destination.subject_root(),
                        DependencySubjectRoot::Receiver | DependencySubjectRoot::Parameter(_)
                    )
                })
            {
                return Err(invalid());
            }
        }

        let bindings = contract
            .captured_values()
            .iter()
            .map(|row| row.bindings.as_ref())
            .chain(failures.map(|row| row.writes.as_ref()));

        for bindings in bindings {
            let mut pending = Vec::new();

            for (_, value) in bindings {
                pending.push((value, 1u64));
            }

            while let Some((value, depth)) = pending.pop() {
                count = count.saturating_add(1);
                limits.check(InterfaceLimit::RecordCount, count)?;
                limits.check(InterfaceLimit::SemanticTypeDepth, depth)?;

                match value {
                    Value::Input(_) | Value::Data(_) | Value::Static(_) | Value::Unknown => {}
                    Value::Deferred { alternatives, unknown } => {
                        if alternatives.is_empty() && !unknown {
                            return Err(invalid());
                        }

                        for alternative in alternatives.iter() {
                            if !alternative.owned_inputs.windows(2).all(|pair| pair[0] < pair[1])
                                || alternative.owned_inputs.iter().any(|ordinal| {
                                    ordinal.to_index().is_none_or(|index| index >= alternative.captures.len())
                                })
                            {
                                return Err(invalid());
                            }

                            if let Some(call) = &alternative.call {
                                let Some(crate::InterfaceType::Callable(callable)) =
                                    call.signature.to_index().and_then(|index| self.types.get(index))
                                else {
                                    return Err(invalid());
                                };

                                let required = callable.parameters().len() + usize::from(call.receiver.is_some());

                                if alternative.captures.len() != required
                                    && (!callable.is_variadic() || alternative.captures.len() < required)
                                {
                                    return Err(invalid());
                                }
                            }

                            pending.extend(alternative.captures.iter().map(|value| (value, depth + 1)));
                        }
                    }
                    Value::Tagged(_, payload) => pending.push((payload, depth + 1)),
                    Value::Operation(operation, values) => {
                        if operation.operand_count() != values.len() {
                            return Err(invalid());
                        }

                        if let Op::Select(projection) | Op::OwningStorage(projection) = operation {
                            validate_captured_projection(projection)?;
                        }

                        pending.extend(values.iter().map(|value| (value, depth + 1)));
                    }
                    Value::Aggregate { base, fields } => {
                        let mut selected = std::collections::BTreeSet::new();

                        for (field, value) in fields.iter() {
                            if !selected.insert(field) {
                                return Err(invalid());
                            }

                            validate_captured_projection(field)?;
                            pending.push((value, depth + 1));
                        }

                        pending.push((base, depth + 1));
                    }
                }
            }
        }

        Ok(())
    }

    fn validate_returned_carrier(
        &self,
        carrier: &bray_symbols::DependencyWitnessCarrier<
            DependencyProjection<crate::InterfaceIds>,
            InterfaceConstantTermId,
            DependencySubject<crate::InterfaceIds>,
        >,
    ) -> Result<(), InterfaceValidationError> {
        if carrier.support().is_some_and(|support| {
            support.owner_subjects().any(|owner| {
                !matches!(
                    owner.subject_root(),
                    DependencySubjectRoot::Receiver
                        | DependencySubjectRoot::Parameter(_)
                        | DependencySubjectRoot::Result
                        | DependencySubjectRoot::StaticInstance(..)
                )
            })
        }) {
            return Err(invalid());
        }

        for projection in carrier.path() {
            if let DependencyProjection::Element(term) = projection {
                let ordinal = term
                    .to_index()
                    .and_then(|index| self.constant_terms.get(index))
                    .and_then(|term| match term {
                        InterfaceConstantTerm::Value(value) => {
                            value.to_index().and_then(|index| self.constant_values.get(index))
                        }
                        _ => None,
                    })
                    .and_then(|value| match value.kind() {
                        InterfaceConstantValueKind::Integer(index) => {
                            index.to_u64().and_then(|index| u32::try_from(index).ok())
                        }
                        _ => None,
                    });

                if ordinal.is_none() {
                    return Err(crate::semantic::codec::invalid_value(
                        crate::InterfaceValidationField::Reference,
                    ));
                }
            }
        }

        Ok(())
    }

    pub(in crate::semantic::validation) fn validate_captured_execution(
        &self,
        contract: &InterfaceDependencyContract,
        inputs: usize,
        surface: &PackageInterfaceSurface,
    ) -> Result<(), InterfaceValidationError> {
        for guard in contract
            .failure_outcomes()
            .into_iter()
            .flatten()
            .filter_map(|outcome| outcome.guard)
        {
            self.validate_execution_term(guard, inputs, false, surface)?;
        }

        for outcome in contract.captured_values() {
            if let Some(guard) = outcome.guard {
                self.validate_execution_term(guard, inputs, true, surface)?;
            }

            for support in outcome
                .carriers
                .iter()
                .filter_map(bray_symbols::DependencyWitnessCarrier::support)
            {
                for owner in support.owner_subjects() {
                    if matches!(owner.subject_root(), DependencySubjectRoot::Parameter(ordinal)
                        if ordinal.to_index().is_none_or(|index| index >= inputs))
                    {
                        return Err(invalid());
                    }
                }

                for address in support.addresses().keys() {
                    self.validate_execution_term(*address, inputs, true, surface)?;
                }
            }
        }

        let bindings = contract.captured_values().iter().flat_map(|row| row.bindings.iter()).chain(
            contract
                .failure_outcomes()
                .into_iter()
                .flatten()
                .flat_map(|row| row.writes.iter()),
        );

        for (destination, value) in bindings {
            if matches!(destination.subject_root(), DependencySubjectRoot::Parameter(ordinal)
                if ordinal.to_index().is_none_or(|index| index >= inputs))
            {
                return Err(invalid());
            }

            for input in value.inputs() {
                self.validate_returned_input(*input, inputs, surface)?;
            }

            for node in value.nodes() {
                match node {
                    Value::Data(term) => self.validate_execution_term(*term, inputs, false, surface)?,
                    Value::Deferred { alternatives, .. } => {
                        for alternative in alternatives.iter() {
                            if let Some(guard) = alternative.guard {
                                self.validate_execution_term(guard, inputs, false, surface)?;
                            }

                            let Some(call) = &alternative.call else {
                                continue;
                            };

                            let instance = call
                                .instance
                                .to_index()
                                .and_then(|index| self.callable_instances.get(index))
                                .ok_or_else(invalid)?;

                            let substitution = instance
                                .substitution()
                                .to_index()
                                .and_then(|index| self.substitutions.get(index))
                                .ok_or_else(invalid)?;

                            if !super::surface::validate_symbol_kind(&instance.definition(), surface)?.is_callable()
                                || substitution.owner() != instance.definition()
                            {
                                return Err(invalid());
                            }
                        }
                    }
                    Value::Tagged(variant, _)
                        if super::surface::validate_symbol_kind(variant, surface)?
                            != bray_symbols::SymbolKind::UnionVariant =>
                    {
                        return Err(invalid());
                    }
                    Value::Static(root)
                        if super::surface::validate_symbol_kind(root.instance().declaration(), surface)?
                            != bray_symbols::SymbolKind::Static =>
                    {
                        return Err(invalid());
                    }
                    _ => {}
                }
            }
        }

        Ok(())
    }
}

fn validate_captured_projection(
    projection: &DependencyProjection<crate::InterfaceIds>,
) -> Result<(), InterfaceValidationError> {
    if matches!(
        projection,
        DependencyProjection::AnyElement | DependencyProjection::AddressTarget
    ) {
        return Err(invalid());
    }

    Ok(())
}
