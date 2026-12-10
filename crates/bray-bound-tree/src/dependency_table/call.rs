use std::collections::BTreeSet;
use std::sync::Arc;

use crate::{BoundDependencyContract, BoundUnitId};

use super::storage::{BoundCallReference, BoundCallStorage};

/// One owned report output of immediate or deferred execution.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum CallReportOutput {
    /// A report accompanying the immediate value.
    Completed,
    /// A report accompanying immediate panic or cancellation.
    Abnormal(Option<bray_symbols::DependencyFailureKind>),
    /// A report accompanying the lazy body's eventual value.
    DeferredCompleted,
    /// A report accompanying the lazy body's panic or cancellation.
    DeferredAbnormal(Option<bray_symbols::DependencyFailureKind>),
}

impl CallReportOutput {
    /// Whether this output accompanies panic or cancellation.
    pub const fn is_abnormal(self) -> bool {
        match self {
            Self::Completed | Self::DeferredCompleted => false,
            Self::Abnormal(_) | Self::DeferredAbnormal(_) => true,
        }
    }

    /// The conservative report channel that also covers this selected outcome.
    pub const fn opaque(self) -> Option<Self> {
        match self {
            Self::Abnormal(Some(_)) => Some(Self::Abnormal(None)),
            Self::DeferredAbnormal(Some(_)) => Some(Self::DeferredAbnormal(None)),
            _ => None,
        }
    }
}

/// The portable equations and checked storage obligations of one produced report, in parts that each hold on the
/// callee paths where their guard does.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct BoundCallReport {
    parts: Arc<[BoundCallReportPart]>,
}

/// The dependencies a callee report retains where one path condition holds.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct BoundCallReportPart {
    /// The callee's path condition. A part without one is retained on every path.
    pub guard: Option<bray_symbols::ConstantTermId>,
    /// The producer's portable report lifetime requirements.
    pub requirements: Arc<[bray_symbols::DependencyRequirement]>,
    /// The checked obligations in the invocation's storage plan.
    pub storage: BoundDependencyContract,
}

impl BoundCallReport {
    /// Retains each part of the producer's report with its instantiated storage obligations.
    pub fn new(parts: impl IntoIterator<Item = BoundCallReportPart>) -> Self {
        Self { parts: parts.into_iter().collect() }
    }

    /// The parts of the report with their guards.
    pub fn parts(&self) -> &[BoundCallReportPart] {
        &self.parts
    }

    /// The checked obligations of every part, whatever its guard.
    pub fn storage(&self) -> impl Iterator<Item = &BoundDependencyContract> {
        self.parts.iter().map(|part| &part.storage)
    }
}

/// Failure effects and their report with checked invocation storage obligations.
pub type BoundCallFailure = bray_symbols::CapturedFailureOutcome<bray_symbols::ConstantTermId, BoundCallReport>;

/// Normal report dependencies and abnormal outcomes of an invocation phase.
#[derive(Clone, Debug, Default, Eq, Hash, PartialEq)]
pub struct BoundCallReports {
    completed: Arc<[Option<BoundCallReport>]>,
    payloads: std::collections::BTreeMap<(usize, bray_symbols::DependencySubject), BoundCallReport>,
    failures: Option<Arc<[BoundCallFailure]>>,
}

impl BoundCallReports {
    /// Creates the report contracts in the same order as the normal outcome rows.
    pub const fn new(
        completed: Arc<[Option<BoundCallReport>]>,
        payloads: std::collections::BTreeMap<(usize, bray_symbols::DependencySubject), BoundCallReport>,
        failures: Option<Arc<[BoundCallFailure]>>,
    ) -> Self {
        Self { completed, payloads, failures }
    }

    /// Enumerates completed report contracts with their normal outcome index.
    pub fn completed(&self) -> impl Iterator<Item = (usize, &BoundCallReport)> {
        self.completed
            .iter()
            .enumerate()
            .filter_map(|(index, report)| Some((index, report.as_ref()?)))
    }

