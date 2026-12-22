use crate::compilation::binder::CompilationBindingContext;
use crate::fact::FactQueryError;
use bray_binder::BindingQueryContext;
use bray_bound_tree::{
    BoundExpressionId, BoundReferenceTarget, BoundUnit, CheckedExpressionTypes, CheckedLiteralValues,
    CheckedSemanticSelections, CheckedTemplate, CheckedTemplateBehavior, CheckedTemplateInput, CheckedTemplateInputId,
    CheckedTemplateInputKind, CheckedTemplateKind, CheckedTemplateNode, CheckedTemplateNodeId,
    CheckedTemplateOperation,
};
use bray_declarations::SyntaxAnchor;
use bray_diagnostics::{DiagnosticBag, DiagnosticResult};
use bray_source::SourceSpan;
use bray_symbols::TypeId;
use std::collections::BTreeMap;

use crate::compilation::template::state::StateOwner;

pub(in crate::compilation) struct SourceTemplateInput {
    pub(in crate::compilation::template) kind: CheckedTemplateInputKind,
    pub(in crate::compilation) target: Option<BoundReferenceTarget>,
    pub(in crate::compilation) ty: TypeId,
}

impl SourceTemplateInput {
    pub(in crate::compilation) const fn new(
        kind: CheckedTemplateInputKind,
        target: Option<BoundReferenceTarget>,
        ty: TypeId,
    ) -> Self {
        Self { kind, target, ty }
    }
}

pub(in crate::compilation) struct SourceTemplateRequest<'a> {
    pub(in crate::compilation) kind: CheckedTemplateKind,
    pub(in crate::compilation) unit: &'a BoundUnit,
    pub(in crate::compilation) patterns: &'a bray_bound_tree::CheckedPatterns,
    pub(in crate::compilation) types: &'a CheckedExpressionTypes,
    pub(in crate::compilation) selections: &'a CheckedSemanticSelections,
    pub(in crate::compilation) literals: &'a CheckedLiteralValues,
    pub(in crate::compilation) storage: &'a bray_bound_tree::StoragePlan,
    pub(in crate::compilation) expression: SyntaxAnchor,
    /// The type that receives the value of an initializer.
    pub(in crate::compilation) declared_type: Option<bray_symbols::TypeId>,
    pub(in crate::compilation) inputs: Vec<SourceTemplateInput>,
    pub(in crate::compilation) behavior: CheckedTemplateBehavior,
}

/// A template that this package builds from source code.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(in crate::compilation) struct SourceTemplate {
    pub(in crate::compilation) template: CheckedTemplate,
    /// The code that each node comes from.
    pub(in crate::compilation) sources: Box<[SourceSpan]>,
}

