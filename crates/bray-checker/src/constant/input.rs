use std::collections::BTreeMap;

use bray_bound_tree::{
    BoundExpressionId, CheckedExpressionSemantics, CheckedExpressionTypes, CheckedSemanticSelections,
};
use bray_source::SourceSpan;
use bray_symbols::{ConstantTermId, ConstantValueId, TypeId};

use super::{ConstantCallResolver, ConstantEvaluationLimits, EvaluatedConstantCall};

/// The caller-resolved result of one constant reference dependency.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum ConstantReferenceResolution {
    /// The referenced constant instance evaluated successfully.
    Value(ConstantValueId),
    /// The referenced constant evaluated with transitive deterministic work usage.
    Evaluated(EvaluatedConstantCall),
    /// The reference remains a checked symbolic constant term.
    Term(ConstantTermId),
    /// Constant evaluation reached a cycle, retaining the referenced definition when source-owned.
    Cycle {
        /// The declaration that closed the cycle when it has a source location.
        definition: Option<SourceSpan>,
    },
    /// The reference is not permitted by this constant-evaluation context.
    Invalid,
}

/// Checked semantic inputs for one constant-expression checking or evaluation request.
pub struct ConstantTermInput<'input, Upstream = std::convert::Infallible> {
    expression_types: &'input CheckedExpressionTypes,
    semantic_selections: &'input CheckedSemanticSelections,
    root: Option<BoundExpressionId>,
    references: BTreeMap<BoundExpressionId, ConstantTermId>,
    call_resolver: Option<&'input dyn ConstantCallResolver<UpstreamError = Upstream>>,
    result_type: Option<TypeId>,
    is_definition: bool,
    limits: ConstantEvaluationLimits,
}

impl<'input, Upstream> ConstantTermInput<'input, Upstream> {
    /// Creates an expression-rooted input from one semantic snapshot and its resolved dependencies.
    pub fn for_expression(
        semantics: &'input CheckedExpressionSemantics,
        root: BoundExpressionId,
        references: impl IntoIterator<Item = (BoundExpressionId, ConstantTermId)>,
        resolver: &'input dyn ConstantCallResolver<UpstreamError = Upstream>,
    ) -> Self {
        Self::new(semantics.types(), semantics.selections())
            .with_root(root)
            .with_references(references)
            .with_call_resolver(resolver)
    }

    /// Creates an evaluation input with the standard deterministic limits.
    pub fn new(
        expression_types: &'input CheckedExpressionTypes,
        semantic_selections: &'input CheckedSemanticSelections,
    ) -> Self {
        Self {
            expression_types,
            semantic_selections,
            root: None,
            references: BTreeMap::new(),
            call_resolver: None,
            result_type: None,
            is_definition: false,
            limits: ConstantEvaluationLimits::default(),
        }
    }

    /// Selects one expression inside the checked unit as the evaluation root.
    pub const fn with_root(mut self, root: BoundExpressionId) -> Self {
        self.root = Some(root);

        self
    }

    /// Supplies the demand-driven dependency boundary for selected constant calls.
    pub const fn with_call_resolver(
        mut self,
        resolver: &'input dyn ConstantCallResolver<UpstreamError = Upstream>,
    ) -> Self {
        self.call_resolver = Some(resolver);

        self
    }

    /// Supplies the type that receives the value, such as a nullable type for an expression of its contained type.
    pub const fn with_result_type(mut self, ty: TypeId) -> Self {
        self.result_type = Some(ty);

        self
    }

    /// Requires every produced value to be freely materializable.
    pub const fn for_definition(mut self) -> Self {
        self.is_definition = true;

        self
    }

    /// Supplies the terms of the constants that the expression names. A name without a term is not a constant.
    pub fn with_references(
        mut self,
        references: impl IntoIterator<Item = (BoundExpressionId, ConstantTermId)>,
    ) -> Self {
        for (expression, term) in references {
            let previous = self.references.insert(expression, term);

            assert!(
                previous.is_none_or(|previous| previous == term),
                "constant reference {expression:?} must have one term"
            );
        }

        self
    }

    /// Uses explicit deterministic resource limits for this evaluation.
    pub const fn with_limits(mut self, limits: ConstantEvaluationLimits) -> Self {
        self.limits = limits;

        self
    }

    /// Returns the complete checked expression types used by evaluation.
    pub const fn expression_types(&self) -> &CheckedExpressionTypes {
        self.expression_types
    }

    /// Returns the complete checked operations used by evaluation.
    pub const fn semantic_selections(&self) -> &CheckedSemanticSelections {
        self.semantic_selections
    }

    pub(crate) const fn root(&self) -> Option<BoundExpressionId> {
        self.root
    }

    pub(crate) fn reference(&self, expression: BoundExpressionId) -> Option<ConstantTermId> {
        self.references.get(&expression).copied()
    }

    pub(crate) const fn call_resolver(&self) -> Option<&dyn ConstantCallResolver<UpstreamError = Upstream>> {
        self.call_resolver
    }

    pub(crate) const fn result_type(&self) -> Option<TypeId> {
        self.result_type
    }

    pub(crate) const fn is_definition(&self) -> bool {
        self.is_definition
    }

    /// Returns the deterministic resource limits for this request.
    pub const fn limits(&self) -> ConstantEvaluationLimits {
        self.limits
    }
}
