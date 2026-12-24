use std::collections::BTreeMap;
use std::sync::Arc;

use bray_bound_tree::{
    AsyncCleanupPhases, AsyncStorageCleanupRequirement, AsyncTaskOperationKind, BoundExpressionId, BoundUnit,
    BoundUnitId, BoundUnitKind, CheckedExpressionTypes, CheckedLiteralValues, CheckedMemoryOperation,
    CheckedMemoryOperations, CheckedPatterns, CheckedSemanticSelections, CheckedStorageCleanup, StorageAccessId,
    StorageIdentityId, StoragePlan, StorageScope,
};
use bray_ir::{MirOperand, MirTargetContract, MirUnitBuilder, MirUnitKind};
use bray_symbols::{AvailableCompilerKnownSymbols, SemanticValueStore};

use crate::result::CompileTimeUnit;

use super::requirements::{InvokedDeclarations, RestatedMembers, TraitMemberCall};
use super::storage::temporary_storage_indices;

/// A borrowed view of the checked HIR and direct lookup state required by lowering.
///
/// The checker publishes the semantic analyses before this object is constructed. Lowering keeps
/// only the indexes needed by its hot lookup paths instead of certifying those analyses again.
#[derive(Clone)]
pub struct LoweringInput<'unit> {
    invoked_declarations: &'unit InvokedDeclarations,
    unit: &'unit BoundUnit,
    generator_observations: Option<&'unit bray_bound_tree::GeneratorObservations>,
    expression_types: &'unit CheckedExpressionTypes,
    patterns: &'unit CheckedPatterns,
    literal_values: &'unit CheckedLiteralValues,
    memory: &'unit CheckedMemoryOperations,
    pub(super) storage: &'unit StoragePlan,
    pub(super) temporary_storage: Arc<[(BoundExpressionId, StorageIdentityId)]>,
    cleanup: &'unit CheckedStorageCleanup,
    selections: &'unit CheckedSemanticSelections,
    symbols: &'unit AvailableCompilerKnownSymbols,
    execution_requirements: &'unit [bray_symbols::CallableExecutionRequirement],
    semantic_values: &'unit SemanticValueStore,
    constant_reference_operands: &'unit [(BoundExpressionId, MirOperand)],
    runtime_calls: &'unit [(bray_symbols::CallableDefinitionId, bray_runtime_interface::RuntimeAbiRole)],
    present_result_calls: &'unit [bray_symbols::CallableDefinitionId],
    restated_members: &'unit RestatedMembers,
    presents_result: bool,
    has_foreign_abi: bool,
    native_static_templates: &'unit [bray_symbols::StaticInstanceTemplateId],
    body_checks: Option<&'unit super::requirements::BodyChecks>,
    erased_requirement_reports: &'unit super::requirements::ErasedRequirementReports,
    operator_checks: &'unit super::requirements::OperatorChecks,
    bounds_reports: Option<super::requirements::BoundsReports>,
    proves_requirements: bool,
    unit_kind: MirUnitKind,
    target: MirTargetContract,
}

impl<'unit> LoweringInput<'unit> {
    pub(crate) fn observed_generator(&self, expression: BoundExpressionId) -> Option<BoundExpressionId> {
        self.generator_observations
            .and_then(|observations| observations.producer(expression))
    }

    pub(crate) fn observed_generator_fold(&self, expression: BoundExpressionId) -> Option<BoundExpressionId> {
        self.generator_observations
            .and_then(|observations| observations.fold(expression))
    }

    pub(crate) fn elides_generator_storage(&self, access: StorageAccessId) -> bool {
        self.generator_observations
            .is_some_and(|observations| observations.eliminates(self.storage, access))
    }

    /// Returns what the declaration of a callable that this unit invokes promises and requires.
    pub(crate) fn invoked_declaration(
        &self,
        callable: bray_symbols::CallableInstanceData,
    ) -> Option<&super::requirements::InvokedDeclaration> {
        self.invoked_declarations.get(&callable)
    }

