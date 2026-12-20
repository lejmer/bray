use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::sync::Arc;

use bray_binder::SymbolQueryProvider;
use bray_checker::body::{DeclaredInputs, InputBorrows, InputPart, StoredBorrows, WriteSet};
use bray_declarations::SyntaxAnchor;
use bray_diagnostics::DiagnosticResult;
use bray_ir::{MirOperationKind, MirUnit};
use bray_symbols::{
    AccessPath, AccessPathRoot, AccessPathStep, AnySymbolId, BorrowKind, CallableSignatureQuery,
    CallableSignatureTemplate, CallableSymbolId, ReceiverMode, SymbolOrdinal, SymbolQueryRequest, TypeData,
};

use super::super::borrows::{TypeContents, declared_calls, declared_operation};
use crate::compilation::Compilation;
use crate::compilation::binder::{binding_query_error, guarded_access_paths};
use crate::compilation::implementation::fulfilled_callable;
use crate::fact::{CancellationToken, FactQueryError};

type DeclaredSignature = Arc<DiagnosticResult<CallableSignatureTemplate>>;

impl Compilation {
    /// Returns what the declaration of a body, and of each callable that it calls, says about the borrows it gets.
    pub(in crate::compilation::lowering) fn declared_callees(
        &self,
        mir: &MirUnit,
        own: Option<CallableSymbolId>,
        callee: &dyn Fn(&MirOperationKind) -> Option<CallableSymbolId>,
        cancellation: &CancellationToken,
    ) -> Result<HashMap<CallableSymbolId, Arc<DeclaredInputs>>, FactQueryError> {
        let mut places = TypeContents::places();
        let mut completions = TypeContents::completions();
        let mut declared = HashMap::new();

        // A call that a static guard lets follow a trait refinement still selects the member that it calls.
        let callees = mir
            .operations()
            .iter()
            .flat_map(|operation| {
                [
                    declared_operation(operation.kind()),
                    callee(operation.kind()),
                ]
            })
            .flatten();

        for callable in own.into_iter().chain(callees) {
            if let Entry::Vacant(entry) = declared.entry(callable) {
                let borrows = self.callable_inputs(callable, None, &mut places, &mut completions, cancellation)?;

                entry.insert(Arc::new(borrows));
            }
        }

        Ok(declared)
    }

    /// Returns what the declaration of a body says about the borrows it gets where the static guard of the `when(...)`
    /// group at `group` holds.
    pub(in crate::compilation::lowering) fn guarded_inputs(
        &self,
        callable: CallableSymbolId,
        group: SyntaxAnchor,
        cancellation: &CancellationToken,
    ) -> Result<DeclaredInputs, FactQueryError> {
        self.callable_inputs(
            callable,
            Some(group),
            &mut TypeContents::places(),
            &mut TypeContents::completions(),
            cancellation,
        )
    }

