//! Finds where a body hands callable values to generic code or gets them from it.

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::sync::Arc;

use bray_binder::SymbolQueryProvider;
use bray_bound_tree::{BoundUnitKey, ConstructionInputId, PatternOperation, PatternProjection};
use bray_checker::hidden_callable_store_diagnostics;
use bray_compiler_known::RepresentationRole;
use bray_diagnostics::DiagnosticBag;
use bray_ir::{
    MirAsyncOperation, MirCallTarget, MirFieldReference, MirOperand, MirOperationKind, MirPlaceEffect, MirProjection,
    MirProjectionKind, MirSourceAnchor, MirStorageKind, MirTaskTerminalState, MirTerminatorKind, MirUnit,
    MirValueOrigin,
};
use bray_symbols::{
    BorrowKind, CallableInstanceData, CallableSymbolId, ReceiverMode, StructFieldTypeQuery, SymbolQueryRequest,
    TypeData, TypeId, UnionPayloadFieldTypeQuery,
};

use super::super::borrows::TypeContents;
use super::super::callees::called;
use super::super::declared_inputs::raw_pointer_target;
use super::search::{Flow, StoreSearch};
use crate::compilation::Compilation;
use crate::compilation::binder::binding_query_error;
use crate::compilation::substitution::open_named_type;
use crate::fact::{CancellationToken, FactQueryError};

impl Compilation {
    /// Returns the errors for the callable values that a body hands to generic code and that can store a borrow behind one
    /// that the code can't see.
    pub(in crate::compilation::lowering) fn hidden_callable_store_errors(
        &self,
        mir: &MirUnit,
        key: &BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticBag, FactQueryError> {
        let premises = self.stated_type_conditions(key, &[], cancellation)?.into();

        let mut uses = CallableUses {
            search: StoreSearch {
                compilation: self,
                mir,
                cancellation,
                stores: TypeContents::shown_stores().with_premises(&premises),
                deeper: TypeContents::deeper_stores().with_premises(&premises),
                borrows: TypeContents::borrows().with_premises(&premises),
            },
            callables: TypeContents::callables(),
            declared: HashMap::new(),
            found: Vec::new(),
        };

        for operation in mir.operations() {
            let result = operation
                .result()
                .map(|value| mir.value(value).expect("a result belongs to its body").ty());

            uses.visit_operation(operation.kind(), operation.source(), result)?;
        }

        uses.visit_terminators()?;

        if let Some(own) = self.body_callable(key)? {
            uses.visit_implementation(own)?;
        }

        let found = uses.found;

        if found.is_empty() {
            return Ok(DiagnosticBag::new());
        }

        self.check_unit(key, cancellation, |request| {
            Ok(hidden_callable_store_diagnostics(request, &found))
        })
    }
}

struct CallableUses<'body> {
    search: StoreSearch<'body>,
    /// Which types lead to a callable. A body rarely has one, and only their types are compared.
    callables: TypeContents,
    declared: HashMap<CallableSymbolId, Arc<[TypeId]>>,
    /// Where the body hands over the callable values that it may not hand over.
    found: Vec<&'body MirSourceAnchor>,
}

