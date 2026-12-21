//! Whether a type condition holds for a type. A condition follows from the parts of the type, and from what the
//! enclosing generic declarations state about the types that are still open.

use std::collections::{BTreeMap, BTreeSet};

use bray_binder::SymbolQueryProvider;
use bray_compiler_known::{ImplementationHook, RepresentationRole};
use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticBag, DiagnosticId, DiagnosticKind, DiagnosticLabel, DiagnosticLabelKind,
    DiagnosticName, DiagnosticNote, DiagnosticNoteKind, SeverityKind,
};
use bray_source::SourceSpan;
use bray_symbols::{
    AnySymbolId, BorrowKind, CallableExecution, DeclaredStorageShape, ExecutionProperty, GenericConstraintTemplate,
    GenericDeclarationTemplateQuery, GenericOwnerId, GenericSubstitutionId, GenericTypeConstraintsQuery,
    ImplementationSymbolId, NamedTypeSymbolId, SelfTypeContext, SymbolQueryRequest, TraitApplicationId,
    TypeAssociatedLifecycleSlot, TypeCondition, TypeData, TypeId, TypeWalk,
};

use super::Compilation;
use super::binder::binding_query_error;
use super::memory_fields::MemoryField;
use super::stated_conditions::stated_conditions;
use super::substitution::open_named_type;
use crate::fact::{CancellationToken, FactQueryError};

/// One part of a value whose type condition decides the condition of the whole value.
#[derive(Clone, Copy, Debug)]
pub(in crate::compilation) struct ConditionPart {
    /// The field that holds the part, when the part is a field.
    pub(in crate::compilation) field: Option<AnySymbolId>,
    /// The type of the part.
    pub(in crate::compilation) ty: TypeId,
}

impl Compilation {
    /// Returns whether a type condition holds for a type, where `premises` are the conditions that the enclosing generic
    /// declarations state.
    pub(in crate::compilation) fn type_condition_holds(
        &self,
        condition: TypeCondition,
        ty: TypeId,
        premises: &[(TypeCondition, TypeId)],
        cancellation: &CancellationToken,
    ) -> Result<bool, FactQueryError> {
        ConditionSearch::new(self, premises, cancellation).holds(condition, ty)
    }

    /// Returns the values that an async body keeps across an `await` although they can't move to another thread, each
    /// at the first `await` that keeps it.
    pub(in crate::compilation) fn untransferable_kept_values(
        &self,
        key: &bray_bound_tree::BoundUnitKey,
        ownership: &bray_checker::body::BodyOwnership<'_>,
        unit: &bray_ir::MirUnit,
        cancellation: &CancellationToken,
    ) -> Result<Vec<bray_checker::body::KeptValue>, FactQueryError> {
        let kept = bray_checker::body::kept_values(ownership);

        if kept.is_empty() {
            return Ok(kept);
        }

        let premises = self.stated_type_conditions(key, cancellation)?;
        let mut transferable = BTreeMap::new();
        let mut reported = BTreeSet::new();
        let mut untransferable = Vec::new();

        for value in kept {
            let ty = unit.storage(value.storage).expect("a kept value belongs to its body").ty();

            let holds = match transferable.get(&ty) {
                Some(holds) => *holds,
                None => {
                    let holds = self.type_condition_holds(TypeCondition::Transferable, ty, &premises, cancellation)?;

                    *transferable.entry(ty).or_insert(holds)
                }
            };

            if !holds && reported.insert(value.storage) {
                untransferable.push(value);
            }
        }

        Ok(untransferable)
    }

    /// Returns whether a value of `ty` can end on a successful exit, given what the enclosing declarations state: its end
    /// returns no error that no code receives, and it doesn't have to wait unless the body `can_wait`.
    pub(in crate::compilation) fn can_end_on_success(
        &self,
        ty: TypeId,
        premises: &[(TypeCondition, TypeId)],
        can_wait: bool,
        cancellation: &CancellationToken,
    ) -> Result<bool, FactQueryError> {
        let mut search = ConditionSearch::new(self, premises, cancellation);

        search.errors_only = can_wait;

        search.holds(TypeCondition::Disposable, ty)
    }