/// Builds the template that `request` describes, or reports why the expression has no constant value.
pub(in crate::compilation) fn build_source_template(
    context: &CompilationBindingContext<'_>,
    request: SourceTemplateRequest,
) -> Result<DiagnosticResult<Option<SourceTemplate>>, FactQueryError> {
    let checker_context = context
        .compilation()
        .checker_context_for(request.unit.key(), context.cancellation())?;

    let semantic_context = bray_checker::semantic_unit_context(checker_context.symbols(), request.unit);

    let checker = bray_checker::CheckerUnitView::new(request.unit, &semantic_context, &checker_context);

    let mut builder = SourceTemplateBuilder::new(context, &request, checker)?;

    let result = if let bray_bound_tree::BoundUnitRoot::CallableBody { body, .. }
    | bray_bound_tree::BoundUnitRoot::AnonymousCallable { body, .. } = request.unit.root()
    {
        let body = request
            .unit
            .view()
            .callable_body(body)
            .expect("checked callable retains its body");

        let bray_bound_tree::BoundCallableBodyKind::Block(block) = body.kind() else {
            panic!("checked const-callable body is not recovered");
        };

        let result = request
            .types
            .callable_result_type()
            .expect("checked callable retains its result type");

        builder.callable_body(block, result)?
    } else {
        let root = request.unit.declaration_expression(request.expression).unwrap_or_else(|| {
            panic!(
                "checked source template {:?} retains expression {:?}",
                request.kind, request.expression
            )
        });

        // A contract assertion means its condition wherever the contract is evaluated.
        let root = match request.unit.view().expression(root) {
            Some(bray_bound_tree::BoundExpression::Structured(assertion))
                if request.kind == CheckedTemplateKind::CallableContract
                    && assertion.kind() == bray_bound_tree::BoundStructuredExpressionKind::Assertion =>
            {
                assertion.operands()[0]
            }
            _ => root,
        };

        let result_type = request.declared_type.unwrap_or_else(|| {
            request
                .types
                .expression(root)
                .expect("checked template root retains its type")
                .ty()
        });

        let region = crate::compilation::template::control::ExitTarget::Boundary(
            bray_bound_tree::SelectedPropagationBoundary::Callable,
        );

        builder.open_region(region, result_type);

        let result = builder.expression(root)?;
        let result = builder.converted(result, result_type)?;

        builder.finish_exit(region, result)?
    };

    assert!(
        builder.exits.is_empty(),
        "checked template resolves every selected value boundary"
    );

    if builder.diagnostics.has_errors() {
        return Ok(DiagnosticResult::new(None, builder.diagnostics));
    }

    let whole = SourceSpan::new(request.expression.source_id(), request.expression.range());

    let mut sources = builder
        .sources
        .iter()
        .map(|expression| {
            let expression = builder
                .unit
                .view()
                .expression(*expression)
                .expect("a template node comes from an expression of its unit");

            builder.checker.source(expression.origin().source_anchor()).span()
        })
        .collect::<Vec<_>>();

    sources.resize(builder.nodes.len(), whole);

    let diagnostics = std::mem::take(&mut builder.diagnostics);
    let template = builder.finish(result, request.behavior, &mut sources);

    let template = SourceTemplate { template, sources: sources.into() };

    Ok(DiagnosticResult::new(Some(template), diagnostics))
}

pub(in crate::compilation) struct SourceTemplateBuilder<'context, 'compilation, 'unit> {
    pub(in crate::compilation::template) context: &'context CompilationBindingContext<'compilation>,
    pub(in crate::compilation::template) unit: &'unit BoundUnit,
    pub(in crate::compilation::template) kind: CheckedTemplateKind,
    pub(in crate::compilation::template) checker:
        bray_checker::CheckerUnitView<'context, crate::compilation::checker::CompilationCheckerContext<'compilation>>,
    pub(in crate::compilation::template) patterns: &'unit bray_bound_tree::CheckedPatterns,
    pub(in crate::compilation::template) types: &'unit CheckedExpressionTypes,
    pub(in crate::compilation) selections: &'unit CheckedSemanticSelections,
    pub(super) literals: &'unit CheckedLiteralValues,
    pub(in crate::compilation::template) storage: &'unit bray_bound_tree::StoragePlan,
    pub(in crate::compilation::template) inputs: Vec<CheckedTemplateInput>,
    pub(in crate::compilation::template) input_ids: BTreeMap<BoundReferenceTarget, CheckedTemplateInputId>,
    pub(in crate::compilation::template) nodes: Vec<CheckedTemplateNode>,
    /// The innermost expression that each node comes from. The nodes that no expression has completed yet are missing.
    pub(super) sources: Vec<BoundExpressionId>,
    pub(in crate::compilation::template) temporaries: Vec<bray_bound_tree::CheckedTemplateTemporary>,
    pub(super) expression_nodes: BTreeMap<BoundExpressionId, (CheckedTemplateNodeId, Option<CheckedTemplateNodeId>)>,
    pub(in crate::compilation::template) bindings: BTreeMap<BoundReferenceTarget, CheckedTemplateNodeId>,
    /// The variables that a mutable borrow names somewhere in the code.
    pub(in crate::compilation::template) borrowed: std::collections::BTreeSet<bray_bound_tree::StorageIdentityId>,
    /// The mutable borrow of each variable that has a place in memory.
    pub(in crate::compilation::template) places: BTreeMap<bray_bound_tree::StorageIdentityId, CheckedTemplateNodeId>,
    /// The number of variables that this template has in memory.
    pub(in crate::compilation::template) cells: u32,
    pub(in crate::compilation::template) state_values: BTreeMap<super::super::state::StateOwner, CheckedTemplateNodeId>,
    pub(in crate::compilation::template) state_changes: Vec<super::super::state::StateChange>,
    pub(in crate::compilation::template) loops: Vec<super::super::iteration::LoopScope>,
    pub(in crate::compilation::template) path: super::super::control::TemplatePath,
    pub(in crate::compilation::template) evaluation: Option<CheckedTemplateNodeId>,
    pub(in crate::compilation::template) regions:
        BTreeMap<super::super::control::ExitTarget, super::super::control::RegionStart>,
    /// The exits recorded so far, in source order, that leave a region which is still open.
    pub(in crate::compilation::template) exits: Vec<super::super::control::TemplateExit>,
    pub(in crate::compilation::template) diagnostics: DiagnosticBag,
    pub(in crate::compilation::template) generator_observations: bray_bound_tree::GeneratorObservations,
    pub(in crate::compilation::template) generator_values:
        BTreeMap<BoundExpressionId, bray_bound_tree::StorageIdentityId>,
    pub(in crate::compilation::template) generator_targets:
        BTreeMap<SyntaxAnchor, super::super::iteration::GeneratorTarget>,
    pub(in crate::compilation::template) pattern_values:
        BTreeMap<bray_bound_tree::BoundPatternId, CheckedTemplateNodeId>,
}

