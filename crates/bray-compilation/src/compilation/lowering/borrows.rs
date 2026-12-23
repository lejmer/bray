use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use bray_bound_tree::StorageProjection;
use bray_compiler_known::RepresentationRole;
use bray_ir::{MirAsyncOperation, MirCall, MirCallTarget, MirFrameInitializer, MirOperationKind, MirUnit};
use bray_symbols::{
    BorrowKind, CallableAbi, CallableSymbolId, DeclaredStorageShape, GenericArgument, GenericSubstitutionId,
    NamedTypeSymbolId, SelfTypeContext, SemanticValueStore, SymbolOrdinal, TypeCondition, TypeData, TypeId,
};

use super::super::Compilation;
use super::super::basic_types::BasicType;
use super::super::substitution::open_named_type;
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
    /// A place for a borrow that a callee makes, without raw pointers. Only trusted code gets a borrow back out of one.
    LentReference,
    /// A borrow or a raw pointer in the value that leads to what `targets` looks for. A type that only an implementation
    /// knows can be one.
    Behind,
    /// A future or a task, whose completion value is there only later.
    Completion,
    /// A mutable borrow of something that can contain a borrow, so code can store one there.
    StoredBorrow,
    /// A mutable borrow of something that has a place for a borrow whatever its type parameters stand for.
    StoredLentBorrow,
    /// A mutable borrow that the type itself shows, of something that can contain a borrow. The borrows of a type that
    /// the declaration doesn't know don't count.
    ShownStore,
    /// A callable, in the value or behind it. The code that it runs can know the types that type parameters stand for.
    Callable,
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
    /// A raw pointer, in the value or behind it. Other code can do anything with the memory that it leads to. A search
    /// with `targets` finds only pointers to memory that can hold what they look for.
    RawPointer,
    /// A place for a borrow of this kind and target, in the value or behind a mutable borrow in it. A shared borrow is
    /// also a place for a mutable one, and a raw pointer to the target is one for both.
    Place {
        kind: BorrowKind,
        target: TypeId,
        /// Whether raw pointers count. Only trusted code gets a borrow back out of one.
        pointers: bool,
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
    /// Atomic or guarded storage in the value itself.
    OpenStorage,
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
    /// What a search looks for in other types. A search behind borrows looks there. The others ask which types behind a
    /// mutable borrow can take in a borrow, or can do so in guarded storage.
    targets: Option<Box<TypeContents>>,
    /// Which types behind any borrow have guarded storage that can take in a borrow.
    guarded: Option<Box<TypeContents>>,
    /// The conditions that the declarations around a body state about types that the body doesn't know.
    premises: Arc<[(TypeCondition, TypeId)]>,
}

impl TypeContents {
    /// Returns the same search for a body whose declarations state these conditions. A type that they say is
    /// self-contained holds no borrow.
    pub(super) fn with_premises(self, premises: &Arc<[(TypeCondition, TypeId)]>) -> Self {
        let within = |search: Option<Box<Self>>| search.map(|search| Box::new(search.with_premises(premises)));

        Self {
            targets: within(self.targets),
            guarded: within(self.guarded),
            premises: Arc::clone(premises),
            ..self
        }
    }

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

    /// Answers whether a reference in a value leads to a place for a borrow, without raw pointers, whatever the type
    /// parameters stand for.
    pub(super) fn places_behind() -> Self {
        Self::behind(Self::of(Content::LentReference))
    }

    /// Answers whether a reference in a value leads to a place for a borrow of a kind and target type, without raw
    /// pointers.
    pub(super) fn place_behind(kind: BorrowKind, target: TypeId) -> Self {
        Self::behind(Self::of(Content::Place { kind, target, pointers: false }))
    }

    /// Answers whether a reference in a value leads to a part whose type the body doesn't know.
    pub(super) fn unknown_parts_behind() -> Self {
        Self::behind(Self::unknown_parts())
    }

