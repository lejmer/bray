//! The storage outside a body that the results of its calls can lead to.

use std::collections::BTreeMap;

use bray_binder::SymbolQueryProvider;
use bray_checker::body::{DeclaredInputs, InputPart, StaticPart};
use bray_ir::{
    MirAsyncOperation, MirFrameInitializer, MirOperation, MirOperationId, MirOperationKind, MirPlace, MirProjection,
    MirProjectionKind, MirSourceAnchor, MirStorageId, MirStorageKind, MirUnit,
};
use bray_symbols::{
    AccessPath, AccessPathRoot, CallFacts, GenericSubstitutionId, StaticDeclaredTypeQuery, StaticInstanceKey,
    StaticReferenceSelection, StaticSymbolId, SymbolQueryRequest, TypeData, TypeId,
};

use super::super::borrows::TypeContents;
use super::callable::{Callee, CalleeInputs};
use crate::compilation::Compilation;
use crate::compilation::binder::binding_query_error;
use crate::compilation::substitution::empty_substitution;
use crate::fact::{CancellationToken, FactQueryError};

/// The parts of statics that the results of operations can lead to.
type CallStatics = Vec<(MirOperationId, Box<[StaticPart]>)>;

/// The storage that the results of a body's operations can lead to although nothing in the body does.
pub(in crate::compilation::lowering) struct ReachedStorage {
    pub(in crate::compilation::lowering) statics: CallStatics,
    /// The operations whose result can lead to storage that no declaration names, with a storage for all of it.
    pub(in crate::compilation::lowering) outside: BTreeMap<MirOperationId, MirStorageId>,
}

impl Compilation {
    /// Returns what the results of a body's calls can lead to outside the body, as the declarations of the callables and the
    /// bodies of the default values that they run say. The body comes with storage for what it doesn't name itself, for
    /// the body check only.
    pub(in crate::compilation::lowering) fn with_reached_storage(
        &self,
        mir: &MirUnit,
        callee: &dyn Fn(&MirOperationKind) -> Option<Callee>,
        declared: &CalleeInputs,
        defaults: &BTreeMap<MirOperationId, CallFacts>,
        cancellation: &CancellationToken,
    ) -> Result<(MirUnit, ReachedStorage), FactQueryError> {
        let values = self.semantic_value_store()?;
        let mut places = TypeContents::places_behind();

        let mut body = mir.clone();
        let mut calls = Vec::new();
        let mut outside = BTreeMap::new();
        let mut references = TypeContents::references();

        for (id, operation) in mir.operations_with_ids() {
            let entries = match callee(operation.kind()) {
                Some(callee) => &*declared[&callee].statics,
                None => defaults.get(&id).map_or(&[][..], CallFacts::statics),
            };

            if entries.is_empty() {
                let declared = callee(operation.kind()).map(|callee| &*declared[&callee]);

                if let Some(ty) =
                    self.result_from_outside(mir, operation, declared, defaults.get(&id), &mut references)?
                {
                    let source = operation.source().clone();

                    let (reaching, storage) =
                        bray_lowering::add_reached_storage(body, source, MirStorageKind::Temporary, ty);

                    body = reaching;
                    outside.insert(id, storage);
                }

                continue;
            }

            // Code that knows more about the type can find a place for a borrow where this body sees none.
            let is_behind = match operation.result() {
                Some(result) => {
                    let ty = mir.value(result).expect("an operation's result belongs to its body").ty();

                    !values.type_is_concrete(ty) || self.may_contain(ty, &mut places)?
                }
                None => false,
            };

            let mut parts = Vec::with_capacity(entries.len());

            for entry in entries {
                let AccessPathRoot::Static(declaration, arguments) = *entry.root() else {
                    panic!("only an entry with a static as its root leads to one: {entry:?}");
                };

                let substitution = self.static_substitution(declaration, arguments)?;

                // A reference to native storage gives a raw pointer to storage outside the program.
                let Some(ty) = self.owned_static_type(declaration, substitution, cancellation)? else {
                    continue;
                };

                let (named, storage) = self.static_storage(body, operation.source(), declaration, substitution, ty)?;

                body = named;

                let path = self.static_path(entry, ty, cancellation)?;
                let part = path.last().map_or(ty, MirProjection::result_type);

                parts.push(StaticPart {
                    place: MirPlace::new(storage, path, part),
                    is_borrowed: entry.borrow().is_some(),
                    is_behind,
                });
            }

            if !parts.is_empty() {
                calls.push((id, parts.into()));
            }
        }

        Ok((body, ReachedStorage { statics: calls, outside }))
    }

