use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::sync::Arc;

use bray_binder::SymbolQueryProvider;
use bray_checker::body::{DeclaredInputs, InputBorrows, InputPart, PlacedPart, WriteSet};
use bray_compiler_known::RepresentationRole;
use bray_declarations::SyntaxAnchor;
use bray_diagnostics::DiagnosticResult;
use bray_ir::{
    MirFieldReference, MirOperationId, MirOperationKind, MirProjection, MirProjectionKind, MirStorageKind, MirUnit,
};
use bray_symbols::{
    AccessPath, AccessPathRoot, AccessPathStep, AnySymbolId, BorrowKind, CallableSignatureQuery,
    CallableSignatureTemplate, CallableSymbolId, GenericArgument, ReceiverMode, SemanticValueStore,
    StructFieldTypeQuery, SymbolOrdinal, SymbolQueryRequest, TypeData, TypeId,
};

use super::super::Compilation;
use super::borrows::{TypeContents, declared_calls, declared_operation};
use crate::compilation::binder::{binding_query_error, guarded_access_paths};
use crate::compilation::foreign::compiler_known_representation;
use crate::compilation::implementation::fulfilled_callable;
use crate::fact::{CancellationToken, FactQueryError};

type DeclaredSignature = Arc<DiagnosticResult<CallableSignatureTemplate>>;

/// The parts of inputs that the declarations of a body's calls name, for each call whose declaration names any, and those
/// that the body's own declaration names.
type BodyParts = (Vec<(MirOperationId, Box<[PlacedPart]>)>, Box<[PlacedPart]>);

