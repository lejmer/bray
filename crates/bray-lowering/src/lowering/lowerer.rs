use std::collections::{BTreeMap, BTreeSet};

use bray_bound_tree::{
    BoundCallableBodyKind, BoundExpressionId, BoundNodeOrigin, BoundUnitRoot, StorageIdentity, StorageIdentityId,
    StorageScope,
};
use bray_declarations::SyntaxAnchor;
use bray_ir::{
    MirBlockId, MirBlockKind, MirFrameDescriptor, MirFrameState, MirFrameStateId, MirOperand, MirPlace,
    MirRequiredProof, MirSourceAnchor, MirStorageId, MirTerminatorKind, MirUnit, MirUnitBuilder,
};
use bray_runtime_interface::ProtectedFrameAbiVersions;
use bray_symbols::{TypeData, TypeId};

use super::LoweringError;
use crate::LoweringInput;

#[derive(Clone)]
pub(super) enum YieldTarget {
    Result {
        syntax: SyntaxAnchor,
        block: MirBlockId,
        result_type: TypeId,
        success_type: Option<TypeId>,
        scope_depth: usize,
    },
    GeneratorObservation {
        syntax: SyntaxAnchor,
        folds: [MirPlace; 2],
    },
    Generator {
        /// The iteration that fills the generator.
        region: BoundExpressionId,
        syntax: SyntaxAnchor,
        destination: MirPlace,
        element_type: TypeId,
        array_counts: Option<ArrayCounts>,
    },
}

/// Counts what an array generator yields.
#[derive(Clone)]
pub(super) struct ArrayCounts {
    /// How many elements the array has, which is where the next one goes.
    pub(super) elements: MirPlace,
    /// How many elements the current iteration yielded. The flow checker proves from it that each iteration yields one.
    /// The number of all elements can't prove that, because the check doesn't know that it never wraps around.
    pub(super) yields: MirPlace,
}

impl YieldTarget {
    pub(super) const fn syntax(&self) -> SyntaxAnchor {
        match self {
            Self::Result { syntax, .. }
            | Self::Generator { syntax, .. }
            | Self::GeneratorObservation { syntax, .. } => *syntax,
        }
    }

    /// Returns the type of what a generator produces, when an iteration is the one that fills it. An iteration inside
    /// that one has nothing to fill.
    pub(super) fn filled_by(&self, iteration: BoundExpressionId) -> Option<TypeId> {
        match self {
            Self::Generator { region, destination, .. } if *region == iteration => Some(destination.ty()),
            Self::Generator { .. } | Self::GeneratorObservation { .. } | Self::Result { .. } => None,
        }
    }
}

pub(super) struct LoopTarget {
    pub(super) syntax: SyntaxAnchor,
    pub(super) continue_block: MirBlockId,
    pub(super) break_block: MirBlockId,
    pub(super) result_type: TypeId,
    pub(super) scope_depth: usize,
    pub(super) filled_array: Option<FilledArray>,
}

/// The array that the iterations of an array generator fill. Each of them adds one element.
#[derive(Clone, Copy)]
pub(super) struct FilledArray {
    /// The storage that counts the elements of one iteration.
    pub(super) yields: MirStorageId,
    pub(super) ty: TypeId,
}

impl FilledArray {
    /// Returns what must hold where an iteration ends.
    pub(super) const fn one_yield(self) -> MirRequiredProof {
        MirRequiredProof::OneYield { yields: self.yields, array: self.ty }
    }
}

pub(super) struct CatchTarget {
    pub(super) block: MirBlockId,
    pub(super) report_type: TypeId,
    pub(super) scope_depth: usize,
}

pub(super) struct Lowerer<'unit> {
    pub(super) input: LoweringInput<'unit>,
    pub(super) builder: MirUnitBuilder,
    pub(super) storages: BTreeMap<StorageIdentityId, MirStorageId>,
    // Cleanup guards can reserve temporary storage before its producer has been evaluated.
    pub(super) initialized_temporaries: BTreeSet<StorageIdentityId>,
    pub(super) guard_bindings: Vec<BTreeMap<StorageIdentityId, MirPlace>>,
    pub(super) parameter_positions: BTreeMap<StorageIdentityId, u32>,
    /// Whether the guards of each asserted postcondition entry held at entry, in entry order.
    /// An entry outside every guarded group has none.
    pub(super) postcondition_guards: Vec<Option<MirPlace>>,
    pub(super) active_scopes: Vec<bray_bound_tree::StorageScope>,
    /// The owners each scope ends, in declaration order, with the cleanup phases their types need.
    pub(super) scope_owners:
        BTreeMap<bray_bound_tree::StorageScope, Vec<(StorageIdentityId, bray_bound_tree::AsyncCleanupPhases)>>,
    pub(super) scope_ends: super::cleanup::ScopeEnds,
    /// The with expression whose body each scope is.
    pub(super) scoped_uses: BTreeMap<bray_bound_tree::StorageScope, bray_bound_tree::BoundExpressionId>,
    /// Whether the body's locals are cleaned up, so a cleanup of the parameter scope covers only
    /// the parameters.
    pub(super) body_locals_finished: bool,
    pub(super) scoped_guards: BTreeMap<bray_bound_tree::BoundExpressionId, super::scoped::ScopedCleanup>,
    pub(super) yield_targets: Vec<YieldTarget>,
    pub(super) generator_observations: BTreeMap<bray_bound_tree::BoundExpressionId, [MirPlace; 2]>,
    pub(super) loop_targets: Vec<LoopTarget>,
    pub(super) catch_targets: Vec<CatchTarget>,
    pub(super) input_temporaries: Vec<super::inputs::InputTemporary>,
    pub(super) frame_states: Vec<MirFrameState>,
    pub(super) completion_cleanup: Option<bray_ir::MirPlace>,
    pub(super) initial_broadcast: Option<MirBlockId>,
    pub(super) synchronous_disposal: Option<bray_ir::MirFrameStateId>,
    /// Whether the frame can't suspend in the cleanup being lowered, because synchronous code runs it.
    pub(super) synchronous_cleanup: bool,
    pub(super) broadcast_outcome: Option<(crate::cleanup_outcome::CleanupOutcome, MirBlockId)>,
    pub(super) cleanup_outcome: Option<crate::cleanup_outcome::CleanupOutcome>,
    /// How control leaves at the cleanup candidates being placed.
    pub(super) cleanup_exit: bray_ir::MirCleanupExit,
    /// The receiver of the destructor being lowered, which the destructor's owner ends after the body.
    pub(super) consumed_receiver: Option<StorageIdentityId>,
    pub(super) abnormal_cleanup_machine: Option<super::cleanup::AbnormalCleanupMachine>,
    pub(super) terminal_state_blocks: std::collections::HashMap<super::cleanup::TerminalState, MirBlockId>,
    pub(super) cleanup_transfer_places: std::collections::HashMap<(bray_ir::MirStorageKind, TypeId), bray_ir::MirPlace>,
}

/// Lowers one complete checked semantic unit into validated backend-independent MIR.
pub fn lower_unit(input: LoweringInput<'_>) -> Result<MirUnit, LoweringError> {
    Lowerer::new(input).lower()
}

/// Maps the body scope of each with expression to that expression.
fn scoped_uses(
    input: &LoweringInput<'_>,
) -> BTreeMap<bray_bound_tree::StorageScope, bray_bound_tree::BoundExpressionId> {
    input
        .semantic_selections()
        .entries()
        .iter()
        .filter_map(|entry| {
            let bray_bound_tree::SemanticSelection::ScopedUse(scoped) = entry.selection() else {
                return None;
            };

            let Some(bray_bound_tree::BoundExpression::Structured(expression)) =
                input.unit().view().expression(scoped.expression())
            else {
                panic!("selected scoped use retains its structured expression");
            };

            let [body] = expression.blocks() else {
                panic!("selected scoped use retains its sole body");
            };

            Some((bray_bound_tree::StorageScope::Block(*body), scoped.expression()))
        })
        .collect()
}

