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
        let result = builder.converted(result, result_type);

        builder.finish_exit(region, result)?
    };

    assert!(
        builder.exits.is_empty(),
        "checked template resolves every selected value boundary"
    );

    for (target, id) in &builder.input_ids {
        let input = &mut builder.inputs[usize::try_from(id.raw()).expect("checked input fits host")];

        if input.state_output().is_some() {
            let binding = bray_bound_tree::StorageBindingTarget::from_reference_target(*target)
                .and_then(|target| builder.storage.binding(target))
                .expect("mutable formal retains its storage binding");

            let root = match binding {
                bray_bound_tree::StorageBinding::Identity(root) => root,
                bray_bound_tree::StorageBinding::Access(access) => builder
                    .storage
                    .root_identity(access)
                    .expect("mutable formal frame retains its entry storage"),
            };

            *input = input.clone().with_state_output(Some(builder.state_values[&root]));
        }
    }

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

    let template = CheckedTemplate::from_checked_parts(
        request.kind,
        builder.inputs,
        builder.nodes,
        builder.temporaries,
        result,
        request.behavior,
    );

    let template = SourceTemplate { template, sources: sources.into() };

    Ok(DiagnosticResult::new(Some(template), builder.diagnostics))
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
    /// The storage that each local with a mutable borrow reaches, where this template holds that storage.
    pub(in crate::compilation::template) borrowed_paths: BTreeMap<BoundReferenceTarget, bray_bound_tree::StoragePath>,
    pub(in crate::compilation::template) state_values:
        BTreeMap<bray_bound_tree::StorageIdentityId, CheckedTemplateNodeId>,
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
    /// Whether the template computes a value by running code, which can change its own storage. The other templates only
    /// observe values.
    pub(in crate::compilation::template) fn runs_code(&self) -> bool {
        self.kind == CheckedTemplateKind::ConstantCallableBody || self.kind.is_initializer()
    }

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
        let mut state_values = BTreeMap::new();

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

            let state_type = (request.kind == CheckedTemplateKind::ConstantCallableBody)
                .then(|| mutable_referent(context, request.storage, input.ty, binding))
                .flatten();

            let ty = state_type.unwrap_or(input.ty);
            let mut checked = CheckedTemplateInput::new(input.kind.clone(), ty);

            let root = binding.and_then(|binding| match binding {
                bray_bound_tree::StorageBinding::Identity(root) => Some(root),
                bray_bound_tree::StorageBinding::Access(access) => request.storage.root_identity(access),
            });

            if let Some(root) = root {
                let value = CheckedTemplateNodeId::new(index(nodes.len()));

                nodes.push(CheckedTemplateNode::new(CheckedTemplateOperation::Input(id), ty));

                state_values.insert(root, value);

                if state_type.is_some() {
                    checked = checked.with_state_output(Some(value));
                }
            }

            inputs.push(checked);
        }

        let generator_observations = context
            .compilation()
            .generator_observations(request.unit.key(), context.cancellation())?;

        Ok(Self {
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
            borrowed_paths: BTreeMap::new(),
            state_values,
            state_changes: Vec::new(),
            loops: Vec::new(),
            path: super::super::control::TemplatePath::Always,
            evaluation: None,
            regions: BTreeMap::new(),
            exits: Vec::new(),
            diagnostics: DiagnosticBag::new(),
            pattern_values: BTreeMap::new(),
        })
    }
}

pub(in crate::compilation::template) fn index(length: usize) -> u32 {
    u32::try_from(length).expect("checked source template identity fits its bound unit")
}

/// Returns the type of the storage that a body can change through an input. The type of a receiver input leaves out its
/// borrow, which the storage plan keeps.
fn mutable_referent(
    context: &CompilationBindingContext<'_>,
    storage: &bray_bound_tree::StoragePlan,
    ty: TypeId,
    binding: Option<bray_bound_tree::StorageBinding>,
) -> Option<TypeId> {
    if let bray_symbols::TypeData::Borrow { kind: bray_symbols::BorrowKind::Mutable, target } =
        context.semantic_values().type_data(ty)
    {
        return Some(*target);
    }

    let Some(bray_bound_tree::StorageBinding::Access(access)) = binding else {
        return None;
    };

    let capability = storage.access(access)?.root().borrow_capability()?;

    (storage.borrow_capability(capability)?.kind() == bray_symbols::BorrowKind::Mutable).then_some(ty)
}

pub(in crate::compilation::template) fn incomplete(reason: &'static str) -> FactQueryError {
    panic!("checked source template construction violated its phase contract: {reason}")
}
