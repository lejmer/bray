use std::collections::hash_map::Entry;
use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use bray_binder::SymbolQueryProvider;
use bray_bound_tree::BoundUnitKey;
use bray_checker::body::{DeclaredInputs, InputBorrows, WriteSet};
use bray_compiler_known::RepresentationRole;
use bray_diagnostics::DiagnosticResult;
use bray_ir::{
    MirAsyncOperation, MirCall, MirCallTarget, MirFrameInitializer, MirOperationKind, MirProjection, MirUnit,
};
use bray_symbols::{
    AccessPathRoot, AnySymbolId, BorrowKind, CallableAbi, CallableSignatureQuery, CallableSignatureTemplate,
    CallableSymbolId, DeclaredStorageShape, GenericArgument, NamedTypeSymbolId, ReceiverMode, SelfTypeContext,
    SemanticValueStore, SymbolOrdinal, SymbolQueryRequest, TypeData, TypeId,
};

use super::super::Compilation;
use super::super::substitution::open_named_type;
use super::elaboration::is_plain;
use crate::compilation::binder::binding_query_error;
use crate::compilation::implementation::fulfilled_callable;
use crate::compilation::overlap::type_parameter_may_be;
use crate::fact::{CancellationToken, FactQueryError};

type DeclaredSignature = Arc<DiagnosticResult<CallableSignatureTemplate>>;

/// What a type is searched for.
#[derive(Clone, Copy)]
enum Content {
    /// A borrow in a value of a body, where a type parameter stands for any type.
    Borrow,
    /// A place for a borrow that a callee makes. The callee knows nothing about the type that a type parameter stands
    /// for, so it can't put one there.
    LentBorrow,
    /// A future or a task, whose completion value is there only later.
    Completion,
    /// A mutable borrow of something that can contain a borrow, so code can store one there.
    StoredBorrow,
    /// A mutable borrow of something that has a place for a borrow whatever its type parameters stand for.
    StoredLentBorrow,
    /// A part whose type the body doesn't know.
    UnknownPart,
    /// A mutable borrow, so code that gets the value can change what the value leads to.
    MutableBorrow,
    /// Code from elsewhere that may make a value of a type that the body doesn't know, in the value or behind it.
    OutsideCode,
    /// A raw pointer, in the value or behind it. Other code can do anything with the memory that it leads to.
    RawPointer,
    /// A value of this struct, in the value or where code that gets the value can write. Any two instances of a generic
    /// struct count as the same one.
    Whole {
        ty: TypeId,
        /// Whether a value of a type that the body doesn't know can hold a borrow that the body makes.
        unknown_takes_borrows: bool,
    },
}

/// Which types can contain something. A type whose structure isn't known here, such as a trait view or an opaque
/// foreign type, can.
#[derive(Clone)]
pub(super) struct TypeContents {
    types: HashMap<TypeId, bool>,
    content: Content,
    /// Which types behind a mutable borrow can take in a borrow.
    targets: Option<Box<TypeContents>>,
}

impl TypeContents {
    /// Answers whether a value of a body can contain a borrow.
    pub(super) fn borrows() -> Self {
        Self::of(Content::Borrow)
    }

    /// Answers whether a type has a place for a borrow whatever its type parameters stand for.
    pub(super) fn places() -> Self {
        Self::of(Content::LentBorrow)
    }

    /// Answers whether a value leads to code that may know what a type parameter stands for.
    pub(super) fn outside_code() -> Self {
        Self::of(Content::OutsideCode)
    }

    /// Answers whether a value leads to raw memory.
    pub(super) fn raw_pointers() -> Self {
        Self::of(Content::RawPointer)
    }

    /// Answers whether code that gets a value can change what the value leads to.
    pub(super) fn mutable_borrows() -> Self {
        Self::of(Content::MutableBorrow)
    }

    /// Answers whether code that gets a value can store a borrow in what the value leads to.
    pub(super) fn stored_borrows() -> Self {
        Self {
            targets: Some(Box::new(Self::borrows())),
            ..Self::of(Content::StoredBorrow)
        }
    }

