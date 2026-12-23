//! Uses of generic declarations whose generic arguments the declaration can't work with.
//!
//! A generic declaration can compute a constant from its parameters, as in `[u8; 1 / N]`, or hold a value of a type
//! parameter. Its own check can't tell whether the constant has a value or the type has a fixed size, so the place that
//! gives the arguments reports the failure.

use std::collections::BTreeSet;

use bray_binder::SymbolQueryProvider;
use bray_bound_tree::{
    BoundBlockItem, BoundCallableTarget, BoundExpression, BoundExpressionId, BoundUnit, BoundUnitKey,
    CheckedExpressionSemantics, DeclaredValueTypeTemplates, SemanticSelection,
};
use bray_checker::{CheckerRequestContext, TypeNormalizer};
use bray_diagnostics::{
    Diagnostic, DiagnosticBag, DiagnosticId, DiagnosticLabel, DiagnosticLabelKind, DiagnosticRelatedLocation,
    DiagnosticRelatedLocationKind, DiagnosticStoredTypeProblem,
};
use bray_source::SourceSpan;
use bray_symbols::{
    AnySymbolId, CallableInstanceData, CallableSignatureQuery, GenericConstraintObligationKey, GenericSubstitutionId,
    ImplementationRequirementKey, NamedTypeSymbolId, ProofOutcome, SelfTypeContext, SymbolQueryRequest,
    TypeAssociatedLifecycleSlot, TypeExpressionTemplate, TypeId,
};

use super::application::{concrete_application, type_applications};
use super::instantiation::{span_of, storage_members, written_types};
use crate::compilation::Compilation;
use crate::compilation::binder::binding_query_error;
use crate::compilation::checker::CompilationCheckerContext;
use crate::compilation::constant::block_constant_key;
use crate::compilation::generic_constraint::KnownConditions;
use crate::compilation::lowering::selected_invocations;
use crate::fact::{CancellationToken, FactQueryError};

/// Why a generic declaration can't work with the generic arguments that a use gives it.
///
/// `written_at` is the code of the generic declaration that needs something else, unless another package has it.
enum FailedUse {
    /// It depends on something that has an error of its own.
    Reported,
    /// The arguments give a constant expression no value.
    Constant {
        diagnostic: Diagnostic,
        written_at: Option<SourceSpan>,
    },
    /// The arguments make a slice or a trait view of a type whose values the declaration holds.
    Unsized {
        problem: DiagnosticStoredTypeProblem,
        written_at: Option<SourceSpan>,
    },
}

/// What stands for the generic parameters of a declaration, and for `Self` in the body of a trait.
#[derive(Clone, Copy)]
struct Arguments {
    substitution: GenericSubstitutionId,
    contextual_self: Option<(SelfTypeContext, TypeId)>,
}

/// Searches generic declarations for what fails for the arguments that a use gives them.
pub(in crate::compilation) struct FailedUseSearch<'compilation> {
    compilation: &'compilation Compilation,
    cancellation: &'compilation CancellationToken,
    checker: CompilationCheckerContext<'compilation>,
    /// What the search has reached. None of it fails, except while the search follows one use.
    types: BTreeSet<TypeId>,
    callables: BTreeSet<CallableInstanceData>,
    /// The arguments that lead to the code being searched. A declaration can apply itself to ever larger arguments.
    applied: Vec<GenericSubstitutionId>,
}

type Search<T = ()> = Result<Result<T, FailedUse>, FactQueryError>;

impl<'compilation> FailedUseSearch<'compilation> {
    pub(in crate::compilation) fn new(
        compilation: &'compilation Compilation,
        cancellation: &'compilation CancellationToken,
    ) -> Result<Self, FactQueryError> {
        Ok(Self {
            compilation,
            cancellation,
            checker: compilation.checker_context(cancellation)?,
            types: BTreeSet::new(),
            callables: BTreeSet::new(),
            applied: Vec::new(),
        })
    }

    /// Reports the first failure for the arguments that `types` give.
    pub(super) fn report_types(
        &mut self,
        types: impl IntoIterator<Item = TypeId>,
        span: SourceSpan,
        diagnostics: &mut DiagnosticBag,
    ) -> Result<bool, FactQueryError> {
        let found = types
            .into_iter()
            .map(|ty| {
                let ty = self.compilation.applied_type(ty, self.cancellation)?;

                self.search_type(ty)
            })
            .find(|found| !matches!(found, Ok(Ok(()))));

        self.report(found.unwrap_or(Ok(Ok(()))), span, diagnostics)
    }

