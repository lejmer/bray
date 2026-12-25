use bray_bound_tree::{CheckedMemoryOperationKind, MemoryLayoutQueryKind, PatternProjection};
use bray_ir::{MirOperand, MirOperation, MirOperationKind, MirPanicCause, MirPlace, MirRuntimeReference};
use bray_source::SourceStore;
use bray_symbols::{AnySymbolId, SemanticValueStore, SymbolGraph, TypeId};

use super::data::{
    InspectionMirAttribute, InspectionMirAttributeValue, InspectionMirNamedOperand, InspectionMirNamedPlace,
    InspectionMirNamedSymbol, InspectionMirNamedType, InspectionMirOperation, InspectionMirSemanticValue,
    MirInspectionModelError,
};
use super::operand::{inspection_operand, inspection_place};
use super::runtime::{async_operation, host_operation, runtime_reference};
use super::selection::{
    call_parts, callable_reference, construction_input, construction_input_symbol, construction_target,
    conversion_parts,
};
use super::source::inspection_source_anchor;
use super::text::{
    aggregate_kind, binary_operator, borrow_kind, cleanup_phase, compact_id, pattern_operation, store_kind,
    unary_operator,
};
use crate::inspection::{InspectionSymbolIdentity, InspectionType};

pub(super) struct OperationParts {
    attributes: Vec<InspectionMirAttribute>,
    operands: Vec<InspectionMirNamedOperand>,
    places: Vec<InspectionMirNamedPlace>,
    symbols: Vec<InspectionMirNamedSymbol>,
    types: Vec<InspectionMirNamedType>,
    semantic_values: Vec<InspectionMirSemanticValue>,
}

impl OperationParts {
    fn new() -> Self {
        Self {
            attributes: Vec::new(),
            operands: Vec::new(),
            places: Vec::new(),
            symbols: Vec::new(),
            types: Vec::new(),
            semantic_values: Vec::new(),
        }
    }

    pub(super) fn attribute(&mut self, name: impl Into<String>, value: impl Into<InspectionMirAttributeValue>) {
        self.attributes
            .push(InspectionMirAttribute { name: name.into(), value: value.into() });
    }

    pub(super) fn operand(
        &mut self,
        role: impl Into<String>,
        operand: &MirOperand,
        context: &MirInspectionContext<'_>,
    ) -> Result<(), MirInspectionModelError> {
        self.operands.push(InspectionMirNamedOperand {
            role: role.into(),
            operand: inspection_operand(operand, context)?,
        });

        Ok(())
    }

    fn optional_operand(
        &mut self,
        role: impl Into<String>,
        operand: Option<&MirOperand>,
        context: &MirInspectionContext<'_>,
    ) -> Result<(), MirInspectionModelError> {
        if let Some(operand) = operand {
            self.operand(role, operand, context)?;
        }

        Ok(())
    }

    pub(super) fn place(
        &mut self,
        role: impl Into<String>,
        place: &MirPlace,
        context: &MirInspectionContext<'_>,
    ) -> Result<(), MirInspectionModelError> {
        self.places.push(InspectionMirNamedPlace {
            role: role.into(),
            place: inspection_place(place, context)?,
        });

        Ok(())
    }

    pub(super) fn symbol(&mut self, role: impl Into<String>, symbol: AnySymbolId, symbols: &SymbolGraph) {
        self.symbols.push(InspectionMirNamedSymbol {
            role: role.into(),
            symbol: InspectionSymbolIdentity::from_symbol(symbols, symbol),
        });
    }

    pub(super) fn r#type(
        &mut self,
        role: impl Into<String>,
        ty: TypeId,
        context: &MirInspectionContext<'_>,
    ) -> Result<(), MirInspectionModelError> {
        self.types.push(InspectionMirNamedType {
            role: role.into(),
            r#type: InspectionType::from_type(context.semantic_values, context.symbols, ty)?,
        });

        Ok(())
    }

    pub(super) fn semantic_value(
        &mut self,
        role: impl Into<String>,
        value_kind: &'static str,
        id: u32,
        text: Option<String>,
    ) {
        self.semantic_values
            .push(InspectionMirSemanticValue { role: role.into(), value_kind, id, text });
    }
}

