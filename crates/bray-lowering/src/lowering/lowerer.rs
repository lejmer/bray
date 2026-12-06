use std::collections::{BTreeMap, BTreeSet};

use bray_bound_tree::{
    BoundCallableBodyKind, BoundNodeOrigin, BoundUnitRoot, StorageIdentity,
    StorageIdentityId,
};
use bray_declarations::SyntaxAnchor;
use bray_ir::{
    MirAsyncOperation, MirBlockId, MirBlockKind, MirFrameDescriptor, MirFrameState,
    MirFrameStateId, MirOperand, MirOperationKind, MirPlace, MirSourceAnchor, MirStorageId,
    MirTaskTerminalState, MirTerminatorKind, MirUnit, MirUnitBuilder,
};
use bray_runtime_interface::{ProtectedFrameAbiVersions, RuntimeAbiRole};

use super::LoweringError;
use super::initialization::InitializationState;
use crate::LoweringInput;

#[derive(Clone)]
pub(super) enum YieldTarget {
    Result {
        syntax: SyntaxAnchor,
        block: MirBlockId,
        result_type: bray_symbols::TypeId,
        success_type: Option<bray_symbols::TypeId>,
        scope_depth: usize,
    },
    GeneratorObservation {
        syntax: SyntaxAnchor,
        folds: [MirPlace; 2],
    },
    Generator {
        syntax: SyntaxAnchor,
        destination: MirPlace,
        element_type: bray_symbols::TypeId,
        array_count: Option<MirPlace>,
    },
}
impl YieldTarget {
    pub(super) const fn syntax(&self) -> SyntaxAnchor {
        match self {
            Self::Result { syntax, .. }
            | Self::Generator { syntax, .. }
            | Self::GeneratorObservation { syntax, .. } => *syntax,
        }
    }
}

pub(super) struct LoopTarget {
    pub(super) syntax: SyntaxAnchor,
    pub(super) continue_block: MirBlockId,
    pub(super) break_block: MirBlockId,
    pub(super) result_type: bray_symbols::TypeId,
    pub(super) scope_depth: usize,
}

pub(super) struct CatchTarget {
    pub(super) block: MirBlockId,
    pub(super) success: MirBlockId,
    pub(super) reports: Option<crate::cleanup_outcome::CleanupOutcome>,
    pub(super) report_type: bray_symbols::TypeId,
    pub(super) scope_depth: usize,
}

pub(super) struct Lowerer<'unit> {
    pub(super) input: LoweringInput<'unit>,
    pub(super) builder: MirUnitBuilder,
    pub(super) storages: BTreeMap<StorageIdentityId, MirStorageId>,
    // Cleanup guards can reserve temporary storage before its producer has been evaluated.
    pub(super) initialized_temporaries: BTreeSet<StorageIdentityId>,
    pub(super) guard_bindings: Vec<BTreeMap<StorageIdentityId, MirPlace>>,
    pub(super) owned_targets: BTreeMap<MirStorageId, MirPlace>,
    pub(super) initialization_guards: BTreeMap<MirStorageId, InitializationState>,
    pub(super) parameter_positions: BTreeMap<StorageIdentityId, u32>,
    /// Whether the guards of each asserted postcondition entry held at entry, in entry order.
    /// An entry outside every guarded group has none.
    pub(super) postcondition_guards: Vec<Option<MirPlace>>,
    pub(super) active_scopes: Vec<bray_bound_tree::StorageScope>,
    /// Whether the body's locals are cleaned up, so a cleanup of the parameter scope covers only
    /// the parameters.
    pub(super) body_locals_finished: bool,
    pub(super) scoped_guards:
        BTreeMap<bray_bound_tree::BoundExpressionId, super::scoped::ScopedCleanup>,
    pub(super) yield_targets: Vec<YieldTarget>,
    pub(super) generator_observations: BTreeMap<bray_bound_tree::BoundExpressionId, [MirPlace; 2]>,
    pub(super) loop_targets: Vec<LoopTarget>,
    pub(super) catch_targets: Vec<CatchTarget>,
    pub(super) input_temporaries: Vec<super::inputs::InputTemporary>,
    pub(super) frame_states: Vec<MirFrameState>,
    pub(super) completion_cleanup: Option<bray_ir::MirPlace>,
    pub(super) initial_broadcast: Option<MirBlockId>,
    pub(super) capture_cleanup: Option<(MirFrameStateId, MirFrameStateId)>,
    pub(super) broadcast_outcome: Option<(crate::cleanup_outcome::CleanupOutcome, MirBlockId)>,
    pub(super) cleanup_outcome: Option<crate::cleanup_outcome::CleanupOutcome>,
    pub(super) pending_reports: Option<crate::cleanup_outcome::CleanupOutcome>,
    pub(super) receiver_cleanup: Option<super::receiver::ReceiverCleanup>,
    pub(super) cleanup_occurrence: Option<bray_bound_tree::BoundExecutionSite>,
    pub(super) ordinary_cleanup_failure: Option<super::cleanup::OrdinaryCleanupFailure>,
    pub(super) cleanup_continuations: Option<Vec<super::cleanup::CleanupContinuation>>,
    pub(super) abnormal_cleanup_machine: Option<super::cleanup::AbnormalCleanupMachine>,
    pub(super) terminal_state_blocks:
        std::collections::HashMap<super::cleanup::TerminalState, MirBlockId>,
    pub(super) cleanup_transfer_places: std::collections::HashMap<
        (bray_ir::MirStorageKind, bray_symbols::TypeId),
        bray_ir::MirPlace,
    >,
}

/// Lowers one complete checked semantic unit into validated backend-independent MIR.
pub fn lower_unit(input: LoweringInput<'_>) -> Result<MirUnit, LoweringError> {
    Lowerer::new(input).lower()
}