    /// Returns whether something fails for the arguments that `types` give.
    fn finds_failure(&mut self, types: impl IntoIterator<Item = TypeId>) -> Result<bool, FactQueryError> {
        for ty in types {
            let found = self.search_type(ty);

            if self.finish(found)?.is_some() {
                return Ok(true);
            }
        }

        Ok(false)
    }

    fn report(
        &mut self,
        found: Search,
        span: SourceSpan,
        diagnostics: &mut DiagnosticBag,
    ) -> Result<bool, FactQueryError> {
        let Some(failed) = self.finish(found)? else {
            return Ok(false);
        };

        let id = DiagnosticId::from_index(diagnostics.len());

        let (mut diagnostic, needed, written_at) = match failed {
            FailedUse::Reported => return Ok(true),
            FailedUse::Constant { diagnostic, written_at } => (
                failed_constant_diagnostic(id, span, &diagnostic),
                DiagnosticRelatedLocationKind::ConstantWithoutValue,
                written_at,
            ),
            FailedUse::Unsized { problem, written_at } => (
                bray_checker::invalid_stored_type_diagnostic(id, span, problem),
                DiagnosticRelatedLocationKind::FixedSizeNeeded,
                written_at,
            ),
        };

        if let Some(written_at) = written_at {
            diagnostic = diagnostic.with_related_location(DiagnosticRelatedLocation::new(needed, written_at));
        }

        diagnostics.add(diagnostic);

        Ok(true)
    }

    /// Returns what a search found. After a failure, the search forgets what it has reached, which has an error somewhere.
    fn finish(&mut self, found: Search) -> Result<Option<FailedUse>, FactQueryError> {
        let failed = match found {
            Ok(Ok(())) => return Ok(None),
            Ok(Err(failed)) => Some(failed),
            // A constant that needs itself is reported where it is written.
            Err(FactQueryError::Cycle(_)) => None,
            Err(error) => return Err(error),
        };

        self.types.clear();
        self.callables.clear();
        self.applied.clear();

        Ok(failed)
    }

    /// Searches the declarations of the types that `ty` applies to concrete arguments.
    fn search_type(&mut self, ty: TypeId) -> Search {
        if !self.types.insert(ty) {
            return Ok(Ok(()));
        }

        for application in type_applications(self.checker.semantic_values(), ty) {
            if application != ty && !self.types.insert(application) {
                continue;
            }

            let Some(application) = concrete_application(self.checker.semantic_values(), application) else {
                continue;
            };

            let satisfied = self.compilation.generic_constraint_satisfaction_with_cancellation(
                GenericConstraintObligationKey::new(application.owner, application.substitution),
                self.cancellation,
            )?;

            // Arguments that the `with(...)` clause doesn't allow have an error already.
            if *satisfied.value() != ProofOutcome::Proven {
                continue;
            }

            let (AnySymbolId::Struct(_) | AnySymbolId::Union(_)) = application.owner.symbol() else {
                continue;
            };

            let definition = NamedTypeSymbolId::try_from_any(application.owner.symbol())
                .expect("a struct or a union is a named type");

            let arguments = Arguments {
                substitution: application.substitution,
                contextual_self: None,
            };

            if let Err(failed) = self.search_applied(arguments, |search| search.search_fields(definition, arguments))? {
                return Ok(Err(failed));
            }

            if let Err(failed) = self.search_lifecycle(application.ty)? {
                return Ok(Err(failed));
            }
        }

        Ok(Ok(()))
    }

    /// Searches what runs at the end of a value of a type.
    fn search_lifecycle(&mut self, ty: TypeId) -> Search {
        for slot in [
            TypeAssociatedLifecycleSlot::Finalizer,
            TypeAssociatedLifecycleSlot::Destructor,
        ] {
            let selected = self.compilation.selected_lifecycle_signature(
                ty,
                slot,
                &KnownConditions::default(),
                self.cancellation,
            )?;

            if let Some((callable, _)) = selected.value()
                && let Err(failed) = self.search_callable(*callable, None)?
            {
                return Ok(Err(failed));
            }
        }

        Ok(Ok(()))
    }

