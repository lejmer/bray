use bray_binder::{BindingQueryContext, SymbolQueryProvider};
use bray_bound_tree::{
    BoundExpressionId, BoundMemberSelector, BoundStructuredExpression, BoundUnit, CheckedExpressionTypes, MemberTarget,
    SelectedOperation, SelectedTraitView, TraitViewDispatch,
};
use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticBag, DiagnosticId, DiagnosticKind, DiagnosticLabel, DiagnosticLabelKind,
    DiagnosticNote, DiagnosticNoteKind, DiagnosticSelectionKind, SeverityKind,
};
use bray_source::SourceSpan;
use bray_symbols::{
    ExactSymbolId, ImplementationRequirementKey, ImplementationSelection, MemberLookupResult, SelfTypeContext,
    SemanticValueStore, TraitApplicationId, TraitCallableMemberSymbolId, TypeData, TypeId,
};

use super::super::Compilation;
use super::super::binder::{CompilationBindingContext, binding_query_error};
use super::constraint::{constraint_evidence, unit_generic_constraints};
use super::model::OperationSite;
use super::model::{OperationSubject, SemanticResolution};
use super::signature::{member_callable_signature, substitute_callable_self};
use crate::compilation::trait_refinement::{ViewedMethod, viewed_trait};
use crate::fact::FactQueryError;

/// Returns whether a type is unresolved, or a borrow or a box of an unresolved type. Another error already says why.
pub(super) fn is_unresolved(values: &SemanticValueStore, ty: TypeId) -> bool {
    let mut pending = vec![ty];

    while let Some(ty) = pending.pop() {
        match values.type_data(ty) {
            TypeData::Error => return true,
            TypeData::Borrow { target, .. } => pending.push(*target),
            TypeData::OwnedIndirection { storage, target } => pending.extend([*storage, *target]),
            _ => {}
        }
    }

    false
}

impl Compilation {
    pub(super) fn resolve_trait_view_borrow(
        &self,
        key: &OperationSubject,
        context: &CompilationBindingContext<'_>,
        unit: &BoundUnit,
        types: &CheckedExpressionTypes,
        borrow: &BoundStructuredExpression,
        diagnostics: &mut DiagnosticBag,
    ) -> Result<Option<SemanticResolution>, FactQueryError> {
        let Some(result) = types.expression(key.expression()).filter(|ty| !ty.is_recovered()) else {
            return Ok(None);
        };

        let result_type = result.ty();
        let values = context.semantic_values();
        let result = values.type_data(result_type);

        let TypeData::Borrow { target, .. } = result else {
            return Ok(None);
        };

        let view = *target;

        if !matches!(values.type_data(view), TypeData::TraitView(_)) {
            return Ok(None);
        }

        let [operand] = borrow.operands() else {
            panic!("checked view formation retains one borrowed operand");
        };

        let Some(subject) = types.expression(*operand).filter(|ty| !ty.is_recovered()) else {
            return Ok(None);
        };

        let subject = subject.ty();

        // A borrow of what a view shows is the same view again.
        if subject == view {
            return Ok(None);
        }

        let site = OperationSite::new(context, unit, key.expression());
        let view = self.select_trait_view(&site, subject, view, result_type, diagnostics)?;

        Ok(view.map(|view| {
            SemanticResolution::new(key.expression(), result_type, [], Some(SelectedOperation::TraitView(view)))
        }))
    }