impl<'context, 'compilation, 'unit> SourceTemplateBuilder<'context, 'compilation, 'unit> {
    pub(super) fn new(
        context: &'context CompilationBindingContext<'compilation>,
        request: &SourceTemplateRequest<'unit>,
        checker: bray_checker::CheckerUnitView<
            'context,
            crate::compilation::checker::CompilationCheckerContext<'compilation>,
        >,
    ) -> Result<Self, FactQueryError> {
        let mut inputs = Vec::with_capacity(request.inputs.len());
        let mut input_ids = BTreeMap::new();
        let mut nodes = Vec::new();
        let bindings = BTreeMap::new();
        let mut variables = Vec::new();

        for input in &request.inputs {
            let id = CheckedTemplateInputId::new(index(inputs.len()));

            if let Some(target) = input.target
                && input_ids.insert(target, id).is_some()
            {
                return Err(incomplete("duplicate_template_input_target"));
            }

            let binding = input
                .target
                .and_then(bray_bound_tree::StorageBindingTarget::from_reference_target)
                .and_then(|target| request.storage.binding(target));

            let ty = if request.kind.runs_code() && input.kind == CheckedTemplateInputKind::Receiver {
                receiver_type(context, request.storage, input.ty, binding)?
            } else {
                input.ty
            };

            let root = binding.and_then(|binding| match binding {
                bray_bound_tree::StorageBinding::Identity(root) => Some(root),
                bray_bound_tree::StorageBinding::Access(access) => request.storage.root_identity(access),
            });

            if let Some(root) = root {
                let value = CheckedTemplateNodeId::new(index(nodes.len()));

                nodes.push(CheckedTemplateNode::new(CheckedTemplateOperation::Input(id), ty));
                variables.push((root, value));
            }

            inputs.push(CheckedTemplateInput::new(input.kind.clone(), ty));
        }

        let generator_observations = context
            .compilation()
            .generator_observations(request.unit.key(), context.cancellation())?;

        let mut builder = Self {
            generator_observations,
            generator_values: BTreeMap::new(),
            generator_targets: BTreeMap::new(),
            context,
            unit: request.unit,
            kind: request.kind,
            checker,
            patterns: request.patterns,
            types: request.types,
            selections: request.selections,
            literals: request.literals,
            storage: request.storage,
            inputs,
            input_ids,
            nodes,
            sources: Vec::new(),
            temporaries: Vec::new(),
            expression_nodes: BTreeMap::new(),
            bindings,
            borrowed: super::super::place::borrowed_variables(request.storage),
            places: BTreeMap::new(),
            cells: 0,
            state_values: BTreeMap::new(),
            state_changes: Vec::new(),
            loops: Vec::new(),
            path: super::super::control::TemplatePath::Always,
            evaluation: None,
            regions: BTreeMap::new(),
            exits: Vec::new(),
            diagnostics: DiagnosticBag::new(),
            pattern_values: BTreeMap::new(),
        };

        if builder.kind.runs_code() {
            let unit = context.semantic_values().intern_type(bray_symbols::TypeData::tuple([]))?;

            let memory = builder.push_node(CheckedTemplateOperation::Memory { cells: 0 }, unit);

            builder.state_values.insert(StateOwner::Memory, memory);
        }

        for (root, value) in variables {
            if builder.kind.runs_code() && builder.borrowed.contains(&root) {
                builder.introduce_variable(root, value)?;
            } else {
                builder.state_values.insert(root.into(), value);
            }
        }

        Ok(builder)
    }