    /// Explicit produced report payloads in portable normal row order.
    pub fn payloads(&self) -> impl Iterator<Item = (usize, &bray_symbols::DependencySubject, &BoundCallReport)> {
        self.payloads
            .iter()
            .map(|((index, destination), report)| (*index, destination, report))
    }

    /// Reached failure prefixes with their associated report obligations.
    pub fn failures(&self) -> Option<&[BoundCallFailure]> {
        self.failures.as_deref()
    }

    /// Reports accompanying failure with their outcome indices.
    pub fn abnormal(
        &self,
    ) -> impl Iterator<Item = (usize, Option<bray_symbols::DependencyFailureKind>, &BoundCallReport)> {
        self.failures()
            .into_iter()
            .flatten()
            .enumerate()
            .filter_map(|(index, row)| Some((index, row.kind, row.report.as_ref()?)))
    }

    /// Enumerates all possible report obligations at this phase.
    fn contracts(&self) -> impl Iterator<Item = &BoundDependencyContract> {
        self.completed()
            .flat_map(|(_, report)| report.storage())
            .chain(self.payloads().flat_map(|(_, _, report)| report.storage()))
            .chain(self.abnormal().flat_map(|(_, _, report)| report.storage()))
    }
}

/// Prepared input route and completion conditions of one exact owning transfer.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct BoundReturnedValue {
    root: bray_symbols::DependencySubjectRoot,
    borrowed: bool,
    input_path: crate::StorageReferencePath,
}

impl BoundReturnedValue {
    /// Creates the checked description independently of whether its transfer is selected.
    pub fn new(
        root: bray_symbols::DependencySubjectRoot,
        borrowed: bool,
        input_path: crate::StorageReferencePath,
    ) -> Self {
        Self { root, borrowed, input_path }
    }

    /// The receiver or formal argument supplying this value.
    pub const fn input_root(&self) -> bray_symbols::DependencySubjectRoot {
        self.root
    }

    /// Whether the instantiated output is a borrow rather than an extracted owner.
    pub const fn is_borrowed(&self) -> bool {
        self.borrowed
    }

    /// The current physical source, including borrowed layers crossed by extraction.
    pub fn input_path(&self) -> &crate::StorageReferencePath {
        &self.input_path
    }
}

/// Declaration metadata needed to execute a frame outside its forming body.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct BoundDeferredCallable {
    /// The selected body after binding any implementation witness.
    pub instance: bray_symbols::CallableInstanceData,
    /// The selected body's immutable specialized summary.
    pub summary: Arc<bray_symbols::DependencyContractTemplateData>,
    /// The selected callable's declared deferred requirements.
    pub execution: Option<Arc<bray_symbols::DependencyContractTemplateData>>,
    /// Typed routes from the frame's selected input and result signature.
    pub storage: BoundCallStorage,
    /// Captured input types in receiver-first order, after specialization.
    pub capture_types: Arc<[bray_symbols::TypeId]>,
    /// Cleanup of the captured inputs before execution.
    pub capture_cleanup: Arc<[bray_symbols::DependencyStorageEffect]>,
    /// Cleanup of an unobserved result produced by the selected body.
    pub result_cleanup: Arc<[bray_symbols::DependencyStorageEffect]>,
    /// Selected runtime behavior, including task observation.
    pub hook: Option<bray_compiler_known::ImplementationHook>,
}

/// The distinct invocation, returned-value and deferred requirements of one selected call.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct BoundCallDependencyContracts {
    synchronous_cleanup: Arc<[bray_symbols::DependencyRequirement]>,
    input_count: usize,
    captured_values: Arc<[bray_symbols::CapturedValueOutcome]>,
    invocation: BoundDependencyContract,
    result: BoundDependencyContract,
    deferred_result: Option<BoundDependencyContract>,
    deferred: Option<BoundDependencyContract>,
    deferred_template: Option<Arc<bray_symbols::DependencyContractTemplateData>>,
    reports: BoundCallReports,
    deferred_reports: Option<BoundCallReports>,
    storage: BoundCallStorage,
    effects: bray_symbols::DependencyEffectOutcomes<bray_symbols::DependencyStorageEffect>,
    pure_normal_effect_bound: bool,
    retained_inputs: Option<BTreeSet<crate::BoundExecutionSite>>,
    normal_completion: bool,
    deferred_effects: Option<bray_symbols::DependencyEffectOutcomes<bray_symbols::DependencyStorageEffect>>,
    deferred_callee: Option<Arc<bray_symbols::CapturedCallable>>,
    deferred_completion: bool,
    deferred_cleanup: Option<DeferredCleanup>,
}

