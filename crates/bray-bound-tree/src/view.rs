use crate::{
    AnyBoundNodeId, BoundBlock, BoundBlockId, BoundCallableBody, BoundCallableBodyId, BoundCallableBodyKind,
    BoundExpression, BoundExpressionId, BoundPattern, BoundPatternId, BoundTree, BoundTreeBuilder, BoundUnitId,
    BoundUnitKey, BoundUnitKind,
};

/// A read-only view of available bound structure.
///
/// Checker services can inspect available nodes without receiving mutable access to the tree.
#[derive(Clone, Copy, Debug)]
pub struct BoundUnitView<'unit> {
    key: &'unit BoundUnitKey,
    storage: BoundUnitStorageView<'unit>,
}

impl<'unit> BoundUnitView<'unit> {
    pub(crate) const fn building(builder: &'unit BoundTreeBuilder, key: &'unit BoundUnitKey) -> Self {
        Self {
            key,
            storage: BoundUnitStorageView::Building(builder),
        }
    }

    pub(crate) const fn published(tree: &'unit BoundTree, key: &'unit BoundUnitKey) -> Self {
        Self {
            key,
            storage: BoundUnitStorageView::Published(tree),
        }
    }

    /// Returns the compilation-local identity of the bound unit.
    pub const fn unit(self) -> BoundUnitId {
        match self.storage {
            BoundUnitStorageView::Building(builder) => builder.unit(),
            BoundUnitStorageView::Published(tree) => tree.unit(),
        }
    }

