use std::collections::BTreeSet;

use bray_binder::{BindingQueryContext, SymbolQueryProvider};
use bray_bound_tree::{BoundUnitKey, BoundUnitKind};
use bray_ir::{MirStorageKind, MirUnit};
use bray_symbols::{
    AnySymbolId, CallableSignatureQuery, CheckedConstraintKind, GenericOwnerId, GenericTypeConstraintsQuery,
    SelfTypeContext, SymbolQueryRequest, TraitSymbolId, TypeData,
};

use super::super::Compilation;
use super::super::binder::{CompilationBindingContext, binding_query_error};
use super::super::generic_constraint::enclosing_header_type_constraints;
use super::super::operation::trait_declaration;
use super::borrows::TypeContents;
use crate::fact::{CancellationToken, FactQueryError};

impl Compilation {
    /// Returns whether a body can put a borrow that it names into a value whose type it doesn't know.
    ///
    /// The body can't make such a value itself, and neither can a lambda that it writes. What can is code that knows the
    /// type. The body reaches that through a callable or a trait view among its inputs, or through a trait that the
    /// type has to implement. A trait counts when one of its members takes an input that can bring a borrow along. A
    /// call counts when its declaration says that a result of such a type keeps a borrow that it is lent.
    pub(super) fn unknown_types_take_borrows(
        &self,
        key: &BoundUnitKey,
        mir: &MirUnit,
        cancellation: &CancellationToken,
    ) -> Result<bool, FactQueryError> {
        if !matches!(key.kind(), BoundUnitKind::CallableBody | BoundUnitKind::AnonymousCallable) {
            return Ok(true);
        }

        if self.calls_lend_to_unknown_types(mir, cancellation)? {
            return Ok(true);
        }

        let mut outside = TypeContents::outside_code();

        for storage in mir.storages() {
            let is_input = matches!(
                storage.kind(),
                MirStorageKind::Parameter(_) | MirStorageKind::BorrowedParameter(_)
            );

            if is_input && self.may_contain(storage.ty(), &mut outside)? {
                return Ok(true);
            }
        }

        let context = self.binding_context(cancellation)?;

        let declaration = context
            .symbols()
            .symbol_for_key(key.declared_owner())
            .expect("a lowered body retains its declaration");

        let mut owner = declaration;

        let mut traits = BTreeSet::new();
        let mut pending = Vec::new();

        loop {
            add_traits(&context, owner, &mut pending)?;

            let Some(container) = context.symbols().containing_symbol(owner) else {
                break;
            };

            owner = container;
        }

        pending.extend(
            enclosing_header_type_constraints(&context, declaration)?
                .into_iter()
                .filter_map(|constraint| match constraint {
                    CheckedConstraintKind::TraitSatisfaction { application, .. } => {
                        Some(context.semantic_values().trait_application_data(application).definition())
                    }
                    _ => None,
                }),
        );

        while let Some(definition) = pending.pop() {
            if !traits.insert(definition) {
                continue;
            }

            if self.trait_takes_borrows(&context, definition, cancellation)? {
                return Ok(true);
            }

            add_traits(&context, definition.into(), &mut pending)?;
        }

        Ok(false)
    }

    fn trait_takes_borrows(
        &self,
        context: &CompilationBindingContext<'_>,
        definition: TraitSymbolId,
        cancellation: &CancellationToken,
    ) -> Result<bool, FactQueryError> {
        let values = self.semantic_value_store()?;
        let mut carriers = TypeContents::borrows();

        for member in trait_declaration(context, definition)?.callable_members() {
            let signature = context
                .resolve_symbol_query(SymbolQueryRequest::<CallableSignatureQuery>::new((*member).into()))
                .map_err(binding_query_error)?;

            let parameters = signature
                .value()
                .parameter_type_templates(values)
                .unwrap_or_else(|error| panic!("the signature of {member:?} names its parameter types: {error:?}"));

            for parameter in parameters.iter() {
                let Some(ty) = self.resolve_declared_type(parameter, cancellation)? else {
                    return Ok(true);
                };

                let brings_borrows = match values.type_data(ty) {
                    // A borrow that is only lent to the member stays outside, and `Self` brings nothing new along.
                    TypeData::Borrow { .. } | TypeData::ContextualSelf(SelfTypeContext::Trait(_)) => false,
                    _ => self.may_contain(ty, &mut carriers)?,
                };

                if brings_borrows {
                    return Ok(true);
                }
            }
        }

        Ok(false)
    }
}

/// Adds the traits that a declaration requires, and the trait itself for a declaration that is one.
fn add_traits(
    context: &CompilationBindingContext<'_>,
    owner: AnySymbolId,
    traits: &mut Vec<TraitSymbolId>,
) -> Result<(), FactQueryError> {
    if let AnySymbolId::Trait(definition) = owner {
        traits.push(definition);
    }

    let Some(owner) = GenericOwnerId::try_new(owner) else {
        return Ok(());
    };

    let constraints = context
        .resolve_symbol_query(SymbolQueryRequest::<GenericTypeConstraintsQuery>::new(owner))
        .map_err(binding_query_error)?;

    traits.extend(
        constraints
            .value()
            .constraints()
            .iter()
            .filter_map(|constraint| constraint.trait_satisfaction_requirement())
            .map(|(_, application)| context.semantic_values().trait_application_data(application).definition()),
    );

    Ok(())
}