impl<'body> CallableUses<'body> {
    fn visit_operation(
        &mut self,
        kind: &'body MirOperationKind,
        source: &'body MirSourceAnchor,
        result: Option<TypeId>,
    ) -> Result<(), FactQueryError> {
        match kind {
            MirOperationKind::DeclaredCallable(selection) => {
                let result = result.expect("a named function is a value");

                self.visit_reference(selection.reference().instance(), result, source)?;
            }
            MirOperationKind::Construct(construction) => {
                for input in construction.inputs() {
                    let field = match input.input() {
                        ConstructionInputId::StructField(field) => MirFieldReference::Struct(field),
                        ConstructionInputId::UnionPayloadField(field) => MirFieldReference::UnionPayload(field),
                        ConstructionInputId::CallableParameter(_) => continue,
                    };

                    let own = self.operand_type(input.value());

                    if self.leads_to_callable(own)? {
                        let stated = self.field_type(field)?;

                        self.compare(stated, own, Flow::ToGeneric, Some(input.value()), source)?;
                    }
                }
            }
            MirOperationKind::Store { destination, value, .. } => {
                let ty = destination.ty();

                if self.leads_to_callable(ty)? {
                    for stated in self.stated_types(destination.projections())? {
                        self.compare(stated, ty, Flow::ToGeneric, Some(value), source)?;
                    }
                }
            }
            MirOperationKind::PatternProjection { projection, operation, .. } => {
                self.visit_pattern(*projection, *operation, result.expect("a pattern step has a value"), source)?;
            }
            _ => {}
        }

        let called = match kind {
            MirOperationKind::Memory(memory) => memory.contract().map(|contract| contract.callable()),
            kind => called(kind).and_then(|call| match call.target() {
                MirCallTarget::Direct(reference) => Some(reference.instance()),
                _ => None,
            }),
        };

        if let Some(instance) = called {
            self.visit_call(instance, kind, result, source)?;
        }

        let mut places = Vec::new();

        kind.for_each_place_effect(|_, projections, effect| {
            places.extend(used_field(projections, effect));
        });

        self.visit_places(places, source)
    }

    /// Compares the arguments and the result of a call with the types that the declaration writes for them.
    fn visit_call(
        &mut self,
        instance: CallableInstanceData,
        call: &'body MirOperationKind,
        result: Option<TypeId>,
        source: &'body MirSourceAnchor,
    ) -> Result<(), FactQueryError> {
        self.visit_equal_types(instance, source)?;

        let mut arguments = Vec::new();

        for position in 0.. {
            let Some(value) = call.callable_input(position) else {
                break;
            };

            let ty = self.operand_type(value);

            if self.leads_to_callable(ty)? {
                arguments.push((position, ty, value));
            }
        }

        let result = match result {
            Some(result) if self.leads_to_callable(result)? => Some(result),
            _ => None,
        };

        if arguments.is_empty() && result.is_none() {
            return Ok(());
        }

        let compilation = self.search.compilation;
        let cancellation = self.search.cancellation;
        let values = compilation.semantic_value_store()?;
        let callable = instance.definition().callable_symbol();

        let (signature, _) = compilation.signature_and_contract(callable, cancellation)?;

        let (inputs, stated_result) = compilation.declared_types(callable, signature.value(), cancellation)?;

        for (position, ty, value) in arguments {
            let parameter = position.checked_sub(inputs.first_parameter());

            let (stated, own, flow, value) = match (parameter, inputs.receiver()) {
                (None, Some(receiver)) => {
                    let subject = match values.type_data(ty) {
                        TypeData::Borrow { target, .. }
                            if matches!(receiver.mode(), ReceiverMode::Shared | ReceiverMode::Mutable) =>
                        {
                            *target
                        }
                        _ => ty,
                    };

                    let flow = match receiver.mode() {
                        ReceiverMode::Mutable => Flow::Both,
                        _ => Flow::ToGeneric,
                    };

                    (receiver.ty(), subject, flow, None)
                }
                (Some(parameter), _) => {
                    // A variadic argument has no parameter.
                    let Some(stated) = inputs.parameters().get(usize::try_from(parameter).expect("a position fits"))
                    else {
                        continue;
                    };

                    let Some(stated) = compilation.resolve_declared_type(stated, cancellation)? else {
                        continue;
                    };

                    (stated, ty, Flow::ToGeneric, Some(value))
                }
                (None, None) => continue,
            };

            self.compare(stated, own, flow, value, source)?;
        }

        if let (Some(stated), Some(own)) = (stated_result, result) {
            // The call of an async function gives a future of the result that the function declares.
            let available = compilation.available_compiler_known_symbols();

            let own = available
                .unary_representation_argument(values, RepresentationRole::Future, own)
                .filter(|_| available.type_representation(values, stated) != Some(RepresentationRole::Future))
                .unwrap_or(own);

            self.compare(stated, own, Flow::FromGeneric, None, source)?;
        }

        Ok(())
    }

