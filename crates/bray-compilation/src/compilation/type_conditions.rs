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
    AnySymbolId, BorrowKind, CallableExecution, ConstantTermId, DeclaredStorageShape, ExecutionProperty,
    GenericConstraintTemplate, GenericDeclarationTemplateQuery, GenericOwnerId, GenericSubstitutionId,
    GenericTypeConstraintsQuery, ImplementationSymbolId, NamedTypeSymbolId, PredicateDomain, SelfTypeContext,
    SymbolQueryRequest, TraitApplicationId, TypeAssociatedLifecycleSlot, TypeCondition, TypeData, TypeId,
};

use super::Compilation;
use super::binder::binding_query_error;
use super::memory_fields::MemoryField;
use super::stated_conditions::stated_conditions;
use super::substitution::open_named_type;
use crate::fact::{CancellationToken, FactQueryError};

/// One part of a value whose type condition decides the condition of the whole value.
#[derive(Clone, Copy, Debug)]
struct ConditionPart {
    /// The field that holds the part, when the part is a field.
    field: Option<AnySymbolId>,
    /// The type of the part.
    ty: TypeId,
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

        let mut search = ConditionSearch::new(self, premises, cancellation);

        for part in search.fields(definition, *substitution)?.unwrap_or_default() {
            if !search.holds(condition, part.ty)? {
                return Ok(Some(part));
            }
        }

        Ok(None)
    }
}

