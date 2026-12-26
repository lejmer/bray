use super::edge::{checked_call_operations, create_blocks, reachable_blocks};
use super::merge::{MergedValue, SharedExit};
use super::support::{llvm, physical_aggregate_element};
use crate::mapping::{LlvmDebugInfo, LlvmTypeMappings, apply_instance_optimization_attributes};
use crate::translation::frame::FrameLayout;
use bray_codegen::{
    CodegenFailure, CodegenFieldLayout, CodegenInstance, CodegenLinkage, CodegenRequest, CodegenSymbolMapping,
    CodegenTypeKind, CodegenTypeMapping,
};
use bray_ir::{MirBlockId, MirOperationId, MirPlace, MirStorageId, MirUnit, MirValueId};
use inkwell::basic_block::BasicBlock;
use inkwell::builder::Builder;
use inkwell::context::Context;
use inkwell::debug_info::DISubprogram;
use inkwell::module::Module;
use inkwell::types::{BasicType, StructType};
use inkwell::values::{BasicValueEnum, FunctionValue, PointerValue};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) enum TranslationError {
    Cancelled,
    Failed(CodegenFailure),
}

struct PreparedInstance<'context, 'request> {
    symbol: &'request CodegenSymbolMapping,
    function: FunctionValue<'context>,
    trampoline: Option<FunctionValue<'context>>,
    translate: bool,
}

pub(crate) fn translate_instances<'context, 'request>(
    context: &'context Context,
    module: &Module<'context>,
    request: CodegenRequest<'request>,
    types: &mut LlvmTypeMappings<'context, 'request>,
    debug: Option<&LlvmDebugInfo<'context>>,
) -> Result<(), TranslationError> {
    let mut prepared = Vec::with_capacity(request.unit().instances().len());

    for instance in request.unit().instances() {
        if request.cancellation().is_cancelled() {
            return Err(TranslationError::Cancelled);
        }

        types.select_instance(instance.key());

        if instance.protected_frame_identity().is_some() {
            prepared.push(None);

            continue;
        }

        let (symbol, function) = instance_function(module, request, instance);

        let translate = symbol.linkage() != CodegenLinkage::Import;

        let trampoline = symbol.native_entry().filter(|_| translate).map(|entry| {
            module
                .get_function(entry.name().as_str())
                .unwrap_or_else(|| panic!("the native entry {:?} must be declared", entry.name()))
        });

        prepared.push(Some(PreparedInstance { symbol, function, trampoline, translate }));
    }

    for (instance, prepared) in request.unit().instances().iter().zip(prepared) {
        if request.cancellation().is_cancelled() {
            return Err(TranslationError::Cancelled);
        }

        types.select_instance(instance.key());

        if instance.protected_frame_identity().is_some() {
            let (_, function) = instance_function(module, request, instance);

            apply_instance_optimization_attributes(function, instance, types).map_err(TranslationError::Failed)?;

            super::super::frame::translate_protected_instance(context, module, request, instance, types, debug)
                .map_err(TranslationError::Failed)?;

            continue;
        }

        let PreparedInstance { symbol, function, trampoline, translate } = prepared.unwrap_or_else(|| {
            panic!(
                "non-frame instance must have prepared LLVM translation state: {:?}",
                instance.key()
            )
        });

        if !translate {
            continue;
        }

        apply_instance_optimization_attributes(function, instance, types).map_err(TranslationError::Failed)?;

        translate_instance(context, module, request, instance, symbol, function, trampoline, types, debug)
            .map_err(TranslationError::Failed)?;
    }

    Ok(())
}

fn instance_function<'context, 'request>(
    module: &Module<'context>,
    request: CodegenRequest<'request>,
    instance: &CodegenInstance,
) -> (&'request CodegenSymbolMapping, FunctionValue<'context>) {
    let symbol = request
        .mappings()
        .instance_symbol(instance.key())
        .unwrap_or_else(|| panic!("codegen instance {:?} has no symbol mapping", instance.key()));

    let function = module.get_function(symbol.name().as_str()).unwrap_or_else(|| {
        panic!(
            "codegen instance {:?} maps to undeclared LLVM function {}",
            instance.key(),
            symbol.name().as_str()
        )
    });

    (symbol, function)
}

