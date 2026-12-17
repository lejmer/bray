use bray_checker::TrustedCallContract;
use bray_diagnostics::DiagnosticBag;

use crate::compilation::Compilation;
use crate::fact::{CancellationToken, FactQueryError};

impl Compilation {
    pub(in crate::compilation) fn classify_trusted_completion(
        &self,
        contract: &mut TrustedCallContract,
        cancellation: &CancellationToken,
        diagnostics: &mut DiagnosticBag,
    ) -> Result<(), FactQueryError> {
        if !contract.guarantees.is_empty() {
            let (witness_subjects, address_subjects) =
                self.trusted_predicate_subjects(&contract.guarantees, cancellation, diagnostics)?;

            contract.witness_subjects = witness_subjects;
            contract.address_subjects = address_subjects;
        }

        Ok(())
    }
}
