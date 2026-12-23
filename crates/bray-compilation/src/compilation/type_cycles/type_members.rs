//! Type members of traits whose type an implementation defines through the member itself.

use std::collections::{BTreeMap, HashSet};

use bray_binder::{BindingQueryContext, SymbolQueryProvider, cyclic_type_definition_diagnostic};
use bray_diagnostics::{Diagnostic, DiagnosticBag};
use bray_symbols::{
    CheckedConstraintKind, GenericOwnerId, GenericSubstitutionId, GenericTypeConstraintsQuery,
    ImplementationRequirementKey, ImplementationSymbolId, SelfTypeContext, SemanticReference, SemanticValueStore,
    SymbolQueryRequest, TraitApplicationId, TraitTypeFulfillmentSymbolId, TraitTypeMemberSymbolId, TypeData, TypeId,
};
use bray_syntax::{ImplementationTypeMemberBindingSyntax, SourceSyntaxNode};

use super::super::Compilation;
use super::super::binder::{CompilationBindingContext, binding_query_error, with_declaration_root};
use super::super::generic_constraint::enclosing_header_type_constraints;
use super::super::implementation::{
    TypeValuedMemberResolution, fulfilled_type, implementation_fulfillments, selected_type_fulfillment,
};
use crate::fact::FactQueryError;

/// The type that an implementation gives a type member, for the generic arguments that a use of the member gives.
struct SelectedMember {
    fulfillment: TraitTypeFulfillmentSymbolId,
    substitution: GenericSubstitutionId,
    ty: TypeId,
}

impl Compilation {
    /// Whether `ty`, which an implementation writes for a type member, leads back to that member, so that the member has
    /// no type. The other type members that `ty` names can lead there too.
    pub(in crate::compilation) fn type_member_names_itself(
        &self,
        context: &CompilationBindingContext<'_>,
        member: TraitTypeFulfillmentSymbolId,
        ty: TypeId,
    ) -> Result<bool, FactQueryError> {
        let values = context.semantic_values();
        let mut pending = named_type_members(values, ty);

        if pending.is_empty() {
            return Ok(false);
        }

        let constraints = member_constraints(context, member)?;
        let mut followed = BTreeMap::<_, Vec<GenericSubstitutionId>>::new();
        let mut seen = HashSet::new();

        while let Some(named) = pending.pop() {
            if !seen.insert(named) {
                continue;
            }

            let Some(selected) = self.selected_member(context, named, &constraints)? else {
                continue;
            };

            if selected.fulfillment == member {
                return Ok(true);
            }

            let earlier = followed.entry(selected.fulfillment).or_default();

            // Another member that names ever larger versions of itself has an error of its own.
            let is_endless = earlier.iter().any(|earlier| {
                values.grows_from(*earlier, selected.substitution)
                    || values.differs_only_in_constants(*earlier, selected.substitution)
            });

            if !is_endless {
                earlier.push(selected.substitution);
                pending.extend(named_type_members(values, selected.ty));
            }
        }

        Ok(false)
    }

    /// Returns the error for a type member that an implementation defines through the member itself.
    pub(super) fn self_named_member_diagnostic(
        &self,
        context: &CompilationBindingContext<'_>,
        member: TraitTypeFulfillmentSymbolId,
        ty: TypeId,
    ) -> Result<Option<Diagnostic>, FactQueryError> {
        if !self.type_member_names_itself(context, member, ty)? {
            return Ok(None);
        }

        with_declaration_root(context, member.into(), |root| {
            let written = root
                .cast::<ImplementationTypeMemberBindingSyntax>()
                .expect("a source type member keeps its declaration syntax")
                .type_expression();

            Ok(Some(cyclic_type_definition_diagnostic(written.source(), written.range())))
        })
        .map_err(binding_query_error)
    }

    /// Returns the type that an implementation gives the `named` member where the `constraints` hold. There is none while
    /// no implementation is selected, or when the type has an error.
    fn selected_member(
        &self,
        context: &CompilationBindingContext<'_>,
        named: NamedTypeMember,
        constraints: &[CheckedConstraintKind],
    ) -> Result<Option<SelectedMember>, FactQueryError> {
        let values = context.semantic_values();

        // Errors in headers and types are reported where they are written.
        let mut reported = DiagnosticBag::new();

        let subject = match values.type_data(named.subject) {
            TypeData::ContextualSelf(SelfTypeContext::Implementation(implementation)) => {
                self.resolve_implementation_self_type(context, *implementation, &mut reported)?
            }
            _ => named.subject,
        };

        let requirement = ImplementationRequirementKey::new(subject, named.application);

        let Some(instance) = self.selected_implementation(requirement, constraints, context.cancellation())? else {
            return Ok(None);
        };

        let instance = values.implementation_instance_data(instance);
        let implementation = instance.definition();
        let fulfillments = implementation_fulfillments(context, implementation)?;

        let Some(fulfillment) = selected_type_fulfillment(context, fulfillments.types, named.member)? else {
            return Ok(None);
        };

        let TypeValuedMemberResolution::Resolved(ty) = fulfilled_type(context, fulfillment, &mut reported)? else {
            return Ok(None);
        };

        // The generic arguments apply to `Self` too.
        let own = self.resolve_implementation_self_type(context, implementation, &mut reported)?;

        let ty = values
            .substitute_contextual_self(ty, SelfTypeContext::Implementation(implementation), own)
            .and_then(|ty| values.substitute_type(ty, instance.substitution()))
            .map_err(FactQueryError::SemanticValueStore)?;

        Ok(Some(SelectedMember {
            fulfillment,
            substitution: instance.substitution(),
            ty,
        }))
    }
}

/// A type member of a trait as a type names it, as in `T(Source).Input`.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
struct NamedTypeMember {
    subject: TypeId,
    application: TraitApplicationId,
    member: TraitTypeMemberSymbolId,
}

/// Returns the type members of traits that a type names anywhere.
fn named_type_members(values: &SemanticValueStore, ty: TypeId) -> Vec<NamedTypeMember> {
    let mut found = Vec::new();
    let mut seen = HashSet::new();
    let mut pending = vec![SemanticReference::Type(ty)];

    while let Some(reference) = pending.pop() {
        if !seen.insert(reference.clone()) {
            continue;
        }

        if let SemanticReference::Type(ty) = reference
            && let TypeData::TypeValuedMemberProjection { subject, application, member } = values.type_data(ty)
        {
            found.push(NamedTypeMember {
                subject: *subject,
                application: *application,
                member: *member,
            });
        }

        values.written_references(reference, |part| pending.push(part));
    }

    found
}

/// Returns what the implementation around a type member requires of the types that it stands for.
fn member_constraints(
    context: &CompilationBindingContext<'_>,
    member: TraitTypeFulfillmentSymbolId,
) -> Result<Vec<CheckedConstraintKind>, FactQueryError> {
    let implementation = context
        .containing_symbol(member.into())
        .map_err(binding_query_error)?
        .and_then(ImplementationSymbolId::try_from_any)
        .expect("a type member of a trait gets its type in an implementation");

    let owner = GenericOwnerId::try_new(implementation.into_any()).expect("an implementation owns its constraints");

    let declared = context
        .resolve_symbol_query(SymbolQueryRequest::<GenericTypeConstraintsQuery>::new(owner))
        .map_err(binding_query_error)?;

    let mut constraints = enclosing_header_type_constraints(context, member.into())?;

    constraints.extend(declared.value().constraints().iter().map(|constraint| constraint.kind()));

    Ok(constraints)
}
