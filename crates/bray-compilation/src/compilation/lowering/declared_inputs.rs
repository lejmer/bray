use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::sync::Arc;

use bray_binder::SymbolQueryProvider;
use bray_checker::body::{DeclaredInputs, InputBorrows, WriteSet};
use bray_diagnostics::DiagnosticResult;
use bray_ir::MirUnit;
use bray_symbols::{
    AccessPathRoot, AnySymbolId, BorrowKind, CallableSignatureQuery, CallableSignatureTemplate, CallableSymbolId,
    ImplementationCoherenceQuery, ReceiverMode, SelfTypeContext, SymbolOrdinal, SymbolQueryRequest, TypeData, TypeId,
};

use super::super::Compilation;
use super::super::substitution::open_named_type;
use super::borrows::{TypeContents, declared_calls};
use crate::compilation::binder::binding_query_error;
use crate::compilation::implementation::fulfilled_callable;
use crate::fact::{CancellationToken, FactQueryError};

type DeclaredSignature = Arc<DiagnosticResult<CallableSignatureTemplate>>;

impl Compilation {
    /// Returns what the declaration of a body, and of each callable that it calls, says about the borrows it gets.
    pub(super) fn declared_callees(
        &self,
        mir: &MirUnit,
        own: Option<CallableSymbolId>,
        cancellation: &CancellationToken,
    ) -> Result<HashMap<CallableSymbolId, Arc<DeclaredInputs>>, FactQueryError> {
        let mut places = TypeContents::places();
        let mut completions = TypeContents::completions();
        let mut declared = HashMap::new();

        for callable in own.into_iter().chain(declared_calls(mir).map(|(_, callable)| callable)) {
            if let Entry::Vacant(entry) = declared.entry(callable) {
                let borrows = self.callable_inputs(callable, &mut places, &mut completions, cancellation)?;

                entry.insert(Arc::new(borrows));
            }
        }

        Ok(declared)
    }

    fn callable_inputs(
        &self,
        callable: CallableSymbolId,
        places: &mut TypeContents,
        completions: &mut TypeContents,
        cancellation: &CancellationToken,
    ) -> Result<DeclaredInputs, FactQueryError> {
        let values = self.semantic_value_store()?;

        let (signature, contract) = self.signature_and_contract(callable, cancellation)?;

        // A type with an invalid constant is an error already, so nothing is ruled out here.
        let (has_place, completes_later) = match self.resolve_declared_type(contract.value().result(), cancellation)? {
            Some(result) => (self.may_contain(result, places)?, self.may_contain(result, completions)?),
            None => (true, true),
        };

        // The clause of a fulfillment can only narrow what the trait says.
        let kept = |entry| {
            contract.value().borrows().map_or(has_place, |borrows| borrows.contains(&entry))
                && signature.value().borrows().is_none_or(|borrows| borrows.contains(&entry))
        };

        let receiver = signature.value().receiver().map(|receiver| match receiver.mode() {
            ReceiverMode::Shared | ReceiverMode::Mutable => Some(AccessPathRoot::Receiver),
            ReceiverMode::Consuming | ReceiverMode::ConsumingMutable => None,
        });

        let parameters = signature
            .value()
            .parameter_type_templates(values)
            .unwrap_or_else(|error| panic!("the signature of {callable:?} names its parameter types: {error:?}"))
            .iter()
            .zip(0..)
            .map(|(parameter, position)| {
                let ty = self.resolve_declared_type(parameter, cancellation)?;

                Ok(match ty.map(|ty| values.type_data(ty)) {
                    Some(TypeData::Borrow { .. }) => Some(AccessPathRoot::Parameter(SymbolOrdinal::new(position))),
                    _ => None,
                })
            })
            .collect::<Result<Vec<_>, FactQueryError>>()?;

        let first = u32::from(receiver.is_some());
        let writes = declared_writes(contract.value().writes(), signature.value().writes(), first);

        // Callers rely on the declaration that the contract states, so its types say where a borrow can be stored.
        let reach = self.input_reach(contract.value(), cancellation)?;
        let mut inputs = Vec::with_capacity(reach.len());

        for (position, root) in (0..).zip(receiver.into_iter().chain(parameters)) {
            inputs.push(match root {
                Some(root) => InputBorrows::Lent {
                    kept: kept(root),
                    stored: self.stores_lent(&reach, position, writes.as_ref())?,
                },
                None => InputBorrows::Owned,
            });
        }

        Ok(DeclaredInputs {
            inputs: inputs.into(),
            completes_later,
            lists_borrows: contract.value().borrows().is_some() || signature.value().borrows().is_some(),
            writes,
        })
    }

