use bray_binder::BindingQueryContext;
use bray_bound_tree::{
    CheckedTemplateDispatch, CheckedTemplateNodeId, CheckedTemplateOperation, ConversionTarget, SelectedConversion,
};

use bray_symbols::{BorrowKind, TypeData, TypeId};

use super::build::SourceTemplateBuilder;
use crate::fact::FactQueryError;

impl SourceTemplateBuilder<'_, '_, '_> {
    /// Returns a shared borrow of what a mutable borrow leads to, or the value there, when `ty` doesn't take the mutable
    /// borrow itself.
    pub(super) fn shared_when_needed(
        &mut self,
        value: CheckedTemplateNodeId,
        ty: TypeId,
    ) -> Result<CheckedTemplateNodeId, FactQueryError> {
        let values = self.context.semantic_values();

        let ty = match values.type_data(ty) {
            TypeData::Nullable(ty) => *ty,
            _ => ty,
        };

        let TypeData::Borrow { kind: BorrowKind::Mutable, target } = *values.type_data(self.node_type(value)) else {
            return Ok(value);
        };

        match *values.type_data(ty) {
            _ if !self.kind.runs_code() => Ok(value),
            TypeData::Borrow { kind: BorrowKind::Mutable, .. } => Ok(value),
            TypeData::Borrow { kind: BorrowKind::Shared, .. } => {
                let operand = self.load(value);
                let ty = values.intern_type(TypeData::Borrow { kind: BorrowKind::Shared, target })?;

                Ok(self.push_node(CheckedTemplateOperation::Borrow { kind: BorrowKind::Shared, operand }, ty))
            }
            _ => self.reached_value(value, ty),
        }
    }

    pub(super) fn conversion_operation(
        &mut self,
        value: CheckedTemplateNodeId,
        conversion: &SelectedConversion,
    ) -> Result<CheckedTemplateOperation, FactQueryError> {
        let (callable, dispatch) = match conversion.target() {
            ConversionTarget::Composite(children) => {
                return self.composite_conversion(value, conversion, children);
            }
            ConversionTarget::Trait { fulfillment, witness, .. } => {
                let (implementation, substitution) = self.implementation_reference(*witness);

                (
                    *fulfillment,
                    CheckedTemplateDispatch::Implementation(implementation, substitution),
                )
            }
            ConversionTarget::TraitConstraint { member, requirement } => {
                (*member, CheckedTemplateDispatch::Requirement(*requirement))
            }
            ConversionTarget::Identity
            | ConversionTarget::CallableContract
            | ConversionTarget::NullablePresent
            | ConversionTarget::BuiltInScalar
            | ConversionTarget::CVariadicPromotion => {
                let value = self.shared_when_needed(value, conversion.target_type())?;

                return Ok(CheckedTemplateOperation::Convert { value, target: conversion.target_type() });
            }
        };

        let (callable, substitution) = (callable.definition().symbol(), callable.substitution());

        let call = CheckedTemplateOperation::call(callable, substitution, [value], Some(dispatch));

        self.called(call, conversion.target_type())
    }

    fn composite_conversion(
        &mut self,
        value: CheckedTemplateNodeId,
        conversion: &SelectedConversion,
        children: &[SelectedConversion],
    ) -> Result<CheckedTemplateOperation, FactQueryError> {
        match self.context.semantic_values().type_data(conversion.source_type()) {
            bray_symbols::TypeData::Tuple(elements) => {
                assert_eq!(
                    elements.len(),
                    children.len(),
                    "selected tuple conversion has one plan per component"
                );

                let mut converted = Vec::with_capacity(children.len());

                for (ordinal, child) in children.iter().enumerate() {
                    let element = self.push_node(
                        CheckedTemplateOperation::TupleElement {
                            subject: value,
                            index: bray_symbols::SymbolOrdinal::new(super::build::index(ordinal)),
                        },
                        child.source_type(),
                    );

                    let operation = self.conversion_operation(element, child)?;

                    converted.push(self.push_node(operation, child.target_type()));
                }

                let tuple = self.context.semantic_values().intern_type(bray_symbols::TypeData::tuple(
                    children.iter().map(SelectedConversion::target_type),
                ))?;

                let value = self.push_node(CheckedTemplateOperation::Tuple(converted.into()), tuple);

                Ok(CheckedTemplateOperation::Convert { value, target: conversion.target_type() })
            }
            bray_symbols::TypeData::Nullable(_) => {
                let [child] = children else {
                    panic!("selected nullable conversion has one payload plan");
                };

                let boolean = self
                    .context
                    .compilation()
                    .target_property_type(bray_target::TargetPropertyKind::ScalarBool)?;

                let test = self.nullable_test(value, conversion.source_type(), true)?;
                let condition = self.push_node(test, boolean);

                let present =
                    self.push_node(CheckedTemplateOperation::NullableValue { subject: value }, child.source_type());

                let operation = self.conversion_operation(present, child)?;
                let present = self.push_node(operation, child.target_type());

                let present = self.push_node(
                    CheckedTemplateOperation::Convert { value: present, target: conversion.target_type() },
                    conversion.target_type(),
                );

                let absent = self.nullable_absence_term(conversion.target_type())?;

                let absent = self.push_node(
                    CheckedTemplateOperation::Constant { term: absent, usage: Default::default() },
                    conversion.target_type(),
                );

                Ok(CheckedTemplateOperation::Conditional {
                    condition,
                    when_true: present,
                    when_false: absent,
                    state_outputs: Default::default(),
                })
            }
            bray_symbols::TypeData::Array { .. } => {
                let [child] = children else {
                    panic!("selected array conversion has one element plan");
                };

                let element =
                    self.push_node(CheckedTemplateOperation::ArrayElement { subject: value }, child.source_type());

                let operation = self.conversion_operation(element, child)?;
                let converted = self.push_node(operation, child.target_type());

                Ok(CheckedTemplateOperation::ArrayTransform { subject: value, element, value: converted })
            }
            _ => panic!("checked composite conversion retains an aggregate source shape"),
        }
    }
}