impl<'unit> Lowerer<'unit> {
    fn new(input: LoweringInput<'unit>) -> Self {
        let builder = input.mir_builder();
        let parameter_positions = parameter_positions(input.storage_plan());

        Self {
            input,
            builder,
            storages: BTreeMap::new(),
            initialized_temporaries: BTreeSet::new(),
            guard_bindings: Vec::new(),
            owned_targets: BTreeMap::new(),
            initialization_guards: BTreeMap::new(),
            parameter_positions,
            postcondition_guards: Vec::new(),
            active_scopes: Vec::new(),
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
            capture_cleanup: None,
            broadcast_outcome: None,
            cleanup_outcome: None,
            pending_reports: None,
            receiver_cleanup: None,
            cleanup_occurrence: None,
            ordinary_cleanup_failure: None,
            cleanup_continuations: None,
            abnormal_cleanup_machine: None,
            terminal_state_blocks: std::collections::HashMap::new(),
            cleanup_transfer_places: std::collections::HashMap::new(),
        }
    }

    fn lower(mut self) -> Result<MirUnit, LoweringError> {
        let root = self.input.unit().root();
        let source = self.source(BoundNodeOrigin::source(self.input.unit().key().source()));

        let entry = self
            .builder
            .push_block(Self::retained_source(&source), MirBlockKind::Ordinary)?;

        self.initialize_receiver_cleanup(&source)?;

        self.initialize_cleanup_guards(entry, &source)?;
        self.pending_reports = self.allocate_pending_reports(entry, &source, None)?;

        let completion = match root {
            BoundUnitRoot::CallableBody { body, .. }
            | BoundUnitRoot::AnonymousCallable { body, .. } => {
                let body_id = body;

                let body = self
                    .input
                    .unit()
                    .view()
                    .callable_body(body_id)
                    .unwrap_or_else(|| {
                        panic!(
                            "lowering contract violation: MissingBoundNode {value:?}",
                            value = body_id
                        )
                    });

                let block = match body.kind() {
                    BoundCallableBodyKind::Block(block) => block,
                    BoundCallableBodyKind::Error(_) => {
                        panic!(
                            "lowering contract violation: RecoveredBoundNode {value:?}",
                            value = body_id
                        );
                    }
                };

                self.lower_block(block, entry)?
            }
            BoundUnitRoot::Expression(expression) => self.lower_expression(expression, entry)?,
            BoundUnitRoot::ExpressionSequence(block) => self.lower_block(block, entry)?,
        };

        if let Some(block) = completion.block {
            // Ordinary checking proves required callable results cannot fall through.
            // Conservative cleanup branches can still leave this end block in MIR.
            let required_result = matches!(
                root,
                BoundUnitRoot::CallableBody { .. } | BoundUnitRoot::AnonymousCallable { .. }
            ) && match self.input.expression_types().callable_result_type() {
                Some(result) => {
                    self.type_representation(result)
                        != Some(bray_compiler_known::RepresentationRole::Unit)
                }
                None => false,
            };

            if required_result || !self.is_reachable(entry, block) {
                self.set_terminator(block, completion.source, MirTerminatorKind::Unreachable)?;
            } else if self.input.unit_kind().protected_frame().is_some() {
                let result_type = self
                    .input
                    .expression_types()
                    .callable_result_type()
                    .unwrap_or_else(|| {
                        panic!(
                            "lowering contract violation: protected-frame unit {:?} has no callable result type",
                            self.input.unit().key()
                        )
                    });

                let value = completion
                    .value
                    .unwrap_or_else(|| self.unit_operand(result_type));

                self.push_operation(
                    block,
                    Self::retained_source(&completion.source),
                    MirOperationKind::Async(MirAsyncOperation::PublishTerminalState {
                        state: MirTaskTerminalState::Completed {
                            value,
                            report: self.pending_report(),
                        },
                        runtime: self.runtime_reference(RuntimeAbiRole::TerminalPublication),
                    }),
                    None,
                )?;

                self.set_terminator(
                    block,
                    completion.source,
                    MirTerminatorKind::Return {
                        value: None,
                        report: None,
                    },
                )?;
            } else {
                self.set_terminator(
                    block,
                    completion.source,
                    MirTerminatorKind::Return {
                        value: completion.value,
                        report: self.pending_report(),
                    },
                )?;
            }
        }

        let completion_state = if self.input.unit_kind().protected_frame().is_some() {
            let result_type = self
                .input
                .expression_types()
                .callable_result_type()
                .expect("protected frame retains its checked result type");

            self.frame_completion(&source, result_type)?
        } else {
            None
        };

        self.finish_abnormal_cleanup_dispatchers(&source)?;

        if let Some(frame) = self.input.unit_kind().protected_frame() {
            let result_type = self
                .input
                .expression_types()
                .callable_result_type()
                .unwrap_or_else(|| {
                    panic!(
                        "lowering contract violation: protected frame {frame:?} in unit {:?} has no callable result type",
                        self.input.unit().key()
                    )
                });

            let initial = MirFrameState::new(
                MirFrameStateId::new(0),
                entry,
                self.initial_frame_retention(),
            );

            let runtime_abi = self.input.target().runtime_abi();

            let descriptor = MirFrameDescriptor::new(
                frame,
                runtime_abi,
                ProtectedFrameAbiVersions::uniform(runtime_abi),
                result_type,
                completion_state,
                std::iter::once(initial).chain(self.frame_states),
            )?;

            self.builder
                .set_frame_descriptor(descriptor.with_capture_cleanup(self.capture_cleanup));
        }

        let receiver_cleanup = self.receiver_cleanup.take();
        let unit = self.builder.finish(entry);

        let unit = super::receiver::finish_receiver_cleanup(
            &self.input,
            unit,
            receiver_cleanup,
            &self.storages,
        )?;

        assert!(unit.is_valid(), "lowering produced invalid MIR: {:?}", unit.key());

        Ok(unit)
    }

    pub(in crate::lowering) fn is_reachable(&self, entry: MirBlockId, target: MirBlockId) -> bool {
        self.builder.is_reachable(entry, target, |block| {
            self.abnormal_cleanup_machine
                .iter()
                .flat_map(move |machine| machine.pending_successors(block))
                .chain(
                    self.receiver_cleanup
                        .iter()
                        .flat_map(move |receiver| receiver.pending_successors(block)),
                )
        })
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
        self.guard_bindings
            .iter()
            .rev()
            .find_map(|bindings| bindings.get(&identity))
    }
}

