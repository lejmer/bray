use std::collections::hash_map::Entry;
use std::collections::{BTreeSet, HashMap};

use bray_bound_tree::BoundUnitKey;
use bray_compiler_known::RepresentationRole;
use bray_ir::{
    MirAsyncOperation, MirCall, MirCallTarget, MirFrameInitializer, MirOperationKind, MirProjection, MirUnit,
};
use bray_symbols::{
    BorrowKind, CallableAbi, CallableSymbolId, DeclaredStorageShape, GenericArgument, NamedTypeSymbolId,
    SelfTypeContext, SemanticValueStore, TypeData, TypeId,
};

use super::super::Compilation;
use super::super::memory_fields::MemoryField;
use super::super::substitution::open_named_type;
use super::declared_inputs::raw_pointer_target;
use super::elaboration::is_plain;
use crate::compilation::overlap::type_parameter_may_be;
use crate::fact::{CancellationToken, FactQueryError};

/// What a type is searched for.
#[derive(Clone, Copy)]
enum Content {
    /// A borrow in a value of a body, where a type parameter stands for any type. A raw pointer counts, because it can
    /// address what a call was lent.
    Borrow,
    /// A borrow in a value of a body, where a type parameter stands for any type, without raw pointers. A call can't
    /// change a raw pointer that it gets, and trusted claims follow the memory that it addresses.
    Reference,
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
    /// A part whose type the body doesn't know, or a raw pointer in the value.
    UnknownPartOrPointer,
    /// A mutable borrow, so code that gets the value can change what the value leads to.
    MutableBorrow,
    /// Code from elsewhere that may make a value of a type that the body doesn't know, in the value or behind it.
    OutsideCode,
    /// A callable whose result can contain a borrow, in the value or behind it.
    BorrowingCallable,
    /// A raw pointer, in the value or behind it. Other code can do anything with the memory that it leads to.
    RawPointer,
    /// A place for a borrow of this kind and target, in the value or behind a mutable borrow in it. A shared borrow is
    /// also a place for a mutable one.
    Place {
        kind: BorrowKind,
        target: TypeId,
    },
    /// A mutable borrow that leads to a place that `targets` looks for, so code that gets the value can store a borrow
    /// there.
    ChangeablePlace,
    /// Guarded storage whose content has what `targets` looks for, in the value or behind any borrow in it. Code that
    /// gets the value can change the content even behind a shared borrow.
    Guarded,
    /// Atomic or guarded storage, in the value or behind any borrow in it. Code that gets only a shared borrow of the
    /// value can still change it.
    SharedChange,
    /// A value of this struct, in the value or where code that gets the value can write. Any two instances of a generic
    /// struct count as the same one.
    Whole {
        ty: TypeId,
        /// Whether a value of a type that the body doesn't know can hold a borrow that the body makes.
        unknown_takes_borrows: bool,
    },
    /// A value of this type as a part of the value. What lies behind a borrow is no part of it.
    Part(TypeId),
}

/// Which types can contain something. A type whose structure isn't known here, such as a trait view or an opaque
/// foreign type, can.
#[derive(Clone)]
pub(super) struct TypeContents {
    types: HashMap<TypeId, bool>,
    content: Content,
    /// Which types behind a mutable borrow can take in a borrow, or in guarded storage when looking for that.
    targets: Option<Box<TypeContents>>,
    /// Which types behind any borrow have guarded storage that can take in a borrow.
    guarded: Option<Box<TypeContents>>,
}

impl TypeContents {
    /// Answers whether a value of a body can contain a borrow.
    pub(super) fn borrows() -> Self {
        Self::of(Content::Borrow)
    }

    /// Answers whether a value of a body can contain a borrow that isn't a raw pointer.
    pub(super) fn references() -> Self {
        Self::of(Content::Reference)
    }

