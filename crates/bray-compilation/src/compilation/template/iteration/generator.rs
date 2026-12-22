use bray_binder::BindingQueryContext;
use bray_bound_tree::{
    BoundExpression, BoundExpressionId, BoundStructuredExpression, BoundStructuredExpressionKind,
    CheckedTemplateNodeId, CheckedTemplateOperation, StorageIdentity, StorageIdentityId,
};
use bray_symbols::{ConstantBinaryOperation, SymbolOrdinal, TypeData, TypeId};

use super::super::build::SourceTemplateBuilder;
use crate::fact::FactQueryError;

/// What the yields of a generator update.
#[derive(Clone, Copy)]
pub(in crate::compilation::template) enum GeneratorTarget {
    /// Whether every value and whether some value is true.
    Reductions(StorageIdentityId),
    /// The elements of an array.
    Elements(StorageIdentityId),
}

impl SourceTemplateBuilder<'_, '_, '_> {
    pub(in crate::compilation::template) fn generator_summary(
        &mut self,
        producer: BoundExpressionId,
    ) -> Result<CheckedTemplateNodeId, FactQueryError> {
        if let Some(root) = self.generator_values.get(&producer).copied() {
            return Ok(self.current_state(root).expect("eager generator observation is initialized"));
        }

        let expression = self
            .unit
            .view()
            .expression(producer)
            .expect("checked generator producer exists");

        let BoundExpression::Structured(region) = expression else {
            panic!("generator observation retains its region");
        };

        assert_eq!(region.kind(), BoundStructuredExpressionKind::GeneralGenerator);

        let boolean = self
            .context
            .compilation()
            .target_property_type(bray_target::TargetPropertyKind::ScalarBool)?;

        let pair = self
            .context
            .semantic_values()
            .intern_type(TypeData::Tuple(vec![boolean, boolean].into()))?;

        let every = self.boolean_constant(true)?;
        let some = self.boolean_constant(false)?;
        let initial = self.push_node(CheckedTemplateOperation::tuple([every, some]), pair);

        let root = self.generator_loop(producer, region, initial, GeneratorTarget::Reductions)?;

        self.generator_values.insert(producer, root);

        let summary = self.current_state(root).expect("completed generator retains its reductions");

        let summary = self.materialize(summary);
        let summary = self.record_evaluation(summary);

        self.assign_state(root, summary);

        Ok(summary)
    }

    /// Builds the array that an array generator produces.
    ///
    /// The state while it runs is an array of nullable elements with the number of elements that are present. The body
    /// check proved that the generator produces every element.
    pub(in crate::compilation::template) fn array_generator(
        &mut self,
        id: BoundExpressionId,
        expression: &BoundStructuredExpression,
        ty: TypeId,
    ) -> Result<CheckedTemplateOperation, FactQueryError> {
        let values = self.context.semantic_values();

        let TypeData::Array { element, length } = *values.type_data(ty) else {
            panic!("checked array generator has an array type");
        };

        let slot = values.intern_type(TypeData::Nullable(element))?;
        let slots = values.intern_type(TypeData::Array { element: slot, length })?;

        let count = self
            .context
            .compilation()
            .target_property_type(bray_target::TargetPropertyKind::ScalarUsize)?;

        let state = values.intern_type(TypeData::tuple([slots, count]))?;

        let absent = self.nullable_absence_node(slot)?;
        let empty = self.push_node(CheckedTemplateOperation::RepeatedArray { value: absent }, slots);
        let zero = self.integer_node(count, 0)?;
        let initial = self.push_node(CheckedTemplateOperation::tuple([empty, zero]), state);
        let root = self.generator_loop(id, expression, initial, GeneratorTarget::Elements)?;
        let state = self.current_state(root).expect("completed generator retains its elements");

        let subject = self.push_node(
            CheckedTemplateOperation::TupleElement { subject: state, index: SymbolOrdinal::new(0) },
            slots,
        );

        let subject = self.materialize(subject);
        let slot = self.push_node(CheckedTemplateOperation::ArrayElement { subject }, slot);
        let value = self.push_node(CheckedTemplateOperation::NullableValue { subject: slot }, element);

        Ok(CheckedTemplateOperation::ArrayTransform { subject, element: slot, value })
    }

    /// Runs the iteration of a generator, whose yields update a state that starts as `initial`.
    fn generator_loop(
        &mut self,
        id: BoundExpressionId,
        generator: &BoundStructuredExpression,
        initial: CheckedTemplateNodeId,
        target: fn(StorageIdentityId) -> GeneratorTarget,
    ) -> Result<StorageIdentityId, FactQueryError> {
        let [iteration] = generator.operands() else {
            panic!("generator region retains its sole iteration");
        };

        let BoundExpression::Generator(body) =
            self.unit.view().expression(*iteration).expect("generator iteration exists")
        else {
            panic!("generator region contains its iteration");
        };

        let root = self
            .storage
            .identity_entries()
            .find_map(|(root, identity)| {
                matches!(
                    identity,
                    StorageIdentity::Temporary(owner)
                        | StorageIdentity::Result(bray_bound_tree::AnyBoundNodeId::Expression(owner)) if owner == id
                )
                .then_some(root)
            })
            .expect("checked generator owns its result storage");

        let initial = self.materialize(initial);
        let initial = self.record_evaluation(initial);

        self.introduce_state(root, initial);

        let syntax = generator.origin().source_anchor().syntax();

        assert!(
            self.generator_targets.insert(syntax, target(root)).is_none(),
            "generator region has one active production"
        );

        let unit = self
            .types
            .expression(*iteration)
            .expect("generator iteration retains its unit type")
            .ty();

        let operation = self.iteration_loop(*iteration, body.pattern(), body.body(), None, unit)?;

        self.generator_targets.remove(&syntax);

        let operation = self.push_node(operation, unit);

        self.record_evaluation(operation);

        Ok(root)
    }

    pub(in crate::compilation::template) fn generator_fold(
        &mut self,
        fold: BoundExpressionId,
        producer: BoundExpressionId,
        ty: TypeId,
    ) -> Result<CheckedTemplateOperation, FactQueryError> {
        let summary = self.generator_summary(producer)?;

        let BoundExpression::Structured(expression) =
            self.unit.view().expression(fold).expect("selected generator fold exists")
        else {
            panic!("generator observer is a Boolean fold");
        };

        let ordinal = u32::from(expression.kind() == BoundStructuredExpressionKind::BooleanAnyFold);

        let value = self.push_node(
            CheckedTemplateOperation::TupleElement {
                subject: summary,
                index: SymbolOrdinal::new(ordinal),
            },
            ty,
        );

        Ok(CheckedTemplateOperation::Sequence { before: summary, value })
    }

    pub(in crate::compilation::template) fn generator_yield(
        &mut self,
        target: GeneratorTarget,
        operand: BoundExpressionId,
    ) -> Result<(), FactQueryError> {
        let value = self.expression(operand)?;
        let value = self.materialize(value);
        let value = self.record_evaluation(value);

        match target {
            GeneratorTarget::Reductions(root) => self.reduce_yield(root, value),
            GeneratorTarget::Elements(root) => self.append_yield(root, value),
        }
    }

    fn append_yield(&mut self, root: StorageIdentityId, value: CheckedTemplateNodeId) -> Result<(), FactQueryError> {
        let state = self.current_state(root).expect("yield belongs to its eager generator");
        let ty = self.nodes[usize::try_from(state.raw()).expect("generator state fits host")].ty();

        let TypeData::Tuple(parts) = self.context.semantic_values().type_data(ty) else {
            unreachable!("the state of an array generator is a tuple");
        };

        let (slots, count_type) = (parts[0], parts[1]);

        let TypeData::Array { element: slot, .. } = *self.context.semantic_values().type_data(slots) else {
            unreachable!("the state of an array generator has its elements");
        };

        let elements = self.push_node(
            CheckedTemplateOperation::TupleElement { subject: state, index: SymbolOrdinal::new(0) },
            slots,
        );

        let count = self.push_node(
            CheckedTemplateOperation::TupleElement { subject: state, index: SymbolOrdinal::new(1) },
            count_type,
        );

        let TypeData::Nullable(element) = *self.context.semantic_values().type_data(slot) else {
            unreachable!("an element of an array generator is nullable while the generator runs");
        };

        let value = self.converted(value, element)?;
        let value = self.converted(value, slot)?;

        let component = self.push_node(
            CheckedTemplateOperation::Index { call: None, subject: elements, index: count },
            slot,
        );

        let elements = self.push_node(
            CheckedTemplateOperation::Update {
                subject: elements,
                base: elements,
                component,
                value,
            },
            slots,
        );

        let one = self.integer_node(count_type, 1)?;

        let count = self.push_node(
            CheckedTemplateOperation::Binary {
                operation: ConstantBinaryOperation::Add,
                left: count,
                right: one,
            },
            count_type,
        );

        let updated = self.push_node(CheckedTemplateOperation::tuple([elements, count]), ty);
        let updated = self.materialize(updated);
        let updated = self.record_evaluation(updated);

        self.assign_state(root, updated);

        Ok(())
    }

    fn reduce_yield(&mut self, root: StorageIdentityId, value: CheckedTemplateNodeId) -> Result<(), FactQueryError> {
        let summary = self.current_state(root).expect("yield belongs to its eager generator");

        let pair = self.nodes[usize::try_from(summary.raw()).expect("summary node fits host")].ty();
        let boolean = self.nodes[usize::try_from(value.raw()).expect("yield node fits host")].ty();

        let every = self.push_node(
            CheckedTemplateOperation::TupleElement { subject: summary, index: SymbolOrdinal::new(0) },
            boolean,
        );

        let some = self.push_node(
            CheckedTemplateOperation::TupleElement { subject: summary, index: SymbolOrdinal::new(1) },
            boolean,
        );

        // The yielded expression is evaluated before either reduction, even after a decisive result.
        let every = self.push_node(
            CheckedTemplateOperation::Binary {
                operation: ConstantBinaryOperation::LogicalAnd,
                left: every,
                right: value,
            },
            boolean,
        );

        let some = self.push_node(
            CheckedTemplateOperation::Binary {
                operation: ConstantBinaryOperation::LogicalOr,
                left: some,
                right: value,
            },
            boolean,
        );

        let value = self.push_node(CheckedTemplateOperation::tuple([every, some]), pair);

        let updated = self.push_node(
            CheckedTemplateOperation::Update {
                subject: summary,
                base: summary,
                component: summary,
                value,
            },
            pair,
        );

        let updated = self.record_evaluation(updated);

        self.assign_state(root, updated);

        Ok(())
    }
}
