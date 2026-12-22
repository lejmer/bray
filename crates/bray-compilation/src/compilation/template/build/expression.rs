use crate::fact::FactQueryError;
use bray_binder::BindingQueryContext;
use bray_bound_tree::{
    BoundExpression, BoundExpressionId, BoundReferenceTarget, BoundStructuredExpressionKind, CheckedTemplateInput,
    CheckedTemplateKind, CheckedTemplateNode, CheckedTemplateNodeId, CheckedTemplateOperation, SelectedOperation,
    SemanticSelection,
};
use bray_symbols::{ConstantBinaryOperation, TypeData, TypeId};

use super::context::{SourceTemplateBuilder, incomplete, index};
use crate::compilation::template::control::TemplatePath;

impl<'context, 'compilation, 'unit> SourceTemplateBuilder<'context, 'compilation, 'unit> {
    pub(super) fn pattern_test(
        &mut self,
        expression: &bray_bound_tree::BoundStructuredExpression,
    ) -> Result<CheckedTemplateOperation, FactQueryError> {
        let [subject] = expression.operands() else {
            panic!("checked pattern test has one subject");
        };

        let [pattern] = expression.patterns() else {
            panic!("checked pattern test has one pattern");
        };

        let subject = self.expression(*subject)?;

        self.bind_pattern_value(*pattern, subject)?;

        let value = self.pattern_condition(*pattern, subject)?;

        let target = self.nodes[usize::try_from(value.raw()).expect("checked pattern condition fits host")].ty();

        Ok(CheckedTemplateOperation::Convert { value, target })
    }

    pub(in crate::compilation::template) fn nullable_test(
        &mut self,
        subject: CheckedTemplateNodeId,
        subject_type: TypeId,
        present: bool,
    ) -> Result<CheckedTemplateOperation, FactQueryError> {
        let subject_type = self.context.semantic_values().unborrowed_type(subject_type);
        let term = self.nullable_absence_term(subject_type)?;

        let right = self.push_node(
            CheckedTemplateOperation::Constant { term, usage: Default::default() },
            subject_type,
        );

        Ok(CheckedTemplateOperation::Binary {
            operation: if present {
                ConstantBinaryOperation::NotEqual
            } else {
                ConstantBinaryOperation::Equal
            },
            left: subject,
            right,
        })
    }

    pub(in crate::compilation) fn expression(
        &mut self,
        expression: BoundExpressionId,
    ) -> Result<CheckedTemplateNodeId, FactQueryError> {
        if let Some((_, Some(value))) = self.expression_nodes.get(&expression) {
            return Ok(*value);
        }

        let place = self.place_expression(expression)?;
        let value = self.snapshot(place);

        self.expression_nodes.insert(expression, (place, Some(value)));

        Ok(value)
    }

    pub(in crate::compilation::template) fn snapshot(&mut self, value: CheckedTemplateNodeId) -> CheckedTemplateNodeId {
        let node = &self.nodes[usize::try_from(value.raw()).expect("checked value fits host")];

        if matches!(
            node.operation(),
            CheckedTemplateOperation::Input(_)
                | CheckedTemplateOperation::Project { .. }
                | CheckedTemplateOperation::TupleElement { .. }
                | CheckedTemplateOperation::NullableValue { .. }
                | CheckedTemplateOperation::Target { .. }
                | CheckedTemplateOperation::Index { .. }
                | CheckedTemplateOperation::Convert { .. }
                | CheckedTemplateOperation::Declaration { .. }
                | CheckedTemplateOperation::Temporary(_)
                | CheckedTemplateOperation::Update { .. }
                | CheckedTemplateOperation::StateAfter { .. }
        ) {
            self.push_node(CheckedTemplateOperation::Snapshot { value }, node.ty())
        } else {
            value
        }
    }