    /// Returns whether the finalizer of a type, if it has one, returns no error and doesn't have to wait unless the
    /// body `can_wait`.
    pub(in crate::compilation) fn finalizer_can_end_on_success(
        &self,
        ty: TypeId,
        can_wait: bool,
        cancellation: &CancellationToken,
    ) -> Result<bool, FactQueryError> {
        let mut search = ConditionSearch::new(self, &[], cancellation);

        search.errors_only = can_wait;

        search.ends_anywhere(ty)
    }

    /// Checks the type conditions that a struct or union states about itself against its parts.
    pub(in crate::compilation) fn declared_type_condition_diagnostics(
        &self,
        definition: NamedTypeSymbolId,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticBag, FactQueryError> {
        let owner = GenericOwnerId::try_new(definition.into_any()).expect("a named type owns its static constraints");
        let context = self.binding_context(cancellation)?;

        let template = context
            .resolve_symbol_query(SymbolQueryRequest::<GenericDeclarationTemplateQuery>::new(owner))
            .map_err(binding_query_error)?;

        let checked = context
            .resolve_symbol_query(SymbolQueryRequest::<GenericTypeConstraintsQuery>::new(owner))
            .map_err(binding_query_error)?;

        let mut diagnostics = DiagnosticBag::new();

        // A clause with errors was reported where it is written.
        if checked.diagnostics().has_errors() {
            return Ok(diagnostics);
        }

        let values = self.semantic_value_store()?;
        let ty = open_named_type(&context, definition)?;
        let own = values.intern_type(TypeData::ContextualSelf(SelfTypeContext::NamedType(definition)))?;
        let constraints = checked.value().constraints();

        let premises = stated_conditions(constraints)
            .filter(|(_, subject)| *subject != own && *subject != ty)
            .collect::<Vec<_>>();

        for constraint in template.value().constraints() {
            let GenericConstraintTemplate::Condition { ordinal, unit, condition, .. } = constraint else {
                continue;
            };

            let subject = constraints
                .iter()
                .find(|checked| checked.ordinal() == *ordinal)
                .and_then(|checked| checked.condition_requirement())
                .map(|(_, subject)| subject);

            if subject.is_none_or(|subject| subject != own && subject != ty)
                || self.type_condition_holds(*condition, ty, &premises, cancellation)?
            {
                continue;
            }

            let span = SourceSpan::new(unit.source_id(), unit.range());
            let id = DiagnosticId::from_index(diagnostics.len());
            let checker = self.checker_context(cancellation)?;

            let diagnostic = match self.blocking_field(*condition, definition, &premises, cancellation)? {
                Some(ConditionPart { field: Some(field), ty: part }) => {
                    let symbols = self.symbol_graph()?;
                    let name = symbols.member_name(field).expect("a field has a name");

                    Diagnostic::new(id, DiagnosticKind::CheckingTypeConditionFieldNotSatisfied, SeverityKind::Error)
                        .with_arg(DiagnosticArg::declaration_name(DiagnosticName::of(&condition)))
                        .with_arg(DiagnosticArg::referenced_name(DiagnosticName::of(name)))
                        .with_arg(DiagnosticArg::actual_type(
                            bray_checker::diagnostic_type(&checker, part).map_err(FactQueryError::from)?,
                        ))
                        .with_note(DiagnosticNote::new(DiagnosticNoteKind::ChangeFieldTypeOrStateCondition))
                }
                _ => Diagnostic::new(id, DiagnosticKind::CheckingTypeConditionNotSatisfied, SeverityKind::Error)
                    .with_arg(DiagnosticArg::actual_type(
                        bray_checker::diagnostic_type(&checker, ty).map_err(FactQueryError::from)?,
                    ))
                    .with_arg(DiagnosticArg::declaration_name(DiagnosticName::of(&condition)))
                    .with_note(DiagnosticNote::new(DiagnosticNoteKind::StateConditionForTypeParameters)),
            };

            diagnostics.add(
                diagnostic
                    .with_primary_span(span)
                    .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::UnsatisfiedTypeCondition, span)),
            );
        }