/// Cleanup contracts retained by a lazy invocation.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
struct DeferredCleanup {
    /// Cleanup for values captured by the invocation.
    captures: Arc<[bray_symbols::DependencyStorageEffect]>,
    /// Additional cleanup when the completion result is discarded.
    result: Arc<[bray_symbols::DependencyStorageEffect]>,
}

impl BoundCallDependencyContracts {
    /// Shares the selected template's normalized normal outcomes.
    pub fn with_captured_outcomes(mut self, template: &bray_symbols::DependencyContractTemplateData) -> Self {
        self.captured_values = template.shared_captured_values();

        self
    }

    /// Returns the actual value expression bound by this invocation.
    pub fn captured_values(&self) -> &[bray_symbols::CapturedValueOutcome] {
        &self.captured_values
    }

    /// Exact typed changes made by the selected invocation or deferred body.
    pub fn cell_changes(&self) -> impl Iterator<Item = &bray_symbols::DependencyStorageEffect> {
        self.captured_values
            .iter()
            .flat_map(|row| row.cell_changes.as_deref().into_iter().flatten())
            .chain(
                std::iter::once(self.reports())
                    .chain(self.deferred_reports())
                    .flat_map(|reports| reports.failures().into_iter().flatten())
                    .flat_map(|row| row.cell_changes.as_deref().into_iter().flatten()),
            )
    }

    /// Creates the instantiated phase contracts for a selected call.
    pub fn new(
        invocation: BoundDependencyContract,
        result: BoundDependencyContract,
        deferred: Option<BoundDependencyContract>,
    ) -> Self {
        Self {
            invocation,
            result,
            deferred_result: None,
            captured_values: Arc::new([]),
            input_count: 0,
            synchronous_cleanup: Arc::new([]),
            deferred,
            deferred_template: None,
            reports: BoundCallReports::default(),
            deferred_reports: None,
            storage: BoundCallStorage::default(),
            effects: bray_symbols::DependencyEffectOutcomes::new(bray_symbols::DependencyStorageEffect::opaque_call()),
            pure_normal_effect_bound: false,
            retained_inputs: None,
            normal_completion: true,
            deferred_effects: None,
            deferred_callee: None,
            deferred_completion: true,
            deferred_cleanup: None,
        }
    }

    /// Retains receiver-first formal arity for portable completion conditions.
    pub const fn with_input_count(mut self, count: usize) -> Self {
        self.input_count = count;

        self
    }

    /// Returns the ordinal reserved for the completion result.
    pub const fn input_count(&self) -> usize {
        self.input_count
    }

    /// Records whether this invocation phase can produce a normal result.
    pub fn with_normal_completion(mut self, possible: bool) -> Self {
        self.normal_completion = possible;

        self
    }

    /// Whether normal completion is possible for this selected invocation phase.
    pub const fn normal_completion(&self) -> bool {
        self.normal_completion
    }

    /// Records the body effects and outcome separately from lazy frame creation.
    pub fn with_deferred_execution(
        mut self,
        effects: bray_symbols::DependencyEffectOutcomes<bray_symbols::DependencyStorageEffect>,
        normal_completion: bool,
        callee: Option<bray_symbols::CapturedCallable>,
    ) -> Self {
        self.deferred_callee = callee.map(Arc::new);
        self.deferred_effects = Some(effects);
        self.deferred_completion = normal_completion;

        self
    }

