use std::num::TryFromIntError;

use bray_codegen::CodegenFailure;
use inkwell::AddressSpace;

pub(crate) fn resource_limit<T, U>(
    value: U,
    resource: bray_diagnostics::DiagnosticCodegenResource,
) -> Result<T, CodegenFailure>
where
    T: TryFrom<U, Error = TryFromIntError>,
    U: Copy + TryInto<u128>,
{
    T::try_from(value).map_err(|_: TryFromIntError| CodegenFailure::resource_limit(resource, value))
}

/// Converts a target address-space number. Inkwell reports only that the number exceeds LLVM's 24-bit limit.
pub(crate) fn address_space(number: u32) -> Result<AddressSpace, CodegenFailure> {
    AddressSpace::try_from(number).map_err(|_: ()| {
        CodegenFailure::unsupported_target_value(bray_diagnostics::DiagnosticTargetConstraint::AddressSpace, number)
    })
}

pub(crate) fn target_value<T, U>(
    value: U,
    constraint: bray_diagnostics::DiagnosticTargetConstraint,
) -> Result<T, CodegenFailure>
where
    T: TryFrom<U, Error = TryFromIntError>,
    U: Copy + TryInto<u128>,
{
    T::try_from(value).map_err(|_: TryFromIntError| CodegenFailure::unsupported_target_value(constraint, value))
}
