use inkwell::builder::{Builder, BuilderError};
use inkwell::context::Context;
use inkwell::values::{IntValue, PointerValue};

/// Returns the address `offset` bytes after `pointer`.
///
/// The result still belongs to the object that `pointer` addresses, so LLVM can tell which memory an access uses. An
/// address computed with integers loses that information.
#[expect(unsafe_code, reason = "Inkwell 0.11.0 marks every dynamic address computation as unsafe")]
pub(crate) fn build_offset_pointer<'context>(
    context: &'context Context,
    builder: &Builder<'context>,
    pointer: PointerValue<'context>,
    offset: IntValue<'context>,
    name: &str,
) -> Result<PointerValue<'context>, BuilderError> {
    // SAFETY: LLVM can only reject indexes that do not fit the element type. The element type is a
    // byte, which accepts exactly one index of any integer value. Without `inbounds`, no offset is undefined.
    unsafe { builder.build_gep(context.i8_type(), pointer, &[offset], name) }
}
