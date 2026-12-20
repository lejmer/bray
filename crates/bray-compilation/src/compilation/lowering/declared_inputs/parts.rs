use std::collections::HashMap;
use std::sync::Arc;

use bray_binder::SymbolQueryProvider;
use bray_checker::body::{DeclaredInputs, InputPart, PlacedPart};
use bray_ir::{
    MirFieldReference, MirOperationId, MirOperationKind, MirProjection, MirProjectionKind, MirStorageKind, MirUnit,
};
use bray_symbols::{AccessPathStep, CallableSymbolId, StructFieldTypeQuery, SymbolQueryRequest, TypeData, TypeId};

use super::stored::raw_pointer_target;
use crate::compilation::Compilation;
use crate::compilation::binder::binding_query_error;
use crate::fact::{CancellationToken, FactQueryError};

/// The parts of inputs that the declarations of a body's calls name, for each call whose declaration names any, and those
/// that the body's own declaration names.
type BodyParts = (Vec<(MirOperationId, Box<[PlacedPart]>)>, Box<[PlacedPart]>);

impl Compilation {
    /// Returns the parts of inputs that the declarations of the callables that operations run name, for each such
    /// operation in order, and those that the body's declaration names. Each part comes as the projections behind the input's borrow, with
    /// their types in the body.
    pub(in crate::compilation::lowering) fn placed_parts(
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

                    Some(mir.operand_type(argument).expect("an argument belongs to its body"))
                };

                calls.push((id, self.part_projections(parts, input, cancellation)?));
            }
        }

        let body = match own {
            Some(own) => {
                // A body has storage only for the inputs that it uses, and a part of an input that it doesn't use is
                // never kept or written.
                let input = |position| {
                    mir.storages()
                        .iter()
                        .find(|storage| {
                            matches!(
                                *storage.kind(),
                                MirStorageKind::Parameter(at) | MirStorageKind::BorrowedParameter(at) if at == position
                            )
                        })
                        .map(|storage| storage.ty())
                };

                self.part_projections(&own.parts, input, cancellation)?
            }
            None => Box::default(),
        };

        Ok((calls, body))
    }

    /// Returns the projections of each part of an input with their types, where `input` gives the type of each input that
    /// has one in the body.
    ///
    /// The projections start behind the input's borrow, so a leading `.*` of a borrowed input adds none. A field step
    /// selects on the target of a borrow. A step through a box, and an index or a range, end the part at the storage
    /// that holds what they name: the projections have no form for the target of a box, and the steps don't say which
    /// elements they select.
    pub(super) fn part_projections(
        &self,
        parts: &[InputPart<Arc<[AccessPathStep]>>],
        input: impl Fn(u32) -> Option<TypeId>,
        cancellation: &CancellationToken,
    ) -> Result<Box<[PlacedPart]>, FactQueryError> {
        let values = self.semantic_value_store()?;
        let context = self.binding_context(cancellation)?;
        let mut projected = Vec::with_capacity(parts.len());

        for part in parts {
            let Some(input) = input(part.position) else {
                continue;
            };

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
                shared: part.shared,
                written: part.written,
            });
        }

        Ok(projected.into())
    }
}
