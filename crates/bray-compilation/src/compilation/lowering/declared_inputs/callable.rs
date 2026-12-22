use std::collections::hash_map::Entry;
use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use bray_binder::SymbolQueryProvider;
use bray_bound_tree::BoundUnitKey;
use bray_checker::body::{DeclaredInputs, InputBorrows, InputPart, RequiredIsolation, StoredBorrows, WriteSet};
use bray_diagnostics::DiagnosticResult;
use bray_ir::{MirOperationKind, MirUnit};
use bray_symbols::{
    AccessClauses, AccessPath, AccessPathRoot, AccessPathStep, AnySymbolId, BorrowKind, CallableSignatureQuery,
    CallableSignatureTemplate, CallableSymbolId, SymbolKind, SymbolOrdinal, SymbolQueryRequest, TypeData, TypeId,
};

use super::super::borrows::{TypeContents, called, declared_operation};
use super::stored::raw_pointer_target;
use crate::compilation::Compilation;
use crate::compilation::binder::{ClauseInputs, binding_query_error};
use crate::compilation::implementation::{FulfilledMember, fulfilled_callable};
use crate::fact::{CancellationToken, FactQueryError};

type DeclaredSignature = Arc<DiagnosticResult<CallableSignatureTemplate>>;

/// What a call of a body relies on.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(in crate::compilation::lowering) struct Callee {
    pub(in crate::compilation::lowering) source: CalleeSource,
    /// The clauses that the call itself has. They limit it more than the source does where the guards of some `when(...)`
    /// groups hold.
    pub(in crate::compilation::lowering) clauses: Option<AccessClauses>,
}

/// What states what a call can keep and change.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(in crate::compilation::lowering) enum CalleeSource {
    /// A declaration.
    Declared(CallableSymbolId),
    /// A lambda of the body.
    Lambda(BoundUnitKey),
    /// The clauses in the type of a callable value.
    Value(TypeId),
}

impl Callee {
    /// Returns a declaration that its own clauses alone limit.
    pub(in crate::compilation::lowering) const fn declared(callable: CallableSymbolId) -> Self {
        Self {
            source: CalleeSource::Declared(callable),
            clauses: None,
        }
    }
}

/// What the callables that a body calls say about the borrows they get.
pub(in crate::compilation::lowering) type CalleeInputs = HashMap<Callee, Arc<DeclaredInputs>>;

/// The parts of a declaration or a callable type that say what a call can keep and change.
pub(super) struct CallTerms<'terms> {
    pub(super) inputs: ClauseInputs,
    /// The type of the result, or none when it has an invalid constant.
    pub(super) result: Option<TypeId>,
    pub(super) clauses: &'terms AccessClauses,
    /// Whether the clauses are those of one call, with its generic arguments.
    pub(super) is_call: bool,
    /// Whether the value that the receiver borrows ends after the call. The result then keeps a borrow of it only when a
    /// clause says so.
    pub(super) ends_receiver: bool,
}

impl Compilation {
    /// Returns what the declaration of a body, and of each callable that it calls, says about the borrows it gets.
    pub(in crate::compilation::lowering) fn declared_callees(
        &self,
        mir: &MirUnit,
        own: Option<CallableSymbolId>,
        callee: &dyn Fn(&MirOperationKind) -> Option<Callee>,
        cancellation: &CancellationToken,
    ) -> Result<CalleeInputs, FactQueryError> {
        let mut places = TypeContents::places();
        let mut completions = TypeContents::completions();
        let mut declared = HashMap::new();

        // A call that a static guard lets follow a trait refinement still selects the member that it calls.
        let callees = mir
            .operations()
            .iter()
            .flat_map(|operation| {
                [
                    declared_operation(operation.kind()).map(Callee::declared),
                    callee(operation.kind()),
                ]
            })
            .flatten();

        for callee in own.into_iter().map(Callee::declared).chain(callees) {
            if let Entry::Vacant(entry) = declared.entry(callee) {
                let limit = entry.key().clauses.as_ref();

                let inputs = match &entry.key().source {
                    CalleeSource::Declared(callable) => {
                        self.callable_inputs(*callable, limit, &mut places, &mut completions, cancellation)?
                    }
                    CalleeSource::Lambda(key) => {
                        self.lambda_inputs(key, limit, &mut places, &mut completions, cancellation)?
                    }
                    CalleeSource::Value(ty) => self.value_inputs(*ty, limit, cancellation)?,
                };

                entry.insert(Arc::new(inputs));
            }
        }

        Ok(declared)
    }