    pub(in crate::compilation::template) fn place_expression(
        &mut self,
        expression_id: BoundExpressionId,
    ) -> Result<CheckedTemplateNodeId, FactQueryError> {
        // Consume the owning alias analysis for value reads. An alias binding's initializer
        // is not a new snapshot of the storage reached by subsequent accesses.
        if self.types.expression(expression_id).is_some_and(|ty| {
            !matches!(
                self.context.semantic_values().type_data(ty.ty()),
                bray_symbols::TypeData::Borrow { .. }
            )
        }) {
            let path = self
                .storage
                .node_plans(expression_id.into())
                .filter(|plan| plan.purpose() == bray_bound_tree::StorageAccessPurpose::Read)
                .find_map(|plan| self.access_path(plan.access()));

            if let Some(path) = path
                && let Some(root) = self.current_state(path.root)
            {
                let value = self.project_path(root, &path.projections)?;

                return Ok(value);
            }
        }

        let target = match self.unit.view().expression(expression_id) {
            Some(BoundExpression::Name(name)) => Some(name.target()),
            Some(BoundExpression::PatternReference(reference)) => {
                Some(BoundReferenceTarget::Local(reference.binding().into()))
            }
            _ => None,
        };

        if let Some(target) = target
            && let Some(node) = self.reference_value(target)?
        {
            return Ok(node);
        }

        if let Some((node, _)) = self.expression_nodes.get(&expression_id) {
            return Ok(*node);
        }

        let expression = self
            .unit
            .view()
            .expression(expression_id)
            .ok_or_else(|| incomplete("missing_bound_expression"))?;

        if expression.is_recovered() {
            return Err(incomplete("recovered_bound_expression"));
        }

        let ty = self
            .types
            .expression(expression_id)
            .filter(|result| !result.is_recovered())
            .map(|result| result.ty())
            .ok_or_else(|| incomplete("missing_expression_type"))?;

        let operation = self.operation(expression_id, expression, ty)?;

        let node_ty = match &operation {
            CheckedTemplateOperation::Input(input) => self
                .inputs
                .get(
                    usize::try_from(input.raw())
                        .map_err(|_| incomplete("template input index does not fit the host"))?,
                )
                .map(CheckedTemplateInput::ty)
                .ok_or_else(|| incomplete("missing_template_input"))?,
            CheckedTemplateOperation::Sequence { value, .. } => {
                self.nodes[usize::try_from(value.raw()).expect("checked sequence value fits host")].ty()
            }
            _ => ty,
        };

        let node = self.push_node(operation, node_ty);

        self.sources.resize(self.nodes.len(), expression_id);
        self.expression_nodes.insert(expression_id, (node, None));

        Ok(node)
    }

    pub(in crate::compilation::template) fn converted_expression(
        &mut self,
        expression: BoundExpressionId,
        conversion: &bray_bound_tree::SelectedConversion,
    ) -> Result<CheckedTemplateNodeId, FactQueryError> {
        let value = self.expression(expression)?;

        let target = conversion.target_type();
        let operation = self.conversion_operation(value, conversion)?;
        let node = CheckedTemplateNodeId::new(index(self.nodes.len()));

        self.nodes.push(CheckedTemplateNode::new(operation, target));

        Ok(node)
    }

