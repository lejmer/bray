use bray_symbols::{DependencyOwnedResult, DependencyMutationKind, DependencyStorageEffect};
use super::encoding::StructuralValueEncoder;
use crate::fact::FactQueryError;
use bray_base::StableDigestHasher;
use bray_symbols::{
    CallablePhaseBehavior, DependencyContractTemplateId, DependencyGuard, DependencyProjection,
    DependencyRequirement, DependencySubject, DependencySubjectRoot,
};
use std::hash::Hasher;

impl StructuralValueEncoder<'_, '_> {
    pub(super) fn callable_phase_behavior(
        &mut self,
        behavior: &CallablePhaseBehavior,
    ) -> Result<(), FactQueryError> {
        for predicates in [
            behavior.predicate_requirements(),
            behavior.predicate_guarantees(),
        ] {
            self.predicate_summaries(predicates)?;
        }

        self.length(behavior.execution_properties().len());

        for property in behavior.execution_properties() {
            self.tag(match property {
                bray_symbols::ExecutionProperty::Pure => 0,
                bray_symbols::ExecutionProperty::Total => 1,
            });
        }

        let mut domains = Vec::with_capacity(behavior.execution_domains().len());

        for domain in behavior.execution_domains() {
            let mut encoder = StructuralValueEncoder {
                values: self.values,
                binding_context: self.binding_context,
                digest: StableDigestHasher::new(),
                allow_static_address: self.allow_static_address,
            };

            encoder.predicate_summaries(&domain.entry)?;
            encoder.length(domain.properties.len());

            for property in &*domain.properties {
                encoder.tag(match property {
                    bray_symbols::ExecutionProperty::Pure => 0,
                    bray_symbols::ExecutionProperty::Total => 1,
                });
            }

            domains.push(encoder.digest.finalize());
        }

        self.unordered_identities(domains);

        self.length(behavior.effects().len());

        for requirement in behavior.effects() {
            self.symbol(requirement.declaration())?;
        }

        self.length(behavior.capabilities().len());

        for requirement in behavior.capabilities() {
            self.symbol(requirement.declaration())?;
        }

        self.length(behavior.trusted_capabilities().len());

        for requirement in behavior.trusted_capabilities() {
            self.ordinal(requirement.ordinal());
            self.symbol(requirement.capability().into())?;
        }

        self.length(behavior.execution_requirements().len());

        for requirement in behavior.execution_requirements() {
            self.symbol(requirement.declaration())?;
        }

        self.length(behavior.lifecycle_obligations().len());

        for obligation in behavior.lifecycle_obligations() {
            self.lifecycle_obligation(*obligation);
        }

        self.dependency_contract(behavior.dependency_contract())?;
        self.current_run_cancellation(behavior.current_run_cancellation());
        self.tag(u8::from(behavior.may_unwind()));

        let cleanup = behavior
            .receiver_cleanup()
            .iter()
            .map(|ty| Self::type_identity(self.values, self.binding_context, *ty))
            .collect::<Result<Vec<_>, _>>()?;

        self.unordered_identities(cleanup);

        Ok(())
    }

    fn predicate_summaries(
        &mut self,
        predicates: &[bray_symbols::PredicateSemanticSummary],
    ) -> Result<(), FactQueryError> {
        let mut identities = Vec::with_capacity(predicates.len());

        for predicate in predicates {
            let mut encoder = StructuralValueEncoder {
                values: self.values,
                binding_context: self.binding_context,
                digest: StableDigestHasher::new(),
                allow_static_address: self.allow_static_address,
            };

            encoder.tag(match predicate.domain() {
                bray_symbols::PredicateDomain::Value => 0,
                bray_symbols::PredicateDomain::Trusted => 1,
                bray_symbols::PredicateDomain::Execution => 2,
            });

            encoder.dependency_contract(predicate.dependency_contract())?;
            encoder.tag(u8::from(predicate.condition().is_some()));

            if let Some(condition) = predicate.condition() {
                encoder.constant_term(condition)?;
            }

            identities.push(encoder.digest.finalize());
        }

        self.unordered_identities(identities);

        Ok(())
    }

