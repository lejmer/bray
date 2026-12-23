use bray_binder::{BindingQueryContext, SymbolQueryProvider};
use bray_bound_tree::{BoundExpression, BoundExpressionId, BoundMemberSelector, MemberTarget, SelectedOperation};
use bray_checker::resolve_type_expression_template;
use bray_diagnostics::{DiagnosticBag, DiagnosticKind};
use bray_symbols::{
    AnySymbolId, CallableDefinitionId, ImplementationSymbolId, MemberLookupResult, NamedTypeSymbolId, SelfTypeContext,
    StructFieldTypeQuery, SymbolName, SymbolQueryContract, SymbolQueryRequest, TypeAssociatedMemberOrigin, TypeData,
    TypeExpressionTemplate, TypeId,
};

use crate::compilation::Compilation;
use crate::compilation::binder::{CompilationBindingContext, binding_query_error};
use crate::compilation::checker::CompilationCheckerContext;
use crate::compilation::{SemanticDataKind, SemanticQueryContext, SemanticQueryFailure, SemanticQueryViolation};
use crate::fact::FactQueryError;

use super::super::model::OperationSite;
use super::super::model::SemanticResolution;
use super::super::query::{expression_contract_failure, symbol_contract_failure};
use super::super::signature::member_callable_signature;
use super::callable::{callable_member_value, recovered_member};

/// Finds the payload fields with this name in every variant of a union, each with its variant.
pub(super) fn payload_fields(
    context: &CompilationBindingContext<'_>,
    union: bray_symbols::UnionSymbolId,
    name: &str,
) -> Result<Vec<(bray_symbols::UnionVariantSymbolId, bray_symbols::UnionPayloadFieldSymbolId)>, FactQueryError> {
    let record = context
        .union(union)
        .map_err(binding_query_error)?
        .expect("checked union type retains its declaration");

    let mut fields = Vec::new();

    for variant in record.variants() {
        if let MemberLookupResult::Found(AnySymbolId::UnionPayloadField(field)) =
            context.lookup_member((*variant).into(), name).map_err(binding_query_error)?
        {
            fields.push((*variant, field));
        }
    }

    Ok(fields)
}

impl Compilation {
    pub(in crate::compilation::operation) fn resolve_member_operation(
        &self,
        site: &OperationSite<'_, '_>,
        semantics: &bray_bound_tree::CheckedExpressionSemantics,
        diagnostics: &mut DiagnosticBag,
    ) -> Result<Option<SemanticResolution>, FactQueryError> {
        let resolution = self.resolve_member_path(site, semantics, diagnostics)?;

        match resolution.as_ref().and_then(SemanticResolution::selection) {
            Some(bray_bound_tree::SemanticSelection::Operation(SelectedOperation::Member(target)))
                if target.is_callable_declaration() && !site.unit.view().is_callee(site.expression) =>
            {
                callable_member_value(site, semantics, target, diagnostics)
            }
            _ => Ok(resolution),
        }
    }

    fn resolve_member_path(
        &self,
        site: &OperationSite<'_, '_>,
        semantics: &bray_bound_tree::CheckedExpressionSemantics,
        diagnostics: &mut DiagnosticBag,
    ) -> Result<Option<SemanticResolution>, FactQueryError> {
        let unit = site.unit;
        let expression = site.expression;

        if let Some(BoundExpression::TraitQualifiedMember(member)) = unit.view().expression(expression) {
            return self.resolve_trait_qualified_member_operation(site, semantics, member, diagnostics);
        }

        let (receiver, selector) = match unit.view().expression(expression) {
            Some(BoundExpression::MemberAccess(member)) => (member.receiver(), member.selector()),
            _ => {
                return Err(expression_contract_failure(
                    unit.key(),
                    expression,
                    SemanticQueryViolation::Unsupported(SemanticDataKind::OperationSelection),
                ));
            }
        };

        self.resolve_member_selector(site, semantics, receiver, selector, diagnostics)
    }