    /// Compares the type that a function has as a value with the one that its declaration writes.
    fn visit_reference(
        &mut self,
        instance: CallableInstanceData,
        own: TypeId,
        source: &'body MirSourceAnchor,
    ) -> Result<(), FactQueryError> {
        self.visit_equal_types(instance, source)?;

        let compilation = self.search.compilation;
        let cancellation = self.search.cancellation;
        let callable = compilation.value_type(own)?;
        let mut leads_to_callable = self.leads_to_callable(callable.result())?;

        for parameter in callable.parameters() {
            leads_to_callable = leads_to_callable || self.leads_to_callable(parameter.ty())?;
        }

        if !leads_to_callable {
            return Ok(());
        }

        let (signature, _) =
            compilation.signature_and_contract(instance.definition().callable_symbol(), cancellation)?;

        match compilation.resolve_declared_type(signature.value().callable_type(), cancellation)? {
            Some(stated) => self.compare(stated, own, Flow::FromGeneric, None, source),
            None => Ok(()),
        }
    }

    /// Compares the callable types that the constraints of a generic declaration name with what they are for this use.
    fn visit_equal_types(
        &mut self,
        instance: CallableInstanceData,
        source: &'body MirSourceAnchor,
    ) -> Result<(), FactQueryError> {
        let compilation = self.search.compilation;
        let callable = instance.definition().callable_symbol();

        let equal = match self.declared.entry(callable) {
            Entry::Occupied(entry) => Arc::clone(entry.get()),
            Entry::Vacant(entry) => Arc::clone(
                entry.insert(
                    compilation
                        .equal_callable_types(callable.into_any(), self.search.cancellation)?
                        .into(),
                ),
            ),
        };

        for stated in equal.iter() {
            let own = compilation
                .semantic_value_store()?
                .substitute_type(*stated, instance.substitution())
                .map_err(FactQueryError::SemanticValueStore)?;

            self.compare(*stated, own, Flow::Both, None, source)?;
        }

        Ok(())
    }

    fn visit_pattern(
        &mut self,
        projection: PatternProjection,
        operation: PatternOperation,
        result: TypeId,
        source: &'body MirSourceAnchor,
    ) -> Result<(), FactQueryError> {
        let field = match projection {
            PatternProjection::ProductField(field) => MirFieldReference::Struct(field),
            PatternProjection::ActiveUnionPayloadField { field, .. } => MirFieldReference::UnionPayload(field),
            _ => return Ok(()),
        };

        let is_borrow = matches!(operation, PatternOperation::SharedBorrow | PatternOperation::MutableBorrow);

        let own = match self.search.compilation.semantic_value_store()?.type_data(result) {
            TypeData::Borrow { target, .. } if is_borrow => *target,
            _ => result,
        };

        if !self.leads_to_callable(own)? {
            return Ok(());
        }

        let flow = match operation {
            PatternOperation::MutableBorrow => Flow::Both,
            _ => Flow::FromGeneric,
        };

        let stated = self.field_type(field)?;

        self.compare(stated, own, flow, None, source)
    }

    fn visit_terminators(&mut self) -> Result<(), FactQueryError> {
        for block in self.search.mir.blocks() {
            let terminator = block.terminator();
            let mut places = Vec::new();

            let mut add = |_, projections: &[MirProjection], effect| {
                places.extend(used_field(projections, effect));
            };

            terminator.kind().for_each_place_effect(&mut add);

            terminator
                .kind()
                .for_each_successor_edge(|edge| edge.for_each_place_effect(&mut add));

            self.visit_places(places, terminator.source())?;
        }

        Ok(())
    }

    fn visit_places(&mut self, places: Vec<UsedField>, source: &'body MirSourceAnchor) -> Result<(), FactQueryError> {
        for UsedField { projections, flow } in places {
            let ty = projections.last().expect("a field is a part").result_type();

            if self.leads_to_callable(ty)? {
                for stated in self.stated_types(&projections)? {
                    self.compare(stated, ty, flow, None, source)?;
                }
            }
        }

        Ok(())
    }

