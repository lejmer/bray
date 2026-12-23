use std::collections::BTreeSet;

use bray_binder::SymbolQueryProvider;
use bray_bound_tree::BoundUnitKey;
use bray_checker::flow::{DeclaredIsolation, InputPath, unproven_isolation_promise_diagnostics};
use bray_declarations::SyntaxAnchor;
use bray_diagnostics::DiagnosticBag;
use bray_ir::{MirOperationKind, MirPlaceEffect, MirProjection, MirUnit};
use bray_symbols::{AccessPath, BorrowKind, CallableSignatureQuery, Isolation, SymbolQueryRequest, TypeData, TypeId};

use super::super::callees::called;
use super::super::limited::BodyScope;
use super::callable::{Callee, CalleeInputs, input_position};
use super::stored::raw_pointer_target;
use crate::compilation::Compilation;
use crate::compilation::binder::{binding_query_error, isolation_postcondition_sources};
use crate::fact::{CancellationToken, FactQueryError};

impl Compilation {
    /// Returns the types of the storage that a body may have to show is isolated, for the inputs of its calls and for its
    /// own inputs of the types `isolated`. The types of the inputs and of what the body changes behind references count too,
    /// because the memory that they own can be that storage.
    pub(in crate::compilation::lowering) fn isolated_types(
        &self,
        mir: &MirUnit,
        callee: &dyn Fn(&MirOperationKind) -> Option<Callee>,
        declared: &CalleeInputs,
        isolated: &[TypeId],
    ) -> Result<BTreeSet<TypeId>, FactQueryError> {
        let values = self.semantic_value_store()?;

        let target = |ty: TypeId| match values.type_data(ty) {
            TypeData::Borrow { target, .. } => Some(*target),
            _ => raw_pointer_target(self, values, ty),
        };

        let mut types = BTreeSet::new();
        let mut add = |ty| types.extend(std::iter::once(ty).chain(target(ty)));

        isolated.iter().copied().for_each(&mut add);

        for operation in mir.operations() {
            let (Some(callee), Some(call)) = (callee(operation.kind()), called(operation.kind())) else {
                continue;
            };

            if declared[&callee].required.is_empty() {
                continue;
            }

            for argument in call.arguments() {
                add(mir.operand_type(argument.value()).expect("an argument belongs to its body"));
            }
        }

        if types.is_empty() {
            return Ok(types);
        }

        for operation in mir.operations() {
            operation.kind().for_each_place_effect(|_, projections, effect| {
                let changes = matches!(
                    effect,
                    MirPlaceEffect::Initialize
                        | MirPlaceEffect::Assign
                        | MirPlaceEffect::Update
                        | MirPlaceEffect::Borrow(BorrowKind::Mutable)
                );

                types.extend(projections.last().filter(|_| changes).map(MirProjection::result_type));
            });
        }

        Ok(types)
    }

    /// Returns the errors for the `isolated(...)` postconditions of a body's declaration that the body doesn't establish in
    /// a `scope` and its author doesn't vouch for.
    pub(in crate::compilation::lowering) fn isolation_promise_errors(
        &self,
        key: &BoundUnitKey,
        scope: BodyScope<'_>,
        unproven: &[DeclaredIsolation],
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticBag, FactQueryError> {
        let (declared, first) = match self.body_callable(key)? {
            Some(callable) => {
                let signature = self
                    .binding_context(cancellation)?
                    .resolve_symbol_query(SymbolQueryRequest::<CallableSignatureQuery>::new(callable))
                    .map_err(binding_query_error)?;

                let signature = signature.value();

                (
                    signature.clauses().isolated().to_vec(),
                    u32::from(signature.receiver().is_some()),
                )
            }
            None => {
                let phases = self.lambda_type(key, cancellation)?.phase_behaviors();

                (phases.body().clauses().isolated().to_vec(), 0)
            }
        };

        let node = self.execution_declaration_node(key.source())?;
        let sources = isolation_postcondition_sources(node, scope.group());
        let declared = scope.clauses().map_or(declared, |clauses| clauses.isolated().to_vec());

        // What the trait and the declarations around this one state comes first and has no source here.
        let stated = declared.iter().rev().zip(sources.iter().rev());

        let sources = unproven
            .iter()
            .filter_map(|promise| {
                let (source, is_vouched) = stated
                    .clone()
                    .find(|(isolation, _)| declared_isolation(isolation, first).as_ref() == Some(promise))
                    .map_or_else(|| (SyntaxAnchor::from_node(&node), false), |(_, source)| *source);

                (!is_vouched).then_some(source)
            })
            .collect::<Vec<_>>();

        self.check_unit(key, cancellation, |request| {
            Ok(unproven_isolation_promise_diagnostics(request, &sources))
        })
    }
}

/// Returns the `isolated(...)` conditions of one kind of a declaration and of the one that states what its callers rely
/// on. The position of the first parameter is `first`.
pub(super) fn declared_isolations(contract: &[Isolation], own: &[Isolation], first: u32) -> Box<[DeclaredIsolation]> {
    let mut declared = Vec::new();

    for isolation in contract.iter().chain(own) {
        if let Some(isolation) = declared_isolation(isolation, first)
            && !declared.contains(&isolation)
        {
            declared.push(isolation);
        }
    }

    declared.into()
}

/// Returns an `isolated(...)` condition by the positions of its inputs, where the position of the first parameter is
/// `first`. Only an input can name isolated storage.
fn declared_isolation(isolation: &Isolation, first: u32) -> Option<DeclaredIsolation> {
    let input = |path: &AccessPath| {
        Some(InputPath {
            position: input_position(*path.root(), first)?,
            steps: path.steps().into(),
        })
    };

    Some(DeclaredIsolation {
        storage: input(isolation.storage())?,
        from: input(isolation.from()),
    })
}
