use bray_binder::BindingQueryContext;
use bray_bound_tree::{
    CheckedTemplateNode, CheckedTemplateNodeId, CheckedTemplateOperation, CheckedTemplateShortCircuitKind,
};
use bray_compiler_known::IntegerRepresentation;
use bray_symbols::{ConstantBinaryOperation, ConstantTermData, ConstantValueKind};

use super::context::{SourceTemplateBuilder, index};
use crate::compilation::template::control::TemplatePath;

impl SourceTemplateBuilder<'_, '_, '_> {
    /// Gives an unsigned shift or power count the width of the bound that the conditions on the current path give it.
    ///
    /// Native realization computes exact integers. Without a bound, the result must be as wide as the count's type
    /// allows, as in `count <= 2 && base ** count == base`.
    pub(super) fn bounded_count(&mut self, count: CheckedTemplateNodeId) -> CheckedTemplateNodeId {
        let TemplatePath::When(condition) = self.path else {
            return count;
        };

        let ty = self.node(count).ty();

        let unsigned = matches!(
            self.context
                .compilation()
                .available_compiler_known_symbols()
                .type_representation(self.context.semantic_values(), ty)
                .and_then(|representation| representation.integer_representation()),
            Some(IntegerRepresentation::Unsigned(_) | IntegerRepresentation::TargetUnsigned)
        );

        let Some(maximum) = unsigned.then(|| self.guarded_maximum(condition, count)).flatten() else {
            return count;
        };

        let bits = u8::try_from((u64::BITS - maximum.leading_zeros()).max(1)).expect("u64 width fits u8");
        let bounded = CheckedTemplateNodeId::new(index(self.nodes.len()));

        // An unchanged type would make `push_node` drop the conversion that carries the width.
        self.nodes.push(
            CheckedTemplateNode::new(CheckedTemplateOperation::Convert { value: count, target: ty }, ty)
                .with_unsigned_integer_bits(std::num::NonZeroU8::new(bits)),
        );

        bounded
    }

    /// Returns the smallest upper bound that `condition` gives `value` through comparisons with integer constants.
    fn guarded_maximum(&self, condition: CheckedTemplateNodeId, value: CheckedTemplateNodeId) -> Option<u64> {
        use ConstantBinaryOperation as Operation;

        match self.node(condition).operation() {
            CheckedTemplateOperation::ShortCircuit {
                kind: CheckedTemplateShortCircuitKind::And,
                left,
                right,
            } => match (self.guarded_maximum(*left, value), self.guarded_maximum(*right, value)) {
                (Some(left), Some(right)) => Some(left.min(right)),
                (left, right) => left.or(right),
            },
            CheckedTemplateOperation::Binary { operation, left, right } => {
                let is_value = |node| self.unconverted(node) == self.unconverted(value);

                match operation {
                    Operation::LessOrEqual if is_value(*left) => self.integer_constant(*right),
                    Operation::Less if is_value(*left) => self.integer_constant(*right)?.checked_sub(1),
                    Operation::GreaterOrEqual if is_value(*right) => self.integer_constant(*left),
                    Operation::Greater if is_value(*right) => self.integer_constant(*left)?.checked_sub(1),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    fn integer_constant(&self, node: CheckedTemplateNodeId) -> Option<u64> {
        let CheckedTemplateOperation::Constant { term, .. } = self.node(self.unconverted(node)).operation() else {
            return None;
        };

        let values = self.context.semantic_values();

        let ConstantTermData::Value(value) = values.constant_term_data(*term) else {
            return None;
        };

        let ConstantValueKind::Integer(integer) = values.constant_value_data(*value).kind() else {
            return None;
        };

        integer.to_u64()
    }

    /// Returns the node whose value `node` has, looking through conversions and snapshots of one node.
    fn unconverted(&self, mut node: CheckedTemplateNodeId) -> CheckedTemplateNodeId {
        while let CheckedTemplateOperation::Convert { value, .. } | CheckedTemplateOperation::Snapshot { value } =
            self.node(node).operation()
        {
            node = *value;
        }

        node
    }

    pub(in crate::compilation::template) fn node(&self, node: CheckedTemplateNodeId) -> &CheckedTemplateNode {
        &self.nodes[usize::try_from(node.raw()).expect("checked template node fits host")]
    }
}
