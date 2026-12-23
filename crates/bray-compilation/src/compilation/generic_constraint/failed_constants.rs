//! Constant expressions of generic declarations that have no value for some generic arguments.
//!
//! A generic declaration can compute a constant from its parameters, as in `[u8; 1 / N]`. Its own check can't evaluate
//! that, so the place that gives the arguments reports the failure.

use std::collections::BTreeSet;

use bray_binder::SymbolQueryProvider;
use bray_bound_tree::{
    BoundBlockItem, BoundCallableTarget, BoundUnit, BoundUnitKey, CheckedExpressionSemantics,
    DeclaredValueTypeTemplates, SemanticSelection,
};
use bray_checker::{CheckerRequestContext, TypeNormalizer};
use bray_diagnostics::{
    Diagnostic, DiagnosticBag, DiagnosticId, DiagnosticLabel, DiagnosticLabelKind, DiagnosticRelatedLocation,
    DiagnosticRelatedLocationKind,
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

/// Why a constant expression has no value for the generic arguments of its declaration.
enum FailedConstant {
    /// It names a constant that has an error of its own.
    Reported,
    /// The arguments give it no value.
    Unreported {
        diagnostic: Diagnostic,
        /// The code of the generic declaration that has the expression, unless another package has it.
        written_at: Option<SourceSpan>,
    },
}

/// What stands for the generic parameters of a declaration, and for `Self` in the body of a trait.
#[derive(Clone, Copy)]
struct Arguments {
    substitution: GenericSubstitutionId,
    contextual_self: Option<(SelfTypeContext, TypeId)>,
}

/// Searches generic declarations for constant expressions that fail for the arguments that a use gives them.
pub(in crate::compilation) struct FailedConstantSearch<'compilation> {
    compilation: &'compilation Compilation,
    cancellation: &'compilation CancellationToken,
    checker: CompilationCheckerContext<'compilation>,
    /// What the search has reached. All of it has values, except while the search follows one use.
    types: BTreeSet<TypeId>,
    callables: BTreeSet<CallableInstanceData>,
    /// The arguments that lead to the code being searched. A declaration can apply itself to ever larger arguments.
    applied: Vec<GenericSubstitutionId>,
}

type Search<T = ()> = Result<Result<T, FailedConstant>, FactQueryError>;

impl<'compilation> FailedConstantSearch<'compilation> {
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

    /// Reports the first constant expression that fails for the arguments that `types` give.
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

    fn report(
        &mut self,
        found: Search,
        span: SourceSpan,
        diagnostics: &mut DiagnosticBag,
    ) -> Result<bool, FactQueryError> {
        let (failed, written_at) = match found {
            Ok(Ok(())) => return Ok(false),
            Ok(Err(FailedConstant::Reported)) => {
                self.forget();

                return Ok(true);
            }
            Ok(Err(FailedConstant::Unreported { diagnostic, written_at })) => (diagnostic, written_at),
            // A constant that needs itself is reported where it is written.
            Err(FactQueryError::Cycle(_)) => {
                self.forget();

                return Ok(false);
            }
            Err(error) => return Err(error),
        };

        self.forget();

        let mut diagnostic =
            Diagnostic::new(DiagnosticId::from_index(diagnostics.len()), failed.kind(), failed.severity())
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

        if let Some(written_at) = written_at {
            diagnostic = diagnostic.with_related_location(DiagnosticRelatedLocation::new(
                DiagnosticRelatedLocationKind::ConstantWithoutValue,
                written_at,
            ));
        }

        diagnostics.add(diagnostic);

        Ok(true)
    }

    /// Forgets what the search has reached, which has an error somewhere.
    fn forget(&mut self) {
        self.types.clear();
        self.callables.clear();
        self.applied.clear();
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
                Some(field) => self.declared_at(field)?,
                None => None,
            };

            if let Err(failed) = self.search_written_type(template, written_at, arguments)? {
                return Ok(Err(failed));
            }
        }

        Ok(Ok(()))
    }

    fn declared_at(&self, symbol: AnySymbolId) -> Result<Option<SourceSpan>, FactQueryError> {
        Ok(self.compilation.symbol_graph()?.declaration_syntax_anchor(symbol).map(span_of))
    }

    fn search_written_type(
        &mut self,
        template: &TypeExpressionTemplate,
        written_at: Option<SourceSpan>,
        arguments: Arguments,
    ) -> Search {
        match self.compilation.resolve_declared_type(template, self.cancellation)? {
            Some(ty) => self.search_open_type(ty, written_at, arguments),
            None => Ok(Ok(())),
        }
    }

    /// Searches a type of a generic declaration. A type without generic parameters was checked where it is written.
    fn search_open_type(&mut self, ty: TypeId, written_at: Option<SourceSpan>, arguments: Arguments) -> Search {
        let values = self.checker.semantic_values();

        if values.type_is_concrete(ty) {
            return Ok(Ok(()));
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

        self.search_type(ty)
    }

    /// Searches what a call runs for the arguments that it gives.
    fn search_call(&mut self, callable: CallableInstanceData) -> Search {
        let mut normalizer = TypeNormalizer::new(&self.checker, None);

        let substitution = normalizer
            .normalize_substitution(callable.substitution())
            .map_err(FactQueryError::from)?;

        // An argument without a value has its own error.
        if normalizer.take_diagnostics().has_errors() {
            return Ok(Err(FailedConstant::Reported));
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
            let written_at = self.declared_at(symbol)?;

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

        if bound.result().diagnostics().has_errors() || semantics.result().diagnostics().has_errors() {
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
                    return Ok(Err(FailedConstant::Reported));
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

        for (template, span) in written_types(bound, declared.result().value()) {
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
    /// Reports the constant expressions that fail for the generic arguments that a unit writes.
    pub(in crate::compilation) fn failed_constant_diagnostics(
        &self,
        bound: &BoundUnit,
        declared: &DeclaredValueTypeTemplates,
        semantics: &CheckedExpressionSemantics,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticBag, FactQueryError> {
        let mut search = FailedConstantSearch::new(self, cancellation)?;
        let mut diagnostics = DiagnosticBag::new();

        for (template, span) in written_types(bound, declared) {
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

/// Returns the first error among the errors of evaluating the constant expressions written at `written_at`.
fn first_failure(diagnostics: &DiagnosticBag, written_at: Option<SourceSpan>) -> Option<FailedConstant> {
    diagnostics.errors().next().map(|diagnostic| match diagnostic.primary_span() {
        // The place belongs to another constant, which the expression names.
        Some(span) if Some(span) != written_at => FailedConstant::Reported,
        // The report outlives the evaluation that found the error.
        _ => FailedConstant::Unreported { diagnostic: diagnostic.clone(), written_at },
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