    /// Selected dispatch and witnesses retained by the formed value.
    pub fn deferred_callee(&self) -> Option<&Arc<bray_symbols::CapturedCallable>> {
        self.deferred_callee.as_ref()
    }

    /// Body effects applied when this lazy invocation is driven.
    pub fn deferred_effects(&self) -> Option<&[bray_symbols::DependencyStorageEffect]> {
        self.deferred_effects
            .as_ref()
            .map(bray_symbols::DependencyEffectOutcomes::possible)
    }

    /// Effects of normal deferred completion, captured with the latent body.
    pub fn deferred_effect_outcomes(
        &self,
    ) -> Option<&bray_symbols::DependencyEffectOutcomes<bray_symbols::DependencyStorageEffect>> {
        self.deferred_effects.as_ref()
    }

    /// Retains cleanup contracts for captured values and the discarded completion result.
    pub fn with_deferred_cleanup(
        mut self,
        captures: impl IntoIterator<Item = bray_symbols::DependencyStorageEffect>,
        result: impl IntoIterator<Item = bray_symbols::DependencyStorageEffect>,
    ) -> Self {
        self.deferred_cleanup = Some(DeferredCleanup {
            captures: bray_symbols::DependencyStorageEffect::normalize(captures),
            result: bray_symbols::DependencyStorageEffect::normalize(result),
        });

        self
    }

    /// Cleanup that can execute for values captured by this lazy invocation.
    pub fn deferred_capture_cleanup(&self) -> Option<&[bray_symbols::DependencyStorageEffect]> {
        self.deferred_cleanup.as_ref().map(|cleanup| cleanup.captures.as_ref())
    }

    /// Additional cleanup when this lazy invocation's completion result is discarded.
    pub fn deferred_result_cleanup(&self) -> Option<&[bray_symbols::DependencyStorageEffect]> {
        self.deferred_cleanup.as_ref().map(|cleanup| cleanup.result.as_ref())
    }

    /// Whether driving this invocation can return normally.
    pub const fn deferred_completion(&self) -> bool {
        self.deferred_completion
    }

    /// Retains the typed storage routes shared by all effects and outputs.
    pub fn with_storage(mut self, storage: BoundCallStorage) -> Self {
        self.storage = storage;

        self
    }

    /// Checked subject and endpoint routes for this invocation.
    pub const fn storage(&self) -> &BoundCallStorage {
        &self.storage
    }

    /// Records the dependencies carried by the returned value.
    pub fn with_result(mut self, result: BoundDependencyContract) -> Self {
        self.result = result;

        self
    }

    /// Records dependencies of the value produced by normal completion of a lazy frame.
    pub fn with_deferred_result(mut self, result: BoundDependencyContract) -> Self {
        self.deferred_result = Some(result);

        self
    }

    /// Returns the completed value's dependencies independently of the frame captures.
    pub const fn deferred_result(&self) -> Option<&BoundDependencyContract> {
        self.deferred_result.as_ref()
    }

    /// Attaches report ownership for argument evaluation and immediate execution.
    pub fn with_reports(mut self, reports: BoundCallReports) -> Self {
        self.reports = reports;

        self
    }

    /// Attaches report ownership for execution of a lazy frame.
    pub fn with_deferred_reports(mut self, reports: BoundCallReports) -> Self {
        self.deferred_reports = Some(reports);

        self
    }

    /// Enumerates the checked obligations of all possible reports.
    pub fn report_contracts(&self) -> impl Iterator<Item = &BoundDependencyContract> {
        self.reports
            .contracts()
            .chain(self.deferred_reports.iter().flat_map(BoundCallReports::contracts))
    }

    /// Returns report outputs from evaluating this invocation.
    pub const fn reports(&self) -> &BoundCallReports {
        &self.reports
    }

    /// Returns report outputs from driving the returned lazy frame.
    pub const fn deferred_reports(&self) -> Option<&BoundCallReports> {
        self.deferred_reports.as_ref()
    }

    /// Retains the actual input sites supporting the returned witness.
    pub fn with_retained_inputs(mut self, inputs: Option<BTreeSet<crate::BoundExecutionSite>>) -> Self {
        self.retained_inputs = inputs;

        self
    }

