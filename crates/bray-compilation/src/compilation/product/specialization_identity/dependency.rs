use super::encoding::StructuralValueEncoder;
use crate::fact::FactQueryError;
use bray_base::StableDigestHasher;
use bray_symbols::{CallablePhaseBehavior, DependencyContractTemplateId};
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

        self.value_set(data.requirements())?;

        let failures = data.failure_outcomes();

        self.digest.write_u8(u8::from(failures.is_some()));

        if let Some(failures) = failures {
            self.value_set(failures)?;
        }

        self.value_set(data.captured_values())?;
        self.value_set(data.synchronous_cleanup())?;

        self.value_set(data.effects())
    }

    pub(super) fn unordered_identities(&mut self, mut identities: Vec<[u8; 32]>) {
        identities.sort_unstable();
        self.length(identities.len());

        for identity in identities {
            self.digest.write(&identity);
        }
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

}