    /// Returns what the declaration of a body says about the borrows it gets where the guards of some `when(...)` groups
    /// hold, which limit it to `clauses`.
    pub(in crate::compilation::lowering) fn guarded_inputs(
        &self,
        callable: CallableSymbolId,
        clauses: &AccessClauses,
        cancellation: &CancellationToken,
    ) -> Result<DeclaredInputs, FactQueryError> {
        self.callable_inputs(
            callable,
            Some(clauses),
            &mut TypeContents::places(),
            &mut TypeContents::completions(),
            cancellation,
        )
    }

    /// Returns what the declaration of a callable says about the borrows it gets, with the clauses of the `when(...)`
    /// groups that limit it when there are some.
    pub(super) fn callable_inputs(
        &self,
        callable: CallableSymbolId,
        limit: Option<&AccessClauses>,
        places: &mut TypeContents,
        completions: &mut TypeContents,
        cancellation: &CancellationToken,
    ) -> Result<DeclaredInputs, FactQueryError> {
        let (signature, contract) = self.signature_and_contract(callable, cancellation)?;

        // A type with an invalid constant is an error already, so nothing is ruled out here.
        let (inputs, result) = self.declared_types(callable, signature.value(), cancellation)?;

        let ends_receiver = callable.kind() == SymbolKind::Finalizer;

        let own = CallTerms {
            inputs,
            result,
            clauses: limit.unwrap_or(signature.value().clauses()),
            is_call: limit.is_some(),
            ends_receiver,
        };

        let stated_by = self.contract_callable(callable, cancellation)?;

        let (inputs, result) = self.declared_types(stated_by, contract.value(), cancellation)?;

        let contract = CallTerms {
            inputs,
            result,
            clauses: contract.value().clauses(),
            is_call: false,
            ends_receiver,
        };

        let stores_behind = self.stores_behind(stated_by, &contract.inputs, cancellation)?;

        Ok(DeclaredInputs {
            stores_behind,
            ..self.inputs_of_terms(&own, &contract, false, places, completions, cancellation)?
        })
    }