    /// Returns the type of what an operation results in when the result can lead to storage that code can store a borrow
    /// in, and none of the inputs and statics that the declaration names leads there. A raw pointer in an input may itself
    /// come from outside, so only the body check knows.
    fn result_from_outside(
        &self,
        mir: &MirUnit,
        operation: &MirOperation,
        declared: Option<&DeclaredInputs>,
        defaults: Option<&CallFacts>,
        references: &mut TypeContents,
    ) -> Result<Option<TypeId>, FactQueryError> {
        let Some(result) = operation.result() else {
            return Ok(None);
        };

        let ty = mir.value(result).expect("an operation's result belongs to its body").ty();

        let inputs = match operation.kind() {
            MirOperationKind::Call(call)
            | MirOperationKind::Async(MirAsyncOperation::CreateFrame {
                initializer: MirFrameInitializer::Callable(call),
                ..
            }) => call
                .arguments()
                .iter()
                .map(|argument| (call.input_position(argument), argument.value()))
                .collect::<Vec<_>>(),
            MirOperationKind::Memory(memory) if declared.is_some() => (0..).zip(memory.operands()).collect(),
            _ => return Ok(None),
        };

        let takes_borrows = match declared {
            Some(declared) => declared.result_takes_borrows,
            None => self.may_contain(ty, &mut TypeContents::shown_stores())?,
        };

        if !takes_borrows {
            return Ok(None);
        }

        for (position, input) in inputs {
            let is_kept = match (declared, defaults) {
                (Some(declared), _) => declared.keeps(position),
                (None, Some(facts)) => facts.lends(position) || facts.hands_on(position),
                (None, None) => true,
            };

            let input = mir.operand_type(input).expect("an input of a call belongs to its body");

            if is_kept && self.may_contain(input, references)? {
                return Ok(None);
            }
        }

        Ok(Some(ty))
    }

    /// Returns whether code can change what an entry of a `borrows(...)` clause with a static as its root names, with only
    /// a shared borrow of it.
    pub(in crate::compilation) fn names_changeable_static(
        &self,
        entry: &AccessPath,
        cancellation: &CancellationToken,
    ) -> Result<bool, FactQueryError> {
        let AccessPathRoot::Static(declaration, arguments) = *entry.root() else {
            return Ok(false);
        };

        let substitution = self.static_substitution(declaration, arguments)?;

        let Some(ty) = self.owned_static_type(declaration, substitution, cancellation)? else {
            return Ok(false);
        };

        let path = self.static_path(entry, ty, cancellation)?;
        let part = path.last().map_or(ty, MirProjection::result_type);

        self.may_contain(part, &mut TypeContents::shared_changes())
    }

    /// Returns the substitution of a static that an entry names with these arguments, or without any.
    fn static_substitution(
        &self,
        declaration: StaticSymbolId,
        arguments: Option<GenericSubstitutionId>,
    ) -> Result<GenericSubstitutionId, FactQueryError> {
        match arguments {
            Some(arguments) => Ok(arguments),
            None => empty_substitution(self.semantic_value_store()?, declaration.into()),
        }
    }

    /// Returns the type of a static whose storage belongs to the program, or none for native storage.
    fn owned_static_type(
        &self,
        declaration: StaticSymbolId,
        substitution: GenericSubstitutionId,
        cancellation: &CancellationToken,
    ) -> Result<Option<TypeId>, FactQueryError> {
        if self.is_native_static(declaration, cancellation)? {
            return Ok(None);
        }

        let declared = self
            .binding_context(cancellation)?
            .resolve_symbol_query(SymbolQueryRequest::<StaticDeclaredTypeQuery>::new(declaration))
            .map_err(binding_query_error)?;

        self.resolve_codegen_type(declared.value(), substitution, cancellation)
            .map(Some)
    }

    /// Returns the storage of a static in a body, which gets one when it has none.
    fn static_storage(
        &self,
        body: MirUnit,
        source: &MirSourceAnchor,
        declaration: StaticSymbolId,
        substitution: GenericSubstitutionId,
        ty: TypeId,
    ) -> Result<(MirUnit, MirStorageId), FactQueryError> {
        let own = body.storages_with_ids().find_map(|(id, storage)| {
            matches!(
                storage.kind(),
                MirStorageKind::Static(reference)
                    if reference.template().declaration() == declaration && reference.substitution() == substitution
            )
            .then_some(id)
        });

        if let Some(own) = own {
            return Ok((body, own));
        }

        let target = self.requested_target().profile().identity().clone();
        let instance = StaticInstanceKey::new(declaration, substitution, [], target);

        let reference = if self.semantic_value_store()?.substitution_is_concrete(substitution) {
            StaticReferenceSelection::closed(instance)
        } else {
            StaticReferenceSelection::open(instance)
        };

        Ok(bray_lowering::add_reached_storage(
            body,
            source.clone(),
            MirStorageKind::Static(reference),
            ty,
        ))
    }

    /// Returns the projections from a static of a type to the part that an entry names.
    fn static_path(
        &self,
        entry: &AccessPath,
        ty: TypeId,
        cancellation: &CancellationToken,
    ) -> Result<Vec<MirProjection>, FactQueryError> {
        let part = InputPart {
            position: 0,
            path: entry.steps().into(),
            kept: true,
            shared: true,
            written: false,
        };

        let within = self.part_projections(&[part], |_| Some(ty), cancellation)?;

        // The path of an input starts behind its borrow.
        let through = match self.semantic_value_store()?.type_data(ty) {
            TypeData::Borrow { target, .. } if !entry.steps().is_empty() => {
                Some(MirProjection::new(MirProjectionKind::Dereference, ty, *target))
            }
            _ => None,
        };

        Ok(through
            .into_iter()
            .chain(within.iter().flat_map(|part| part.path.iter().cloned()))
            .collect())
    }
}