    pub(super) fn dependency_contract(
        &mut self,
        id: DependencyContractTemplateId,
    ) -> Result<(), FactQueryError> {
        let data = self.values.dependency_contract_template_data(id);

        self.digest.write_u8(u8::from(data.normal_completion()));

        self.dependency_requirements(data.requirements())?;

        let failures = data.failure_outcomes();

        self.digest.write_u8(u8::from(failures.is_some()));

        if let Some(failures) = failures {
            self.dependency_set(failures, Self::dependency_failure_outcome)?;
        }

        self.dependency_set(data.captured_values(), Self::dependency_captured_binding)?;

        self.dependency_set(data.synchronous_cleanup(), Self::dependency_requirement)?;

        self.dependency_set(data.effects(), Self::dependency_effect)
    }

    pub(in crate::compilation) fn dependency_owned_result(
        &mut self,
        result: &bray_symbols::DependencyOwnedResult,
    ) -> Result<(), FactQueryError> {

        match result {
            DependencyOwnedResult::Case { condition, result } => {
                self.tag(3);
                self.constant_term(*condition)?;

                self.dependency_owned_result(result)
            }
            DependencyOwnedResult::Transfer(transfer) => {
                self.tag(0);

                self.dependency_owned_transfer(transfer)
            }
            DependencyOwnedResult::All(values) | DependencyOwnedResult::Choice(values) => {
                self.tag(if matches!(result, DependencyOwnedResult::All(_)) {
                    1
                } else {
                    2
                });

                self.dependency_set(values, Self::dependency_owned_result)
            }
        }
    }

    fn dependency_optional_report(&mut self, requirements: Option<&[bray_symbols::DependencyRequirement]>)
        -> Result<(), FactQueryError> {
        self.digest.write_u8(u8::from(requirements.is_some()));
        if let Some(requirements) = requirements { self.dependency_requirements(requirements)?; }

        Ok(())
    }

    pub(in crate::compilation) fn dependency_failure_outcome(&mut self, row: &bray_symbols::CapturedFailureOutcome) -> Result<(), FactQueryError> {
        self.digest.write_u8(row.kind.map_or(0, |kind| kind as u8));
        self.digest.write_u8(u8::from(row.guard.is_some()));
        if let Some(guard) = row.guard { self.constant_term(guard)?; }

        self.dependency_optional_report(row.report.as_deref())?;
        self.dependency_optional_effects(row.effects.as_deref())?;
        self.dependency_optional_effects(row.cell_changes.as_deref())?;
        self.dependency_set(&row.references, Self::dependency_borrow)?;
        self.dependency_set(&row.stored_values, Self::dependency_stored_value)?;

        self.dependency_set(&row.writes, Self::dependency_captured_write)
    }

    pub(in crate::compilation) fn dependency_captured_binding(&mut self, binding: &bray_symbols::CapturedValueOutcome) -> Result<(), FactQueryError> {
        self.dependency_optional_report(binding.report.as_deref())?;

        self.dependency_set(&binding.report_payloads, |encoder, payload| {
            encoder.dependency_subject(&payload.destination)?;
            encoder.tag(u8::from(payload.complete));

            encoder.dependency_requirements(&payload.requirements)
        })?;

        self.dependency_set(&binding.effects, Self::dependency_effect)?;
        self.dependency_optional_effects(binding.cell_changes.as_deref())?;
        self.dependency_owned_result(&binding.ownership)?;
        self.dependency_set(&binding.carriers, Self::dependency_carrier)?;
        self.dependency_set(&binding.references, Self::dependency_borrow)?;
        self.dependency_set(&binding.stored_values, Self::dependency_stored_value)?;
        self.dependency_set(&binding.inactive_payloads, Self::dependency_subject)?;

        match binding.guard {
            Some(guard) => { self.tag(1); self.constant_term(guard)?; }
            None => self.tag(0),
        }

        self.dependency_set(&binding.bindings, Self::dependency_captured_write)
    }

    pub(in crate::compilation) fn dependency_captured_write(&mut self,
        (destination, value): &(bray_symbols::DependencySubject, bray_symbols::CapturedValueTemplate),
    ) -> Result<(), FactQueryError> {
        self.dependency_subject(destination)?;

        self.dependency_captured_value(value)
    }

    fn dependency_optional_effects(&mut self, effects: Option<&[bray_symbols::DependencyStorageEffect]>) -> Result<(), FactQueryError> {
        self.tag(u8::from(effects.is_some()));
        if let Some(effects) = effects { self.dependency_set(effects, Self::dependency_effect)?; }

        Ok(())
    }

