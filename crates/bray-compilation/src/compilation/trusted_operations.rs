//! The trusted operations that a body states, which its `uses(...)` has to allow and its trust boundaries have to cover.

use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, BTreeSet, HashMap};

use bray_binder::{BindingQueryContext, SymbolQueryProvider};
use bray_bound_tree::{
    BoundCallableTarget, BoundExpression, BoundExpressionId, BoundMemberSelector, BoundStructuredExpressionKind,
    BoundUnit, BoundUnitKey, BoundUnitKind, CheckedExpressionSemantics, IndexTarget, SelectedOperation,
    SemanticSelection, StoragePlan,
};
use bray_compiler_known::RepresentationRole;
use bray_declarations::SyntaxAnchor;
use bray_diagnostics::{DiagnosticBag, DiagnosticKind, DiagnosticLabel, DiagnosticLabelKind, DiagnosticNoteKind};
use bray_source::SourceSpan;
use bray_symbols::{
    AnySymbolId, CallableAbi, CallableContractsQuery, CallableParameterDefaultTemplateQuery, CallablePhaseBehaviors,
    CallableSignatureQuery, CallableSymbolId, CallableTrust, PredicateDomain, SymbolQueryRequest,
    TrustedCapabilitySymbolId, TypeData, TypeExpressionTemplate, TypeId, UnevaluatedDefaultTemplate,
};

use super::Compilation;
use super::binder::{
    CompilationBindingContext, PermittedCapabilities, binding_query_error, trusted_capability_use_errors,
};
use super::diagnostics::source_diagnostic;
use crate::fact::{CancellationToken, FactQueryError};

/// An operation that relies on something that ordinary reasoning can't check: it uses trusted implementation
/// capabilities, or it calls something with trusted requirements.
struct TrustedOperation {
    source: SyntaxAnchor,
    capabilities: Box<[TrustedCapabilitySymbolId]>,
}

type UsedCapabilities = BTreeMap<TrustedCapabilitySymbolId, BTreeSet<SyntaxAnchor>>;

