use std::sync::Arc;

use bray_base::shared_slice;
use bray_diagnostics::{DiagnosticBag, DiagnosticResult};
use bray_symbols::{CallableInstanceData, ConstantInstanceKey, ConstantValueId, ImplementationInstanceId, TypeId};

use crate::CheckerQueryResult;

use super::{ConstantEvaluationLimits, ConstantEvaluationUsage, ConstantReferenceResolution};

/// One evaluated constant call and its transitive deterministic work usage.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct EvaluatedConstantCall {
    value: ConstantValueId,
    usage: ConstantEvaluationUsage,
    states: Option<Arc<[(u32, ConstantValueId)]>>,
}

impl EvaluatedConstantCall {
    /// Creates a completed call result with its transitive work usage.
    pub const fn new(value: ConstantValueId, usage: ConstantEvaluationUsage) -> Self {
        Self { value, usage, states: None }
    }

    /// Retains the final values of mutable formal referents without creating a source aggregate.
    pub fn with_states(mut self, states: impl IntoIterator<Item = (u32, ConstantValueId)>) -> Self {
        let states = states.into_iter().collect::<Vec<_>>();

        self.states = (!states.is_empty()).then(|| states.into());

        self
    }

    /// Returns committed mutable formal values in receiver-first ordinal order.
    pub fn states(&self) -> &[(u32, ConstantValueId)] {
        self.states.as_deref().unwrap_or(&[])
    }

    /// Returns the closed call result.
    pub const fn value(&self) -> ConstantValueId {
        self.value
    }

    /// Returns work consumed by the complete nested evaluation.
    pub const fn usage(&self) -> &ConstantEvaluationUsage {
        &self.usage
    }
}

/// The checked implementation identity of a constant invocation.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum ConstantCallTarget {
    /// A named callable with its exact generic application.
    Declaration(CallableInstanceData),
    /// A capture-free anonymous callable in its enclosing generic application.
    Anonymous(bray_bound_tree::BoundUnitKey, Option<bray_symbols::GenericSubstitutionId>),
    /// A declaration-owned default provider in its selected generic application.
    Default(bray_symbols::DefaultValueProvider, bray_symbols::GenericSubstitutionId),
    /// A predicate body evaluated internally while checking a constant invocation.
    Predicate(bray_symbols::PredicateInstanceData),
}

impl ConstantCallTarget {
    /// Returns the selected generic application for every invocation kind.
    pub const fn substitution(&self) -> bray_symbols::GenericSubstitutionId {
        match self {
            ConstantCallTarget::Declaration(callable) => callable.substitution(),
            ConstantCallTarget::Predicate(predicate) => predicate.substitution(),
            ConstantCallTarget::Anonymous(_, Some(substitution)) | ConstantCallTarget::Default(_, substitution) => {
                *substitution
            }
            ConstantCallTarget::Anonymous(_, None) => {
                panic!("anonymous invocation resolves its lexical generic context before template evaluation")
            }
        }
    }
}

/// The exact logical signature and caller requirements of a constant invocation.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ConstantCallContract {
    inputs: Arc<[TypeId]>,
    result: TypeId,
    requirements: Arc<[bray_symbols::PredicateSemanticSummary]>,
}

impl ConstantCallContract {
    /// Retains the selected signature after substitution and checked contract construction.
    pub fn new(
        inputs: impl IntoIterator<Item = TypeId>,
        result: TypeId,
        requirements: impl IntoIterator<Item = bray_symbols::PredicateSemanticSummary>,
    ) -> Self {
        Self {
            inputs: shared_slice(inputs),
            result,
            requirements: shared_slice(requirements),
        }
    }

    /// Returns receiver-first logical input types.
    pub fn inputs(&self) -> &[TypeId] {
        &self.inputs
    }

    /// Returns the selected result type.
    pub const fn result(&self) -> TypeId {
        self.result
    }

    /// Returns requirements in their declaration order, retaining their checking domain.
    pub fn requirements(&self) -> &[bray_symbols::PredicateSemanticSummary] {
        &self.requirements
    }
}

/// One selected constant call after its argument expressions have evaluated.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct ConstantCallRequest {
    target: ConstantCallTarget,
    selected_implementation: Option<ImplementationInstanceId>,
    implementation_witnesses: Arc<[ImplementationInstanceId]>,
    arguments: Arc<[ConstantValueId]>,
    result_type: TypeId,
    limits: ConstantEvaluationLimits,
    observation: bool,
}

impl ConstantCallRequest {
    /// Creates a request for one exact selected callable and closed argument list.
    pub fn new(
        target: ConstantCallTarget,
        selected_implementation: Option<ImplementationInstanceId>,
        arguments: impl IntoIterator<Item = ConstantValueId>,
        result_type: TypeId,
        limits: ConstantEvaluationLimits,
    ) -> Self {
        Self {
            target,
            selected_implementation,
            implementation_witnesses: shared_slice(selected_implementation),
            arguments: shared_slice(arguments),
            result_type,
            limits,
            observation: false,
        }
    }