        Ok(diagnostics)
    }

    /// Checks that the subject of a trait implementation satisfies the type conditions that the trait states about
    /// `Self`.
    pub(in crate::compilation) fn implementation_condition_diagnostics(
        &self,
        implementation: ImplementationSymbolId,
        subject: TypeId,
        trait_application: TraitApplicationId,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticBag, FactQueryError> {
        let context = self.binding_context(cancellation)?;
        let values = self.semantic_value_store()?;
        let definition = values.trait_application_data(trait_application).definition();

        let stated_by = |owner: AnySymbolId| {
            let owner = GenericOwnerId::try_new(owner).expect("traits and implementations own static constraints");

            context
                .resolve_symbol_query(SymbolQueryRequest::<GenericTypeConstraintsQuery>::new(owner))
                .map_err(binding_query_error)
        };

        let required = stated_by(definition.into())?;
        let declared = stated_by(implementation.into_any())?;
        let premises = stated_conditions(declared.value().constraints()).collect::<Vec<_>>();
        let mut diagnostics = DiagnosticBag::new();

        for (condition, stated) in stated_conditions(required.value().constraints()) {
            let ty = values.substitute_contextual_self(stated, SelfTypeContext::Trait(definition), subject)?;

            // A condition that doesn't speak of `Self` is the trait's own premise.
            if ty == stated || self.type_condition_holds(condition, ty, &premises, cancellation)? {
                continue;
            }

            let anchor = self
                .symbol_graph()?
                .declaration_syntax_anchor(implementation.into_any())
                .expect("a source implementation keeps its declaration syntax");

            let span = SourceSpan::new(anchor.source_id(), anchor.range());
            let checker = self.checker_context(cancellation)?;

            diagnostics.add(
                Diagnostic::new(
                    DiagnosticId::from_index(diagnostics.len()),
                    DiagnosticKind::CheckingTypeConditionNotSatisfied,
                    SeverityKind::Error,
                )
                .with_arg(DiagnosticArg::actual_type(
                    bray_checker::diagnostic_type(&checker, ty).map_err(FactQueryError::from)?,
                ))
                .with_arg(DiagnosticArg::declaration_name(DiagnosticName::of(&condition)))
                .with_primary_span(span)
                .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::UnsatisfiedTypeCondition, span))
                .with_note(DiagnosticNote::new(DiagnosticNoteKind::ImplementForSatisfyingTypes)),
            );
        }

        Ok(diagnostics)
    }

    /// Returns the first field of a struct or union whose type keeps a type condition from holding for the type, where
    /// `premises` are the conditions that the declaration states about its type parameters.
    fn blocking_field(
        &self,
        condition: TypeCondition,
        definition: NamedTypeSymbolId,
        premises: &[(TypeCondition, TypeId)],
        cancellation: &CancellationToken,
    ) -> Result<Option<ConditionPart>, FactQueryError> {
        let ty = open_named_type(&self.binding_context(cancellation)?, definition)?;

        let TypeData::Named { substitution, .. } = self.semantic_value_store()?.type_data(ty) else {
            panic!("an open named type is named");
        };

        let search = ConditionSearch::new(self, premises, cancellation);

        for part in self.type_fields(definition, *substitution, cancellation)?.unwrap_or_default() {
            if !search.holds(condition, part.ty)? {
                return Ok(Some(part));
            }
        }

        Ok(None)
    }
}