    /// Returns what a callable says about the borrows it gets, from its `own` terms and from those of the declaration
    /// that its callers rely on. A callable value `is_opaque`, because the declaration behind it can know the types that
    /// type parameters stand for.
    pub(super) fn inputs_of_terms(
        &self,
        own: &CallTerms<'_>,
        contract: &CallTerms<'_>,
        is_opaque: bool,
        places: &mut TypeContents,
        completions: &mut TypeContents,
        cancellation: &CancellationToken,
    ) -> Result<DeclaredInputs, FactQueryError> {
        let values = self.semantic_value_store()?;
        let own_reach = self.own_reach(&own.inputs, &contract.inputs, cancellation)?;

        let (has_place, completes_later) = match contract.result {
            Some(result) => (
                self.may_contain(result, places)?,
                self.may_contain(result, completions)? || is_opaque && !values.type_is_concrete(result),
            ),
            None => (true, true),
        };

        let kept_paths = named_paths(contract.clauses.borrows(), own.clauses.borrows(), own.is_call);
        let written_paths = named_paths(contract.clauses.writes(), own.clauses.writes(), own.is_call);

        let named_by = if own.clauses.borrows().is_some() {
            &own.inputs
        } else {
            &contract.inputs
        };

        let first = named_by.first_parameter();

        // Callers rely on the contract, so a clause that only a fulfillment has names no static for them.
        let statics = match contract.clauses.borrows() {
            Some(_) => static_entries(kept_paths.as_deref().unwrap_or_default()),
            None => Box::default(),
        };

        // With a clause, the result depends only on what its entries name. Every entry names what lies in an input, and
        // only an entry that borrows can keep the borrow that the call is lent. A borrow through a shared borrow stored in
        // an input names that stored borrow, which was already inside the input.
        let (kept_paths, names_stored, named_inputs, behind_pointers) = match kept_paths {
            Some(paths) => {
                let named_inputs = paths
                    .iter()
                    .filter_map(|path| input_position(*path.root(), first))
                    .collect::<Vec<_>>();

                let behind_pointers = self.behind_pointers(named_by, &paths, cancellation)?;

                let borrows = paths.into_iter().filter(|path| path.borrow().is_some()).collect();

                let (paths, names_stored) = self.entries_of_inputs(named_by, borrows, cancellation)?;

                (Some(paths), names_stored, Some(named_inputs), behind_pointers)
            }
            None => (None, Vec::new(), None, Vec::new()),
        };

        // A fulfillment keeps what the trait says, and its own types can only narrow it.
        let own_has_place = match own.result {
            Some(result) => self.may_contain(result, places)?,
            None => true,
        };

        // Raw memory can hold a value of any type.
        let mut unknown = TypeContents::unknown_parts_or_pointers();

        let mut keeps_stored = self.keeps_stored(&contract.inputs, has_place, &mut unknown, cancellation)?;
        let own_keeps_stored = self.keeps_stored(&own.inputs, own_has_place, &mut unknown, cancellation)?;

        // The types of the declaration that runs say what its result really leads to. What a raw pointer in an input was
        // made from isn't stored in the value that it points to.
        let hides_type = |result| is_opaque && !values.type_is_concrete(result);

        let (has_place_behind, leads_to_unknown) = match own.result {
            Some(result) => (
                self.may_contain(result, &mut TypeContents::places_behind())? || hides_type(result),
                self.may_contain(result, &mut TypeContents::unknown_parts_behind())?,
            ),
            None => (true, true),
        };

        let leads_to_stored = if has_place_behind || leads_to_unknown {
            self.keeps_stored(&own.inputs, has_place_behind, &mut TypeContents::unknown_parts(), cancellation)?
        } else {
            vec![false; keeps_stored.len()]
        };

        // A callee can put a borrow that it is lent into memory that it never frees, where the type of the memory has a
        // place for a borrow of that type.
        let leads_to_lent = match own.result {
            _ if !has_place_behind => None,
            Some(result) if !hides_type(result) => Some(
                own_reach
                    .iter()
                    .map(|input| match input.lent {
                        Some((kind, target)) => self.may_contain(result, &mut TypeContents::place_behind(kind, target)),
                        None => Ok(false),
                    })
                    .collect::<Result<_, _>>()?,
            ),
            _ => Some(vec![true; keeps_stored.len()].into()),
        };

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
                paths.iter().any(|path| *path.root() == root) && (contract.clauses.borrows().is_some() || has_place)
            }
            None => has_place && !(contract.ends_receiver && root == AccessPathRoot::Receiver),
        };

        let receiver = own.inputs.receiver().map(|_| AccessPathRoot::Receiver);
        let parameters = (0..).map(|position| AccessPathRoot::Parameter(SymbolOrdinal::new(position)));

        let writes = declared_writes(written_paths.as_deref(), first);

        // Callers rely on the declaration that the contract states, so its types say where a borrow can be stored.
        let reach = self.input_reach(&contract.inputs, cancellation)?;
        let mut inputs = Vec::with_capacity(reach.len());
        let mut parts = Vec::new();

        for ((position, root), own) in (0..).zip(receiver.into_iter().chain(parameters)).zip(&own_reach) {
            let Some((lent, _)) = own.lent else {
                inputs.push(InputBorrows::Owned);

                continue;
            };

            let kept = kept(root);

            inputs.push(InputBorrows::Lent {
                kept,
                stored: self.stores_lent(&reach, position, writes.as_ref(), is_opaque)?,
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
                            *entry.root() == root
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
            leads_to_lent,
            leads_to_stored: leads_to_stored.into(),
            stores_behind: vec![true; reach.len()].into(),
            completes_later,
            lists_borrows: contract.clauses.borrows().is_some() || own.clauses.borrows().is_some(),
            parts: parts.into(),
            statics,
            writes,
            required: required_isolations(contract.clauses, own.clauses, first),
            isolated: contract
                .clauses
                .isolated()
                .iter()
                .chain(own.clauses.isolated())
                .filter_map(|isolation| {
                    let storage = input_position(*isolation.storage().root(), first)?;

                    Some((storage, input_position(*isolation.from().root(), first)))
                })
                .collect(),
        })
    }

    /// Returns the entries of a `borrows(...)` clause of a declaration that name a lent input or a part of it. The others
    /// go through a shared borrow stored in the input and name that borrow instead. The positions of those inputs come
    /// second.
    pub(super) fn entries_of_inputs(
        &self,
        declaration: &ClauseInputs,
        paths: Vec<AccessPath>,
        cancellation: &CancellationToken,
    ) -> Result<(Vec<AccessPath>, Vec<u32>), FactQueryError> {
        let reach = self.input_reach(declaration, cancellation)?;
        let first = declaration.first_parameter();
        let mut entries = Vec::with_capacity(paths.len());
        let mut names_stored = Vec::new();

        for path in paths {
            let position = input_position(*path.root(), first);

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

        let written_paths =
            named_paths(contract.value().clauses().writes(), signature.value().clauses().writes(), false);

        Ok(declared_writes(written_paths.as_deref(), first))
    }

    /// Returns the types that calls with a declared write set or a required isolation get, with whether they lead to raw
    /// memory.
    pub(in crate::compilation::lowering) fn written_pointers(
        &self,
        mir: &MirUnit,
        callee: &dyn Fn(&MirOperationKind) -> Option<Callee>,
        declared: &CalleeInputs,
    ) -> Result<TypeContents, FactQueryError> {
        let mut pointers = TypeContents::raw_pointers();

        for operation in mir.operations() {
            let (Some(callee), Some(call)) = (callee(operation.kind()), called(operation.kind())) else {
                continue;
            };

            let inputs = &declared[&callee];

            if inputs.writes.is_some() || !inputs.required.is_empty() {
                for argument in call.arguments() {
                    let ty = mir.operand_type(argument.value()).expect("an argument belongs to its body");

                    self.may_contain(ty, &mut pointers)?;
                }
            }
        }

        Ok(pointers)
    }

    /// Returns the types of the storage that the calls in a body may have to show is isolated.
    pub(in crate::compilation::lowering) fn isolated_types(
        &self,
        mir: &MirUnit,
        callee: &dyn Fn(&MirOperationKind) -> Option<Callee>,
        declared: &CalleeInputs,
    ) -> Result<BTreeSet<TypeId>, FactQueryError> {
        let values = self.semantic_value_store()?;
        let mut types = BTreeSet::new();

        for operation in mir.operations() {
            let (Some(callee), Some(call)) = (callee(operation.kind()), called(operation.kind())) else {
                continue;
            };

            if declared[&callee].required.is_empty() {
                continue;
            }

            types.extend(call.arguments().iter().filter_map(|argument| {
                let ty = mir.operand_type(argument.value()).expect("an argument belongs to its body");

                match values.type_data(ty) {
                    TypeData::Borrow { target, .. } => Some(*target),
                    _ => raw_pointer_target(self, values, ty),
                }
            }));
        }

        Ok(types)
    }

    /// Returns the signature of a callable, and the one that states what its callers rely on. A fulfillment keeps what
    /// the trait says, whose clauses are written for the fulfillment.
    pub(in crate::compilation) fn signature_and_contract(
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

        let own = signature(callable)?;
        let contract = signature(self.contract_callable(callable, cancellation)?)?;

        // Only a generic static depends on the arguments of the trait.
        if !contract.value().clauses().names_generic_static() {
            return Ok((own, contract));
        }

        let Some(fulfilled) = FulfilledMember::of(&context, callable).map_err(binding_query_error)? else {
            return Ok((own, contract));
        };

        let clauses = fulfilled
            .apply(&context, contract.value().clauses())
            .map_err(binding_query_error)?;

        let clauses = self.normalized_clauses(&clauses, cancellation)?;

        let written = contract.value().clone().with_clauses(clauses);

        Ok((own, Arc::new(DiagnosticResult::new(written, contract.diagnostics().clone()))))
    }

    /// Returns the callable whose declaration states what the callers of a callable rely on: the trait's member for a
    /// fulfillment, and otherwise the callable itself.
    pub(super) fn contract_callable(
        &self,
        callable: CallableSymbolId,
        cancellation: &CancellationToken,
    ) -> Result<CallableSymbolId, FactQueryError> {
        let AnySymbolId::TraitCallableFulfillment(fulfillment) = callable.into_any() else {
            return Ok(callable);
        };

        let fulfilled = fulfilled_callable(&self.binding_context(cancellation)?, fulfillment)?;

        Ok(fulfilled.map_or(callable, Into::into))
    }
}