    /// Selects the checked internal observation domain instead of the source const surface.
    pub fn with_observation(mut self, observation: bool) -> Self {
        self.observation = observation;

        self
    }

    /// Retains implementation choices before inherited choices for the same requirement.
    pub fn with_implementation_witnesses(
        mut self,
        witnesses: impl IntoIterator<Item = ImplementationInstanceId>,
    ) -> Self {
        let mut seen = std::collections::BTreeSet::new();

        self.implementation_witnesses = shared_slice(
            witnesses
                .into_iter()
                .chain(self.selected_implementation)
                .filter(|witness| seen.insert(*witness)),
        );

        self
    }

    /// Returns saved implementation choices in lookup priority order.
    pub fn implementation_witnesses(&self) -> &[ImplementationInstanceId] {
        &self.implementation_witnesses
    }

    /// Whether this request consumes an internally established observation proof.
    pub const fn is_observation(&self) -> bool {
        self.observation
    }

    /// Returns the exact substituted callable selected for evaluation.
    pub const fn callable(&self) -> CallableInstanceData {
        match &self.target {
            ConstantCallTarget::Declaration(callable) => *callable,
            _ => panic!("named constant-call query requires a declaration target"),
        }
    }

    /// Returns the exact implementation identity selected for this invocation.
    pub const fn target(&self) -> &ConstantCallTarget {
        &self.target
    }

    /// Returns the selected implementation when the callable is a trait fulfillment.
    pub const fn selected_implementation(&self) -> Option<ImplementationInstanceId> {
        self.selected_implementation
    }

    /// Returns closed arguments in callable parameter order.
    pub fn arguments(&self) -> &[ConstantValueId] {
        &self.arguments
    }

    /// Returns the selected call result type.
    pub const fn result_type(&self) -> TypeId {
        self.result_type
    }

    /// Returns the deterministic limits available to the nested evaluation.
    pub const fn limits(&self) -> ConstantEvaluationLimits {
        self.limits
    }
}

/// The caller-owned result of requesting one selected constant call.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ConstantCallResolution {
    /// The callable evaluated and owns the accompanying nested diagnostics.
    Evaluated(DiagnosticResult<EvaluatedConstantCall>),
    /// The compilation query graph found a recursive constant-call cycle.
    Cycle,
    /// The selected callable cannot execute in constant context.
    Ineligible(DiagnosticBag),
}

/// Resolves selected constant calls through the caller's demand-driven query graph.
pub trait ConstantCallResolver: Sync {
    /// Exact failures owned by the coordinating query layer.
    type UpstreamError;

    /// Returns whether the selected callable may execute in a constant context.
    fn is_constant_callable(&self, callable: CallableInstanceData) -> CheckerQueryResult<bool, Self::UpstreamError>;

    /// Reads the already selected logical signature without evaluating a body.
    fn contract(
        &self,
        target: &ConstantCallTarget,
        selected_implementation: Option<bray_symbols::ImplementationInstanceId>,
        implementation_witnesses: &[bray_symbols::ImplementationInstanceId],
    ) -> CheckerQueryResult<DiagnosticResult<Option<ConstantCallContract>>, Self::UpstreamError>;

    /// Evaluates one exact call without evaluating unrelated semantic queries.
    fn resolve(&self, request: &ConstantCallRequest)
    -> CheckerQueryResult<ConstantCallResolution, Self::UpstreamError>;
}

/// Resolves stable references used by an imported const-callable body template.
pub trait ConstantTemplateResolver: ConstantCallResolver {
    /// Returns the complete checked expression graph of one ordinary caller requirement.
    fn requirement_template(
        &self,
        target: &ConstantCallTarget,
        index: usize,
    ) -> CheckerQueryResult<DiagnosticResult<Option<bray_bound_tree::CheckedTemplate>>, Self::UpstreamError>;

    /// Evaluates one constant declaration retained by a checked body template.
    fn resolve_constant(
        &self,
        instance: ConstantInstanceKey,
        limits: ConstantEvaluationLimits,
    ) -> CheckerQueryResult<DiagnosticResult<ConstantReferenceResolution>, Self::UpstreamError>;

    /// Evaluates a trait constant after its subject and trait arguments are instantiated.
    fn resolve_trait_constant(
        &self,
        requirement: bray_symbols::ImplementationRequirementKey,
        member: bray_symbols::TraitConstantMemberSymbolId,
        selected_implementation: Option<ImplementationInstanceId>,
        limits: ConstantEvaluationLimits,
    ) -> CheckerQueryResult<DiagnosticResult<ConstantReferenceResolution>, Self::UpstreamError>;

    /// Resolves one exact static reference retained by a checked initializer template.
    fn resolve_static(
        &self,
        declaration: bray_symbols::StaticSymbolId,
        substitution: bray_symbols::GenericSubstitutionId,
    ) -> CheckerQueryResult<DiagnosticResult<bray_symbols::StaticReferenceSelection>, Self::UpstreamError>;

    /// Retrieves the requirement at position `index` of `target` only after it has failed.
    fn requirement_entry(
        &self,
        target: &ConstantCallTarget,
        index: usize,
    ) -> CheckerQueryResult<ConstantContractEntry, Self::UpstreamError>;

