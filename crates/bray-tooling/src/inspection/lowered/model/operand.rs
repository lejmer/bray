use bray_ir::{MirFieldReference, MirOperand, MirPlace, MirProjectionKind};
use bray_symbols::SymbolGraph;

use super::data::{InspectionMirOperand, InspectionMirPlace, InspectionMirProjection, MirInspectionModelError};
use super::operation::MirInspectionContext;
use super::text::{constant_text, immediate_text};
use crate::inspection::{InspectionSymbolIdentity, InspectionType};

pub(super) fn inspection_operand(
    operand: &MirOperand,
    context: &MirInspectionContext<'_>,
) -> Result<InspectionMirOperand, MirInspectionModelError> {
    match operand {
        MirOperand::Value(value) => Ok(InspectionMirOperand::Value { value: value.slot() }),
        MirOperand::Constant { value, ty } => Ok(InspectionMirOperand::Constant {
            value: constant_text(*value, context.semantic_values),
            r#type: InspectionType::from_type(context.semantic_values, context.symbols, *ty)?,
        }),
        MirOperand::ConstantTerm { term, ty } => Ok(InspectionMirOperand::ConstantTerm {
            term: format!("{term:?}"),
            r#type: InspectionType::from_type(context.semantic_values, context.symbols, *ty)?,
        }),
        MirOperand::Immediate { value, ty } => Ok(InspectionMirOperand::Immediate {
            value: immediate_text(*value).to_owned(),
            r#type: InspectionType::from_type(context.semantic_values, context.symbols, *ty)?,
        }),
        MirOperand::Copy(place) => Ok(InspectionMirOperand::Copy { place: inspection_place(place, context)? }),
        MirOperand::Move(place) => Ok(InspectionMirOperand::Move { place: inspection_place(place, context)? }),
    }
}

pub(super) fn inspection_place(
    place: &MirPlace,
    context: &MirInspectionContext<'_>,
) -> Result<InspectionMirPlace, MirInspectionModelError> {
    let projections = place
        .projections()
        .iter()
        .map(|projection| {
            let (projection_kind, detail) = projection_kind(projection.kind(), context.symbols);

            Ok(InspectionMirProjection {
                projection_kind,
                detail,
                source_type: InspectionType::from_type(
                    context.semantic_values,
                    context.symbols,
                    projection.source_type(),
                )?,
                result_type: InspectionType::from_type(
                    context.semantic_values,
                    context.symbols,
                    projection.result_type(),
                )?,
            })
        })
        .collect::<Result<_, MirInspectionModelError>>()?;

    Ok(InspectionMirPlace {
        storage: place.storage().slot(),
        r#type: InspectionType::from_type(context.semantic_values, context.symbols, place.ty())?,
        projections,
    })
}

fn projection_kind(projection: &MirProjectionKind, symbols: &SymbolGraph) -> (&'static str, Option<String>) {
    match projection {
        MirProjectionKind::Dereference => ("dereference", None),
        MirProjectionKind::Field(field) => {
            let symbol = match field {
                MirFieldReference::Struct(field) => (*field).into(),
                MirFieldReference::UnionPayload(field) => (*field).into(),
            };

            (
                "field",
                Some(
                    InspectionSymbolIdentity::from_symbol(symbols, symbol)
                        .display_name()
                        .into_owned(),
                ),
            )
        }
        MirProjectionKind::TupleField(ordinal) => ("tuple_field", Some(ordinal.to_string())),
        MirProjectionKind::ElementFromStart(ordinal) => ("element_from_start", Some(ordinal.to_string())),
        MirProjectionKind::ElementFromEnd(ordinal) => ("element_from_end", Some(ordinal.to_string())),
        MirProjectionKind::Index(_) => ("index", None),
        MirProjectionKind::Slice { .. } => ("slice", None),
        MirProjectionKind::Variant(variant) => (
            "variant",
            Some(
                InspectionSymbolIdentity::from_symbol(symbols, (*variant).into())
                    .display_name()
                    .into_owned(),
            ),
        ),
        MirProjectionKind::ActiveUnionPayloadField { field, .. } => (
            "active_union_payload_field",
            Some(
                InspectionSymbolIdentity::from_symbol(symbols, (*field).into())
                    .display_name()
                    .into_owned(),
            ),
        ),
        MirProjectionKind::ActiveUnionPayloadElement { ordinal, .. } => {
            ("active_union_payload_element", Some(ordinal.raw().to_string()))
        }
        MirProjectionKind::NullableValue => ("nullable_value", None),
        MirProjectionKind::OwnedStorage => ("owned_storage", None),
        MirProjectionKind::OwnedTarget => ("owned_target", None),
    }
}