/// Returns the position of the input that a clause entry starts from, where the position of the first parameter is
/// `first`.
pub(super) fn input_position(root: AccessPathRoot, first: u32) -> Option<u32> {
    match root {
        AccessPathRoot::Receiver => Some(0),
        AccessPathRoot::Parameter(position) => Some(first + position.raw()),
        AccessPathRoot::External | AccessPathRoot::Static(..) => None,
    }
}

/// Returns the `isolated(...)` conditions that a call has to satisfy, for a declaration and the one that states what its
/// callers rely on. The position of the first parameter is `first`.
fn required_isolations(contract: &AccessClauses, own: &AccessClauses, first: u32) -> Box<[RequiredIsolation]> {
    contract
        .required()
        .iter()
        .chain(own.required())
        .filter_map(|isolation| {
            let steps = isolation.storage().steps();

            Some(RequiredIsolation {
                storage: input_position(*isolation.storage().root(), first)?,
                from: input_position(*isolation.from().root(), first),
                is_input: steps.is_empty(),
                in_target: matches!(steps.first(), Some(AccessPathStep::Target)),
                whole: steps.len() == 1 && isolation.from().steps().is_empty(),
            })
        })
        .collect()
}

/// Returns the steps of the parts of an input that a kind of clause names. A missing clause names the whole input.
pub(super) fn entries(paths: Option<&[AccessPath]>, root: AccessPathRoot) -> Vec<&[AccessPathStep]> {
    match paths {
        Some(paths) => paths
            .iter()
            .filter(|path| *path.root() == root)
            .map(AccessPath::steps)
            .collect(),
        None => vec![&[]],
    }
}