    /// Publishes checked semantic inputs and the indexes used directly by lowering.
    #[expect(
        clippy::too_many_arguments,
        reason = "the lowering boundary consumes each independently published checker result"
    )]
    pub fn new(
        unit: &'unit BoundUnit,
        generator_observations: Option<&'unit bray_bound_tree::GeneratorObservations>,
        expression_types: &'unit CheckedExpressionTypes,
        patterns: &'unit CheckedPatterns,
        literal_values: &'unit CheckedLiteralValues,
        memory: &'unit CheckedMemoryOperations,
        storage: &'unit StoragePlan,
        cleanup: &'unit CheckedStorageCleanup,
        selections: &'unit CheckedSemanticSelections,
        symbols: &'unit AvailableCompilerKnownSymbols,
        execution_requirements: &'unit [bray_symbols::CallableExecutionRequirement],
        semantic_values: &'unit SemanticValueStore,
        constant_reference_operands: &'unit [(BoundExpressionId, MirOperand)],
        unit_kind: MirUnitKind,
        target: MirTargetContract,
        invoked_declarations: &'unit BTreeMap<
            bray_symbols::CallableInstanceData,
            super::requirements::InvokedDeclaration,
        >,
    ) -> Self {
        assert_input_owner(unit, "expression types", expression_types.unit(), expression_types.kind());

        assert_input_owner(unit, "patterns", patterns.unit(), patterns.kind());

        assert_input_owner(unit, "literal values", literal_values.unit(), literal_values.kind());

        assert_input_owner(unit, "memory operations", memory.unit(), memory.kind());
        assert_input_owner(unit, "storage plan", storage.unit(), storage.kind());

        assert_input_owner(unit, "storage cleanup", cleanup.unit(), cleanup.kind());

        assert_input_owner(unit, "semantic selections", selections.unit(), selections.kind());

        assert!(
            // The unit key is shared, so asking what kind of unit it is copies no more than a reference.
            CompileTimeUnit::try_new(unit.key().clone()).is_none_or(|unit| unit.is_checked()),
            "lowering input received a unit that is only evaluated {:?}",
            unit.key()
        );

        assert_eq!(
            literal_values.target_integer_width_bits(),
            target.machine().pointer_width_bits(),
            "checked literal values must use the selected lowering target width"
        );

        assert!(
            !matches!(unit_kind, MirUnitKind::ExecutableHost(_)),
            "source lowering input cannot use an executable-host unit kind"
        );

        Self {
            invoked_declarations,
            unit,
            generator_observations,
            expression_types,
            patterns,
            literal_values,
            memory,
            storage,
            temporary_storage: temporary_storage_indices(storage),
            cleanup,
            selections,
            symbols,
            execution_requirements,
            semantic_values,
            constant_reference_operands,
            runtime_calls: &[],
            present_result_calls: &[],
            restated_members: const { &RestatedMembers::new() },
            presents_result: false,
            has_foreign_abi: false,
            body_checks: None,
            erased_requirement_reports: &super::requirements::NO_ERASED_REQUIREMENT_REPORTS,
            operator_checks: &super::requirements::NO_OPERATOR_CHECKS,
            bounds_reports: None,
            proves_requirements: false,
            native_static_templates: &[],
            unit_kind,
            target,
        }
    }

    /// Returns the canonical checked source-shaped semantic unit.
    pub const fn unit(&self) -> &'unit BoundUnit {
        self.unit
    }

    /// Returns final types for every bound expression occurrence.
    pub const fn expression_types(&self) -> &'unit CheckedExpressionTypes {
        self.expression_types
    }

    /// Returns checked pattern operations, binding types, and match coverage.
    pub const fn patterns(&self) -> &'unit CheckedPatterns {
        self.patterns
    }

    /// Returns exact semantic choices for the unit.
    pub const fn semantic_selections(&self) -> &'unit CheckedSemanticSelections {
        self.selections
    }

    /// Returns source literals adapted to their final checked types.
    pub const fn literal_values(&self) -> &'unit CheckedLiteralValues {
        self.literal_values
    }

    /// Returns exact storage identities, relationships, and evaluated accesses.
    pub const fn storage_plan(&self) -> &'unit StoragePlan {
        self.storage
    }

    /// Returns the selected low-level operation of a call, or `None` for an ordinary call.
    pub fn memory_operation(&self, expression: BoundExpressionId) -> Option<&'unit CheckedMemoryOperation> {
        self.memory.operation(expression)
    }

    /// Returns the execution requirements that the body declares, which its frame needs from the thread that runs it.
    pub const fn execution_requirements(&self) -> &'unit [bray_symbols::CallableExecutionRequirement] {
        self.execution_requirements
    }

    /// Returns the canonical semantic values referenced by checked analysis.
    pub const fn semantic_values(&self) -> &'unit SemanticValueStore {
        self.semantic_values
    }

    /// Returns target-available compiler-known identities and behavior roles.
    pub const fn available_compiler_known_symbols(&self) -> &'unit AvailableCompilerKnownSymbols {
        self.symbols
    }

    /// Returns the checked task operation for one selected call.
    pub fn task_operation(&self, expression: BoundExpressionId) -> Option<AsyncTaskOperationKind> {
        match self.selections.expression(expression)? {
            bray_bound_tree::SemanticSelection::Call(call) => call.task_operation(),
            _ => None,
        }
    }

    /// Returns the owners each scope ends, in declaration order, with the cleanup phases their types need. A value
    /// that transfers out of the unit ends in no scope of it.
    pub(crate) fn scope_owners(&self) -> BTreeMap<StorageScope, Vec<(StorageIdentityId, AsyncCleanupPhases)>> {
        let mut owners = BTreeMap::<_, Vec<_>>::new();

        for requirement in self.cleanup.requirements() {
            if let (Some(scope), false, AsyncStorageCleanupRequirement::Cleanup(phases)) =
                (requirement.owner(), requirement.transfers(), requirement.cleanup())
            {
                owners.entry(scope).or_default().push((requirement.identity(), phases));
            }
        }

        owners
    }

    /// Returns the storage that belongs to each scope, in declaration order. A value that transfers out of the unit
    /// belongs to no scope of it.
    pub(crate) fn scope_storage(&self) -> BTreeMap<StorageScope, Vec<StorageIdentityId>> {
        let mut storage = BTreeMap::<_, Vec<_>>::new();

        for requirement in self.cleanup.requirements() {
            if let (Some(scope), false) = (requirement.owner(), requirement.transfers()) {
                storage.entry(scope).or_default().push(requirement.identity());
            }
        }

        storage
    }

    /// Returns the cleanup phases the type of a storage identity needs, or `None` when it needs none.
    pub(crate) fn owner_cleanup_phases(&self, identity: StorageIdentityId) -> Option<AsyncCleanupPhases> {
        match self.cleanup.requirement(identity)?.cleanup() {
            AsyncStorageCleanupRequirement::Cleanup(phases) => Some(phases),
            _ => None,
        }
    }

    pub(crate) fn cleanup_type(&self, ty: bray_symbols::TypeId) -> Option<&bray_bound_tree::StorageCleanupType> {
        self.cleanup.cleanup_type(ty)
    }

    /// Returns whether a scope of this unit ends the value of a storage identity.
    pub(crate) fn requires_lifecycle_storage(&self, storage: StorageIdentityId) -> bool {
        self.cleanup
            .requirement(storage)
            .is_some_and(|requirement| requirement.owner().is_some() && !requirement.transfers())
            && self.owner_cleanup_phases(storage).is_some()
            && !self
                .storage
                .root_access(storage)
                .is_some_and(|access| self.elides_generator_storage(access))
    }

    /// Adds explicit runtime imports resolved from trusted source bindings.
    pub fn with_runtime_calls(
        mut self,
        calls: &'unit [(bray_symbols::CallableDefinitionId, bray_runtime_interface::RuntimeAbiRole)],
    ) -> Self {
        self.runtime_calls = calls;

        self
    }

    /// Adds the callables that declare `T` where the trait member they stand for returns `T?`, and whether the body
    /// being lowered belongs to such a callable. Those callables return the trait member's `T?`.
    pub fn with_present_results(mut self, calls: &'unit [bray_symbols::CallableDefinitionId], body: bool) -> Self {
        self.present_result_calls = calls;
        self.presents_result = body;

        self
    }

    /// Adds the members of trait refinements that calls follow.
    pub const fn with_restated_members(mut self, members: &'unit RestatedMembers) -> Self {
        self.restated_members = members;

        self
    }

    /// Returns the members of trait refinements that a call of a trait member for a type follows, when there are any.
    pub(crate) fn restated_members(&self, called: TraitMemberCall) -> Option<&'unit [TraitMemberCall]> {
        self.restated_members.get(&called).map(Vec::as_slice)
    }

    /// Whether a call of `declaration` returns the `T?` of a trait member where the declaration says `T`.
    pub(crate) fn presents_result(&self, declaration: bray_symbols::CallableDefinitionId) -> bool {
        self.present_result_calls.contains(&declaration)
    }

    /// Whether the body being lowered returns the `T?` of a trait member where its declaration says `T`.
    pub(crate) const fn body_presents_result(&self) -> bool {
        self.presents_result
    }

    /// Says whether the body's callable has another ABI than Bray's, so its caller doesn't count what values need.
    pub const fn with_foreign_abi(mut self, has_foreign_abi: bool) -> Self {
        self.has_foreign_abi = has_foreign_abi;

        self
    }

    /// Whether the body's callable has another ABI than Bray's.
    pub(crate) const fn has_foreign_abi(&self) -> bool {
        self.has_foreign_abi
    }

    /// Borrows the contract entries that this body checks itself.
    pub const fn with_body_checks(mut self, checks: Option<&'unit super::requirements::BodyChecks>) -> Self {
        self.body_checks = checks;

        self
    }

    /// Says whether the flow checker proves even the asserted requirements of calls, because nothing can check them
    /// when the body runs at compile time.
    pub const fn with_proven_requirements(mut self, proves_requirements: bool) -> Self {
        self.proves_requirements = proves_requirements;

        self
    }

    pub(crate) const fn proves_requirements(&self) -> bool {
        self.proves_requirements
    }

    pub(crate) const fn body_checks(&self) -> Option<&'unit super::requirements::BodyChecks> {
        self.body_checks
    }

    pub(crate) fn asserted_postconditions(&self) -> &'unit [super::requirements::AssertedPostcondition] {
        self.body_checks.map_or(&[], |checks| &checks.postconditions)
    }

    /// Borrows the reports of the asserted requirements without a message of the callable
    /// values that this unit calls.
    pub fn with_erased_requirement_reports(
        mut self,
        reports: &'unit super::requirements::ErasedRequirementReports,
    ) -> Self {
        self.erased_requirement_reports = reports;

        self
    }

    /// Borrows the checks of the asserted requirements of the built-in operators that this unit applies.
    pub fn with_operator_checks(mut self, checks: &'unit super::requirements::OperatorChecks) -> Self {
        self.operator_checks = checks;

        self
    }

    /// Makes this unit check its indexes and slice ranges, and gives what a failed check reports.
    pub const fn with_bounds_reports(mut self, reports: Option<super::requirements::BoundsReports>) -> Self {
        self.bounds_reports = reports;

        self
    }

    /// Returns what a failed check of an index or a slice range reports, or `None` if this unit checks none. A body that
    /// proves requirements checks none.
    pub(crate) const fn bounds_reports(&self) -> Option<super::requirements::BoundsReports> {
        if self.proves_requirements {
            return None;
        }

        self.bounds_reports
    }

    /// Returns the checks of the asserted requirements of a built-in operator on operands of type `ty`. A body that
    /// proves requirements checks none.
    pub(crate) fn operator_checks(
        &self,
        operator: bray_bound_tree::BoundOperator,
        unary: bool,
        ty: bray_symbols::TypeId,
    ) -> &'unit [super::requirements::EntryCheck] {
        if self.proves_requirements {
            return &[];
        }

        self.operator_checks.get(&(operator, unary, ty)).map_or(&[], |checks| checks)
    }

    /// Returns the report of an asserted requirement without a message of a callable value of
    /// `callable_type`.
    pub(crate) fn erased_requirement_report(
        &self,
        callable_type: bray_symbols::TypeId,
        condition: bray_symbols::ConstantTermId,
    ) -> bray_symbols::ConstantValueId {
        *self
            .erased_requirement_reports
            .get(&(callable_type, condition))
            .unwrap_or_else(|| panic!("asserted requirement {condition:?} of {callable_type:?} has its report"))
    }

    /// Returns the runtime role of an explicitly bound imported callable.
    pub(crate) fn runtime_call(
        &self,
        declaration: bray_symbols::CallableDefinitionId,
    ) -> Option<bray_runtime_interface::RuntimeAbiRole> {
        self.runtime_calls
            .iter()
            .find_map(|(candidate, role)| (*candidate == declaration).then_some(*role))
    }

    /// Adds declarations whose source references produce provider-owned native addresses.
    pub fn with_native_static_templates(mut self, templates: &'unit [bray_symbols::StaticInstanceTemplateId]) -> Self {
        self.native_static_templates = templates;

        self
    }

    /// Returns whether one selected static reference produces a native storage address.
    pub fn is_native_static(&self, template: bray_symbols::StaticInstanceTemplateId) -> bool {
        self.native_static_templates.contains(&template)
    }

    /// Returns the closed value reached by one constant reference occurrence.
    pub fn constant_reference_operand(&self, expression: BoundExpressionId) -> Option<&MirOperand> {
        self.constant_reference_operands
            .binary_search_by_key(&expression, |(expression, _)| *expression)
            .ok()
            .map(|index| &self.constant_reference_operands[index].1)
    }

    /// Returns the MIR representation category selected for this source unit.
    pub const fn unit_kind(&self) -> &MirUnitKind {
        &self.unit_kind
    }

    /// Returns target analysis selected for lowering this unit.
    pub const fn target(&self) -> &MirTargetContract {
        &self.target
    }

    /// Creates the canonical source-unit MIR builder for this input.
    pub fn mir_builder(&self) -> MirUnitBuilder {
        // The lowerer retains its checked input while the builder owns the immutable target analysis.
        MirUnitBuilder::for_bound(
            bray_mir_construction::MirConstructionCapability::obtain(),
            self.unit.identity(),
            self.unit_kind.clone(),
            self.target.clone(),
        )
    }
}