    /// Compares the types of an implementation with those that the trait writes, because generic code calls it through the
    /// trait.
    fn visit_implementation(&mut self, own: CallableSymbolId) -> Result<(), FactQueryError> {
        let compilation = self.search.compilation;
        let cancellation = self.search.cancellation;
        let mir = self.search.mir;
        let member = compilation.contract_callable(own, cancellation)?;

        if member == own {
            return Ok(());
        }

        let (signature, contract) = compilation.signature_and_contract(own, cancellation)?;

        let (inputs, result) = compilation.declared_types(own, signature.value(), cancellation)?;

        let (stated_inputs, stated_result) = compilation.declared_types(member, contract.value(), cancellation)?;

        let first = inputs.first_parameter();

        for ((position, own), stated) in (first..).zip(inputs.parameters()).zip(stated_inputs.parameters()) {
            let own = compilation.resolve_declared_type(own, cancellation)?;
            let stated = compilation.resolve_declared_type(stated, cancellation)?;

            if let (Some(own), Some(stated)) = (own, stated)
                && self.leads_to_callable(own)?
            {
                // A body has no storage for a parameter that it doesn't use.
                let Some(parameter) = mir.storages().iter().find(|storage| {
                    matches!(storage.kind(), MirStorageKind::Parameter(at) | MirStorageKind::BorrowedParameter(at)
                        if *at == position)
                }) else {
                    continue;
                };

                self.compare(stated, own, Flow::FromGeneric, None, parameter.source())?;
            }
        }

        let (Some(own), Some(stated)) = (result, stated_result) else {
            return Ok(());
        };

        if !self.leads_to_callable(own)? {
            return Ok(());
        }

        for (value, source) in returned_values(mir) {
            self.compare(stated, own, Flow::ToGeneric, Some(value), source)?;
        }

        Ok(())
    }

    /// Records a callable value that a value of the type `own` brings to code that sees only `stated`, when it can store
    /// a borrow where that code doesn't see it.
    fn compare(
        &mut self,
        stated: TypeId,
        own: TypeId,
        flow: Flow,
        value: Option<&'body MirOperand>,
        source: &'body MirSourceAnchor,
    ) -> Result<(), FactQueryError> {
        if !self.search.finds_store(stated, own, flow, value)? {
            return Ok(());
        }

        let mir = self.search.mir;

        let produced = value.and_then(|value| match value {
            MirOperand::Value(value) => match mir.value(*value)?.origin() {
                MirValueOrigin::Operation(operation) => Some(mir.operation(operation)?.source()),
                _ => None,
            },
            _ => None,
        });

        let source = produced.unwrap_or(source);

        if !self.found.contains(&source) {
            self.found.push(source);
        }

        Ok(())
    }

    /// Returns the types that the declarations of the structs and unions on the way to a part write for it.
    fn stated_types(&self, projections: &[MirProjection]) -> Result<Vec<TypeId>, FactQueryError> {
        let compilation = self.search.compilation;
        let values = compilation.semantic_value_store()?;
        let context = compilation.binding_context(self.search.cancellation)?;
        let mut stated = Vec::new();

        for projection in projections {
            if field_of(projection.kind()).is_some()
                && let TypeData::Named { definition, .. } = values.type_data(projection.source_type())
            {
                stated.push(open_named_type(&context, *definition)?);
            }

            let mut parts = Vec::with_capacity(stated.len());

            for ty in stated {
                parts.extend(self.stated_part(ty, projection.kind())?);
            }

            stated = parts;
        }

        Ok(stated)
    }

    /// Returns the type of a part of a value with a declared type, unless a type parameter hides the part.
    fn stated_part(&self, ty: TypeId, part: &MirProjectionKind) -> Result<Option<TypeId>, FactQueryError> {
        let compilation = self.search.compilation;
        let values = compilation.semantic_value_store()?;

        if let Some(field) = field_of(part) {
            let TypeData::Named { substitution, .. } = values.type_data(ty) else {
                return Ok(None);
            };

            let field = self.field_type(field)?;

            return values
                .substitute_type(field, *substitution)
                .map(Some)
                .map_err(FactQueryError::SemanticValueStore);
        }

        Ok(match (part, values.type_data(ty)) {
            (MirProjectionKind::Dereference, TypeData::Borrow { target, .. })
            | (MirProjectionKind::OwnedTarget, TypeData::OwnedIndirection { target, .. })
            | (MirProjectionKind::NullableValue, TypeData::Nullable(target))
            | (
                MirProjectionKind::ElementFromStart(_)
                | MirProjectionKind::ElementFromEnd(_)
                | MirProjectionKind::Index(_),
                TypeData::Array { element: target, .. } | TypeData::FlexibleArray(target) | TypeData::Slice(target),
            ) => Some(*target),
            (MirProjectionKind::Dereference, _) => raw_pointer_target(compilation, values, ty),
            (MirProjectionKind::TupleField(index), TypeData::Tuple(elements)) => {
                Some(elements[usize::try_from(*index).expect("a tuple element position fits")])
            }
            (
                MirProjectionKind::Slice { .. },
                TypeData::Array { element, .. } | TypeData::FlexibleArray(element) | TypeData::Slice(element),
            ) => Some(
                values
                    .intern_type(TypeData::Slice(*element))
                    .map_err(FactQueryError::SemanticValueStore)?,
            ),
            (MirProjectionKind::Variant(_), _) => Some(ty),
            _ => None,
        })
    }

