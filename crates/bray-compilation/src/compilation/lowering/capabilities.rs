//! Which trusted capabilities a body uses, taken from the calls in its MIR.

use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, BTreeSet, HashMap};

use bray_binder::{BindingQueryContext, SymbolQueryProvider};
use bray_compiler_known::ImplementationHook;
use bray_diagnostics::DiagnosticBag;
use bray_ir::{
    MirAsyncOperation, MirBlock, MirCallTarget, MirFrameInitializer, MirOperationKind, MirSourceAnchor,
    MirTerminatorKind, MirUnit,
};
use bray_symbols::{
    CallableAbi, CallableContractsQuery, CallableSignatureQuery, CallableSymbolId, CallableTrust, FunctionSymbolId,
    SymbolQueryRequest, TrustedCapabilitySymbolId, TypeData, TypeExpressionTemplate,
};

use super::super::Compilation;
use super::borrows::declared_operation;
use crate::compilation::binder::{CompilationBindingContext, binding_query_error, trusted_capability_use_errors};
use crate::fact::{CancellationToken, FactQueryError};
use bray_bound_tree::BoundUnitKey;

impl Compilation {
    /// Returns the errors for the trusted capabilities that the body of `own` uses and its `uses(...)` doesn't list, and
    /// for the ones that it lists and doesn't use.
    ///
    /// A call uses the capabilities that its callee lists when the compiler implements the callee or the callee has no
    /// Bray body, and a call through a callable value with a foreign ABI uses `foreign_call`. A Bray body answers for its
    /// own uses, so a call to it uses none.
    pub(super) fn capability_errors(
        &self,
        mir: &MirUnit,
        own: CallableSymbolId,
        key: &BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticBag, FactQueryError> {
        let context = self.binding_context(cancellation)?;

        // A call of a declaration that the product binds to a runtime role runs through the runtime.
        let runtime_calls = if mir.operations().iter().any(|operation| runs_through_runtime(operation.kind())) {
            let expressions = self.expression_semantics_with_cancellation(key.clone(), cancellation)?;

            self.runtime_lowering_calls(expressions.result().value().selections(), cancellation)?
        } else {
            Vec::new()
        };

        let mut callees = HashMap::<CallableSymbolId, Box<[TrustedCapabilitySymbolId]>>::new();
        let mut used = BTreeMap::<_, BTreeSet<_>>::new();

        // A branching assembly call ends its block, so it is a terminator instead of an operation.
        let terminators = mir
            .blocks()
            .iter()
            .map(MirBlock::terminator)
            .filter(|terminator| matches!(terminator.kind(), MirTerminatorKind::InlineAssembly(_)))
            .map(|terminator| (Some(self.branching_assembly()), None, terminator.source()));

        let operations = mir.operations().iter().map(|operation| {
            let kind = operation.kind();

            let own = calls_foreign_value(kind).then(|| Box::from([self.foreign_call_capability()]));

            let callee = called_declaration(kind).or_else(|| {
                let MirOperationKind::Call(call) = kind else {
                    return None;
                };

                let MirCallTarget::Runtime(runtime) = call.target() else {
                    return None;
                };

                runtime_calls
                    .iter()
                    .find(|(_, role)| *role == runtime.role())
                    .map(|(definition, _)| definition.callable_symbol())
            });

            (callee, own, operation.source())
        });

        for (callee, own, source) in operations.chain(terminators) {
            let capabilities: &[TrustedCapabilitySymbolId] = if let Some(callee) = callee {
                match callees.entry(callee) {
                    Entry::Occupied(entry) => entry.into_mut(),
                    Entry::Vacant(entry) => entry.insert(self.callee_capabilities(&context, callee)?),
                }
            } else if let Some(own) = &own {
                own
            } else {
                continue;
            };

            if capabilities.is_empty() {
                continue;
            }

            let MirSourceAnchor::Source(origin) = source else {
                panic!("a call in a source body has source, but it has {source:?}");
            };

            for capability in capabilities {
                used.entry(*capability).or_default().insert(origin.source_anchor().syntax());
            }
        }

        trusted_capability_use_errors(&context, own, callable_trust(&context, own)?, &used).map_err(binding_query_error)
    }

    /// Returns the capabilities that a call to `callee` uses in the calling body.
    fn callee_capabilities(
        &self,
        context: &CompilationBindingContext<'_>,
        callee: CallableSymbolId,
    ) -> Result<Box<[TrustedCapabilitySymbolId]>, FactQueryError> {
        let implemented = self
            .available_compiler_known_symbols()
            .symbol_implementation(callee.into_any())
            .is_some();

        if !implemented {
            let signature = context
                .resolve_symbol_query(SymbolQueryRequest::<CallableSignatureQuery>::new(callee))
                .map_err(binding_query_error)?;

            // `@abi(...)` doesn't change this: a Bray body compiled as a native entry still has its own `uses(...)`.
            if signature.diagnostics().has_errors() || signature.value().has_body() {
                return Ok(Box::default());
            }
        }

        let contract = context
            .resolve_symbol_query(SymbolQueryRequest::<CallableContractsQuery>::new(callee))
            .map_err(binding_query_error)?;

        let phases = contract.value().phase_behaviors();

        Ok(phases
            .invocation()
            .trusted_capabilities()
            .iter()
            .chain(
                phases
                    .deferred_execution()
                    .into_iter()
                    .flat_map(|phase| phase.trusted_capabilities()),
            )
            .map(|requirement| *requirement.capability())
            .collect())
    }

    fn branching_assembly(&self) -> CallableSymbolId {
        let mut declarations = self
            .available_compiler_known_symbols()
            .implementation_symbols::<FunctionSymbolId>(ImplementationHook::BranchingInlineAssembly);

        CallableSymbolId::Function(
            declarations
                .next()
                .expect("a body with a branching assembly terminator has the built-in branching assembly declaration"),
        )
    }

    fn foreign_call_capability(&self) -> TrustedCapabilitySymbolId {
        crate::compilation::foreign::foreign_call_capability(self)
            .expect("a body that calls a foreign callable value has the built-in foreign call capability")
    }
}

/// Returns the declaration whose call an operation runs or finishes. A buffer release finishes a call through the place
/// it releases, so the borrow rules don't treat it as a call, but it still uses what its declaration lists.
fn called_declaration(operation: &MirOperationKind) -> Option<CallableSymbolId> {
    match operation {
        MirOperationKind::ReleaseBuffer { contract: Some(contract), .. } => {
            Some(contract.callable().definition().callable_symbol())
        }
        operation => declared_operation(operation),
    }
}

/// Whether an operation calls through the runtime.
fn runs_through_runtime(operation: &MirOperationKind) -> bool {
    matches!(operation, MirOperationKind::Call(call) if matches!(call.target(), MirCallTarget::Runtime(_)))
}

/// Whether an operation calls a callable value whose type has a foreign ABI.
fn calls_foreign_value(operation: &MirOperationKind) -> bool {
    let (MirOperationKind::Call(call)
    | MirOperationKind::Async(MirAsyncOperation::CreateFrame {
        initializer: MirFrameInitializer::Callable(call),
        ..
    })) = operation
    else {
        return false;
    };

    matches!(call.target(), MirCallTarget::Indirect { abi, .. } if *abi != CallableAbi::Bray)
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
            data => panic!("a callable with a lowered body has a callable type, but it has {data:?}"),
        },
        template => panic!("a callable with a lowered body has a callable type, but it has {template:?}"),
    })
}