fn assert_input_owner(unit: &BoundUnit, input_name: &str, actual_unit: BoundUnitId, actual_kind: BoundUnitKind) {
    assert_eq!(
        actual_unit,
        unit.unit(),
        "checked {input_name} belongs to a different bound unit"
    );

    assert_eq!(
        actual_kind,
        unit.key().kind(),
        "checked {input_name} belongs to a different bound-unit category"
    );
}

#[cfg(test)]
mod tests {
    use bray_bound_tree::{
        BoundExpression, BoundExpressionId, BoundNodeOrigin, BoundStructuredExpression, BoundStructuredExpressionKind,
        BoundTreeBuilder, BoundUnit, CheckedExpressionTypes, CheckedLiteralValues, CheckedMemoryOperations,
        CheckedPatterns, CheckedSemanticSelections, CheckedStorageCleanup, StorageAccess, StorageAccessPurpose,
        StorageAccessRoot, StorageIdentity, StoragePlanBuilder,
    };
    use bray_symbols::testing::available_compiler_known_symbols;
    use bray_symbols::{SemanticValueStore, TypeData};
    use bray_testing::{test_bound_unit, test_mir_target, test_runtime_default_unit};

    use super::LoweringInput;

    #[test]
    fn input_borrows_the_canonical_unit_and_matching_side_analysis() {
        let unit = test_bound_unit(4);

        let analysis = empty_expression_inputs(&unit);
        let input = lowering_input(&unit, (&analysis).into());

        assert!(std::ptr::eq(input.unit(), &unit));
        assert!(std::ptr::eq(input.expression_types(), &analysis.types));
        assert!(std::ptr::eq(input.patterns(), &analysis.patterns));

        assert!(std::ptr::eq(input.semantic_selections(), &analysis.selections));

        assert!(std::ptr::eq(input.literal_values(), &analysis.literals));
        assert!(std::ptr::eq(input.storage_plan(), &analysis.storage));

        assert!(std::ptr::eq(input.cleanup, &analysis.cleanup));

        assert!(std::ptr::eq(input.semantic_values(), &analysis.values));

        assert!(std::ptr::eq(
            input.available_compiler_known_symbols(),
            available_compiler_known_symbols()
        ));
    }

