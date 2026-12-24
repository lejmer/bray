//! Checks the members that a trait refinement restates against the trait it refines.

use std::collections::BTreeMap;

use bray_diagnostics::{
    Diagnostic, DiagnosticBag, DiagnosticKind, DiagnosticLabel, DiagnosticLabelKind, DiagnosticNote,
    DiagnosticNoteKind, DiagnosticRelatedLocationKind, SeverityKind,
};
use bray_symbols::{
    AccessClauses, ExactSymbolId, SelfTypeContext, TraitCallableMemberSymbolId, TraitSymbolId, TypeData,
};
use bray_syntax::{SourceSyntaxNode, TraitDeclarationSyntax};

use super::compatibility::{
    CallableContractMismatch, CompatibilityContext, TraitFulfillmentMismatch, callable_is_compatible,
};
use super::diagnostic::conformance_diagnostic;
use super::inherited::FulfilledMember;
use super::member::{MemberKind, member_slot};
use crate::compilation::Compilation;
use crate::compilation::binder::{CompilationBindingContext, binding_query_error, with_declaration_root};
use crate::compilation::execution_guarantees::ContractComparison;
use crate::fact::{CancellationToken, FactQueryError};

/// Reports a refinement that names another refinement as the trait that it refines.
fn refined_refinement_diagnostic(
    context: &CompilationBindingContext<'_>,
    refinement: TraitSymbolId,
) -> Result<Diagnostic, FactQueryError> {
    let span = with_declaration_root(context, refinement.into(), |root| {
        let application = root
            .cast::<TraitDeclarationSyntax>()
            .and_then(|declaration| declaration.refined_trait_application())
            .expect("a refinement names what it refines");

        Ok(application.source().span(application.range()))
    })
    .map_err(binding_query_error)?;

    Ok(
        Diagnostic::new(DiagnosticKind::CheckingRefinementOfRefinement, SeverityKind::Error)
            .with_primary_span(span)
            .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::NamedRefinement, span))
            .with_note(DiagnosticNote::new(DiagnosticNoteKind::RefineTraitItself)),
    )
}

impl Compilation {
    /// Checks that a trait refinement refines a trait, and that each member it restates names a callable member of the
    /// refined trait, matches its shape and promises at least as much.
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
        let refined_trait = values.trait_application_data(refined).definition();

        let refines_refinement =
            crate::compilation::trait_refinement::refined_trait_application(&binding_context, refined_trait)
                .map_err(binding_query_error)?
                .is_some();

        // Nothing implements a refinement, so nothing could meet this one.
        if refines_refinement {
            diagnostics.add(refined_refinement_diagnostic(&binding_context, refinement)?);

            return Ok(diagnostics);
        }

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

        let nothing_stated = AccessClauses::default();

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
                (subject, values.trait_application_data(refined), None),
            )
            .map_err(binding_query_error)?;

            // A restated member has no body to check against the trait member's contract. Its signature has the
            // `borrows(...)` and `writes(...)` clauses that it leaves out, and it states everything else.
            let comparison = ContractComparison {
                member: member_view.as_ref(),
                stated: Some(&nothing_stated),
                ..ContractComparison::default()
            };

            let execution =
                self.execution_contract_conformance(member.into(), restated.into(), comparison, cancellation)?;

            // Only a difference in the access clauses has no diagnostic of its own.
            if !*execution.value() && !execution.diagnostics().has_errors() {
                let mismatch =
                    TraitFulfillmentMismatch::CallableContract(CallableContractMismatch::WeakerAccessClauses);

                diagnostics.add(conformance_diagnostic(
                    symbols,
                    DiagnosticKind::CheckingIncompatibleTraitFulfillment,
                    restated.into(),
                    &slot,
                    Some(self.diagnostic_trait_mismatch(refinement.into(), mismatch, cancellation)?),
                    [(DiagnosticRelatedLocationKind::RequirementOrigin, member.into())],
                )?);
            }

            diagnostics.add_range(execution.into_parts().1);
        }

        Ok(diagnostics)
    }
}