    /// Searches a declaration, unless its arguments only grow from the ones that lead to it.
    fn search_applied(&mut self, arguments: Arguments, search: impl FnOnce(&mut Self) -> Search) -> Search {
        self.cancellation.check()?;

        if self.compilation.grows_from_any(arguments.substitution, &self.applied)? {
            return Ok(Ok(()));
        }

        self.applied.push(arguments.substitution);

        let found = search(self);

        self.applied.pop();

        found
    }

    fn search_fields(&mut self, definition: NamedTypeSymbolId, arguments: Arguments) -> Search {
        let representation = self
            .compilation
            .declared_type_representation_with_cancellation(definition, self.cancellation)?;

        for (field, template) in storage_members(representation.value().storage()) {
            let written_at = match field {
                Some(field) => self.compilation.written_type_span(field)?,
                None => None,
            };

            if let Err(failed) = self.search_written_type(template, written_at, arguments)? {
                return Ok(Err(failed));
            }
        }

        Ok(Ok(()))
    }

    fn search_written_type(
        &mut self,
        template: &TypeExpressionTemplate,
        written_at: Option<SourceSpan>,
        arguments: Arguments,
    ) -> Search {
        match self.compilation.resolve_declared_type(template, self.cancellation)? {
            Some(ty) => self.search_value_type(ty, written_at, arguments),
            None => Ok(Ok(())),
        }
    }

    /// Searches a type of a generic declaration that holds, takes or gives values of the type.
    fn search_value_type(&mut self, ty: TypeId, written_at: Option<SourceSpan>, arguments: Arguments) -> Search {
        let ty = match self.given_type(ty, written_at, arguments)? {
            Ok(Some(ty)) => ty,
            Ok(None) => return Ok(Ok(())),
            Err(failed) => return Ok(Err(failed)),
        };

        if let Some(problem) = bray_checker::stored_type_problem(self.checker.semantic_values(), ty) {
            return Ok(Err(FailedUse::Unsized { problem, written_at }));
        }

        self.search_type(ty)
    }

    /// Searches a type of a generic declaration, which can be the type of a place that holds no value of its own.
    fn search_open_type(&mut self, ty: TypeId, written_at: Option<SourceSpan>, arguments: Arguments) -> Search {
        match self.given_type(ty, written_at, arguments)? {
            Ok(Some(ty)) => self.search_type(ty),
            Ok(None) => Ok(Ok(())),
            Err(failed) => Ok(Err(failed)),
        }
    }

    /// Returns what a type of a generic declaration is for the given arguments, or `None` for a type without generic
    /// parameters, which was checked where it is written.
    fn given_type(&self, ty: TypeId, written_at: Option<SourceSpan>, arguments: Arguments) -> Search<Option<TypeId>> {
        let values = self.checker.semantic_values();

        if values.type_is_concrete(ty) {
            return Ok(Ok(None));
        }

        let mut ty = values
            .substitute_type(ty, arguments.substitution)
            .map_err(FactQueryError::SemanticValueStore)?;

        if let Some((context, subject)) = arguments.contextual_self {
            ty = values
                .substitute_contextual_self(ty, context, subject)
                .map_err(FactQueryError::SemanticValueStore)?;
        }

        let mut normalizer = TypeNormalizer::new(&self.checker, Some(arguments.substitution));
        let ty = normalizer.normalize_type(ty).map_err(FactQueryError::from)?;

        if let Some(failed) = first_failure(&normalizer.take_diagnostics(), written_at) {
            return Ok(Err(failed));
        }

        Ok(Ok(Some(ty)))
    }

    /// Searches what a call runs for the arguments that it gives.
    fn search_call(&mut self, callable: CallableInstanceData) -> Search {
        let mut normalizer = TypeNormalizer::new(&self.checker, None);

        let substitution = normalizer
            .normalize_substitution(callable.substitution())
            .map_err(FactQueryError::from)?;

        // An argument without a value has its own error.
        if normalizer.take_diagnostics().has_errors() {
            return Ok(Err(FailedUse::Reported));
        }

        self.search_callable(CallableInstanceData::new(callable.definition(), substitution), None)
    }