    fn dependency_captured_value(&mut self, value: &bray_symbols::CapturedValueTemplate) -> Result<(), FactQueryError> {
        use bray_symbols::{CapturedValueOperation as Op, CapturedValueTemplate as Value};

        match value {
            Value::Input(input) => { self.tag(0); self.constant_term(*input)?; }
            Value::Data(input) => { self.tag(4); self.constant_term(*input)?; }
            Value::Static(root) => { self.tag(5); super::content::static_reference(self, root)?; }
            Value::Deferred { alternatives, unknown } => {
                self.tag(6);
                self.tag(u8::from(*unknown));
                self.length(alternatives.len());

                for alternative in alternatives.iter() {
                    self.tag(u8::from(alternative.guard.is_some()));

                    if let Some(guard) = alternative.guard { self.constant_term(guard)?; }

                    self.tag(u8::from(alternative.call.is_some()));

                    if let Some(call) = &alternative.call {
                        self.callable_instance(call.instance)?;
                        self.ty(call.signature)?;
                        self.tag(u8::from(call.receiver.is_some()));

                        if let Some(receiver) = call.receiver { self.ty(receiver)?; }

                        self.tag(u8::from(call.requirement.is_some()));

                        if let Some(r) = call.requirement {
                            self.ty(r.subject())?;
                            self.trait_application(r.trait_application())?;
                        }

                        self.tag(u8::from(call.dispatch.is_some()));
                        if let Some(dispatch) = call.dispatch { self.implementation_instance(dispatch)?; }
                        self.length(call.witnesses.len());

                        for witness in &*call.witnesses { self.implementation_instance(*witness)?; }
                    }

                    self.length(alternative.captures.len());
                    self.length(alternative.owned_inputs.len());

                    for ordinal in alternative.owned_inputs.iter() { self.ordinal(*ordinal); }

                    for value in alternative.captures.iter() { self.dependency_captured_value(value)?; }
                }
            }
            Value::Unknown => self.tag(1),
            Value::Tagged(variant, payload) => {
                self.tag(7);
                self.symbol((*variant).into())?;
                self.dependency_captured_value(payload)?;
            }
            Value::Operation(operation, values) => {
                self.tag(2);

                self.tag(match operation { Op::Select(_) => 0, Op::EmptyPrefix => 1, Op::Append => 2,
                    Op::Last => 3, Op::Remainder => 4, Op::Read => 5, Op::Reference => 6, Op::Owned => 7, Op::Scalar => 8, Op::OwningStorage(_) => 9, Op::Add => 10, Op::Subtract => 11, Op::Inline => 12, Op::Present => 13 });

                if let Op::Select(field) | Op::OwningStorage(field) = operation { self.dependency_projections(&[*field])?; }

                self.length(values.len());

                for value in values.iter() { self.dependency_captured_value(value)?; }
            }
            Value::Aggregate { base, fields } => {
                self.tag(3);
                self.dependency_captured_value(base)?;

                self.dependency_set(fields, |encoder, (field, value)| {
                    encoder.dependency_projections(&[*field])?;

                    encoder.dependency_captured_value(value)
                })?;
            }
        }

        Ok(())
    }

    pub(in crate::compilation) fn dependency_stored_value(
        &mut self, stored: &bray_symbols::DependencyStoredValue,
    ) -> Result<(), FactQueryError> {
        self.dependency_stored_value_path(stored.destination())?;
        self.boolean(stored.is_complete());

        self.dependency_set(stored.sources(), Self::dependency_stored_value_path)
    }

    pub(in crate::compilation) fn dependency_stored_value_path(
        &mut self, path: &bray_symbols::DependencyStoredValuePath,
    ) -> Result<(), FactQueryError> {
        self.dependency_subject(path.subject())?;
        self.digest.write_u32(path.dereferences());

        Ok(())
    }

    pub(in crate::compilation) fn dependency_borrow(
        &mut self,
        relation: &bray_symbols::DependencyBorrowRelation,
    ) -> Result<(), FactQueryError> {
        self.boolean(relation.entry().is_some());
        self.boolean(relation.allocation().is_some());
        self.boolean(relation.is_empty_reference());
        self.boolean(relation.is_backing_region());
        self.boolean(relation.is_no_payload());

        if let Some(entry) = relation.source_subject() {
            self.dependency_subject(entry)?;
        }

        self.dependency_subject(relation.exit())?;
        self.digest.write_u32(relation.dereferences());

        self.tag(match relation.provenance() {
            bray_symbols::DependencyReferenceProvenance::Exact => 1,
            bray_symbols::DependencyReferenceProvenance::Alternatives => 2,
            bray_symbols::DependencyReferenceProvenance::InputRegions => 3,
        });

        self.dependency_projections(relation.target_projections())?;

        self.tag(match relation.kind() {
            bray_symbols::DependencyReferenceKind::Borrow => 1,
            bray_symbols::DependencyReferenceKind::Address => 2,
        });

        Ok(())
    }