pub(super) struct MirInspectionContext<'model> {
    pub(super) symbols: &'model SymbolGraph,
    pub(super) semantic_values: &'model SemanticValueStore,
}

pub(super) fn inspection_operation(
    id: u32,
    operation: &MirOperation,
    symbols: &SymbolGraph,
    semantic_values: &SemanticValueStore,
    sources: &SourceStore,
) -> Result<InspectionMirOperation, MirInspectionModelError> {
    let context = MirInspectionContext { symbols, semantic_values };

    let mut parts = OperationParts::new();
    let operation_kind = operation_parts(operation.kind(), &mut parts, &context)?;

    Ok(InspectionMirOperation {
        id,
        operation_kind,
        result: operation.result().map(|result| result.slot()),
        source: inspection_source_anchor(operation.source(), symbols, sources),
        attributes: parts.attributes,
        operands: parts.operands,
        places: parts.places,
        symbols: parts.symbols,
        types: parts.types,
        semantic_values: parts.semantic_values,
    })
}

fn operation_parts(
    operation: &MirOperationKind,
    parts: &mut OperationParts,
    context: &MirInspectionContext<'_>,
) -> Result<&'static str, MirInspectionModelError> {
    if let Some(collection) = operation.cleanup_collection() {
        parts.place("cleanup_state", collection.state(), context)?;
        parts.place("cleanup_report", collection.report(), context)?;

        if let Some(retention) = collection.retention() {
            parts.attribute("cleanup_broadcast", retention.broadcast().slot());
            parts.attribute("cleanup_completion", retention.is_completion_cleanup());
        }
    }

    let kind = match operation {
        MirOperationKind::AnonymousCallable(key) => {
            match key {
                bray_ir::MirAnonymousCallableReference::Bound(key) => {
                    parts.attribute("unit_kind", key.kind().as_str());
                }
                bray_ir::MirAnonymousCallableReference::Imported(key) => {
                    parts.symbol("owner", key.owner(), context.symbols);
                    parts.attribute("template", key.template().raw());
                }
            }

            "anonymous_callable"
        }
        MirOperationKind::DeclaredCallable(callable) => {
            callable_reference("callable", callable.reference(), parts, context);

            "declared_callable"
        }
        MirOperationKind::TraitView { operand, owner, entries } => {
            if let Some(owner) = owner {
                parts.r#type("hidden_owner", owner.ty, context)?;

                for (role, borrow) in ["storage_borrow", "storage_borrow_mut"].into_iter().zip(&owner.borrows) {
                    callable_reference(role, borrow.reference(), parts, context);
                }
            }

            trait_view_entries(operand, entries, parts, context)?;

            "trait_view"
        }
        MirOperationKind::TraitViewMethod { operand, slot } => {
            parts.operand("operand", operand, context)?;
            parts.attribute("slot", slot.raw());

            "trait_view_method"
        }
        MirOperationKind::Store { kind, destination, value } => {
            parts.attribute("mode", store_kind(*kind));
            parts.place("destination", destination, context)?;
            parts.operand("value", value, context)?;

            "store"
        }
        MirOperationKind::SuppressReport { report, incident, runtime } => {
            report_suppression_parts(report, incident, *runtime, parts, context)?;

            "suppress_report"
        }
        MirOperationKind::ReportPanic { report, runtime } => {
            parts.place("report", report, context)?;
            runtime_reference("runtime", *runtime, parts);

            "report_panic"
        }
        MirOperationKind::Borrow { kind, place } => {
            parts.attribute("borrow_kind", borrow_kind(*kind));
            parts.place("place", place, context)?;

            "borrow"
        }
        MirOperationKind::SliceLength(place) => {
            parts.place("place", place, context)?;

            "slice_length"
        }
        MirOperationKind::Unary { operator, operand } => {
            parts.attribute("operator", unary_operator(*operator));
            parts.operand("operand", operand, context)?;

            "unary"
        }
        MirOperationKind::Binary { operator, left, right } => {
            parts.attribute("operator", binary_operator(*operator));
            parts.operand("left", left, context)?;
            parts.operand("right", right, context)?;

            "binary"
        }
        MirOperationKind::Aggregate(aggregate) => {
            parts.attribute("aggregate_kind", aggregate_kind(aggregate.kind()));

            for (index, operand) in aggregate.operands().iter().enumerate() {
                parts.operand(format!("element[{index}]"), operand, context)?;
            }

            "aggregate"
        }
        MirOperationKind::Construct(construction) => {
            construction_target(construction.target(), parts, context)?;

            for input in construction.inputs() {
                let ordinal = input.ordinal();

                parts.attribute("input", format!("{}:{ordinal}", construction_input(input.input())));

                parts.symbol(
                    format!("input[{ordinal}]"),
                    construction_input_symbol(input.input()),
                    context.symbols,
                );

                parts.operand(format!("input[{ordinal}]"), input.value(), context)?;
            }

            "construct"
        }
        MirOperationKind::Convert { operand, conversion } => {
            conversion_parts("conversion", conversion, parts, context)?;
            parts.operand("operand", operand, context)?;

            "convert"
        }
        MirOperationKind::NumericConversion { kind, operand, .. } => {
            parts.attribute(
                "policy",
                match kind {
                    bray_ir::MirNumericConversionKind::Truncate => "truncate",
                },
            );

            parts.operand("operand", operand, context)?;

            "numeric_conversion"
        }
        MirOperationKind::NullableQuery(query) => {
            nullable_query_parts(query, parts, context)?;

            "nullable_query"
        }
        MirOperationKind::PatternProjection { subject, projection, operation } => {
            pattern_projection_parts(*projection, parts, context.symbols);
            parts.attribute("operation", pattern_operation(*operation));
            parts.operand("subject", subject, context)?;

            "pattern_projection"
        }
        MirOperationKind::Call(call) => {
            call_parts(call, parts, context)?;

            "call"
        }
        MirOperationKind::Memory(memory) => {
            memory_operation_parts(memory, parts, context)?;

            "memory"
        }
        MirOperationKind::Text(text) => {
            text_operation_parts(text, parts, context)?;

            "text"
        }
        MirOperationKind::PanicReport(cause) => {
            match cause {
                MirPanicCause::Message(message) => parts.operand("message", message, context)?,
                MirPanicCause::Assertion(message) => {
                    parts.attribute("cause", "assertion");

                    parts.optional_operand("message", message.as_ref(), context)?;
                }
                MirPanicCause::ExplicitTestFailure(message) => {
                    parts.attribute("cause", "explicit_test_failure");
                    parts.operand("message", message, context)?;
                }
                MirPanicCause::MemoryLayoutSizeOverflow => {
                    parts.attribute("cause", "memory_layout_size_overflow");
                }
                MirPanicCause::MemoryLayoutUnsupportedAlignment => {
                    parts.attribute("cause", "memory_layout_unsupported_alignment");
                }
            }

            "panic_report"
        }
        MirOperationKind::AdmitOutgoing { owner, runtime } | MirOperationKind::DischargeOutgoing { owner, runtime } => {
            outgoing_owner_parts(owner, parts, context)?;
            runtime_reference("runtime", *runtime, parts);

            if matches!(operation, MirOperationKind::AdmitOutgoing { .. }) {
                "outgoing_admission"
            } else {
                "outgoing_discharge"
            }
        }
        MirOperationKind::Quiesce { place, .. } => {
            parts.place("place", place, context)?;

            "quiesce"
        }
        MirOperationKind::ReleaseBuffer { place, .. } => {
            parts.place("place", place, context)?;

            "release_buffer"
        }
        MirOperationKind::ReleaseOwnedStorage { place, .. } => {
            parts.place("place", place, context)?;

            "release_owned_storage"
        }
        MirOperationKind::Destroy { place, abandoned, .. } => {
            parts.place("place", place, context)?;

            parts.optional_operand("abandoned", abandoned.as_ref(), context)?;

            "destroy"
        }
        MirOperationKind::Cleanup { phase, place, .. } => {
            parts.attribute("phase", cleanup_phase(*phase));
            parts.place("place", place, context)?;

            "cleanup"
        }
        MirOperationKind::Async(operation) => async_operation(operation, parts, context)?,
        MirOperationKind::Host(operation) => host_operation(operation, parts),
    };

    Ok(kind)
}