impl Compilation {
    /// Returns the errors for the trusted operations that `unit` states: for each one outside a trust boundary, for each
    /// trust boundary without one, and for the difference between the capabilities they use and what the unit permits.
    pub(in crate::compilation) fn trusted_operation_diagnostics(
        &self,
        key: &BoundUnitKey,
        unit: &BoundUnit,
        semantics: &CheckedExpressionSemantics,
        storage: &StoragePlan,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticBag, FactQueryError> {
        // A condition runs nothing. Its `trusted` says which kind of evidence it needs.
        if key.kind().states_conditions() || key.kind() == BoundUnitKind::TargetGate {
            return Ok(DiagnosticBag::new());
        }

        let operations = self.trusted_operations(unit, semantics, storage, cancellation)?;
        let mut diagnostics = trust_boundary_diagnostics(unit, &operations);

        diagnostics.add_range(self.capability_errors(key, &operations, cancellation)?.iter().cloned());

        Ok(diagnostics)
    }

    /// Returns the trusted operations that a unit states. Ending a value has no expression, and a lambda's body is a unit
    /// of its own.
    ///
    /// An implementation can't require more than its trait, and the built-in traits behind loops and scoped use
    /// require nothing trusted, so those run no trusted operation either.
    fn trusted_operations(
        &self,
        unit: &BoundUnit,
        semantics: &CheckedExpressionSemantics,
        storage: &StoragePlan,
        cancellation: &CancellationToken,
    ) -> Result<Vec<TrustedOperation>, FactQueryError> {
        let context = self.binding_context(cancellation)?;
        let mut declarations = HashMap::<CallableSymbolId, Option<Box<[TrustedCapabilitySymbolId]>>>::new();
        let mut operations = Vec::new();

        let mut declared = |callee: CallableSymbolId| -> Result<_, FactQueryError> {
            Ok(match declarations.entry(callee) {
                Entry::Occupied(entry) => entry.into_mut().clone(),
                Entry::Vacant(entry) => entry.insert(self.declared_trust(&context, callee)?).clone(),
            })
        };

        for entry in semantics.selections().entries() {
            let capabilities = match entry.selection() {
                SemanticSelection::Call(call) => match call.target() {
                    BoundCallableTarget::Declaration(callee) => declared(callee.definition().callable_symbol())?,
                    target => {
                        let calls_foreign_value =
                            matches!(target, BoundCallableTarget::Indirect(_) | BoundCallableTarget::Anonymous(_))
                                && call.abi() != CallableAbi::Bray;

                        if calls_foreign_value {
                            Some(Box::from([self.foreign_call_capability()]))
                        } else {
                            has_trusted_requirements(call.phase_behaviors()).then(Box::default)
                        }
                    }
                },
                SemanticSelection::Operation(operation) => match operation.invoked_callable() {
                    Some(callee) => declared(callee.definition().callable_symbol())?,
                    None => None,
                },
                _ => None,
            };

            if let Some(capabilities) = capabilities {
                operations.push(TrustedOperation {
                    source: expression_source(unit, entry.expression()),
                    capabilities,
                });
            }
        }

        // A use of a raw place decides what it needs: a borrow through the pointer needs more than a read.
        let mut accesses = Vec::new();

        for (id, access) in storage.access_entries() {
            for declaration in storage.raw_place_declarations(id) {
                accesses.push((access.source().syntax(), declared(declaration)?.unwrap_or_default()));
            }
        }

        if accesses.is_empty() {
            return Ok(operations);
        }

        for source in self.raw_places(&context, unit, semantics) {
            let capabilities = accesses
                .iter()
                .filter(|(access, _)| covers(access, &source))
                .flat_map(|(_, capabilities)| capabilities.iter().copied())
                .collect::<BTreeSet<_>>();

            operations.push(TrustedOperation {
                source,
                capabilities: capabilities.into_iter().collect(),
            });
        }

        Ok(operations)
    }

    /// Returns the capabilities that a call of `callee` uses in the calling body, or `None` when the call isn't a trusted
    /// operation.
    ///
    /// A call uses the capabilities that its callee lists when the callee is built in or has no Bray body. A Bray body
    /// answers for its own uses.
    fn declared_trust(
        &self,
        context: &CompilationBindingContext<'_>,
        callee: CallableSymbolId,
    ) -> Result<Option<Box<[TrustedCapabilitySymbolId]>>, FactQueryError> {
        let contract = context
            .resolve_symbol_query(SymbolQueryRequest::<CallableContractsQuery>::new(callee))
            .map_err(binding_query_error)?;

        let behaviors = contract.value().phase_behaviors();

        let answers_for_itself = || -> Result<bool, FactQueryError> {
            let built_in = self
                .available_compiler_known_symbols()
                .symbol_implementation(callee.into_any())
                .is_some();

            if built_in {
                return Ok(false);
            }

            let signature = context
                .resolve_symbol_query(SymbolQueryRequest::<CallableSignatureQuery>::new(callee))
                .map_err(binding_query_error)?;

            // `@abi(...)` doesn't change this: a Bray body compiled as a native entry still has its own `uses(...)`.
            Ok(signature.diagnostics().has_errors() || signature.value().has_body())
        };

        let mut capabilities = listed_capabilities(behaviors).collect::<Box<[_]>>();

        if !capabilities.is_empty() && answers_for_itself()? {
            capabilities = Box::default();
        }

        Ok((!capabilities.is_empty() || has_trusted_requirements(behaviors)).then_some(capabilities))
    }

    /// Returns the errors for the capabilities that a unit's trusted operations use and it doesn't permit, and for the
    /// ones that a declaration lists and doesn't use.
    fn capability_errors(
        &self,
        key: &BoundUnitKey,
        operations: &[TrustedOperation],
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticBag, FactQueryError> {
        let context = self.binding_context_for(key, cancellation)?;
        let used = used_capabilities(operations);

        let owner = self
            .symbol_graph()?
            .symbol_for_key(key.declared_owner())
            .expect("a checked unit has a declared owner");

        let permitted = match key.kind() {
            BoundUnitKind::CallableBody => CallableSymbolId::try_from_any(owner)
                .map(|callable| self.permitted_by_callable(&context, callable))
                .transpose()?,
            BoundUnitKind::AnonymousCallable => Some(self.permitted_by_lambda(&context, key, owner, cancellation)?),
            BoundUnitKind::RuntimeDefault if !used.is_empty() => self
                .callable_of_default(&context, owner)?
                .map(|callable| self.permitted_by_callable(&context, callable))
                .transpose()?
                .map(PermittedCapabilities::without_unused_errors),
            _ => None,
        };

        let permitted = permitted.unwrap_or_default();

        let used = if key.kind() == BoundUnitKind::CallableBody && permitted.has_unused(&used) {
            let callable = CallableSymbolId::try_from_any(owner).expect("a callable body belongs to a callable");

            self.used_with_defaults(&context, callable, used, cancellation)?
        } else {
            used
        };

        trusted_capability_use_errors(&context, &permitted, &used).map_err(binding_query_error)
    }

    fn permitted_by_callable(
        &self,
        context: &CompilationBindingContext<'_>,
        callable: CallableSymbolId,
    ) -> Result<PermittedCapabilities, FactQueryError> {
        PermittedCapabilities::of_callable(context, callable, callable_trust(context, callable)?)
            .map_err(binding_query_error)
    }

    fn permitted_by_lambda(
        &self,
        context: &CompilationBindingContext<'_>,
        key: &BoundUnitKey,
        owner: AnySymbolId,
        cancellation: &CancellationToken,
    ) -> Result<PermittedCapabilities, FactQueryError> {
        let ty = self.anonymous_callable_type(key, cancellation)?;

        let TypeData::Callable(callable) = context.semantic_values().type_data(ty) else {
            panic!("a lambda has a callable type: {ty:?}");
        };

        let syntax = key
            .source()
            .syntax()
            .find_descendant::<bray_syntax::LambdaExpressionSyntax>(context.syntax())
            .expect("a lambda's unit has its source syntax");

        PermittedCapabilities::of_lambda(context, owner, &syntax, callable.trust()).map_err(binding_query_error)
    }

    /// Returns the callable whose parameter has the default value of `provider`. A field's default has none.
    fn callable_of_default(
        &self,
        context: &CompilationBindingContext<'_>,
        provider: AnySymbolId,
    ) -> Result<Option<CallableSymbolId>, FactQueryError> {
        let subject = context.runtime_default_subject(provider).map_err(binding_query_error)?;

        let Some(AnySymbolId::CallableParameter(parameter)) = subject else {
            return Ok(None);
        };

        Ok(context
            .symbols()
            .containing_symbol(parameter.into())
            .and_then(CallableSymbolId::try_from_any))
    }

    /// Adds the capabilities that the default values of a callable's parameters use, which its `uses(...)` permits too.
    fn used_with_defaults(
        &self,
        context: &CompilationBindingContext<'_>,
        callable: CallableSymbolId,
        mut used: UsedCapabilities,
        cancellation: &CancellationToken,
    ) -> Result<UsedCapabilities, FactQueryError> {
        let symbols = context.symbols();

        let (parameters, _) = symbols
            .callable_parameters_and_receiver(callable)
            .expect("a callable with a body has its parameters");

        for parameter in parameters {
            let Some(provider) = symbols.runtime_default_provider((*parameter).into()) else {
                continue;
            };

            let template = context
                .resolve_symbol_query(SymbolQueryRequest::<CallableParameterDefaultTemplateQuery>::new(*parameter))
                .map_err(binding_query_error)?;

            let UnevaluatedDefaultTemplate::Present(expression) = template.value() else {
                continue;
            };

            let key = self.source_runtime_default_key(provider, expression.syntax())?;
            let unit = self.bound_unit_with_cancellation(key.clone(), cancellation)?;
            let semantics = self.expression_semantics_with_cancellation(key.clone(), cancellation)?;
            let storage = self.storage_plan_with_cancellation(key, cancellation)?;

            let operations = self.trusted_operations(
                unit.result().value(),
                semantics.result().value(),
                storage.result().value(),
                cancellation,
            )?;

            for (capability, sources) in used_capabilities(&operations) {
                used.entry(capability).or_default().extend(sources);
            }
        }

        Ok(used)
    }

    /// Returns where a unit names a raw place, as in `p.*`, `p[i]` and `p[a..b]`.
    fn raw_places(
        &self,
        context: &CompilationBindingContext<'_>,
        unit: &BoundUnit,
        semantics: &CheckedExpressionSemantics,
    ) -> Vec<SyntaxAnchor> {
        let is_raw_place = |id: BoundExpressionId, expression: &BoundExpression| match expression {
            BoundExpression::MemberAccess(member) => {
                member.selector() == Some(&BoundMemberSelector::Target)
                    && semantics
                        .types()
                        .expression(member.receiver())
                        .is_some_and(|receiver| self.is_raw_pointer(context, receiver.ty()))
            }
            _ => matches!(
                semantics.selections().expression(id),
                Some(SemanticSelection::Operation(SelectedOperation::Index {
                    target: IndexTarget::RawElement | IndexTarget::RawRange,
                    ..
                }))
            ),
        };

        unit.tree()
            .expressions()
            .filter(|(id, expression)| is_raw_place(*id, expression))
            .map(|(id, _)| expression_source(unit, id))
            .collect()
    }

    fn is_raw_pointer(&self, context: &CompilationBindingContext<'_>, ty: TypeId) -> bool {
        self.available_compiler_known_symbols()
            .type_representation(context.semantic_values(), ty)
            == Some(RepresentationRole::RawPointer)
    }

    fn foreign_call_capability(&self) -> TrustedCapabilitySymbolId {
        super::foreign::foreign_call_capability(self)
            .expect("a body that calls a foreign callable value has the built-in foreign call capability")
    }
}

/// Returns an error for each trusted operation outside a trust boundary, and for each trust boundary that covers none.
fn trust_boundary_diagnostics(unit: &BoundUnit, operations: &[TrustedOperation]) -> DiagnosticBag {
    let boundaries = unit
        .tree()
        .expressions()
        .filter(|(_, expression)| {
            matches!(expression, BoundExpression::Structured(boundary)
                if boundary.kind() == BoundStructuredExpressionKind::TrustBoundary)
        })
        .map(|(id, _)| expression_source(unit, id))
        .collect::<Vec<_>>();

    let uncovered = operations
        .iter()
        .filter(|operation| !boundaries.iter().any(|boundary| covers(boundary, &operation.source)))
        .map(|operation| operation.source)
        .collect::<BTreeSet<_>>();

    let mut diagnostics = DiagnosticBag::new();

    for source in uncovered {
        diagnostics.add(boundary_diagnostic(
            source,
            DiagnosticKind::CheckingMissingTrustBoundary,
            DiagnosticLabelKind::UncoveredTrustedOperation,
            DiagnosticNoteKind::AddTrustBoundary,
        ));
    }

    for boundary in &boundaries {
        if !operations.iter().any(|operation| covers(boundary, &operation.source)) {
            diagnostics.add(boundary_diagnostic(
                *boundary,
                DiagnosticKind::CheckingRedundantTrustBoundary,
                DiagnosticLabelKind::RedundantTrustBoundary,
                DiagnosticNoteKind::RemoveTrustBoundary,
            ));
        }
    }

    diagnostics
}

fn covers(outer: &SyntaxAnchor, inner: &SyntaxAnchor) -> bool {
    outer.source_id() == inner.source_id() && outer.range().contains_range(inner.range())
}

fn boundary_diagnostic(
    source: SyntaxAnchor,
    kind: DiagnosticKind,
    label: DiagnosticLabelKind,
    note: DiagnosticNoteKind,
) -> bray_diagnostics::Diagnostic {
    let span = SourceSpan::new(source.source_id(), source.range());

    source_diagnostic(source, kind)
        .with_label(DiagnosticLabel::primary(label, span))
        .with_note(bray_diagnostics::DiagnosticNote::new(note))
}

fn expression_source(unit: &BoundUnit, expression: BoundExpressionId) -> SyntaxAnchor {
    unit.view()
        .expression(expression)
        .expect("a selection belongs to an expression of its unit")
        .origin()
        .source_anchor()
        .syntax()
}

fn used_capabilities(operations: &[TrustedOperation]) -> UsedCapabilities {
    let mut used = UsedCapabilities::new();

    for operation in operations {
        for capability in &operation.capabilities {
            used.entry(*capability).or_default().insert(operation.source);
        }
    }

    used
}

/// Returns the capabilities that a declaration lists for its call and, when it is async, for running it.
fn listed_capabilities(behaviors: &CallablePhaseBehaviors) -> impl Iterator<Item = TrustedCapabilitySymbolId> {
    std::iter::once(behaviors.invocation())
        .chain(behaviors.deferred_execution())
        .flat_map(|phase| phase.trusted_capabilities())
        .map(|requirement| *requirement.capability())
}

/// Whether a caller needs trusted evidence before it can call something.
fn has_trusted_requirements(behaviors: &CallablePhaseBehaviors) -> bool {
    behaviors
        .invocation()
        .predicate_requirements()
        .iter()
        .any(|requirement| requirement.domain() == PredicateDomain::Trusted)
}

fn callable_trust(
    context: &CompilationBindingContext<'_>,
    callable: CallableSymbolId,
) -> Result<CallableTrust, FactQueryError> {
    let signature = context
        .resolve_symbol_query(SymbolQueryRequest::<CallableSignatureQuery>::new(callable))
        .map_err(binding_query_error)?;

    Ok(match signature.value().callable_type() {
        TypeExpressionTemplate::Callable(callable) => callable.trust(),
        TypeExpressionTemplate::Resolved(ty) => match context.semantic_values().type_data(*ty) {
            TypeData::Callable(callable) => callable.trust(),
            data => panic!("a callable with a body has a callable type, but it has {data:?}"),
        },
        template => panic!("a callable with a body has a callable type, but it has {template:?}"),
    })
}