impl Compilation {
    /// Returns what the declaration of a body, and of each callable that it calls, says about the borrows it gets.
    pub(super) fn declared_callees(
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

    /// Returns the parts of inputs that the declarations of the callables that operations run name, for each such
    /// operation in order, and those that the body's declaration names. Each part comes as the projections behind the input's borrow, with
    /// their types in the body.
    pub(super) fn placed_parts(
        &self,
        mir: &MirUnit,
        own: Option<&DeclaredInputs>,
        callee: &dyn Fn(&MirOperationKind) -> Option<CallableSymbolId>,
        declared: &HashMap<CallableSymbolId, Arc<DeclaredInputs>>,
        cancellation: &CancellationToken,
    ) -> Result<BodyParts, FactQueryError> {
        let mut calls = Vec::new();

        for (id, operation) in mir.operations_with_ids() {
            let Some(parts) = callee(operation.kind()).map(|callee| &declared[&callee].parts) else {
                continue;
            };

            if !parts.is_empty() {
                let input = |position| {
                    let argument = operation
                        .kind()
                        .callable_input(position)
                        .expect("an operation that runs a callable gives every input");

                    mir.operand_type(argument).expect("an argument belongs to its body")
                };

                calls.push((id, self.part_projections(parts, input, cancellation)?));
            }
        }

        let body = match own {
            Some(own) => {
                let input = |position| {
                    mir.storages()
                        .iter()
                        .find(|storage| *storage.kind() == MirStorageKind::Parameter(position))
                        .expect("a body has a storage for every input")
                        .ty()
                };

                self.part_projections(&own.parts, input, cancellation)?
            }
            None => Box::default(),
        };

        Ok((calls, body))
    }

    /// Returns the projections of each part of an input with their types, where `input` gives the type of each input.
    ///
    /// The projections start behind the input's borrow, so a leading `.*` of a borrowed input adds none. A field step
    /// selects on the target of a borrow. A step through a box, and an index or a range, end the part at the storage
    /// that holds what they name: the projections have no form for the target of a box, and the steps don't say which
    /// elements they select.
    fn part_projections(
        &self,
        parts: &[InputPart<Arc<[AccessPathStep]>>],
        input: impl Fn(u32) -> TypeId,
        cancellation: &CancellationToken,
    ) -> Result<Box<[PlacedPart]>, FactQueryError> {
        let values = self.semantic_value_store()?;
        let context = self.binding_context(cancellation)?;
        let mut projected = Vec::with_capacity(parts.len());

        for part in parts {
            let input = input(part.position);

            let (mut ty, mut steps) = match *values.type_data(input) {
                TypeData::Borrow { target, .. } => {
                    (target, part.path.strip_prefix(&[AccessPathStep::Target]).unwrap_or(&part.path))
                }
                _ => (input, &*part.path),
            };

            let mut projections = Vec::with_capacity(steps.len());

            while let Some((step, rest)) = steps.split_first() {
                steps = rest;

                if !matches!(step, AccessPathStep::Target) {
                    while let TypeData::Borrow { target, .. } = *values.type_data(ty) {
                        projections.push(MirProjection::new(MirProjectionKind::Dereference, ty, target));
                        ty = target;
                    }
                }

                let raw_target = raw_pointer_target(self, values, ty);

                match (step, values.type_data(ty)) {
                    (_, TypeData::OwnedIndirection { .. }) => break,
                    (AccessPathStep::Field(field), TypeData::Named { substitution, .. }) => {
                        let template = context
                            .resolve_symbol_query(SymbolQueryRequest::<StructFieldTypeQuery>::new(*field))
                            .map_err(binding_query_error)?;

                        let field_ty = self.resolve_codegen_type(template.value(), *substitution, cancellation)?;
                        let kind = MirProjectionKind::Field(MirFieldReference::Struct(*field));

                        projections.push(MirProjection::new(kind, ty, field_ty));
                        ty = field_ty;
                    }
                    (AccessPathStep::TupleElement(index), TypeData::Tuple(elements)) => {
                        let element = elements[index.to_index().expect("a tuple element position fits")];

                        projections.push(MirProjection::new(MirProjectionKind::TupleField(index.raw()), ty, element));
                        ty = element;
                    }
                    (AccessPathStep::Target, TypeData::Borrow { target, .. }) => {
                        projections.push(MirProjection::new(MirProjectionKind::Dereference, ty, *target));
                        ty = *target;
                    }
                    (AccessPathStep::Target, _) if let Some(target) = raw_target => {
                        projections.push(MirProjection::new(MirProjectionKind::Dereference, ty, target));
                        ty = target;
                    }
                    (AccessPathStep::Element | AccessPathStep::Range, _) => {
                        if let Some(target) = raw_target {
                            projections.push(MirProjection::new(MirProjectionKind::Dereference, ty, target));
                        }

                        break;
                    }
                    (step, data) => panic!("a clause entry's step {step:?} applies to its value, not to {data:?}"),
                }
            }

            projected.push(InputPart {
                position: part.position,
                path: projections.into(),
                kept: part.kept,
                written: part.written,
            });
        }

        Ok(projected.into())
    }

    /// Returns what the declaration of a body says about the borrows it gets where the static guard of the `when(...)`
    /// group at `group` holds.
    pub(super) fn guarded_inputs(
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
    fn callable_inputs(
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

        // An entry through a shared borrow stored in an input names that borrow, which was already inside the input.
        let (kept_paths, names_stored) = match kept_paths {
            Some(paths) => {
                let named_by = if signature.value().borrows().is_some() {
                    signature.value()
                } else {
                    contract.value()
                };

                let (paths, names_stored) = self.entries_of_inputs(named_by, paths, cancellation)?;

                (Some(paths), names_stored)
            }
            None => (None, Vec::new()),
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

        // The clause of a fulfillment can only narrow what the trait says, also when the trait's result type says it.
        let kept = |root| match &kept_paths {
            Some(paths) => {
                paths.iter().any(|path| path.root() == root) && (contract.value().borrows().is_some() || has_place)
            }
            None => has_place,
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
        let writes = declared_writes(written_paths.as_deref(), first);

        // Callers rely on the declaration that the contract states, so its types say where a borrow can be stored.
        let reach = self.input_reach(contract.value(), cancellation)?;
        let mut inputs = Vec::with_capacity(reach.len());
        let mut parts = Vec::new();

        for (position, root) in (0..).zip(receiver.into_iter().chain(parameters)) {
            let Some(root) = root else {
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

            if kept_entries.iter().chain(&written_entries).all(|entry| entry.is_empty()) {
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
                    parts.push(InputPart {
                        position,
                        path: (*path).into(),
                        kept: covered(&kept_entries, path),
                        written: covered(&written_entries, path),
                    });
                }
            }
        }

        Ok(DeclaredInputs {
            inputs: inputs.into(),
            keeps_stored: keeps_stored.into(),
            completes_later,
            lists_borrows: contract.value().borrows().is_some() || signature.value().borrows().is_some(),
            parts: parts.into(),
            writes,
        })
    }

    /// Returns the entries of a `borrows(...)` clause of a declaration that name a lent input or a part of it. The others
    /// go through a shared borrow stored in the input and name that borrow instead. The positions of those inputs come
    /// second.
    fn entries_of_inputs(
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
            let position = match path.root() {
                AccessPathRoot::Receiver => Some(0),
                AccessPathRoot::Parameter(position) => Some(first + position.raw()),
                AccessPathRoot::External => None,
            };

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

    /// Returns for each input of a declaration whether the result can depend on the borrows stored directly in it. It can
    /// when the result type `has_place` for a borrow, and when the inputs reach a callable value whose result can contain
    /// a borrow. Otherwise it can depend only on the borrows within values of types that the declaration doesn't know, so
    /// it keeps those stored directly in an input that holds such a value outside its borrows. Raw memory counts as such
    /// a value.
    fn keeps_stored(
        &self,
        declaration: &CallableSignatureTemplate,
        has_place: bool,
        cancellation: &CancellationToken,
    ) -> Result<Vec<bool>, FactQueryError> {
        let reach = self.input_reach(declaration, cancellation)?;

        let types = reach
            .iter()
            .map(|input| match (input.lent, input.changes) {
                (Some((_, target)), _) => Some(target),
                (None, Changes::Behind(ty) | Changes::Whole(ty)) => Some(ty),
                (None, Changes::Nothing) => None,
            })
            .collect::<Vec<_>>();

        let mut callables = TypeContents::borrowing_callables();
        let mut reaches_callable = has_place;

        for ty in types.iter().flatten() {
            reaches_callable = reaches_callable || self.may_contain(*ty, &mut callables)?;
        }

        if reaches_callable {
            return Ok(vec![true; types.len()]);
        }

        let mut unknown = TypeContents::unknown_parts_or_pointers();

        types
            .iter()
            .map(|ty| match ty {
                Some(ty) => self.may_contain(*ty, &mut unknown),
                None => Ok(true),
            })
            .collect()
    }

    /// Returns whether the steps of a clause entry go through a shared borrow stored in an input, where `ty` is the type
    /// behind the borrow that the call lends. A step into a part goes through the borrows on the way to it.
    fn goes_through_stored_borrow(
        &self,
        mut ty: TypeId,
        steps: &[AccessPathStep],
        cancellation: &CancellationToken,
    ) -> Result<bool, FactQueryError> {
        let values = self.semantic_value_store()?;
        let context = self.binding_context(cancellation)?;

        for step in steps.strip_prefix(&[AccessPathStep::Target]).unwrap_or(steps) {
            if !matches!(step, AccessPathStep::Target) {
                while let TypeData::Borrow { kind, target } = *values.type_data(ty) {
                    if kind == BorrowKind::Shared {
                        return Ok(true);
                    }

                    ty = target;
                }
            }

            ty = match (step, values.type_data(ty)) {
                (AccessPathStep::Target, TypeData::Borrow { kind: BorrowKind::Shared, .. }) => return Ok(true),
                (
                    AccessPathStep::Target,
                    TypeData::Borrow { target, .. } | TypeData::OwnedIndirection { target, .. },
                ) => *target,
                (AccessPathStep::Field(field), TypeData::Named { substitution, .. }) => {
                    let template = context
                        .resolve_symbol_query(SymbolQueryRequest::<StructFieldTypeQuery>::new(*field))
                        .map_err(binding_query_error)?;

                    self.resolve_codegen_type(template.value(), *substitution, cancellation)?
                }
                (AccessPathStep::TupleElement(index), TypeData::Tuple(elements)) => {
                    elements[index.to_index().expect("a tuple element position fits")]
                }
                // Elements, ranges and raw memory end what the steps can follow.
                _ => return Ok(false),
            };
        }

        Ok(false)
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
                    lent: Some((*kind, self.self_subject(*target, cancellation)?)),
                    changes: Changes::Behind(ty),
                },
                (_, mode) => {
                    let subject = self.self_subject(ty, cancellation)?;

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
        let written_paths = named_paths(contract.value().writes(), signature.value().writes());

        Ok(declared_writes(written_paths.as_deref(), first))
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

/// Returns the type of the target of a raw pointer type, or nothing for any other type.
fn raw_pointer_target(compilation: &Compilation, values: &SemanticValueStore, ty: TypeId) -> Option<TypeId> {
    let TypeData::Named { definition, substitution } = *values.type_data(ty) else {
        return None;
    };

    if compiler_known_representation(compilation, definition) != Some(RepresentationRole::RawPointer) {
        return None;
    }

    match values.generic_substitution_data(substitution).bindings().first()?.argument() {
        GenericArgument::Type(target) => Some(target),
        GenericArgument::Constant(_) => None,
    }
}

/// Returns the steps of the parts of an input that a kind of clause names. A missing clause names the whole input.
fn entries(paths: Option<&[AccessPath]>, root: AccessPathRoot) -> Vec<&[AccessPathStep]> {
    match paths {
        Some(paths) => paths.iter().filter(|path| path.root() == root).map(AccessPath::steps).collect(),
        None => vec![&[]],
    }
}

/// Returns the storage that a kind of clause of a callable names.
///
/// The clause of a fulfillment can only narrow what the trait says, so only its entries within what the trait names
/// are left.
fn named_paths(contract: Option<&[AccessPath]>, own: Option<&[AccessPath]>) -> Option<Vec<AccessPath>> {
    let named = own.or(contract)?;
    let allowed = |path: &&AccessPath| contract.is_none_or(|contract| contract.iter().any(|entry| entry.covers(path)));

    Some(named.iter().filter(allowed).cloned().collect())
}

/// Returns the write set that the `writes(...)` clauses of a callable name, where the position of its first parameter is
/// `first`. An input counts when they name it or a part of it.
fn declared_writes(named: Option<&[AccessPath]>, first: u32) -> Option<WriteSet> {
    let named = named?;

    let inputs = named.iter().filter_map(|path| match path.root() {
        AccessPathRoot::Receiver => Some(0),
        AccessPathRoot::Parameter(position) => Some(first + position.raw()),
        AccessPathRoot::External => None,
    });

    let external = named.iter().any(|path| path.root() == AccessPathRoot::External);

    Some(WriteSet::listed(inputs, external))
}