impl Compilation {
    /// Returns the fields of a struct or union with their types in this application, or nothing when the type doesn't
    /// show its parts.
    pub(in crate::compilation) fn type_fields(
        &self,
        definition: NamedTypeSymbolId,
        substitution: GenericSubstitutionId,
        cancellation: &CancellationToken,
    ) -> Result<Option<Vec<ConditionPart>>, FactQueryError> {
        let representation = self.declared_type_representation_with_cancellation(definition, cancellation)?;

        let declared = representation.value();

        // An invalid declaration was reported where it is written.
        if declared.is_recovered() || declared.is_incomplete() {
            return Ok(Some(Vec::new()));
        }

        if declared.opaque_size().is_some() {
            return Ok(None);
        }

        let members: Vec<_> = match declared.storage() {
            DeclaredStorageShape::Structure(members) => members
                .iter()
                .map(|member| (member.field().map(AnySymbolId::from), member.ty()))
                .collect(),
            DeclaredStorageShape::Union(variants) => variants
                .iter()
                .flat_map(|variant| variant.members().iter())
                .map(|member| (member.field().map(AnySymbolId::from), member.ty()))
                .collect(),
        };

        members
            .into_iter()
            .map(|(field, template)| {
                let ty = self.resolve_codegen_type(template, substitution, cancellation)?;

                Ok(ConditionPart { field, ty })
            })
            .collect::<Result<Vec<_>, _>>()
            .map(Some)
    }
}

/// Whether a question is about a value itself or about a shared borrow of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Access {
    Owned,
    Shared,
}

/// A search for whether type conditions hold. A type that is reached again through its own parts is taken to satisfy the
/// condition, so only its other parts can keep the condition from holding.
struct ConditionSearch<'compilation> {
    compilation: &'compilation Compilation,
    premises: &'compilation [(TypeCondition, TypeId)],
    cancellation: &'compilation CancellationToken,
    /// Whether `disposable` asks only that an end returns no error, so that an asynchronous end counts as one.
    errors_only: bool,
}

/// The types that must satisfy a condition for another type to satisfy it, or nothing when that type can't.
type NeededTypes = Option<Vec<TypeId>>;

/// A type that satisfies a condition whatever its parts are, if `holds`.
fn holds_alone(holds: bool) -> NeededTypes {
    holds.then(Vec::new)
}

impl<'compilation> ConditionSearch<'compilation> {
    fn new(
        compilation: &'compilation Compilation,
        premises: &'compilation [(TypeCondition, TypeId)],
        cancellation: &'compilation CancellationToken,
    ) -> Self {
        Self {
            compilation,
            premises,
            cancellation,
            errors_only: false,
        }
    }

    fn holds(&self, condition: TypeCondition, ty: TypeId) -> Result<bool, FactQueryError> {
        let mut walk = TypeWalk::new(self.compilation.semantic_value_store()?, [ty]);

        while let Some(ty) = walk.next_type() {
            self.cancellation.check()?;

            if self.premises.contains(&(condition, ty)) {
                continue;
            }

            let Some(needed) = self.needed_types(condition, ty)? else {
                return Ok(false);
            };

            walk.add_parts(needed);
        }

        // Nothing shows that the condition holds for a type without an end.
        Ok(!walk.is_endless())
    }

    /// Returns the types that must satisfy a condition for `ty` to satisfy it.
    fn needed_types(&self, condition: TypeCondition, ty: TypeId) -> Result<NeededTypes, FactQueryError> {
        let values = self.compilation.semantic_value_store()?;

        match values.type_data(ty) {
            // An invalid type was reported where it is written.
            TypeData::Error | TypeData::ExactInteger { .. } | TypeData::Callable(_) => Ok(holds_alone(true)),
            TypeData::Borrow { kind, target } => match condition {
                TypeCondition::Transferable => match kind {
                    BorrowKind::Mutable => Ok(Some(vec![*target])),
                    BorrowKind::Shared => self.types_needed_to_share(*target),
                },
                TypeCondition::SelfContained => Ok(None),
                // A borrow doesn't end what it reaches.
                TypeCondition::Disposable => Ok(holds_alone(true)),
            },
            TypeData::Tuple(elements) => Ok(Some(elements.to_vec())),
            // A generator finishes producing before anything iterates it, so its parts are the elements that it holds.
            TypeData::Array { element, .. }
            | TypeData::FlexibleArray(element)
            | TypeData::Slice(element)
            | TypeData::Nullable(element)
            | TypeData::Generator(element) => Ok(Some(vec![*element])),
            TypeData::OwnedIndirection { target, .. } => {
                // Forming a box of a trait view requires the stored value to be disposable.
                if condition == TypeCondition::Disposable && matches!(values.type_data(*target), TypeData::TraitView(_))
                {
                    return Ok(holds_alone(true));
                }

                Ok(Some(vec![*target]))
            }
            TypeData::TraitView(application) => {
                let definition = values.trait_application_data(*application).definition();
                let subject = values.intern_type(TypeData::ContextualSelf(SelfTypeContext::Trait(definition)))?;

                self.trait_states(definition.into(), condition, subject).map(holds_alone)
            }
            TypeData::Named { definition, substitution } => {
                self.types_needed_by_named(condition, ty, *definition, *substitution, Access::Owned)
            }
            TypeData::ContextualSelf(SelfTypeContext::NamedType(_) | SelfTypeContext::Implementation(_)) => {
                Ok(Some(vec![self.compilation.self_subject(ty, self.cancellation)?]))
            }
            // Only what the enclosing declarations state is known of an open type.
            TypeData::TypeParameter(_)
            | TypeData::ContextualSelf(SelfTypeContext::Trait(_))
            | TypeData::TypeValuedMemberProjection { .. } => Ok(None),
        }
    }