    /// Searches the signature and the body of a callable. The body of another package's callable isn't available.
    fn search_callable(
        &mut self,
        callable: CallableInstanceData,
        contextual_self: Option<(SelfTypeContext, TypeId)>,
    ) -> Search {
        let values = self.checker.semantic_values();
        let is_concrete = values.substitution_is_concrete(callable.substitution());

        // A declaration without parameters is checked on its own.
        let is_generic = contextual_self.is_some()
            || !values.generic_substitution_data(callable.substitution()).bindings().is_empty();

        if !is_concrete || !is_generic || !self.callables.insert(callable) {
            return Ok(Ok(()));
        }

        let arguments = Arguments {
            substitution: callable.substitution(),
            contextual_self,
        };

        self.search_applied(arguments, |search| {
            if let Err(failed) = search.search_signature(callable, arguments)? {
                return Ok(Err(failed));
            }

            match search.compilation.callable_body_key(callable.definition())? {
                Some(body) => search.search_body(&body, arguments),
                None => Ok(Ok(())),
            }
        })
    }

    fn search_signature(&mut self, callable: CallableInstanceData, arguments: Arguments) -> Search {
        let symbol = callable.definition().callable_symbol();

        let signature = self
            .compilation
            .binding_context(self.cancellation)?
            .resolve_symbol_query(SymbolQueryRequest::<CallableSignatureQuery>::new(symbol))
            .map_err(binding_query_error)?;

        if signature.diagnostics().has_errors() {
            return Ok(Ok(()));
        }

        let signature = signature.value();

        let parameters = signature
            .parameter_type_templates(self.checker.semantic_values())
            .expect("a checked signature has a callable type with one type for each parameter");

        let written = signature
            .parameters()
            .iter()
            .map(|parameter| AnySymbolId::from(*parameter))
            .zip(&parameters)
            .chain([(symbol.into_any(), signature.result())]);

        for (symbol, template) in written {
            let written_at = self.compilation.written_type_span(symbol)?;

            if let Err(failed) = self.search_written_type(template, written_at, arguments)? {
                return Ok(Err(failed));
            }
        }

        Ok(Ok(()))
    }

    fn search_body(&mut self, key: &BoundUnitKey, arguments: Arguments) -> Search {
        let compilation = self.compilation;

        // Cached queries share the Arc-backed identity of the unit.
        let bound = compilation.bound_unit_with_cancellation(key.clone(), self.cancellation)?;
        let declared = compilation.declared_value_type_templates_with_cancellation(key.clone(), self.cancellation)?;
        let semantics = compilation.expression_semantics_with_cancellation(key.clone(), self.cancellation)?;

        let storage = compilation.storage_plan_with_cancellation(key.clone(), self.cancellation)?;

        // The diagnostics of a storage plan include those of the results that it is made from.
        if storage.result().diagnostics().has_errors() {
            return Ok(Ok(()));
        }

        let bound = bound.result().value();
        let semantics = semantics.result().value();

        let constants = bound.tree().blocks().flat_map(|(_, block)| {
            block.items().iter().filter_map(|item| match item {
                BoundBlockItem::LocalConstant(constant) => constant.symbol(),
                BoundBlockItem::LocalBinding(_) | BoundBlockItem::Expression(_) => None,
            })
        });

        for constant in constants {
            let key = block_constant_key(bound, constant);
            let written_at = span_of(key.source().syntax());
            let term = compilation.embedded_unit_term(key.clone(), self.cancellation)?;
            let ty = compilation.block_constant_type(bound, constant, self.cancellation)?;
            let values = self.checker.semantic_values();

            // A constant that depends on no parameter is checked on its own.
            if values.constant_term_is_closed(*term.value()) && values.type_is_concrete(ty) {
                let own = compilation.embedded_constant_value_diagnostics(key, self.cancellation)?;

                if own.has_errors() {
                    return Ok(Err(FailedUse::Reported));
                }

                continue;
            }

            let mut diagnostics = DiagnosticBag::new();

            compilation.instantiated_block_constant_reference(
                bound,
                constant,
                arguments.substitution,
                arguments.contextual_self,
                self.cancellation,
                &mut diagnostics,
            )?;

            if let Some(failed) = first_failure(&diagnostics, Some(written_at)) {
                return Ok(Err(failed));
            }
        }

        for (template, span) in written_types(compilation.syntax_tree(), bound, declared.result().value()) {
            if let Err(failed) = self.search_written_type(template, Some(span), arguments)? {
                return Ok(Err(failed));
            }
        }

        for (expression, node) in bound.tree().expressions() {
            let span = span_of(node.origin().source_anchor().syntax());

            if let Some(ty) = semantics.types().expression(expression).filter(|ty| !ty.is_recovered())
                && let Err(failed) = self.search_open_type(ty.ty(), Some(span), arguments)?
            {
                return Ok(Err(failed));
            }

            let Some(selection) = semantics.selections().expression(expression) else {
                continue;
            };

            for (callable, requirement) in selected_callables(selection) {
                if let Err(failed) = self.search_open_call(callable, requirement, span, arguments)? {
                    return Ok(Err(failed));
                }
            }
        }

        let storage = storage.result().value();

        for plan in storage
            .access_plans()
            .iter()
            .filter(|plan| bray_checker::takes_place_value(storage, **plan))
        {
            let taken = storage.access(plan.access()).expect("an access plan names its access");

            let node = bound
                .view()
                .expression(plan.expression())
                .expect("an access plan names an expression of its unit");

            let span = span_of(node.origin().source_anchor().syntax());

            if let Err(failed) = self.search_value_type(taken.reached_type(), Some(span), arguments)? {
                return Ok(Err(failed));
            }
        }

        for nested in bound.nested_units() {
            if let Err(failed) = self.search_body(nested, arguments)? {
                return Ok(Err(failed));
            }
        }

        Ok(Ok(()))
    }