    fn behind(targets: Self) -> Self {
        Self {
            targets: Some(Box::new(targets)),
            ..Self::of(Content::Behind)
        }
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

    /// Answers whether a value leads to raw memory that can hold a borrow.
    pub(super) fn raw_borrows() -> Self {
        Self {
            targets: Some(Box::new(Self::borrows())),
            ..Self::raw_pointers()
        }
    }

    /// Answers whether code that gets a value can change what the value leads to.
    pub(super) fn mutable_borrows() -> Self {
        Self::of(Content::MutableBorrow)
    }

    /// Answers whether code that gets a value can store a borrow in what the value leads to.
    pub(super) fn stored_borrows() -> Self {
        Self::changing(Content::StoredBorrow, Self::borrows())
    }

    /// Answers whether code that gets a value can store a borrow behind a borrow that the type of the value shows.
    pub(super) fn shown_stores() -> Self {
        Self::changing(Content::ShownStore, Self::borrows())
    }

    /// Answers whether a borrow in a value leads to a value with borrows that code can store a borrow behind.
    pub(super) fn deeper_stores() -> Self {
        Self::behind(Self::shown_stores())
    }

    /// Answers whether a value leads to a callable.
    pub(super) fn callables() -> Self {
        Self::of(Content::Callable)
    }

    /// Answers whether code that gets a value has a place to store a borrow in what the value leads to, whatever the
    /// type parameters in its type stand for.
    pub(super) fn stored_places() -> Self {
        Self::changing(Content::StoredLentBorrow, Self::places())
    }

    /// Answers whether a value has a place for a borrow of a kind and target type, in it or behind its mutable borrows.
    pub(super) fn place(kind: BorrowKind, target: TypeId) -> Self {
        Self::of(Content::Place { kind, target, pointers: true })
    }

    /// Answers whether code that gets a value can store a borrow of a kind and target type behind a mutable borrow in it.
    pub(super) fn changeable_place(kind: BorrowKind, target: TypeId) -> Self {
        Self::changing(Content::ChangeablePlace, Self::place(kind, target))
    }

    /// Answers whether code that gets only a shared borrow of a value can change it.
    pub(super) fn shared_changes() -> Self {
        Self::of(Content::SharedChange)
    }

    /// Answers whether a value has storage of its own that can change behind a shared borrow.
    pub(super) fn open_storage() -> Self {
        Self::of(Content::OpenStorage)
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

    fn of(content: Content) -> Self {
        Self {
            types: HashMap::new(),
            content,
            targets: None,
            guarded: None,
            premises: Arc::new([]),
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

    /// Returns every type that was asked about before.
    pub(super) fn asked(&self) -> impl Iterator<Item = TypeId> {
        self.types.keys().copied()
    }

    /// Returns the answer for a type that was asked about before.
    pub(super) fn known(&self, ty: TypeId) -> bool {
        self.types[&ty]
    }
}

impl Compilation {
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
            _ => false,
        };

        if is_whole {
            known.types.insert(ty, true);

            return Ok(true);
        }

        let contains = match values.type_data(ty) {
            TypeData::Borrow { kind, target } => self.borrow_may_contain(*kind, *target, visiting, known)?,
            TypeData::ExactInteger { .. } => false,
            TypeData::Callable(callable) => {
                let makes_unknown = |ty: TypeId| !values.type_is_concrete(ty);

                // What a callable captured isn't part of its type. One with a foreign ABI is only the address of code.
                matches!(known.content, Content::Callable)
                    || callable.abi() == CallableAbi::Bray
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
            TypeData::Named { definition, .. }
                if matches!(known.content, Content::SharedChange | Content::OpenStorage)
                    && self.basic_type(*definition).is_some_and(BasicType::has_open_storage) =>
            {
                true
            }
            TypeData::Named { definition, substitution }
                if matches!(known.content, Content::Guarded)
                    && let Some((basic, content)) = self.basic_content_of(*definition, *substitution)?
                    && basic.takes_borrows() =>
            {
                let targets = known
                    .targets
                    .as_mut()
                    .expect("a search for guarded storage looks at its content");

                self.may_contain(content, targets)?
            }
            // Nobody lends memory that a value owns, so a pointer to it addresses no lent borrow.
            TypeData::Named { definition, substitution }
                if matches!(
                    known.content,
                    Content::LentBorrow
                        | Content::LentReference
                        | Content::Behind
                        | Content::UnknownPart
                        | Content::UnknownPartOrPointer
                        | Content::Place { .. }
                ) && let Some((basic, content)) = self.basic_content_of(*definition, *substitution)?
                    && basic.owns_address() =>
            {
                self.may_contain_within(content, visiting, known)?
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
                Some(role @ RepresentationRole::RawPointer) => match known.content {
                    Content::Behind | Content::RawPointer if known.targets.is_some() => {
                        let target = available
                            .unary_representation_argument(values, role, ty)
                            .expect("a raw pointer keeps the type that it points to");

                        self.leads_to_contents(target, visiting, known)?
                    }
                    Content::RawPointer | Content::UnknownPartOrPointer | Content::Borrow | Content::LentBorrow => true,
                    // The pointer can address what a borrow of its target type borrows.
                    Content::Place { target, pointers, .. } => {
                        pointers && available.unary_representation_argument(values, role, ty) == Some(target)
                    }
                    _ => false,
                },
                Some(RepresentationRole::FunctionPointer | RepresentationRole::DevicePointer) => {
                    matches!(known.content, Content::RawPointer | Content::UnknownPartOrPointer)
                }
                Some(role) if is_plain(role) => false,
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
                    // The code that runs got all its inputs when the call was made.
                    Content::StoredLentBorrow
                    | Content::OutsideCode
                    | Content::BorrowingCallable
                    | Content::Callable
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
                Content::SharedChange | Content::OpenStorage | Content::UnknownPart | Content::UnknownPartOrPointer => {
                    true
                }
                Content::Borrow
                | Content::Reference
                | Content::MutableBorrow
                | Content::StoredBorrow
                | Content::RawPointer => !self.type_condition_holds(
                    TypeCondition::SelfContained,
                    ty,
                    &known.premises,
                    &self.state.cancellation,
                )?,
                Content::LentBorrow
                | Content::LentReference
                | Content::StoredLentBorrow
                | Content::ShownStore
                | Content::Completion
                | Content::OutsideCode
                | Content::BorrowingCallable
                | Content::Callable
                | Content::Place { .. }
                | Content::ChangeablePlace => false,
                Content::Behind => !matches!(values.type_data(ty), TypeData::TypeParameter(_)),
                Content::Whole { unknown_takes_borrows, .. } => unknown_takes_borrows,
                Content::Guarded => unreachable!("guarded storage in an open type is the type's own answer"),
            },
            // Code that gets a trait view can only call the trait, whose declarations have no place for a borrow that
            // the body lends.
            TypeData::TraitView(_) if matches!(known.content, Content::Place { .. } | Content::ChangeablePlace) => {
                false
            }
            // Code that runs a generator gives it nothing, and gets only its elements.
            TypeData::Generator(element) if matches!(known.content, Content::Guarded) => {
                self.may_contain_within(*element, visiting, known)?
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

    /// Returns whether a borrow of a type is or leads to what a search looks for.
    fn borrow_may_contain(
        &self,
        kind: BorrowKind,
        target: TypeId,
        visiting: &mut BTreeSet<NamedTypeSymbolId>,
        known: &mut TypeContents,
    ) -> Result<bool, FactQueryError> {
        let contains = match known.content {
            Content::Place { kind: lent, target: reached, .. } => {
                target == reached && (kind == lent || kind == BorrowKind::Shared)
                    || kind == BorrowKind::Mutable && self.may_contain_within(target, visiting, known)?
            }
            Content::Borrow | Content::Reference | Content::LentBorrow | Content::LentReference => true,
            Content::Behind => self.leads_to_contents(target, visiting, known)?,
            Content::MutableBorrow => kind == BorrowKind::Mutable,
            // What lies behind a borrow is no part of the value.
            Content::Completion | Content::UnknownPart | Content::UnknownPartOrPointer | Content::OpenStorage => false,
            Content::Whole { .. } => kind == BorrowKind::Mutable && self.may_contain_within(target, visiting, known)?,
            Content::OutsideCode | Content::BorrowingCallable | Content::Callable | Content::RawPointer => {
                self.may_contain_within(target, visiting, known)?
            }
            Content::StoredBorrow | Content::StoredLentBorrow | Content::ShownStore | Content::ChangeablePlace => {
                let targets = known
                    .targets
                    .as_mut()
                    .expect("a search for mutable borrows looks at their targets");

                let through_mutable = kind == BorrowKind::Mutable && self.may_contain(target, targets)?;

                let guarded = known
                    .guarded
                    .as_mut()
                    .expect("a search for what code can change looks into guarded storage");

                through_mutable || self.may_contain(target, guarded)?
            }
            // Guarded and atomic storage behind a borrow of either kind can change.
            Content::Guarded | Content::SharedChange => self.may_contain_within(target, visiting, known)?,
        };

        Ok(contains)
    }

    /// Returns whether a borrow or a raw pointer of a type leads to what a search behind them looks for.
    fn leads_to_contents(
        &self,
        target: TypeId,
        visiting: &mut BTreeSet<NamedTypeSymbolId>,
        known: &mut TypeContents,
    ) -> Result<bool, FactQueryError> {
        let targets = known.targets.as_mut().expect("a search behind borrows looks at their targets");

        Ok(self.may_contain(target, targets)? || self.may_contain_within(target, visiting, known)?)
    }

    /// Returns the types of the fields of a named type, or nothing when its structure isn't known here.
    pub(super) fn known_field_types(
        &self,
        definition: NamedTypeSymbolId,
        substitution: GenericSubstitutionId,
        cancellation: &CancellationToken,
    ) -> Result<Option<Vec<TypeId>>, FactQueryError> {
        let representation = self.declared_type_representation_with_cancellation(definition, cancellation)?;
        let declared = representation.value();

        if declared.is_recovered() || declared.is_incomplete() || declared.opaque_size().is_some() {
            return Ok(None);
        }

        let templates: Vec<_> = match declared.storage() {
            DeclaredStorageShape::Structure(members) => members.iter().map(|member| member.ty()).collect(),
            DeclaredStorageShape::Union(variants) => variants
                .iter()
                .flat_map(|variant| variant.members().iter().map(|member| member.ty()))
                .collect(),
        };

        templates
            .into_iter()
            .map(|template| self.resolve_codegen_type(template, substitution, cancellation))
            .collect::<Result<_, _>>()
            .map(Some)
    }

    /// Returns the parts that can hold a borrow, for each tuple and for each struct whose structure is known, among
    /// `types` or behind a reference among them.
    pub(super) fn borrowing_parts(
        &self,
        types: impl Iterator<Item = TypeId>,
        cancellation: &CancellationToken,
    ) -> Result<BTreeMap<TypeId, Vec<StorageProjection>>, FactQueryError> {
        let values = self.semantic_value_store()?;
        let known = self.available_compiler_known_symbols();
        let mut borrows = TypeContents::borrows();
        let mut found = BTreeMap::new();

        for ty in types.map(|ty| values.unborrowed_type(ty)).collect::<BTreeSet<_>>() {
            let (definition, substitution) = match values.type_data(ty) {
                TypeData::Named { definition, substitution } => (definition, substitution),
                TypeData::Tuple(elements) => {
                    let mut parts = Vec::new();

                    for (position, element) in (0..).zip(elements.iter()) {
                        if self.may_contain(*element, &mut borrows)? {
                            parts.push(StorageProjection::TupleElement(SymbolOrdinal::new(position)));
                        }
                    }

                    found.insert(ty, parts);

                    continue;
                }
                _ => continue,
            };

            if known.type_representation(values, ty).is_some()
                || self.basic_content_of(*definition, *substitution)?.is_some()
            {
                continue;
            }

            let Some(fields) = self.type_fields(*definition, *substitution, cancellation)? else {
                continue;
            };

            let mut parts = Vec::new();

            for field in fields {
                if self.may_contain(field.ty, &mut borrows)? {
                    parts.push(field.selector);
                }
            }

            found.insert(ty, parts);
        }

        Ok(found)
    }

    /// Returns whether some field of a named type can contain it. A type reached again through its own fields has the same
    /// fields, so only its generic arguments can add something.
    fn fields_may_contain(
        &self,
        definition: NamedTypeSymbolId,
        substitution: GenericSubstitutionId,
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

        let Some(fields) = self.known_field_types(definition, substitution, cancellation)? else {
            visiting.remove(&definition);

            return Ok(true);
        };

        let mut contains = false;

        for field in fields {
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