    /// Returns the type that the declaration of a field writes.
    fn field_type(&self, field: MirFieldReference) -> Result<TypeId, FactQueryError> {
        let compilation = self.search.compilation;
        let context = compilation.binding_context(self.search.cancellation)?;

        let template = match field {
            MirFieldReference::Struct(field) => context
                .resolve_symbol_query(SymbolQueryRequest::<StructFieldTypeQuery>::new(field))
                .map(|template| template.value().clone()),
            MirFieldReference::UnionPayload(field) => context
                .resolve_symbol_query(SymbolQueryRequest::<UnionPayloadFieldTypeQuery>::new(field))
                .map(|template| template.value().clone()),
        }
        .map_err(binding_query_error)?;

        Ok(compilation
            .resolve_declared_type(&template, self.search.cancellation)?
            .expect("the fields of a value in a body have types"))
    }

    fn leads_to_callable(&mut self, ty: TypeId) -> Result<bool, FactQueryError> {
        self.search.compilation.may_contain(ty, &mut self.callables)
    }

    fn operand_type(&self, value: &MirOperand) -> TypeId {
        self.search.mir.operand_type(value).expect("an operand belongs to its body")
    }
}

/// A field, or a part of one, that the body uses, with which way the value there goes.
struct UsedField {
    projections: Box<[MirProjection]>,
    flow: Flow,
}

/// Returns the field that a use of a place concerns. What a body stores in a field is compared where it stores it.
fn used_field(projections: &[MirProjection], effect: MirPlaceEffect) -> Option<UsedField> {
    let flow = match effect {
        MirPlaceEffect::Read | MirPlaceEffect::Move | MirPlaceEffect::Borrow(BorrowKind::Shared) => Flow::FromGeneric,
        MirPlaceEffect::Borrow(BorrowKind::Mutable) => Flow::Both,
        MirPlaceEffect::Measure
        | MirPlaceEffect::Initialize
        | MirPlaceEffect::Assign
        | MirPlaceEffect::Update
        | MirPlaceEffect::End => return None,
    };

    projections
        .iter()
        .any(|projection| field_of(projection.kind()).is_some())
        .then(|| UsedField { projections: projections.into(), flow })
}

fn field_of(projection: &MirProjectionKind) -> Option<MirFieldReference> {
    match projection {
        MirProjectionKind::Field(field) => Some(*field),
        MirProjectionKind::ActiveUnionPayloadField { field, .. } => Some(MirFieldReference::UnionPayload(*field)),
        _ => None,
    }
}

/// Returns the values with which a body can complete normally.
fn returned_values(mir: &MirUnit) -> impl Iterator<Item = (&MirOperand, &MirSourceAnchor)> {
    let returned = mir.blocks().iter().filter_map(|block| match block.terminator().kind() {
        MirTerminatorKind::Return { value: Some(value) } if mir.kind().protected_frame().is_none() => {
            Some((value, block.terminator().source()))
        }
        _ => None,
    });

    let published = mir.operations().iter().filter_map(|operation| match operation.kind() {
        MirOperationKind::Async(MirAsyncOperation::PublishTerminalState {
            state: MirTaskTerminalState::Completed(value),
            ..
        }) => Some((value, operation.source())),
        _ => None,
    });

    returned.chain(published)
}
