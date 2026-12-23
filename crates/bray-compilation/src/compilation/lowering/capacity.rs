//! Which owners a `const` callable can create, and what that leaves of the properties that `const` stands for.

use std::collections::BTreeSet;

use bray_binder::SymbolQueryProvider;
use bray_bound_tree::BoundUnitKey;
use bray_checker::flow::ValueEnding;
use bray_checker::resolve_type_expression_template;
use bray_diagnostics::DiagnosticBag;
use bray_ir::MirCleanupReport;
use bray_symbols::{
    CallableConstness, CallableDefinitionId, CallableSignatureQuery, ExecutionProperty, SymbolQueryRequest,
    TypeExpressionTemplate, TypeId,
};

use super::super::Compilation;
use super::reports::{EndEffects, ReachedByEnd};
use crate::compilation::binder::binding_query_error;
use crate::compilation::generic_constraint::KnownConditions;
use crate::fact::{CancellationToken, FactQueryError};

impl Compilation {
    /// Whether a value of a declared type can hold an owner that needs cleanup capacity of its own. The caller supplies
    /// every value of a type parameter, so a `const` callable creates no such owner.
    pub(in crate::compilation) fn declares_owner_with_capacity(
        &self,
        declared: &TypeExpressionTemplate,
        cancellation: &CancellationToken,
    ) -> Result<bool, FactQueryError> {
        let ty = match declared {
            TypeExpressionTemplate::Resolved(ty) => Some(*ty),
            _ => {
                let terms = self.checked_constant_terms_for_templates_with_cancellation([declared], cancellation)?;

                resolve_type_expression_template(self.semantic_value_store()?, declared, terms.value())
            }
        };

        // The declaration reports what is wrong with a type that doesn't resolve.
        ty.map_or(Ok(false), |ty| self.holds_owner_with_capacity(ty, cancellation))
    }

    pub(super) fn holds_owner_with_capacity(
        &self,
        ty: TypeId,
        cancellation: &CancellationToken,
    ) -> Result<bool, FactQueryError> {
        self.holds_owner(ty, |effects| effects.report != MirCleanupReport::Nothing, cancellation)
    }

    /// Whether a unit has a value that a declared finalizer or destructor ends.
    pub(super) fn uses_owner(
        &self,
        key: &BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<bool, FactQueryError> {
        let semantics = self.expression_semantics_with_cancellation(key.clone(), cancellation)?;

        for entry in semantics.result().value().types().entries() {
            if !entry.result().is_recovered() && self.holds_owner(entry.result().ty(), |_| true, cancellation)? {
                return Ok(true);
            }
        }

        Ok(false)
    }

    /// Whether a value of a type can hold one that a declared finalizer or destructor ends, with effects that match.
    fn holds_owner(
        &self,
        ty: TypeId,
        matches: impl Fn(&EndEffects) -> bool,
        cancellation: &CancellationToken,
    ) -> Result<bool, FactQueryError> {
        let context = self.binding_context(cancellation)?;

        // A declaration tells its callers the same as its body, so the answer can't depend on what either one knows.
        let known = KnownConditions::default();
        let mut seen = BTreeSet::from([ty]);
        let mut pending = vec![ty];

        while let Some(ty) = pending.pop() {
            cancellation.check()?;

            // The declaration of an implementation reports what is wrong with its subject.
            let ty = self.resolve_contextual_self_type(&context, ty, &mut DiagnosticBag::new())?;
            let mut reached = ReachedByEnd::default();
            let effects = self.own_end_effects(ty, ValueEnding::Whole, &mut reached, &known, cancellation)?;

            if !reached.lifecycle.is_empty() && matches(&effects) {
                return Ok(true);
            }

            pending.extend(reached.contents.into_iter().filter(|content| seen.insert(*content)));
        }

        Ok(false)
    }

    /// Returns the execution properties that a callable has because it is `const`. One whose result can hold an owner
    /// that needs cleanup capacity has none, because securing the capacity can fail while the program runs.
    pub(in crate::compilation) fn implied_execution_properties(
        &self,
        definition: CallableDefinitionId,
        cancellation: &CancellationToken,
    ) -> Result<&'static [ExecutionProperty], FactQueryError> {
        if !self.declares_constant_callable(definition, cancellation)? {
            return Ok(&[]);
        }

        let context = self.binding_context(cancellation)?;

        let signature = context
            .resolve_symbol_query(SymbolQueryRequest::<CallableSignatureQuery>::new(definition.callable_symbol()))
            .map_err(binding_query_error)?;

        Ok(
            if self.declares_owner_with_capacity(signature.value().result(), cancellation)? {
                &[]
            } else {
                CallableConstness::Constant.execution_properties()
            },
        )
    }
}