impl<'unit> Lowerer<'unit> {
    fn new(input: LoweringInput<'unit>) -> Self {
        let builder = input.mir_builder();
        let parameter_positions = parameter_positions(input.storage_plan());
        let scope_owners = input.scope_owners();
        let scope_ends = super::cleanup::ScopeEnds::new(&input);
        let scoped_uses = scoped_uses(&input);
        let consumed_receiver = super::receiver::consumed_receiver(&input);

        Self {
            input,
            builder,
            storages: BTreeMap::new(),
            initialized_temporaries: BTreeSet::new(),
            guard_bindings: Vec::new(),
            parameter_positions,
            postcondition_guards: Vec::new(),
            active_scopes: Vec::new(),
            scope_owners,
            scope_ends,
            scoped_uses,
            body_locals_finished: false,
            scoped_guards: BTreeMap::new(),
            yield_targets: Vec::new(),
            generator_observations: BTreeMap::new(),
            loop_targets: Vec::new(),
            catch_targets: Vec::new(),
            input_temporaries: Vec::new(),
            frame_states: Vec::new(),
            completion_cleanup: None,
            initial_broadcast: None,
            synchronous_disposal: None,
            synchronous_cleanup: false,
            broadcast_outcome: None,
            cleanup_outcome: None,
            cleanup_exit: bray_ir::MirCleanupExit::Successful,
            consumed_receiver,
            abnormal_cleanup_machine: None,
            terminal_state_blocks: std::collections::HashMap::new(),
            cleanup_transfer_places: std::collections::HashMap::new(),
        }
    }

    /// Whether this body returns the `T?` of a trait member where its declaration says `T`.
    pub(super) fn presents_result(&self) -> bool {
        self.input.body_presents_result() && matches!(self.input.unit().root(), BoundUnitRoot::CallableBody { .. })
    }

    /// Returns the type that the body returns, which is the trait member's `T?` where the declaration says `T`.
    pub(super) fn returned_result_type(&self) -> Result<Option<TypeId>, LoweringError> {
        let result = self.input.expression_types().callable_result_type();

        match result {
            Some(result) if self.presents_result() => Ok(Some(
                self.input
                    .semantic_values()
                    .intern_type(bray_symbols::TypeData::Nullable(result))?,
            )),
            result => Ok(result),
        }
    }

    /// Returns the value that the body returns for a completed result `value`: its present state where the body
    /// returns the trait member's `T?`.
    pub(super) fn present_result(
        &mut self,
        block: MirBlockId,
        source: &MirSourceAnchor,
        value: MirOperand,
    ) -> Result<MirOperand, LoweringError> {
        if !self.presents_result() {
            return Ok(value);
        }

        let result = self
            .returned_result_type()?
            .expect("a body that presents a result has a result type");

        let commit = self.builder.push_operation(
            block,
            Self::retained_source(source),
            bray_ir::MirOperationKind::Aggregate(bray_ir::MirAggregate::new(
                bray_ir::MirAggregateKind::NullablePresent,
                [value],
            )),
            Some(result),
        )?;

        Ok(MirOperand::Value(commit.result().expect("an aggregate produces its value")))
    }

    fn lower(mut self) -> Result<MirUnit, LoweringError> {
        let root = self.input.unit().root();
        let source = self.source(BoundNodeOrigin::source(self.input.unit().key().source()));

        let entry = self
            .builder
            .push_block(Self::retained_source(&source), MirBlockKind::Ordinary)?;

        let completion = match root {
            BoundUnitRoot::CallableBody { body, .. } | BoundUnitRoot::AnonymousCallable { body, .. } => {
                let body_id = body;

                let body = self.input.unit().view().callable_body(body_id).unwrap_or_else(|| {
                    panic!("lowering contract violation: MissingBoundNode {value:?}", value = body_id)
                });

                let block = match body.kind() {
                    BoundCallableBodyKind::Block(block) => block,
                    BoundCallableBodyKind::Error(_) => {
                        panic!("lowering contract violation: RecoveredBoundNode {value:?}", value = body_id);
                    }
                };

                self.lower_block(block, entry)?
            }
            BoundUnitRoot::Expression(expression) => {
                let scope = StorageScope::Unit(expression);

                self.active_scopes.push(scope);

                let lowered = self.lower_expression(expression, entry)?;
                let lowered = self.finish_expression_scope(scope, expression, lowered)?;

                self.active_scopes.pop();

                lowered
            }
            BoundUnitRoot::ExpressionSequence(block) => self.lower_block(block, entry)?,
        };

        if let Some(block) = completion.block {
            // A body that has to return a result must not reach its end, which the flow checker proves.
            let required_result = matches!(
                root,
                BoundUnitRoot::CallableBody { .. } | BoundUnitRoot::AnonymousCallable { .. }
            ) && match self.input.expression_types().callable_result_type() {
                Some(result) => self.type_representation(result) != Some(bray_compiler_known::RepresentationRole::Unit),
                None => false,
            };

            let reachable = self.builder.is_reachable(entry, block);

            if required_result || !reachable {
                self.builder
                    .set_terminator(block, completion.source, MirTerminatorKind::Unreachable);

                if required_result && reachable {
                    self.builder.require_proof(block, bray_ir::MirRequiredProof::NoResult);
                }
            } else if self.input.unit_kind().protected_frame().is_some() {
                let result_type = self.input.expression_types().callable_result_type().unwrap_or_else(|| {
                    panic!(
                        "lowering contract violation: protected-frame unit {:?} has no callable result type",
                        self.input.unit().key()
                    )
                });

                let value = completion.value.unwrap_or_else(|| self.unit_operand(result_type));

                self.publish_completion(block, &completion.source, value)?;
            } else {
                self.return_completed(block, &completion.source, completion.value)?;
            }
        }

        let completion_state = if self.input.unit_kind().protected_frame().is_some() {
            let result_type = self
                .returned_result_type()?
                .expect("protected frame retains its checked result type");

            self.frame_completion(&source, result_type)?
        } else {
            None
        };

        let receiver = self.push_receiver_cleanup(&source)?;

        self.builder.set_cleanup_continuation(receiver);
        self.record_scope_ends();

        if let Some(frame) = self.input.unit_kind().protected_frame() {
            let result_type = self.returned_result_type()?.unwrap_or_else(|| {
                panic!(
                    "lowering contract violation: protected frame {frame:?} in unit {:?} has no callable result type",
                    self.input.unit().key()
                )
            });

            let initial = MirFrameState::new(MirFrameStateId::new(0), entry, self.initial_frame_retention());

            let runtime_abi = self.input.target().runtime_abi();

            let descriptor = MirFrameDescriptor::new(
                frame,
                runtime_abi,
                ProtectedFrameAbiVersions::uniform(runtime_abi),
                result_type,
                completion_state,
                std::iter::once(initial).chain(self.frame_states),
            )?;

            self.builder.set_frame_descriptor(
                descriptor
                    .with_optional_result(matches!(
                        self.input.semantic_values().type_data(result_type),
                        TypeData::Nullable(_)
                    ))
                    .with_synchronous_disposal(self.synchronous_disposal),
            );
        }

        let unit = self.builder.finish(entry);

        if let Err(error) = unit.validate() {
            panic!("lowering produced invalid MIR for {:?}: {error}", unit.key());
        }

        Ok(unit)
    }

    pub(super) fn source(&self, origin: BoundNodeOrigin) -> MirSourceAnchor {
        MirSourceAnchor::source(origin)
    }

    pub(super) fn retained_source(source: &MirSourceAnchor) -> MirSourceAnchor {
        // Every MIR record owns provenance while sharing its immutable source-backed data.
        source.clone()
    }

    pub(super) fn retained_operand(operand: &MirOperand) -> MirOperand {
        // Independent MIR records must own the same immutable operand descriptor.
        operand.clone()
    }

    pub(super) fn retained_place(place: &MirPlace) -> MirPlace {
        // Independent MIR records must own the same immutable place descriptor.
        place.clone()
    }

    pub(super) fn guard_binding(&self, identity: StorageIdentityId) -> Option<&MirPlace> {
        self.guard_bindings.iter().rev().find_map(|bindings| bindings.get(&identity))
    }
}

