use bray_diagnostics::{DiagnosticInterfaceSemanticRule as Rule, DiagnosticInterfaceSemanticSubject as Subject};
use bray_symbols::{CapturedValueOperation as Op, CapturedValueTemplate as Value};
use bray_symbols::{DependencyProjection, DependencySubject, DependencySubjectRoot};

use super::lookup::declaration_subject;
use crate::semantic::codec::broken_rule;
use crate::{
    InterfaceConstantTerm, InterfaceConstantValueKind, InterfaceDependencyContract, InterfaceLimit, InterfaceSemantics,
    InterfaceValidationError, InterfaceValidationLimits, PackageInterfaceSurface,
};

impl InterfaceSemantics {
    pub(super) fn validate_captured_value_graph(
        &self,
        contract: &InterfaceDependencyContract,
        limits: InterfaceValidationLimits,
    ) -> Result<(), InterfaceValidationError> {
        if !contract.normal_completion() && !contract.captured_values().is_empty() {
            return Err(broken_rule(Rule::CapturedValuesWithoutNormalCompletion, None));
        }

        let mut count = 0u64;

        for outcome in contract.captured_values() {
            if !outcome.bindings.windows(2).all(|pair| pair[0].0 < pair[1].0) {
                return Err(broken_rule(Rule::CapturedBindingOrder, None));
            }

            if !outcome
                .report_payloads
                .windows(2)
                .all(|pair| pair[0].destination < pair[1].destination)
            {
                return Err(broken_rule(Rule::ReportPayloadOrder, None));
            }

            if outcome
                .report_payloads
                .iter()
                .any(|payload| payload.destination.subject_root() != DependencySubjectRoot::Result)
            {
                return Err(broken_rule(Rule::ReportPayloadDestination, None));
            }

            for carrier in &*outcome.carriers {
                self.validate_returned_carrier(carrier)?;
            }
        }

        let failures = contract.failure_outcomes().into_iter().flatten();

        for row in failures.clone() {
            if !row.writes.windows(2).all(|pair| pair[0].0 < pair[1].0) {
                return Err(broken_rule(Rule::FailureWriteOrder, None));
            }

            if row.writes.iter().any(|(destination, _)| {
                !matches!(
                    destination.subject_root(),
                    DependencySubjectRoot::Receiver | DependencySubjectRoot::Parameter(_)
                )
            }) {
                return Err(broken_rule(Rule::FailureWriteDestination, None));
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
                            return Err(broken_rule(Rule::DeferredValueWithoutAlternatives, None));
                        }

                        for alternative in alternatives.iter() {
                            if !alternative.owned_inputs.windows(2).all(|pair| pair[0] < pair[1]) {
                                return Err(broken_rule(Rule::OwnedInputOrder, None));
                            }

                            if let Some(ordinal) = alternative.owned_inputs.iter().find(|ordinal| {
                                ordinal.to_index().is_none_or(|index| index >= alternative.captures.len())
                            }) {
                                return Err(broken_rule(
                                    Rule::OwnedInputOutOfRange,
                                    Some(Subject::Capture(ordinal.raw())),
                                ));
                            }

                            if let Some(call) = &alternative.call {
                                let crate::InterfaceType::Callable(callable) = self.type_at(call.signature)? else {
                                    return Err(broken_rule(
                                        Rule::DeferredCallSignatureNotCallable,
                                        Some(Subject::Type(call.signature.raw())),
                                    ));
                                };

                                let required = callable.parameters().len() + usize::from(call.receiver.is_some());

                                if alternative.captures.len() != required
                                    && (!callable.is_variadic() || alternative.captures.len() < required)
                                {
                                    return Err(broken_rule(
                                        Rule::DeferredCallCaptureCount,
                                        Some(Subject::Type(call.signature.raw())),
                                    ));
                                }
                            }

                            pending.extend(alternative.captures.iter().map(|value| (value, depth + 1)));
                        }
                    }
                    Value::Tagged(_, payload) => pending.push((payload, depth + 1)),
                    Value::Operation(operation, values) => {
                        if operation.operand_count() != values.len() {
                            return Err(broken_rule(Rule::CapturedOperationOperandCount, None));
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
                                return Err(broken_rule(Rule::AggregateFieldDuplicate, None));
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
            crate::InterfaceConstantTermId,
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
            return Err(broken_rule(Rule::CarrierOwnerRoot, None));
        }

        for projection in carrier.path() {
            if let DependencyProjection::Element(term) = projection {
                let ordinal = match self.constant_term_at(*term)? {
                    InterfaceConstantTerm::Value(value) => match self.constant_value_at(*value)?.kind() {
                        InterfaceConstantValueKind::Integer(index) => {
                            index.to_u64().and_then(|index| u32::try_from(index).ok())
                        }
                        _ => None,
                    },
                    _ => None,
                };

                if ordinal.is_none() {
                    return Err(broken_rule(
                        Rule::CarrierElementOrdinal,
                        Some(Subject::ConstantTerm(term.raw())),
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
        for outcome in contract.failure_outcomes().into_iter().flatten() {
            let effects = outcome.effects.iter().flat_map(|effects| effects.iter());
            let report = outcome.report.iter().flat_map(|report| report.iter());

            for guard in outcome
                .guard
                .into_iter()
                .chain(effects.filter_map(|effect| effect.guard))
                .chain(report.filter_map(|item| item.guard))
            {
                self.validate_exit_term(guard, inputs, false, surface)?;
            }
        }

        for outcome in contract.captured_values() {
            let effects = outcome.effects.iter().filter_map(|effect| effect.guard);
            let report = outcome.report.iter().flat_map(|report| report.iter());
            let payloads = outcome.report_payloads.iter().flat_map(|payload| payload.requirements.iter());

            for guard in outcome
                .guard
                .into_iter()
                .chain(effects)
                .chain(report.chain(payloads).filter_map(|item| item.guard))
            {
                self.validate_exit_term(guard, inputs, true, surface)?;
            }

            for support in outcome
                .carriers
                .iter()
                .filter_map(bray_symbols::DependencyWitnessCarrier::support)
            {
                for owner in support.owner_subjects() {
                    if let DependencySubjectRoot::Parameter(ordinal) = owner.subject_root()
                        && ordinal.to_index().is_none_or(|index| index >= inputs)
                    {
                        return Err(broken_rule(
                            Rule::SupportOwnerParameterOutOfRange,
                            Some(Subject::Parameter(ordinal.raw())),
                        ));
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
            if let DependencySubjectRoot::Parameter(ordinal) = destination.subject_root()
                && ordinal.to_index().is_none_or(|index| index >= inputs)
            {
                return Err(broken_rule(
                    Rule::BindingParameterOutOfRange,
                    Some(Subject::Parameter(ordinal.raw())),
                ));
            }

            for input in value.inputs() {
                self.validate_returned_input(*input, inputs, true, surface)?;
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

                            self.validate_callable_instance(call.instance, surface)?;
                        }
                    }
                    Value::Tagged(variant, _)
                        if super::surface::validate_symbol_kind(variant, surface)?
                            != bray_symbols::SymbolKind::UnionVariant =>
                    {
                        return Err(broken_rule(Rule::TaggedValueVariantKind, declaration_subject(variant)));
                    }
                    Value::Static(root)
                        if super::surface::validate_symbol_kind(root.instance().declaration(), surface)?
                            != bray_symbols::SymbolKind::Static =>
                    {
                        return Err(broken_rule(
                            Rule::StaticValueKind,
                            declaration_subject(root.instance().declaration()),
                        ));
                    }
                    _ => {}
                }
            }
        }

        Ok(())
    }

    /// Checks that a callable instance names a callable definition with its own substitution.
    pub(in crate::semantic::validation) fn validate_callable_instance(
        &self,
        instance: crate::InterfaceCallableInstanceId,
        surface: &PackageInterfaceSurface,
    ) -> Result<(), InterfaceValidationError> {
        let instance = self.callable_instance_at(instance)?;

        let substitution = self.substitution_at(instance.substitution())?;

        if !super::surface::validate_symbol_kind(&instance.definition(), surface)?.is_callable() {
            return Err(broken_rule(
                Rule::CallTargetNotCallable,
                declaration_subject(&instance.definition()),
            ));
        }

        if substitution.owner() != instance.definition() {
            return Err(broken_rule(
                Rule::SubstitutionOwner,
                declaration_subject(&instance.definition()),
            ));
        }

        Ok(())
    }
}

fn validate_captured_projection(
    projection: &DependencyProjection<crate::InterfaceIds>,
) -> Result<(), InterfaceValidationError> {
    match projection {
        DependencyProjection::AnyElement => Err(broken_rule(Rule::CapturedProjectionAnyElement, None)),
        DependencyProjection::AddressTarget => Err(broken_rule(Rule::CapturedProjectionAddressTarget, None)),
        _ => Ok(()),
    }
}