    /// Retrieves an asserted postcondition that a template of `target` checks, only after the
    /// check has failed. `entry` is the position that the check names in the template of the
    /// requirement at position `requirement`, or in the template of `target` itself without one.
    fn postcondition_entry(
        &self,
        target: &ConstantCallTarget,
        requirement: Option<usize>,
        entry: u32,
    ) -> CheckerQueryResult<ConstantContractEntry, Self::UpstreamError>;
}

/// What a diagnostic shows about a contract entry whose check failed in a constant call.
#[derive(Clone, Debug, Default, Eq, Hash, PartialEq)]
pub struct ConstantContractEntry {
    /// The entry in source. An imported entry has none.
    pub origin: Option<bray_source::SourceSpan>,
    /// The condition of an entry asserted without a message. An entry with a message has none.
    pub condition: Option<bray_symbols::ConstantTermId>,
    /// Names the callable inputs that `condition` reads, receiver first.
    pub arguments: Arc<[Option<bray_diagnostics::DiagnosticName>]>,
}

impl ConstantContractEntry {
    /// Describes the postcondition at position `entry` of `template` after its check failed.
    /// `origins` has the source of each postcondition of the template, if it has any here.
    pub fn postcondition(
        template: &bray_bound_tree::CheckedTemplate,
        origins: &[Option<bray_source::SourceSpan>],
        entry: u32,
    ) -> Self {
        assert_eq!(
            origins.len(),
            template.postconditions().len(),
            "template postconditions retain one origin each"
        );

        let entry = usize::try_from(entry).expect("postcondition position fits host");

        let postcondition = template
            .postconditions()
            .get(entry)
            .expect("failed postcondition check names a postcondition of its template");

        Self {
            origin: origins[entry],
            condition: postcondition.condition(),
            arguments: contract_argument_names(postcondition.receiver(), postcondition.parameters()),
        }
    }
}

/// Names the inputs that a contract condition of a callable reads: its `receiver` if it has one
/// and then its `parameters`.
pub fn contract_argument_names(
    receiver: bool,
    parameters: &[bray_symbols::CallableParameterName],
) -> Arc<[Option<bray_diagnostics::DiagnosticName>]> {
    receiver
        .then(|| bray_diagnostics::DiagnosticName::keyword(bray_syntax::SyntaxKind::SelfValueKeyword))
        .into_iter()
        .chain(parameters.iter().map(bray_diagnostics::DiagnosticName::of))
        .map(Some)
        .collect()
}

/// Returns the actual callable/default targets at one checked invocation, excluding cleanup admission.
/// Abstract trait members retain their declaration identity before witness selection.
pub fn constant_invocation_targets(
    selections: &bray_bound_tree::CheckedSemanticSelections,
    invocation: bray_bound_tree::BoundExecutionSite,
) -> Vec<crate::ExecutionDependencyTarget> {
    use bray_bound_tree::{BoundExecutionSite, SemanticSelection};

    let Some(expression) = invocation.expression() else {
        return Vec::new();
    };

    // Proof dependencies can also name boundaries with no invocation.
    let Some(selection) = selections.expression(expression) else {
        return Vec::new();
    };

    let mut calls = Vec::new();
    let mut defaults = Vec::new();

    match invocation {
        BoundExecutionSite::Node(_) => match selection {
            SemanticSelection::Call(call) => {
                return vec![crate::ExecutionDependencyTarget::selected(call)];
            }
            SemanticSelection::Operation(operation) => {
                let _resolved = crate::behavior::collect_operation_behavior(operation, None, &mut calls, &mut defaults);
            }
            SemanticSelection::Propagation(propagation) => {
                if let Some(conversion) = propagation.error_conversion() {
                    let _resolved = crate::behavior::collect_conversion_behavior(conversion, None, &mut calls);
                }
            }
            SemanticSelection::Reference(_)
            | SemanticSelection::CallableReference(_)
            | SemanticSelection::StaticReference(_)
            | SemanticSelection::Predicate(_)
            | SemanticSelection::Iteration(_)
            | SemanticSelection::ScopedUse(_) => {}
        },
        BoundExecutionSite::CallInput { ordinal, .. } => {
            let input = selection.input(ordinal).expect("constant input retains its selected formal");

            if let Some(provider) = input.default_provider() {
                defaults.push(provider);
            }

            if let Some(conversion) = input.conversion() {
                let _resolved = crate::behavior::collect_conversion_behavior(conversion, None, &mut calls);
            }
        }
        // Implicit cursor operations use their checked observation and finite-progress contracts.
        BoundExecutionSite::Cleanup(_)
        | BoundExecutionSite::Iterate(_)
        | BoundExecutionSite::Next(_)
        | BoundExecutionSite::ScopedEnter(_)
        | BoundExecutionSite::ScopedExit(_) => {}
    }

    calls
        .into_iter()
        .map(|call| call.target().into())
        .chain(defaults.into_iter().map(crate::ExecutionDependencyTarget::Default))
        .collect()
}
