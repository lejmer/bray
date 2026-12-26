//! Whether a type condition holds for a type. A condition follows from the parts of the type, and from what the
//! enclosing generic declarations state about the types that are still open.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use bray_binder::SymbolQueryProvider;
use bray_compiler_known::{ImplementationHook, RepresentationRole};
use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticBag, DiagnosticKind, DiagnosticLabel, DiagnosticLabelKind, DiagnosticName,
    DiagnosticNote, DiagnosticNoteKind, SeverityKind,
};
use bray_symbols::{
    AnySymbolId, CallableExecution, CheckedConstraintKind, DeclaredLayoutMode, GenericConstraintTemplate,
    GenericDeclarationTemplateQuery, GenericOwnerId, GenericSubstitutionId, GenericTypeConstraintsQuery,
    NamedTypeSymbolId, ProofOutcome, SelfTypeContext, SymbolQueryRequest, TypeAssociatedLifecycleSlot, TypeCondition,
    TypeData, TypeId, TypeWalk,
};

use super::Compilation;
use super::binder::binding_query_error;
use super::lifecycle::finalizer_has_nothing_to_do;
use super::stated_conditions::stated_conditions;
use super::substitution::open_named_type;
use super::trait_refinement::applied_refined_trait_application;
use super::type_parts::TypePart;
use crate::compilation::generic_constraint::KnownConditions;
use crate::fact::{CancellationToken, FactQueryError};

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

    /// Returns the values that an async body keeps across an `await` although they can't move to another thread, and the
    /// statics of the current thread that it still borrows there, each at the first `await` that keeps it. A task changes
    /// its thread only when its inputs can move, so a value that can move whenever they can isn't one.
    pub(in crate::compilation) fn untransferable_kept_values(
        &self,
        key: &bray_bound_tree::BoundUnitKey,
        guards: &[bray_symbols::CheckedConstraintKind],
        ownership: &bray_checker::flow::BodyOwnership<'_>,
        unit: &bray_ir::MirUnit,
        cancellation: &CancellationToken,
    ) -> Result<Vec<bray_checker::flow::KeptValue>, FactQueryError> {
        let kept = bray_checker::flow::kept_values(ownership);

        if kept.is_empty() {
            return Ok(kept);
        }

        let premises = self.stated_type_conditions(key, guards, cancellation)?;
        let mut transferable = BTreeMap::new();
        let mut reported = BTreeSet::new();
        let mut untransferable = Vec::new();

        for value in kept {
            let data = unit.storage(value.storage).expect("a kept value belongs to its body");
            let ty = data.ty();

            let holds = match transferable.get(&ty) {
                _ if matches!(data.kind(), bray_ir::MirStorageKind::Static(_)) => false,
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

        if untransferable.is_empty() {
            return Ok(untransferable);
        }

        let Some(needed) = self.types_needed_by_inputs(key, cancellation)? else {
            return Ok(Vec::new());
        };

        let premises = needed
            .into_iter()
            .map(|ty| (TypeCondition::Transferable, ty))
            .chain(premises)
            .collect::<Vec<_>>();

        let mut kept = Vec::new();

        for value in untransferable {
            let data = unit.storage(value.storage).expect("a kept value belongs to its body");

            if matches!(data.kind(), bray_ir::MirStorageKind::Static(_))
                || !self.type_condition_holds(TypeCondition::Transferable, data.ty(), &premises, cancellation)?
            {
                kept.push(value);
            }
        }

        Ok(kept)
    }

    /// Returns the types that must be transferable for all inputs of a body to be, or `None` when an input isn't
    /// transferable for any type argument.
    fn types_needed_by_inputs(
        &self,
        key: &bray_bound_tree::BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<Option<Vec<TypeId>>, FactQueryError> {
        let inputs = self.input_types(key, cancellation)?;
        let mut search = ConditionSearch::new(self, &[], cancellation);

        search.open_types_satisfy = true;

        if !search.all_hold(TypeCondition::Transferable, &inputs)? {
            return Ok(None);
        }

        let mut walk = TypeWalk::new(self.semantic_value_store()?, inputs);
        let mut needed = Vec::new();

        while let Some(ty) = walk.next_type() {
            // A type that satisfies the condition in several ways doesn't need the parts of any one of them.
            if let [parts] = search.needed_types(TypeCondition::Transferable, ty)?.as_slice() {
                walk.add_parts(parts.iter().copied());
            }

            needed.push(ty);
        }

        Ok(Some(needed))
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

        search.obstacles = EndObstacles::for_body(can_wait);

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

        search.obstacles = EndObstacles::for_body(can_wait);

        for needed in search.ways_to_end(ty)? {
            if search.all_hold(TypeCondition::Disposable, &needed)? {
                return Ok(true);
            }
        }

        Ok(false)
    }

    /// Returns whether the end of a value may have to wait, whether or not it can return an error. An open type isn't
    /// known to. A future or a task doesn't count, because its end finds out whether there is anything to wait for.
    pub(in crate::compilation) fn end_may_wait(
        &self,
        ty: TypeId,
        cancellation: &CancellationToken,
    ) -> Result<bool, FactQueryError> {
        let mut search = ConditionSearch::new(self, &[], cancellation);

        search.obstacles = EndObstacles::Waits;
        search.open_types_satisfy = true;

        Ok(!search.holds(TypeCondition::Disposable, ty)?)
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

            let span = unit.span();
            let checker = self.checker_context(cancellation)?;

            let diagnostic = match self.blocking_field(*condition, definition, &premises, cancellation)? {
                Some(TypePart { field: Some(field), ty: part, .. }) => {
                    let symbols = self.symbol_graph()?;
                    let name = symbols.member_name(field).expect("a field has a name");

                    Diagnostic::new(DiagnosticKind::CheckingTypeConditionFieldNotSatisfied, SeverityKind::Error)
                        .with_arg(DiagnosticArg::declaration_name(DiagnosticName::of(&condition)))
                        .with_arg(DiagnosticArg::referenced_name(DiagnosticName::of(name)))
                        .with_arg(DiagnosticArg::actual_type(
                            bray_checker::diagnostic_type(&checker, part).map_err(FactQueryError::from)?,
                        ))
                        .with_note(DiagnosticNote::new(DiagnosticNoteKind::ChangeFieldTypeOrStateCondition))
                }
                _ => Diagnostic::new(DiagnosticKind::CheckingTypeConditionNotSatisfied, SeverityKind::Error)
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

    /// Returns the first field of a struct or union whose type keeps a type condition from holding for the type, where
    /// `premises` are the conditions that the declaration states about its type parameters.
    fn blocking_field(
        &self,
        condition: TypeCondition,
        definition: NamedTypeSymbolId,
        premises: &[(TypeCondition, TypeId)],
        cancellation: &CancellationToken,
    ) -> Result<Option<TypePart>, FactQueryError> {
        let ty = open_named_type(&self.binding_context(cancellation)?, definition)?;

        let TypeData::Named { substitution, .. } = self.semantic_value_store()?.type_data(ty) else {
            panic!("an open named type is named");
        };

        // The representation of a type doesn't follow from one of its fields.
        if condition.is_about_representation() {
            return Ok(None);
        }

        let search = ConditionSearch::new(self, premises, cancellation);

        for part in self
            .type_fields(definition, *substitution, cancellation)?
            .unwrap_or_default()
            .iter()
        {
            if !search.holds(condition, part.ty)? {
                return Ok(Some(*part));
            }
        }

        Ok(None)
    }
}

/// A search for whether type conditions hold. A type that is reached again through its own parts is taken to satisfy the
/// condition, so only its other parts can keep the condition from holding.
struct ConditionSearch<'compilation> {
    compilation: &'compilation Compilation,
    premises: &'compilation [(TypeCondition, TypeId)],
    cancellation: &'compilation CancellationToken,
    obstacles: EndObstacles,
    /// Whether an open type satisfies a condition that nothing states about it, because some type argument does.
    open_types_satisfy: bool,
}

/// What `disposable` asks that an end doesn't do.
#[derive(Clone, Copy, Eq, PartialEq)]
enum EndObstacles {
    ErrorsAndWaits,
    Errors,
    Waits,
}

impl EndObstacles {
    const fn for_body(can_wait: bool) -> Self {
        if can_wait {
            Self::Errors
        } else {
            Self::ErrorsAndWaits
        }
    }
}

/// The ways in which a type can satisfy a condition, each with the types that must satisfy it too. Without any, the type
/// can't satisfy it.
type NeededTypes = Vec<Vec<TypeId>>;

/// A type that satisfies a condition whatever its parts are, if `holds`.
fn holds_alone(holds: bool) -> NeededTypes {
    if holds {
        vec![Vec::new()]
    } else {
        Vec::new()
    }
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
            obstacles: EndObstacles::ErrorsAndWaits,
            open_types_satisfy: false,
        }
    }

    fn holds(&self, condition: TypeCondition, ty: TypeId) -> Result<bool, FactQueryError> {
        self.all_hold(condition, &[ty])
    }

    /// Whether a condition holds for each of some types. A type that needs itself satisfies the condition when nothing
    /// else keeps it from doing so.
    fn all_hold(&self, condition: TypeCondition, types: &[TypeId]) -> Result<bool, FactQueryError> {
        let mut walk = TypeWalk::new(self.compilation.semantic_value_store()?, types.iter().copied());
        let mut candidates = Vec::new();
        let mut has_choice = false;

        while let Some(ty) = walk.next_type() {
            self.cancellation.check()?;

            let ways = if self.states(self.premises.iter().copied(), condition, ty)? {
                holds_alone(true)
            } else {
                self.needed_types(condition, ty)?
            };

            has_choice |= ways.len() > 1;

            // Without a choice, every type that the walk reaches is needed.
            if ways.is_empty() && !has_choice {
                return Ok(false);
            }

            walk.add_parts(ways.iter().flatten().copied());
            candidates.push((ty, ways));
        }

        // The walk didn't visit every type when one has no end, and nothing shows that the condition holds for the others.
        let mut holding = candidates.iter().map(|(ty, _)| *ty).collect::<HashSet<_>>();

        loop {
            let count = holding.len();

            // Types come before what they need, so the way back finds most of the others at once.
            for (ty, ways) in candidates.iter().rev() {
                if !ways.iter().any(|needed| needed.iter().all(|ty| holding.contains(ty))) {
                    holding.remove(ty);
                }
            }

            if holding.len() == count {
                return Ok(types.iter().all(|ty| holding.contains(ty)));
            }
        }
    }

    /// Returns the ways in which `ty` can satisfy a condition.
    fn needed_types(&self, condition: TypeCondition, ty: TypeId) -> Result<NeededTypes, FactQueryError> {
        let values = self.compilation.semantic_value_store()?;

        match values.type_data(ty) {
            // An invalid type was reported where it is written.
            TypeData::Error | TypeData::ExactInteger { .. } => Ok(holds_alone(true)),
            TypeData::Named { definition, substitution } if condition.is_about_representation() => {
                self.types_needed_by_representation(condition, ty, *definition, *substitution)
            }
            TypeData::Named { definition, substitution } => {
                self.types_needed_by_named(condition, ty, *definition, *substitution)
            }
            TypeData::ContextualSelf(SelfTypeContext::NamedType(_) | SelfTypeContext::Implementation(_)) => {
                Ok(vec![vec![self.compilation.self_subject(ty, self.cancellation)?]])
            }
            // Only what the enclosing declarations state is known of an open type.
            TypeData::TypeParameter(_)
            | TypeData::ContextualSelf(SelfTypeContext::Trait(_))
            | TypeData::TypeValuedMemberProjection { .. } => Ok(holds_alone(self.open_types_satisfy)),
            // Every integer and every atomic type has a name.
            _ if condition.is_about_representation() => Ok(holds_alone(false)),
            TypeData::Callable(_) => Ok(holds_alone(true)),
            TypeData::Borrow { target, .. } => match condition {
                TypeCondition::Transferable => Ok(vec![vec![*target]]),
                // A borrow doesn't end what it reaches.
                _ => Ok(holds_alone(condition == TypeCondition::Disposable)),
            },
            TypeData::Tuple(elements) => Ok(vec![elements.to_vec()]),
            // A generator finishes producing before anything iterates it, so its parts are the elements that it holds.
            TypeData::Array { element, .. }
            | TypeData::FlexibleArray(element)
            | TypeData::Slice(element)
            | TypeData::Nullable(element)
            | TypeData::Generator(element) => Ok(vec![vec![*element]]),
            TypeData::OwnedIndirection { target, .. } => {
                // Forming a box of a trait view requires the stored value to be disposable.
                if condition == TypeCondition::Disposable && matches!(values.type_data(*target), TypeData::TraitView(_))
                {
                    return Ok(holds_alone(true));
                }

                Ok(vec![vec![*target]])
            }
            TypeData::TraitView(application) => {
                let context = self.compilation.binding_context(self.cancellation)?;

                let implemented = applied_refined_trait_application(&context, *application)
                    .map_err(binding_query_error)?
                    .unwrap_or(*application);

                let definition = values.trait_application_data(implemented).definition();
                let subject = values.intern_type(TypeData::ContextualSelf(SelfTypeContext::Trait(definition)))?;

                self.trait_states(definition.into(), condition, subject).map(holds_alone)
            }
        }
    }

    /// Returns the ways in which a named type can satisfy a condition about its representation.
    fn types_needed_by_representation(
        &self,
        condition: TypeCondition,
        ty: TypeId,
        definition: NamedTypeSymbolId,
        substitution: GenericSubstitutionId,
    ) -> Result<NeededTypes, FactQueryError> {
        let values = self.compilation.semantic_value_store()?;

        let role = self
            .compilation
            .available_compiler_known_symbols()
            .type_representation(values, ty);

        if condition == TypeCondition::Integer {
            return Ok(holds_alone(role.is_some_and(|role| role.integer_representation().is_some())));
        }

        let declared = self
            .compilation
            .declared_type_representation_with_cancellation(definition, self.cancellation)?;

        // An invalid declaration was reported where it is written.
        if declared.value().is_recovered() {
            return Ok(holds_alone(true));
        }

        // A transparent structure is represented exactly as its field.
        if role.is_none()
            && declared.value().layout() == DeclaredLayoutMode::Transparent
            && let Some(fields) = self.compilation.type_fields(definition, substitution, self.cancellation)?
        {
            return Ok(vec![fields.iter().map(|part| part.ty).collect()]);
        }

        let representation = self.compilation.atomic_representation_for_type(ty, self.cancellation)?;

        Ok(holds_alone(representation.is_some()))
    }

    /// Returns the ways in which a named type can satisfy a condition about what it contains.
    fn types_needed_by_named(
        &self,
        condition: TypeCondition,
        ty: TypeId,
        definition: NamedTypeSymbolId,
        substitution: GenericSubstitutionId,
    ) -> Result<NeededTypes, FactQueryError> {
        let values = self.compilation.semantic_value_store()?;
        let available = self.compilation.available_compiler_known_symbols();

        if condition == TypeCondition::Transferable && self.requires_main_thread(definition)? {
            return Ok(holds_alone(false));
        }

        let role = available.type_representation(values, ty);

        match role {
            // The type doesn't show what the value reaches. A raw pointer ends nothing.
            Some(RepresentationRole::RawPointer | RepresentationRole::DevicePointer) => {
                return Ok(holds_alone(condition == TypeCondition::Disposable));
            }
            // Someone has to finish these. They can hold borrows that their type doesn't show, but a task takes only what
            // can move to another thread.
            Some(RepresentationRole::Future | RepresentationRole::Task)
                if condition != TypeCondition::Transferable || role == Some(RepresentationRole::Future) =>
            {
                return Ok(holds_alone(
                    self.obstacles != EndObstacles::ErrorsAndWaits && condition == TypeCondition::Disposable,
                ));
            }
            _ => {}
        }

        if let Some((basic, content)) = self.compilation.basic_content_of(definition, substitution)? {
            return Ok(match condition {
                TypeCondition::Disposable if !basic.ends_content => holds_alone(true),
                // A trait view can hide another owner of the same memory, and owners that reach each other never end.
                TypeCondition::SelfContained
                    if basic.ends_content && basic.shares_content && self.may_hold_trait_view(content)? =>
                {
                    Vec::new()
                }
                _ => vec![vec![content]],
            });
        }

        if role.is_some_and(holds_plain_data) {
            return Ok(holds_alone(true));
        }

        self.types_needed_by_fields(condition, ty, definition, substitution)
    }

    /// Returns whether a part of a value of a type may be a trait view. An open type may be one.
    fn may_hold_trait_view(&self, ty: TypeId) -> Result<bool, FactQueryError> {
        let values = self.compilation.semantic_value_store()?;
        let mut walk = TypeWalk::new(values, [ty]);

        while let Some(ty) = walk.next_type() {
            if matches!(
                values.type_data(ty),
                TypeData::TraitView(_)
                    | TypeData::TypeParameter(_)
                    | TypeData::ContextualSelf(_)
                    | TypeData::TypeValuedMemberProjection { .. }
            ) {
                return Ok(true);
            }

            walk.add_parts(self.compilation.part_types(ty, self.cancellation)?);
        }

        Ok(walk.is_endless())
    }

    fn types_needed_by_fields(
        &self,
        condition: TypeCondition,
        ty: TypeId,
        definition: NamedTypeSymbolId,
        substitution: GenericSubstitutionId,
    ) -> Result<NeededTypes, FactQueryError> {
        let mut ways = if condition == TypeCondition::Disposable {
            self.ways_to_end(ty)?
        } else {
            holds_alone(true)
        };

        let Some(fields) = self.compilation.type_fields(definition, substitution, self.cancellation)? else {
            // A foreign type whose parts aren't known is only disposable.
            return Ok(if condition == TypeCondition::Disposable {
                ways
            } else {
                Vec::new()
            });
        };

        for needed in &mut ways {
            needed.extend(fields.iter().map(|part| part.ty));
        }

        Ok(ways)
    }

    /// Returns the ways in which the finalizer of a type, if it has one, can run anywhere: it is synchronous and returns no
    /// error, or it promises to have nothing to do where the types of a way are disposable.
    fn ways_to_end(&self, ty: TypeId) -> Result<NeededTypes, FactQueryError> {
        let compilation = self.compilation;

        let selected =
            compilation.selected_lifecycle_callable(ty, TypeAssociatedLifecycleSlot::Finalizer, self.cancellation)?;

        let Some(finalizer) = *selected.value() else {
            return Ok(holds_alone(true));
        };

        // What the finalizer promises in its groups can depend on the condition that this search decides, so this reads
        // only the types of its signature. The check of the declaration reports what is wrong with them.
        let signature = compilation.resolve_callable_signature_types(
            &compilation.binding_context(self.cancellation)?,
            finalizer,
            &compilation.checker_context(self.cancellation)?,
            &mut DiagnosticBag::new(),
        )?;

        let Some(signature) = signature else {
            return Ok(holds_alone(true));
        };

        let values = compilation.semantic_value_store()?;

        let TypeData::Callable(callable) = values.type_data(signature.callable_type()) else {
            panic!("a finalizer has a callable type");
        };

        let symbols = compilation.available_compiler_known_symbols();
        let result = callable.result();

        let fails = self.obstacles != EndObstacles::Waits
            && symbols.type_representation(values, result) == Some(RepresentationRole::Result);

        let waits = self.obstacles != EndObstacles::Errors && callable.execution() == CallableExecution::Asynchronous;

        if !fails && !waits {
            return Ok(holds_alone(true));
        }

        let common = compilation.common_execution_contract(finalizer, self.cancellation)?;

        if finalizer_has_nothing_to_do(values, symbols, &common.domains, result)? {
            return Ok(holds_alone(true));
        }

        let contracts = compilation.reliable_contracts(finalizer.definition().callable_symbol(), self.cancellation)?;
        let mut ways = Vec::new();

        for contract in contracts.iter() {
            if finalizer_has_nothing_to_do(values, symbols, &contract.domains, result)? {
                ways.extend(self.types_needed_by_guards(&contract.conditions, finalizer.substitution())?);
            }
        }

        Ok(ways)
    }

    /// Returns the types that must be disposable for some static guards to hold, or nothing when another one doesn't hold.
    fn types_needed_by_guards(
        &self,
        guards: &[CheckedConstraintKind],
        substitution: GenericSubstitutionId,
    ) -> Result<Option<Vec<TypeId>>, FactQueryError> {
        let known = KnownConditions::default();
        let mut needed = Vec::new();

        for guard in guards {
            let guard = self.compilation.applied_condition(*guard, substitution, self.cancellation)?;

            // This search decides the condition itself, because a type can contain itself. A search that ignores what
            // `disposable` forbids asks for less than the guard does.
            if let CheckedConstraintKind::Condition { condition: TypeCondition::Disposable, subject } = guard
                && self.obstacles == EndObstacles::ErrorsAndWaits
            {
                needed.push(subject);
            } else if self.compilation.static_condition_outcome(guard, &known, self.cancellation)?
                != ProofOutcome::Proven
            {
                return Ok(None);
            }
        }

        Ok(Some(needed))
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

    /// Whether a trait states a type condition about `Self`.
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

        self.states(stated_conditions(constraints.value().constraints()), condition, subject)
    }

    /// Whether some stated conditions say that a condition holds for a type. A borrow is transferable exactly when what it
    /// borrows is, so both say the same.
    fn states(
        &self,
        stated: impl IntoIterator<Item = (TypeCondition, TypeId)>,
        condition: TypeCondition,
        ty: TypeId,
    ) -> Result<bool, FactQueryError> {
        let values = self.compilation.semantic_value_store()?;

        Ok(stated.into_iter().any(|(stated, subject)| {
            stated == condition
                && (subject == ty || condition == TypeCondition::Transferable && values.unborrowed_type(subject) == ty)
        }))
    }
}

/// Whether values of a built-in type hold only plain data, or functions, whatever the condition is.
fn holds_plain_data(role: RepresentationRole) -> bool {
    role.numeric_kind().is_some()
        || matches!(
            role,
            RepresentationRole::ScalarBool
                | RepresentationRole::ScalarChar
                | RepresentationRole::Unit
                | RepresentationRole::Never
                | RepresentationRole::String
                | RepresentationRole::PanicReport
                | RepresentationRole::FunctionPointer
        )
}