    /// Searches what a call in a generic declaration runs for the given arguments.
    fn search_open_call(
        &mut self,
        callable: CallableInstanceData,
        requirement: Option<ImplementationRequirementKey>,
        span: SourceSpan,
        arguments: Arguments,
    ) -> Search {
        let values = self.checker.semantic_values();

        // A call that gives concrete arguments was checked where it is written.
        if requirement.is_none() && values.substitution_is_concrete(callable.substitution()) {
            return Ok(Ok(()));
        }

        let mut substitution = values
            .substitute_generic_substitution(callable.substitution(), arguments.substitution)
            .map_err(FactQueryError::SemanticValueStore)?;

        if let Some((context, subject)) = arguments.contextual_self {
            substitution = values
                .substitute_contextual_self_in_substitution(substitution, context, subject)
                .map_err(FactQueryError::SemanticValueStore)?;
        }

        let mut normalizer = TypeNormalizer::new(&self.checker, Some(arguments.substitution));

        let substitution = normalizer.normalize_substitution(substitution).map_err(FactQueryError::from)?;

        if let Some(failed) = first_failure(&normalizer.take_diagnostics(), Some(span)) {
            return Ok(Err(failed));
        }

        let callable = CallableInstanceData::new(callable.definition(), substitution);

        let Some(requirement) = requirement else {
            return self.search_callable(callable, None);
        };

        let mut subject = values
            .substitute_type(requirement.subject(), arguments.substitution)
            .map_err(FactQueryError::SemanticValueStore)?;

        let mut application = values
            .substitute_trait_application(requirement.trait_application(), arguments.substitution)
            .map_err(FactQueryError::SemanticValueStore)?;

        if let Some((context, replacement)) = arguments.contextual_self {
            subject = values
                .substitute_contextual_self(subject, context, replacement)
                .map_err(FactQueryError::SemanticValueStore)?;

            application = values
                .substitute_contextual_self_in_application(application, context, replacement)
                .map_err(FactQueryError::SemanticValueStore)?;
        }

        let member = values
            .intern_callable_instance(callable)
            .map_err(FactQueryError::SemanticValueStore)?;

        let selected = self
            .checker
            .witness_callable(member, ImplementationRequirementKey::new(subject, application), &[])
            .map_err(FactQueryError::from)?;

        match selected {
            Some((callable, context, _)) => self.search_callable(callable, Some((context, subject))),
            None => Ok(Ok(())),
        }
    }
}

