use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use bray_binder::SymbolQueryProvider;
use bray_checker::body::{DeclaredBorrows, InputBorrows};
use bray_compiler_known::RepresentationRole;
use bray_ir::{MirAsyncOperation, MirCall, MirCallTarget, MirFrameInitializer, MirOperationKind, MirUnit};
use bray_symbols::{
    AnySymbolId, CallableSignatureQuery, CallableSymbolId, DeclaredStorageShape, NamedTypeSymbolId, ReceiverMode,
    SelfTypeContext, SymbolQueryRequest, TypeData, TypeId,
};

use super::super::Compilation;
use super::super::substitution::open_named_type;
use super::elaboration::is_plain;
use crate::compilation::binder::binding_query_error;
use crate::compilation::implementation::fulfilled_callable;
use crate::fact::{CancellationToken, FactQueryError};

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
}

/// Which types can contain something. A type whose structure isn't known here, such as a trait view or an opaque
/// foreign type, can.
pub(super) struct TypeContents {
    types: HashMap<TypeId, bool>,
    content: Content,
}

impl TypeContents {
    /// Answers whether a value of a body can contain a borrow.
    pub(super) fn borrows() -> Self {
        Self::of(Content::Borrow)
    }

    fn of(content: Content) -> Self {
        Self { types: HashMap::new(), content }
    }

    /// Returns the answer for a type that was asked about before.
    pub(super) fn known(&self, ty: TypeId) -> bool {
        self.types[&ty]
    }
}

impl Compilation {
    /// Returns what the declaration of each callable that a body calls says about the borrows it gets.
    pub(super) fn declared_borrows(
        &self,
        mir: &MirUnit,
        cancellation: &CancellationToken,
    ) -> Result<HashMap<CallableSymbolId, Arc<DeclaredBorrows>>, FactQueryError> {
        let mut places = TypeContents::of(Content::LentBorrow);
        let mut completions = TypeContents::of(Content::Completion);
        let mut declared = HashMap::new();

        for operation in mir.operations() {
            let call = match operation.kind() {
                MirOperationKind::Call(call)
                | MirOperationKind::Async(MirAsyncOperation::CreateFrame {
                    initializer: MirFrameInitializer::Callable(call),
                    ..
                }) => call,
                _ => continue,
            };

            if let Some(callable) = declared_callee(call)
                && !declared.contains_key(&callable)
            {
                let borrows = self.callable_borrows(callable, &mut places, &mut completions, cancellation)?;

                declared.insert(callable, Arc::new(borrows));
            }
        }

        Ok(declared)
    }

    fn callable_borrows(
        &self,
        callable: CallableSymbolId,
        places: &mut TypeContents,
        completions: &mut TypeContents,
        cancellation: &CancellationToken,
    ) -> Result<DeclaredBorrows, FactQueryError> {
        let values = self.semantic_value_store()?;
        let context = self.binding_context(cancellation)?;

        let signature = |callable| {
            context
                .resolve_symbol_query(SymbolQueryRequest::<CallableSignatureQuery>::new(callable))
                .map_err(binding_query_error)
        };

        // The result of a fulfillment keeps what the trait says.
        let contract = match callable.into_any() {
            AnySymbolId::TraitCallableFulfillment(fulfillment) => {
                fulfilled_callable(&context, fulfillment)?.map_or(callable, Into::into)
            }
            _ => callable,
        };

        let contract = signature(contract)?;

        // A type with an invalid constant is an error already, so nothing is ruled out here.
        let (kept, completes_later) = match self.resolve_declared_type(contract.value().result(), cancellation)? {
            Some(result) => (self.may_contain(result, places)?, self.may_contain(result, completions)?),
            None => (true, true),
        };

        let signature = signature(callable)?;

        let receiver = signature.value().receiver().map(|receiver| match receiver.mode() {
            ReceiverMode::Shared | ReceiverMode::Mutable => InputBorrows::Lent { kept },
            ReceiverMode::Consuming | ReceiverMode::ConsumingMutable => InputBorrows::Owned,
        });

        let parameters = signature
            .value()
            .parameter_type_templates(values)
            .unwrap_or_else(|error| panic!("the signature of {callable:?} names its parameter types: {error:?}"))
            .iter()
            .map(|parameter| {
                let ty = self.resolve_declared_type(parameter, cancellation)?;

                Ok(match ty.map(|ty| values.type_data(ty)) {
                    Some(TypeData::Borrow { .. }) => InputBorrows::Lent { kept },
                    _ => InputBorrows::Owned,
                })
            })
            .collect::<Result<_, FactQueryError>>()?;

        Ok(DeclaredBorrows { receiver, parameters, completes_later })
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

        let contains = match values.type_data(ty) {
            // What lies behind a borrow is no part of the value.
            TypeData::Borrow { .. } => !matches!(known.content, Content::Completion),
            TypeData::ExactInteger { .. } | TypeData::Callable(_) => false,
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
                Some(role) if is_plain(role) => false,
                Some(role @ (RepresentationRole::Atomic | RepresentationRole::Uninit)) => {
                    let element = available
                        .unary_representation_argument(values, role, ty)
                        .expect("protected storage keeps its payload type");

                    self.may_contain_within(element, visiting, known)?
                }
                Some(RepresentationRole::Future | RepresentationRole::Task) => true,
                _ => self.fields_may_contain(*definition, *substitution, visiting, known)?,
            },
            TypeData::ContextualSelf(SelfTypeContext::NamedType(definition)) => {
                let context = self.binding_context(&self.state.cancellation)?;
                let subject = open_named_type(&context, *definition)?;

                self.may_contain_within(subject, visiting, known)?
            }
            TypeData::TypeParameter(_)
            | TypeData::ContextualSelf(SelfTypeContext::Trait(_))
            | TypeData::TypeValuedMemberProjection { .. } => matches!(known.content, Content::Borrow),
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

    /// Returns whether some field of a named type can contain it. A type reached again through its own fields adds
    /// nothing its other fields don't.
    fn fields_may_contain(
        &self,
        definition: NamedTypeSymbolId,
        substitution: bray_symbols::GenericSubstitutionId,
        visiting: &mut BTreeSet<NamedTypeSymbolId>,
        known: &mut TypeContents,
    ) -> Result<bool, FactQueryError> {
        if !visiting.insert(definition) {
            return Ok(false);
        }

        let cancellation = &self.state.cancellation;

        if let Some(element) = self.raw_buffer_element(definition, substitution, cancellation)?
            && self.may_contain_within(element, visiting, known)?
        {
            visiting.remove(&definition);

            return Ok(true);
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

/// Returns the declaration that a call relies on, when its target has one.
pub(super) fn declared_callee(call: &MirCall) -> Option<CallableSymbolId> {
    match call.target() {
        MirCallTarget::Direct(reference) => Some(reference.instance().definition().callable_symbol()),
        _ => None,
    }
}