    /// Answers whether a type has a place for a borrow whatever its type parameters stand for.
    pub(super) fn places() -> Self {
        Self::of(Content::LentBorrow)
    }

    /// Answers whether a value can contain a future or a task, whose completion value is there only later.
    pub(super) fn completions() -> Self {
        Self::of(Content::Completion)
    }

    /// Answers whether a value leads to code that may know what a type parameter stands for.
    pub(super) fn outside_code() -> Self {
        Self::of(Content::OutsideCode)
    }

    /// Answers whether a value leads to a callable whose result can contain a borrow.
    pub(super) fn borrowing_callables() -> Self {
        Self::of(Content::BorrowingCallable)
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
        Self::changing(Content::StoredBorrow, Self::borrows())
    }

    /// Answers whether code that gets a value has a place to store a borrow in what the value leads to, whatever the
    /// type parameters in its type stand for.
    pub(super) fn stored_places() -> Self {
        Self::changing(Content::StoredLentBorrow, Self::places())
    }

    /// Answers whether a value has a place for a borrow of a kind and target type, in it or behind its mutable borrows.
    pub(super) fn place(kind: BorrowKind, target: TypeId) -> Self {
        Self::of(Content::Place { kind, target })
    }

    /// Answers whether code that gets a value can store a borrow of a kind and target type behind a mutable borrow in it.
    pub(super) fn changeable_place(kind: BorrowKind, target: TypeId) -> Self {
        Self::changing(Content::ChangeablePlace, Self::place(kind, target))
    }

    /// Answers whether code that gets only a shared borrow of a value can change it.
    pub(super) fn shared_changes() -> Self {
        Self::of(Content::SharedChange)
    }

    /// Answers whether a value has guarded storage that can take in a borrow, in it or behind any borrow in it.
    pub(super) fn guarded_borrows() -> Self {
        Self::guarded(Self::borrows())
    }

    /// A search for what code can change behind the borrows in a value: through a mutable borrow, or in guarded storage
    /// behind any borrow.
    fn changing(content: Content, targets: Self) -> Self {
        Self {
            targets: Some(Box::new(targets.clone())),
            guarded: Some(Box::new(Self::guarded(targets))),
            ..Self::of(content)
        }
    }

    fn guarded(targets: Self) -> Self {
        Self {
            targets: Some(Box::new(targets)),
            ..Self::of(Content::Guarded)
        }
    }

    /// Answers whether a part of a value has a type that the body doesn't know.
    pub(super) fn unknown_parts() -> Self {
        Self::of(Content::UnknownPart)
    }

    /// Answers whether a part of a value has a type that the body doesn't know, or is a raw pointer.
    pub(super) fn unknown_parts_or_pointers() -> Self {
        Self::of(Content::UnknownPartOrPointer)
    }

    /// Answers whether code that gets a value can replace a struct of a type as a whole.
    pub(super) fn whole(ty: TypeId, unknown_takes_borrows: bool) -> Self {
        Self::of(Content::Whole { ty, unknown_takes_borrows })
    }

    /// Answers whether a value can hold a value of a type as a part of it.
    pub(super) fn part(ty: TypeId) -> Self {
        Self::of(Content::Part(ty))
    }