fn parameter_positions(plan: &bray_bound_tree::StoragePlan) -> BTreeMap<StorageIdentityId, u32> {
    let entries = plan
        .identity_entries()
        .filter(|(_, identity)| is_parameter_identity(identity))
        .collect::<Vec<_>>();

    entries
        .iter()
        .filter(|(_, identity)| matches!(identity, StorageIdentity::Receiver(_)))
        .chain(
            entries
                .iter()
                .filter(|(_, identity)| !matches!(identity, StorageIdentity::Receiver(_))),
        )
        .enumerate()
        .map(|(position, (identity, _))| (*identity, u32::try_from(position).unwrap_or(u32::MAX)))
        .collect()
}

const fn is_parameter_identity(identity: &StorageIdentity) -> bool {
    matches!(
        identity,
        StorageIdentity::Parameter(_)
            | StorageIdentity::Receiver(_)
            | StorageIdentity::AnonymousParameter(_)
            | StorageIdentity::PredicateParameter(_)
    )
}

#[cfg(test)]
mod tests {
    use bray_bound_tree::{
        AnyBoundNodeId, BoundArgument, BoundBinaryExpression, BoundBlock,
        BoundBlockItem, BoundCallExpression, BoundCallResult, BoundCallableBody,
        BoundCallableTarget, BoundControlTransferExpression, BoundControlTransferKind,
        BoundDependencyContract, BoundErrorExpression, BoundExpression, BoundExpressionId,
        BoundLiteralExpression, BoundLiteralKind, BoundNameExpression, BoundOperator,
        BoundReferenceTarget, BoundResolvedCall, BoundStructuredExpression,
        BoundStructuredExpressionKind, BoundTreeBuilder, BoundUnit, BoundUnitId, BoundUnitRoot,
        CheckedAsync, CheckedBodyBehavior, CheckedControlFlow, CheckedDependencyContracts,
        CheckedExpressionTypes, CheckedLiteralValueEntry, CheckedLiteralValues,
        CheckedMemoryOperation, CheckedMemoryOperationKind, CheckedMemoryOperations,
        CheckedPatterns, CheckedRefinements, CheckedSemanticSelections, ControlCompletion,
        ControlCompletionKind, ExpressionTypeEntry, ExpressionTypeResult, ExpressionTypeStatus,
        InlineAssemblyContract, Liveness, MemoryAddressKind, MemoryCopyKind, MemoryLayoutQueryKind,
        MemoryOffsetUnit, MemoryOperationDecision, MemoryOperationStatus, MemoryOrder,
        MemoryReadKind, OperatorTarget, SelectedArgument, SelectedCall, SelectedConversion,
        SelectedOperation, SelectedPropagation, SelectedPropagationBoundary, SemanticSelection,
        SemanticSelectionEntry, StorageExitDecision, StorageFlow,
        StoragePlanBuilder, VolatileAddressSpace,
    };
    use bray_ir::{
        MirBinaryOperator, MirCallArgument, MirOperationKind, MirTerminatorKind, MirUnitKind,
    };
    use bray_symbols::testing::available_compiler_known_symbols;
    use bray_symbols::{
        CallableAbi, CallableConstness, CallableDefinitionId, CallableDependencyContracts,
        CallableInstanceData, CallableParameterDefaultProviderSymbolId, CallableParameterSymbolId,
        CallablePhaseBehaviors, CallableTrust, CallableTypeData, ConstantValueData,
        ConstantValueKind, CurrentRunCancellation, FunctionSymbolId, GenericOwnerId,
        GenericSubstitutionData, IntegerConstant, SemanticValueStore, SymbolId, TypeData,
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
        let fixture = lowering_fixture(80, BoundOperator::Add);
        let input = fixture.input();

        let mir = lower_unit(input)
            .unwrap_or_else(|error| panic!("checked synchronous unit must lower: {error:?}"));

        assert_eq!(mir.blocks().len(), 1);
        assert_eq!(mir.operations().len(), 1);

        assert!(matches!(
            mir.operations()[0].kind(),
            MirOperationKind::Binary {
                operator: MirBinaryOperator::Add,
                ..
            }
        ));

        assert!(matches!(
            mir.blocks()[0].terminator().kind(),
            MirTerminatorKind::Return {
                value: Some(bray_ir::MirOperand::Value(_)),
                ..
            }
        ));
    }