    #[test]
    fn temporary_lookup_uses_the_declared_value_slot_and_shared_indices() {
        let mut expression = None;

        let unit = test_runtime_default_unit(41, |tree, origin| {
            let root = push_unit_expression(tree, origin);

            expression = Some(root);

            root
        });

        let expression = expression.expect("fixture source must contain the selected expression");
        let mut analysis = empty_expression_inputs(&unit);

        let first_type = analysis
            .values
            .intern_type(TypeData::tuple([]))
            .expect("fixture type must be interned");

        let second_type = analysis
            .values
            .intern_type(TypeData::Nullable(first_type))
            .expect("fixture type must be interned");

        let mut storage = StoragePlanBuilder::new(unit.unit(), unit.key().kind());
        let mut identities = Vec::new();

        for (index, ty) in [first_type, second_type, second_type].into_iter().enumerate() {
            let identity = storage
                .push_identity(if index == 2 {
                    StorageIdentity::Evaluated(expression)
                } else {
                    StorageIdentity::Temporary(expression)
                })
                .expect("fixture identity must fit its identity space");

            storage
                .set_identity_type(identity, ty)
                .expect("fixture `set_identity_type` call must succeed");

            identities.push(identity);
        }

        storage
            .set_value_slot(expression, identities[2])
            .expect("fixture declares one actual evaluated result independently of source temporaries");

        analysis.storage = storage.finish();

        let input = lowering_input(&unit, (&analysis).into());

        assert_eq!(input.temporary_storage(expression, first_type), None);

        assert_eq!(input.temporary_storage(expression, second_type), Some(identities[2]));

        assert!(std::sync::Arc::ptr_eq(
            &input.temporary_storage,
            &input.clone().temporary_storage
        ));
    }