/// Returns the entries that name a static.
fn static_entries(entries: &[AccessPath]) -> Box<[AccessPath]> {
    entries
        .iter()
        .filter(|entry| matches!(entry.root(), AccessPathRoot::Static(..)))
        .cloned()
        .collect()
}

/// Returns the storage that a kind of clause of a callable names.
///
/// The clause of a fulfillment can only narrow what the trait says, so only its entries within what the trait names
/// are left. The clauses of one call have its generic arguments, and those of the trait don't. The check of the
/// fulfillment compares them, so every generic static that `is_call` clauses name counts.
pub(super) fn named_paths(
    contract: Option<&[AccessPath]>,
    own: Option<&[AccessPath]>,
    is_call: bool,
) -> Option<Vec<AccessPath>> {
    let named = own.or(contract)?;

    let allowed = |path: &&AccessPath| {
        is_call && matches!(path.root(), AccessPathRoot::Static(_, Some(_)))
            || contract.is_none_or(|contract| contract.iter().any(|entry| entry.covers(path)))
    };

    Some(named.iter().filter(allowed).cloned().collect())
}

/// Returns the write set that the `writes(...)` clauses of a callable name, where the position of its first parameter is
/// `first`. An input counts when they name it or a part of it.
pub(super) fn declared_writes(named: Option<&[AccessPath]>, first: u32) -> Option<WriteSet> {
    let named = named?;

    let inputs = named.iter().filter_map(|path| input_position(*path.root(), first));

    let external = named.iter().any(|path| *path.root() == AccessPathRoot::External);
    let statics = named.iter().filter(|path| matches!(path.root(), AccessPathRoot::Static(..)));

    Some(WriteSet::listed(inputs, external, statics.cloned()))
}
