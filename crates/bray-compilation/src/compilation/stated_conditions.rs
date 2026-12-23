//! The type conditions that the generic declarations around a unit state.

use bray_binder::SymbolQueryProvider;
use bray_symbols::{
    AnySymbolId, CheckedConstraint, CheckedConstraintKind, GenericConstraintsQuery, GenericOwnerId, SymbolQueryRequest,
    TypeCondition, TypeId,
};

use super::Compilation;
use super::binder::{binding_query_error, symbol_ancestry};
use super::generic_constraint::enclosing_header_type_constraints;
use crate::fact::{CancellationToken, FactQueryError};

impl Compilation {
    /// Returns the type conditions that the generic declarations around a unit state. A condition about a type holds for
    /// every type that the declarations state is equal to it.
    pub(in crate::compilation) fn stated_type_conditions(
        &self,
        key: &bray_bound_tree::BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<Vec<(TypeCondition, TypeId)>, FactQueryError> {
        let own = self
            .symbol_graph()?
            .symbol_for_key(key.declared_owner())
            .expect("a unit belongs to a declaration");

        self.declared_type_conditions(own, cancellation)
    }

    /// Returns the type conditions that a declaration and the generic declarations around it state.
    pub(in crate::compilation) fn declared_type_conditions(
        &self,
        own: AnySymbolId,
        cancellation: &CancellationToken,
    ) -> Result<Vec<(TypeCondition, TypeId)>, FactQueryError> {
        let symbols = self.symbol_graph()?;
        let context = self.binding_context(cancellation)?;

        let values = self.semantic_value_store()?;
        let mut conditions = Vec::new();
        let mut equalities = Vec::new();

        for owner in symbol_ancestry(symbols, own).into_iter().filter_map(GenericOwnerId::try_new) {
            let constraints = context
                .resolve_symbol_query(SymbolQueryRequest::<GenericConstraintsQuery>::new(owner))
                .map_err(binding_query_error)?;

            let constraints = constraints.value().constraints();

            conditions.extend(stated_conditions(constraints));

            // A copyable type declares no finalizer or destructor, so it can end anywhere.
            for (subject, application) in constraints
                .iter()
                .filter_map(|constraint| constraint.trait_satisfaction_requirement())
            {
                if self.is_copyable_trait(values.trait_application_data(application).definition())? {
                    conditions.push((TypeCondition::Disposable, subject));
                }
            }

            equalities.extend(
                constraints
                    .iter()
                    .filter_map(|constraint| constraint.type_equality_requirement()),
            );
        }

        for constraint in enclosing_header_type_constraints(&context, own)? {
            match constraint {
                CheckedConstraintKind::Condition { condition, subject } => conditions.push((condition, subject)),
                CheckedConstraintKind::TypeEquality { left, right } => equalities.push((left, right)),
                CheckedConstraintKind::TraitSatisfaction { subject, application } => {
                    if self.is_copyable_trait(values.trait_application_data(application).definition())? {
                        conditions.push((TypeCondition::Disposable, subject));
                    }
                }
                CheckedConstraintKind::Predicate(_) => {}
            }
        }

        // Equal types satisfy the same conditions, through any chain of stated equalities.
        let mut next = 0;

        while let Some(&(condition, subject)) = conditions.get(next) {
            for &(left, right) in &equalities {
                let other = match subject {
                    _ if subject == left => right,
                    _ if subject == right => left,
                    _ => continue,
                };

                if !conditions.contains(&(condition, other)) {
                    conditions.push((condition, other));
                }
            }

            next += 1;
        }

        Ok(conditions)
    }
}

/// Returns the conditions that a list of checked constraints states.
pub(super) fn stated_conditions(
    constraints: &[CheckedConstraint],
) -> impl Iterator<Item = (TypeCondition, TypeId)> + '_ {
    constraints.iter().filter_map(|constraint| constraint.condition_requirement())
}