    /// Selects the member that `selector` names on `receiver`, for the member access at `site`.
    pub(super) fn resolve_member_selector(
        &self,
        site: &OperationSite<'_, '_>,
        semantics: &bray_bound_tree::CheckedExpressionSemantics,
        receiver: BoundExpressionId,
        selector: Option<&BoundMemberSelector>,
        diagnostics: &mut DiagnosticBag,
    ) -> Result<Option<SemanticResolution>, FactQueryError> {
        let binding_context = site.binding_context;
        let unit = site.unit;
        let expression = site.expression;

        let types = semantics.types();

        let Some(raw_receiver_type) = self.member_receiver_type(binding_context, unit, types, receiver, diagnostics)?
        else {
            return Ok(None);
        };

        if selector == Some(&BoundMemberSelector::Target) {
            return self.resolve_target_selection(site, raw_receiver_type, diagnostics);
        }

        let receiver_type = self.resolve_access_subject_type(binding_context, raw_receiver_type, diagnostics)?;

        let data = binding_context.semantic_values().type_data(receiver_type);

        if let TypeData::TraitView(application) = data {
            return self.resolve_trait_view_member(site, receiver_type, *application, selector, diagnostics);
        }

        let (Some(selector), false) = (selector, matches!(data, TypeData::Error)) else {
            // The selector or the receiver has an error already.
            return Ok(None);
        };

        let report = |kind, diagnostics: &mut DiagnosticBag| {
            diagnostics.add(super::super::query::member_selection_diagnostic(
                unit, expression, selector, kind,
            ));
        };

        if let (TypeData::Tuple(elements), BoundMemberSelector::TupleElement(index)) = (data, selector)
            && let Some(result_type) = elements.get(*index as usize)
        {
            return Ok(Some(SemanticResolution::new(expression, *result_type, [], None)));
        }

        let BoundMemberSelector::Name(name) = selector else {
            report(DiagnosticKind::CheckingNoApplicableCandidate, diagnostics);

            return Ok(None);
        };

        if matches!(
            data,
            TypeData::TypeParameter(_)
                | TypeData::ContextualSelf(SelfTypeContext::Trait(_))
                | TypeData::TypeValuedMemberProjection { .. }
        ) {
            let previous_diagnostics = diagnostics.len();

            let resolution = match data {
                TypeData::ContextualSelf(SelfTypeContext::Trait(trait_definition)) => self
                    .resolve_trait_default_body_member_operation(
                        site,
                        receiver_type,
                        *trait_definition,
                        name.as_str(),
                        diagnostics,
                    )?,
                _ => self.resolve_constrained_member_operation(
                    site,
                    semantics,
                    receiver,
                    receiver_type,
                    name,
                    diagnostics,
                )?,
            };

            if resolution.is_none() && diagnostics.len() == previous_diagnostics {
                report(DiagnosticKind::BindingUnresolvedName, diagnostics);
            }

            return Ok(resolution);
        }

        let (definition, substitution) = match data {
            TypeData::Named { definition, substitution } => (*definition, *substitution),
            TypeData::Array { .. } | TypeData::Slice(_) => {
                self.compiler_provided_surface(binding_context, "SequenceSurface")?
            }
            TypeData::Nullable(_) => self.compiler_provided_surface(binding_context, "NullableSurface")?,
            _ => {
                report(DiagnosticKind::CheckingNoApplicableCandidate, diagnostics);

                return Ok(None);
            }
        };

        let surface = binding_context
            .type_associated_surface(definition)
            .map_err(binding_query_error)?;

        *diagnostics = diagnostics.merged(surface.diagnostics());

        let member = match surface.value().lookup(name.as_str()) {
            MemberLookupResult::Found(member) => member,
            MemberLookupResult::NotFound => {
                let previous_diagnostics = diagnostics.len();
                let mut unavailable = DiagnosticBag::new();

                let mut resolution = self.resolve_participating_trait_member_operation(
                    site,
                    semantics,
                    receiver,
                    raw_receiver_type,
                    receiver_type,
                    name,
                    &mut unavailable,
                )?;

                // A constraint can say that the type implements a trait where no implementation is known.
                if resolution.is_none() {
                    resolution = self.resolve_constrained_member_operation(
                        site,
                        semantics,
                        receiver,
                        receiver_type,
                        name,
                        diagnostics,
                    )?;
                }

                if resolution.is_none() || !unavailable.has_errors() {
                    diagnostics.add_range(unavailable);
                }

                if resolution.is_none() && diagnostics.len() == previous_diagnostics {
                    let subjects = [raw_receiver_type, receiver_type];

                    match self.unimported_member_diagnostic(site, &subjects, name)? {
                        Some(unimported) => diagnostics.add(unimported),
                        None => report(DiagnosticKind::BindingUnresolvedName, diagnostics),
                    }
                }

                return Ok(resolution);
            }
            MemberLookupResult::WrongKind(_)
            | MemberLookupResult::Ambiguous(_)
            | MemberLookupResult::Inaccessible(_)
            | MemberLookupResult::Malformed(_)
            | MemberLookupResult::UndeclaredDependency => return Ok(None),
        };

        if !bray_binder::check_member_access(
            binding_context,
            unit.view(),
            expression.into(),
            definition.into_any(),
            member,
            diagnostics,
        )
        .map_err(binding_query_error)?
        {
            return Ok(None);
        }

        let member_origin = surface
            .value()
            .member(member)
            .ok_or_else(|| {
                symbol_contract_failure(member, SemanticQueryViolation::Missing(SemanticDataKind::TypeSurface))
            })?
            .origin();

        let Some(member_substitution) = self.member_substitution(
            binding_context,
            surface.value(),
            member_origin,
            substitution,
            receiver_type,
            diagnostics,
        )?
        else {
            if self.member_owner_is_unknown(
                binding_context,
                surface.value(),
                member_origin,
                receiver_type,
                diagnostics,
            )? {
                return recovered_member(site).map(Some);
            }

            self.report_inapplicable_member(site, member, receiver_type, diagnostics)?;

            return Ok(None);
        };

        if !self.member_implementation_applies(
            site,
            surface.value(),
            member_origin,
            member_substitution,
            diagnostics,
        )? {
            self.report_inapplicable_member(site, member, receiver_type, diagnostics)?;

            return Ok(None);
        }

        let (result_type, operation) = if matches!(member, AnySymbolId::UnionVariant(_)) {
            (Some(receiver_type), None)
        } else if let AnySymbolId::CallableOverload(overload) = member {
            let target = self.resolve_overload_member(
                site,
                overload,
                surface.value(),
                substitution,
                receiver_type,
                diagnostics,
            )?;

            (None, Some(SelectedOperation::Member(target)))
        } else {
            let Some(target) = self.resolve_direct_member_target(
                site,
                (member, name),
                member_substitution,
                receiver_type,
                unit.view().is_compile_time_qualifier(receiver, Some(semantics.selections())),
                diagnostics,
            )?
            else {
                return Ok(None);
            };

            (target.result_type(), Some(SelectedOperation::Member(target)))
        };

        Ok(Some(SemanticResolution::new(expression, result_type, [], operation)))
    }