    /// Returns the types that must be transferable for threads to share a value of `ty`, which is for a shared borrow of
    /// it to be transferable.
    fn types_needed_to_share(&self, ty: TypeId) -> Result<NeededTypes, FactQueryError> {
        let values = self.compilation.semantic_value_store()?;
        let condition = TypeCondition::Transferable;

        match values.type_data(ty) {
            TypeData::Error | TypeData::ExactInteger { .. } | TypeData::Callable(_) => Ok(holds_alone(true)),
            TypeData::Borrow { target, .. } => Ok(Some(vec![self.shared(*target)?])),
            TypeData::Tuple(elements) => elements
                .iter()
                .map(|element| self.shared(*element))
                .collect::<Result<_, _>>()
                .map(Some),
            TypeData::Array { element, .. }
            | TypeData::FlexibleArray(element)
            | TypeData::Slice(element)
            | TypeData::Nullable(element)
            | TypeData::OwnedIndirection { target: element, .. }
            | TypeData::Generator(element) => Ok(Some(vec![self.shared(*element)?])),
            TypeData::TraitView(application) => {
                let definition = values.trait_application_data(*application).definition();
                let subject = values.intern_type(TypeData::ContextualSelf(SelfTypeContext::Trait(definition)))?;

                self.trait_states(definition.into(), condition, self.shared(subject)?)
                    .map(holds_alone)
            }
            TypeData::Named { definition, substitution } => {
                self.types_needed_by_named(condition, ty, *definition, *substitution, Access::Shared)
            }
            TypeData::ContextualSelf(SelfTypeContext::NamedType(_) | SelfTypeContext::Implementation(_)) => {
                let subject = self.compilation.self_subject(ty, self.cancellation)?;

                Ok(Some(vec![self.shared(subject)?]))
            }
            TypeData::TypeParameter(_)
            | TypeData::ContextualSelf(SelfTypeContext::Trait(_))
            | TypeData::TypeValuedMemberProjection { .. } => Ok(None),
        }
    }