fn report_suppression_parts(
    report: &MirPlace,
    incident: &MirPlace,
    runtime: MirRuntimeReference,
    parts: &mut OperationParts,
    context: &MirInspectionContext<'_>,
) -> Result<(), MirInspectionModelError> {
    parts.place("report", report, context)?;
    parts.place("incident", incident, context)?;
    runtime_reference("runtime", runtime, parts);

    Ok(())
}

fn outgoing_owner_parts(
    owner: &bray_ir::MirOutgoingOwner,
    parts: &mut OperationParts,
    context: &MirInspectionContext<'_>,
) -> Result<(), MirInspectionModelError> {
    match owner {
        bray_ir::MirOutgoingOwner::FrameFactory(callee) => parts.operand("factory", callee, context),
        bray_ir::MirOutgoingOwner::Value(ty) => parts.r#type("owner", *ty, context),
        bray_ir::MirOutgoingOwner::Contents(ty) => parts.r#type("contents", *ty, context),
        bray_ir::MirOutgoingOwner::Held(value) => parts.operand("held", value, context),
        bray_ir::MirOutgoingOwner::Unused(value) => parts.operand("unused", value, context),
        bray_ir::MirOutgoingOwner::Invocation { selection, result } => {
            callable_reference("callable", selection.reference(), parts, context);

            parts.r#type("result", result.ty(), context)
        }
    }
}

