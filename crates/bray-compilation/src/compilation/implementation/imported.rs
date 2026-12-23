use std::collections::BTreeSet;

use bray_binder::{BindingQueryContext, SymbolQueryProvider, can_access_symbol};
use bray_symbols::{
    AnySymbolId, GenericDeclarationTemplateQuery, GenericOwnerId, ImplementationCoherenceDomainKey,
    ImplementationRequirementKey, ImplementationSymbolId, MemberLookupResult, NameAccess, ProofOutcome, SymbolKey,
    SymbolName, SymbolQueryRequest, TraitApplicationId, TypeId,
};

use super::index::ImplementationHeader;
use crate::compilation::Compilation;
use crate::compilation::binder::{CompilationBindingContext, binding_query_error, imported_implementation};
use crate::compilation::generic_constraint::ConstraintEvidence;
use crate::compilation::{SemanticQueryContext, SemanticQueryFailure, SemanticQueryViolation, SemanticSymbolCategory};
use crate::fact::FactQueryError;

/// The trait that a use needs an implementation of.
#[derive(Clone, Copy, Debug)]
pub(in crate::compilation) enum NeededTrait<'name> {
    Application(TraitApplicationId),
    /// Any trait with a callable member of this name.
    WithMember(&'name SymbolName),
}

/// An implementation of another package that fits a type, although no `using` declaration names it.
#[derive(Clone, Copy, Debug)]
pub(in crate::compilation) struct UnimportedImplementation {
    pub(in crate::compilation) implementation: ImplementationSymbolId,
    pub(in crate::compilation) subject: TypeId,
}

impl Compilation {
    /// Returns the header of an implementation from another package, or nothing for an implementation of this one or an
    /// implementation without a trait.
    pub(super) fn imported_implementation_header(
        &self,
        context: &CompilationBindingContext<'_>,
        key: &SymbolKey,
        implementation: ImplementationSymbolId,
    ) -> Result<Option<ImplementationHeader>, FactQueryError> {
        let symbol = implementation.into_any();

        let Some(address) = context.imported_semantic_address(symbol).map_err(binding_query_error)? else {
            return Ok(None);
        };

        let imported = imported_implementation(context, address).map_err(binding_query_error)?;

        let Some(trait_application) = imported.value().trait_application() else {
            return Ok(None);
        };

        let owner = GenericOwnerId::try_new(symbol).ok_or_else(|| {
            SemanticQueryFailure::contract(
                SemanticQueryContext::Symbol(symbol),
                SemanticQueryViolation::UnexpectedSymbolKind {
                    expected: SemanticSymbolCategory::GenericOwner,
                    actual: symbol.kind(),
                },
            )
        })?;

        let generic = context
            .resolve_symbol_query(SymbolQueryRequest::<GenericDeclarationTemplateQuery>::new(owner))
            .map_err(binding_query_error)?;

        // The header keeps the key, the template and the diagnostics longer than the query results. All share their
        // contents.
        Ok(Some(ImplementationHeader::new(
            key.clone(),
            implementation,
            imported.value().subject().ty(),
            trait_application,
            generic.value().clone(),
            imported.value().target_dependencies().iter().cloned(),
            generic.diagnostics().clone(),
        )))
    }

    /// Returns the first implementation in key order that a `using` declaration could bring in for one of the subjects.
    /// `evidence` are the constraints that hold at the use.
    ///
    /// This looks at every implementation of every dependency, so only an error asks for it.
    pub(in crate::compilation) fn unimported_implementation(
        &self,
        context: &CompilationBindingContext<'_>,
        subjects: &[TypeId],
        needed: NeededTrait<'_>,
        evidence: ConstraintEvidence<'_>,
    ) -> Result<Option<UnimportedImplementation>, FactQueryError> {
        let cancellation = context.cancellation();

        let Some(imported) = context.imported_symbols().map_err(binding_query_error)? else {
            return Ok(None);
        };

        let values = context.semantic_values();
        let domain = ImplementationCoherenceDomainKey::new(self.package_identity().clone());
        let participation = self.implementation_participation_with_cancellation(domain, cancellation)?;

        let participating = participation
            .value()
            .implementations()
            .iter()
            .map(|participant| participant.implementation())
            .collect::<BTreeSet<_>>();

        let is_accessible = |symbol: AnySymbolId| {
            can_access_symbol(Some(context.symbols()), Some(imported), symbol, NameAccess::Public)
        };

        for record in imported.named_trait_implementations() {
            cancellation.check()?;

            let implementation = ImplementationSymbolId::from(record.id());

            if participating.contains(&implementation) || !is_accessible(implementation.into_any()) {
                continue;
            }

            let Some(header) = self.imported_implementation_header(context, record.key(), implementation)? else {
                continue;
            };

            let definition = values.trait_application_data(header.trait_application()).definition();

            let is_needed = match needed {
                NeededTrait::Application(application) => {
                    values.trait_application_data(application).definition() == definition
                }
                NeededTrait::WithMember(name) => matches!(
                    context.lookup_member(definition.into(), name.as_str()).map_err(binding_query_error)?,
                    MemberLookupResult::Found(member) if is_accessible(member)
                ),
            };

            if !is_needed || self.target_dependency_mismatch(header.target_dependencies())?.is_some() {
                continue;
            }

            for &subject in subjects {
                if self.header_applies(context, &header, subject, needed, evidence)? {
                    return Ok(Some(UnimportedImplementation { implementation, subject }));
                }
            }
        }

        Ok(None)
    }

    /// Whether an implementation gives a type the trait that a use needs, with its constraints.
    fn header_applies(
        &self,
        context: &CompilationBindingContext<'_>,
        header: &ImplementationHeader,
        subject: TypeId,
        needed: NeededTrait<'_>,
        evidence: ConstraintEvidence<'_>,
    ) -> Result<bool, FactQueryError> {
        let cancellation = context.cancellation();

        let matched = match needed {
            NeededTrait::Application(application) => self
                .match_implementation_header(header, subject, application, cancellation)?
                .map(|substitution| (application, substitution)),
            NeededTrait::WithMember(_) => self
                .match_implementation_subject(
                    header.implementation(),
                    header.parameters(),
                    header.subject(),
                    subject,
                    cancellation,
                )?
                .map(|substitution| {
                    context
                        .semantic_values()
                        .substitute_trait_application(header.trait_application(), substitution)
                        .map(|application| (application, substitution))
                })
                .transpose()
                .map_err(FactQueryError::SemanticValueStore)?,
        };

        let Some((application, substitution)) = matched else {
            return Ok(false);
        };

        let requirement = ImplementationRequirementKey::new(subject, application);
        let candidates = super::query::candidate_set(requirement, &[(header, substitution)]);

        let [candidate] = candidates.candidates() else {
            panic!("one matching header gives one candidate: {candidates:?}");
        };

        // Another error already says what is wrong when a constraint can't be decided.
        let outcome = self.implementation_candidate_constraint_outcome_with_evidence(
            candidate,
            evidence,
            cancellation,
            &mut bray_diagnostics::DiagnosticBag::new(),
        )?;

        Ok(outcome == ProofOutcome::Proven)
    }
}