    fn of(content: Content) -> Self {
        Self {
            types: HashMap::new(),
            content,
            targets: None,
            guarded: None,
        }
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
    /// Which types can contain a borrow that isn't a raw pointer.
    pub(super) references: TypeContents,
    /// Which types can contain a borrow that the body itself can name.
    pub(super) named: TypeContents,
    /// Which types of inputs let code store a borrow in what they lead to.
    pub(super) stored: TypeContents,
    /// Which types let code that gets a value store a borrow that the body can name in what the value leads to.
    pub(super) stored_named: TypeContents,
    /// Which types have guarded storage that can take in a borrow, in them or behind a borrow in them.
    pub(super) guarded: TypeContents,
    /// Which types code can change behind a shared borrow.
    pub(super) shared: TypeContents,
    /// Whether a value of a type that the body doesn't know can take in a borrow that the body makes.
    pub(super) unknown_takes_borrows: bool,
}

impl Compilation {
    /// Finds out which types in a body, and in the parts of inputs that results keep, can contain which borrows.
    pub(super) fn body_borrow_types(
        &self,
        mir: &MirUnit,
        parts: impl Iterator<Item = TypeId>,
        key: &BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<BodyBorrowTypes, FactQueryError> {
        let values = self.semantic_value_store()?;
        let mut any = TypeContents::borrows();
        let mut references = TypeContents::references();
        let mut named = TypeContents::places();
        let mut stored = TypeContents::stored_borrows();
        let mut stored_named = TypeContents::stored_places();
        let mut guarded = TypeContents::guarded_borrows();
        let mut shared = TypeContents::shared_changes();

        for ty in mir
            .storages()
            .iter()
            .map(|storage| storage.ty())
            .chain(mir.values().iter().map(|value| value.ty()))
            .chain(accessed_types(mir))
            .chain(parts)
        {
            self.may_contain(ty, &mut any)?;
            self.may_contain(ty, &mut references)?;
            self.may_contain(ty, &mut named)?;
            self.may_contain(ty, &mut stored)?;
            self.may_contain(ty, &mut stored_named)?;
            self.may_contain(ty, &mut guarded)?;
            self.may_contain(ty, &mut shared)?;

            if let TypeData::Borrow { target, .. } = values.type_data(ty) {
                self.may_contain(*target, &mut any)?;
                self.may_contain(*target, &mut references)?;
                self.may_contain(*target, &mut named)?;
                self.may_contain(*target, &mut stored)?;
                self.may_contain(*target, &mut guarded)?;
                self.may_contain(*target, &mut shared)?;
            }

            if let Some(target) = raw_pointer_target(self, values, ty) {
                self.may_contain(target, &mut any)?;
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
            references,
            named,
            stored,
            stored_named,
            guarded,
            shared,
            unknown_takes_borrows,
        })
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

            // Only an entry that borrows keeps the borrow that the call is lent.
            let keeps_lent = contract.value().clauses().borrows().is_some_and(|kept| {
                kept.iter().filter(|entry| entry.borrow().is_some()).any(|entry| {
                    signature
                        .value()
                        .clauses()
                        .borrows()
                        .is_none_or(|borrows| borrows.iter().any(|own| entry.covers(own)))
                })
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

    /// Returns, for each argument that a default value of a body borrows and the type that the default's result borrows,
    /// whether a value of the argument's type can hold a value of the result's type as a part.
    pub(super) fn default_borrowed_parts(
        &self,
        mir: &MirUnit,
    ) -> Result<HashMap<(TypeId, TypeId), bool>, FactQueryError> {
        let values = self.semantic_value_store()?;

        let target = |ty| match values.type_data(ty) {
            TypeData::Borrow { target, .. } => Some(*target),
            _ => None,
        };

        let mut parts = HashMap::new();

        for operation in mir.operations() {
            let MirOperationKind::Call(call) = operation.kind() else {
                continue;
            };

            let (MirCallTarget::DefaultValue { .. }, Some(result)) = (call.target(), target(call.result().ty())) else {
                continue;
            };

            for argument in call.arguments() {
                let Some(whole) = mir.operand_type(argument.value()).and_then(target) else {
                    continue;
                };

                if let Entry::Vacant(entry) = parts.entry((whole, result)) {
                    entry.insert(self.may_contain(whole, &mut TypeContents::part(result))?);
                }
            }
        }

        Ok(parts)
    }

    /// Returns whether a value of a type can contain a borrow or a raw pointer.
    pub(in crate::compilation) fn may_contain_borrow(&self, ty: TypeId) -> Result<bool, FactQueryError> {
        self.may_contain(ty, &mut TypeContents::borrows())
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

        let is_whole = match known.content {
            Content::Whole { ty: whole, .. } => may_be_struct(values, ty, whole),
            Content::Part(part) => ty == part,
            _ => false,
        };

        if is_whole {
            known.types.insert(ty, true);

            return Ok(true);
        }

        let contains = match values.type_data(ty) {
            TypeData::Borrow { kind, target } => match known.content {
                Content::Place { kind: lent, target: reached } => {
                    *target == reached && (*kind == lent || *kind == BorrowKind::Shared)
                        || *kind == BorrowKind::Mutable && self.may_contain_within(*target, visiting, known)?
                }
                Content::Borrow | Content::Reference | Content::LentBorrow => true,
                Content::MutableBorrow => *kind == BorrowKind::Mutable,
                // What lies behind a borrow is no part of the value.
                Content::Completion | Content::UnknownPart | Content::UnknownPartOrPointer | Content::Part(_) => false,
                Content::Whole { .. } => {
                    *kind == BorrowKind::Mutable && self.may_contain_within(*target, visiting, known)?
                }
                Content::OutsideCode | Content::BorrowingCallable | Content::RawPointer => {
                    self.may_contain_within(*target, visiting, known)?
                }
                Content::StoredBorrow | Content::StoredLentBorrow | Content::ChangeablePlace => {
                    let targets = known
                        .targets
                        .as_mut()
                        .expect("a search for mutable borrows looks at their targets");

                    let through_mutable = *kind == BorrowKind::Mutable && self.may_contain(*target, targets)?;

                    let guarded = known
                        .guarded
                        .as_mut()
                        .expect("a search for what code can change looks into guarded storage");

                    through_mutable || self.may_contain(*target, guarded)?
                }
                // Guarded and atomic storage behind a borrow of either kind can change.
                Content::Guarded | Content::SharedChange => self.may_contain_within(*target, visiting, known)?,
            },
            TypeData::ExactInteger { .. } => false,
            TypeData::Callable(callable) => {
                let makes_unknown = |ty: TypeId| !values.type_is_concrete(ty);

                // What a callable captured isn't part of its type. One with a foreign ABI is only the address of code.
                callable.abi() == CallableAbi::Bray
                    && matches!(known.content, Content::RawPointer | Content::Whole { .. })
                    || matches!(known.content, Content::BorrowingCallable)
                        && self.may_contain(callable.result(), &mut TypeContents::borrows())?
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
            TypeData::Named { definition, substitution }
                if matches!(known.content, Content::SharedChange)
                    && matches!(self.memory_field(*definition, *substitution)?, Some((MemoryField::Guarded, _))) =>
            {
                true
            }
            TypeData::Named { definition, substitution }
                if matches!(known.content, Content::Guarded)
                    && let Some((MemoryField::Guarded, content)) = self.memory_field(*definition, *substitution)? =>
            {
                let targets = known
                    .targets
                    .as_mut()
                    .expect("a search for guarded storage looks at its content");

                self.may_contain(content, targets)?
            }
            TypeData::Named { definition, substitution } => match available.type_representation(values, ty) {
                Some(role @ RepresentationRole::RawPointer) if matches!(known.content, Content::Whole { .. }) => {
                    let target = available
                        .unary_representation_argument(values, role, ty)
                        .expect("a raw pointer keeps the type that it points to");

                    // Memory is also addressed by its bytes, whatever it holds.
                    available.type_representation(values, target) == Some(RepresentationRole::ScalarU8)
                        || self.may_contain_within(target, visiting, known)?
                }
                // A result's raw pointer can address what the call was lent. It is no place to store a lent borrow,
                // because it isn't a borrow of the lent borrow's type.
                Some(RepresentationRole::RawPointer) => matches!(
                    known.content,
                    Content::RawPointer | Content::UnknownPartOrPointer | Content::Borrow | Content::LentBorrow
                ),
                Some(RepresentationRole::FunctionPointer | RepresentationRole::DevicePointer) => {
                    matches!(known.content, Content::RawPointer | Content::UnknownPartOrPointer)
                }
                Some(role) if is_plain(role) => false,
                Some(RepresentationRole::Atomic) if matches!(known.content, Content::SharedChange) => true,
                Some(role @ (RepresentationRole::Atomic | RepresentationRole::Uninit)) => {
                    let element = available
                        .unary_representation_argument(values, role, ty)
                        .expect("protected storage keeps its payload type");

                    self.may_contain_within(element, visiting, known)?
                }
                Some(RepresentationRole::Future | RepresentationRole::Task)
                    if matches!(known.content, Content::Place { .. } | Content::ChangeablePlace) =>
                {
                    false
                }
                Some(role @ (RepresentationRole::Future | RepresentationRole::Task)) => match known.content {
                    Content::OutsideCode
                    | Content::BorrowingCallable
                    | Content::UnknownPart
                    | Content::UnknownPartOrPointer
                    | Content::Guarded
                    | Content::SharedChange => {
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
            // What a type that the body doesn't know can hold in guarded storage is what it can hold at all.
            TypeData::TypeParameter(_)
            | TypeData::ContextualSelf(SelfTypeContext::Trait(_))
            | TypeData::TypeValuedMemberProjection { .. }
            | TypeData::TraitView(_)
                if matches!(known.content, Content::Guarded) =>
            {
                let targets = known
                    .targets
                    .as_mut()
                    .expect("a search for guarded storage looks at its content");

                self.may_contain(ty, targets)?
            }
            TypeData::TypeParameter(_)
            | TypeData::ContextualSelf(SelfTypeContext::Trait(_))
            | TypeData::TypeValuedMemberProjection { .. } => match known.content {
                Content::Borrow
                | Content::Reference
                | Content::MutableBorrow
                | Content::StoredBorrow
                | Content::RawPointer
                | Content::UnknownPart
                | Content::UnknownPartOrPointer
                | Content::SharedChange
                | Content::Part(_) => true,
                Content::LentBorrow
                | Content::StoredLentBorrow
                | Content::Completion
                | Content::OutsideCode
                | Content::BorrowingCallable
                | Content::Place { .. }
                | Content::ChangeablePlace => false,
                Content::Whole { unknown_takes_borrows, .. } => unknown_takes_borrows,
                Content::Guarded => unreachable!("guarded storage in an open type is the type's own answer"),
            },
            // Code that gets a trait view can only call the trait, whose declarations have no place for a borrow that
            // the body lends.
            TypeData::TraitView(_) if matches!(known.content, Content::Place { .. } | Content::ChangeablePlace) => {
                false
            }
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
pub(super) fn declared_calls(mir: &MirUnit) -> impl Iterator<Item = (&MirCall, CallableSymbolId)> {
    mir.operations().iter().filter_map(|operation| {
        let call = called(operation.kind())?;

        Some((call, declared_callee(call)?))
    })
}

/// Returns the call that an operation makes, now or once the future that it creates runs.
pub(super) fn called(operation: &MirOperationKind) -> Option<&MirCall> {
    match operation {
        MirOperationKind::Call(call)
        | MirOperationKind::Async(MirAsyncOperation::CreateFrame {
            initializer: MirFrameInitializer::Callable(call),
            ..
        }) => Some(call),
        _ => None,
    }
}

/// Returns the declaration that an operation relies on, when it runs a callable that has one: a call, or an operation
/// that replaces a call.
pub(super) fn declared_operation(operation: &MirOperationKind) -> Option<CallableSymbolId> {
    match operation {
        MirOperationKind::Memory(memory) => memory
            .contract()
            .map(|contract| contract.callable().definition().callable_symbol()),
        operation => declared_callee(called(operation)?),
    }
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