    /// Selects what a value of type `subject` needs to be used through the trait view `view`, where `result_type` is
    /// the type of the borrow or the box of the view.
    pub(super) fn select_trait_view(
        &self,
        site: &OperationSite<'_, '_>,
        subject: TypeId,
        view: TypeId,
        result_type: TypeId,
        diagnostics: &mut DiagnosticBag,
    ) -> Result<Option<SelectedTraitView>, FactQueryError> {
        let context = site.binding_context;
        let unit = site.unit;
        let values = context.semantic_values();

        let TypeData::TraitView(application) = values.type_data(view) else {
            panic!("a trait view has the type of a view: {view:?}");
        };

        if is_unresolved(values, subject) {
            return Ok(None);
        }

        let viewed = viewed_trait(context, *application)?;
        let requirement = ImplementationRequirementKey::new(subject, viewed.implemented);

        let constraints = unit_generic_constraints(context, unit.key(), diagnostics)?;

        let constrained = super::access::is_constrained(&constraints, requirement);

        let selected = self.implementation_selection_with_constraint_evidence(
            requirement,
            &constraint_evidence(&constraints),
            context.cancellation(),
        )?;

        diagnostics.add_range(selected.diagnostics().clone());

        if selected.diagnostics().has_errors() {
            return Ok(None);
        }

        let missing = |note| -> Result<Diagnostic, FactQueryError> {
            let checker = self.checker_context(context.cancellation())?;
            let described = |ty| bray_checker::diagnostic_type(&checker, ty).map_err(FactQueryError::from);
            let span = expression_span(unit, site.expression);

            Ok(Diagnostic::new(
                DiagnosticId::new(span.start().bytes()),
                DiagnosticKind::CheckingMissingViewImplementation,
                SeverityKind::Error,
            )
            .with_primary_span(span)
            .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::SelectionFailure, span))
            .with_arg(DiagnosticArg::expected_type(described(view)?))
            .with_arg(DiagnosticArg::actual_type(described(subject)?))
            .with_note(DiagnosticNote::new(note)))
        };

        if !matches!(selected.value(), ImplementationSelection::Selected(_)) && !constrained {
            diagnostics.add(missing(DiagnosticNoteKind::ImplementTraitOfView)?);

            return Ok(None);
        }

        if viewed.implemented != *application {
            let meets = super::access::is_constrained(
                &constraints,
                ImplementationRequirementKey::new(subject, *application),
            ) || match selected.value() {
                ImplementationSelection::Selected(implementation) => self.implementation_meets_refinement(
                    (subject, *application),
                    *implementation,
                    context.cancellation(),
                )?,
                _ => false,
            };

            if !meets {
                diagnostics.add(missing(DiagnosticNoteKind::MeetTraitRefinement)?);

                return Ok(None);
            }
        }

        let mut methods = Vec::new();
        let mut defaults = Vec::new();

        for &ViewedMethod { member, .. } in &viewed.methods {
            if self
                .trait_view_signature(context, member, viewed.implemented, result_type, diagnostics)?
                .is_none()
            {
                methods.push(None);

                defaults.extend(view_member(context, member)?.parameters().iter().map(|_| None));

                continue;
            }

            let resolution = match selected.value() {
                ImplementationSelection::Selected(witness) => self.resolve_selected_trait_member_operation(
                    site,
                    subject,
                    viewed.implemented,
                    member,
                    requirement,
                    *witness,
                    diagnostics,
                )?,
                _ => self.resolve_constrained_trait_member_operation(
                    site,
                    subject,
                    viewed.implemented,
                    member,
                    &constraints,
                    diagnostics,
                )?,
            };

            let Some(bray_bound_tree::SemanticSelection::Operation(SelectedOperation::Member(method))) =
                resolution.as_ref().and_then(SemanticResolution::selection)
            else {
                if let ImplementationSelection::Selected(witness) = selected.value() {
                    let implementation = values.implementation_instance_data(*witness).definition();

                    let conformance = self
                        .trait_implementation_conformance_with_cancellation(implementation, context.cancellation())?;

                    diagnostics.add_range(conformance.diagnostics().iter().cloned());
                }

                if diagnostics.has_errors() {
                    return Ok(None);
                }

                panic!("view formation retains its selected callable fulfillment: {requirement:?}, {member:?}");
            };

            let (instance, signature) = self
                .trait_view_signature(context, member, viewed.implemented, subject, diagnostics)?
                .expect("selected view member retains its abstract declaration");

            let providers = self.resolve_callable_defaults(context, &signature, diagnostics)?;

            let default_owner =
                MemberTarget::new(member.into(), signature.callable_type(), method.witnesses().iter().copied())
                    .with_callable(instance, signature, [])
                    .with_trait_dispatch(requirement);

            let declaration = view_member(context, member)?;

            // Slots share the checked signature and witness arrays from this immutable selection.
            for parameter in declaration.parameters() {
                defaults.push(
                    providers
                        .iter()
                        .find(|(candidate, _)| candidate == parameter)
                        .map(|(_, provider)| (default_owner.clone(), *provider)),
                );
            }

            methods.push(Some(method.clone()));
        }

        Ok(Some(SelectedTraitView {
            requirement,
            result_type,
            methods: methods.into(),
            defaults: defaults.into(),
            storage: None,
        }))
    }

    pub(super) fn resolve_trait_view_member(
        &self,
        site: &OperationSite<'_, '_>,
        view: TypeId,
        application: TraitApplicationId,
        selector: Option<&BoundMemberSelector>,
        diagnostics: &mut DiagnosticBag,
    ) -> Result<Option<SemanticResolution>, FactQueryError> {
        let context = site.binding_context;
        let unit = site.unit;
        let expression = site.expression;

        let before = diagnostics.len();

        let resolution = (|| -> Result<Option<SemanticResolution>, FactQueryError> {
            let Some(BoundMemberSelector::Name(name)) = selector else {
                return Ok(None);
            };

            let viewed = viewed_trait(context, application)?;

            let declaring = context
                .semantic_values()
                .trait_application_data(viewed.implemented)
                .definition();

            let MemberLookupResult::Found(member) = context
                .lookup_member(declaring.into(), name.as_str())
                .map_err(binding_query_error)?
            else {
                return Ok(None);
            };

            let Some(member) = TraitCallableMemberSymbolId::try_from_any(member) else {
                return Ok(None);
            };

            if !bray_binder::check_member_access(
                context,
                unit.view(),
                expression.into(),
                declaring.into(),
                member.into(),
                diagnostics,
            )
            .map_err(binding_query_error)?
            {
                return Ok(None);
            }

            let slot = viewed
                .methods
                .iter()
                .position(|method| method.member == member)
                .expect("view callable belongs to its trait");

            let ViewedMethod { followed, application, .. } = viewed.methods[slot];

            let Some((instance, signature)) =
                self.trait_view_signature(context, followed, application, view, diagnostics)?
            else {
                return Ok(None);
            };

            let signature = member_callable_signature(signature, view);
            let result_type = signature.callable_type();
            let defaults = self.resolve_callable_defaults(context, &signature, diagnostics)?;

            let mut default_base = viewed.methods.len();

            for prior in &viewed.methods[..slot] {
                default_base += view_member(context, prior.member)?.parameters().len();
            }

            let default_base = bray_symbols::SymbolOrdinal::new(
                u32::try_from(default_base).expect("view default ordinal fits its declaration table"),
            );

            let slot = bray_symbols::SymbolOrdinal::new(
                u32::try_from(slot).expect("view member ordinal fits its declaration table"),
            );

            let target = MemberTarget::new(followed.into(), result_type, [])
                .with_callable(instance, signature, defaults)
                .with_trait_view_dispatch(TraitViewDispatch {
                    requirement: ImplementationRequirementKey::new(view, application),
                    method: slot,
                    defaults: default_base,
                });

            Ok(Some(SemanticResolution::new(
                expression,
                result_type,
                [],
                Some(SelectedOperation::Member(target)),
            )))
        })()?;

        if resolution.is_none() && diagnostics.len() == before {
            diagnostics.add(unavailable_view_member(unit, expression));
        }

        Ok(resolution)
    }

    fn view_constraints_are_independent(
        context: &CompilationBindingContext<'_>,
        member: TraitCallableMemberSymbolId,
        self_context: SelfTypeContext,
        view: TypeId,
        diagnostics: &mut DiagnosticBag,
    ) -> Result<bool, FactQueryError> {
        let owner =
            bray_symbols::GenericOwnerId::try_new(member.into()).expect("trait member owns its static constraints");

        let constraints = context
            .resolve_symbol_query(bray_symbols::SymbolQueryRequest::<bray_symbols::GenericConstraintsQuery>::new(
                owner,
            ))
            .map_err(binding_query_error)?;

        diagnostics.add_range(constraints.diagnostics().iter().cloned());

        if constraints.diagnostics().has_errors() {
            return Ok(false);
        }

        if constraints.value().constraints().is_empty() {
            return Ok(true);
        }

        let values = context.semantic_values();
        let hidden_self = values.intern_type(TypeData::ContextualSelf(self_context))?;
        let replacements = std::collections::BTreeMap::from([(hidden_self, view)]);

        let independent_type = |ty| -> Result<bool, FactQueryError> {
            Ok(values.substitute_contextual_self(ty, self_context, view)? == ty)
        };

        for constraint in constraints.value().constraints() {
            let independent = match constraint.kind() {
                bray_symbols::CheckedConstraintKind::TraitSatisfaction { subject, application } => {
                    independent_type(subject)?
                        && values.substitute_contextual_self_in_application(application, self_context, view)?
                            == application
                }
                bray_symbols::CheckedConstraintKind::TypeEquality { left, right } => {
                    independent_type(left)? && independent_type(right)?
                }
                bray_symbols::CheckedConstraintKind::Condition { subject, .. } => independent_type(subject)?,
                bray_symbols::CheckedConstraintKind::Predicate(predicate) => {
                    values.replace_predicate_types(predicate, &replacements)? == predicate
                }
            };

            if !independent {
                return Ok(false);
            }
        }

        Ok(true)
    }

    /// Returns what a call of a trait's method through a view of the trait gets and returns, or nothing when a view can't
    /// call the method.
    pub(in crate::compilation) fn trait_view_signature(
        &self,
        context: &CompilationBindingContext<'_>,
        member: TraitCallableMemberSymbolId,
        application: TraitApplicationId,
        view: TypeId,
        diagnostics: &mut DiagnosticBag,
    ) -> Result<Option<(bray_symbols::CallableInstanceData, bray_symbols::CallableSignature)>, FactQueryError> {
        let declaration = view_member(context, member)?;

        if !declaration.generic_type_parameters().is_empty() || !declaration.generic_const_parameters().is_empty() {
            return Ok(None);
        }

        let application = context.semantic_values().trait_application_data(application);

        let Some(callable) =
            self.resolve_callable_signature(context, member.into(), [application.substitution()], diagnostics)?
        else {
            return Ok(None);
        };

        let Some(receiver) = callable.signature.receiver() else {
            return Ok(None);
        };

        if matches!(
            receiver.mode(),
            bray_symbols::ReceiverMode::Consuming | bray_symbols::ReceiverMode::ConsumingMutable
        ) {
            return Ok(None);
        }

        let values = context.semantic_values();
        let hidden = values.intern_type(TypeData::ContextualSelf(SelfTypeContext::Trait(application.definition())))?;

        if values.names_type(callable.signature.callable_type(), hidden)
            || !Self::view_constraints_are_independent(
                context,
                member,
                SelfTypeContext::Trait(application.definition()),
                view,
                diagnostics,
            )?
        {
            return Ok(None);
        }

        let signature = substitute_callable_self(
            context,
            callable.signature,
            SelfTypeContext::Trait(application.definition()),
            view,
        )?;

        Ok(Some((callable.instance, signature)))
    }
}