    /// Retains synchronous cleanup obligations independently of the caller's execution mode.
    pub fn with_synchronous_cleanup(mut self, requirements: &[bray_symbols::DependencyRequirement]) -> Self {
        self.synchronous_cleanup = Arc::from(requirements);

        self
    }

    /// Returns instantiated cleanup obligations of the selected body and its callees.
    pub fn synchronous_cleanup(&self) -> &[bray_symbols::DependencyRequirement] {
        &self.synchronous_cleanup
    }

    /// Retains the selected callable's checked effects for this invocation phase.
    pub fn with_effects(
        mut self,
        effects: bray_symbols::DependencyEffectOutcomes<bray_symbols::DependencyStorageEffect>,
    ) -> Self {
        self.effects = effects;

        self
    }

    /// Returns the complete may-mutation summary for this invocation.
    pub fn effects(&self) -> &[bray_symbols::DependencyStorageEffect] {
        self.effects.possible()
    }

    /// Returns transitions that may occur on normal invocation completion.
    pub fn normal_effects(&self) -> &[bray_symbols::DependencyStorageEffect] {
        self.effects.normal()
    }

    /// Returns the connected effect contract for this invocation.
    pub const fn effect_outcomes(
        &self,
    ) -> &bray_symbols::DependencyEffectOutcomes<bray_symbols::DependencyStorageEffect> {
        &self.effects
    }

    /// Binds a selected purity promise to the opaque normal fallback.
    pub fn set_pure_normal_effect_bound(&mut self, selected_purity: bool) {
        self.pure_normal_effect_bound = selected_purity
            && self.deferred_effects.is_none()
            && self.captured_values.is_empty()
            && self
                .effects
                .normal()
                .iter()
                .any(bray_symbols::DependencyStorageEffect::is_opaque_call_fallback);
    }

    /// Whether valid call inputs can use the selected purity promise for opaque normal effects.
    pub const fn has_pure_normal_effect_bound(&self) -> bool {
        self.pure_normal_effect_bound
    }

    /// Joins the portable reference origins before admission.
    pub fn references(&self) -> Vec<BoundCallReference> {
        self.storage.reference_outputs(self.captured_values.iter())
    }

    /// Returns retained witness inputs when the returned value has a checked dependency source.
    pub const fn retained_inputs(&self) -> Option<&BTreeSet<crate::BoundExecutionSite>> {
        self.retained_inputs.as_ref()
    }

    /// Returns the requirements for beginning the invocation.
    pub const fn invocation(&self) -> &BoundDependencyContract {
        &self.invocation
    }

    /// Returns the dependencies retained by the result after completion.
    pub const fn result(&self) -> &BoundDependencyContract {
        &self.result
    }

    /// Returns the requirements for driving deferred execution, when present.
    pub const fn deferred(&self) -> Option<&BoundDependencyContract> {
        self.deferred.as_ref()
    }

    /// Retains the formal deferred requirements for binding to an actual frame.
    pub fn with_deferred_template(
        mut self,
        template: Option<Arc<bray_symbols::DependencyContractTemplateData>>,
    ) -> Self {
        self.deferred_template = template;

        self
    }

    /// Formal requirements of selected deferred execution.
    pub fn deferred_template(&self) -> Option<&bray_symbols::DependencyContractTemplateData> {
        self.deferred_template.as_deref()
    }

    /// Returns every checked value, invocation, deferred and report contract.
    pub fn phase_contracts(&self) -> impl Iterator<Item = &BoundDependencyContract> {
        [&self.invocation, &self.result]
            .into_iter()
            .chain(self.deferred.as_ref())
            .chain(self.deferred_result.as_ref())
            .chain(self.report_contracts())
    }

    pub(super) fn is_valid_for(&self, unit: BoundUnitId) -> bool {
        self.phase_contracts().all(|contract| contract.is_valid_for(unit))
            && self.retained_inputs.iter().flatten().all(|input| input.node().unit() == unit)
    }
}