    pub(in crate::compilation) fn dependency_owned_transfer(
        &mut self,
        transfer: &bray_symbols::DependencyOwnedTransfer,
    ) -> Result<(), FactQueryError> {
        self.constant_term(transfer.input())?;
        self.boolean(transfer.condition().is_some());

        if let Some(condition) = transfer.condition() {
            self.constant_term(condition)?;
        }

        self.length(transfer.output().len());

        for projection in transfer.output() {
            self.constant_projection_kind(*projection)?;
        }

        self.dependency_value_preservation(transfer.preservation())
    }

    fn dependency_value_preservation(
        &mut self,
        preservation: &bray_symbols::DependencyValuePreservation<bray_symbols::ConstantProjectionKind>,
    ) -> Result<(), FactQueryError> {
        self.boolean(preservation.preserves_value());

        // Selector symbols have structural identities independent of interning order.
        let children = preservation.children().iter().collect::<Vec<_>>();

        self.dependency_set(&children, |encoder, (projection, child)| {
            encoder.constant_projection_kind(**projection)?;

            encoder.dependency_value_preservation(child)
        })
    }

    pub(in crate::compilation) fn dependency_carrier(
        &mut self,
        carrier: &bray_symbols::DependencyWitnessCarrier,
    ) -> Result<(), FactQueryError> {
        self.constant_term(carrier.guarantee())?;
        self.tag(u8::from(carrier.support().is_some()));

        if let Some(support) = carrier.support() {
            let owners = support.owners().iter().collect::<Vec<_>>();
            let addresses = support.addresses().iter().collect::<Vec<_>>();

            self.dependency_set(&owners, |encoder, owner| encoder.dependency_subject(owner))?;

            self.dependency_set(&addresses, |encoder, (descriptor, owners)| {
                encoder.constant_term(**descriptor)?;

                let owners = owners.iter().collect::<Vec<_>>();

                encoder.dependency_set(&owners, |encoder, owner| encoder.dependency_subject(owner))
            })?;
        }

        self.dependency_projections(carrier.path())
    }

    pub(in crate::compilation) fn dependency_effect(
        &mut self,
        effect: &bray_symbols::DependencyStorageEffect,
    ) -> Result<(), FactQueryError> {

        let (kind, access_type) = match effect {
            DependencyStorageEffect::OrderedRetirement { retirement, discharged } => {
                self.tag(10);
                self.dependency_effect(retirement)?;

                return self.dependency_set(discharged, Self::dependency_effect);
            }
            DependencyStorageEffect::Invocation(invocation) => {
                self.tag(11);
                self.callable_instance(invocation.callable)?;
                self.ty(invocation.requirement.subject())?;
                self.trait_application(invocation.requirement.trait_application())?;

                return self.dependency_set(&invocation.inputs, |encoder, (root, routes)| {
                    encoder.dependency_subject(root)?;

                    encoder.dependency_set(routes, Self::dependency_effect)
                });
            }
            DependencyStorageEffect::UnboundedMutation { kind, access_type, ambient } => {
                self.tag(7);
                self.tag(u8::from(*ambient));

                (kind, access_type)
            }
            DependencyStorageEffect::Atomic => {
                self.tag(4);

                return Ok(());
            }
            DependencyStorageEffect::Escape => {
                self.tag(5);

                return Ok(());
            }
            DependencyStorageEffect::Ambient => {
                self.tag(6);

                return Ok(());
            }
            DependencyStorageEffect::Unknown => {
                self.tag(0);

                return Ok(());
            }
            DependencyStorageEffect::Direct { addressed, subject, kind, access_type } => {
                self.tag(if *addressed { 1 } else { 8 });
                self.dependency_subject(subject)?;

                (kind, access_type)
            }
            DependencyStorageEffect::Indirect { addressed, reads,
                reference,
                projections,
                kind,
                access_type,
            } => {
                self.tag(if *addressed { 2 } else { 9 });
                self.dependency_subject(reference)?;
                self.length(reads.len());
                for index in reads.iter() { self.ordinal(bray_symbols::SymbolOrdinal::new(*index)); }
                self.dependency_projections(projections)?;

                (kind, access_type)
            }
        };

        self.tag(u8::from(access_type.is_some()));

        if let Some(ty) = access_type { self.ty(*ty)?; }

        self.tag(match kind {
            DependencyMutationKind::Write => 1,
            DependencyMutationKind::Consume => 2,
            DependencyMutationKind::Retire => 3,
            DependencyMutationKind::Atomic => 4,
            DependencyMutationKind::Replace(_) => 5,
            DependencyMutationKind::Clear => 6,
            DependencyMutationKind::Escape => 7,
            DependencyMutationKind::Cleanup(_) => 8,
            DependencyMutationKind::Dispose(_) => 9,
            DependencyMutationKind::Discharge(_) => 10,
            DependencyMutationKind::DisposeCaptured { include_inline: false, .. } => 11,
            DependencyMutationKind::DisposeCaptured { include_inline: true, .. } => 12,
        });

        if let Some(&ty) = kind.cleanup_type().or(match &kind {
            DependencyMutationKind::Replace(ty) | DependencyMutationKind::Discharge(ty) => Some(ty),
            _ => None,
        }) {
            self.ty(ty)?;
        }

        Ok(())
    }

