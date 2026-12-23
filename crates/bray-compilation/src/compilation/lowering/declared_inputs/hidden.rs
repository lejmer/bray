//! Borrows that a declaration hides, because it writes their type with a type parameter, `Self` in a trait or a
//! type-valued member. Generic code calls the declaration without seeing them.

use std::collections::BTreeSet;

use bray_binder::{BindingQueryContext, SymbolQueryProvider};
use bray_checker::flow::EscapingBorrow;
use bray_symbols::{
    AnySymbolId, BorrowKind, CallableSymbolId, GenericArgument, ImplementationCoherenceQuery, ImplementationSymbolId,
    SemanticValueStore, SymbolQueryRequest, TypeData, TypeId,
};

use super::super::borrows::TypeContents;
use super::stored::InputReach;
use crate::compilation::Compilation;
use crate::compilation::binder::{ClauseInputs, binding_query_error};
use crate::fact::{CancellationToken, FactQueryError};

impl Compilation {
    /// Returns for each input of a declaration or a callable type whether a call can store a borrow behind the borrows that
    /// are already inside the input.
    ///
    /// It can only where the declaration shows those borrows. The code of a generic function doesn't know the borrows
    /// inside a value of a type parameter. An implementation of a trait member can't store behind them, and neither can a
    /// callable value that the function gets.
    pub(super) fn stores_behind(
        &self,
        inputs: &ClauseInputs,
        cancellation: &CancellationToken,
    ) -> Result<Box<[bool]>, FactQueryError> {
        let mut shown = TypeContents::shown_stores();

        self.input_reach(inputs, cancellation)?
            .iter()
            .map(|input| input.brought_type().map_or(Ok(true), |ty| self.may_contain(ty, &mut shown)))
            .collect()
    }

    /// Returns the positions of the inputs with borrows that the body of a callable can store a borrow behind although
    /// its callers may not see them, because it implements a trait member whose declaration hides them.
    pub(in crate::compilation::lowering) fn hidden_inputs(
        &self,
        callable: CallableSymbolId,
        cancellation: &CancellationToken,
    ) -> Result<Vec<u32>, FactQueryError> {
        if self.contract_callable(callable, cancellation)? == callable {
            return Ok(Vec::new());
        }

        let (own, stated) = self.own_and_stated_reach(callable, cancellation)?;

        // The body then counts as knowing the types that its callables know.
        let mut stores = if self.gets_unchecked_callables(callable, cancellation)? {
            TypeContents::stored_borrows()
        } else {
            TypeContents::shown_stores()
        };

        self.hidden_positions(&own, &stated, &mut stores)
    }

    /// Returns the positions of the inputs with borrows that code can store a borrow behind, which `stores` looks for,
    /// where the declaration that states `stated` doesn't show them.
    pub(in crate::compilation::lowering) fn hidden_positions(
        &self,
        own: &[InputReach],
        stated: &[InputReach],
        stores: &mut TypeContents,
    ) -> Result<Vec<u32>, FactQueryError> {
        let mut hidden = Vec::new();

        for (position, (own, stated)) in (0..).zip(own.iter().zip(stated)) {
            if let (Some(own), Some(stated)) = (own.brought_type(), stated.brought_type())
                && self.hides_stores(stated, own, stores)?
            {
                hidden.push(position);
            }
        }

        Ok(hidden)
    }