    pub(in crate::compilation::template) fn operation(
        &mut self,
        expression_id: BoundExpressionId,
        expression: &BoundExpression,
        ty: TypeId,
    ) -> Result<CheckedTemplateOperation, FactQueryError> {
        if let Some(SemanticSelection::Operation(SelectedOperation::Member(target))) =
            self.selections.expression(expression_id)
            && let Some(term) = target.constant_reference()
        {
            return Ok(CheckedTemplateOperation::Constant { term, usage: Default::default() });
        }

        if matches!(
            self.kind,
            CheckedTemplateKind::ConstantCallableBody | CheckedTemplateKind::ConstantDefinition
        ) && matches!(self.context.semantic_values().type_data(ty), TypeData::Callable(_))
        {
            return Ok(self.callable_value(expression_id));
        }

        match expression {
            BoundExpression::Literal(_) => self.literal(expression_id),
            BoundExpression::Name(reference) => self.reference(expression_id, reference.target(), ty),
            BoundExpression::LeadingDotVariant(_) | BoundExpression::UnqualifiedVariant(_) => {
                self.payloadless_variant(expression_id)
            }
            BoundExpression::StructConstruction(_) if self.is_unit(ty) => {
                let value = self.unit_node(ty);

                Ok(CheckedTemplateOperation::Convert { value, target: ty })
            }
            BoundExpression::StructConstruction(_) | BoundExpression::BoxConstruction(_) => {
                let Some(SemanticSelection::Operation(SelectedOperation::Construction(construction))) =
                    self.selections.expression(expression_id)
                else {
                    panic!("checked aggregate construction retains its selection");
                };

                self.construction(construction)
            }
            BoundExpression::PatternReference(_) => {
                let Some(SemanticSelection::Reference(target)) = self.selections.expression(expression_id) else {
                    return Err(incomplete("missing_pattern_reference_selection"));
                };

                self.reference(expression_id, *target, ty)
            }
            BoundExpression::Unary(unary) => self.operator(expression_id, unary.operator(), unary.operands()),
            BoundExpression::Binary(binary)
                if let Some(components) = self.unit.view().complex_literal_components(expression_id) =>
            {
                self.complex_literal(binary.operator(), components, ty)
            }
            BoundExpression::Binary(binary) => self.operator(expression_id, binary.operator(), binary.operands()),
            BoundExpression::Block(block) => {
                let value = self.block_value(block.block(), ty)?;

                Ok(CheckedTemplateOperation::Convert { value, target: ty })
            }
            BoundExpression::For(iteration) => {
                self.iteration_loop(expression_id, iteration.pattern(), iteration.body(), iteration.else_body(), ty)
            }
            BoundExpression::Generator(iteration) => {
                self.iteration_loop(expression_id, iteration.pattern(), iteration.body(), None, ty)
            }
            BoundExpression::ControlTransfer(transfer) => {
                self.control_transfer(transfer)?;

                Ok(CheckedTemplateOperation::Unreachable)
            }
            BoundExpression::Match(matched) => self.match_value(expression_id, matched, ty),
            BoundExpression::Assignment(assignment) => self.assignment(expression_id, assignment, ty),
            BoundExpression::Call(_) => self.call(expression_id),
            BoundExpression::Conversion(conversion) => {
                let value = self.expression(conversion.operand())?;

                let Some(SemanticSelection::Operation(SelectedOperation::Conversion(selected))) =
                    self.selections.expression(expression_id)
                else {
                    return Err(incomplete("missing_conversion_selection"));
                };

                self.conversion_operation(value, selected)
            }
            BoundExpression::Structured(expression) => match expression.kind() {
                BoundStructuredExpressionKind::BooleanAllFold | BoundStructuredExpressionKind::BooleanAnyFold => {
                    self.boolean_fold(expression_id, expression, ty)
                }
                BoundStructuredExpressionKind::While => self.while_loop(expression, ty),
                BoundStructuredExpressionKind::Catch => self.catch(expression, ty),
                BoundStructuredExpressionKind::Loop => self.endless_loop(expression, ty),
                BoundStructuredExpressionKind::ArrayGenerator => self.array_generator(expression_id, expression, ty),
                BoundStructuredExpressionKind::Conditional => self.conditional(expression, ty),
                BoundStructuredExpressionKind::NullablePropagation
                | BoundStructuredExpressionKind::ResultPropagation => self.propagation(expression_id, expression),
                BoundStructuredExpressionKind::Unit => {
                    let value = self.unit_node(ty);

                    Ok(CheckedTemplateOperation::Convert { value, target: ty })
                }
                BoundStructuredExpressionKind::Condition => {
                    let [condition] = expression.operands() else {
                        panic!("checked condition has one Boolean operand");
                    };

                    let node = self.expression(*condition)?;

                    Ok(CheckedTemplateOperation::Sequence { before: node, value: node })
                }
                BoundStructuredExpressionKind::Absence => Ok(CheckedTemplateOperation::Constant {
                    term: self.nullable_absence_term(ty)?,
                    usage: Default::default(),
                }),
                BoundStructuredExpressionKind::PatternTest | BoundStructuredExpressionKind::PatternBinding => {
                    self.pattern_test(expression)
                }
                BoundStructuredExpressionKind::Tuple | BoundStructuredExpressionKind::Range => {
                    Ok(CheckedTemplateOperation::tuple(self.expressions(expression.operands())?))
                }
                BoundStructuredExpressionKind::Array => {
                    Ok(CheckedTemplateOperation::array(self.expressions(expression.operands())?))
                }
                BoundStructuredExpressionKind::RepeatedArray => {
                    let [value] = expression.runtime_operands() else {
                        panic!("checked repetition retains its element");
                    };

                    Ok(CheckedTemplateOperation::RepeatedArray { value: self.expression(*value)? })
                }
                BoundStructuredExpressionKind::Borrow => {
                    let [operand] = expression.operands() else {
                        return Err(incomplete("invalid_borrow_operand_count"));
                    };

                    if let Some(path) = self.borrowed_path(expression_id)? {
                        let (_, value) = self.prepare_state_path(&path)?;

                        return Ok(CheckedTemplateOperation::Sequence { before: value, value });
                    }

                    Ok(CheckedTemplateOperation::Borrow {
                        kind: expression.borrow_kind().ok_or_else(|| incomplete("missing_borrow_kind"))?,
                        operand: self.place_expression(*operand)?,
                    })
                }
                BoundStructuredExpressionKind::ElementIndex | BoundStructuredExpressionKind::SliceIndex => {
                    self.index(expression_id, expression)
                }
                BoundStructuredExpressionKind::TrustBoundary => {
                    let [operand] = expression.operands() else {
                        return Err(incomplete("invalid_trust_boundary_operand_count"));
                    };

                    let node = self.expression(*operand)?;

                    let index = usize::try_from(node.raw())
                        .map_err(|_| incomplete("template node index does not fit the host"))?;

                    let operation = self
                        .nodes
                        .get(index)
                        .map(CheckedTemplateNode::operation)
                        .cloned()
                        .ok_or_else(|| incomplete("missing_trust_boundary_operation"))?;

                    Ok(operation)
                }
                BoundStructuredExpressionKind::Assertion => {
                    let [condition, ..] = expression.operands() else {
                        panic!("checked assertion retains its condition");
                    };

                    let condition = self.expression(*condition)?;
                    let unit = self.unit_node(ty);

                    if !self.kind.is_initializer() {
                        // The body check proved the condition, as it proves that no panic runs.
                        return Ok(CheckedTemplateOperation::Sequence { before: condition, value: unit });
                    }

                    Ok(CheckedTemplateOperation::Conditional {
                        condition,
                        when_true: unit,
                        when_false: self.unreachable_node(ty),
                        state_outputs: Default::default(),
                    })
                }
                BoundStructuredExpressionKind::Panic => {
                    // The evaluation of an initializer reports the panic that it gets to. Any other templated body is
                    // total for valid inputs, so the body check proved that no panic runs.
                    self.path = TemplatePath::Unreachable;

                    Ok(CheckedTemplateOperation::Unreachable)
                }
                _ => Err(incomplete("unsupported_structured_expression")),
            },
            BoundExpression::MemberAccess(member) => {
                if member.selector() == Some(&bray_bound_tree::BoundMemberSelector::Target) {
                    return self.target_selection(member.receiver());
                }

                if let Some(bray_bound_tree::BoundMemberSelector::TupleElement(index)) = member.selector() {
                    return Ok(CheckedTemplateOperation::TupleElement {
                        subject: self.place_expression(member.receiver())?,
                        index: bray_symbols::SymbolOrdinal::new(*index),
                    });
                }

                match self.selections.expression(expression_id) {
                    Some(SemanticSelection::Operation(SelectedOperation::Member(target))) => {
                        Ok(CheckedTemplateOperation::Project {
                            subject: self.place_expression(member.receiver())?,
                            member: target.member(),
                        })
                    }
                    Some(SemanticSelection::Operation(SelectedOperation::Construction(construction))) => {
                        self.construction(construction)
                    }
                    _ => Err(incomplete("invalid_member_access_selection")),
                }
            }
            _ => Err(incomplete("unsupported_template_expression")),
        }
    }
}
