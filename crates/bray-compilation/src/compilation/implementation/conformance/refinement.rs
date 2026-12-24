//! Checks the members that a trait refinement restates against the trait it refines.

use std::collections::BTreeMap;

use bray_diagnostics::{DiagnosticBag, DiagnosticKind, DiagnosticRelatedLocationKind};
use bray_symbols::{ExactSymbolId, SelfTypeContext, TraitCallableMemberSymbolId, TraitSymbolId, TypeData};

use super::compatibility::{CompatibilityContext, callable_is_compatible};
use super::diagnostic::conformance_diagnostic;
use super::inherited::FulfilledMember;
use super::member::{MemberKind, member_slot};
use crate::compilation::Compilation;
use crate::compilation::binder::binding_query_error;
use crate::compilation::execution_guarantees::ContractComparison;
use crate::fact::{CancellationToken, FactQueryError};

impl Compilation {
    /// Checks that each member a trait refinement restates names a callable member of the refined trait, matches its
    /// shape and promises at least as much.
    pub(in crate::compilation) fn restated_member_diagnostics(
        &self,
        refinement: TraitSymbolId,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticBag, FactQueryError> {
        let binding_context = self.binding_context(cancellation)?;
        let mut diagnostics = DiagnosticBag::new();

        let Some(refined) =
            crate::compilation::trait_refinement::refined_trait_application(&binding_context, refinement)
                .map_err(binding_query_error)?
        else {
            return Ok(diagnostics);
        };

        let symbols = self.symbol_graph()?;
        let values = self.semantic_value_store()?;

        let subject = values.intern_type(TypeData::ContextualSelf(SelfTypeContext::Trait(refinement)))?;
        let type_bindings = BTreeMap::new();
        let constant_names = BTreeMap::new();

        let compatibility = CompatibilityContext::new(
            symbols,
            binding_context.imported_symbols().map_err(binding_query_error)?,
            &binding_context,
            subject,
            refined,
            &type_bindings,
            &constant_names,
        );

        let refined_trait = values.trait_application_data(refined).definition();

        let restated_members = symbols
            .trait_symbol(refinement)
            .expect("a source trait refinement has a trait record")
            .callable_members()
            .to_vec();

        for restated in restated_members {
            cancellation.check()?;

            // A member without a name is a syntax error already.
            if symbols.member_name(restated.into()).is_none() {
                continue;
            }

            let slot = member_slot(symbols, None, restated.into(), MemberKind::Callable)?;

            let super::member::MemberSlot::Named(_, name) = &slot else {
                unreachable!("a callable member has a named slot");
            };

            let member = match binding_context
                .lookup_member(refined_trait.into(), name.as_str())
                .map_err(binding_query_error)?
            {
                bray_symbols::MemberLookupResult::Found(found) => TraitCallableMemberSymbolId::try_from_any(found),
                _ => None,
            };

            let Some(member) = member else {
                diagnostics.add(conformance_diagnostic(
                    symbols,
                    DiagnosticKind::CheckingExtraTraitFulfillment,
                    restated.into(),
                    &slot,
                    None,
                    [],
                )?);

                continue;
            };

            if let Some(mismatch) =
                callable_is_compatible(&compatibility, member.into(), restated.into(), &mut diagnostics)?
            {
                diagnostics.add(conformance_diagnostic(
                    symbols,
                    DiagnosticKind::CheckingIncompatibleTraitFulfillment,
                    restated.into(),
                    &slot,
                    Some(self.diagnostic_trait_mismatch(refinement.into(), mismatch, cancellation)?),
                    [(DiagnosticRelatedLocationKind::RequirementOrigin, member.into())],
                )?);

                continue;
            }

            let member_view = FulfilledMember::of_application(
                &binding_context,
                member.into(),
                restated.into(),
                (subject, values.trait_application_data(refined)),
            )
            .map_err(binding_query_error)?;

            let comparison = ContractComparison {
                member: member_view.as_ref(),
                ..ContractComparison::default()
            };

            let execution =
                self.execution_contract_conformance(member.into(), restated.into(), comparison, cancellation)?;

            diagnostics.add_range(execution.into_parts().1);
        }

        Ok(diagnostics)
    }
}
