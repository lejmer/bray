//! Every cycle leads through a struct, a union or a trait, because only a declaration can name itself. The check
//! therefore looks at each declaration alone.
//!
//! A declaration doesn't show a cycle that leads through the type member of a trait, as when a `Step<T>` holds a
//! `T(Source).Input` and `Plan(Source)` says that `Input` is a `Step<Plan>`. The implementation that gives the member its
//! type closes that cycle, so the check looks at those types too.

use bray_binder::SymbolQueryProvider;
use bray_compiler_known::RepresentationRole;
use bray_diagnostics::{
    Diagnostic, DiagnosticBag, DiagnosticId, DiagnosticKind, DiagnosticLabel, DiagnosticLabelKind, DiagnosticNote,
    DiagnosticNoteKind, SeverityKind,
};
use bray_source::SourceSpan;
use bray_symbols::{
    AnySymbolId, NamedTypeSymbolId, SemanticValueStore, SymbolOrigin, SymbolQueryRequest, TraitTypeFulfillmentSymbolId,
    TraitTypeFulfillmentValueQuery, TypeData, TypeId, TypeWalk,
};

use super::super::Compilation;
use super::super::basic_types::ContentLocation;
use super::super::binder::binding_query_error;
use super::super::substitution::open_named_type;
use crate::fact::{CancellationToken, FactQueryError};

/// How many smaller versions of itself a type can lie in before its parts say nothing new. The second larger version
/// leads to the same declarations as the first.
pub(in crate::compilation) const TELLING_VERSIONS: usize = 2;

/// A way in which a type can't lead back to itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TypeCycle {
    /// A `total` function value in the type takes the type, so it could call itself through its own input.
    TotalFunction,
    /// A shared owner in the type owns the type, so a value could end up inside its own content.
    SharedOwner,
    /// A value holds a value of its own type, so it would have no finite size.
    Storage,
}

/// The type that a cycle starts from and leads back to.
#[derive(Clone, Copy, Debug)]
pub(super) enum CycleEnd {
    /// Any type of a declaration.
    Declaration(AnySymbolId),
    /// Exactly this type.
    Type(TypeId),
}

impl CycleEnd {
    fn is(self, values: &SemanticValueStore, ty: TypeId) -> bool {
        match (self, values.type_data(ty)) {
            (Self::Type(end), _) => end == ty,
            (Self::Declaration(end), TypeData::Named { definition, .. }) => end == definition.into_any(),
            (Self::Declaration(end), TypeData::TraitView(application)) => {
                end == values.trait_application_data(*application).definition().into()
            }
            _ => false,
        }
    }
}