    /// Answers whether code that gets a value has a place to store a borrow in what the value leads to, whatever the
    /// type parameters in its type stand for.
    pub(super) fn stored_places() -> Self {
        Self {
            targets: Some(Box::new(Self::places())),
            ..Self::of(Content::StoredLentBorrow)
        }
    }

    /// Answers whether a part of a value has a type that the body doesn't know.
    pub(super) fn unknown_parts() -> Self {
        Self::of(Content::UnknownPart)
    }

    /// Answers whether code that gets a value can replace a struct of a type as a whole.
    pub(super) fn whole(ty: TypeId, unknown_takes_borrows: bool) -> Self {
        Self::of(Content::Whole { ty, unknown_takes_borrows })
    }

    fn of(content: Content) -> Self {
        Self { types: HashMap::new(), content, targets: None }
    }

    /// Returns whether both give the same answer for every type that both know.
    pub(super) fn agrees_with(&self, other: &Self) -> bool {
        self.types
            .iter()
            .all(|(ty, contains)| other.types.get(ty).is_none_or(|other| other == contains))
    }

    /// Returns the types with a positive answer, among those that were asked about before.
    pub(super) fn containing(&self) -> impl Iterator<Item = TypeId> {
        self.types.iter().filter(|(_, contains)| **contains).map(|(ty, _)| *ty)
    }

    /// Returns the answer for a type that was asked about before.
    pub(super) fn known(&self, ty: TypeId) -> bool {
        self.types[&ty]
    }
}

/// What the body check needs to know about the types in a body.
pub(super) struct BodyBorrowTypes {
    /// Which types can contain a borrow.
    pub(super) any: TypeContents,
    /// Which types can contain a borrow that the body itself can name.
    pub(super) named: TypeContents,
    /// Which types of inputs let code store a borrow in what they lead to.
    pub(super) stored: TypeContents,
    /// Which types let code that gets a value store a borrow that the body can name in what the value leads to.
    pub(super) stored_named: TypeContents,
    /// Whether a value of a type that the body doesn't know can take in a borrow that the body makes.
    pub(super) unknown_takes_borrows: bool,
}