pub(super) fn expression_span(unit: &BoundUnit, expression: BoundExpressionId) -> SourceSpan {
    let anchor = unit
        .view()
        .expression(expression)
        .expect("view selection retains its bound expression")
        .origin()
        .source_anchor()
        .syntax();

    SourceSpan::new(anchor.source_id(), anchor.range())
}

fn unavailable_view_member(unit: &BoundUnit, expression: BoundExpressionId) -> Diagnostic {
    let span = expression_span(unit, expression);

    Diagnostic::new(
        DiagnosticId::new(span.start().bytes()),
        DiagnosticKind::CheckingNoApplicableCandidate,
        SeverityKind::Error,
    )
    .with_primary_span(span)
    .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::SelectionFailure, span))
    .with_arg(DiagnosticArg::selection_kind(DiagnosticSelectionKind::Member))
}

/// Returns the source or imported declaration of a trait.
pub(in crate::compilation) fn trait_declaration<'a>(
    context: &'a CompilationBindingContext<'_>,
    definition: bray_symbols::TraitSymbolId,
) -> Result<&'a bray_symbols::TraitSymbol, FactQueryError> {
    if let Some(declaration) = context.symbols().trait_symbol(definition) {
        return Ok(declaration);
    }

    Ok(context
        .imported_symbols()
        .map_err(binding_query_error)?
        .and_then(|symbols| symbols.trait_symbol(definition))
        .expect("a resolved trait has a source or imported declaration"))
}

/// Returns the source or imported declaration of a trait's callable member.
pub(in crate::compilation) fn view_member<'a>(
    context: &'a CompilationBindingContext<'_>,
    member: TraitCallableMemberSymbolId,
) -> Result<&'a bray_symbols::TraitCallableMemberSymbol, FactQueryError> {
    if let Some(declaration) = context.symbols().trait_callable_member(member) {
        return Ok(declaration);
    }

    Ok(context
        .imported_symbols()
        .map_err(binding_query_error)?
        .and_then(|symbols| symbols.trait_callable_member(member))
        .expect("checked view retains its source or imported callable declaration"))
}
