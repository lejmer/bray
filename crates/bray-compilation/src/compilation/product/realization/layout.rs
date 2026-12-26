use std::collections::BTreeMap;

use bray_checker::ConstantMemoryLayout;
use bray_codegen::{CodegenFieldLayout, CodegenTypeBehavior, CodegenTypeKind, CodegenTypeMapping};
use bray_diagnostics::{DiagnosticBag, DiagnosticResult};
use bray_ir::{MirProjection, MirProjectionKind};
use bray_symbols::TypeId;

use super::super::super::CodegenPreparationError;
use super::super::super::Compilation;
use super::types::CodegenTypeRealization;
use crate::fact::{CancellationToken, FactQueryError};

/// How far one step of a place moves inside the memory of the value that it starts from.
pub(in crate::compilation) struct ProjectedOffset {
    /// The bytes that the step always moves.
    pub(in crate::compilation) fixed: u64,
    /// The bytes that the step moves an unknown number of times in addition.
    pub(in crate::compilation) stride: Option<u64>,
    /// The types whose layouts decide both.
    pub(in crate::compilation) parts: Vec<TypeId>,
}

/// The mapping of a type for the selected target, with the mappings of everything that it contains.
struct PhysicalType {
    ty: TypeId,
    mappings: BTreeMap<TypeId, CodegenTypeMapping>,
}

impl PhysicalType {
    fn mapping(&self) -> &CodegenTypeMapping {
        &self.mappings[&self.ty]
    }

    fn size(&self, part: TypeId) -> u64 {
        self.mappings
            .get(&part)
            .and_then(CodegenTypeMapping::layout)
            .expect("a contained value has a complete layout")
            .size()
    }
}

impl Compilation {
    pub(in crate::compilation) fn constant_memory_layout(
        &self,
        ty: TypeId,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticResult<Option<ConstantMemoryLayout>>, FactQueryError> {
        let physical = self.physical_type(ty, cancellation)?;

        Ok(physical.map(|physical| {
            physical.map(|physical| {
                let mapping = physical.mapping();
                let layout = mapping.layout().expect("checked layout query has a sized or flexible layout");

                let trailing = mapping.behavior().and_then(|behavior| match behavior {
                    CodegenTypeBehavior::FlexibleAggregate { element, offset } => {
                        Some((offset, physical.size(element)))
                    }
                    _ => None,
                });

                (layout, trailing)
            })
        }))
    }

    /// Returns how far a step of a place moves inside the value that it starts from, whose type has no open parts. A type
    /// without a layout on the selected target has none.
    pub(in crate::compilation) fn projected_offset(
        &self,
        projection: &MirProjection,
        cancellation: &CancellationToken,
    ) -> Result<Option<ProjectedOffset>, FactQueryError> {
        let physical = self.physical_type(projection.source_type(), cancellation)?;

        let Some(physical) = physical.value() else {
            return Ok(None);
        };

        let kind = physical.mapping().kind();

        let field = |fields: &[CodegenFieldLayout], selected: Option<&CodegenFieldLayout>| ProjectedOffset {
            fixed: selected.expect("a checked step selects a represented field").offset_bytes(),
            stride: None,
            parts: fields.iter().map(CodegenFieldLayout::ty).collect(),
        };

        let element = |element: TypeId, index: Option<u64>| {
            let stride = physical.size(element);

            ProjectedOffset {
                fixed: index.map_or(0, |index| index * stride),
                stride: index.is_none().then_some(stride),
                parts: vec![element],
            }
        };

        let offset = match (projection.kind(), kind) {
            (MirProjectionKind::Field(reference), CodegenTypeKind::Aggregate(fields)) => {
                field(fields, fields.iter().find(|field| field.reference() == Some(*reference)))
            }
            (
                MirProjectionKind::TupleField(index) | MirProjectionKind::ElementFromStart(index),
                CodegenTypeKind::Aggregate(fields),
            ) => field(fields, fields.get(*index as usize)),
            (MirProjectionKind::NullableValue, CodegenTypeKind::Aggregate(fields)) => field(fields, fields.last()),
            (MirProjectionKind::NullableValue, CodegenTypeKind::Nullable { element: ty, .. }) => element(*ty, Some(0)),
            (
                MirProjectionKind::ActiveUnionPayloadField { variant, .. }
                | MirProjectionKind::ActiveUnionPayloadElement { variant, .. },
                kind,
            ) => {
                let layout = kind
                    .union_variant(*variant)
                    .expect("a checked step selects a represented variant");

                let selected = match projection.kind() {
                    MirProjectionKind::ActiveUnionPayloadField { field, .. } => layout.payload_field(*field),
                    MirProjectionKind::ActiveUnionPayloadElement { ordinal, .. } => layout.payload_element(*ordinal),
                    _ => None,
                };

                field(layout.fields(), selected)
            }
            (MirProjectionKind::ElementFromStart(index), CodegenTypeKind::Array { element: ty, .. }) => {
                element(*ty, Some(u64::from(*index)))
            }
            (MirProjectionKind::ElementFromEnd(index), CodegenTypeKind::Array { element: ty, length }) => {
                element(*ty, Some(length - u64::from(*index) - 1))
            }
            (MirProjectionKind::Index(_), CodegenTypeKind::Array { element: ty, .. }) => element(*ty, None),
            (MirProjectionKind::Slice { start, .. }, CodegenTypeKind::Array { element: ty, .. }) => {
                element(*ty, start.is_none().then_some(0))
            }
            (kind, representation) => {
                panic!("{kind:?} doesn't stay inside a value that is represented as {representation:?}")
            }
        };

        Ok(Some(offset))
    }

    fn physical_type(
        &self,
        ty: TypeId,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticResult<Option<PhysicalType>>, FactQueryError> {
        let target = self.selected_target().codegen_target()?;

        let physical = self.concrete_codegen_type(ty, None, None, cancellation).and_then(|ty| {
            let mut mappings = BTreeMap::new();

            self.codegen_type(ty, &mut CodegenTypeRealization::new(&target, cancellation, &mut mappings))?;

            Ok(PhysicalType { ty, mappings })
        });

        match physical {
            Ok(physical) => Ok(DiagnosticResult::without_diagnostics(Some(physical))),
            Err(CodegenPreparationError::Query(error)) => Err(error),
            Err(CodegenPreparationError::Diagnostics(diagnostics)) => Ok(DiagnosticResult::new(None, diagnostics)),
            Err(CodegenPreparationError::UnsupportedType(_)) => Ok(DiagnosticResult::without_diagnostics(None)),
            Err(CodegenPreparationError::LayoutOverflow(ty)) => {
                let context = self.checker_context(cancellation)?;

                let actual = bray_checker::diagnostic_type(&context, ty).map_err(FactQueryError::from)?;

                let mut diagnostics = DiagnosticBag::new();

                diagnostics.add(
                    bray_diagnostics::Diagnostic::new(
                        bray_diagnostics::DiagnosticKind::CheckingTypeLayoutOverflow,
                        bray_diagnostics::SeverityKind::Error,
                    )
                    .with_arg(bray_diagnostics::DiagnosticArg::actual_type(actual))
                    .with_arg(bray_diagnostics::DiagnosticArg::target_triple(
                        bray_diagnostics::DiagnosticName::of(&target),
                    )),
                );

                Ok(DiagnosticResult::new(None, diagnostics))
            }
            Err(error) => {
                panic!("physical type layout must not require code generation: {error:?}")
            }
        }
    }
}
