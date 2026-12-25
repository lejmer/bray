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

/// The end of a value that another one can hold.
struct HeldEnd {
    /// Whether a declared finalizer or destructor ends the value.
    is_declared: bool,
    /// Whether the value lies in memory that its holder owns.
    is_apart: bool,
    effects: EndEffects,
}

impl Compilation {
    /// Whether a value of a declared type can hold an owner that needs cleanup capacity of its own. The caller supplies
    /// every value of a type parameter, so a `const` callable creates no such owner. But a value that holds its contents
    /// in memory of its own needs capacity for ends of theirs that can suspend, also when their type is a parameter.
    pub(in crate::compilation) fn declares_owner_with_capacity(
        &self,
        declared: &TypeExpressionTemplate,
        cancellation: &CancellationToken,
    ) -> Result<bool, FactQueryError> {
        let ty = self.declared_type(declared, cancellation)?;

        // The declaration reports what is wrong with a type that doesn't resolve.
        ty.map_or(Ok(false), |ty| self.holds_owner_with_capacity(ty, cancellation))
    }

    /// Whether ending a value of a declared type can run code that a type declares.
    pub(in crate::compilation) fn declares_ending_value(
        &self,
        declared: &TypeExpressionTemplate,
        cancellation: &CancellationToken,
    ) -> Result<bool, FactQueryError> {
        let ty = self.declared_type(declared, cancellation)?;

        ty.map_or(Ok(false), |ty| self.has_declared_end(ty, cancellation))
    }

    /// Whether ending a value of a type can run code that a type declares.
    pub(in crate::compilation) fn has_declared_end(
        &self,
        ty: TypeId,
        cancellation: &CancellationToken,
    ) -> Result<bool, FactQueryError> {
        self.holds_owner(
            ty,
            // What ends a value of a type parameter or behind a trait view is known only where the program runs.
            |held| held.is_declared || held.effects.report != MirCleanupReport::Nothing,
            cancellation,
        )
    }

    fn declared_type(
        &self,
        declared: &TypeExpressionTemplate,
        cancellation: &CancellationToken,
    ) -> Result<Option<TypeId>, FactQueryError> {
        if let TypeExpressionTemplate::Resolved(ty) = declared {
            return Ok(Some(*ty));
        }

        let terms = self.checked_constant_terms_for_templates_with_cancellation([declared], cancellation)?;

        Ok(resolve_type_expression_template(
            self.semantic_value_store()?,
            declared,
            terms.value(),
        ))
    }

    pub(super) fn holds_owner_with_capacity(
        &self,
        ty: TypeId,
        cancellation: &CancellationToken,
    ) -> Result<bool, FactQueryError> {
        self.holds_owner(
            ty,
            |held| (held.is_declared || held.is_apart) && held.effects.report != MirCleanupReport::Nothing,
            cancellation,
        )
    }

    /// Whether a unit has a value that a declared finalizer or destructor ends.
    pub(super) fn uses_owner(
        &self,
        key: &BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<bool, FactQueryError> {
        let semantics = self.expression_semantics_with_cancellation(key.clone(), cancellation)?;

        for entry in semantics.result().value().types().entries() {
            if !entry.result().is_recovered()
                && self.holds_owner(entry.result().ty(), |held| held.is_declared, cancellation)?
            {
                return Ok(true);
            }
        }

        Ok(false)
    }

    /// Whether a value of a type is or can hold one whose end matches.
    fn holds_owner(
        &self,
        ty: TypeId,
        matches: impl Fn(&HeldEnd) -> bool,
        cancellation: &CancellationToken,
    ) -> Result<bool, FactQueryError> {
        let context = self.binding_context(cancellation)?;

        // A declaration tells its callers the same as its body, so the answer can't depend on what either one knows.
        let known = KnownConditions::default();
        let mut seen = BTreeSet::from([(ty, false)]);
        let mut pending = vec![(ty, false)];

        while let Some((ty, is_apart)) = pending.pop() {
            cancellation.check()?;

            // The declaration of an implementation reports what is wrong with its subject.
            let ty = self.resolve_contextual_self_type(&context, ty, &mut DiagnosticBag::new())?;
            let mut reached = ReachedByEnd::default();
            let effects = self.own_end_effects(ty, ValueEnding::Whole, &mut reached, &known, cancellation)?;

            let held = HeldEnd {
                is_declared: !reached.lifecycle.is_empty(),
                is_apart,
                effects,
            };

            if matches(&held) {
                return Ok(true);
            }

            let is_apart = is_apart || self.holds_contents_apart(ty, cancellation)?;

            pending.extend(
                reached
                    .contents
                    .into_iter()
                    .map(|content| (content, is_apart))
                    .filter(|content| seen.insert(*content)),
            );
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
