use std::collections::BTreeMap;

use bray_bound_tree::{CallableCandidateTemplate, MemberTarget};
use bray_diagnostics::DiagnosticBag;
use bray_symbols::{
    GenericArgument, GenericConstraintsQuery, GenericParameterSymbolId, GenericTypeConstraintsQuery,
    ImplementationSelection, SatisfiedConstraint,
};

use super::super::generic_inference::InferredArguments;
use super::super::template::{
    TemplateResolution, resolve_declaration_candidate_with_arguments, resolve_open_declaration_candidate,
    resolve_open_predicate_candidate, resolve_predicate_candidate_with_arguments,
};
use super::constraints::{CandidateRejection, admit_candidate};
use crate::{
    CallableCandidate, CheckerQueryResult, CheckerRequestContext, CheckerSemanticQueryProvider, CheckerUnitView,
};

/// What the templates of a call became the last time. A unit is checked until nothing changes, and most checks give a
/// template the arguments that it had before.
#[derive(Default)]
pub(super) struct ResolvedTemplates(BTreeMap<usize, ResolvedTemplate>);

/// A template with the generic arguments that the call writes.
pub(super) struct ResolvedTemplate {
    template: CallableCandidateTemplate,
    explicit: Vec<GenericArgument>,
    /// The candidate whose other generic arguments are still open.
    pub(super) open: Option<CallableCandidate>,
    pub(super) open_diagnostics: DiagnosticBag,
    instance: Option<TemplateInstance>,
}

/// A template with all of its generic arguments.
pub(super) struct TemplateInstance {
    inferred: InferredArguments,
    member: Option<MemberTarget>,
    /// The candidate, if its constraints hold.
    pub(super) candidate: Option<CallableCandidate>,
    /// Why the candidate was left out, when that is known.
    pub(super) rejection: Option<CandidateRejection>,
    pub(super) diagnostics: DiagnosticBag,
}

impl ResolvedTemplates {
    /// Returns the template at a position among the templates of the call.
    pub(super) fn template<C>(
        &mut self,
        request: CheckerUnitView<'_, C>,
        position: usize,
        template: &CallableCandidateTemplate,
        explicit: Vec<GenericArgument>,
    ) -> CheckerQueryResult<&mut ResolvedTemplate, C::UpstreamError>
    where
        C: CheckerRequestContext + ?Sized,
    {
        let is_resolved = self
            .0
            .get(&position)
            .is_some_and(|resolved| resolved.template == *template && resolved.explicit == explicit);

        if !is_resolved {
            self.0.insert(position, ResolvedTemplate::new(request, template, explicit)?);
        }

        Ok(self.0.get_mut(&position).expect("the template was resolved above"))
    }
}

impl ResolvedTemplate {
    fn new<C>(
        request: CheckerUnitView<'_, C>,
        template: &CallableCandidateTemplate,
        explicit: Vec<GenericArgument>,
    ) -> CheckerQueryResult<Self, C::UpstreamError>
    where
        C: CheckerRequestContext + ?Sized,
    {
        let mut open_diagnostics = DiagnosticBag::new();

        let open = match template {
            // A member of `impl Owner<u32>` doesn't exist for every `Owner<T>`.
            CallableCandidateTemplate::Declaration(template) => {
                resolve_open_declaration_candidate(request, template, &explicit, &mut open_diagnostics)?
                    .and_then(TemplateResolution::resolved)
            }
            CallableCandidateTemplate::Predicate(template) => Some(resolve_open_predicate_candidate(
                request,
                template,
                &explicit,
                &mut open_diagnostics,
            )?),
            CallableCandidateTemplate::Value(_) => panic!("a value has no generic arguments"),
        };

        Ok(Self {
            // The next check compares its template with this one. Templates share their contents.
            template: template.clone(),
            explicit,
            open,
            open_diagnostics,
            instance: None,
        })
    }