    #[test]
    fn storage_lookup_preserves_evaluation_order_and_exact_invocation() {
        let mut expressions = Vec::new();

        let unit = test_runtime_default_unit(42, |tree, origin| {
            let first = push_unit_expression(tree, origin);
            let second = push_unit_expression(tree, origin);

            expressions.extend([first, second]);

            second
        });

        let first = expressions[0];
        let second = expressions[1];
        let kind = unit.key().kind();
        let mut analysis = empty_expression_inputs(&unit);

        let ty = analysis
            .values
            .intern_type(TypeData::tuple([]))
            .expect("fixture type must be interned");

        let mut storage = StoragePlanBuilder::new(unit.unit(), kind);

        let identity = storage
            .push_identity(StorageIdentity::Temporary(first))
            .expect("fixture identity must fit its identity space");

        let mut accesses = Vec::new();

        for _ in 0..2 {
            accesses.push(
                storage
                    .push_access(StorageAccess::new(
                        StorageAccessRoot::Storage(identity),
                        [],
                        ty,
                        unit.key().source(),
                        false,
                    ))
                    .expect("fixture access must fit its identity space"),
            );
        }

        let plans = [
            (second, StorageAccessPurpose::Read, accesses[0]),
            (first, StorageAccessPurpose::Write, accesses[0]),
            (first, StorageAccessPurpose::ValueTransfer, accesses[1]),
        ];

        for (expression, purpose, access) in plans {
            storage
                .plan_access(expression.into(), expression, purpose, access)
                .expect("fixture `plan_access` call must succeed");
        }

        storage
            .plan_occurrence_access(
                bray_bound_tree::BoundExecutionSite::CallInput {
                    expression: first,
                    ordinal: bray_symbols::SymbolOrdinal::new(0),
                },
                first,
                StorageAccessPurpose::ValueTransfer,
                accesses[1],
            )
            .expect("fixture invocation access must retain its distinct occurrence");

        analysis.storage = storage.finish();

        let input = lowering_input(&unit, (&analysis).into());
        let plans = analysis.storage.access_plans();

        assert_eq!(input.storage_plan().node_plans(first.into()).collect::<Vec<_>>(), plans[1..3]);

        assert_eq!(input.storage_plan().node_plans(second.into()).collect::<Vec<_>>(), plans[..1]);

        assert_eq!(
            input
                .storage_plan()
                .occurrence_plans(bray_bound_tree::BoundExecutionSite::CallInput {
                    expression: first,
                    ordinal: bray_symbols::SymbolOrdinal::new(0),
                })
                .collect::<Vec<_>>(),
            plans[3..]
        );
    }

