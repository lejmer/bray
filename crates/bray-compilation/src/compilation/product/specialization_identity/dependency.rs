use super::encoding::StructuralValueEncoder;
use crate::fact::FactQueryError;
use bray_base::StableDigestHasher;
use bray_symbols::DependencyContractTemplateId;
use std::hash::Hasher;

impl StructuralValueEncoder<'_, '_> {
    pub(super) fn dependency_contract(
        &mut self,
        id: DependencyContractTemplateId,
    ) -> Result<(), FactQueryError> {
        self.value(self.values.dependency_contract_template_data(id))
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