impl Compilation {
    /// Reports what fails in generic declarations for the generic arguments that a unit gives them.
    pub(in crate::compilation) fn failed_use_diagnostics(
        &self,
        bound: &BoundUnit,
        declared: &DeclaredValueTypeTemplates,
        semantics: &CheckedExpressionSemantics,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticBag, FactQueryError> {
        let mut search = FailedUseSearch::new(self, cancellation)?;
        let mut diagnostics = DiagnosticBag::new();

        for (template, span) in written_types(self.syntax_tree(), bound, declared) {
            let ty = self.resolve_declared_type(template, cancellation)?;

            search.report_types(ty, span, &mut diagnostics)?;
        }

        for (expression, node) in bound.tree().expressions() {
            let span = span_of(node.origin().source_anchor().syntax());
            let types = self.applied_expression_types(bound, semantics, expression, node, cancellation)?;

            if search.report_types(types, span, &mut diagnostics)? {
                continue;
            }

            let Some(selection) = semantics.selections().expression(expression) else {
                continue;
            };

            let operands = typed_operands(bound, node)
                .into_iter()
                .filter_map(|operand| semantics.types().expression(operand))
                .map(|ty| ty.ty());

            // The place that gives an operand its type reports what fails for the type.
            if search.finds_failure(operands)? {
                continue;
            }

            for (callable, _) in selected_callables(selection) {
                // An open call is checked where its arguments become concrete.
                let found = search.search_call(callable);

                if search.report(found, span, &mut diagnostics)? {
                    break;
                }
            }
        }

        Ok(diagnostics)
    }
}

/// Returns the operands of an operation whose types the operation can't decide. A call can decide the types of its
/// arguments, but not of its receiver.
fn typed_operands(bound: &BoundUnit, node: &BoundExpression) -> Vec<BoundExpressionId> {
    let BoundExpression::Call(call) = node else {
        return node.child_expressions().collect();
    };

    match bound.view().expression(call.callee()) {
        Some(BoundExpression::MemberAccess(member)) => vec![member.receiver()],
        _ => Vec::new(),
    }
}

/// Reports at `span` what is wrong with a constant expression of a generic declaration.
fn failed_constant_diagnostic(id: DiagnosticId, span: SourceSpan, failed: &Diagnostic) -> Diagnostic {
    let mut diagnostic = Diagnostic::new(id, failed.kind(), failed.severity())
        .with_primary_span(span)
        .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::InvalidConstantExpression, span));

    for argument in failed.args() {
        diagnostic = diagnostic.with_arg(argument.clone());
    }

    for note in failed.notes() {
        diagnostic = diagnostic.with_note(note.clone());
    }

    for location in failed.related_locations() {
        diagnostic = diagnostic.with_related_location(location.clone());
    }

    diagnostic
}

/// Returns the first error among the errors of evaluating the constant expressions written at `written_at`.
fn first_failure(diagnostics: &DiagnosticBag, written_at: Option<SourceSpan>) -> Option<FailedUse> {
    diagnostics.errors().next().map(|diagnostic| match diagnostic.primary_span() {
        // The place belongs to another constant, which the expression names.
        Some(span) if Some(span) != written_at => FailedUse::Reported,
        // The report outlives the evaluation that found the error.
        _ => FailedUse::Constant { diagnostic: diagnostic.clone(), written_at },
    })
}

/// Returns the callables that an expression runs. A call through a constraint has the requirement that selects the
/// implementation.
pub(in crate::compilation) fn selected_callables(
    selection: &SemanticSelection,
) -> Vec<(CallableInstanceData, Option<ImplementationRequirementKey>)> {
    let mut callables = Vec::new();

    match selection {
        SemanticSelection::Call(call) if call.resolution().trait_dispatch().is_some() => {
            if let BoundCallableTarget::Declaration(callable) = call.target() {
                return vec![(callable, call.resolution().trait_dispatch())];
            }
        }
        _ => selected_invocations(selection, &mut callables),
    }

    callables
        .into_iter()
        // Nothing here says which implementation such an operation of generic code runs.
        .filter(|callable| !matches!(callable.definition().symbol(), AnySymbolId::TraitCallableMember(_)))
        .map(|callable| (callable, None))
        .collect()
}