    /// Selects an overload. A call then selects the arm, from the arms that exist for the receiver's type.
    fn resolve_overload_member(
        &self,
        site: &OperationSite<'_, '_>,
        overload: bray_symbols::CallableOverloadSymbolId,
        surface: &bray_symbols::TypeAssociatedSurface,
        inherited: bray_symbols::GenericSubstitutionId,
        receiver_type: TypeId,
        diagnostics: &mut DiagnosticBag,
    ) -> Result<MemberTarget, FactQueryError> {
        let context = site.binding_context;
        let mut templates = Vec::new();

        for arm in self.callable_overload_arms(context, overload)? {
            // The declaration of the overload reports an arm that isn't a callable of the type.
            let Some(member) = surface.member(arm) else {
                continue;
            };

            let Some(substitution) =
                self.member_substitution(context, surface, member.origin(), inherited, receiver_type, diagnostics)?
            else {
                continue;
            };

            if !self.member_implementation_applies(site, surface, member.origin(), substitution, diagnostics)? {
                continue;
            }

            templates.extend(self.bind_callable_member_template(site, arm, substitution, diagnostics)?);
        }

        Ok(MemberTarget::overload(overload, templates))
    }

    pub(super) fn resolve_payload_field(
        &self,
        site: &OperationSite<'_, '_>,
        (union, fields): (
            bray_symbols::UnionSymbolId,
            &[(bray_symbols::UnionVariantSymbolId, bray_symbols::UnionPayloadFieldSymbolId)],
        ),
        name: &SymbolName,
        substitution: bray_symbols::GenericSubstitutionId,
        qualifier: bool,
        diagnostics: &mut DiagnosticBag,
    ) -> Result<Option<SemanticResolution>, FactQueryError> {
        let context = site.binding_context;
        let unit = site.unit;
        let expression = site.expression;

        let (variant, field) = match fields {
            [field] if !qualifier => *field,
            _ => {
                // Selection precedes flow analysis, so the active variant cannot choose between fields.
                diagnostics.add(super::super::query::member_selection_diagnostic(
                    unit,
                    expression,
                    name,
                    if qualifier {
                        DiagnosticKind::CheckingNoApplicableCandidate
                    } else {
                        DiagnosticKind::BindingAmbiguousName
                    },
                ));

                return Ok(None);
            }
        };

        if !bray_binder::check_member_access(
            context,
            unit.view(),
            expression.into(),
            union.into(),
            field.into(),
            diagnostics,
        )
        .map_err(binding_query_error)?
        {
            return Ok(None);
        }

        let ty = self.resolve_member_type(
            context,
            SymbolQueryRequest::<bray_symbols::UnionPayloadFieldTypeQuery>::new(field),
            substitution,
            diagnostics,
        )?;

        Ok(ty.map(|ty| {
            let target = MemberTarget::new(field.into(), ty, []).with_payload_variant(variant);

            SemanticResolution::new(expression, ty, [], Some(SelectedOperation::Member(target)))
        }))
    }