    pub(super) fn unordered_identities(&mut self, mut identities: Vec<[u8; 32]>) {
        identities.sort_unstable();
        self.length(identities.len());

        for identity in identities {
            self.digest.write(&identity);
        }
    }

    fn dependency_requirements(
        &mut self,
        requirements: &[DependencyRequirement],
    ) -> Result<(), FactQueryError> {
        self.dependency_set(requirements, Self::dependency_requirement)
    }

    fn dependency_set<T>(
        &mut self,
        items: &[T],
        encode: impl Fn(&mut Self, &T) -> Result<(), FactQueryError>,
    ) -> Result<(), FactQueryError> {
        let identities = items
            .iter()
            .map(|item| self.item_identity(item, &encode))
            .collect::<Result<Vec<_>, _>>()?;

        self.unordered_identities(identities);

        Ok(())
    }

    pub(super) fn item_identity<T>(
        &self,
        item: &T,
        encode: impl FnOnce(&mut Self, &T) -> Result<(), FactQueryError>,
    ) -> Result<[u8; 32], FactQueryError> {
        let mut encoder = Self {
            values: self.values,
            binding_context: self.binding_context,
            digest: StableDigestHasher::new(),
            allow_static_address: self.allow_static_address,
        };

        encode(&mut encoder, item)?;

        Ok(encoder.digest.finalize())
    }

    pub(in crate::compilation) fn dependency_requirement(
        &mut self,
        requirement: &DependencyRequirement,
    ) -> Result<(), FactQueryError> {
        match requirement {
            DependencyRequirement::CleanupDependencies { ty, requirements } => {
                self.tag(9);
                self.ty(*ty)?;
                self.length(requirements.len());

                for nested in requirements.iter() {
                    self.dependency_requirement(nested)?;
                }
            }
            DependencyRequirement::SynchronousCleanup(ty) => {
                self.tag(6);
                self.ty(*ty)?;
            }
            DependencyRequirement::SynchronousInputCleanup { subject, ty } => {
                self.tag(10);
                self.dependency_subject(subject)?;
                self.ty(*ty)?;
            }
            DependencyRequirement::FinalizerBodyCleanup(ty) => {
                self.tag(7);
                self.ty(*ty)?;
            }
            DependencyRequirement::DefaultCleanup {
                provider,
                substitution,
                contextual_self,
            } => {
                self.tag(8);
                self.symbol(provider.symbol())?;
                self.substitution(*substitution)?;
                self.tag(u8::from(contextual_self.is_some()));

                if let Some((context, subject)) = contextual_self {
                    self.symbol(context.symbol())?;
                    self.ty(*subject)?;
                }
            }
            DependencyRequirement::Variable { depth, ordinal } => {
                self.tag(4);
                self.length(*depth as usize);
                self.length(ordinal.raw() as usize);
            }
            DependencyRequirement::FixedPoint {
                definitions,
                result,
            } => {
                self.tag(5);
                self.length(definitions.len());

                for requirements in definitions
                    .iter()
                    .map(|definition| definition.as_ref())
                    .chain([result.as_ref()])
                {
                    self.dependency_requirements(requirements)?;
                }
            }
            DependencyRequirement::ResultCall {
                output,
                callable,
                requirement,
                inputs,
            } => {
                self.tag(if requirement.is_some() { 2 } else { 3 });

                self.tag(match output {
                    bray_symbols::DependencyCallOutput::Value => 0,
                    bray_symbols::DependencyCallOutput::CompletionReport => 1,
                    bray_symbols::DependencyCallOutput::AbnormalReport => 2,
                    bray_symbols::DependencyCallOutput::SynchronousCleanup => 3,
                });

                self.callable_instance(*callable)?;

                if let Some(requirement) = requirement {
                    self.ty(requirement.subject())?;
                    self.trait_application(requirement.trait_application())?;
                }

                self.dependency_call_inputs(inputs)?;
            }
            DependencyRequirement::Direct { subject, kind } => {
                self.tag(0);
                self.dependency_subject(subject)?;
                self.dependency_requirement_kind(*kind);
            }
            DependencyRequirement::Guarded(guarded) => {
                self.tag(1);
                self.dependency_guard(guarded.guard())?;
                self.dependency_requirements(guarded.requirements())?;
            }
        }

        Ok(())
    }