    /// Completes the template. Code that never uses its memory has none.
    fn finish(
        mut self,
        mut result: CheckedTemplateNodeId,
        behavior: CheckedTemplateBehavior,
        sources: &mut Vec<SourceSpan>,
    ) -> CheckedTemplate {
        let mut last = self.state_values.get(&StateOwner::Memory).copied();

        let first = self
            .nodes
            .iter()
            .position(|node| matches!(node.operation(), CheckedTemplateOperation::Memory { .. }));

        if let (Some(first), Some(unit)) = (first, last.map(|last| self.node_type(last))) {
            let id = CheckedTemplateNodeId::new(index(first));

            self.nodes[first] = CheckedTemplateNode::new(CheckedTemplateOperation::Memory { cells: self.cells }, unit);

            let is_used = self.nodes.iter().any(|node| {
                node.operation()
                    .try_for_each_node_reference(|node| {
                        if node == id {
                            Err(())
                        } else {
                            Ok(())
                        }
                    })
                    .is_err()
            });

            if last == Some(id) {
                last = None;
            }

            if !is_used {
                let moved = |node: CheckedTemplateNodeId| {
                    if node > id {
                        CheckedTemplateNodeId::new(node.raw() - 1)
                    } else {
                        node
                    }
                };

                self.nodes.remove(first);
                sources.remove(first);

                for node in &mut self.nodes {
                    let mut operation = node.operation().clone();

                    operation.map_node_references(moved);

                    *node = CheckedTemplateNode::new(operation, node.ty())
                        .with_unsigned_integer_bits(node.unsigned_integer_bits());
                }

                for temporary in &mut self.temporaries {
                    *temporary =
                        bray_bound_tree::CheckedTemplateTemporary::new(moved(temporary.initializer()), temporary.ty());
                }

                result = moved(result);
            }
        }

        CheckedTemplate::from_checked_parts(self.kind, self.inputs, self.nodes, self.temporaries, result, behavior)
            .with_memory(last)
    }

    pub(in crate::compilation::template) fn node_type(&self, node: CheckedTemplateNodeId) -> TypeId {
        self.node(node).ty()
    }
}

pub(in crate::compilation::template) fn index(length: usize) -> u32 {
    u32::try_from(length).expect("checked source template identity fits its bound unit")
}

/// Returns the type of a receiver with its borrow when the code can change the receiver. The declared type of a receiver
/// leaves out the borrow, which the storage plan keeps.
fn receiver_type(
    context: &CompilationBindingContext<'_>,
    storage: &bray_bound_tree::StoragePlan,
    ty: TypeId,
    binding: Option<bray_bound_tree::StorageBinding>,
) -> Result<TypeId, FactQueryError> {
    let Some(bray_bound_tree::StorageBinding::Access(access)) = binding else {
        return Ok(ty);
    };

    let is_mutable = storage
        .access(access)
        .and_then(|access| access.root().borrow_capability())
        .and_then(|capability| storage.borrow_capability(capability))
        .is_some_and(|capability| capability.kind() == bray_symbols::BorrowKind::Mutable);

    if !is_mutable {
        return Ok(ty);
    }

    let ty = bray_symbols::TypeData::Borrow {
        kind: bray_symbols::BorrowKind::Mutable,
        target: ty,
    };

    Ok(context.semantic_values().intern_type(ty)?)
}

pub(in crate::compilation::template) fn incomplete(reason: &'static str) -> FactQueryError {
    panic!("checked source template construction violated its phase contract: {reason}")
}