    /// Returns the types that must satisfy a condition for a named type, or a shared borrow of it, to satisfy it.
    fn types_needed_by_named(
        &self,
        condition: TypeCondition,
        ty: TypeId,
        definition: NamedTypeSymbolId,
        substitution: GenericSubstitutionId,
        access: Access,
    ) -> Result<NeededTypes, FactQueryError> {
        let values = self.compilation.semantic_value_store()?;
        let available = self.compilation.available_compiler_known_symbols();

        if condition == TypeCondition::Transferable && self.requires_main_thread(definition)? {
            return Ok(None);
        }

        if let Some((field, content)) = self.compilation.memory_field(definition, substitution)?
            && !memory_field_follows_its_fields(field, condition)
        {
            return self.types_needed_by_memory_field(field, condition, content, access);
        }

        if let Some(role) = available.type_representation(values, ty) {
            let argument = || {
                available
                    .unary_representation_argument(values, role, ty)
                    .expect("a protected representation keeps its payload type")
            };

            let needed = match role {
                RepresentationRole::RawPointer | RepresentationRole::DevicePointer => {
                    holds_alone(condition == TypeCondition::Disposable)
                }
                RepresentationRole::Atomic => Some(vec![argument()]),
                RepresentationRole::Uninit if access == Access::Shared => Some(vec![self.shared(argument())?]),
                RepresentationRole::Uninit => Some(vec![argument()]),
                RepresentationRole::Future => holds_alone(self.errors_only && condition == TypeCondition::Disposable),
                RepresentationRole::Task => match condition {
                    TypeCondition::Transferable if access == Access::Shared => Some(vec![self.shared(argument())?]),
                    TypeCondition::Transferable => Some(vec![argument()]),
                    TypeCondition::Disposable => holds_alone(self.errors_only),
                    TypeCondition::SelfContained => None,
                },
                role if role.numeric_kind().is_some() => holds_alone(true),
                RepresentationRole::ScalarBool
                | RepresentationRole::ScalarChar
                | RepresentationRole::Unit
                | RepresentationRole::Never
                | RepresentationRole::String
                | RepresentationRole::PanicReport
                | RepresentationRole::FunctionPointer => holds_alone(true),
                _ => return self.types_needed_by_fields(condition, ty, definition, substitution, access),
            };

            return Ok(needed);
        }

        self.types_needed_by_fields(condition, ty, definition, substitution, access)
    }

    /// Returns the types that must satisfy a condition for a memory field type whose content has type `content`.
    fn types_needed_by_memory_field(
        &self,
        field: MemoryField,
        condition: TypeCondition,
        content: TypeId,
        access: Access,
    ) -> Result<NeededTypes, FactQueryError> {
        if condition == TypeCondition::Transferable {
            return Ok(Some(match (field, access) {
                (MemoryField::Guarded, _) | (MemoryField::OwnedPointer, Access::Owned) => vec![content],
                (MemoryField::OwnedPointer, Access::Shared) => vec![self.shared(content)?],
                (MemoryField::SharedPointer | MemoryField::SharedOwner, _) => vec![content, self.shared(content)?],
            }));
        }

        // A trait view can hide another owner of the same memory, and owners that reach each other never end.
        if condition == TypeCondition::SelfContained
            && field == MemoryField::SharedOwner
            && self.may_hold_trait_view(content)?
        {
            return Ok(None);
        }

        Ok(Some(vec![content]))
    }

    /// Returns whether a part of a value of a type may be a trait view. An open type may be one.
    fn may_hold_trait_view(&self, ty: TypeId) -> Result<bool, FactQueryError> {
        let values = self.compilation.semantic_value_store()?;
        let mut walk = TypeWalk::new(values, [ty]);

        while let Some(ty) = walk.next_type() {
            match values.type_data(ty) {
                TypeData::TraitView(_)
                | TypeData::TypeParameter(_)
                | TypeData::ContextualSelf(_)
                | TypeData::TypeValuedMemberProjection { .. } => return Ok(true),
                TypeData::Error | TypeData::ExactInteger { .. } | TypeData::Callable(_) | TypeData::Borrow { .. } => {}
                TypeData::Tuple(elements) => walk.add_parts(elements.iter().copied()),
                TypeData::Array { element, .. }
                | TypeData::FlexibleArray(element)
                | TypeData::Slice(element)
                | TypeData::Nullable(element)
                | TypeData::OwnedIndirection { target: element, .. }
                | TypeData::Generator(element) => walk.add_parts([*element]),
                TypeData::Named { definition, substitution } => {
                    if let Some((_, content)) = self.compilation.memory_field(*definition, *substitution)? {
                        walk.add_parts([content]);
                    } else if let Some(fields) =
                        self.compilation.type_fields(*definition, *substitution, self.cancellation)?
                    {
                        walk.add_parts(fields.into_iter().map(|part| part.ty));
                    }
                }
            }
        }

        Ok(walk.is_endless())
    }

