//! Borrows that a declaration hides, because it writes their type with a type parameter, `Self` in a trait or a
//! type-valued member. Generic code calls the declaration without seeing them.

use std::collections::BTreeSet;

use bray_checker::body::EscapingBorrow;
use bray_symbols::{AnySymbolId, CallableSymbolId, GenericArgument, TypeData, TypeId};

use super::super::borrows::TypeContents;
use super::stored::InputReach;
use crate::compilation::Compilation;
use crate::compilation::binder::ClauseInputs;
use crate::fact::{CancellationToken, FactQueryError};

impl Compilation {
    /// Returns for each input of a declaration whether a call can store a borrow behind the borrows that are already
    /// inside the input.
    ///
    /// It can only where the declaration shows those borrows. The code of a generic function doesn't know the borrows
    /// inside a value of a type parameter, and an implementation of a trait member can't store behind them. A callable
    /// value that the function gets may know more about the type, so it can still store something there.
    pub(super) fn stores_behind(
        &self,
        callable: CallableSymbolId,
        inputs: &ClauseInputs,
        cancellation: &CancellationToken,
    ) -> Result<Box<[bool]>, FactQueryError> {
        let types = self
            .input_reach(inputs, cancellation)?
            .iter()
            .map(InputReach::brought_type)
            .collect::<Vec<_>>();

        if !matches!(callable.into_any(), AnySymbolId::TraitCallableMember(_)) {
            let mut callables = TypeContents::callables();

            for ty in &types {
                let reaches_callable = match ty {
                    Some(ty) => self.may_contain(*ty, &mut callables)?,
                    None => true,
                };

                if reaches_callable {
                    return Ok(vec![true; types.len()].into());
                }
            }
        }

        let mut shown = TypeContents::shown_stores();

        types
            .iter()
            .map(|ty| ty.map_or(Ok(true), |ty| self.may_contain(ty, &mut shown)))
            .collect()
    }

    /// Returns the positions of the inputs with borrows that the body of a callable can store a borrow behind although
    /// its callers may not see them, because it implements a trait member whose declaration hides them.
    pub(in crate::compilation::lowering) fn hidden_inputs(
        &self,
        callable: CallableSymbolId,
        cancellation: &CancellationToken,
    ) -> Result<Vec<u32>, FactQueryError> {
        let member = self.contract_callable(callable, cancellation)?;

        if member == callable {
            return Ok(Vec::new());
        }

        let (own, stated) = self.own_and_stated_reach(callable, cancellation)?;

        // A callable value that the body reaches can know what the body doesn't, so the body counts as knowing it too.
        let mut callables = TypeContents::callables();
        let mut reaches_callable = false;

        for ty in own.iter().filter_map(InputReach::brought_type) {
            reaches_callable = reaches_callable || self.may_contain(ty, &mut callables)?;
        }

        let mut stores = if reaches_callable {
            TypeContents::stored_borrows()
        } else {
            TypeContents::shown_stores()
        };

        let mut hidden = Vec::new();

        for (position, (own, stated)) in (0..).zip(own.iter().zip(&stated)) {
            if let (Some(own), Some(stated)) = (own.brought_type(), stated.brought_type())
                && self.hides_stores(stated, own, &mut stores)?
            {
                hidden.push(position);
            }
        }

        Ok(hidden)
    }

    /// Returns the types of the values that a body can store behind hidden borrows only because it doesn't know a type:
    /// the type of the value, or the type of the storage.
    pub(in crate::compilation::lowering) fn unknown_stored_values(
        &self,
        own: Option<CallableSymbolId>,
        escaping: &[EscapingBorrow],
        cancellation: &CancellationToken,
    ) -> Result<BTreeSet<TypeId>, FactQueryError> {
        let stored = escaping.iter().filter_map(|borrow| borrow.stored).collect::<BTreeSet<_>>();

        let Some(own) = own.filter(|_| !stored.is_empty()) else {
            return Ok(BTreeSet::new());
        };

        if !self.hides_known_places(own, cancellation)? {
            return Ok(stored);
        }

        let mut places = TypeContents::places();
        let mut unknown = BTreeSet::new();

        for ty in stored {
            if !self.may_contain(ty, &mut places)? {
                unknown.insert(ty);
            }
        }

        Ok(unknown)
    }