fn trait_view_entries(
    operand: &MirOperand,
    entries: &[Option<bray_ir::MirTraitViewEntry>],
    parts: &mut OperationParts,
    context: &MirInspectionContext<'_>,
) -> Result<(), MirInspectionModelError> {
    parts.operand("operand", operand, context)?;
    parts.attribute("entry_count", compact_id(entries.len()));

    for (index, entry) in entries.iter().enumerate() {
        let role = format!("entry[{index}]");

        let Some(entry) = entry else {
            parts.attribute(role, "excluded");
            continue;
        };

        callable_reference(&role, entry.callable().reference(), parts, context);

        if matches!(entry, bray_ir::MirTraitViewEntry::Consuming(_)) {
            parts.attribute(format!("{role}_receiver"), "consumed");
        }

        if let Some(bray_symbols::DefaultValueProvider::CallableParameter(provider)) = entry.default_provider() {
            parts.symbol(format!("{role}_provider"), provider.into(), context.symbols);
        }

        for (ordinal, witness) in entry.callable().witnesses().iter().enumerate() {
            parts.semantic_value(
                format!("{role}_witness[{ordinal}]"),
                "implementation_instance",
                witness.slot(),
                None,
            );
        }
    }

    Ok(())
}

fn text_operation_parts(
    text: &bray_ir::MirTextOperation,
    parts: &mut OperationParts,
    context: &MirInspectionContext<'_>,
) -> Result<(), MirInspectionModelError> {
    parts.attribute(
        "operation",
        match text.kind() {
            bray_ir::MirTextOperationKind::ScalarCount => "scalar_count",
            bray_ir::MirTextOperationKind::IsEmpty => "is_empty",
            bray_ir::MirTextOperationKind::Equals => "equals",
            bray_ir::MirTextOperationKind::Compare => "compare",
            bray_ir::MirTextOperationKind::ScalarAt => "scalar_at",
            bray_ir::MirTextOperationKind::ScalarSlice => "scalar_slice",
            bray_ir::MirTextOperationKind::Utf8 => "utf8",
            bray_ir::MirTextOperationKind::FromUtf8 => "from_utf8",
            bray_ir::MirTextOperationKind::CharacterScalarValue => "character_scalar_value",
            bray_ir::MirTextOperationKind::CharacterFromScalarValue => "character_from_scalar_value",
            bray_ir::MirTextOperationKind::CharacterUtf8Length => "character_utf8_length",
            bray_ir::MirTextOperationKind::CharacterUtf8Byte => "character_utf8_byte",
            bray_ir::MirTextOperationKind::CharacterIsAlphabetic => "character_is_alphabetic",
            bray_ir::MirTextOperationKind::CharacterIsNumeric => "character_is_numeric",
            bray_ir::MirTextOperationKind::CharacterIsWhitespace => "character_is_whitespace",
            bray_ir::MirTextOperationKind::Release => "release",
        },
    );

    for (index, operand) in text.operands().iter().enumerate() {
        parts.operand(format!("argument[{index}]"), operand, context)?;
    }

    for (index, ty) in text.operand_types().iter().copied().enumerate() {
        parts.r#type(format!("argument[{index}]"), ty, context)?;
    }

    if let Some(result) = text.result_type() {
        parts.r#type("result", result, context)?;
    }

    Ok(())
}