impl Compilation {
    /// Finds out which types in a body can contain which borrows.
    pub(super) fn body_borrow_types(
        &self,
        mir: &MirUnit,
        key: &BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<BodyBorrowTypes, FactQueryError> {
        let values = self.semantic_value_store()?;
        let mut any = TypeContents::borrows();
        let mut named = TypeContents::places();
        let mut stored = TypeContents::stored_borrows();
        let mut stored_named = TypeContents::stored_places();

        for ty in mir
            .storages()
            .iter()
            .map(|storage| storage.ty())
            .chain(mir.values().iter().map(|value| value.ty()))
            .chain(accessed_types(mir))
        {
            self.may_contain(ty, &mut any)?;
            self.may_contain(ty, &mut named)?;
            self.may_contain(ty, &mut stored)?;
            self.may_contain(ty, &mut stored_named)?;

            if let TypeData::Borrow { target, .. } = values.type_data(ty) {
                self.may_contain(*target, &mut any)?;
                self.may_contain(*target, &mut named)?;
                self.may_contain(*target, &mut stored)?;
            }
        }

        // The two differ only for values of a type that the body doesn't know.
        let unknown_takes_borrows =
            !named.agrees_with(&any) && self.unknown_types_take_borrows(key, mir, cancellation)?;

        if unknown_takes_borrows {
            named = any.clone();
            stored_named = stored.clone();
        }

        Ok(BodyBorrowTypes {
            any,
            named,
            stored,
            stored_named,
            unknown_takes_borrows,
        })
    }

    /// Returns what the declaration of a body, and of each callable that it calls, says about the borrows it gets.
    pub(super) fn declared_callees(
        &self,
        mir: &MirUnit,
        own: Option<CallableSymbolId>,
        cancellation: &CancellationToken,
    ) -> Result<HashMap<CallableSymbolId, Arc<DeclaredInputs>>, FactQueryError> {
        let mut places = TypeContents::places();
        let mut completions = TypeContents::of(Content::Completion);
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
            ReceiverMode::Shared | ReceiverMode::Mutable => InputBorrows::Lent { kept: kept(AccessPathRoot::Receiver) },
            ReceiverMode::Consuming | ReceiverMode::ConsumingMutable => InputBorrows::Owned,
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
                    Some(TypeData::Borrow { .. }) => InputBorrows::Lent {
                        kept: kept(AccessPathRoot::Parameter(SymbolOrdinal::new(position))),
                    },
                    _ => InputBorrows::Owned,
                })
            })
            .collect::<Result<Vec<_>, FactQueryError>>()?;

        let first = u32::from(receiver.is_some());

        Ok(DeclaredInputs {
            inputs: receiver.into_iter().chain(parameters).collect(),
            completes_later,
            lists_borrows: contract.value().borrows().is_some() || signature.value().borrows().is_some(),
            writes: declared_writes(contract.value().writes(), signature.value().writes(), first),
        })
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
    fn signature_and_contract(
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

    /// Returns whether a call of the body returns a value of a type that the body doesn't know, which may hold a borrow
    /// that the call is lent.
    ///
    /// Only a `borrows(...)` clause can say that. The callee can put the borrow into a part whose type it doesn't know
    /// either, when it gets that part from code that knows the type.
    pub(super) fn calls_lend_to_unknown_types(
        &self,
        mir: &MirUnit,
        cancellation: &CancellationToken,
    ) -> Result<bool, FactQueryError> {
        let mut unknown = TypeContents::unknown_parts();

        for (call, callable) in declared_calls(mir) {
            if !self.may_contain(call.result().ty(), &mut unknown)? {
                continue;
            }

            let (signature, contract) = self.signature_and_contract(callable, cancellation)?;

            let keeps_lent = contract.value().borrows().is_some_and(|kept| {
                kept.iter()
                    .any(|entry| signature.value().borrows().is_none_or(|borrows| borrows.contains(entry)))
            });

            if !keeps_lent {
                continue;
            }

            let has_unknown = match self.resolve_declared_type(signature.value().result(), cancellation)? {
                Some(result) => self.may_contain(result, &mut unknown)?,
                None => true,
            };

            if has_unknown {
                return Ok(true);
            }
        }

        Ok(false)
    }

    /// Returns whether a value of a type can contain what `known` is about.
    pub(super) fn may_contain(&self, ty: TypeId, known: &mut TypeContents) -> Result<bool, FactQueryError> {
        self.may_contain_within(ty, &mut BTreeSet::new(), known)
    }

    fn may_contain_within(
        &self,
        ty: TypeId,
        visiting: &mut BTreeSet<NamedTypeSymbolId>,
        known: &mut TypeContents,
    ) -> Result<bool, FactQueryError> {
        if let Some(contains) = known.types.get(&ty) {
            return Ok(*contains);
        }

        let values = self.semantic_value_store()?;
        let available = self.available_compiler_known_symbols();

        if let Content::Whole { ty: whole, .. } = known.content
            && may_be_struct(values, ty, whole)
        {
            known.types.insert(ty, true);

            return Ok(true);
        }

        let contains = match values.type_data(ty) {
            TypeData::Borrow { kind, target } => match known.content {
                Content::Borrow | Content::LentBorrow => true,
                Content::MutableBorrow => *kind == BorrowKind::Mutable,
                // What lies behind a borrow is no part of the value.
                Content::Completion | Content::UnknownPart => false,
                Content::Whole { .. } => {
                    *kind == BorrowKind::Mutable && self.may_contain_within(*target, visiting, known)?
                }
                Content::OutsideCode | Content::RawPointer => self.may_contain_within(*target, visiting, known)?,
                Content::StoredBorrow | Content::StoredLentBorrow => {
                    let targets = known
                        .targets
                        .as_mut()
                        .expect("a search for mutable borrows looks at their targets");

                    *kind == BorrowKind::Mutable && self.may_contain(*target, targets)?
                }
            },
            TypeData::ExactInteger { .. } => false,
            TypeData::Callable(callable) => {
                let makes_unknown = |ty: TypeId| !values.type_is_concrete(ty);

                // What a callable captured isn't part of its type. One with a foreign ABI is only the address of code.
                callable.abi() == CallableAbi::Bray
                    && matches!(known.content, Content::RawPointer | Content::Whole { .. })
                    || matches!(known.content, Content::OutsideCode)
                        && (makes_unknown(callable.result())
                            || callable.parameters().iter().any(|parameter| {
                                matches!(
                                    values.type_data(parameter.ty()),
                                    TypeData::Borrow { kind: BorrowKind::Mutable, target } if makes_unknown(*target)
                                )
                            }))
            }
            TypeData::Tuple(elements) => {
                let mut contains = false;

                for element in elements.iter() {
                    contains |= self.may_contain_within(*element, visiting, known)?;
                }

                contains
            }
            TypeData::Array { element, .. }
            | TypeData::FlexibleArray(element)
            | TypeData::Slice(element)
            | TypeData::Nullable(element) => self.may_contain_within(*element, visiting, known)?,
            TypeData::OwnedIndirection { target, .. } => self.may_contain_within(*target, visiting, known)?,
            TypeData::Named { definition, substitution } => match available.type_representation(values, ty) {
                Some(role @ RepresentationRole::RawPointer) if matches!(known.content, Content::Whole { .. }) => {
                    let target = available
                        .unary_representation_argument(values, role, ty)
                        .expect("a raw pointer keeps the type that it points to");

                    // Memory is also addressed by its bytes, whatever it holds.
                    available.type_representation(values, target) == Some(RepresentationRole::ScalarU8)
                        || self.may_contain_within(target, visiting, known)?
                }
                Some(
                    RepresentationRole::RawPointer
                    | RepresentationRole::FunctionPointer
                    | RepresentationRole::DevicePointer,
                ) => matches!(known.content, Content::RawPointer),
                Some(role) if is_plain(role) => false,
                Some(role @ (RepresentationRole::Atomic | RepresentationRole::Uninit)) => {
                    let element = available
                        .unary_representation_argument(values, role, ty)
                        .expect("protected storage keeps its payload type");

                    self.may_contain_within(element, visiting, known)?
                }
                Some(role @ (RepresentationRole::Future | RepresentationRole::Task)) => match known.content {
                    Content::OutsideCode | Content::UnknownPart => {
                        let completion = available
                            .unary_representation_argument(values, role, ty)
                            .expect("a future keeps the type of its completion value");

                        self.may_contain_within(completion, visiting, known)?
                    }
                    _ => true,
                },
                _ => self.fields_may_contain(*definition, *substitution, visiting, known)?,
            },
            TypeData::ContextualSelf(SelfTypeContext::NamedType(definition)) => {
                let context = self.binding_context(&self.state.cancellation)?;
                let subject = open_named_type(&context, *definition)?;

                self.may_contain_within(subject, visiting, known)?
            }
            TypeData::TypeParameter(_)
            | TypeData::ContextualSelf(SelfTypeContext::Trait(_))
            | TypeData::TypeValuedMemberProjection { .. } => match known.content {
                Content::Borrow
                | Content::MutableBorrow
                | Content::StoredBorrow
                | Content::RawPointer
                | Content::UnknownPart => true,
                Content::LentBorrow | Content::StoredLentBorrow | Content::Completion | Content::OutsideCode => false,
                Content::Whole { unknown_takes_borrows, .. } => unknown_takes_borrows,
            },
            TypeData::Error
            | TypeData::ContextualSelf(SelfTypeContext::Implementation(_))
            | TypeData::Generator(_)
            | TypeData::TraitView(_) => true,
        };

        // A type that is still being visited counted as containing nothing, so only the outermost answer is final.
        if contains || visiting.is_empty() {
            known.types.insert(ty, contains);
        }

        Ok(contains)
    }

    /// Returns whether some field of a named type can contain it. A type reached again through its own fields has the same
    /// fields, so only its generic arguments can add something.
    fn fields_may_contain(
        &self,
        definition: NamedTypeSymbolId,
        substitution: bray_symbols::GenericSubstitutionId,
        visiting: &mut BTreeSet<NamedTypeSymbolId>,
        known: &mut TypeContents,
    ) -> Result<bool, FactQueryError> {
        if !visiting.insert(definition) {
            let substitution = self.semantic_value_store()?.generic_substitution_data(substitution);

            for binding in substitution.bindings() {
                if let GenericArgument::Type(argument) = binding.argument()
                    && self.may_contain_within(argument, visiting, known)?
                {
                    return Ok(true);
                }
            }

            return Ok(false);
        }

        let cancellation = &self.state.cancellation;

        if let Some(element) = self.raw_buffer_element(definition, substitution, cancellation)? {
            let contains = self.may_contain_within(element, visiting, known)?;

            // A buffer owns the memory that its pointer leads to, so nothing else is there.
            if contains || matches!(known.content, Content::Whole { .. }) {
                visiting.remove(&definition);

                return Ok(contains);
            }
        }

        let representation = self.declared_type_representation_with_cancellation(definition, cancellation)?;
        let declared = representation.value();

        if declared.is_recovered() || declared.is_incomplete() || declared.opaque_size().is_some() {
            visiting.remove(&definition);

            return Ok(true);
        }

        let templates: Vec<_> = match declared.storage() {
            DeclaredStorageShape::Structure(members) => members.iter().map(|member| member.ty()).collect(),
            DeclaredStorageShape::Union(variants) => variants
                .iter()
                .flat_map(|variant| variant.members().iter().map(|member| member.ty()))
                .collect(),
        };

        let mut contains = false;

        for template in templates {
            let field = self.resolve_codegen_type(template, substitution, cancellation)?;

            if self.may_contain_within(field, visiting, known)? {
                contains = true;

                break;
            }
        }

        visiting.remove(&definition);

        Ok(contains)
    }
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

/// Whether a type may be the same struct as `whole`, with any generic arguments.
fn may_be_struct(values: &SemanticValueStore, ty: TypeId, whole: TypeId) -> bool {
    match values.type_data(ty) {
        TypeData::Named { definition, .. } => {
            matches!(values.type_data(whole), TypeData::Named { definition: whole, .. } if whole == definition)
        }
        TypeData::TypeParameter(parameter) => type_parameter_may_be(values, *parameter, whole),
        TypeData::ContextualSelf(SelfTypeContext::Trait(_)) | TypeData::TypeValuedMemberProjection { .. } => true,
        _ => false,
    }
}

/// Returns the calls of a body whose target has a declaration, with that declaration.
fn declared_calls(mir: &MirUnit) -> impl Iterator<Item = (&MirCall, CallableSymbolId)> {
    mir.operations().iter().filter_map(|operation| match operation.kind() {
        MirOperationKind::Call(call)
        | MirOperationKind::Async(MirAsyncOperation::CreateFrame {
            initializer: MirFrameInitializer::Callable(call),
            ..
        }) => Some((call, declared_callee(call)?)),
        _ => None,
    })
}

/// Returns the declaration that a call relies on, when its target has one.
pub(super) fn declared_callee(call: &MirCall) -> Option<CallableSymbolId> {
    match call.target() {
        MirCallTarget::Direct(reference) => Some(reference.instance().definition().callable_symbol()),
        _ => None,
    }
}

/// Returns the types of the parts that a body reaches inside its storage, and of the constants in its operations.
fn accessed_types(mir: &MirUnit) -> BTreeSet<TypeId> {
    let mut types = BTreeSet::new();

    for operation in mir.operations() {
        operation
            .kind()
            .for_each_operand(|operand| types.extend(operand.explicit_type()));
    }

    let mut visit = |_, projections: &[MirProjection], _| {
        types.extend(projections.last().map(MirProjection::result_type));
    };

    for operation in mir.operations() {
        operation.kind().for_each_place_effect(&mut visit);
    }

    for block in mir.blocks() {
        block.terminator().kind().for_each_place_effect(&mut visit);

        block
            .terminator()
            .kind()
            .for_each_successor_edge(|successor| successor.for_each_place_effect(&mut visit));
    }

    types
}