    /// Returns what a callable can do with each of its inputs, in the order of the declaration.
    fn input_reach(
        &self,
        signature: &CallableSignatureTemplate,
        cancellation: &CancellationToken,
    ) -> Result<Vec<InputReach>, FactQueryError> {
        let values = self.semantic_value_store()?;
        let mut reach = Vec::new();

        if let Some(receiver) = signature.receiver() {
            let ty = receiver.ty();

            reach.push(match (values.type_data(ty), receiver.mode()) {
                (TypeData::Borrow { kind, target }, _) => InputReach {
                    lent: Some((*kind, self.receiver_target(*target, cancellation)?)),
                    changes: Changes::Behind(ty),
                },
                (_, mode) => {
                    let subject = self.receiver_target(ty, cancellation)?;

                    match mode {
                        ReceiverMode::Shared => InputReach {
                            lent: Some((BorrowKind::Shared, subject)),
                            changes: Changes::Nothing,
                        },
                        ReceiverMode::Mutable => InputReach {
                            lent: Some((BorrowKind::Mutable, subject)),
                            changes: Changes::Whole(subject),
                        },
                        ReceiverMode::Consuming | ReceiverMode::ConsumingMutable => {
                            InputReach { lent: None, changes: Changes::Behind(subject) }
                        }
                    }
                }
            });
        }

        let parameters = signature
            .parameter_type_templates(values)
            .unwrap_or_else(|error| panic!("a signature names its parameter types: {error:?}"));

        for parameter in parameters.iter() {
            reach.push(match self.resolve_declared_type(parameter, cancellation)? {
                Some(ty) => InputReach {
                    lent: match values.type_data(ty) {
                        TypeData::Borrow { kind, target } => Some((*kind, *target)),
                        _ => None,
                    },
                    changes: Changes::Behind(ty),
                },
                None => InputReach { lent: None, changes: Changes::Nothing },
            });
        }

        Ok(reach)
    }

    /// Returns the type that a borrow of the receiver leads to, with the type that `Self` stands for in a named type or
    /// an implementation.
    fn receiver_target(&self, ty: TypeId, cancellation: &CancellationToken) -> Result<TypeId, FactQueryError> {
        match self.semantic_value_store()?.type_data(ty) {
            TypeData::ContextualSelf(SelfTypeContext::NamedType(definition)) => {
                open_named_type(&self.binding_context(cancellation)?, *definition)
            }
            TypeData::ContextualSelf(SelfTypeContext::Implementation(implementation)) => self
                .binding_context(cancellation)?
                .resolve_symbol_query(SymbolQueryRequest::<ImplementationCoherenceQuery>::new(*implementation))
                .map(|coherence| coherence.value().subject())
                .map_err(binding_query_error),
            _ => Ok(ty),
        }
    }