fn nullable_query_parts(
    query: &bray_ir::MirNullableQuery,
    parts: &mut OperationParts,
    context: &MirInspectionContext<'_>,
) -> Result<(), MirInspectionModelError> {
    parts.attribute(
        "query",
        match query.kind() {
            bray_ir::MirNullableQueryKind::IsPresent => "is_present",
            bray_ir::MirNullableQueryKind::IsAbsent => "is_absent",
        },
    );

    parts.operand("operand", query.operand(), context)?;
    parts.r#type("operand", query.operand_type(), context)?;
    parts.r#type("nullable", query.nullable_type(), context)?;

    parts.r#type("result", query.result_type(), context)
}

fn memory_operation_parts(
    memory: &bray_ir::MirMemoryOperation,
    parts: &mut OperationParts,
    context: &MirInspectionContext<'_>,
) -> Result<(), MirInspectionModelError> {
    match *memory.kind() {
        CheckedMemoryOperationKind::AtomicLoad { order, .. }
        | CheckedMemoryOperationKind::AtomicStore { order, .. }
        | CheckedMemoryOperationKind::AtomicExchange { order, .. }
        | CheckedMemoryOperationKind::AtomicFetch { order, .. }
        | CheckedMemoryOperationKind::AtomicWait { order, .. } => {
            parts.attribute("memory_order", order.as_str());
        }
        CheckedMemoryOperationKind::AtomicCompareExchange { success, failure, .. } => {
            parts.attribute("success_order", success.as_str());
            parts.attribute("failure_order", failure.as_str());
        }
        _ => {}
    }

    let (name, types) = match *memory.kind() {
        CheckedMemoryOperationKind::UninitFrom { element } => ("uninit_from", vec![("element", element)]),
        CheckedMemoryOperationKind::UninitNew { element } => ("uninit_new", vec![("element", element)]),
        CheckedMemoryOperationKind::UninitPointer { element, .. } => ("uninit_pointer", vec![("element", element)]),
        CheckedMemoryOperationKind::UninitWrite { element } => ("uninit_write", vec![("element", element)]),
        CheckedMemoryOperationKind::UninitAssumeInitialized { element } => {
            ("uninit_assume_initialized", vec![("element", element)])
        }
        CheckedMemoryOperationKind::UninitMove { element } => ("uninit_move", vec![("element", element)]),
        CheckedMemoryOperationKind::BorrowFrom { pointee, .. } => ("borrow_from", vec![("pointee", pointee)]),
        CheckedMemoryOperationKind::BorrowRangeFrom { element, .. } => {
            ("borrow_range_from", vec![("element", element)])
        }
        CheckedMemoryOperationKind::Address { pointee, .. } => ("address", vec![("pointee", pointee)]),
        CheckedMemoryOperationKind::Null { pointee } => ("null", vec![("pointee", pointee)]),
        CheckedMemoryOperationKind::IsNull { pointee } => ("is_null", vec![("pointee", pointee)]),
        CheckedMemoryOperationKind::ByteAddress { pointee } => ("byte_address", vec![("pointee", pointee)]),
        CheckedMemoryOperationKind::Offset { pointee, .. } => ("offset", vec![("pointee", pointee)]),
        CheckedMemoryOperationKind::Reinterpret { source, target } => {
            ("reinterpret", vec![("source", source), ("target", target)])
        }
        CheckedMemoryOperationKind::CallableFromPointer { callable } => {
            ("callable_from_pointer", vec![("callable", callable)])
        }
        CheckedMemoryOperationKind::PointerFromCallable { callable } => {
            ("function_address", vec![("callable", callable)])
        }
        CheckedMemoryOperationKind::Read { pointee, .. } => ("read", vec![("pointee", pointee)]),
        CheckedMemoryOperationKind::Write { pointee } => ("write", vec![("pointee", pointee)]),
        CheckedMemoryOperationKind::Copy { pointee, .. } => ("copy", vec![("pointee", pointee)]),
        CheckedMemoryOperationKind::LayoutQuery { ty, kind } => {
            let name = match kind {
                MemoryLayoutQueryKind::Size => "size_of",
                MemoryLayoutQueryKind::Alignment => "align_of",
                MemoryLayoutQueryKind::Stride => "stride_of",
                MemoryLayoutQueryKind::Layout => "layout_of",
                MemoryLayoutQueryKind::Trailing => "trailing_layout_of",
                MemoryLayoutQueryKind::LayoutStatus => "allocation_layout_status",
            };

            (name, vec![("type", ty)])
        }
        CheckedMemoryOperationKind::RawAllocate | CheckedMemoryOperationKind::Allocate => ("allocate", Vec::new()),
        CheckedMemoryOperationKind::RawDeallocate | CheckedMemoryOperationKind::Deallocate => {
            ("deallocate", Vec::new())
        }
        CheckedMemoryOperationKind::RawBufferPush { element } => ("raw_buffer_push", vec![("type", element)]),
        CheckedMemoryOperationKind::RawBufferPop { element } => ("raw_buffer_pop", vec![("type", element)]),
        CheckedMemoryOperationKind::RawBufferAllocate => ("raw_buffer_allocate", Vec::new()),
        CheckedMemoryOperationKind::RawBufferCapacity => ("raw_buffer_capacity", Vec::new()),
        CheckedMemoryOperationKind::RawBufferInitializedCount => ("raw_buffer_initialized_count", Vec::new()),
        CheckedMemoryOperationKind::RawBufferPointer => ("raw_buffer_pointer", Vec::new()),
        CheckedMemoryOperationKind::RawBufferInitializedSlice => ("raw_buffer_initialized_slice", Vec::new()),
        CheckedMemoryOperationKind::RawBufferInitializedSliceMut => ("raw_buffer_initialized_slice_mut", Vec::new()),
        CheckedMemoryOperationKind::RawBufferSparePointer { element } => {
            ("raw_buffer_spare_pointer", vec![("element", element)])
        }
        CheckedMemoryOperationKind::RawBufferSetInitializedCount => ("raw_buffer_set_initialized_count", Vec::new()),
        CheckedMemoryOperationKind::RawBufferRelease { element } => ("raw_buffer_release", vec![("element", element)]),
        CheckedMemoryOperationKind::RawBufferReplace { element } => ("raw_buffer_replace", vec![("element", element)]),
        CheckedMemoryOperationKind::RawBufferRelocate { element } => {
            ("raw_buffer_relocate", vec![("element", element)])
        }
        CheckedMemoryOperationKind::ByteBufferFill => ("byte_buffer_fill", Vec::new()),
        CheckedMemoryOperationKind::ByteBufferRead => ("byte_buffer_read", Vec::new()),
        CheckedMemoryOperationKind::SequenceLength => ("sequence_length", Vec::new()),
        CheckedMemoryOperationKind::CallbackState { state } => ("callback_state", vec![("state", state)]),
        CheckedMemoryOperationKind::VolatileRead { pointee, .. } => ("volatile_read", vec![("pointee", pointee)]),
        CheckedMemoryOperationKind::VolatileWrite { pointee, .. } => ("volatile_write", vec![("pointee", pointee)]),
        CheckedMemoryOperationKind::ExposeAddress { pointee } => ("expose_address", vec![("pointee", pointee)]),
        CheckedMemoryOperationKind::FromExposedAddress { pointee } => {
            ("from_exposed_address", vec![("pointee", pointee)])
        }
        CheckedMemoryOperationKind::CompareAddress { pointee, .. } => ("compare_address", vec![("pointee", pointee)]),
        CheckedMemoryOperationKind::Fence { compiler_only, .. } => (
            if compiler_only {
                "single_thread_fence"
            } else {
                "hardware_fence"
            },
            Vec::new(),
        ),
        CheckedMemoryOperationKind::CatastrophicAbort => ("catastrophic_abort", Vec::new()),
        CheckedMemoryOperationKind::DebuggerTrap => ("debugger_trap", Vec::new()),
        CheckedMemoryOperationKind::UnreachableTermination => ("unreachable_termination", Vec::new()),
        CheckedMemoryOperationKind::SpinLoopHint => ("spin_loop_hint", Vec::new()),
        CheckedMemoryOperationKind::TargetFeatureEnabled { .. } => ("target_feature_enabled", Vec::new()),
        CheckedMemoryOperationKind::InlineAssembly { inputs, output, labels, .. } => {
            let mut types = vec![("inputs", inputs)];

            if let Some(output) = output {
                types.push(("output", output));
            }

            if let Some(labels) = labels {
                types.push(("labels", labels));
            }

            ("inline_assembly", types)
        }
        CheckedMemoryOperationKind::AtomicInitialize { value } => ("atomic_initialize", vec![("value", value)]),
        CheckedMemoryOperationKind::AtomicLoad { value, .. } => ("atomic_load", vec![("value", value)]),
        CheckedMemoryOperationKind::AtomicStore { value, .. } => ("atomic_store", vec![("value", value)]),
        CheckedMemoryOperationKind::AtomicExchange { value, .. } => ("atomic_exchange", vec![("value", value)]),
        CheckedMemoryOperationKind::AtomicCompareExchange { value, weak: false, .. } => {
            ("atomic_compare_exchange", vec![("value", value)])
        }
        CheckedMemoryOperationKind::AtomicCompareExchange { value, weak: true, .. } => {
            ("atomic_compare_exchange_weak", vec![("value", value)])
        }
        CheckedMemoryOperationKind::AtomicFetch { value, kind, .. } => {
            let name = match kind {
                bray_bound_tree::AtomicFetchKind::Add => "atomic_fetch_add",
                bray_bound_tree::AtomicFetchKind::Subtract => "atomic_fetch_sub",
                bray_bound_tree::AtomicFetchKind::And => "atomic_fetch_and",
                bray_bound_tree::AtomicFetchKind::Or => "atomic_fetch_or",
                bray_bound_tree::AtomicFetchKind::Xor => "atomic_fetch_xor",
            };

            (name, vec![("value", value)])
        }
        CheckedMemoryOperationKind::AtomicWait { value, .. } => ("atomic_wait", vec![("value", value)]),
        CheckedMemoryOperationKind::AtomicNotify { value, all: false } => ("atomic_notify_one", vec![("value", value)]),
        CheckedMemoryOperationKind::AtomicNotify { value, all: true } => ("atomic_notify_all", vec![("value", value)]),
    };

    parts.attribute("memory_operation", name);

    for (role, ty) in types {
        parts.r#type(role, ty, context)?;
    }

    for (index, operand) in memory.operands().iter().enumerate() {
        parts.operand(format!("operand[{index}]"), operand, context)?;
    }

    Ok(())
}

fn pattern_projection_parts(projection: PatternProjection, parts: &mut OperationParts, symbols: &SymbolGraph) {
    match projection {
        PatternProjection::ProductField(field) => {
            parts.attribute("projection", "product_field");
            parts.symbol("projected_field", field.into(), symbols);
        }
        PatternProjection::TupleElement(ordinal) => {
            parts.attribute("projection", "tuple_element");
            parts.attribute("projection_ordinal", ordinal.raw());
        }
        PatternProjection::ActiveUnionPayloadField { variant, field } => {
            parts.attribute("projection", "active_union_payload_field");
            parts.symbol("active_variant", variant.into(), symbols);
            parts.symbol("projected_field", field.into(), symbols);
        }
        PatternProjection::ElementFromStart(ordinal) => {
            parts.attribute("projection", "element_from_start");
            parts.attribute("projection_ordinal", ordinal.raw());
        }
        PatternProjection::ElementFromEnd(ordinal) => {
            parts.attribute("projection", "element_from_end");
            parts.attribute("projection_ordinal", ordinal.raw());
        }
        PatternProjection::NullableValue => parts.attribute("projection", "nullable_value"),
        PatternProjection::OwnedTarget => parts.attribute("projection", "owned_target"),
    }
}