    /// Returns what the declaration of a callable says about the borrows it gets, where the static guard of the
    /// `when(...)` group at `group` holds when there is one.
    pub(super) fn callable_inputs(
        &self,
        callable: CallableSymbolId,
        group: Option<SyntaxAnchor>,
        places: &mut TypeContents,
        completions: &mut TypeContents,
        cancellation: &CancellationToken,
    ) -> Result<DeclaredInputs, FactQueryError> {
        let values = self.semantic_value_store()?;

        let (mut signature, contract) = self.signature_and_contract(callable, cancellation)?;

        // The group's clauses limit what the declaration's clauses allow.
        if let Some(group) = group {
            let context = self.binding_context(cancellation)?;

            let (borrows, writes) = guarded_access_paths(&context, callable, group).map_err(binding_query_error)?;

            signature = Arc::new(DiagnosticResult::new(
                signature.value().clone().with_borrows(borrows).with_writes(writes),
                signature.diagnostics().clone(),
            ));
        }

        // A type with an invalid constant is an error already, so nothing is ruled out here.
        let (has_place, completes_later) = match self.resolve_declared_type(contract.value().result(), cancellation)? {
            Some(result) => (self.may_contain(result, places)?, self.may_contain(result, completions)?),
            None => (true, true),
        };

        let kept_paths = named_paths(contract.value().borrows(), signature.value().borrows());
        let written_paths = named_paths(contract.value().writes(), signature.value().writes());

        let named_by = if signature.value().borrows().is_some() {
            signature.value()
        } else {
            contract.value()
        };

        let first = u32::from(named_by.receiver().is_some());

        // With a clause, the result depends only on what its entries name. Every entry names what lies in an input, and
        // only an entry that borrows can keep the borrow that the call is lent. A borrow through a shared borrow stored in
        // an input names that stored borrow, which was already inside the input.
        let (kept_paths, names_stored, named_inputs, behind_pointers) = match kept_paths {
            Some(paths) => {
                let named_inputs = paths
                    .iter()
                    .filter_map(|path| input_position(path.root(), first))
                    .collect::<Vec<_>>();

                let behind_pointers = self.behind_pointers(named_by, &paths, first, cancellation)?;

                let borrows = paths.into_iter().filter(|path| path.borrow().is_some()).collect();

                let (paths, names_stored) = self.entries_of_inputs(named_by, borrows, cancellation)?;

                (Some(paths), names_stored, Some(named_inputs), behind_pointers)
            }
            None => (None, Vec::new(), None, Vec::new()),
        };

        // A fulfillment keeps what the trait says, and its own types can only narrow it.
        let own_has_place = match self.resolve_declared_type(signature.value().result(), cancellation)? {
            Some(result) => self.may_contain(result, places)?,
            None => true,
        };

        let mut keeps_stored = self.keeps_stored(contract.value(), has_place, cancellation)?;
        let own_keeps_stored = self.keeps_stored(signature.value(), own_has_place, cancellation)?;

        for (keeps, own) in keeps_stored.iter_mut().zip(own_keeps_stored) {
            *keeps &= own;
        }

        for position in names_stored {
            keeps_stored[usize::try_from(position).expect("a position fits")] = true;
        }

        let stored = keeps_stored
            .iter()
            .zip(0..)
            .map(|(keeps, position)| match &named_inputs {
                Some(named) if !named.contains(&position) => StoredBorrows::Nothing,
                _ if behind_pointers.contains(&position) => StoredBorrows::Behind,
                _ if *keeps => StoredBorrows::Kept,
                _ => StoredBorrows::Behind,
            })
            .collect();

        // The clause of a fulfillment can only narrow what the trait says, also when the trait's result type says it.
        let kept = |root| match &kept_paths {
            Some(paths) => {
                paths.iter().any(|path| path.root() == root) && (contract.value().borrows().is_some() || has_place)
            }
            None => has_place,
        };

        let receiver = signature.value().receiver().map(|receiver| match receiver.mode() {
            ReceiverMode::Shared => Some((AccessPathRoot::Receiver, BorrowKind::Shared)),
            ReceiverMode::Mutable => Some((AccessPathRoot::Receiver, BorrowKind::Mutable)),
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
                    Some(TypeData::Borrow { kind, .. }) => {
                        Some((AccessPathRoot::Parameter(SymbolOrdinal::new(position)), *kind))
                    }
                    _ => None,
                })
            })
            .collect::<Result<Vec<_>, FactQueryError>>()?;

        let writes = declared_writes(written_paths.as_deref(), first);

        // Callers rely on the declaration that the contract states, so its types say where a borrow can be stored.
        let reach = self.input_reach(contract.value(), cancellation)?;
        let mut inputs = Vec::with_capacity(reach.len());
        let mut parts = Vec::new();

        for (position, root) in (0..).zip(receiver.into_iter().chain(parameters)) {
            let Some((root, lent)) = root else {
                inputs.push(InputBorrows::Owned);

                continue;
            };

            let kept = kept(root);

            inputs.push(InputBorrows::Lent {
                kept,
                stored: self.stores_lent(&reach, position, writes.as_ref())?,
            });

            let kept_entries = if kept {
                entries(kept_paths.as_deref(), root)
            } else {
                Vec::new()
            };

            let written_entries = entries(written_paths.as_deref(), root);

            // Only a mutable borrow that the call is lent can be kept as a shared one.
            let mutably_kept = |path: &[AccessPathStep]| {
                lent == BorrowKind::Shared
                    || kept_paths.as_deref().is_none_or(|paths| {
                        paths.iter().any(|entry| {
                            entry.root() == root
                                && entry.borrow() == Some(BorrowKind::Mutable)
                                && path.starts_with(entry.steps())
                        })
                    })
            };

            let whole = |entry: &&[AccessPathStep]| entry.is_empty();

            if kept_entries.iter().all(|entry| whole(entry) && mutably_kept(entry)) && written_entries.iter().all(whole)
            {
                continue;
            }

            let covered = |entries: &[&[AccessPathStep]], path: &[AccessPathStep]| {
                entries.iter().any(|entry| path.starts_with(entry))
            };

            for path in kept_entries.iter().chain(&written_entries) {
                if !parts
                    .iter()
                    .any(|part: &InputPart<Arc<[_]>>| part.position == position && *part.path == **path)
                {
                    let kept = covered(&kept_entries, path);

                    parts.push(InputPart {
                        position,
                        path: (*path).into(),
                        kept,
                        shared: kept && !mutably_kept(path),
                        written: covered(&written_entries, path),
                    });
                }
            }
        }

        Ok(DeclaredInputs {
            inputs: inputs.into(),
            stored,
            completes_later,
            lists_borrows: contract.value().borrows().is_some() || signature.value().borrows().is_some(),
            parts: parts.into(),
            writes,
            isolated: contract
                .value()
                .isolated()
                .iter()
                .chain(signature.value().isolated())
                .filter_map(|isolation| {
                    let storage = input_position(isolation.storage().root(), first)?;

                    Some((storage, input_position(isolation.from().root(), first)))
                })
                .collect(),
        })
    }

    /// Returns the entries of a `borrows(...)` clause of a declaration that name a lent input or a part of it. The others
    /// go through a shared borrow stored in the input and name that borrow instead. The positions of those inputs come
    /// second.
    pub(super) fn entries_of_inputs(
        &self,
        declaration: &CallableSignatureTemplate,
        paths: Vec<AccessPath>,
        cancellation: &CancellationToken,
    ) -> Result<(Vec<AccessPath>, Vec<u32>), FactQueryError> {
        let reach = self.input_reach(declaration, cancellation)?;
        let first = u32::from(declaration.receiver().is_some());
        let mut entries = Vec::with_capacity(paths.len());
        let mut names_stored = Vec::new();

        for path in paths {
            let position = input_position(path.root(), first);

            let target = position.and_then(|position| reach[usize::try_from(position).expect("a position fits")].lent);

            let through = match (position, target) {
                (Some(position), Some((_, target))) => self
                    .goes_through_stored_borrow(target, path.steps(), cancellation)?
                    .then_some(position),
                _ => None,
            };

            match through {
                Some(position) => names_stored.push(position),
                None => entries.push(path),
            }
        }

        Ok((entries, names_stored))
    }

    /// Returns the write set that a clause of a callable states.
    pub(in crate::compilation::lowering) fn declared_write_set(
        &self,
        callable: CallableSymbolId,
        cancellation: &CancellationToken,
    ) -> Result<Option<WriteSet>, FactQueryError> {
        let (signature, contract) = self.signature_and_contract(callable, cancellation)?;

        let first = u32::from(signature.value().receiver().is_some());
        let written_paths = named_paths(contract.value().writes(), signature.value().writes());

        Ok(declared_writes(written_paths.as_deref(), first))
    }

    /// Returns the types that calls with a declared write set get, with whether they lead to raw memory.
    pub(in crate::compilation::lowering) fn written_pointers(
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
    pub(in crate::compilation::lowering) fn signature_and_contract(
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

/// Returns the position of the input that a clause entry starts from, where the position of the first parameter is
/// `first`.
pub(super) fn input_position(root: AccessPathRoot, first: u32) -> Option<u32> {
    match root {
        AccessPathRoot::Receiver => Some(0),
        AccessPathRoot::Parameter(position) => Some(first + position.raw()),
        AccessPathRoot::External => None,
    }
}

/// Returns the steps of the parts of an input that a kind of clause names. A missing clause names the whole input.
pub(super) fn entries(paths: Option<&[AccessPath]>, root: AccessPathRoot) -> Vec<&[AccessPathStep]> {
    match paths {
        Some(paths) => paths.iter().filter(|path| path.root() == root).map(AccessPath::steps).collect(),
        None => vec![&[]],
    }
}

/// Returns the storage that a kind of clause of a callable names.
///
/// The clause of a fulfillment can only narrow what the trait says, so only its entries within what the trait names
/// are left.
pub(super) fn named_paths(contract: Option<&[AccessPath]>, own: Option<&[AccessPath]>) -> Option<Vec<AccessPath>> {
    let named = own.or(contract)?;
    let allowed = |path: &&AccessPath| contract.is_none_or(|contract| contract.iter().any(|entry| entry.covers(path)));

    Some(named.iter().filter(allowed).cloned().collect())
}

/// Returns the write set that the `writes(...)` clauses of a callable name, where the position of its first parameter is
/// `first`. An input counts when they name it or a part of it.
pub(super) fn declared_writes(named: Option<&[AccessPath]>, first: u32) -> Option<WriteSet> {
    let named = named?;

    let inputs = named.iter().filter_map(|path| input_position(path.root(), first));

    let external = named.iter().any(|path| path.root() == AccessPathRoot::External);

    Some(WriteSet::listed(inputs, external))
}