    fn dependency_call_inputs(
        &mut self,
        inputs: &[bray_symbols::DependencyCallInput],
    ) -> Result<(), FactQueryError> {
        self.length(inputs.len());

        for input in inputs {
            self.dependency_subject(&DependencySubject::root(input.root()))?;

            for requirements in [input.values(), input.storage()] {
                self.dependency_requirements(requirements)?;
            }
        }

        Ok(())
    }

    fn dependency_guard(&mut self, guard: &DependencyGuard) -> Result<(), FactQueryError> {
        match guard {
            DependencyGuard::NullablePresent(subject) => {
                self.tag(0);
                self.dependency_subject(subject)?;
            }
            DependencyGuard::ActiveUnionVariant { subject, variant } => {
                self.tag(1);
                self.dependency_subject(subject)?;
                self.symbol((*variant).into())?;
            }
        }

        Ok(())
    }

    pub(in crate::compilation) fn dependency_subject(&mut self, subject: &DependencySubject) -> Result<(), FactQueryError> {
        match subject.subject_root() {
            DependencySubjectRoot::Receiver => self.tag(0),
            DependencySubjectRoot::Parameter(ordinal) => {
                self.tag(1);
                self.ordinal(ordinal);
            }
            DependencySubjectRoot::Result => self.tag(2),
            DependencySubjectRoot::EvaluationStorage => self.tag(7),
            DependencySubjectRoot::ScopedCapability(ordinal) => {
                self.tag(3);
                self.ordinal(ordinal);
            }
            DependencySubjectRoot::ImplementationWitness(instance) => {
                self.tag(4);
                self.implementation_instance(instance)?;
            }
            DependencySubjectRoot::ImplementationRequirement(requirement) => {
                self.tag(8);
                self.ty(requirement.subject())?;
                self.trait_application(requirement.trait_application())?;
            }
            DependencySubjectRoot::ProductStatic(id) => {
                self.tag(5);
                self.symbol(id.into())?;
            }
            DependencySubjectRoot::ExactThreadStatic(id) => {
                self.tag(6);
                self.symbol(id.into())?;
            }
            DependencySubjectRoot::StaticInstance(reference, duration) => {
                self.tag(match duration {
                    bray_symbols::StaticStorageDuration::Product => 9,
                    bray_symbols::StaticStorageDuration::ExactThread => 10,
                });

                let reference = self.values.static_reference(reference);

                super::content::static_reference(self, &reference)?;
            }
        }

        self.dependency_projections(subject.projections())
    }

    fn dependency_projections(
        &mut self,
        projections: &[DependencyProjection],
    ) -> Result<(), FactQueryError> {
        self.length(projections.len());

        for projection in projections {
            match projection {
                DependencyProjection::ProductField(field) => {
                    self.tag(0);
                    self.symbol((*field).into())?;
                }
                DependencyProjection::TupleElement(ordinal) => {
                    self.tag(1);
                    self.ordinal(*ordinal);
                }
                DependencyProjection::Element(index) => {
                    self.tag(2);
                    self.constant_term(*index)?;
                }
                DependencyProjection::NullableValue => self.tag(3),
                DependencyProjection::UnionPayloadField(field) => {
                    self.tag(4);
                    self.symbol((*field).into())?;
                }
                DependencyProjection::OwnedTarget => self.tag(5),
                DependencyProjection::UninitPayload => self.tag(6),
                DependencyProjection::AnyElement => self.tag(7),
                DependencyProjection::AddressTarget => self.tag(8),
            }
        }

        Ok(())
    }
}