#[expect(
    clippy::too_many_arguments,
    reason = "instance translation joins checked codegen identity, native functions, type mappings, and debug information"
)]
fn translate_instance<'context, 'request>(
    context: &'context Context,
    module: &Module<'context>,
    request: CodegenRequest<'request>,
    instance: &'request CodegenInstance,
    symbol: &'request CodegenSymbolMapping,
    function: FunctionValue<'context>,
    trampoline: Option<FunctionValue<'context>>,
    types: &mut LlvmTypeMappings<'context, 'request>,
    debug: Option<&LlvmDebugInfo<'context>>,
) -> Result<(), CodegenFailure> {
    let source = instance
        .mir()
        .blocks()
        .first()
        .map(bray_ir::MirBlock::source)
        .expect("checked MIR translation requires an established mapping or value");

    let debug_scope =
        debug.and_then(|debug| debug.attach_function(function, symbol.name().as_str(), symbol.name().as_str(), source));

    UnitTranslator::new(
        context,
        module,
        request,
        instance,
        function,
        symbol.signature(),
        types,
        debug,
        debug_scope,
    )?
    .translate()?;

    if let Some(trampoline) = trampoline {
        super::callback::translate(context, module, request, symbol, function, trampoline, types)?;
    }

    Ok(())
}

pub(crate) struct UnitTranslator<'context, 'module, 'request, 'types> {
    pub(super) module: &'module Module<'context>,
    pub(super) request: CodegenRequest<'request>,
    pub(super) instance: &'request CodegenInstance,
    pub(super) unit: &'request MirUnit,
    pub(super) function: FunctionValue<'context>,
    pub(super) signature: &'request bray_codegen::CodegenCallableSignature,
    pub(super) types: &'types mut LlvmTypeMappings<'context, 'request>,
    pub(super) builder: Builder<'context>,
    pub(super) debug: Option<&'types LlvmDebugInfo<'context>>,
    pub(super) debug_scope: Option<DISubprogram<'context>>,
    pub(super) blocks: BTreeMap<MirBlockId, BasicBlock<'context>>,
    pub(super) reachable_blocks: BTreeSet<MirBlockId>,
    pub(super) checked_call_operations: BTreeSet<MirOperationId>,
    pub(super) forwarded_reports: super::forwarding::ForwardedReports,
    pub(super) resident_report: Option<super::forwarding::ResidentReport>,
    pub(super) returned_results: super::forwarding::ReturnedResults,
    /// The storage that the next call writes its result into instead of a temporary.
    pub(super) call_result: Option<PointerValue<'context>>,
    pub(super) local_call_outcome: Option<PointerValue<'context>>,
    pub(super) local_outcome_aliases: BTreeSet<MirStorageId>,
    pub(super) unobservable_shields: BTreeSet<bray_ir::MirOperationId>,
    pub(super) current_block: Option<MirBlockId>,
    pub(super) phis: BTreeMap<MirValueId, MergedValue<'context>>,
    pub(super) storages: BTreeMap<MirStorageId, PointerValue<'context>>,
    pub(super) values: BTreeMap<MirValueId, BasicValueEnum<'context>>,
    pub(super) moved_reports: Vec<MirPlace>,
    /// The addresses of places that can lack the alignment of their types.
    pub(super) packed_addresses: BTreeSet<MirValueId>,
    /// The storages that hold such an address, so that an assignment can reach its place later.
    pub(super) packed_pointers: BTreeSet<MirStorageId>,
    pub(super) panic_report_context: Option<PointerValue<'context>>,
    pub(super) pending_call_panic_report_context: Option<PointerValue<'context>>,
    pub(super) propagated_outcome_return: Option<BasicBlock<'context>>,
    /// Where the unit ends when it succeeded.
    pub(super) completed_exit: Option<SharedExit<'context>>,
    /// Where the unit returns an aggregate in registers.
    pub(super) aggregate_exit: Option<SharedExit<'context>>,
    pub(super) host_root: Option<BasicValueEnum<'context>>,
    pub(super) host_result: Option<BasicValueEnum<'context>>,
    pub(super) synchronous_continuation: Option<super::effect::SynchronousContinuation<'context>>,
    pub(super) host_status: Option<inkwell::values::IntValue<'context>>,
    pub(super) host_selection_continuation: Option<BasicBlock<'context>>,
    pub(super) host_selection_shutdown: Option<BasicBlock<'context>>,
    pub(super) host_selection_statuses: Vec<(inkwell::values::IntValue<'context>, BasicBlock<'context>)>,
    pub(super) frame_broadcast: bool,
    pub(super) frame_layout: Option<&'types FrameLayout<'context>>,
    pub(super) frame_dispatch: Option<BasicBlock<'context>>,
    pub(super) frame_progress: Option<BasicValueEnum<'context>>,
}