    fn types_needed_by_fields(
        &self,
        condition: TypeCondition,
        ty: TypeId,
        definition: NamedTypeSymbolId,
        substitution: GenericSubstitutionId,
        access: Access,
    ) -> Result<NeededTypes, FactQueryError> {
        if condition == TypeCondition::Disposable && !self.ends_anywhere(ty)? {
            return Ok(None);
        }

        let Some(fields) = self.compilation.type_fields(definition, substitution, self.cancellation)? else {
            // A foreign type whose parts aren't known is only disposable.
            return Ok(holds_alone(condition == TypeCondition::Disposable));
        };

        fields
            .into_iter()
            .map(|part| match access {
                Access::Owned => Ok(part.ty),
                Access::Shared => self.shared(part.ty),
            })
            .collect::<Result<_, _>>()
            .map(Some)
    }

    /// Whether the finalizer of a type, if it has one, can run anywhere: it is synchronous and returns no error.
    fn ends_anywhere(&self, ty: TypeId) -> Result<bool, FactQueryError> {
        let finalizer = self.compilation.selected_lifecycle_signature(
            ty,
            TypeAssociatedLifecycleSlot::Finalizer,
            self.cancellation,
        )?;

        let Some((finalizer_callable, signature)) = finalizer.value() else {
            return Ok(true);
        };

        let values = self.compilation.semantic_value_store()?;

        let TypeData::Callable(callable) = values.type_data(signature.callable_type()) else {
            panic!("a finalizer has a callable type");
        };

        let returns_error = self
            .compilation
            .available_compiler_known_symbols()
            .type_representation(values, callable.result())
            == Some(RepresentationRole::Result);

        if returns_error {
            return Ok(false);
        }

        if self.errors_only || callable.execution() == CallableExecution::Synchronous {
            return Ok(true);
        }

        // An async finalizer that always promises to be pure and total has nothing to wait for, so its graceful step is
        // discharged without running it.
        let contract = self
            .compilation
            .declared_execution_contract(*finalizer_callable, self.cancellation)?;

        Ok(contract.domains.iter().any(|domain| {
            domain.entry.is_empty()
                && [ExecutionProperty::Pure, ExecutionProperty::Total]
                    .iter()
                    .all(|property| domain.properties.contains(property))
        }))
    }

    /// Whether a struct or union states `requires(main_thread_execution())`, so that its values never leave the main
    /// thread.
    fn requires_main_thread(&self, definition: NamedTypeSymbolId) -> Result<bool, FactQueryError> {
        let requirements = self
            .compilation
            .declared_type_requirements(definition.into_any(), self.cancellation)?;

        let values = self.compilation.semantic_value_store()?;
        let available = self.compilation.available_compiler_known_symbols();

        Ok(requirements.value().iter().any(|requirement| {
            requirement.execution_requirement(values, available).is_some_and(|requirement| {
                available.symbol_implementation(requirement.declaration())
                    == Some(ImplementationHook::MainThreadExecution)
            })
        }))
    }

    /// Whether a trait states a type condition about `subject`, which is `Self` or a shared borrow of it.
    fn trait_states(
        &self,
        definition: AnySymbolId,
        condition: TypeCondition,
        subject: TypeId,
    ) -> Result<bool, FactQueryError> {
        let owner = GenericOwnerId::try_new(definition).expect("a trait owns its static constraints");

        let constraints = self
            .compilation
            .binding_context(self.cancellation)?
            .resolve_symbol_query(SymbolQueryRequest::<GenericTypeConstraintsQuery>::new(owner))
            .map_err(binding_query_error)?;

        Ok(constraints
            .value()
            .constraints()
            .iter()
            .any(|constraint| constraint.condition_requirement() == Some((condition, subject))))
    }

    fn shared(&self, target: TypeId) -> Result<TypeId, FactQueryError> {
        Ok(self
            .compilation
            .semantic_value_store()?
            .intern_type(TypeData::Borrow { kind: BorrowKind::Shared, target })?)
    }
}

/// Whether a condition holds for a memory field type if it holds for the fields of that type. Guarded storage holds its
/// content in a field, and a shared pointer ends nothing.
const fn memory_field_follows_its_fields(field: MemoryField, condition: TypeCondition) -> bool {
    matches!(
        (condition, field),
        (TypeCondition::SelfContained, MemoryField::Guarded) | (TypeCondition::Disposable, MemoryField::SharedPointer)
    )
}
