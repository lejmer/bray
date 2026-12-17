use bray_bound_tree::BoundUnitKey;

use crate::compilation::Compilation;
use crate::fact::FactQueryError;

impl Compilation {
    pub(in crate::compilation) fn trusted_predicate_producer(
        &self,
        key: &BoundUnitKey,
    ) -> Result<bool, FactQueryError> {
        let syntax = self.execution_declaration_node(key.source().syntax())?;
        let mut trusted = false;

        bray_syntax::walk_direct_child_nodes(&syntax, |node| {
            if node.kind().is_callable_modifiers() {
                trusted |= node
                    .tokens()
                    .any(|token| token.kind() == bray_syntax::SyntaxKind::TrustedKeyword);
            }

            bray_syntax::SyntaxWalkControl::SkipChildren
        });

        Ok(trusted)
    }
}
