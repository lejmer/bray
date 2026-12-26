use bray_bound_tree::{ConversionTarget, PatternOperation};
use bray_ir::{
    MirAggregateKind, MirBinaryOperator, MirBlockKind, MirCleanupPhase, MirImmediateValue, MirRuntimeReference,
    MirStorageKind, MirStoreKind, MirUnaryOperator, MirUnitKind,
};
use bray_symbols::{BorrowKind, CallableAbi, SemanticValueStore};
use std::fmt::Write;

pub(super) fn constant_text(value: bray_symbols::ConstantValueId, semantic_values: &SemanticValueStore) -> String {
    use bray_symbols::ConstantValueKind;

    let value = semantic_values.constant_value_data(value);

    match value.kind() {
        ConstantValueKind::Error => String::from("<error>"),
        ConstantValueKind::Boolean(value) => value.to_string(),
        ConstantValueKind::Character(value) => format!("'{}'", value.escape_default()),
        ConstantValueKind::Integer(value) => integer_text(value),
        ConstantValueKind::Real(value) => real_bits_text(*value),
        ConstantValueKind::Complex { real, imaginary } => {
            format!("{}+{}i", real_bits_text(*real), real_bits_text(*imaginary))
        }
        ConstantValueKind::String(value) => format!("\"{}\"", value.escape_debug()),
        ConstantValueKind::Unit => String::from("()"),
        ConstantValueKind::StaticAddress(_) => String::from("<static-address>"),
        ConstantValueKind::NullPointer => String::from("null"),
        ConstantValueKind::Borrowed(_) => String::from("<constant-observation>"),
        ConstantValueKind::Place { .. } => String::from("<constant-place>"),
        ConstantValueKind::Callable(_) => String::from("<callable>"),
        ConstantValueKind::NullableAbsent => String::from("none"),
        ConstantValueKind::NullablePresent(_) => String::from("some(<constant>)"),
        ConstantValueKind::Tuple(values) => format!("<tuple:{}>", values.len()),
        ConstantValueKind::Array(values) => format!("<array:{}>", values.len()),
        ConstantValueKind::Product(fields) => format!("<product:{}>", fields.len()),
        ConstantValueKind::Union { fields, .. } => format!("<union:{}>", fields.len()),
    }
}

fn integer_text(value: &bray_symbols::IntegerConstant) -> String {
    use bray_symbols::IntegerSign;

    if let Some(value) = value.to_u64() {
        return value.to_string();
    }

    let mut text = match value.sign() {
        IntegerSign::Negative => String::from("-0x"),
        IntegerSign::NonNegative => String::from("0x"),
    };

    push_hex_bytes(&mut text, value.magnitude().iter().copied());

    text
}

fn real_bits_text(value: bray_symbols::RealConstantBits) -> String {
    match value {
        bray_symbols::RealConstantBits::Binary16(bits) => format!("f16:0x{bits:04x}"),
        bray_symbols::RealConstantBits::Binary32(bits) => format!("f32:0x{bits:08x}"),
        bray_symbols::RealConstantBits::Binary64(bits) => format!("f64:0x{bits:016x}"),
        bray_symbols::RealConstantBits::Binary128(bits) => {
            let mut text = String::from("f128:0x");

            push_hex_bytes(&mut text, bits);

            text
        }
    }
}

pub(super) const fn callable_abi(abi: CallableAbi) -> &'static str {
    match abi {
        CallableAbi::Bray => "bray",
        CallableAbi::C => "c",
        CallableAbi::System => "system",
    }
}

pub(super) fn mir_unit_kind(kind: &MirUnitKind) -> &'static str {
    match kind {
        MirUnitKind::Synchronous => "synchronous",
        MirUnitKind::ProtectedAsyncFrame(_) => "protected_async_frame",
        MirUnitKind::ExecutableHost(_) => "executable_host",
    }
}

pub(super) const fn generated_lifecycle_role(role: bray_ir::MirGeneratedLifecycleRole) -> &'static str {
    match role {
        bray_ir::MirGeneratedLifecycleRole::StaticFinalize => "static_finalize",
        bray_ir::MirGeneratedLifecycleRole::Destroy => "destroy",
        bray_ir::MirGeneratedLifecycleRole::ReleaseBuffer => "release_buffer",
        bray_ir::MirGeneratedLifecycleRole::ReleaseOwnedStorage => "release_owned_storage",
        bray_ir::MirGeneratedLifecycleRole::Cleanup(MirCleanupPhase::TaskCancellation) => "cleanup_task_cancellation",
        bray_ir::MirGeneratedLifecycleRole::Cleanup(MirCleanupPhase::LifecycleResolution) => {
            "cleanup_lifecycle_resolution"
        }
    }
}

pub(super) fn storage_kind(kind: &MirStorageKind) -> &'static str {
    match kind {
        MirStorageKind::Parameter(_) => "parameter",
        MirStorageKind::BorrowedParameter(_) => "borrowed_parameter",
        MirStorageKind::Local => "local",
        MirStorageKind::Temporary => "temporary",
        MirStorageKind::FrameCompletion => "frame_completion",
        MirStorageKind::Return => "return",
        MirStorageKind::InactiveFrame => "inactive_frame",
        MirStorageKind::CurrentFrame => "current_frame",
        MirStorageKind::CurrentTask => "current_task",
        MirStorageKind::ChildTask => "child_task",
        MirStorageKind::Static(_) => "static",
        MirStorageKind::NativeStatic(_) => "native_static",
    }
}

pub(super) fn block_kind(kind: MirBlockKind) -> &'static str {
    match kind {
        MirBlockKind::Ordinary => "ordinary",
        MirBlockKind::CleanupBroadcast => "cleanup_broadcast",
        MirBlockKind::LifecycleResolution => "lifecycle_resolution",
    }
}