/// Numbers the inputs of a unit. The declared ones come first, then the result, and then what `old` names. That has the
/// distance from the result that its input has from the start.
fn parameter_positions(plan: &bray_bound_tree::StoragePlan) -> BTreeMap<StorageIdentityId, u32> {
    let inputs = |is_wanted: fn(&StorageIdentity) -> bool| {
        plan.identity_entries()
            .filter(move |(_, identity)| is_parameter_identity(identity) && is_wanted(identity))
    };

    let declared = inputs(|identity| matches!(identity, StorageIdentity::Receiver(_)))
        .chain(inputs(|identity| {
            !matches!(
                identity,
                StorageIdentity::Receiver(_) | StorageIdentity::PostconditionResult(_) | StorageIdentity::Entry(_)
            )
        }))
        .collect::<Vec<_>>();

    let result = declared.len();

    let mut positions = declared
        .iter()
        .map(|(storage, _)| *storage)
        .chain(
            inputs(|identity| matches!(identity, StorageIdentity::PostconditionResult(_))).map(|(storage, _)| storage),
        )
        .zip(0..)
        .collect::<BTreeMap<_, _>>();

    for (storage, identity) in inputs(|identity| matches!(identity, StorageIdentity::Entry(_))) {
        let StorageIdentity::Entry(input) = identity else {
            unreachable!("only what `old` names is left");
        };

        let input = StorageIdentity::from(input);

        let position = declared
            .iter()
            .position(|(_, identity)| *identity == input)
            .expect("`old` names a declared input");

        let position = u32::try_from(result + 1 + position).expect("the number of inputs fits");

        positions.insert(storage, position);
    }

    positions
}