impl Compilation {
    /// Returns the errors for the members of a struct or union through which the type leads back to itself.
    pub(in crate::compilation) fn type_cycle_diagnostics(
        &self,
        definition: NamedTypeSymbolId,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticBag, FactQueryError> {
        let ty = open_named_type(&self.binding_context(cancellation)?, definition)?;

        let TypeData::Named { substitution, .. } = self.semantic_value_store()?.type_data(ty) else {
            panic!("an open named type is named");
        };

        let end = CycleEnd::Declaration(definition.into_any());
        let mut diagnostics = DiagnosticBag::new();

        for part in self.type_fields(definition, *substitution, cancellation)?.unwrap_or_default() {
            let member = part.field.unwrap_or(definition.into_any());

            if self.has_function_taking(end, part.ty, cancellation)? {
                self.add_type_cycle(TypeCycle::TotalFunction, member, &mut diagnostics)?;
            }

            if self.has_shared_owner_of(end, part.ty, cancellation)? {
                self.add_type_cycle(TypeCycle::SharedOwner, member, &mut diagnostics)?;
            }
        }

        Ok(diagnostics)
    }

    /// Returns the errors for the type that an implementation gives to a type member of its trait, when that type leads
    /// back to itself and no declaration shows it.
    pub(in crate::compilation) fn type_member_cycle_diagnostics(
        &self,
        member: TraitTypeFulfillmentSymbolId,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticBag, FactQueryError> {
        let mut diagnostics = DiagnosticBag::new();

        let context = self.binding_context(cancellation)?;

        let template = context
            .resolve_symbol_query(SymbolQueryRequest::<TraitTypeFulfillmentValueQuery>::new(member))
            .map_err(binding_query_error)?;

        // A type with errors was reported where it is written.
        if template.diagnostics().has_errors() {
            return Ok(diagnostics);
        }

        let Some(ty) = self.resolve_declared_type(template.value(), cancellation)? else {
            return Ok(diagnostics);
        };

        if let Some(diagnostic) = self.self_named_member_diagnostic(&context, member, ty)? {
            diagnostics.add(diagnostic);

            return Ok(diagnostics);
        }

        let ty = self.with_selected_type_members(ty, cancellation)?;
        let end = CycleEnd::Type(ty);

        let cycle = if self.leads_to(end, self.stored_types(ty, cancellation)?, Self::stored_types, cancellation)? {
            TypeCycle::Storage
        } else if self.has_function_taking(end, ty, cancellation)? {
            TypeCycle::TotalFunction
        } else if self.has_shared_owner_of(end, ty, cancellation)? {
            TypeCycle::SharedOwner
        } else {
            return Ok(diagnostics);
        };

        if !self.reaches_reported_declaration(ty, cancellation)? {
            self.add_type_cycle(cycle, member.into(), &mut diagnostics)?;
        }

        Ok(diagnostics)
    }

    pub(super) fn add_type_cycle(
        &self,
        cycle: TypeCycle,
        member: AnySymbolId,
        diagnostics: &mut DiagnosticBag,
    ) -> Result<(), FactQueryError> {
        let anchor = self
            .symbol_graph()?
            .declaration_syntax_anchor(member)
            .expect("a source member keeps its declaration syntax");

        let span = SourceSpan::new(anchor.source_id(), anchor.range());

        let (kind, label, note) = match cycle {
            TypeCycle::TotalFunction => (
                DiagnosticKind::CheckingSelfTakingTotalFunction,
                DiagnosticLabelKind::SelfTakingTotalFunction,
                DiagnosticNoteKind::DropTotalOrTakeAnotherType,
            ),
            TypeCycle::SharedOwner => (
                DiagnosticKind::CheckingSelfOwningType,
                DiagnosticLabelKind::SelfOwningType,
                DiagnosticNoteKind::KeepSharedOwnerOutside,
            ),
            TypeCycle::Storage => (
                DiagnosticKind::CheckingRecursiveTypeRepresentation,
                DiagnosticLabelKind::InvalidTypeRepresentationContract,
                DiagnosticNoteKind::StoreRecursiveFieldIndirectly,
            ),
        };

        diagnostics.add(
            Diagnostic::new(DiagnosticId::from_index(diagnostics.len()), kind, SeverityKind::Error)
                .with_primary_span(span)
                .with_label(DiagnosticLabel::primary(label, span))
                .with_note(DiagnosticNote::new(note)),
        );

        Ok(())
    }

    /// Whether one of `types`, or a type that `next` leads to from one of them, is the end of a cycle.
    pub(super) fn leads_to(
        &self,
        end: CycleEnd,
        types: impl IntoIterator<Item = TypeId>,
        next: impl Fn(&Self, TypeId, &CancellationToken) -> Result<Vec<TypeId>, FactQueryError>,
        cancellation: &CancellationToken,
    ) -> Result<bool, FactQueryError> {
        let values = self.semantic_value_store()?;
        let mut walk = TypeWalk::new(values, types);

        while let Some(ty) = walk.next_type() {
            cancellation.check()?;

            if end.is(values, ty) {
                return Ok(true);
            }

            if !walk.repeats(TELLING_VERSIONS) {
                walk.add_parts(next(self, ty, cancellation)?);
            }
        }

        Ok(false)
    }

    /// Returns the types of the parts that lie in the storage of a value itself.
    pub(in crate::compilation) fn stored_types(
        &self,
        ty: TypeId,
        cancellation: &CancellationToken,
    ) -> Result<Vec<TypeId>, FactQueryError> {
        let values = self.semantic_value_store()?;

        let lies_elsewhere = match values.type_data(ty) {
            TypeData::Slice(_) | TypeData::Generator(_) | TypeData::OwnedIndirection { .. } => true,
            TypeData::Named { definition, .. } => {
                self.basic_type(*definition)
                    .is_some_and(|basic| basic.location != ContentLocation::Inside)
                    || self.available_compiler_known_symbols().type_representation(values, ty)
                        == Some(RepresentationRole::Future)
            }
            _ => false,
        };

        if lies_elsewhere {
            return Ok(Vec::new());
        }

        self.part_types(ty, cancellation)
    }

    /// Whether a type leads to a declaration that already has an error of its own about a cycle.
    fn reaches_reported_declaration(
        &self,
        ty: TypeId,
        cancellation: &CancellationToken,
    ) -> Result<bool, FactQueryError> {
        let values = self.semantic_value_store()?;
        let symbols = self.symbol_graph()?;
        let mut walk = TypeWalk::new(values, [ty]);

        while let Some(ty) = walk.next_type() {
            let reported = match values.type_data(ty) {
                TypeData::Named { definition, .. }
                    if symbols.symbol_origin(definition.into_any()) == Some(SymbolOrigin::Source) =>
                {
                    self.type_cycle_diagnostics(*definition, cancellation)?
                }
                TypeData::TraitView(application) => {
                    let definition = values.trait_application_data(*application).definition();

                    if symbols.symbol_origin(definition.into()) != Some(SymbolOrigin::Source) {
                        continue;
                    }

                    self.total_method_diagnostics(definition, cancellation)?
                }
                _ => DiagnosticBag::new(),
            };

            if !reported.is_empty() {
                return Ok(true);
            }

            if !walk.repeats(TELLING_VERSIONS) {
                walk.add_parts(self.contained_types(ty, cancellation)?);
                walk.add_parts(self.function_inputs(ty, cancellation)?);
            }
        }

        Ok(false)
    }
}