    /// Returns whether the borrows that callers of a callable may not see lead to a place for a borrow whatever the
    /// type parameters stand for.
    fn hides_known_places(
        &self,
        callable: CallableSymbolId,
        cancellation: &CancellationToken,
    ) -> Result<bool, FactQueryError> {
        let hidden = self.hidden_inputs(callable, cancellation)?;

        let (inputs, _) = self.own_and_stated_reach(callable, cancellation)?;

        let mut places = TypeContents::stored_places();

        for (position, input) in (0..).zip(&inputs) {
            if hidden.contains(&position)
                && let Some(ty) = input.brought_type()
                && self.may_contain(ty, &mut places)?
            {
                return Ok(true);
            }
        }

        Ok(false)
    }

    /// Returns what a callable can do with each of its inputs, and what the declaration that its callers rely on says about
    /// them.
    fn own_and_stated_reach(
        &self,
        callable: CallableSymbolId,
        cancellation: &CancellationToken,
    ) -> Result<(Vec<InputReach>, Vec<InputReach>), FactQueryError> {
        let member = self.contract_callable(callable, cancellation)?;

        let (signature, contract) = self.signature_and_contract(callable, cancellation)?;

        let (own, _) = self.declared_types(callable, signature.value(), cancellation)?;

        let (stated, _) = self.declared_types(member, contract.value(), cancellation)?;

        Ok((
            self.own_reach(&own, &stated, cancellation)?,
            self.input_reach(&stated, cancellation)?,
        ))
    }

    /// Returns whether `own` has borrows that code can store a borrow behind, which `stores` looks for, where `stated`,
    /// the type that a declaration writes for the same value, doesn't show them.
    fn hides_stores(&self, stated: TypeId, own: TypeId, stores: &mut TypeContents) -> Result<bool, FactQueryError> {
        let values = self.semantic_value_store()?;

        if values.type_is_concrete(stated) {
            return Ok(false);
        }

        let parts = match (values.type_data(stated), values.type_data(own)) {
            (TypeData::Borrow { target: stated, .. }, TypeData::Borrow { target: own, .. })
            | (TypeData::OwnedIndirection { target: stated, .. }, TypeData::OwnedIndirection { target: own, .. })
            | (TypeData::Array { element: stated, .. }, TypeData::Array { element: own, .. })
            | (TypeData::FlexibleArray(stated), TypeData::FlexibleArray(own))
            | (TypeData::Slice(stated), TypeData::Slice(own))
            | (TypeData::Nullable(stated), TypeData::Nullable(own)) => vec![(*stated, *own)],
            (TypeData::Tuple(stated), TypeData::Tuple(own)) => {
                stated.iter().copied().zip(own.iter().copied()).collect()
            }
            (
                TypeData::Named { definition: stated, substitution: stated_arguments },
                TypeData::Named { definition: own, substitution: own_arguments },
            ) if stated == own => {
                let arguments = |substitution| {
                    values
                        .generic_substitution_data(substitution)
                        .bindings()
                        .iter()
                        .map(|binding| binding.argument())
                };

                arguments(*stated_arguments)
                    .zip(arguments(*own_arguments))
                    .filter_map(|arguments| match arguments {
                        (GenericArgument::Type(stated), GenericArgument::Type(own)) => Some((stated, own)),
                        _ => None,
                    })
                    .collect()
            }
            // The declaration doesn't know the type, so it shows nothing in the value.
            _ => return self.may_contain(own, stores),
        };

        for (stated, own) in parts {
            if self.hides_stores(stated, own, stores)? {
                return Ok(true);
            }
        }

        Ok(false)
    }
}