    fn resolve_direct_member_target(
        &self,
        site: &OperationSite<'_, '_>,
        (member, name): (AnySymbolId, &SymbolName),
        substitution: bray_symbols::GenericSubstitutionId,
        receiver: TypeId,
        qualifier: bool,
        diagnostics: &mut DiagnosticBag,
    ) -> Result<Option<MemberTarget>, FactQueryError> {
        let context = site.binding_context;
        let unit = site.unit;
        let expression = site.expression;

        if let AnySymbolId::StructField(field) = member {
            if qualifier {
                diagnostics.add(super::super::query::member_selection_diagnostic(
                    unit,
                    expression,
                    name,
                    DiagnosticKind::CheckingNoApplicableCandidate,
                ));

                return Ok(None);
            }

            let ty = self.resolve_member_type(
                context,
                SymbolQueryRequest::<StructFieldTypeQuery>::new(field),
                substitution,
                diagnostics,
            )?;

            return Ok(ty.map(|ty| MemberTarget::new(member, ty, [])));
        }

        if matches!(member, AnySymbolId::Constant(_)) {
            return if qualifier {
                self.resolve_constant_member(context, member, substitution, diagnostics)
            } else {
                diagnostics.add(super::super::query::member_selection_diagnostic(
                    unit,
                    expression,
                    name,
                    DiagnosticKind::CheckingNoApplicableCandidate,
                ));

                Ok(None)
            };
        }

        if let AnySymbolId::InherentTypeMember(member) = member {
            if !qualifier || !member_is_type_qualifier_use(unit, expression) {
                diagnostics.add(super::super::query::member_selection_diagnostic(
                    unit,
                    expression,
                    name,
                    DiagnosticKind::CheckingNoApplicableCandidate,
                ));

                return Ok(None);
            }

            let ty = self.resolve_member_type(
                context,
                SymbolQueryRequest::<bray_symbols::InherentTypeMemberValueQuery>::new(member),
                substitution,
                diagnostics,
            )?;

            return Ok(ty.map(|ty| MemberTarget::new(member.into(), ty, [])));
        }

        if CallableDefinitionId::try_new(member).is_none() {
            return Ok(None);
        }

        let Some(callable) = self.resolve_callable_member_signature(site, member, substitution, diagnostics)? else {
            return Ok(None);
        };

        let ty = callable.signature.callable_type();
        let defaults = self.resolve_callable_defaults(context, &callable.signature, diagnostics)?;
        let signature = member_callable_signature(callable.signature, receiver);

        let mut target = MemberTarget::new(member, ty, []).with_callable(callable.instance, signature, defaults);

        if let Some(template) = callable.template {
            target = target.with_callable_template(template);
        }

        Ok(Some(target))
    }