/// Whether a storage holds something that the unit gets from outside.
pub(super) const fn is_parameter_identity(identity: &StorageIdentity) -> bool {
    matches!(
        identity,
        StorageIdentity::Parameter(_)
            | StorageIdentity::Receiver(_)
            | StorageIdentity::AnonymousParameter(_)
            | StorageIdentity::PredicateParameter(_)
            | StorageIdentity::ContractParameter(_)
            | StorageIdentity::PostconditionResult(_)
            | StorageIdentity::Entry(_)
    )
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::Arc;

    use bray_bound_tree::{
        BoundArgument, BoundBinaryExpression, BoundBlock, BoundBlockItem, BoundCallExpression, BoundCallResult,
        BoundCallableBody, BoundCallableTarget, BoundControlTransferExpression, BoundControlTransferKind,
        BoundErrorExpression, BoundExpression, BoundExpressionId, BoundLiteralExpression, BoundLiteralKind,
        BoundNameExpression, BoundOperator, BoundReferenceTarget, BoundResolvedCall, BoundStructuredExpression,
        BoundStructuredExpressionKind, BoundTreeBuilder, BoundUnit, BoundUnitId, BoundUnitRoot, CheckedExpressionTypes,
        CheckedLiteralValueEntry, CheckedLiteralValues, CheckedMemoryOperation, CheckedMemoryOperationKind,
        CheckedMemoryOperations, CheckedPatterns, CheckedSemanticSelections, ExpressionTypeEntry, ExpressionTypeResult,
        ExpressionTypeStatus, InlineAssemblyContract, MemoryAddressKind, MemoryCopyKind, MemoryLayoutQueryKind,
        MemoryOffsetUnit, MemoryOrder, MemoryReadKind, OperatorTarget, SelectedArgument, SelectedCall,
        SelectedCallableReference, SelectedConversion, SelectedOperation, SelectedPropagation,
        SelectedPropagationBoundary, SemanticSelection, SemanticSelectionEntry, StoragePlanBuilder,
        VolatileAddressSpace,
    };
    use bray_ir::{MirBinaryOperator, MirCallArgument, MirOperationKind, MirTerminatorKind, MirUnitKind};
    use bray_symbols::testing::available_compiler_known_symbols;
    use bray_symbols::{
        CallableAbi, CallableConstness, CallableDefinitionId, CallableExecution, CallableInstanceData,
        CallableParameterDefaultProviderSymbolId, CallableParameterSymbolId, CallablePhaseBehaviors, CallableTrust,
        CallableTypeData, ConstantValueData, ConstantValueKind, FunctionSymbolId, GenericOwnerId,
        GenericSubstitutionData, IntegerConstant, SemanticValueStore, SymbolId, TypeData, TypeId,
    };
    use bray_testing::{test_bound_unit, test_mir_target};

    use super::lower_unit;
    use crate::LoweringInput;

    fn synchronous_callable_unit(
        template: &BoundUnit,
        mut tree: BoundTreeBuilder,
        origin: bray_bound_tree::BoundNodeOrigin,
        block: bray_bound_tree::BoundBlockId,
    ) -> BoundUnit {
        let body = tree
            .push_callable_body(BoundCallableBody::block(origin, block))
            .unwrap_or_else(|error| panic!("test callable body must fit: {error:?}"));

        BoundUnit::new(
            template.key().clone(),
            tree.finish(),
            template.local_symbols().clone(),
            [],
            BoundUnitRoot::CallableBody {
                execution: bray_symbols::CallableExecution::Synchronous,
                body,
            },
        )
    }

    fn uniform_expression_types(
        unit: &BoundUnit,
        expressions: impl IntoIterator<Item = BoundExpressionId>,
        result: ExpressionTypeResult,
    ) -> CheckedExpressionTypes {
        CheckedExpressionTypes::new(
            unit.unit(),
            unit.key().kind(),
            expressions
                .into_iter()
                .map(|expression| ExpressionTypeEntry::new(expression, result)),
        )
    }

    #[test]
    fn lowering_publishes_selected_binary_operations_and_returns() {
        let mir = lowering_fixture(80, BoundOperator::Add).lower_pruned();

        assert_eq!(mir.blocks().len(), 1);
        assert_eq!(mir.operations().len(), 1);

        assert!(matches!(
            mir.operations()[0].kind(),
            MirOperationKind::Binary { operator: MirBinaryOperator::Add, .. }
        ));

        assert!(matches!(
            mir.blocks()[0].terminator().kind(),
            MirTerminatorKind::Return { value: Some(bray_ir::MirOperand::Value(_)), .. }
        ));
    }

    #[test]
    fn lowering_panics_with_the_missing_checked_expression_identity() {
        let mut fixture = lowering_fixture(101, BoundOperator::Add);
        let missing = fixture.types.entries()[0].expression();

        fixture.types = CheckedExpressionTypes::new(fixture.unit.unit(), fixture.unit.key().kind(), []);

        let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = lower_unit(fixture.input());
        }))
        .expect_err("lowering an incomplete checked fixture must expose the missing phase contract");

        let message = bray_testing::panic_payload_text(panic.as_ref());

        assert!(message.contains("MissingExpressionType"));
        assert!(message.contains(&format!("{missing:?}")));
    }

    #[test]
    fn abnormal_exits_share_only_identical_cleanup_suffixes() {
        use bray_ir::{MirBlockKind, MirPlace, MirSourceAnchor, MirStorageKind, MirTerminatorKind};

        let fixture = lowering_fixture(102, BoundOperator::Add);
        let mut lowerer = super::Lowerer::new(fixture.input());
        let source = MirSourceAnchor::from(fixture.unit.key().source());

        let first = lowerer
            .builder
            .push_block(source.clone(), MirBlockKind::Ordinary)
            .expect("fixture block must fit its identity space");

        let second = lowerer
            .builder
            .push_block(source.clone(), MirBlockKind::Ordinary)
            .expect("fixture block must fit its identity space");

        let different = lowerer
            .builder
            .push_block(source.clone(), MirBlockKind::Ordinary)
            .expect("fixture block must fit its identity space");

        let different_source = MirSourceAnchor::source(bray_bound_tree::BoundNodeOrigin::synthesized(
            fixture.unit.key().source(),
            bray_bound_tree::BoundSynthesisRole::OwnershipOperation,
            bray_bound_tree::BoundNodeOrdinal::new(1),
        ));

        let different_occurrence = lowerer
            .builder
            .push_block(different_source.clone(), MirBlockKind::Ordinary)
            .expect("fixture block must fit its identity space");

        let panicking = lowerer
            .builder
            .push_block(source.clone(), MirBlockKind::Ordinary)
            .expect("fixture block must fit its identity space");

        let ty = fixture
            .values
            .intern_type(TypeData::tuple([]))
            .expect("fixture type must be interned");

        let shared_storage = lowerer
            .builder
            .push_storage(source.clone(), MirStorageKind::Temporary, ty)
            .expect("fixture storage must fit its identity space");

        let different_storage = lowerer
            .builder
            .push_storage(source.clone(), MirStorageKind::Temporary, ty)
            .expect("fixture storage must fit its identity space");

        let shared_place = MirPlace::new(shared_storage, [], ty);
        let different_place = MirPlace::new(different_storage, [], ty);

        let report_type = lowerer
            .representation_type(bray_compiler_known::RepresentationRole::PanicReport)
            .expect("fixture `representation_type` call must succeed");

        let report_storage = lowerer
            .builder
            .push_storage(source.clone(), MirStorageKind::Temporary, report_type)
            .expect("fixture storage must fit its identity space");

        let report = MirPlace::new(report_storage, [], report_type);

        lowerer
            .finish_abnormal_cleanup(
                crate::lowering::cleanup::CleanupStart::Broadcast,
                first,
                &source,
                crate::cleanup_outcome::CleanupFailure::Cancellation(None),
                crate::lowering::cleanup::CleanupDestination::PropagateCancellation,
                &[],
                Some(&shared_place),
            )
            .expect("fixture abnormal cleanup must finish");

        lowerer
            .finish_abnormal_cleanup(
                crate::lowering::cleanup::CleanupStart::Broadcast,
                different,
                &source,
                crate::cleanup_outcome::CleanupFailure::Cancellation(None),
                crate::lowering::cleanup::CleanupDestination::PropagateCancellation,
                &[],
                Some(&different_place),
            )
            .expect("fixture abnormal cleanup must finish");

        lowerer
            .finish_abnormal_cleanup(
                crate::lowering::cleanup::CleanupStart::Broadcast,
                second,
                &source,
                crate::cleanup_outcome::CleanupFailure::Cancellation(None),
                crate::lowering::cleanup::CleanupDestination::PropagateCancellation,
                &[],
                Some(&shared_place),
            )
            .expect("fixture abnormal cleanup must finish");

        lowerer
            .finish_abnormal_cleanup(
                crate::lowering::cleanup::CleanupStart::Broadcast,
                different_occurrence,
                &different_source,
                crate::cleanup_outcome::CleanupFailure::Cancellation(None),
                crate::lowering::cleanup::CleanupDestination::PropagateCancellation,
                &[],
                Some(&shared_place),
            )
            .expect("fixture abnormal cleanup must finish");

        lowerer
            .finish_abnormal_cleanup(
                crate::lowering::cleanup::CleanupStart::Broadcast,
                panicking,
                &source,
                crate::cleanup_outcome::CleanupFailure::Panic(bray_ir::MirOperand::Move(report)),
                crate::lowering::cleanup::CleanupDestination::PropagatePanic,
                &[],
                Some(&shared_place),
            )
            .expect("fixture abnormal cleanup must finish");

        let mir = lowerer.builder.finish(first);

        let MirTerminatorKind::CancelCurrentRun { cleanup: first_edge } =
            mir.block(first).expect("fixture MIR block must exist").terminator().kind()
        else {
            panic!("first abnormal exit must begin cancellation cleanup")
        };

        let MirTerminatorKind::CancelCurrentRun { cleanup: second_edge } =
            mir.block(second).expect("fixture MIR block must exist").terminator().kind()
        else {
            panic!("second abnormal exit must begin cancellation cleanup")
        };

        let MirTerminatorKind::CancelCurrentRun { cleanup: different_edge } =
            mir.block(different).expect("fixture MIR block must exist").terminator().kind()
        else {
            panic!("different abnormal exit must begin cancellation cleanup")
        };

        let MirTerminatorKind::CancelCurrentRun { cleanup: different_occurrence_edge } = mir
            .block(different_occurrence)
            .expect("fixture MIR block must exist")
            .terminator()
            .kind()
        else {
            panic!("different source occurrence must begin cancellation cleanup")
        };

        let MirTerminatorKind::Panic { cleanup: panic_edge, .. } =
            mir.block(panicking).expect("fixture MIR block must exist").terminator().kind()
        else {
            panic!("panic exit must begin panic cleanup")
        };

        assert_eq!(first_edge.edge().target(), second_edge.edge().target());
        assert_ne!(first_edge.edge().target(), different_edge.edge().target());

        assert_ne!(first_edge.edge().target(), different_occurrence_edge.edge().target());

        // Both kinds of failure leave the body through one end, so equal steps share one suffix.
        assert_eq!(first_edge.edge().target(), panic_edge.edge().target());
    }

    #[test]
    fn lowering_omits_the_false_edge_of_a_constant_true_while_loop() {
        let values = SemanticValueStore::try_new()
            .unwrap_or_else(|error| panic!("test semantic values must initialize: {error:?}"));

        let ty = values
            .intern_type(TypeData::tuple([]))
            .unwrap_or_else(|error| panic!("test expression type must intern: {error:?}"));

        let template = test_bound_unit(87);
        let origin = bray_bound_tree::BoundNodeOrigin::source(template.key().source());
        let mut tree = BoundTreeBuilder::new(BoundUnitId::new(87));

        let condition = push_expression(
            &mut tree,
            BoundExpression::Literal(BoundLiteralExpression::new(
                origin,
                template.key().source().full_range(),
                BoundLiteralKind::Boolean,
                Some(ty),
                false,
            )),
        );

        let body = tree
            .push_block(BoundBlock::new(origin, [], false))
            .unwrap_or_else(|error| panic!("loop body must fit: {error:?}"));

        let while_expression = push_expression(
            &mut tree,
            BoundExpression::Structured(BoundStructuredExpression::new(
                origin,
                BoundStructuredExpressionKind::While,
                [condition],
                [body],
                [],
                Some(ty),
                false,
            )),
        );

        let block = tree
            .push_block(BoundBlock::new(origin, [BoundBlockItem::Expression(while_expression)], false))
            .unwrap_or_else(|error| panic!("test block must fit: {error:?}"));

        let unit = synchronous_callable_unit(&template, tree, origin, block);

        let types = uniform_expression_types(
            &unit,
            [condition, while_expression],
            ExpressionTypeResult::new(ty, ExpressionTypeStatus::Valid),
        )
        .with_callable_result_type(ty);

        let selections = CheckedSemanticSelections::try_new(&unit, &types, [])
            .unwrap_or_else(|error| panic!("empty selections must validate: {error:?}"));

        let condition_value = values
            .intern_constant_value(ConstantValueData::new(ty, ConstantValueKind::Boolean(true)))
            .unwrap_or_else(|error| panic!("true value must intern: {error:?}"));

        let literals = CheckedLiteralValues::try_new(
            &unit,
            &types,
            &values,
            test_mir_target().machine().pointer_width_bits(),
            [CheckedLiteralValueEntry::new(condition, condition_value)],
        )
        .unwrap_or_else(|error| panic!("true literal must validate: {error:?}"));

        let fixture =
            lowering_fixture_from_parts(unit, types, selections, literals, values, &[condition, while_expression]);

        let mir = lower_unit(fixture.input()).unwrap_or_else(|error| panic!("constant loop must lower: {error:?}"));

        assert!(
            !mir.blocks()
                .iter()
                .any(|block| matches!(block.terminator().kind(), MirTerminatorKind::Branch { .. }))
        );

        assert!(
            mir.blocks()
                .iter()
                .any(|block| matches!(block.terminator().kind(), MirTerminatorKind::Unreachable))
        );
    }

    #[test]
    fn lowering_makes_short_circuit_control_flow_explicit() {
        let mir = lowering_fixture(81, BoundOperator::LogicalAnd).lower_pruned();

        assert_eq!(mir.blocks().len(), 3);
        assert!(mir.operations().is_empty());

        assert!(matches!(mir.blocks()[0].terminator().kind(), MirTerminatorKind::Branch { .. }));

        assert!(matches!(mir.blocks()[1].terminator().kind(), MirTerminatorKind::Goto(_)));

        assert!(matches!(
            mir.blocks()[2].terminator().kind(),
            MirTerminatorKind::Return { value: Some(bray_ir::MirOperand::Value(_)), .. }
        ));
    }

    #[test]
    fn lowering_branches_before_projecting_nullable_propagation() {
        let mir = nullable_propagation_fixture(82).lower_pruned();

        let (present, absent) =
            bray_testing::nullable_presence_branch(&mir).expect("nullable propagation branches on presence");

        let present = mir.block(present).expect("present branch is a MIR block");
        let absent = mir.block(absent).expect("absent branch is a MIR block");

        assert!(present.operations().iter().any(|id| matches!(
            mir.operation(*id).expect("present branch retains its operation").kind(),
            MirOperationKind::PatternProjection {
                projection: bray_bound_tree::PatternProjection::NullableValue,
                ..
            }
        )));

        assert!(matches!(
            absent.terminator().kind(),
            MirTerminatorKind::Return {
                value: Some(bray_ir::MirOperand::Immediate {
                    value: bray_ir::MirImmediateValue::NullableAbsent,
                    ..
                }),
                ..
            }
        ));
    }

    #[test]
    fn lowering_retains_selected_call_behavior_and_runtime_defaults() {
        let (fixture, call_type) = selected_call_fixture(83, true);

        let input = fixture.input();

        let mir = lower_unit(input).unwrap_or_else(|error| panic!("checked selected call must lower: {error:?}"));

        let Some(call) = mir.operations().iter().find_map(|operation| match operation.kind() {
            MirOperationKind::Call(call) if matches!(call.target(), bray_ir::MirCallTarget::Direct(_)) => Some(call),
            _ => None,
        }) else {
            panic!("lowered unit must contain its selected call");
        };

        let default = mir
            .operations()
            .iter()
            .find_map(|operation| match operation.kind() {
                MirOperationKind::Call(call)
                    if matches!(call.target(), bray_ir::MirCallTarget::DefaultValue { .. }) =>
                {
                    Some(call)
                }
                _ => None,
            })
            .expect("default must be evaluated by its own checked call");

        assert_eq!(default.result(), BoundCallResult::Immediate(call_type));
        assert_eq!(default.arguments().len(), 1);

        assert!(
            mir.operations()
                .iter()
                .any(|operation| matches!(operation.kind(), MirOperationKind::Borrow { .. }))
        );

        assert_eq!(call.target().abi(), CallableAbi::C);
        assert_eq!(call.result(), BoundCallResult::Immediate(call_type));
        assert!(call.phase_behaviors().is_some());

        assert!(matches!(
            call.arguments(),
            [
                MirCallArgument::Explicit { ordinal: 0, .. },
                MirCallArgument::Explicit { ordinal: 1, .. }
            ]
        ));

        for argument in call.arguments() {
            let bray_ir::MirOperand::Move(place) = argument.value() else {
                panic!("selected callee must receive its actual private staged input");
            };

            assert!(
                mir.operations().iter().any(|operation| matches!(operation.kind(),
                MirOperationKind::Store { kind: bray_ir::MirStoreKind::Initialize, destination, .. }
                    if destination == place)),
                "each call input must be initialized before admission"
            );
        }
    }

    #[test]
    fn lowering_materializes_declared_bray_callable_values() {
        let values = SemanticValueStore::try_new()
            .unwrap_or_else(|error| panic!("test semantic values must initialize: {error:?}"));

        let unit_type = values
            .intern_type(TypeData::tuple([]))
            .unwrap_or_else(|error| panic!("test unit type must intern: {error:?}"));

        let callable_type = values
            .intern_type(TypeData::Callable(CallableTypeData::new(
                [],
                unit_type,
                CallableConstness::Runtime,
                CallableTrust::Safe,
                CallableAbi::Bray,
                CallableExecution::Synchronous,
            )))
            .unwrap_or_else(|error| panic!("test callable type must intern: {error:?}"));

        let function = FunctionSymbolId::from_symbol_id(SymbolId::new(1));
        let template = test_bound_unit(88);
        let origin = bray_bound_tree::BoundNodeOrigin::source(template.key().source());
        let mut tree = BoundTreeBuilder::new(BoundUnitId::new(88));

        let reference = push_expression(
            &mut tree,
            BoundExpression::Name(BoundNameExpression::new(
                origin,
                BoundReferenceTarget::Surface(function.into()),
                Some(callable_type),
                false,
                bray_symbols::NameAccess::Local,
            )),
        );

        let return_expression = push_expression(
            &mut tree,
            BoundExpression::ControlTransfer(BoundControlTransferExpression::new(
                origin,
                BoundControlTransferKind::Return,
                Some(reference),
                None,
                Some(callable_type),
                false,
            )),
        );

        let block = tree
            .push_block(BoundBlock::new(origin, [BoundBlockItem::Expression(return_expression)], false))
            .unwrap_or_else(|error| panic!("test block must fit: {error:?}"));

        let unit = synchronous_callable_unit(&template, tree, origin, block);
        let result = ExpressionTypeResult::new(callable_type, ExpressionTypeStatus::Valid);

        let types = uniform_expression_types(&unit, [reference, return_expression], result)
            .with_callable_result_type(callable_type);

        let owner = GenericOwnerId::try_new(function.into()).expect("a function is a generic owner");

        let substitution = values
            .intern_generic_substitution(
                GenericSubstitutionData::try_new(owner, [], [])
                    .expect("a function without parameters has no arguments"),
            )
            .expect("the substitution fits in the store");

        let definition = CallableDefinitionId::try_new(function.into()).expect("a function is callable");

        let selected = SemanticSelection::CallableReference(SelectedCallableReference::new(CallableInstanceData::new(
            definition,
            substitution,
        )));

        let selections =
            CheckedSemanticSelections::try_new(&unit, &types, [SemanticSelectionEntry::new(reference, selected)])
                .expect("the selection belongs to the name");

        let literals =
            CheckedLiteralValues::try_new(&unit, &types, &values, test_mir_target().machine().pointer_width_bits(), [])
                .unwrap_or_else(|error| panic!("empty literal values must validate: {error:?}"));

        let fixture =
            lowering_fixture_from_parts(unit, types, selections, literals, values, &[reference, return_expression]);

        let mir = fixture.lower_pruned();

        assert!(matches!(
            mir.operations()[0].kind(),
            MirOperationKind::DeclaredCallable(reference)
                if reference.reference().instance().definition().symbol() == function.into()
                    && reference.reference().abi() == CallableAbi::Bray
        ));
    }

    #[test]
    fn lowering_replaces_every_checked_memory_family_with_explicit_mir() {
        type Kind = CheckedMemoryOperationKind;
        type MemoryCase = (usize, fn(TypeId) -> Kind);

        let cases: [MemoryCase; 19] = [
            (1, |ty| Kind::Address { kind: MemoryAddressKind::Shared, pointee: ty }),
            (1, |ty| Kind::Address { kind: MemoryAddressKind::Mutable, pointee: ty }),
            (0, |ty| Kind::Null { pointee: ty }),
            (1, |ty| Kind::IsNull { pointee: ty }),
            (2, |ty| Kind::Offset { unit: MemoryOffsetUnit::Element, pointee: ty }),
            (2, |ty| Kind::Offset { unit: MemoryOffsetUnit::Byte, pointee: ty }),
            (1, |ty| Kind::Reinterpret { source: ty, target: ty }),
            (1, |ty| Kind::Read { pointee: ty, kind: MemoryReadKind::Copy }),
            (2, |ty| Kind::Write { pointee: ty }),
            (3, |ty| Kind::Copy { pointee: ty, kind: MemoryCopyKind::NonOverlapping }),
            (3, |ty| Kind::Copy { pointee: ty, kind: MemoryCopyKind::Overlapping }),
            (0, |ty| Kind::LayoutQuery { ty, kind: MemoryLayoutQueryKind::Size }),
            (0, |ty| Kind::LayoutQuery { ty, kind: MemoryLayoutQueryKind::Alignment }),
            (0, |ty| Kind::LayoutQuery { ty, kind: MemoryLayoutQueryKind::Stride }),
            (1, |ty| Kind::LayoutQuery { ty, kind: MemoryLayoutQueryKind::Layout }),
            (2, |_| Kind::RawAllocate),
            (3, |_| Kind::RawDeallocate),
            (1, |_| Kind::Allocate),
            (1, |_| Kind::Deallocate),
        ];

        for (index, (argument_count, kind)) in cases.into_iter().enumerate() {
            let unit_id = 84_u32
                .checked_add(u32::try_from(index).unwrap_or_else(|_| panic!("test case index must fit")))
                .unwrap_or_else(|| panic!("test unit ID must fit"));

            let (mut fixture, pointee) = call_fixture(unit_id, argument_count, false);

            let [entry] = fixture.selections.entries() else {
                panic!("selected call fixture must contain one selection");
            };

            let expression = entry.expression();

            let SemanticSelection::Call(call) = entry.selection() else {
                panic!("selected call fixture must contain a call");
            };

            let arguments = call
                .arguments()
                .iter()
                .map(|argument| match argument {
                    SelectedArgument::Explicit { expression, .. } => *expression,
                    SelectedArgument::Default { .. } => {
                        panic!("memory fixture must contain only explicit arguments")
                    }
                })
                .collect::<Vec<_>>();

            let kind = kind(pointee);

            fixture.memory = CheckedMemoryOperations::try_new(
                fixture.unit.unit(),
                fixture.unit.key().kind(),
                [CheckedMemoryOperation::new(
                    expression,
                    kind.clone(),
                    arguments,
                )],
                false,
            )
            .unwrap_or_else(|error| panic!("checked memory operation must validate: {error:?}"));

            let mir =
                lower_unit(fixture.input()).unwrap_or_else(|error| panic!("checked memory call must lower: {error:?}"));

            let operation = mir
                .operations()
                .iter()
                .find_map(|operation| match operation.kind() {
                    MirOperationKind::Memory(memory) => Some(memory),
                    _ => None,
                })
                .expect("checked memory family must lower to an explicit memory operation");

            assert_eq!(operation.kind(), &kind);
            assert_eq!(operation.operands().len(), argument_count);
            assert_eq!(operation.result_type().is_some(), kind.produces_value());

            assert!(
                operation
                    .operands()
                    .iter()
                    .all(|operand| matches!(operand, bray_ir::MirOperand::Move(_))),
                "runtime memory operands must come from their actual staged input slots"
            );

            assert_eq!(
                matches!(mir.blocks()[0].terminator().kind(), MirTerminatorKind::CheckCallOutcome { .. }),
                kind.requires_checked_outcome(),
                "{kind:?} must use the checked outcome exactly when it calls a fallible helper"
            );
        }
    }

    #[test]
    fn target_control_runtime_arguments_are_selected_before_lowering() {
        let values = SemanticValueStore::try_new()
            .unwrap_or_else(|error| panic!("test semantic values must be available: {error:?}"));

        let ty = values
            .intern_type(TypeData::Error)
            .unwrap_or_else(|error| panic!("test target-control type must intern: {error:?}"));

        let constant = values
            .intern_constant_value(ConstantValueData::new(ty, ConstantValueKind::Boolean(false)))
            .unwrap_or_else(|error| panic!("test target-control constant must intern: {error:?}"));

        let contract = InlineAssemblyContract::try_new(
            constant,
            constant,
            constant,
            constant,
            constant,
            [None; bray_bound_tree::MAX_INLINE_ASSEMBLY_OPERANDS],
            0,
            "",
            "",
        )
        .unwrap_or_else(|error| panic!("test target-control contract must validate: {error:?}"));

        let fence = CheckedMemoryOperationKind::Fence {
            compiler_only: false,
            order: MemoryOrder::AcquireRelease,
        };

        let feature = CheckedMemoryOperationKind::TargetFeatureEnabled { feature: constant };

        let assembly = CheckedMemoryOperationKind::InlineAssembly {
            inputs: ty,
            output: Some(ty),
            labels: None,
            contract: contract.into(),
        };

        let branching = CheckedMemoryOperationKind::InlineAssembly {
            inputs: ty,
            output: Some(ty),
            labels: Some(ty),
            contract: contract.into(),
        };

        let volatile = CheckedMemoryOperationKind::VolatileRead {
            pointee: ty,
            address_space: VolatileAddressSpace::Host,
            kind: MemoryReadKind::Copy,
        };

        let address = CheckedMemoryOperationKind::ExposeAddress { pointee: ty };

        assert_eq!(fence.operand_count(), 0);
        assert_eq!(fence.runtime_argument_index(0), None);
        assert_eq!(feature.operand_count(), 0);
        assert_eq!(feature.runtime_argument_index(0), None);
        assert_eq!(assembly.operand_count(), 1);

        assert_eq!(
            (0..6)
                .map(|ordinal| assembly.runtime_argument_index(ordinal))
                .collect::<Vec<_>>(),
            [None, None, None, None, None, Some(0)]
        );

        assert_eq!(branching.operand_count(), 1);

        assert_eq!(
            (0..7)
                .map(|ordinal| branching.runtime_argument_index(ordinal))
                .collect::<Vec<_>>(),
            [None, None, None, None, None, Some(0), None]
        );

        assert_eq!(volatile.runtime_argument_index(0), Some(0));
        assert_eq!(address.runtime_argument_index(0), Some(0));
    }

    struct LoweringFixture {
        unit: BoundUnit,
        types: CheckedExpressionTypes,
        patterns: CheckedPatterns,
        selections: CheckedSemanticSelections,
        literals: CheckedLiteralValues,
        storage: bray_bound_tree::StoragePlan,
        memory: CheckedMemoryOperations,
        cleanup: bray_bound_tree::CheckedStorageCleanup,
        values: SemanticValueStore,
        declarations: BTreeMap<CallableInstanceData, crate::InvokedDeclaration>,
    }

    impl LoweringFixture {
        /// Lowers the body without the cleanup control flow that it cannot reach.
        fn lower_pruned(&self) -> bray_ir::MirUnit {
            let mir = lower_unit(self.input()).unwrap_or_else(|error| panic!("checked unit must lower: {error:?}"));

            crate::prune_cleanup(mir, &|_| bray_ir::MirCleanupReport::Failure)
                .unwrap_or_else(|error| panic!("pruned unit must fit: {error:?}"))
        }

        fn input(&self) -> LoweringInput<'_> {
            let target = test_mir_target();

            LoweringInput::new(
                &self.unit,
                None,
                &self.types,
                &self.patterns,
                &self.literals,
                &self.memory,
                &self.storage,
                &self.cleanup,
                &self.selections,
                available_compiler_known_symbols(),
                &[],
                &self.values,
                &[],
                MirUnitKind::Synchronous,
                target,
                &self.declarations,
            )
        }
    }

    fn selected_call_fixture(unit_id: u32, include_default: bool) -> (LoweringFixture, TypeId) {
        call_fixture(unit_id, 1, include_default)
    }

    fn call_fixture(unit_id: u32, argument_count: usize, include_default: bool) -> (LoweringFixture, TypeId) {
        let values = SemanticValueStore::try_new()
            .unwrap_or_else(|error| panic!("test semantic values must initialize: {error:?}"));

        let ty = values
            .intern_type(TypeData::tuple([]))
            .unwrap_or_else(|error| panic!("test expression type must intern: {error:?}"));

        let function = FunctionSymbolId::from_symbol_id(SymbolId::new(1));

        let owner =
            GenericOwnerId::try_new(function.into()).unwrap_or_else(|| panic!("test function must be a generic owner"));

        let substitution = values
            .intern_generic_substitution(
                GenericSubstitutionData::try_new(owner, [], [])
                    .unwrap_or_else(|error| panic!("test substitution must validate: {error:?}")),
            )
            .unwrap_or_else(|error| panic!("test substitution must intern: {error:?}"));

        let definition =
            CallableDefinitionId::try_new(function.into()).unwrap_or_else(|| panic!("test function must be callable"));

        let target = BoundCallableTarget::Declaration(CallableInstanceData::new(definition, substitution));

        let resolution = BoundResolvedCall::new(target, [], BoundCallResult::Immediate(ty));

        let template = test_bound_unit(unit_id);
        let origin = bray_bound_tree::BoundNodeOrigin::source(template.key().source());
        let mut tree = BoundTreeBuilder::new(BoundUnitId::new(unit_id));

        let callee = push_expression(&mut tree, BoundExpression::Error(BoundErrorExpression::new(origin, ty)));

        let arguments = (0..argument_count)
            .map(|_| {
                push_expression(
                    &mut tree,
                    BoundExpression::Literal(BoundLiteralExpression::new(
                        origin,
                        template.key().source().full_range(),
                        BoundLiteralKind::Integer,
                        Some(ty),
                        false,
                    )),
                )
            })
            .collect::<Vec<_>>();

        let call = push_expression(
            &mut tree,
            BoundExpression::Call(BoundCallExpression::resolved(
                origin,
                callee,
                [],
                arguments
                    .iter()
                    .copied()
                    .map(|argument| BoundArgument::new(argument, None, false)),
                resolution.clone(),
            )),
        );

        let return_expression = push_expression(
            &mut tree,
            BoundExpression::ControlTransfer(BoundControlTransferExpression::new(
                origin,
                BoundControlTransferKind::Return,
                Some(call),
                None,
                Some(ty),
                false,
            )),
        );

        let block = tree
            .push_block(BoundBlock::new(origin, [BoundBlockItem::Expression(return_expression)], false))
            .unwrap_or_else(|error| panic!("test block must fit: {error:?}"));

        let unit = synchronous_callable_unit(&template, tree, origin, block);

        let result = ExpressionTypeResult::new(ty, ExpressionTypeStatus::Valid);

        let expressions = [callee]
            .into_iter()
            .chain(arguments.iter().copied())
            .chain([call, return_expression])
            .collect::<Vec<_>>();

        let types = uniform_expression_types(&unit, expressions.iter().copied(), result);

        let mut selected_arguments = arguments
            .iter()
            .copied()
            .enumerate()
            .map(|(ordinal, expression)| {
                let ordinal = u32::try_from(ordinal).unwrap_or_else(|_| panic!("test parameter ordinal must fit"));

                SelectedArgument::Explicit {
                    expression,
                    parameter: Some(CallableParameterSymbolId::from_symbol_id(SymbolId::new(ordinal + 2))),
                    ordinal,
                    conversion: SelectedConversion::new(ty, ty, bray_bound_tree::ConversionTarget::Identity),
                    reborrow: None,
                }
            })
            .collect::<Vec<_>>();

        if include_default {
            let ordinal = u32::try_from(argument_count).unwrap_or_else(|_| panic!("test parameter ordinal must fit"));

            selected_arguments.push(SelectedArgument::Default {
                parameter: CallableParameterSymbolId::from_symbol_id(SymbolId::new(3)),
                ordinal,
                provider: CallableParameterDefaultProviderSymbolId::from_symbol_id(SymbolId::new(4)),
                ty,
            });
        }

        let selected = SemanticSelection::Call(SelectedCall::new(
            resolution,
            ty,
            bray_symbols::CallableConstness::Runtime,
            CallableAbi::C,
            CallablePhaseBehaviors::empty(CallableExecution::Synchronous),
            None,
            selected_arguments,
            [],
        ));

        let selections =
            CheckedSemanticSelections::try_new(&unit, &types, [SemanticSelectionEntry::new(call, selected)])
                .unwrap_or_else(|error| panic!("test call selection must validate: {error:?}"));

        let literals = CheckedLiteralValues::try_new(
            &unit,
            &types,
            &values,
            test_mir_target().machine().pointer_width_bits(),
            arguments.iter().copied().enumerate().map(|(index, argument)| {
                CheckedLiteralValueEntry::new(
                    argument,
                    constant_value(
                        &values,
                        ty,
                        u64::try_from(index + 1).unwrap_or_else(|_| panic!("test literal value must fit")),
                    ),
                )
            }),
        )
        .unwrap_or_else(|error| panic!("test literal values must validate: {error:?}"));

        let fixture = lowering_fixture_from_parts(unit, types, selections, literals, values, &expressions);

        (fixture, ty)
    }

    fn lowering_fixture(unit_id: u32, operator: BoundOperator) -> LoweringFixture {
        let values = SemanticValueStore::try_new()
            .unwrap_or_else(|error| panic!("test semantic values must initialize: {error:?}"));

        let ty = values
            .intern_type(TypeData::tuple([]))
            .unwrap_or_else(|error| panic!("test expression type must intern: {error:?}"));

        let template = test_bound_unit(unit_id);
        let origin = bray_bound_tree::BoundNodeOrigin::source(template.key().source());
        let mut tree = BoundTreeBuilder::new(BoundUnitId::new(unit_id));

        let left = push_expression(
            &mut tree,
            BoundExpression::Literal(BoundLiteralExpression::new(
                origin,
                template.key().source().full_range(),
                BoundLiteralKind::Integer,
                Some(ty),
                false,
            )),
        );

        let right = push_expression(
            &mut tree,
            BoundExpression::Literal(BoundLiteralExpression::new(
                origin,
                template.key().source().full_range(),
                BoundLiteralKind::Integer,
                Some(ty),
                false,
            )),
        );

        let binary = push_expression(
            &mut tree,
            BoundExpression::Binary(BoundBinaryExpression::new(origin, operator, [left, right], Some(ty), false)),
        );

        let return_expression = push_expression(
            &mut tree,
            BoundExpression::ControlTransfer(BoundControlTransferExpression::new(
                origin,
                BoundControlTransferKind::Return,
                Some(binary),
                None,
                Some(ty),
                false,
            )),
        );

        let block = tree
            .push_block(BoundBlock::new(origin, [BoundBlockItem::Expression(return_expression)], false))
            .unwrap_or_else(|error| panic!("test block must fit: {error:?}"));

        let unit = synchronous_callable_unit(&template, tree, origin, block);

        let result = ExpressionTypeResult::new(ty, ExpressionTypeStatus::Valid);
        let expressions = [left, right, binary, return_expression];

        let types = uniform_expression_types(&unit, expressions, result);

        let selection = SemanticSelectionEntry::new(
            binary,
            SemanticSelection::Operation(SelectedOperation::Operator {
                target: OperatorTarget::BuiltIn(operator),
                result_type: ty,
            }),
        );

        let selections = CheckedSemanticSelections::try_new(&unit, &types, [selection])
            .unwrap_or_else(|error| panic!("test operation selection must validate: {error:?}"));

        let left_value = constant_value(&values, ty, 1);
        let right_value = constant_value(&values, ty, 2);

        let literals = CheckedLiteralValues::try_new(
            &unit,
            &types,
            &values,
            test_mir_target().machine().pointer_width_bits(),
            [
                CheckedLiteralValueEntry::new(left, left_value),
                CheckedLiteralValueEntry::new(right, right_value),
            ],
        )
        .unwrap_or_else(|error| panic!("test literal values must validate: {error:?}"));

        lowering_fixture_from_parts(unit, types, selections, literals, values, &expressions)
    }

    fn nullable_propagation_fixture(unit_id: u32) -> LoweringFixture {
        let values = SemanticValueStore::try_new()
            .unwrap_or_else(|error| panic!("test semantic values must initialize: {error:?}"));

        let value_type = values
            .intern_type(TypeData::tuple([]))
            .unwrap_or_else(|error| panic!("test value type must intern: {error:?}"));

        let nullable_type = values
            .intern_type(TypeData::Nullable(value_type))
            .unwrap_or_else(|error| panic!("test nullable type must intern: {error:?}"));

        let template = test_bound_unit(unit_id);
        let origin = bray_bound_tree::BoundNodeOrigin::source(template.key().source());
        let mut tree = BoundTreeBuilder::new(BoundUnitId::new(unit_id));

        let operand = push_expression(
            &mut tree,
            BoundExpression::Structured(BoundStructuredExpression::new(
                origin,
                BoundStructuredExpressionKind::Absence,
                [],
                [],
                [],
                Some(nullable_type),
                false,
            )),
        );

        let propagation = push_expression(
            &mut tree,
            BoundExpression::Structured(BoundStructuredExpression::new(
                origin,
                BoundStructuredExpressionKind::NullablePropagation,
                [operand],
                [],
                [],
                Some(value_type),
                false,
            )),
        );

        let return_value = push_expression(
            &mut tree,
            BoundExpression::Structured(BoundStructuredExpression::new(
                origin,
                BoundStructuredExpressionKind::Absence,
                [],
                [],
                [],
                Some(nullable_type),
                false,
            )),
        );

        let return_expression = push_expression(
            &mut tree,
            BoundExpression::ControlTransfer(BoundControlTransferExpression::new(
                origin,
                BoundControlTransferKind::Return,
                Some(return_value),
                None,
                Some(value_type),
                false,
            )),
        );

        let block = tree
            .push_block(BoundBlock::new(
                origin,
                [
                    BoundBlockItem::Expression(propagation),
                    BoundBlockItem::Expression(return_expression),
                ],
                false,
            ))
            .unwrap_or_else(|error| panic!("test block must fit: {error:?}"));

        let unit = synchronous_callable_unit(&template, tree, origin, block);

        let entries = [
            ExpressionTypeEntry::new(operand, ExpressionTypeResult::new(nullable_type, ExpressionTypeStatus::Valid)),
            ExpressionTypeEntry::new(propagation, ExpressionTypeResult::new(value_type, ExpressionTypeStatus::Valid)),
            ExpressionTypeEntry::new(
                return_value,
                ExpressionTypeResult::new(nullable_type, ExpressionTypeStatus::Valid),
            ),
            ExpressionTypeEntry::new(
                return_expression,
                ExpressionTypeResult::new(value_type, ExpressionTypeStatus::Valid),
            ),
        ];

        let types = CheckedExpressionTypes::new(unit.unit(), unit.key().kind(), entries)
            .with_callable_result_type(nullable_type);

        let selection = SemanticSelectionEntry::new(
            propagation,
            SemanticSelection::Propagation(SelectedPropagation::Nullable {
                boundary: SelectedPropagationBoundary::Callable,
                result_type: nullable_type,
            }),
        );

        let selections = CheckedSemanticSelections::try_new(&unit, &types, [selection])
            .unwrap_or_else(|error| panic!("propagation selection must validate: {error:?}"));

        let literals =
            CheckedLiteralValues::try_new(&unit, &types, &values, test_mir_target().machine().pointer_width_bits(), [])
                .unwrap_or_else(|error| panic!("empty literal values must validate: {error:?}"));

        let expressions = [operand, propagation, return_value, return_expression];

        lowering_fixture_from_parts(unit, types, selections, literals, values, &expressions)
    }

    fn lowering_fixture_from_parts(
        unit: BoundUnit,
        types: CheckedExpressionTypes,
        selections: CheckedSemanticSelections,
        literals: CheckedLiteralValues,
        values: SemanticValueStore,
        expressions: &[BoundExpressionId],
    ) -> LoweringFixture {
        let patterns = CheckedPatterns::new(unit.unit(), unit.key().kind(), [], [], [], []);
        let storage = fixture_value_storage(&unit, &types, &selections, &values, expressions);

        let memory = CheckedMemoryOperations::try_new(unit.unit(), unit.key().kind(), [], false)
            .unwrap_or_else(|error| panic!("empty memory operations must validate: {error:?}"));

        let declarations = selections
            .entries()
            .iter()
            .filter_map(|entry| match entry.selection() {
                SemanticSelection::Call(call) => match call.target() {
                    BoundCallableTarget::Declaration(callable) => {
                        let behaviors = Arc::new(call.phase_behaviors().clone());

                        Some((callable, crate::InvokedDeclaration::new(call.constness(), behaviors, [], None)))
                    }
                    _ => None,
                },
                _ => None,
            })
            .collect();

        let cleanup = bray_bound_tree::CheckedStorageCleanup::new(
            unit.unit(),
            unit.key().kind(),
            Vec::new(),
            types
                .entries()
                .iter()
                .map(|entry| entry.result().ty())
                .collect::<std::collections::BTreeSet<_>>()
                .into_iter()
                .map(|ty| {
                    bray_bound_tree::StorageCleanupType::new(ty, bray_bound_tree::AsyncStorageCleanupRequirement::None)
                }),
        );

        LoweringFixture {
            unit,
            types,
            patterns,
            selections,
            literals,
            storage,
            memory,
            cleanup,
            values,
            declarations,
        }
    }

    fn push_expression(tree: &mut BoundTreeBuilder, expression: BoundExpression) -> BoundExpressionId {
        tree.push_expression(expression)
            .unwrap_or_else(|error| panic!("test expression must fit: {error:?}"))
    }

    fn fixture_value_storage(
        unit: &BoundUnit,
        types: &CheckedExpressionTypes,
        selections: &CheckedSemanticSelections,
        values: &SemanticValueStore,
        expressions: &[BoundExpressionId],
    ) -> bray_bound_tree::StoragePlan {
        use bray_bound_tree::{
            StorageAccess, StorageAccessPurpose, StorageAccessRoot, StorageBinding, StorageBindingTarget,
            StorageIdentity, StoragePath, StorageValueConsumptionPhase,
        };

        let mut storage = StoragePlanBuilder::new(unit.unit(), unit.key().kind());

        for expression in expressions.iter().copied() {
            if matches!(unit.view().expression(expression), Some(BoundExpression::ControlTransfer(_))) {
                continue;
            }

            let ty = types
                .expression(expression)
                .expect("fixture expression has its checked type")
                .ty();

            let identity = storage
                .push_identity(StorageIdentity::Temporary(expression))
                .expect("fixture value identity is local");

            storage
                .set_identity_type(identity, ty)
                .expect("fixture value retains its checked type");

            storage
                .set_value_slot(expression, identity)
                .expect("fixture declares its actual evaluated output");

            storage
                .push_access(StorageAccess::new(
                    StorageAccessRoot::Storage(identity),
                    [],
                    ty,
                    unit.key().source(),
                    false,
                ))
                .expect("fixture evaluated output access is local");
        }

        for entry in selections.entries().iter().filter(|entry| entry.selection().stages_inputs()) {
            let expression = entry.expression();

            for input in entry.selection().inputs() {
                let ordinal = entry.selection().input_ordinal(input);

                let occurrence = bray_bound_tree::BoundExecutionSite::CallInput { expression, ordinal };
                let ty = input.ty(values);

                let identity = storage
                    .push_identity(StorageIdentity::InvocationInput { expression, ordinal })
                    .expect("fixture private input identity is local");

                storage
                    .set_identity_type(identity, ty)
                    .expect("fixture private input retains its target type");

                storage
                    .bind(
                        StorageBindingTarget::InvocationInput { expression, ordinal },
                        StorageBinding::Identity(identity),
                    )
                    .expect("fixture binds the selected private input");

                let access = storage
                    .push_access(StorageAccess::new(
                        StorageAccessRoot::Storage(identity),
                        [],
                        ty,
                        unit.key().source(),
                        false,
                    ))
                    .expect("fixture private input access is local");

                if let Some(source) = input.expression() {
                    let source_root = storage
                        .value_slot(source)
                        .expect("fixture explicit input has its produced value slot");

                    let source_ty = types
                        .expression(source)
                        .expect("fixture input source has its checked type")
                        .ty();

                    let source_access = storage
                        .push_access(StorageAccess::new(
                            StorageAccessRoot::Storage(source_root),
                            [],
                            source_ty,
                            unit.key().source(),
                            false,
                        ))
                        .expect("fixture source access names its produced value");

                    storage
                        .plan_occurrence_access(occurrence, source, StorageAccessPurpose::ValueTransfer, source_access)
                        .expect("fixture stage captures its actual evaluated source");

                    storage
                        .consume_value(
                            occurrence,
                            StorageValueConsumptionPhase::Completion,
                            StoragePath::root(source_root),
                        )
                        .expect("fixture stage consumes its produced source after capture");
                }

                storage
                    .plan_occurrence_access(occurrence, expression, StorageAccessPurpose::Initialize, access)
                    .expect("fixture stage publishes the private input");

                storage
                    .plan_occurrence_access(expression.into(), expression, StorageAccessPurpose::ValueTransfer, access)
                    .expect("fixture callee receives the actual staged input");

                storage
                    .consume_value(
                        expression.into(),
                        StorageValueConsumptionPhase::Admission,
                        StoragePath::root(identity),
                    )
                    .expect("fixture admission consumes the private handle");
            }
        }

        storage.finish()
    }

    fn constant_value(values: &SemanticValueStore, ty: TypeId, value: u64) -> bray_symbols::ConstantValueId {
        values
            .intern_constant_value(ConstantValueData::new(
                ty,
                ConstantValueKind::Integer(IntegerConstant::from_u64(value)),
            ))
            .unwrap_or_else(|error| panic!("test constant value must intern: {error:?}"))
    }
}