    #[test]
    fn input_is_safe_to_share_between_lowering_workers() {
        fn assert_send_sync<T: Send + Sync>() {}

        assert_send_sync::<LoweringInput<'static>>();
    }

    fn push_unit_expression(tree: &mut BoundTreeBuilder, origin: BoundNodeOrigin) -> BoundExpressionId {
        tree.push_expression(BoundExpression::Structured(BoundStructuredExpression::new(
            origin,
            BoundStructuredExpressionKind::Unit,
            [],
            [],
            [],
            None,
            false,
        )))
        .unwrap_or_else(|error| panic!("test unit expression must fit: {error:?}"))
    }

    struct ExpressionInputs {
        types: CheckedExpressionTypes,
        patterns: CheckedPatterns,
        selections: CheckedSemanticSelections,
        literals: CheckedLiteralValues,
        storage: bray_bound_tree::StoragePlan,
        memory: CheckedMemoryOperations,
        cleanup: CheckedStorageCleanup,
        values: SemanticValueStore,
    }

    #[derive(Clone, Copy)]
    struct ExpressionInputReferences<'inputs> {
        types: &'inputs CheckedExpressionTypes,
        patterns: &'inputs CheckedPatterns,
        selections: &'inputs CheckedSemanticSelections,
        literals: &'inputs CheckedLiteralValues,
        storage: &'inputs bray_bound_tree::StoragePlan,
        memory: &'inputs CheckedMemoryOperations,
        cleanup: &'inputs CheckedStorageCleanup,
        values: &'inputs SemanticValueStore,
    }

    impl<'inputs> From<&'inputs ExpressionInputs> for ExpressionInputReferences<'inputs> {
        fn from(analysis: &'inputs ExpressionInputs) -> Self {
            Self {
                types: &analysis.types,
                patterns: &analysis.patterns,
                selections: &analysis.selections,
                literals: &analysis.literals,
                storage: &analysis.storage,
                memory: &analysis.memory,
                cleanup: &analysis.cleanup,
                values: &analysis.values,
            }
        }
    }

    fn lowering_input<'inputs>(
        unit: &'inputs BoundUnit,
        analysis: ExpressionInputReferences<'inputs>,
    ) -> LoweringInput<'inputs> {
        LoweringInput::new(
            unit,
            None,
            analysis.types,
            analysis.patterns,
            analysis.literals,
            analysis.memory,
            analysis.storage,
            analysis.cleanup,
            analysis.selections,
            available_compiler_known_symbols(),
            &[],
            analysis.values,
            &[],
            bray_ir::MirUnitKind::Synchronous,
            test_mir_target(),
            &crate::input::EMPTY_INVOKED_DECLARATIONS,
        )
    }

    fn empty_expression_inputs(unit: &BoundUnit) -> ExpressionInputs {
        let types = CheckedExpressionTypes::new(unit.unit(), unit.key().kind(), []);
        let patterns = CheckedPatterns::new(unit.unit(), unit.key().kind(), [], [], [], []);

        let selections = CheckedSemanticSelections::try_new(unit, &types, [])
            .unwrap_or_else(|error| panic!("empty selections must validate: {error:?}"));

        let values = semantic_values();

        let literals =
            CheckedLiteralValues::try_new(unit, &types, &values, test_mir_target().machine().pointer_width_bits(), [])
                .unwrap_or_else(|error| panic!("empty literal values must validate: {error:?}"));

        let storage = StoragePlanBuilder::new(unit.unit(), unit.key().kind()).finish();

        let memory = CheckedMemoryOperations::try_new(unit.unit(), unit.key().kind(), [], false)
            .unwrap_or_else(|error| panic!("empty memory operations must validate: {error:?}"));

        let cleanup = CheckedStorageCleanup::new(unit.unit(), unit.key().kind(), Vec::new(), []);

        ExpressionInputs {
            types,
            patterns,
            selections,
            literals,
            storage,
            memory,
            cleanup,
            values,
        }
    }

    fn semantic_values() -> SemanticValueStore {
        SemanticValueStore::try_new().unwrap_or_else(|error| panic!("semantic value store must initialize: {error:?}"))
    }
}