    /// Returns the stable semantic key of the bound unit.
    pub const fn key(self) -> &'unit BoundUnitKey {
        self.key
    }

    /// Returns the exact semantic category of the bound unit.
    pub fn kind(self) -> BoundUnitKind {
        self.key.kind()
    }

    /// Returns one committed expression through checked typed access.
    pub fn expression(self, id: BoundExpressionId) -> Option<&'unit BoundExpression> {
        match self.storage {
            BoundUnitStorageView::Building(builder) => builder.expression(id),
            BoundUnitStorageView::Published(tree) => tree.expression(id),
        }
    }

    /// Identifies namespace and type names that qualify paths without producing runtime values.
    pub fn is_compile_time_qualifier(
        self,
        expression: BoundExpressionId,
        selections: Option<&crate::CheckedSemanticSelections>,
    ) -> bool {
        matches!(self.expression(expression).expect("qualifier classification receives a committed expression"),
            BoundExpression::Name(name) if name.target().is_compile_time_qualifier())
            || matches!(selections.and_then(|selections| selections.expression(expression)),
                Some(crate::SemanticSelection::Operation(crate::SelectedOperation::Member(target)))
                    if target.is_type_qualifier())
    }

    /// Returns whether an expression is a prefix `-` applied to a literal, which adapts as a negative literal instead of
    /// negating a value.
    pub fn is_negated_literal(self, id: BoundExpressionId) -> bool {
        let Some(BoundExpression::Unary(unary)) = self.expression(id) else {
            return false;
        };

        unary.operator() == crate::BoundOperator::Subtract
            && matches!(
                unary.operands(),
                [operand] if matches!(self.expression(*operand), Some(BoundExpression::Literal(_)))
            )
    }

    /// Returns the real and imaginary literal operands of a complex literal expression.
    ///
    /// The real literal may have a leading minus. Addition or subtraction supplies the
    /// imaginary sign. Already-typed operands remain ordinary arithmetic expressions.
    pub fn complex_literal_components(self, id: BoundExpressionId) -> Option<[BoundExpressionId; 2]> {
        let BoundExpression::Binary(binary) = self.expression(id)? else {
            return None;
        };

        if !matches!(binary.operator(), crate::BoundOperator::Add | crate::BoundOperator::Subtract) {
            return None;
        }

        let [real, imaginary] = binary.operands() else {
            return None;
        };

        let real_literal = match self.expression(*real)? {
            BoundExpression::Literal(literal) => literal,
            BoundExpression::Unary(unary) if unary.operator() == crate::BoundOperator::Subtract => {
                let [operand] = unary.operands() else {
                    return None;
                };

                let BoundExpression::Literal(literal) = self.expression(*operand)? else {
                    return None;
                };

                literal
            }
            _ => return None,
        };

        let BoundExpression::Literal(imaginary_literal) = self.expression(*imaginary)? else {
            return None;
        };

        (real_literal.kind() == crate::BoundLiteralKind::Real
            && imaginary_literal.kind() == crate::BoundLiteralKind::Imaginary)
            .then_some([*real, *imaginary])
    }

    /// Returns lexical name access for a reference, selection, or construction head.
    ///
    /// Call and aggregate syntax retain the access of their explicit head. Other expressions
    /// provide ordinary definition-site access and do not propagate an acknowledgement.
    pub fn name_access(self, mut expression: BoundExpressionId) -> Option<bray_symbols::NameAccess> {
        loop {
            match self.expression(expression)? {
                BoundExpression::Name(name) => return Some(name.name_access()),
                BoundExpression::MemberAccess(member) => return Some(member.name_access()),
                BoundExpression::TraitQualifiedMember(member) => return Some(member.name_access()),
                BoundExpression::Call(call) => expression = call.callee(),
                BoundExpression::StructConstruction(construction) => {
                    let Some(head) = construction.head() else {
                        return Some(bray_symbols::NameAccess::Local);
                    };

                    expression = head;
                }
                _ => return Some(bray_symbols::NameAccess::Local),
            }
        }
    }

    /// Returns the direct expression parent of one committed expression, when present.
    pub fn expression_parent(self, id: BoundExpressionId) -> Option<BoundExpressionId> {
        match self.storage {
            BoundUnitStorageView::Building(builder) => builder.expression_parent(id),
            BoundUnitStorageView::Published(tree) => tree.expression_parent(id),
        }
    }

    /// Whether a call calls this expression.
    pub fn is_callee(self, id: BoundExpressionId) -> bool {
        self.expression_parent(id)
            .and_then(|parent| self.expression(parent))
            .is_some_and(|parent| matches!(parent, BoundExpression::Call(call) if call.callee() == id))
    }

    /// Returns one committed pattern through checked typed access.
    pub fn pattern(self, id: BoundPatternId) -> Option<&'unit BoundPattern> {
        match self.storage {
            BoundUnitStorageView::Building(builder) => builder.pattern(id),
            BoundUnitStorageView::Published(tree) => tree.pattern(id),
        }
    }

    /// Returns one committed block through checked typed access.
    pub fn block(self, id: BoundBlockId) -> Option<&'unit BoundBlock> {
        match self.storage {
            BoundUnitStorageView::Building(builder) => builder.block(id),
            BoundUnitStorageView::Published(tree) => tree.block(id),
        }
    }

    /// Returns one committed callable body through checked typed access.
    pub fn callable_body(self, id: BoundCallableBodyId) -> Option<&'unit BoundCallableBody> {
        match self.storage {
            BoundUnitStorageView::Building(builder) => builder.callable_body(id),
            BoundUnitStorageView::Published(tree) => tree.callable_body(id),
        }
    }

    /// Returns whether a substantial node retains semantic recovery state.
    ///
    /// Returns `None` for a foreign or missing node ID.
    pub fn node_is_recovered(self, id: AnyBoundNodeId) -> Option<bool> {
        match id {
            AnyBoundNodeId::Expression(id) => self.expression(id).map(BoundExpression::is_recovered),
            AnyBoundNodeId::Pattern(id) => self.pattern(id).map(BoundPattern::is_recovered),
            AnyBoundNodeId::Block(id) => self.block(id).map(BoundBlock::is_recovered),
            AnyBoundNodeId::CallableBody(id) => self
                .callable_body(id)
                .map(|body| matches!(body.kind(), BoundCallableBodyKind::Error(_))),
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum BoundUnitStorageView<'unit> {
    Building(&'unit BoundTreeBuilder),
    Published(&'unit BoundTree),
}

#[cfg(test)]
mod tests {
    use bray_declarations::DeclarationId;
    use bray_symbols::{ModulePathKey, PackageIdentity, SymbolKey, SymbolKind, SymbolRootKey};

    use crate::test_support::{error_expression, source_anchor};
    use crate::{BoundTreeBuilder, BoundUnitId, BoundUnitKey, BoundUnitKind};

    #[test]
    fn views_read_committed_builder_nodes_without_mutation_access() {
        let key = callable_body_key();

        let mut builder = BoundTreeBuilder::new(BoundUnitId::new(7));

        let expression = error_expression();

        let Ok(expression) = builder.push_expression(expression) else {
            panic!("one test expression must fit in the empty arena");
        };

        let view = builder.view(&key);

        assert_eq!(view.unit(), BoundUnitId::new(7));
        assert!(std::ptr::eq(view.key(), &key));
        assert_eq!(view.kind(), BoundUnitKind::CallableBody);
        assert!(view.expression(expression).is_some());
    }

    #[test]
    fn views_use_the_same_checked_access_after_publication() {
        let key = callable_body_key();

        let mut builder = BoundTreeBuilder::new(BoundUnitId::new(7));

        let Ok(expression) = builder.push_expression(error_expression()) else {
            panic!("one test expression must fit in the empty arena");
        };

        let tree = builder.finish();
        let view = tree.view(&key);

        assert!(view.expression(expression).is_some());

        assert!(view.node_is_recovered(expression.into()).is_some_and(|value| value));
    }

    #[test]
    fn views_are_send_and_sync() {
        fn assert_send_sync<T: Send + Sync>() {}

        assert_send_sync::<crate::BoundUnitView<'static>>();
    }

    fn callable_body_key() -> BoundUnitKey {
        let Some(package) = PackageIdentity::try_new("example.package") else {
            panic!("test package identity is non-empty");
        };

        let Ok(path) = ModulePathKey::try_new(["example"]) else {
            panic!("test module path is non-empty");
        };

        let module = SymbolKey::module(SymbolRootKey::Package(package), path);

        let Some(owner) = SymbolKey::source_declaration(module, SymbolKind::Function, DeclarationId::new(0)) else {
            panic!("functions can own source declarations");
        };

        let Some(key) = BoundUnitKey::callable_body(owner, source_anchor()) else {
            panic!("functions can own callable bodies");
        };

        key
    }
}