pub(super) fn cleanup_phase(phase: MirCleanupPhase) -> &'static str {
    match phase {
        MirCleanupPhase::TaskCancellation => "task_cancellation",
        MirCleanupPhase::LifecycleResolution => "lifecycle_resolution",
    }
}

pub(super) fn store_kind(kind: MirStoreKind) -> &'static str {
    match kind {
        MirStoreKind::Initialize => "initialize",
        MirStoreKind::Assign => "assign",
    }
}

pub(super) fn borrow_kind(kind: BorrowKind) -> &'static str {
    match kind {
        BorrowKind::Shared => "shared",
        BorrowKind::Mutable => "mutable",
    }
}

pub(super) fn unary_operator(operator: MirUnaryOperator) -> &'static str {
    match operator {
        MirUnaryOperator::Negate => "negate",
        MirUnaryOperator::Not => "not",
        MirUnaryOperator::BitwiseNot => "bitwise_not",
        MirUnaryOperator::CountOnes => "count_ones",
        MirUnaryOperator::CountLeadingZeros => "count_leading_zeros",
        MirUnaryOperator::CountTrailingZeros => "count_trailing_zeros",
        MirUnaryOperator::ReverseBytes => "reverse_bytes",
    }
}

pub(super) fn binary_operator(operator: MirBinaryOperator) -> &'static str {
    match operator {
        MirBinaryOperator::Add => "add",
        MirBinaryOperator::Subtract => "subtract",
        MirBinaryOperator::Multiply => "multiply",
        MirBinaryOperator::Divide => "divide",
        MirBinaryOperator::Remainder => "remainder",
        MirBinaryOperator::Equal => "equal",
        MirBinaryOperator::NotEqual => "not_equal",
        MirBinaryOperator::LessThan => "less_than",
        MirBinaryOperator::LessThanOrEqual => "less_than_or_equal",
        MirBinaryOperator::GreaterThan => "greater_than",
        MirBinaryOperator::GreaterThanOrEqual => "greater_than_or_equal",
        MirBinaryOperator::BitwiseAnd => "bitwise_and",
        MirBinaryOperator::BitwiseOr => "bitwise_or",
        MirBinaryOperator::BitwiseXor => "bitwise_xor",
        MirBinaryOperator::ShiftLeft => "shift_left",
        MirBinaryOperator::ShiftRight => "shift_right",
        MirBinaryOperator::RotateLeft => "rotate_left",
        MirBinaryOperator::RotateRight => "rotate_right",
        MirBinaryOperator::Exponentiate => "exponentiate",
        MirBinaryOperator::ComplexMultiply => "complex_multiply",
        MirBinaryOperator::ComplexDivide => "complex_divide",
        MirBinaryOperator::ComplexExponentiate => "complex_exponentiate",
        MirBinaryOperator::RealExponentiate => "real_exponentiate",
        MirBinaryOperator::AddOverflows => "add_overflows",
        MirBinaryOperator::SubtractOverflows => "subtract_overflows",
        MirBinaryOperator::MultiplyOverflows => "multiply_overflows",
    }
}

pub(super) fn aggregate_kind(kind: MirAggregateKind) -> &'static str {
    match kind {
        MirAggregateKind::Tuple => "tuple",
        MirAggregateKind::Array => "array",
        MirAggregateKind::RepeatedArray => "repeated_array",
        MirAggregateKind::NullablePresent => "nullable_present",
        MirAggregateKind::Range => "range",
    }
}

pub(super) fn conversion_kind(target: &ConversionTarget) -> &'static str {
    match target {
        ConversionTarget::Identity => "identity",
        ConversionTarget::CallableContract => "callable_contract",
        ConversionTarget::NullablePresent => "nullable_present",
        ConversionTarget::BuiltInScalar => "built_in_scalar",
        ConversionTarget::CVariadicPromotion => "c_variadic_promotion",
        ConversionTarget::Composite(_) => "composite",
        ConversionTarget::Trait { .. } => "trait",
        ConversionTarget::TraitConstraint { .. } => "trait_constraint",
    }
}

pub(super) fn pattern_operation(operation: PatternOperation) -> &'static str {
    match operation {
        PatternOperation::Observe => "observe",
        PatternOperation::SharedBorrow => "shared_borrow",
        PatternOperation::MutableBorrow => "mutable_borrow",
        PatternOperation::Consume => "consume",
        PatternOperation::Copy => "copy",
        PatternOperation::Recovered => "recovered",
    }
}

pub(super) fn immediate_text(value: MirImmediateValue) -> &'static str {
    match value {
        MirImmediateValue::Boolean(true) => "true",
        MirImmediateValue::Boolean(false) => "false",
        MirImmediateValue::Unit => "()",
        MirImmediateValue::NullableAbsent => "none",
        MirImmediateValue::EmptyPanicReport => "empty_report",
    }
}

pub(super) fn format_abi(major: u16, minor: u16) -> String {
    format!("{major}.{minor}")
}

pub(super) fn runtime_abi_text(reference: MirRuntimeReference) -> String {
    let version = reference.abi_version();

    format_abi(version.major(), version.minor())
}

pub(super) fn digest_text(digest: [u8; 32]) -> String {
    let mut text = String::with_capacity(64);

    push_hex_bytes(&mut text, digest);

    text
}

fn push_hex_bytes(text: &mut String, bytes: impl IntoIterator<Item = u8>) {
    for byte in bytes {
        let _ = write!(text, "{byte:02x}");
    }
}

pub(super) fn compact_id(index: usize) -> u32 {
    u32::try_from(index).unwrap_or(u32::MAX)
}