    #[test]
    fn lowering_panics_with_the_missing_checked_expression_identity() {
        let mut fixture = lowering_fixture(101, BoundOperator::Add);
        let missing = fixture.types.entries()[0].expression();

        fixture.types =
            CheckedExpressionTypes::new(fixture.unit.unit(), fixture.unit.key().kind(), []);

        let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = lower_unit(fixture.input());
        }))
        .expect_err(
            "lowering an incomplete checked fixture must expose the missing phase contract",
        );

        let message = bray_testing::panic_payload_text(panic.as_ref());

        assert!(message.contains("MissingExpressionType"));
        assert!(message.contains(&format!("{missing:?}")));
    }

    #[test]
    fn only_the_consuming_successor_clears_a_cleanup_guard() {
        use bray_ir::{
            MirBlockKind, MirEdge, MirImmediateValue, MirOperand, MirPlace, MirSourceAnchor,
            MirStorageKind,
        };

        let fixture = lowering_fixture(95, BoundOperator::Add);
        let mut lowerer = super::Lowerer::new(fixture.input());
        let source = MirSourceAnchor::from(fixture.unit.key().source());

        let ty = fixture
            .values
            .intern_type(TypeData::tuple([]))
            .expect("fixture type must be interned");

        let entry = lowerer
            .builder
            .push_block(source.clone(), MirBlockKind::Ordinary)
            .expect("fixture block must fit its identity space");

        let consumed = lowerer
            .builder
            .push_block(source.clone(), MirBlockKind::Ordinary)
            .expect("fixture block must fit its identity space");

        let retained = lowerer
            .builder
            .push_block(source.clone(), MirBlockKind::Ordinary)
            .expect("fixture block must fit its identity space");

        let storage = lowerer
            .builder
            .push_storage(source.clone(), MirStorageKind::Local, ty)
            .expect("fixture storage must fit its identity space");

        let flag = lowerer
            .builder
            .push_storage(source.clone(), MirStorageKind::Local, ty)
            .expect("fixture storage must fit its identity space");

        lowerer.initialization_guards.insert(
            storage,
            super::super::initialization::InitializationState {
                guard: MirPlace::new(flag, [], ty),
                parts: Default::default(),
            },
        );

        let parameter = lowerer
            .builder
            .push_block_parameter(consumed, source.clone(), ty)
            .expect("fixture block parameter must fit its identity space");

        lowerer
            .set_terminator(
                entry,
                source.clone(),
                MirTerminatorKind::Branch {
                    condition: MirOperand::Immediate {
                        value: MirImmediateValue::Boolean(true),
                        ty,
                    },
                    then_edge: MirEdge::new(
                        consumed,
                        [MirOperand::Move(MirPlace::new(storage, [], ty))],
                    ),
                    else_edge: MirEdge::new(retained, []),
                },
            )
            .expect("fixture `set_terminator` call must succeed");

        lowerer
            .set_terminator(
                consumed,
                source.clone(),
                MirTerminatorKind::Return {
                    value: Some(MirOperand::Value(parameter)),
                    report: None,
                },
            )
            .expect("fixture `set_terminator` call must succeed");

        lowerer
            .set_terminator(
                retained,
                source,
                MirTerminatorKind::Return {
                    value: None,
                    report: None,
                },
            )
            .expect("fixture `set_terminator` call must succeed");

        let mir = lowerer.builder.finish(entry);

        let MirTerminatorKind::Branch {
            then_edge,
            else_edge,
            ..
        } = mir
            .block(entry)
            .expect("fixture MIR block must exist")
            .terminator()
            .kind()
        else {
            panic!("expected branch")
        };

        assert_ne!(then_edge.target(), consumed);
        assert_eq!(else_edge.target(), retained);

        assert!(
            mir.block(entry)
                .expect("fixture MIR block must exist")
                .operations()
                .is_empty()
        );

        assert!(
            mir.block(retained)
                .expect("fixture MIR block must exist")
                .operations()
                .is_empty()
        );

        let bridge = mir
            .block(then_edge.target())
            .expect("fixture MIR block must exist");

        assert_eq!(bridge.operations().len(), 1);

        assert!(
            matches!(mir.operation(bridge.operations()[0]).expect("fixture MIR operation must exist").kind(), MirOperationKind::Store {
            destination, value: MirOperand::Immediate { value: MirImmediateValue::Boolean(false), .. }, ..
        } if destination.storage() == flag)
        );

        assert!(
            matches!(bridge.terminator().kind(), MirTerminatorKind::Goto(edge) if edge.target() == consumed && matches!(edge.arguments(), [MirOperand::Value(_)]))
        );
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

        let different_source =
            MirSourceAnchor::source(bray_bound_tree::BoundNodeOrigin::synthesized(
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
                crate::lowering::cleanup::CleanupDestination::Return,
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

        lowerer
            .finish_abnormal_cleanup_dispatchers(&source)
            .expect("fixture `finish_abnormal_cleanup_dispatchers` call must succeed");

        let mir = lowerer.builder.finish(first);

        let MirTerminatorKind::CancelCurrentRun {
            cleanup: first_edge,
        } = mir
            .block(first)
            .expect("fixture MIR block must exist")
            .terminator()
            .kind()
        else {
            panic!("first abnormal exit must begin cancellation cleanup")
        };

        let MirTerminatorKind::CancelCurrentRun {
            cleanup: second_edge,
        } = mir
            .block(second)
            .expect("fixture MIR block must exist")
            .terminator()
            .kind()
        else {
            panic!("second abnormal exit must begin cancellation cleanup")
        };

        let MirTerminatorKind::CancelCurrentRun {
            cleanup: different_edge,
        } = mir
            .block(different)
            .expect("fixture MIR block must exist")
            .terminator()
            .kind()
        else {
            panic!("different abnormal exit must begin cancellation cleanup")
        };

        let MirTerminatorKind::CancelCurrentRun {
            cleanup: different_occurrence_edge,
        } = mir
            .block(different_occurrence)
            .expect("fixture MIR block must exist")
            .terminator()
            .kind()
        else {
            panic!("different source occurrence must begin cancellation cleanup")
        };

        let MirTerminatorKind::Panic {
            cleanup: panic_edge,
            ..
        } = mir
            .block(panicking)
            .expect("fixture MIR block must exist")
            .terminator()
            .kind()
        else {
            panic!("panic exit must begin panic cleanup")
        };

        assert_eq!(first_edge.edge().target(), second_edge.edge().target());
        assert_ne!(first_edge.edge().target(), different_edge.edge().target());

        assert_ne!(
            first_edge.edge().target(),
            different_occurrence_edge.edge().target()
        );

        // Failure kinds dispatch after the shared end, so equal steps share one suffix.
        assert_eq!(first_edge.edge().target(), panic_edge.edge().target());

        let routes = mir
            .blocks()
            .iter()
            .find_map(|block| match block.terminator().kind() {
                MirTerminatorKind::Switch { cases, .. }
                    if cases.len() == 2
                        && cases.iter().any(|case| {
                            matches!(
                                mir.block(case.edge().target())
                                    .expect("fixture `iter` call must succeed")
                                    .terminator()
                                    .kind(),
                                MirTerminatorKind::Return { value: Some(_), .. }
                            )
                        }) =>
                {
                    Some(cases)
                }
                _ => None,
            })
            .expect("cancellation dispatcher must retain both destinations");

        let destinations = routes
            .iter()
            .map(|route| {
                mir.block(route.edge().target())
                    .expect("fixture MIR block must exist")
                    .terminator()
                    .kind()
            })
            .collect::<Vec<_>>();

        let returned_report = destinations
            .iter()
            .find_map(|destination| match destination {
                MirTerminatorKind::Return {
                    value: Some(report),
                    report: None,
                } => Some(report),
                _ => None,
            })
            .expect("return route must transfer the collected report");

        let propagated_report = destinations
            .iter()
            .find_map(|destination| match destination {
                MirTerminatorKind::PropagateCancellation { report, .. } => Some(report),
                _ => None,
            })
            .expect("cancellation route must transfer the collected report");

        assert_eq!(returned_report, propagated_report);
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
                template.key().source().syntax().full_range(),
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
            .push_block(BoundBlock::new(
                origin,
                [BoundBlockItem::Expression(while_expression)],
                false,
            ))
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

        let fixture = lowering_fixture_from_parts(
            unit,
            types,
            selections,
            literals,
            values,
            &[condition, while_expression],
            [ControlCompletionKind::Divergence],
        );

        let mir = lower_unit(fixture.input())
            .unwrap_or_else(|error| panic!("constant loop must lower: {error:?}"));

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
        let fixture = lowering_fixture(81, BoundOperator::LogicalAnd);
        let input = fixture.input();

        let mir = lower_unit(input)
            .unwrap_or_else(|error| panic!("checked short-circuit unit must lower: {error:?}"));

        assert_eq!(mir.blocks().len(), 3);
        assert!(mir.operations().is_empty());

        assert!(matches!(
            mir.blocks()[0].terminator().kind(),
            MirTerminatorKind::Branch { .. }
        ));

        assert!(matches!(
            mir.blocks()[1].terminator().kind(),
            MirTerminatorKind::Goto(_)
        ));

        assert!(matches!(
            mir.blocks()[2].terminator().kind(),
            MirTerminatorKind::Return {
                value: Some(bray_ir::MirOperand::Value(_)),
                ..
            }
        ));
    }

    #[test]
    fn lowering_branches_before_projecting_nullable_propagation() {
        let fixture = nullable_propagation_fixture(82);
        let input = fixture.input();

        let mir = lower_unit(input)
            .unwrap_or_else(|error| panic!("checked nullable propagation must lower: {error:?}"));

        let (present, absent) = bray_testing::nullable_presence_branch(&mir)
            .expect("nullable propagation branches on presence");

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

        let mir = lower_unit(input)
            .unwrap_or_else(|error| panic!("checked selected call must lower: {error:?}"));

        let Some(call) = mir
            .operations()
            .iter()
            .find_map(|operation| match operation.kind() {
                MirOperationKind::Call(call)
                    if matches!(call.target(), bray_ir::MirCallTarget::Direct(_)) =>
                {
                    Some(call)
                }
                _ => None,
            })
        else {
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

            assert!(mir.operations().iter().any(|operation| matches!(operation.kind(),
                MirOperationKind::Store { kind: bray_ir::MirStoreKind::Initialize, destination, .. }
                    if destination == place)), "each call input must be initialized before admission");
        }
    }

    #[test]
    fn lowering_materializes_declared_bray_callable_values() {
        let values = SemanticValueStore::try_new()
            .unwrap_or_else(|error| panic!("test semantic values must initialize: {error:?}"));

        let unit_type = values
            .intern_type(TypeData::tuple([]))
            .unwrap_or_else(|error| panic!("test unit type must intern: {error:?}"));

        let dependency = values
            .empty_dependency_contract_template()
            .unwrap_or_else(|error| panic!("empty dependency template must exist: {error:?}"));

        let callable_type = values
            .intern_type(TypeData::Callable(CallableTypeData::new(
                [],
                unit_type,
                CallableConstness::Runtime,
                CallableTrust::Safe,
                CallableAbi::Bray,
                CallableDependencyContracts::synchronous(dependency),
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
            .push_block(BoundBlock::new(
                origin,
                [BoundBlockItem::Expression(return_expression)],
                false,
            ))
            .unwrap_or_else(|error| panic!("test block must fit: {error:?}"));

        let unit = synchronous_callable_unit(&template, tree, origin, block);
        let result = ExpressionTypeResult::new(callable_type, ExpressionTypeStatus::Valid);

        let types = uniform_expression_types(&unit, [reference, return_expression], result)
            .with_callable_result_type(callable_type);

        let selections = CheckedSemanticSelections::try_new(&unit, &types, [])
            .unwrap_or_else(|error| panic!("empty selections must validate: {error:?}"));

        let literals = CheckedLiteralValues::try_new(
            &unit,
            &types,
            &values,
            test_mir_target().machine().pointer_width_bits(),
            [],
        )
        .unwrap_or_else(|error| panic!("empty literal values must validate: {error:?}"));

        let fixture = lowering_fixture_from_parts(
            unit,
            types,
            selections,
            literals,
            values,
            &[reference, return_expression],
            [ControlCompletionKind::Return],
        );

        let mir = lower_unit(fixture.input())
            .unwrap_or_else(|error| panic!("declared callable value must lower: {error:?}"));

        assert!(matches!(
            mir.operations()[0].kind(),
            MirOperationKind::DeclaredCallable(reference)
                if reference.instance().definition().symbol() == function.into()
                    && reference.abi() == CallableAbi::Bray
        ));
    }

    #[test]
    fn lowering_replaces_every_checked_memory_family_with_explicit_mir() {
        type Kind = CheckedMemoryOperationKind;
        type MemoryCase = (usize, fn(bray_symbols::TypeId) -> Kind);

        let cases: [MemoryCase; 19] = [
            (1, |ty| Kind::Address {
                kind: MemoryAddressKind::Shared,
                pointee: ty,
            }),
            (1, |ty| Kind::Address {
                kind: MemoryAddressKind::Mutable,
                pointee: ty,
            }),
            (0, |ty| Kind::Null { pointee: ty }),
            (1, |ty| Kind::IsNull { pointee: ty }),
            (2, |ty| Kind::Offset {
                unit: MemoryOffsetUnit::Element,
                pointee: ty,
            }),
            (2, |ty| Kind::Offset {
                unit: MemoryOffsetUnit::Byte,
                pointee: ty,
            }),
            (1, |ty| Kind::Reinterpret {
                source: ty,
                target: ty,
            }),
            (1, |ty| Kind::Read {
                pointee: ty,
                kind: MemoryReadKind::Copy,
            }),
            (2, |ty| Kind::Write { pointee: ty }),
            (3, |ty| Kind::Copy {
                pointee: ty,
                kind: MemoryCopyKind::NonOverlapping,
            }),
            (3, |ty| Kind::Copy {
                pointee: ty,
                kind: MemoryCopyKind::Overlapping,
            }),
            (0, |ty| Kind::LayoutQuery {
                ty,
                kind: MemoryLayoutQueryKind::Size,
            }),
            (0, |ty| Kind::LayoutQuery {
                ty,
                kind: MemoryLayoutQueryKind::Alignment,
            }),
            (0, |ty| Kind::LayoutQuery {
                ty,
                kind: MemoryLayoutQueryKind::Stride,
            }),
            (1, |ty| Kind::LayoutQuery {
                ty,
                kind: MemoryLayoutQueryKind::Layout,
            }),
            (2, |_| Kind::RawAllocate),
            (3, |_| Kind::RawDeallocate),
            (1, |_| Kind::Allocate),
            (1, |_| Kind::Deallocate),
        ];

        for (index, (argument_count, kind)) in cases.into_iter().enumerate() {
            let unit_id = 84_u32
                .checked_add(
                    u32::try_from(index).unwrap_or_else(|_| panic!("test case index must fit")),
                )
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

            let operations = CheckedMemoryOperations::try_new(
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

            fixture.storage_flow = fixture
                .storage_flow
                .with_memory_operations(
                    &operations,
                    [MemoryOperationDecision::new(
                        expression,
                        MemoryOperationStatus::Valid,
                    )],
                )
                .unwrap_or_else(|error| panic!("memory flow must validate: {error:?}"));

            let mir = lower_unit(fixture.input())
                .unwrap_or_else(|error| panic!("checked memory call must lower: {error:?}"));

            let operation = mir.operations().iter().find_map(|operation| match operation.kind() {
                MirOperationKind::Memory(memory) => Some(memory),
                _ => None,
            }).expect("checked memory family must lower to an explicit memory operation");

            assert_eq!(operation.kind(), &kind);
            assert_eq!(operation.operands().len(), argument_count);
            assert_eq!(operation.result_type().is_some(), kind.produces_value());

            assert!(operation.operands().iter().all(|operand| matches!(operand, bray_ir::MirOperand::Move(_))),
                "runtime memory operands must come from their actual staged input slots");

            assert_eq!(
                matches!(
                    mir.blocks()[0].terminator().kind(),
                    MirTerminatorKind::CheckCallOutcome { .. }
                ),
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
            .intern_constant_value(ConstantValueData::new(
                ty,
                ConstantValueKind::Boolean(false),
            ))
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
        .unwrap_or_else(|| panic!("test target-control contract must validate"));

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
        control_flow: CheckedControlFlow,
        types: CheckedExpressionTypes,
        patterns: CheckedPatterns,
        selections: CheckedSemanticSelections,
        literals: CheckedLiteralValues,
        storage: bray_bound_tree::StoragePlan,
        liveness: Liveness,
        refinements: CheckedRefinements,
        storage_flow: StorageFlow,
        dependencies: CheckedDependencyContracts,
        async_analysis: CheckedAsync,
        behavior: CheckedBodyBehavior,
        values: SemanticValueStore,
    }

    impl LoweringFixture {
        fn input(&self) -> LoweringInput<'_> {
            let target = test_mir_target();

            LoweringInput::new(
                &self.unit,
                None,
                &self.control_flow,
                &self.types,
                &self.patterns,
                &self.literals,
                &self.refinements,
                &self.storage,
                &self.liveness,
                &self.storage_flow,
                &self.dependencies,
                &self.selections,
                available_compiler_known_symbols(),
                &self.async_analysis,
                std::collections::BTreeSet::new(),
                &self.behavior,
                &self.values,
                &[],
                MirUnitKind::Synchronous,
                target,
                &crate::input::EMPTY_DECLARATION_PRECONDITIONS,
            )
        }
    }

    fn selected_call_fixture(
        unit_id: u32,
        include_default: bool,
    ) -> (LoweringFixture, bray_symbols::TypeId) {
        call_fixture(unit_id, 1, include_default)
    }

    fn call_fixture(
        unit_id: u32,
        argument_count: usize,
        include_default: bool,
    ) -> (LoweringFixture, bray_symbols::TypeId) {
        let values = SemanticValueStore::try_new()
            .unwrap_or_else(|error| panic!("test semantic values must initialize: {error:?}"));

        let ty = values
            .intern_type(TypeData::tuple([]))
            .unwrap_or_else(|error| panic!("test expression type must intern: {error:?}"));

        let function = FunctionSymbolId::from_symbol_id(SymbolId::new(1));

        let owner = GenericOwnerId::try_new(function.into())
            .unwrap_or_else(|| panic!("test function must be a generic owner"));

        let substitution = values
            .intern_generic_substitution(
                GenericSubstitutionData::try_new(owner, [], [])
                    .unwrap_or_else(|error| panic!("test substitution must validate: {error:?}")),
            )
            .unwrap_or_else(|error| panic!("test substitution must intern: {error:?}"));

        let definition = CallableDefinitionId::try_new(function.into())
            .unwrap_or_else(|| panic!("test function must be callable"));

        let target =
            BoundCallableTarget::Declaration(CallableInstanceData::new(definition, substitution));

        let resolution = BoundResolvedCall::new(target, [], BoundCallResult::Immediate(ty));

        let template = test_bound_unit(unit_id);
        let origin = bray_bound_tree::BoundNodeOrigin::source(template.key().source());
        let mut tree = BoundTreeBuilder::new(BoundUnitId::new(unit_id));

        let callee = push_expression(
            &mut tree,
            BoundExpression::Error(BoundErrorExpression::new(origin, ty)),
        );

        let arguments = (0..argument_count)
            .map(|_| {
                push_expression(
                    &mut tree,
                    BoundExpression::Literal(BoundLiteralExpression::new(
                        origin,
                        template.key().source().syntax().full_range(),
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
            .push_block(BoundBlock::new(
                origin,
                [BoundBlockItem::Expression(return_expression)],
                false,
            ))
            .unwrap_or_else(|error| panic!("test block must fit: {error:?}"));

        let unit = synchronous_callable_unit(&template, tree, origin, block);

        let result = ExpressionTypeResult::new(ty, ExpressionTypeStatus::Valid);

        let expressions = [callee]
            .into_iter()
            .chain(arguments.iter().copied())
            .chain([call, return_expression])
            .collect::<Vec<_>>();

        let types = uniform_expression_types(&unit, expressions.iter().copied(), result);

        let dependency = values
            .empty_dependency_contract_template()
            .unwrap_or_else(|error| panic!("empty dependency template must exist: {error:?}"));

        let mut selected_arguments = arguments
            .iter()
            .copied()
            .enumerate()
            .map(|(ordinal, expression)| {
                let ordinal = u32::try_from(ordinal)
                    .unwrap_or_else(|_| panic!("test parameter ordinal must fit"));

                SelectedArgument::Explicit {
                    expression,
                    parameter: Some(CallableParameterSymbolId::from_symbol_id(SymbolId::new(
                        ordinal + 2,
                    ))),
                    ordinal,
                    conversion: SelectedConversion::new(
                        ty,
                        ty,
                        bray_bound_tree::ConversionTarget::Identity,
                    ),
                    reborrow: None,
                }
            })
            .collect::<Vec<_>>();

        if include_default {
            let ordinal = u32::try_from(argument_count)
                .unwrap_or_else(|_| panic!("test parameter ordinal must fit"));

            selected_arguments.push(SelectedArgument::Default {
                parameter: CallableParameterSymbolId::from_symbol_id(SymbolId::new(3)),
                ordinal,
                provider: CallableParameterDefaultProviderSymbolId::from_symbol_id(SymbolId::new(
                    4,
                )),
                ty,
            });
        }

        let selected = SemanticSelection::Call(SelectedCall::new(
            resolution,
            ty,
            bray_symbols::CallableConstness::Runtime,
            CallableAbi::C,
            CallablePhaseBehaviors::empty(CallableDependencyContracts::synchronous(dependency)),
            None,
            selected_arguments,
            [],
        ));

        let completion_sites = selected.inputs().filter(|input| input.default_provider().is_some()).map(|input| {
            let ordinal = selected.input_ordinal(input.root()).expect("the checked default has an input ordinal");

            bray_bound_tree::BoundExecutionSite::CallInput { expression: call, ordinal }
        }).collect::<Vec<_>>();

        let selections = CheckedSemanticSelections::try_new(
            &unit,
            &types,
            [SemanticSelectionEntry::new(call, selected)],
        )
        .unwrap_or_else(|error| panic!("test call selection must validate: {error:?}"));

        let literals = CheckedLiteralValues::try_new(
            &unit,
            &types,
            &values,
            test_mir_target().machine().pointer_width_bits(),
            arguments
                .iter()
                .copied()
                .enumerate()
                .map(|(index, argument)| {
                    CheckedLiteralValueEntry::new(
                        argument,
                        constant_value(
                            &values,
                            ty,
                            u64::try_from(index + 1)
                                .unwrap_or_else(|_| panic!("test literal value must fit")),
                        ),
                    )
                }),
        )
        .unwrap_or_else(|error| panic!("test literal values must validate: {error:?}"));

        let mut fixture = lowering_fixture_from_parts(
            unit,
            types,
            selections,
            literals,
            values,
            &expressions,
            [ControlCompletionKind::Return],
        );

        let completions = completion_sites.iter().enumerate().map(|(index, _)| {
            let operation = bray_bound_tree::AnalysisOperationId::new(call.unit(), u32::try_from(index).unwrap());

            ((operation, bray_bound_tree::StorageOutcomeRows::default()), bray_bound_tree::StorageCompletion::default())
        }).collect();

        fixture.storage_flow = fixture.storage_flow.with_operation_completions(completions, |operation| {
            completion_sites[operation.to_index().expect("fixture operation has an index")]
        });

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
                template.key().source().syntax().full_range(),
                BoundLiteralKind::Integer,
                Some(ty),
                false,
            )),
        );

        let right = push_expression(
            &mut tree,
            BoundExpression::Literal(BoundLiteralExpression::new(
                origin,
                template.key().source().syntax().full_range(),
                BoundLiteralKind::Integer,
                Some(ty),
                false,
            )),
        );

        let binary = push_expression(
            &mut tree,
            BoundExpression::Binary(BoundBinaryExpression::new(
                origin,
                operator,
                [left, right],
                Some(ty),
                false,
            )),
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
            .push_block(BoundBlock::new(
                origin,
                [BoundBlockItem::Expression(return_expression)],
                false,
            ))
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

        lowering_fixture_from_parts(
            unit,
            types,
            selections,
            literals,
            values,
            &expressions,
            [ControlCompletionKind::Return],
        )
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
            ExpressionTypeEntry::new(
                operand,
                ExpressionTypeResult::new(nullable_type, ExpressionTypeStatus::Valid),
            ),
            ExpressionTypeEntry::new(
                propagation,
                ExpressionTypeResult::new(value_type, ExpressionTypeStatus::Valid),
            ),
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

        let literals = CheckedLiteralValues::try_new(
            &unit,
            &types,
            &values,
            test_mir_target().machine().pointer_width_bits(),
            [],
        )
        .unwrap_or_else(|error| panic!("empty literal values must validate: {error:?}"));

        let expressions = [operand, propagation, return_value, return_expression];

        lowering_fixture_from_parts(
            unit,
            types,
            selections,
            literals,
            values,
            &expressions,
            [
                ControlCompletionKind::Propagation,
                ControlCompletionKind::Return,
            ],
        )
    }

    fn lowering_fixture_from_parts(
        unit: BoundUnit,
        types: CheckedExpressionTypes,
        selections: CheckedSemanticSelections,
        literals: CheckedLiteralValues,
        values: SemanticValueStore,
        expressions: &[BoundExpressionId],
        completion: impl IntoIterator<Item = ControlCompletionKind>,
    ) -> LoweringFixture {
        let control_flow = CheckedControlFlow::new(
            unit.unit(),
            unit.key().kind(),
            ControlCompletion::from_kinds(completion),
        );

        let patterns = CheckedPatterns::new(unit.unit(), unit.key().kind(), [], [], [], []);
        let storage = fixture_value_storage(&unit, &types, &selections, &values, expressions);

        let exit_nodes = unit
            .tree()
            .expressions()
            .map(|(expression, _)| AnyBoundNodeId::Expression(expression))
            .chain(
                unit.tree()
                    .blocks()
                    .map(|(block, _)| AnyBoundNodeId::Block(block)),
            )
            .filter(|node| unit.view().node_is_recovered(*node) == Some(false))
            .collect::<Vec<_>>();

        let scope_exits = unit
            .tree()
            .blocks()
            .flat_map(|(scope, _)| exit_nodes.iter().copied().map(move |exit| (scope, exit)))
            .collect::<Vec<_>>();

        let storage_flow = StorageFlow::try_new(
            unit.unit(),
            unit.key().kind(),
            storage.access_plans().iter().map(|plan| bray_bound_tree::StorageOperationDecision::new(
                *plan,
                if plan.purpose() == bray_bound_tree::StorageAccessPurpose::ValueTransfer {
                    bray_bound_tree::StorageAccessPurpose::Move
                } else {
                    plan.purpose()
                },
                None, bray_bound_tree::StorageOperationStatus::Valid)),
            [],
            unit.tree().blocks().map(|(block, _)| block),
            scope_exits.iter().map(|(scope, exit)| {
                StorageExitDecision::new((*scope).into(), *exit, Default::default(), [], false)
            }),
            false,
        )
        .unwrap_or_else(|error| panic!("empty storage flow must validate: {error:?}"));

        let liveness = Liveness::try_new(unit.unit(), unit.key().kind(), [], [], [], [], [], false)
            .unwrap_or_else(|error| panic!("empty liveness must validate: {error:?}"));

        let refinements = CheckedRefinements::try_new(
            unit.unit(),
            unit.key().kind(),
            [],
            false,
        )
        .unwrap_or_else(|error| panic!("empty refinements must validate: {error:?}"));

        let dependencies = CheckedDependencyContracts::try_new(
            &unit,
            &storage,
            expressions
                .iter()
                .copied()
                .map(|expression| (expression.into(), BoundDependencyContract::new([]))),
            [],
            [],
            [],
            false,
        )
        .unwrap_or_else(|error| panic!("empty dependencies must validate: {error:?}"));

        let async_analysis = CheckedAsync::try_new(
            unit.unit(),
            unit.key().kind(),
            [],
            [],
            [],
            [],
            types
                .entries()
                .iter()
                .map(|entry| entry.result().ty())
                .collect::<std::collections::BTreeSet<_>>()
                .into_iter()
                .map(|ty| {
                    bray_bound_tree::StorageCleanupType::new(
                        ty,
                        bray_bound_tree::AsyncStorageCleanupRequirement::None,
                    )
                }),
            false,
        )
        .unwrap_or_else(|error| panic!("empty async analysis must validate: {error:?}"));

        let behavior = CheckedBodyBehavior::new(
            unit.unit(),
            unit.key().kind(),
            CurrentRunCancellation::NotEntered,
            false,
        );

        LoweringFixture {
            unit,
            control_flow,
            types,
            patterns,
            selections,
            literals,
            storage,
            liveness,
            refinements,
            storage_flow,
            dependencies,
            async_analysis,
            behavior,
            values,
        }
    }

    fn push_expression(
        tree: &mut BoundTreeBuilder,
        expression: BoundExpression,
    ) -> BoundExpressionId {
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
        use bray_bound_tree::{StorageAccess, StorageAccessPurpose, StorageAccessRoot, StorageBinding,
            StorageBindingTarget, StorageIdentity, StoragePath, StorageValueConsumptionPhase};

        let mut storage = StoragePlanBuilder::new(unit.unit(), unit.key().kind());

        for expression in expressions.iter().copied() {
            if matches!(unit.view().expression(expression), Some(BoundExpression::ControlTransfer(_))) {
                continue;
            }

            let ty = types.expression(expression).expect("fixture expression has its checked type").ty();
            let identity = storage.push_identity(StorageIdentity::Temporary(expression)).expect("fixture value identity is local");

            storage.set_identity_type(identity, ty).expect("fixture value retains its checked type");
            storage.set_value_slot(expression, identity).expect("fixture declares its actual evaluated output");

            storage.push_access(StorageAccess::new(StorageAccessRoot::Storage(identity), [], ty,
                unit.key().source(), false)).expect("fixture evaluated output access is local");
        }

        for entry in selections.entries().iter().filter(|entry| entry.selection().stages_inputs()) {
            let expression = entry.expression();

            for input in entry.selection().inputs() {
                let ordinal = entry.selection().input_ordinal(input.root()).expect("fixture input has its ordinal");
                let occurrence = bray_bound_tree::BoundExecutionSite::CallInput { expression, ordinal };
                let ty = input.ty(values);

                let identity = storage.push_identity(StorageIdentity::InvocationInput { expression, ordinal })
                    .expect("fixture private input identity is local");

                storage.set_identity_type(identity, ty).expect("fixture private input retains its target type");

                storage.bind(StorageBindingTarget::InvocationInput { expression, ordinal }, StorageBinding::Identity(identity))
                    .expect("fixture binds the selected private input");

                let access = storage.push_access(StorageAccess::new(StorageAccessRoot::Storage(identity), [], ty,
                    unit.key().source(), false)).expect("fixture private input access is local");

                if let Some(source) = input.expression() {
                    let source_root = storage.value_slot(source).expect("fixture explicit input has its produced value slot");
                    let source_ty = types.expression(source).expect("fixture input source has its checked type").ty();

                    let source_access = storage.push_access(StorageAccess::new(StorageAccessRoot::Storage(source_root), [], source_ty,
                        unit.key().source(), false)).expect("fixture source access names its produced value");

                    storage.plan_occurrence_access(occurrence, source, StorageAccessPurpose::ValueTransfer, source_access)
                        .expect("fixture stage captures its actual evaluated source");

                    storage.consume_value(occurrence, StorageValueConsumptionPhase::Completion, StoragePath::root(source_root))
                        .expect("fixture stage consumes its produced source after capture");
                }

                storage.plan_occurrence_access(occurrence, expression, StorageAccessPurpose::Initialize, access)
                    .expect("fixture stage publishes the private input");

                storage.plan_occurrence_access(expression.into(), expression, StorageAccessPurpose::ValueTransfer, access)
                    .expect("fixture callee receives the actual staged input");

                storage.consume_value(expression.into(), StorageValueConsumptionPhase::Admission, StoragePath::root(identity))
                    .expect("fixture admission consumes the private handle");
            }
        }

        storage.finish()
    }

    fn constant_value(
        values: &SemanticValueStore,
        ty: bray_symbols::TypeId,
        value: u64,
    ) -> bray_symbols::ConstantValueId {
        values
            .intern_constant_value(ConstantValueData::new(
                ty,
                ConstantValueKind::Integer(IntegerConstant::from_u64(value)),
            ))
            .unwrap_or_else(|error| panic!("test constant value must intern: {error:?}"))
    }
}