    /// Returns whether a body can get callables that nobody compared with the types that it writes for them.
    ///
    /// Where a callable gets a type that a declaration writes, the code that hands it over makes sure that it stores
    /// nothing behind a hidden borrow. An implementation for a type such as `Handler<func(pos value: T)>` is found
    /// through the type of a value that exists already.
    pub(super) fn gets_unchecked_callables(
        &self,
        callable: CallableSymbolId,
        cancellation: &CancellationToken,
    ) -> Result<bool, FactQueryError> {
        let AnySymbolId::TraitCallableFulfillment(fulfillment) = callable.into_any() else {
            return Ok(false);
        };

        if !self.equal_callable_types(callable.into_any(), cancellation)?.is_empty() {
            return Ok(true);
        }

        let context = self.binding_context(cancellation)?;

        let implementation = context
            .containing_symbol(fulfillment.into())
            .map_err(binding_query_error)?
            .and_then(ImplementationSymbolId::try_from_any)
            .expect("a fulfillment belongs to an implementation");

        let header = context
            .resolve_symbol_query(SymbolQueryRequest::<ImplementationCoherenceQuery>::new(implementation))
            .map_err(binding_query_error)?;

        let values = self.semantic_value_store()?;

        let arguments = |substitution| {
            values
                .generic_substitution_data(substitution)
                .bindings()
                .iter()
                .filter_map(|binding| match binding.argument() {
                    GenericArgument::Type(ty) => Some(ty),
                    GenericArgument::Constant(_) => None,
                })
        };

        let mut types = vec![header.value().subject()];

        if let Some(application) = header.value().trait_application() {
            types.extend(arguments(values.trait_application_data(application).substitution()));
        }

        // What the fields of a type hold was compared where the body of the program put it there.
        while let Some(ty) = types.pop() {
            match values.type_data(ty) {
                TypeData::Callable(_) => return Ok(true),
                TypeData::Borrow { target, .. }
                | TypeData::OwnedIndirection { target, .. }
                | TypeData::Array { element: target, .. }
                | TypeData::FlexibleArray(target)
                | TypeData::Slice(target)
                | TypeData::Nullable(target) => types.push(*target),
                TypeData::Tuple(elements) => types.extend(elements.iter().copied()),
                TypeData::Named { substitution, .. } => types.extend(arguments(*substitution)),
                TypeData::TraitView(application) => {
                    types.extend(arguments(values.trait_application_data(*application).substitution()));
                }
                _ => {}
            }
        }

        Ok(false)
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

        // The declaration doesn't know the type, so it shows nothing in the value.
        let Some(parts) = paired_parts(values, stated, own) else {
            return self.may_contain(own, stores);
        };

        for PairedPart { stated, own, .. } in parts {
            if self.hides_stores(stated, own, stores)? {
                return Ok(true);
            }
        }

        Ok(false)
    }
}

/// A part of a value with the type that a declaration writes for it.
pub(in crate::compilation::lowering) struct PairedPart {
    pub(in crate::compilation::lowering) stated: TypeId,
    pub(in crate::compilation::lowering) own: TypeId,
    /// Whether code that gets the value may put another value there.
    pub(in crate::compilation::lowering) is_replaceable: bool,
}

/// Returns the parts of a value of the type `own`, for which a declaration writes the type `stated`, or nothing when the
/// declaration doesn't show what the value consists of.
pub(in crate::compilation::lowering) fn paired_parts(
    values: &SemanticValueStore,
    stated: TypeId,
    own: TypeId,
) -> Option<Vec<PairedPart>> {
    let part = |stated, own, is_replaceable| PairedPart { stated, own, is_replaceable };

    let arguments = |stated, own| {
        let arguments = |substitution| {
            values
                .generic_substitution_data(substitution)
                .bindings()
                .iter()
                .map(|binding| binding.argument())
        };

        // The declaration of the generic type can use its argument in any way.
        arguments(stated)
            .zip(arguments(own))
            .filter_map(|arguments| match arguments {
                (GenericArgument::Type(stated), GenericArgument::Type(own)) => Some(part(stated, own, true)),
                _ => None,
            })
            .collect()
    };

    Some(match (values.type_data(stated), values.type_data(own)) {
        (TypeData::Borrow { target: stated, .. }, TypeData::Borrow { kind, target: own }) => {
            vec![part(*stated, *own, *kind == BorrowKind::Mutable)]
        }
        (TypeData::OwnedIndirection { target: stated, .. }, TypeData::OwnedIndirection { target: own, .. })
        | (TypeData::Array { element: stated, .. }, TypeData::Array { element: own, .. })
        | (TypeData::FlexibleArray(stated), TypeData::FlexibleArray(own))
        | (TypeData::Slice(stated), TypeData::Slice(own))
        | (TypeData::Nullable(stated), TypeData::Nullable(own)) => vec![part(*stated, *own, false)],
        (TypeData::Tuple(stated), TypeData::Tuple(own)) => stated
            .iter()
            .zip(own.iter())
            .map(|(stated, own)| part(*stated, *own, false))
            .collect(),
        (
            TypeData::Named { definition: stated, substitution: stated_arguments },
            TypeData::Named { definition: own, substitution: own_arguments },
        ) if stated == own => arguments(*stated_arguments, *own_arguments),
        (TypeData::TraitView(stated), TypeData::TraitView(own)) => {
            let stated = values.trait_application_data(*stated);
            let own = values.trait_application_data(*own);

            arguments(stated.substitution(), own.substitution())
        }
        _ => return None,
    })
}