    pub(super) fn member_substitution(
        &self,
        binding_context: &CompilationBindingContext<'_>,
        surface: &bray_symbols::TypeAssociatedSurface,
        origin: TypeAssociatedMemberOrigin,
        inherited: bray_symbols::GenericSubstitutionId,
        receiver_type: TypeId,
        diagnostics: &mut DiagnosticBag,
    ) -> Result<Option<bray_symbols::GenericSubstitutionId>, FactQueryError> {
        let implementation = match origin {
            TypeAssociatedMemberOrigin::Direct => return Ok(Some(inherited)),
            TypeAssociatedMemberOrigin::InherentImplementation(implementation) => implementation,
        };

        let contribution = implementation_contribution(surface, implementation);

        let pattern = self.resolve_implementation_self_type(binding_context, implementation.into(), diagnostics)?;

        self.match_implementation_subject(
            implementation.into(),
            contribution.generic().parameters(),
            pattern,
            receiver_type,
            binding_context.cancellation(),
        )
    }

    /// Whether a constant without a value, such as `1 / 0`, leaves open if a member belongs to the receiver's type.
    fn member_owner_is_unknown(
        &self,
        binding_context: &CompilationBindingContext<'_>,
        surface: &bray_symbols::TypeAssociatedSurface,
        origin: TypeAssociatedMemberOrigin,
        receiver_type: TypeId,
        diagnostics: &mut DiagnosticBag,
    ) -> Result<bool, FactQueryError> {
        let TypeAssociatedMemberOrigin::InherentImplementation(implementation) = origin else {
            return Ok(false);
        };

        self.implementation_subject_is_unknown(
            implementation.into(),
            implementation_contribution(surface, implementation).generic().parameters(),
            self.resolve_implementation_self_type(binding_context, implementation.into(), diagnostics)?,
            receiver_type,
            binding_context.cancellation(),
        )
    }

    /// Whether the `with(...)` clause of the implementation that declares a member is proven where the member is used.
    fn member_implementation_applies(
        &self,
        site: &OperationSite<'_, '_>,
        surface: &bray_symbols::TypeAssociatedSurface,
        origin: TypeAssociatedMemberOrigin,
        substitution: bray_symbols::GenericSubstitutionId,
        diagnostics: &mut DiagnosticBag,
    ) -> Result<bool, FactQueryError> {
        let TypeAssociatedMemberOrigin::InherentImplementation(implementation) = origin else {
            return Ok(true);
        };

        // Checked constraints can need the module's target gate, which can itself use members.
        if implementation_contribution(surface, implementation)
            .generic()
            .constraints()
            .is_empty()
        {
            return Ok(true);
        }

        let context = site.binding_context;
        let checker = CompilationCheckerContext::new(*context);
        let semantic_context = bray_checker::semantic_unit_context(context.symbols(), site.unit);
        let owner = context.semantic_values().generic_substitution_data(substitution).owner();

        let outcome = bray_checker::generic_constraint_outcome(
            bray_checker::CheckerUnitView::new(site.unit, &semantic_context, &checker),
            bray_symbols::GenericConstraintObligationKey::new(owner, substitution),
            diagnostics,
        )
        .map_err(FactQueryError::from)?;

        Ok(!matches!(
            outcome,
            bray_symbols::ProofOutcome::Disproven | bray_symbols::ProofOutcome::Unknown
        ))
    }

    fn report_inapplicable_member(
        &self,
        site: &OperationSite<'_, '_>,
        member: AnySymbolId,
        receiver_type: TypeId,
        diagnostics: &mut DiagnosticBag,
    ) -> Result<(), FactQueryError> {
        let source = site
            .unit
            .view()
            .expression(site.expression)
            .expect("a resolved operation belongs to its unit")
            .origin()
            .source_anchor()
            .syntax();

        diagnostics.add(super::inapplicable_member_diagnostic(
            site.binding_context,
            bray_diagnostics::DiagnosticId::from_index(diagnostics.len()),
            member,
            receiver_type,
            bray_source::SourceSpan::new(source.source_id(), source.range()),
        )?);

        Ok(())
    }

