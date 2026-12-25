use std::collections::BTreeMap;

use bray_binder::BindingQueryContext;
use bray_bound_tree::{
    BoundExpression, BoundExpressionId, BoundMemberSelector, BoundUnit, CheckedExpressionSemantics, SelectedOperation,
    SemanticSelection,
};
use bray_diagnostics::DiagnosticBag;
use bray_symbols::{
    AnySymbolId, CheckedConstraintKind, MemberEntry, NamedTypeSymbolId, SelfTypeContext, SymbolName, TypeData, TypeId,
};

use crate::compilation::Compilation;
use crate::compilation::binder::{CompilationBindingContext, binding_query_error};
use crate::compilation::trait_refinement::{applied_refined_trait_application, refined_trait_application};
use crate::fact::FactQueryError;

use super::super::constraint::unit_generic_constraints;
use super::super::model::OperationSite;

impl Compilation {
    /// Returns the members that the member access `expression` can select, each under the name that selects it.
    ///
    /// Candidate names come from the receiver type's members and union payload fields, the traits that the
    /// enclosing constraints name, and the trait implementations whose subject matches the receiver type. A
    /// candidate is kept only when member selection accepts its name at this access, so visibility, trait
    /// applicability and ambiguity are decided by selection itself.
    pub(in crate::compilation) fn member_access_candidates(
        &self,
        binding_context: &CompilationBindingContext<'_>,
        unit: &BoundUnit,
        expression: BoundExpressionId,
        semantics: &CheckedExpressionSemantics,
    ) -> Result<Vec<(SymbolName, AnySymbolId)>, FactQueryError> {
        let Some(BoundExpression::MemberAccess(access)) = unit.view().expression(expression) else {
            panic!("member candidates are requested for the member access {expression:?}");
        };

        let receiver = access.receiver();

        // Candidate discovery reports nothing. Selection below reproduces any diagnostic that applies.
        let mut discarded = DiagnosticBag::new();

        let Some(raw_type) =
            self.member_receiver_type(binding_context, unit, semantics.types(), receiver, &mut discarded)?
        else {
            return Ok(Vec::new());
        };

        let subjects = self.access_subject_types(binding_context, raw_type, &mut discarded)?;
        let receiver_type = *subjects.last().expect("an access has a subject");
        let mut candidates = BTreeMap::new();

        self.receiver_type_members(binding_context, receiver_type, &mut candidates)?;

        if let TypeData::TypeParameter(_) = binding_context.semantic_values().type_data(receiver_type) {
            for constraint in unit_generic_constraints(binding_context, unit.key(), &mut discarded)? {
                if let CheckedConstraintKind::TraitSatisfaction { subject, application } = constraint.kind()
                    && subject == receiver_type
                {
                    let definition = binding_context
                        .semantic_values()
                        .trait_application_data(application)
                        .definition();

                    add_members(
                        &mut candidates,
                        binding_context.members(definition.into()).map_err(binding_query_error)?,
                    );
                }
            }
        }

        self.implemented_trait_members(binding_context, &subjects, &mut candidates)?;

        let site = OperationSite::new(binding_context, unit, expression);
        let mut accepted = Vec::new();

        for (name, candidate) in candidates {
            let selector = BoundMemberSelector::Name(name.clone());

            let Some(resolution) =
                self.resolve_member_selector(&site, semantics, receiver, Some(&selector), &mut DiagnosticBag::new())?
            else {
                continue;
            };

            let member = match resolution.selection() {
                Some(SemanticSelection::Operation(SelectedOperation::Member(target))) => target.member(),
                _ => candidate,
            };

            accepted.push((name, member));
        }

        Ok(accepted)
    }

    /// Adds the members that the receiver type itself declares or that a trait view or trait body exposes.
    fn receiver_type_members(
        &self,
        binding_context: &CompilationBindingContext<'_>,
        receiver_type: TypeId,
        candidates: &mut BTreeMap<SymbolName, AnySymbolId>,
    ) -> Result<(), FactQueryError> {
        let values = binding_context.semantic_values();

        let definition = match values.type_data(receiver_type) {
            TypeData::TraitView(application) => {
                let implemented = applied_refined_trait_application(binding_context, *application)
                    .map_err(binding_query_error)?
                    .unwrap_or(*application);

                let definition = values.trait_application_data(implemented).definition();

                add_members(
                    candidates,
                    binding_context.members(definition.into()).map_err(binding_query_error)?,
                );

                return Ok(());
            }
            TypeData::ContextualSelf(SelfTypeContext::Trait(definition)) => {
                add_members(
                    candidates,
                    binding_context.members((*definition).into()).map_err(binding_query_error)?,
                );

                // Inside a refinement, the members of the refined trait have their names too.
                if let Some(refined) =
                    refined_trait_application(binding_context, *definition).map_err(binding_query_error)?
                {
                    let refined = values.trait_application_data(refined).definition();

                    add_members(
                        candidates,
                        binding_context.members(refined.into()).map_err(binding_query_error)?,
                    );
                }

                return Ok(());
            }
            TypeData::Named { definition, .. } => *definition,
            TypeData::Array { .. } | TypeData::Slice(_) => {
                self.compiler_provided_surface(binding_context, "SequenceSurface")?.0
            }
            TypeData::Nullable(_) => self.compiler_provided_surface(binding_context, "NullableSurface")?.0,
            _ => return Ok(()),
        };

        let surface = binding_context
            .type_associated_surface(definition)
            .map_err(binding_query_error)?;

        for member in surface.value().members() {
            if let Some(entry) = member.entry() {
                candidates.entry(entry.name().clone()).or_insert(entry.id());
            }
        }

        if let NamedTypeSymbolId::Union(union) = definition {
            let record = binding_context
                .union(union)
                .map_err(binding_query_error)?
                .expect("checked union type retains its declaration");

            for variant in record.variants() {
                add_members(
                    candidates,
                    binding_context.members((*variant).into()).map_err(binding_query_error)?,
                );
            }
        }

        Ok(())
    }

    /// Adds the members of every trait whose implementation header matches one of the receiver types.
    fn implemented_trait_members(
        &self,
        binding_context: &CompilationBindingContext<'_>,
        receiver_types: &[TypeId],
        candidates: &mut BTreeMap<SymbolName, AnySymbolId>,
    ) -> Result<(), FactQueryError> {
        let index = self.implementation_header_index(binding_context.cancellation())?;
        let values = binding_context.semantic_values();

        for header in index.value().headers() {
            for receiver_type in receiver_types.iter().copied() {
                let matched = self.match_implementation_subject(
                    header.implementation(),
                    header.parameters(),
                    header.subject(),
                    receiver_type,
                    binding_context.cancellation(),
                )?;

                if matched.is_some() {
                    let definition = values.trait_application_data(header.trait_application()).definition();

                    add_members(
                        candidates,
                        binding_context.members(definition.into()).map_err(binding_query_error)?,
                    );

                    break;
                }
            }
        }

        Ok(())
    }
}

fn add_members(candidates: &mut BTreeMap<SymbolName, AnySymbolId>, entries: &[MemberEntry<AnySymbolId>]) {
    for entry in entries {
        candidates.entry(entry.name().clone()).or_insert(entry.id());
    }
}