    /// Returns the generic parameters whose arguments the call leaves out.
    pub(super) fn omitted_parameters(&self) -> &[GenericParameterSymbolId] {
        let generic = match &self.template {
            CallableCandidateTemplate::Declaration(template) => template.generic(),
            CallableCandidateTemplate::Predicate(template) => template.generic(),
            CallableCandidateTemplate::Value(_) => panic!("a value has no generic arguments"),
        };

        generic
            .parameters()
            .get(self.explicit.len()..)
            .expect("a call writes no more generic arguments than its callee has")
    }

    /// Returns the template with the arguments that the call leaves out. `member` is what the call selected its callee
    /// from.
    pub(super) fn instance<C>(
        &mut self,
        request: CheckerUnitView<'_, C>,
        inferred: InferredArguments,
        member: Option<&MemberTarget>,
    ) -> CheckerQueryResult<&TemplateInstance, C::UpstreamError>
    where
        C: CheckerRequestContext
            + CheckerSemanticQueryProvider<GenericConstraintsQuery>
            + CheckerSemanticQueryProvider<GenericTypeConstraintsQuery>
            + ?Sized,
    {
        let is_resolved = self
            .instance
            .as_ref()
            .is_some_and(|instance| instance.inferred == inferred && instance.member.as_ref() == member);

        if !is_resolved {
            self.instance = Some(self.resolve(request, inferred, member)?);
        }

        Ok(self.instance.as_ref().expect("the instance was resolved above"))
    }

    fn resolve<C>(
        &self,
        request: CheckerUnitView<'_, C>,
        inferred: InferredArguments,
        member: Option<&MemberTarget>,
    ) -> CheckerQueryResult<TemplateInstance, C::UpstreamError>
    where
        C: CheckerRequestContext
            + CheckerSemanticQueryProvider<GenericConstraintsQuery>
            + CheckerSemanticQueryProvider<GenericTypeConstraintsQuery>
            + ?Sized,
    {
        let mut diagnostics = DiagnosticBag::new();
        let arguments = self.explicit.iter().chain(&inferred.arguments).copied().collect();

        // The next check compares its choices with these.
        let choices: Vec<SatisfiedConstraint> = inferred.choices.clone();

        let resolved = match &self.template {
            CallableCandidateTemplate::Declaration(template) => {
                resolve_declaration_candidate_with_arguments(request, template, arguments, choices, &mut diagnostics)?
            }
            CallableCandidateTemplate::Predicate(template) => Some(resolve_predicate_candidate_with_arguments(
                request,
                template,
                arguments,
                choices,
                &mut diagnostics,
            )?),
            CallableCandidateTemplate::Value(_) => panic!("a value has no generic arguments"),
        };

        let mut admitted = Vec::new();
        let mut rejection = None;

        if let Some(candidate) = resolved.and_then(TemplateResolution::resolved) {
            let candidate = with_member_selection(request, candidate, member);

            admit_candidate(request, candidate, &mut admitted, &mut rejection, &mut diagnostics)?;
        }

        Ok(TemplateInstance {
            inferred,
            // Targets share their contents.
            member: member.cloned(),
            candidate: admitted.pop(),
            rejection,
            diagnostics,
        })
    }
}

/// Gives a candidate what the selection of its member already decided: the trait that the call dispatches through and the
/// implementation that provides the member.
pub(super) fn with_member_selection<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    candidate: CallableCandidate,
    member: Option<&bray_bound_tree::MemberTarget>,
) -> CallableCandidate {
    let Some(member) = member else {
        return candidate;
    };

    let candidate = match member.trait_dispatch() {
        Some(dispatch) => candidate.with_trait_dispatch(request.semantic_values(), dispatch),
        None => candidate,
    };

    candidate.with_implementation_selections(member.witnesses().iter().map(|witness| {
        crate::ImplementationSelectionEvidence::new(
            witness.requirement(),
            ImplementationSelection::Selected(witness.witness()),
        )
    }))
}