impl Compilation {
    /// Returns the conditions about the thread, such as `main_thread_execution()`, that the types of values of `types`
    /// and of their parts require. A value of such a type never leaves the thread where it was created, so a body that
    /// receives one runs where they hold.
    pub(in crate::compilation) fn held_thread_conditions(
        &self,
        types: &[TypeId],
        cancellation: &CancellationToken,
    ) -> Result<Vec<ConstantTermId>, FactQueryError> {
        let search = ConditionSearch::new(self, &[], cancellation);
        let mut visited = BTreeSet::new();
        let mut found = Vec::new();

        for ty in types {
            search.thread_conditions(*ty, &mut visited, &mut found)?;
        }

        Ok(found)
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
    known: BTreeMap<(TypeCondition, TypeId), bool>,
    visiting: BTreeSet<(TypeCondition, TypeId)>,
    /// How deep the parts of a type may nest. A type whose parts grow with each level, such as a struct that holds itself
    /// with a larger type argument, never repeats, and past this depth it doesn't meet the condition.
    depth: usize,
    /// Whether `disposable` asks only that an end returns no error, so that an asynchronous end counts as one.
    errors_only: bool,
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
            known: BTreeMap::new(),
            visiting: BTreeSet::new(),
            depth: compilation.semantic_recursion_limit(),
            errors_only: false,
        }
    }

    fn holds(&mut self, condition: TypeCondition, ty: TypeId) -> Result<bool, FactQueryError> {
        let goal = (condition, ty);

        if self.premises.contains(&goal) {
            return Ok(true);
        }

        if let Some(holds) = self.known.get(&goal) {
            return Ok(*holds);
        }

        if self.visiting.len() >= self.depth {
            return Ok(false);
        }

        if !self.visiting.insert(goal) {
            return Ok(true);
        }

        let holds = self.holds_by_parts(condition, ty)?;

        self.visiting.remove(&goal);

        // An answer that relied on a type still being visited is final only once nothing is visited any more.
        if !holds || self.visiting.is_empty() {
            self.known.insert(goal, holds);
        }

        Ok(holds)
    }

    fn holds_by_parts(&mut self, condition: TypeCondition, ty: TypeId) -> Result<bool, FactQueryError> {
        let values = self.compilation.semantic_value_store()?;

        match values.type_data(ty) {
            // An invalid type was reported where it is written.
            TypeData::Error | TypeData::ExactInteger { .. } | TypeData::Callable(_) => Ok(true),
            TypeData::Borrow { kind, target } => match condition {
                TypeCondition::Transferable => match kind {
                    BorrowKind::Mutable => self.holds(condition, *target),
                    BorrowKind::Shared => self.shared_holds(*target),
                },
                TypeCondition::SelfContained => Ok(false),
                // A borrow doesn't end what it reaches.
                TypeCondition::Disposable => Ok(true),
            },
            TypeData::Tuple(elements) => self.all_hold(condition, elements.iter().copied()),
            TypeData::Array { element, .. }
            | TypeData::FlexibleArray(element)
            | TypeData::Slice(element)
            | TypeData::Nullable(element) => self.holds(condition, *element),
            TypeData::OwnedIndirection { target, .. } => {
                // Forming a box of a trait view requires the stored value to be disposable.
                if condition == TypeCondition::Disposable && matches!(values.type_data(*target), TypeData::TraitView(_))
                {
                    return Ok(true);
                }

                self.holds(condition, *target)
            }
            // The end of a generator ends the elements that it holds. Its type doesn't show whether it holds borrows or
            // values that can't move.
            TypeData::Generator(element) if condition == TypeCondition::Disposable => self.holds(condition, *element),
            TypeData::Generator(_) => Ok(false),
            TypeData::TraitView(application) => {
                let definition = values.trait_application_data(*application).definition();
                let subject = values.intern_type(TypeData::ContextualSelf(SelfTypeContext::Trait(definition)))?;

                self.trait_states(definition.into(), condition, subject)
            }
            TypeData::Named { definition, substitution } => {
                self.named_holds(condition, ty, *definition, *substitution, Access::Owned)
            }
            TypeData::ContextualSelf(SelfTypeContext::NamedType(_) | SelfTypeContext::Implementation(_)) => {
                self.holds(condition, self.compilation.self_subject(ty, self.cancellation)?)
            }
            // Only what the enclosing declarations state is known of an open type.
            TypeData::TypeParameter(_)
            | TypeData::ContextualSelf(SelfTypeContext::Trait(_))
            | TypeData::TypeValuedMemberProjection { .. } => Ok(false),
        }
    }

    /// Returns whether threads can share a value of a type, which is whether a shared borrow of it is transferable.
    fn shared_holds(&mut self, ty: TypeId) -> Result<bool, FactQueryError> {
        let values = self.compilation.semantic_value_store()?;
        let condition = TypeCondition::Transferable;

        match values.type_data(ty) {
            TypeData::Error | TypeData::ExactInteger { .. } | TypeData::Callable(_) => Ok(true),
            TypeData::Borrow { target, .. } => self.holds(condition, self.shared(*target)?),
            TypeData::Tuple(elements) => {
                for element in elements.iter().copied() {
                    if !self.holds(condition, self.shared(element)?)? {
                        return Ok(false);
                    }
                }

                Ok(true)
            }
            TypeData::Array { element, .. }
            | TypeData::FlexibleArray(element)
            | TypeData::Slice(element)
            | TypeData::Nullable(element)
            | TypeData::OwnedIndirection { target: element, .. } => self.holds(condition, self.shared(*element)?),
            TypeData::Generator(_) => Ok(false),
            TypeData::TraitView(application) => {
                let definition = values.trait_application_data(*application).definition();
                let subject = values.intern_type(TypeData::ContextualSelf(SelfTypeContext::Trait(definition)))?;

                self.trait_states(definition.into(), condition, self.shared(subject)?)
            }
            TypeData::Named { definition, substitution } => {
                self.named_holds(condition, ty, *definition, *substitution, Access::Shared)
            }
            TypeData::ContextualSelf(SelfTypeContext::NamedType(_) | SelfTypeContext::Implementation(_)) => {
                let subject = self.compilation.self_subject(ty, self.cancellation)?;

                self.holds(condition, self.shared(subject)?)
            }
            TypeData::TypeParameter(_)
            | TypeData::ContextualSelf(SelfTypeContext::Trait(_))
            | TypeData::TypeValuedMemberProjection { .. } => Ok(false),
        }
    }

    /// Returns whether a type condition holds for a named type, or for a shared borrow of it.
    fn named_holds(
        &mut self,
        condition: TypeCondition,
        ty: TypeId,
        definition: NamedTypeSymbolId,
        substitution: GenericSubstitutionId,
        access: Access,
    ) -> Result<bool, FactQueryError> {
        let values = self.compilation.semantic_value_store()?;
        let available = self.compilation.available_compiler_known_symbols();

        if condition == TypeCondition::Transferable && self.requires_main_thread(definition)? {
            return Ok(false);
        }

        if let Some((field, content)) = self.compilation.memory_field(definition, substitution)?
            && let Some(holds) = self.memory_field_holds(field, condition, content, access)?
        {
            return Ok(holds);
        }

        if let Some(role) = available.type_representation(values, ty) {
            let argument = || {
                available
                    .unary_representation_argument(values, role, ty)
                    .expect("a protected representation keeps its payload type")
            };

            let holds = match role {
                RepresentationRole::RawPointer | RepresentationRole::DevicePointer => {
                    condition == TypeCondition::Disposable
                }
                RepresentationRole::Atomic => self.holds(condition, argument())?,
                RepresentationRole::Uninit if access == Access::Shared => {
                    self.holds(condition, self.shared(argument())?)?
                }
                RepresentationRole::Uninit => self.holds(condition, argument())?,
                RepresentationRole::Future => self.errors_only && condition == TypeCondition::Disposable,
                RepresentationRole::Task => match condition {
                    TypeCondition::Transferable if access == Access::Shared => {
                        self.holds(condition, self.shared(argument())?)?
                    }
                    TypeCondition::Transferable => self.holds(condition, argument())?,
                    TypeCondition::Disposable => self.errors_only,
                    TypeCondition::SelfContained => false,
                },
                role if role.numeric_kind().is_some() => true,
                RepresentationRole::ScalarBool
                | RepresentationRole::ScalarChar
                | RepresentationRole::Unit
                | RepresentationRole::Never
                | RepresentationRole::String
                | RepresentationRole::PanicReport
                | RepresentationRole::FunctionPointer => true,
                _ => return self.fields_hold(condition, ty, definition, substitution, access),
            };

            return Ok(holds);
        }

        self.fields_hold(condition, ty, definition, substitution, access)
    }

    /// Returns whether a condition holds for a memory field type whose content has type `content`, or nothing when it
    /// follows from the fields of the type as usual.
    fn memory_field_holds(
        &mut self,
        field: MemoryField,
        condition: TypeCondition,
        content: TypeId,
        access: Access,
    ) -> Result<Option<bool>, FactQueryError> {
        let holds = match (condition, field) {
            (TypeCondition::Transferable, MemoryField::Guarded) => self.holds(condition, content)?,
            (TypeCondition::Transferable, MemoryField::OwnedPointer) => match access {
                Access::Owned => self.holds(condition, content)?,
                Access::Shared => self.holds(condition, self.shared(content)?)?,
            },
            (TypeCondition::Transferable, MemoryField::SharedPointer | MemoryField::SharedOwner) => {
                self.holds(condition, content)? && self.holds(condition, self.shared(content)?)?
            }
            (TypeCondition::SelfContained, MemoryField::OwnedPointer | MemoryField::SharedPointer) => {
                self.holds(condition, content)?
            }
            // A trait view can hide another owner of the same memory, and owners that reach each other never end.
            (TypeCondition::SelfContained, MemoryField::SharedOwner) => {
                self.holds(condition, content)? && !self.may_hold_trait_view(content, &mut BTreeSet::new())?
            }
            // Owners end what they hold. Guarded storage holds its field, and a shared pointer ends nothing.
            (TypeCondition::SelfContained, MemoryField::Guarded) | (_, MemoryField::SharedPointer) => return Ok(None),
            (TypeCondition::Disposable, _) => self.holds(condition, content)?,
        };

        Ok(Some(holds))
    }

    /// Adds the conditions about the thread that a type and the types of its parts require. Only what the type shows
    /// counts, so an open type or a trait view adds nothing.
    fn thread_conditions(
        &self,
        ty: TypeId,
        visited: &mut BTreeSet<TypeId>,
        found: &mut Vec<ConstantTermId>,
    ) -> Result<(), FactQueryError> {
        if visited.len() >= self.depth || !visited.insert(ty) {
            return Ok(());
        }

        let values = self.compilation.semantic_value_store()?;

        let parts = match values.type_data(ty) {
            TypeData::Error
            | TypeData::ExactInteger { .. }
            | TypeData::Callable(_)
            | TypeData::TraitView(_)
            | TypeData::Generator(_)
            | TypeData::TypeParameter(_)
            | TypeData::ContextualSelf(_)
            | TypeData::TypeValuedMemberProjection { .. } => Vec::new(),
            TypeData::Tuple(elements) => elements.to_vec(),
            TypeData::Borrow { target: element, .. }
            | TypeData::Array { element, .. }
            | TypeData::FlexibleArray(element)
            | TypeData::Slice(element)
            | TypeData::Nullable(element)
            | TypeData::OwnedIndirection { target: element, .. } => vec![*element],
            TypeData::Named { definition, substitution } => {
                let declared = self
                    .compilation
                    .declared_type_requirements(definition.into_any(), self.cancellation)?;

                for requirement in declared.value() {
                    if requirement.domain() != PredicateDomain::Execution {
                        continue;
                    }

                    if let Some(condition) = requirement.condition() {
                        let condition = values
                            .substitute_constant_term(condition, *substitution)
                            .map_err(FactQueryError::SemanticValueStore)?;

                        if !found.contains(&condition) {
                            found.push(condition);
                        }
                    }
                }

                if let Some((_, content)) = self.compilation.memory_field(*definition, *substitution)? {
                    vec![content]
                } else {
                    self.fields(*definition, *substitution)?
                        .unwrap_or_default()
                        .into_iter()
                        .map(|part| part.ty)
                        .collect()
                }
            }
        };

        for part in parts {
            self.thread_conditions(part, visited, found)?;
        }

        Ok(())
    }

    /// Returns whether a part of a value of a type may be a trait view. An open type may be one.
    fn may_hold_trait_view(&self, ty: TypeId, visited: &mut BTreeSet<TypeId>) -> Result<bool, FactQueryError> {
        if !visited.insert(ty) {
            return Ok(false);
        }

        let values = self.compilation.semantic_value_store()?;

        let parts = match values.type_data(ty) {
            TypeData::TraitView(_)
            | TypeData::Generator(_)
            | TypeData::TypeParameter(_)
            | TypeData::ContextualSelf(_)
            | TypeData::TypeValuedMemberProjection { .. } => return Ok(true),
            TypeData::Error | TypeData::ExactInteger { .. } | TypeData::Callable(_) | TypeData::Borrow { .. } => {
                Vec::new()
            }
            TypeData::Tuple(elements) => elements.to_vec(),
            TypeData::Array { element, .. }
            | TypeData::FlexibleArray(element)
            | TypeData::Slice(element)
            | TypeData::Nullable(element)
            | TypeData::OwnedIndirection { target: element, .. } => vec![*element],
            TypeData::Named { definition, substitution } => {
                if let Some((_, content)) = self.compilation.memory_field(*definition, *substitution)? {
                    vec![content]
                } else {
                    match self.fields(*definition, *substitution)? {
                        Some(fields) => fields.into_iter().map(|part| part.ty).collect(),
                        None => Vec::new(),
                    }
                }
            }
        };

        for part in parts {
            if self.may_hold_trait_view(part, visited)? {
                return Ok(true);
            }
        }

        Ok(false)
    }

    fn fields_hold(
        &mut self,
        condition: TypeCondition,
        ty: TypeId,
        definition: NamedTypeSymbolId,
        substitution: GenericSubstitutionId,
        access: Access,
    ) -> Result<bool, FactQueryError> {
        if condition == TypeCondition::Disposable && !self.ends_anywhere(ty)? {
            return Ok(false);
        }

        let Some(fields) = self.fields(definition, substitution)? else {
            // A foreign type whose parts aren't known is only disposable.
            return Ok(condition == TypeCondition::Disposable);
        };

        for part in fields {
            let part = match access {
                Access::Owned => part.ty,
                Access::Shared => self.shared(part.ty)?,
            };

            if !self.holds(condition, part)? {
                return Ok(false);
            }
        }

        Ok(true)
    }

    /// Returns the fields of a struct or union with their types in this application, or nothing when the type doesn't
    /// show its parts.
    fn fields(
        &self,
        definition: NamedTypeSymbolId,
        substitution: GenericSubstitutionId,
    ) -> Result<Option<Vec<ConditionPart>>, FactQueryError> {
        let representation = self
            .compilation
            .declared_type_representation_with_cancellation(definition, self.cancellation)?;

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
                let ty = self
                    .compilation
                    .resolve_codegen_type(template, substitution, self.cancellation)?;

                Ok(ConditionPart { field, ty })
            })
            .collect::<Result<Vec<_>, _>>()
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

    fn all_hold(
        &mut self,
        condition: TypeCondition,
        types: impl IntoIterator<Item = TypeId>,
    ) -> Result<bool, FactQueryError> {
        for ty in types {
            if !self.holds(condition, ty)? {
                return Ok(false);
            }
        }

        Ok(true)
    }

    fn shared(&self, target: TypeId) -> Result<TypeId, FactQueryError> {
        Ok(self
            .compilation
            .semantic_value_store()?
            .intern_type(TypeData::Borrow { kind: BorrowKind::Shared, target })?)
    }
}