    pub(super) fn compiler_provided_surface(
        &self,
        binding_context: &CompilationBindingContext<'_>,
        key: &'static str,
    ) -> Result<(NamedTypeSymbolId, bray_symbols::GenericSubstitutionId), FactQueryError> {
        let key = bray_compiler_known::CompilerKnownDeclarationKey::try_new(key).ok_or_else(|| {
            SemanticQueryFailure::contract(
                SemanticQueryContext::CompilerKnownDeclarationName(key),
                SemanticQueryViolation::Missing(SemanticDataKind::Symbol),
            )
        })?;

        let definition = self
            .available_compiler_known_symbols()
            .declaration_symbol::<bray_symbols::StructSymbolId>(&key)
            .ok_or_else(|| {
                SemanticQueryFailure::contract(
                    SemanticQueryContext::CompilerKnownDeclaration(key.clone()),
                    SemanticQueryViolation::Missing(SemanticDataKind::Symbol),
                )
            })?;

        let substitution =
            crate::compilation::substitution::empty_substitution(binding_context.semantic_values(), definition.into())?;

        Ok((NamedTypeSymbolId::Struct(definition), substitution))
    }

    pub(in crate::compilation::operation) fn resolve_member_type<'binding_context, F>(
        &self,
        binding_context: &CompilationBindingContext<'binding_context>,
        request: SymbolQueryRequest<F>,
        substitution: bray_symbols::GenericSubstitutionId,
        diagnostics: &mut DiagnosticBag,
    ) -> Result<Option<TypeId>, FactQueryError>
    where
        F: SymbolQueryContract<Value = TypeExpressionTemplate>,
        CompilationBindingContext<'binding_context>:
            bray_binder::SymbolQueryErrorProvider<UpstreamError = FactQueryError> + SymbolQueryProvider<F>,
    {
        let result = binding_context.resolve_symbol_query(request).map_err(binding_query_error)?;

        *diagnostics = diagnostics.merged(result.diagnostics());

        let checked = self.checked_constant_terms(result.value())?;

        *diagnostics = diagnostics.merged(checked.diagnostics());

        let Some(ty) =
            resolve_type_expression_template(binding_context.semantic_values(), result.value(), checked.value())
        else {
            return Ok(None);
        };

        let values = binding_context.semantic_values();

        let implementation = binding_context
            .containing_symbol(request.symbol())
            .map_err(binding_query_error)?
            .and_then(ImplementationSymbolId::try_from_any);

        // `Self` in an implementation is its subject, whose arguments the substitution also replaces.
        let ty = if let Some(implementation) = implementation {
            let subject = self.resolve_implementation_self_type(binding_context, implementation, diagnostics)?;

            values
                .substitute_contextual_self(ty, SelfTypeContext::Implementation(implementation), subject)
                .map_err(FactQueryError::SemanticValueStore)?
        } else {
            ty
        };

        let ty = values
            .substitute_type(ty, substitution)
            .map_err(FactQueryError::SemanticValueStore)?;

        bray_checker::normalize_type_valued_members(&CompilationCheckerContext::new(*binding_context), ty, diagnostics)
            .map(Some)
            .map_err(FactQueryError::from)
    }
}

fn implementation_contribution(
    surface: &bray_symbols::TypeAssociatedSurface,
    implementation: bray_symbols::InherentImplementationSymbolId,
) -> &bray_symbols::TypeAssociatedImplementation {
    surface
        .implementations()
        .iter()
        .find(|candidate| candidate.implementation() == implementation)
        .unwrap_or_else(|| panic!("type-associated member references absent implementation {implementation:?}"))
}

pub(super) fn member_is_type_qualifier_use(unit: &bray_bound_tree::BoundUnit, expression: BoundExpressionId) -> bool {
    match unit
        .view()
        .expression_parent(expression)
        .and_then(|parent| unit.view().expression(parent))
    {
        Some(BoundExpression::MemberAccess(member)) => member.receiver() == expression,
        Some(BoundExpression::TraitQualifiedMember(member)) => {
            member.receiver() == expression || member.trait_reference() == expression
        }
        Some(BoundExpression::StructConstruction(construction)) => construction.head() == Some(expression),
        Some(BoundExpression::Call(call)) => call.callee() == expression,
        _ => false,
    }
}