    /// Whether a callable can store the borrow that it is lent at a position in what another input lets it change,
    /// because the type there has a place for it.
    fn stores_lent(
        &self,
        reach: &[InputReach],
        position: u32,
        writes: Option<&WriteSet>,
    ) -> Result<bool, FactQueryError> {
        let Some((kind, target)) = reach[usize::try_from(position).expect("a position fits")].lent else {
            return Ok(false);
        };

        for (other, input) in (0..).zip(reach) {
            if other == position || writes.is_some_and(|writes| !writes.includes(other)) {
                continue;
            }

            let has_place = match input.changes {
                Changes::Nothing => false,
                Changes::Whole(ty) => self.may_contain(ty, &mut TypeContents::place(kind, target))?,
                Changes::Behind(ty) => self.may_contain(ty, &mut TypeContents::changeable_place(kind, target))?,
            };

            if has_place {
                return Ok(true);
            }
        }

        Ok(false)
    }

    /// Returns the write set that a clause of a callable states.
    pub(super) fn declared_write_set(
        &self,
        callable: CallableSymbolId,
        cancellation: &CancellationToken,
    ) -> Result<Option<WriteSet>, FactQueryError> {
        let (signature, contract) = self.signature_and_contract(callable, cancellation)?;

        let first = u32::from(signature.value().receiver().is_some());

        Ok(declared_writes(contract.value().writes(), signature.value().writes(), first))
    }

    /// Returns the types that calls with a declared write set get, with whether they lead to raw memory.
    pub(super) fn written_pointers(
        &self,
        mir: &MirUnit,
        declared: &HashMap<CallableSymbolId, Arc<DeclaredInputs>>,
    ) -> Result<TypeContents, FactQueryError> {
        let mut pointers = TypeContents::raw_pointers();

        for (call, callable) in declared_calls(mir) {
            if declared[&callable].writes.is_some() {
                for argument in call.arguments() {
                    let ty = mir.operand_type(argument.value()).expect("an argument belongs to its body");

                    self.may_contain(ty, &mut pointers)?;
                }
            }
        }

        Ok(pointers)
    }

    /// Returns the signature of a callable, and the one that states what its callers rely on. A fulfillment keeps what
    /// the trait says.
    pub(super) fn signature_and_contract(
        &self,
        callable: CallableSymbolId,
        cancellation: &CancellationToken,
    ) -> Result<(DeclaredSignature, DeclaredSignature), FactQueryError> {
        let context = self.binding_context(cancellation)?;

        let signature = |callable| {
            context
                .resolve_symbol_query(SymbolQueryRequest::<CallableSignatureQuery>::new(callable))
                .map_err(binding_query_error)
        };

        let contract = match callable.into_any() {
            AnySymbolId::TraitCallableFulfillment(fulfillment) => {
                fulfilled_callable(&context, fulfillment)?.map_or(callable, Into::into)
            }
            _ => callable,
        };

        Ok((signature(callable)?, signature(contract)?))
    }
}

/// What a callable can do with one of its inputs.
struct InputReach {
    /// The kind and target of the borrow that a call lends through the input.
    lent: Option<(BorrowKind, TypeId)>,
    /// What the callable can change through the input.
    changes: Changes,
}

/// What a callable can change through an input.
#[derive(Clone, Copy)]
enum Changes {
    /// Nothing.
    Nothing,
    /// The value of this type itself, which the call borrows mutably.
    Whole(TypeId),
    /// What the mutable borrows in a value of this type lead to.
    Behind(TypeId),
}

/// Returns the write set that the clauses of a callable state, where the position of its first parameter is `first`.
///
/// The clause of a fulfillment can only narrow what the trait says, so only what both name is left.
fn declared_writes(
    contract: Option<&[AccessPathRoot]>,
    own: Option<&[AccessPathRoot]>,
    first: u32,
) -> Option<WriteSet> {
    let named = own.or(contract)?;
    let allowed = |root: &&AccessPathRoot| contract.is_none_or(|contract| contract.contains(root));

    let inputs = named.iter().filter(allowed).filter_map(|root| match root {
        AccessPathRoot::Receiver => Some(0),
        AccessPathRoot::Parameter(position) => Some(first + position.raw()),
        AccessPathRoot::External => None,
    });

    let external = named.iter().filter(allowed).any(|root| *root == AccessPathRoot::External);

    Some(WriteSet::listed(inputs, external))
}
