use bray_runtime_interface::NATIVE_PANIC_REPORT_FIELDS;
use bray_source::{SourceVersion, TextSpan};
use inkwell::context::Context;
use inkwell::types::StructType;
use inkwell::values::StructValue;

use super::core::panic_field_type;

fn source_anchor_type(context: &Context) -> StructType<'_> {
    context.struct_type(
        &std::array::from_fn::<_, 9, _>(|index| panic_field_type(context, NATIVE_PANIC_REPORT_FIELDS[index])),
        false,
    )
}

fn source_anchor_value(context: &Context, source: bray_runtime_abi::NativeSourceAnchor) -> StructValue<'_> {
    let namespace = source.namespace();

    let [word0, word1, word2, word3] = [0, 8, 16, 24].map(|offset| {
        let bytes = namespace[offset..offset + 8]
            .try_into()
            .expect("source namespace has four words");

        context.i64_type().const_int(u64::from_le_bytes(bytes), false).into()
    });

    source_anchor_type(context).const_named_struct(&[
        context.i32_type().const_int(u64::from(source.is_available()), false).into(),
        context.i32_type().const_int(u64::from(source.source()), false).into(),
        context.i32_type().const_int(u64::from(source.start()), false).into(),
        context.i32_type().const_int(u64::from(source.end()), false).into(),
        context.i64_type().const_int(source.version(), false).into(),
        word0,
        word1,
        word2,
        word3,
    ])
}

pub(crate) fn mir_source_anchor_value<'context>(
    context: &'context inkwell::context::Context,
    source: Option<([u8; 32], TextSpan, SourceVersion)>,
) -> StructValue<'context> {
    let source = source.map_or_else(
        bray_runtime_abi::NativeSourceAnchor::unavailable,
        |(namespace, span, version)| {
            bray_runtime_abi::NativeSourceAnchor::new(
                namespace,
                span.source_id().raw(),
                span.start().bytes(),
                span.end().bytes(),
                version.raw(),
            )
        },
    );

    source_anchor_value(context, source)
}