impl<'context, 'module, 'request, 'types> UnitTranslator<'context, 'module, 'request, 'types> {
    pub(super) fn allocate_temporary(
        &self,
        ty: impl BasicType<'context>,
        name: &str,
    ) -> Result<PointerValue<'context>, CodegenFailure> {
        crate::translation::allocate_temporary(self.types.context(), &self.builder, ty, name)
    }

    /// Returns whether the resident report may hold a value in the block being translated.
    pub(super) fn resident_report_may_be_live(&self) -> bool {
        self.resident_report
            .as_ref()
            .zip(self.current_block)
            .is_some_and(|(resident, block)| resident.may_be_live(block))
    }

    /// Returns whether a report taken from `context` into `destination` already rests there.
    pub(super) fn rests_in_outcome(&self, context: PointerValue<'context>, destination: &bray_ir::MirPlace) -> bool {
        destination.projections().is_empty()
            && ((self.panic_report_context == Some(context) && self.is_resident_report(destination))
                || (self.local_call_outcome == Some(context)
                    && self.local_outcome_aliases.contains(&destination.storage())))
    }

    /// Returns whether `place` is the resident report in the incoming outcome context.
    pub(super) fn is_resident_report(&self, place: &bray_ir::MirPlace) -> bool {
        place.projections().is_empty()
            && self
                .resident_report
                .as_ref()
                .is_some_and(|resident| resident.storage() == place.storage())
    }

    /// Returns where the caller receives the result, when a returned part with this type can rest there.
    pub(super) fn result_storage(&self, ty: bray_symbols::TypeId) -> Option<PointerValue<'context>> {
        let bray_codegen::CodegenResultMapping::Indirect { pointee, .. } = self.signature.result() else {
            return None;
        };

        // Another calling convention can have other rules for the storage of its result.
        (self.signature.abi() == bray_symbols::CallableAbi::Bray
            && self.equivalent_codegen_layout(ty, *pointee).is_some())
        .then(|| {
            self.function
                .get_first_param()
                .and_then(super::support::pointer_value)
                .expect("an indirect result has its storage parameter")
        })
    }

    /// Returns whether a storage is the one where the caller receives the result.
    pub(super) fn rests_in_result(&self, storage: MirStorageId) -> bool {
        let ty = self.unit.storage(storage).expect("a place names a storage of its unit").ty();

        self.result_storage(ty)
            .is_some_and(|result| self.storages.get(&storage) == Some(&result))
    }

    /// Returns the storage of the result when this value rests there.
    pub(super) fn returned_value_storage(&self, value: MirValueId) -> Option<PointerValue<'context>> {
        let ty = self.unit.value(value).expect("a returned value has its checked type").ty();

        self.returned_results
            .contains_value(value)
            .then(|| self.result_storage(ty))
            .flatten()
    }

    pub(super) fn type_mapping(&self, ty: bray_symbols::TypeId) -> Option<&'request CodegenTypeMapping> {
        self.request.mappings().instance_ty(self.instance.key(), ty)
    }

    pub(super) fn mapped_type_size(&self, ty: bray_symbols::TypeId) -> u64 {
        self.mapped_type_layout(ty).size()
    }

    fn mapped_type_layout(&self, ty: bray_symbols::TypeId) -> bray_target::TargetValueLayout {
        self.type_mapping(ty)
            .and_then(bray_codegen::CodegenTypeMapping::layout)
            .unwrap_or_else(|| {
                panic!(
                    "codegen instance {:?} has no realized layout for type {ty:?}",
                    self.instance.key()
                )
            })
    }

    pub(super) fn aggregate_element(
        &self,
        fields: &[CodegenFieldLayout],
        semantic_index: usize,
    ) -> Result<u32, CodegenFailure> {
        physical_aggregate_element(fields, semantic_index, |field| self.mapped_type_layout(field.ty()))
    }

    pub(super) fn aggregate_value_element(
        &self,
        fields: &[CodegenFieldLayout],
        semantic_index: usize,
    ) -> Result<usize, CodegenFailure> {
        crate::conversion::resource_limit(
            self.aggregate_element(fields, semantic_index)?,
            bray_diagnostics::DiagnosticCodegenResource::AggregateElementIndex,
        )
    }

    pub(super) fn pointer_field_index(&self, fields: &[CodegenFieldLayout]) -> usize {
        fields
            .iter()
            .position(|field| {
                self.type_mapping(field.ty())
                    .is_some_and(|mapping| matches!(mapping.kind(), CodegenTypeKind::Pointer { .. }))
            })
            .expect("checked aggregate must contain its pointer field")
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "translator construction keeps independent LLVM, MIR, type, and debug inputs explicit"
    )]
    pub(super) fn new(
        context: &'context Context,
        module: &'module Module<'context>,
        request: CodegenRequest<'request>,
        instance: &'request CodegenInstance,
        function: FunctionValue<'context>,
        signature: &'request bray_codegen::CodegenCallableSignature,
        types: &'types mut LlvmTypeMappings<'context, 'request>,
        debug: Option<&'types LlvmDebugInfo<'context>>,
        debug_scope: Option<DISubprogram<'context>>,
    ) -> Result<Self, CodegenFailure> {
        let unit = instance.mir();
        let builder = context.create_builder();

        let is_report = |ty| {
            request
                .mappings()
                .instance_ty(instance.key(), ty)
                .and_then(CodegenTypeMapping::behavior)
                == Some(bray_codegen::CodegenTypeBehavior::PanicReport)
        };

        let runs_nothing = |operation| {
            request.mappings().operation(instance.key(), operation).is_some_and(|mapping| {
                !mapping.helpers().is_empty()
                    && mapping.helpers().iter().all(bray_codegen::CodegenHelperMapping::runs_nothing)
            })
        };

        let resident_report = signature
            .has_panic_report_context()
            .then(|| super::forwarding::resident_report(unit, is_report, runs_nothing))
            .flatten();

        // Calls that may run while the resident report holds a value use their own outcome.
        let reachable_blocks = reachable_blocks(
            unit,
            |block| {
                signature.has_panic_report_context()
                    && !resident_report.as_ref().is_some_and(|resident| resident.may_be_live(block))
            },
            [unit.entry()],
        );

        let blocks = create_blocks(context, function, unit, Some(&reachable_blocks));
        let checked_call_operations = checked_call_operations(unit);
        let forwarded_reports = super::forwarding::forwarded_reports(unit, is_report);

        // Units without an incoming outcome run every call through one local outcome.
        let local_outcome_aliases = if signature.has_panic_report_context() {
            BTreeSet::new()
        } else {
            super::forwarding::local_outcome_aliases(unit, is_report)
        };

        let unobservable_shields = bray_ir::unobservable_shields(unit, |operation| {
            request.mappings().operation(instance.key(), operation).is_some_and(|mapping| {
                mapping
                    .helpers()
                    .iter()
                    .all(|helper| helper.runs_nothing() || helper.cancellation_free())
            })
        });

        let panic_report_context = super::panic::incoming_panic_report_context(function, signature);

        Ok(Self {
            module,
            request,
            instance,
            unit,
            function,
            signature,
            types,
            builder,
            debug,
            debug_scope,
            blocks,
            reachable_blocks,
            checked_call_operations,
            forwarded_reports,
            resident_report,
            returned_results: super::forwarding::returned_results(unit),
            call_result: None,
            local_call_outcome: None,
            local_outcome_aliases,
            unobservable_shields,
            current_block: None,
            phis: BTreeMap::new(),
            storages: BTreeMap::new(),
            values: BTreeMap::new(),
            moved_reports: Vec::new(),
            packed_addresses: BTreeSet::new(),
            packed_pointers: BTreeSet::new(),
            panic_report_context,
            pending_call_panic_report_context: None,
            propagated_outcome_return: None,
            completed_exit: None,
            aggregate_exit: None,
            host_root: None,
            host_result: None,
            synchronous_continuation: None,
            host_status: None,
            host_selection_continuation: None,
            host_selection_shutdown: None,
            host_selection_statuses: Vec::new(),
            frame_broadcast: false,
            frame_layout: None,
            frame_dispatch: None,
            frame_progress: None,
        })
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "frame translator construction keeps independent LLVM, MIR, type, and debug inputs explicit"
    )]
    pub(crate) fn for_frame_operation(
        context: &'context Context,
        module: &'module Module<'context>,
        request: CodegenRequest<'request>,
        instance: &'request CodegenInstance,
        function: FunctionValue<'context>,
        frame_layout: &'types FrameLayout<'context>,
        operation: bray_runtime_interface::ProtectedFrameOperation,
        types: &'types mut LlvmTypeMappings<'context, 'request>,
        debug: Option<&'types LlvmDebugInfo<'context>>,
        debug_scope: Option<DISubprogram<'context>>,
    ) -> Result<Self, CodegenFailure> {
        let signature = request
            .mappings()
            .instance_symbol(instance.key())
            .map(CodegenSymbolMapping::signature)
            .expect("checked MIR translation requires an established mapping or value");

        let unit = instance.mir();
        let dispatch = context.append_basic_block(function, "frame.dispatch");

        let frame_broadcast = match operation {
            bray_runtime_interface::ProtectedFrameOperation::TaskBroadcast => true,
            bray_runtime_interface::ProtectedFrameOperation::Resume => false,
            other => panic!("MIR frame translation requires resume or broadcast, got {other:?}"),
        };

        let entries = unit
            .frame_descriptor()
            .expect("protected frame has its descriptor")
            .states()
            .iter()
            .map(|state| {
                if frame_broadcast {
                    state.retention().broadcast()
                } else {
                    state.entry()
                }
            });

        let reachable_blocks = reachable_blocks(unit, |_| false, entries);
        let blocks = create_blocks(context, function, unit, Some(&reachable_blocks));
        let checked_call_operations = checked_call_operations(unit);

        Ok(Self {
            module,
            request,
            instance,
            unit,
            function,
            signature,
            types,
            builder: context.create_builder(),
            debug,
            debug_scope,
            blocks,
            reachable_blocks,
            checked_call_operations,
            forwarded_reports: super::forwarding::ForwardedReports::default(),
            resident_report: None,
            returned_results: super::forwarding::ReturnedResults::default(),
            call_result: None,
            local_call_outcome: None,
            local_outcome_aliases: BTreeSet::new(),
            unobservable_shields: BTreeSet::new(),
            current_block: None,
            phis: BTreeMap::new(),
            storages: BTreeMap::new(),
            values: BTreeMap::new(),
            moved_reports: Vec::new(),
            packed_addresses: BTreeSet::new(),
            packed_pointers: BTreeSet::new(),
            panic_report_context: None,
            pending_call_panic_report_context: None,
            propagated_outcome_return: None,
            completed_exit: None,
            aggregate_exit: None,
            host_root: None,
            host_result: None,
            synchronous_continuation: None,
            host_status: None,
            host_selection_continuation: None,
            host_selection_shutdown: None,
            host_selection_statuses: Vec::new(),
            frame_broadcast,
            frame_layout: Some(frame_layout),
            frame_dispatch: Some(dispatch),
            frame_progress: None,
        })
    }

    pub(crate) fn translate(mut self) -> Result<(), CodegenFailure> {
        self.create_block_parameters()?;
        self.create_storages()?;
        self.bind_parameters()?;
        self.translate_frame_dispatch()?;

        for (id, block) in self.unit.blocks_with_ids() {
            let Some(llvm_block) = self.blocks.get(&id).copied() else {
                continue;
            };

            self.builder.position_at_end(llvm_block);
            self.current_block = Some(id);

            if !self.reachable_blocks.contains(&id) {
                llvm(self.builder.build_unreachable())?;

                continue;
            }

            for operation_id in block.operations() {
                if self.forwarded_reports.is_forwarded(*operation_id) {
                    continue;
                }

                let operation = self
                    .unit
                    .operation(*operation_id)
                    .expect("checked MIR translation requires an established mapping or value");

                self.set_debug_location(operation.source());

                self.translate_operation(*operation_id, operation)?;
            }

            self.set_debug_location(block.terminator().source());
            self.translate_terminator(id, block.terminator().kind())?;
        }

        Ok(())
    }

    fn set_debug_location(&self, source: &bray_ir::MirSourceAnchor) {
        match (self.debug, self.debug_scope) {
            (Some(debug), Some(scope)) => debug.set_location(&self.builder, scope, source),
            (None, None) => {}
            (Some(_), None) | (None, Some(_)) => self.builder.unset_current_debug_location(),
        }
    }

    fn translate_frame_dispatch(&mut self) -> Result<(), CodegenFailure> {
        let (Some(frame_context), Some(dispatch)) = (self.frame_context(), self.frame_dispatch) else {
            return Ok(());
        };

        let descriptor = self
            .unit
            .frame_descriptor()
            .expect("checked MIR translation requires an established mapping or value");

        self.builder.position_at_end(dispatch);

        let pointer = self.frame_context_pointer()?;

        let state_pointer = llvm(self.builder.build_struct_gep(
            frame_context,
            pointer,
            crate::translation::frame::FRAME_STATE_FIELD,
            "frame.state.pointer",
        ))?;

        let state = llvm(
            self.builder
                .build_load(self.types.context().i32_type(), state_pointer, "frame.state"),
        )?
        .into_int_value();

        let mut cases = Vec::with_capacity(descriptor.states().len());

        for state in descriptor.states() {
            let entry = self.block(if self.frame_broadcast {
                state.retention().broadcast()
            } else {
                state.entry()
            });

            cases.push((
                self.types.context().i32_type().const_int(u64::from(state.state().raw()), false),
                entry,
            ));
        }

        if self.frame_broadcast {
            let terminal = self
                .types
                .context()
                .append_basic_block(self.function, "frame.terminal.broadcast");

            cases.push((self.terminal_frame_state()?, terminal));
            self.builder.position_at_end(terminal);

            self.return_broadcast_outcome(
                bray_runtime_abi::NativeFrameProgressKind::COMPLETED,
                self.types.context().i64_type().const_zero().into(),
            )?;
        }

        let fallback = self.types.context().append_basic_block(self.function, "frame.invalid-state");

        self.builder.position_at_end(dispatch);

        llvm(self.builder.build_switch(state, fallback, &cases))?;

        self.builder.position_at_end(fallback);

        let failure = crate::native::frame_progress_type(self.types.context()).const_named_struct(&[
            self.types.context().i32_type().const_int(4, false).into(),
            self.types.context().i32_type().const_zero().into(),
            self.types.context().i64_type().const_zero().into(),
            crate::native::panic_report_type(self.types.context()).const_zero().into(),
        ]);

        self.return_frame_progress(failure.into())?;

        Ok(())
    }

    pub(super) fn frame_context_argument(&self) -> inkwell::values::IntValue<'context> {
        self.function
            .get_nth_param(crate::native::frame_parameter_index(
                self.request.target(),
                bray_runtime_interface::ProtectedFrameOperation::Resume,
                0,
            ))
            .and_then(super::support::int_value)
            .expect("protected-frame resume function must carry its context argument")
    }

    /// Returns the type of the frame that this unit runs in.
    pub(super) fn frame_context(&self) -> Option<StructType<'context>> {
        self.frame_layout.map(FrameLayout::context_type)
    }

    pub(super) fn frame_context_pointer(&self) -> Result<PointerValue<'context>, CodegenFailure> {
        llvm(self.builder.build_int_to_ptr(
            self.frame_context_argument(),
            self.types.context().ptr_type(inkwell::AddressSpace::default()),
            "frame.context",
        ))
    }

    pub(super) fn terminal_frame_state(&self) -> Result<inkwell::values::IntValue<'context>, CodegenFailure> {
        crate::translation::frame::terminal_state(
            self.types.context(),
            self.unit.frame_descriptor().expect("protected frame has its descriptor"),
        )
    }
}
