use std::collections::BTreeMap;
use std::num::NonZeroU16;

use bray_codegen::{
    CodegenAbiPiece, CodegenAbiScalar, CodegenAggregateCoercion, CodegenIndirectParameterKind, CodegenIntegerExtension,
    CodegenTarget, CodegenTypeKind, CodegenTypeMapping, CodegenValueAttribute,
};
use bray_symbols::{CallableAbi, TypeId};
use bray_target::{NativeTarget, ObjectFormat, TargetLayoutContract};

use super::super::support::pointer_layout;
use super::{arm64, sysv};
use crate::compilation::CodegenPreparationError;

/// How a value travels in registers.
#[derive(Default)]
pub(super) struct DirectValue {
    pub(super) coercion: Option<CodegenAggregateCoercion>,
    pub(super) extension: Option<CodegenIntegerExtension>,
    /// Applies to a parameter in selected registers only.
    pub(super) attribute: Option<CodegenValueAttribute>,
}

impl DirectValue {
    fn coerced(coercion: CodegenAggregateCoercion) -> Self {
        Self { coercion: Some(coercion), ..Self::default() }
    }
}

/// Where a value occurs in a signature.
#[derive(Clone, Copy)]
pub(super) enum AbiPosition {
    Parameter {
        /// Whether the function accepts further arguments.
        variadic: bool,
    },
    Result,
}

/// Selects how a nonempty value is passed or returned, or returns nothing when it is passed through a pointer.
pub(super) fn direct_value(
    ty: TypeId,
    abi: CallableAbi,
    position: AbiPosition,
    target: &CodegenTarget,
    mappings: &BTreeMap<TypeId, CodegenTypeMapping>,
) -> Result<Option<DirectValue>, CodegenPreparationError> {
    let storage = transparent_storage(ty, mappings);
    let kind = mappings[&storage].kind();

    if !is_aggregate(kind) {
        let width = integer_width(kind);

        if windows_x64_abi(abi, target) && width == Some(NonZeroU16::new(128).expect("nonzero width")) {
            // MSVC has no such type. Clang and Rust pass a pointer and return a vector register.
            return Ok(match position {
                AbiPosition::Parameter { .. } => None,
                AbiPosition::Result => Some(DirectValue::coerced(one_piece(CodegenAbiScalar::IntegerVector128))),
            });
        }

        // LLVM extends an integer, or clears its unused bits, only when no structure surrounds it.
        let coercion = width
            .filter(|_| storage != ty)
            .map(|width| one_piece(CodegenAbiScalar::Integer(width)));

        return Ok(Some(DirectValue {
            coercion,
            extension: integer_extension(kind, abi, target),
            attribute: None,
        }));
    }

    if sysv::applies(abi, target) {
        return Ok(sysv::coercion(storage, mappings)?.map(DirectValue::coerced));
    }

    if arm64::applies(abi, target) {
        let variadic = matches!(position, AbiPosition::Parameter { variadic: true });
        let registers = arm64::coercion(storage, variadic, target, mappings)?;

        return Ok(registers.map(|(coercion, attribute)| DirectValue { attribute, ..DirectValue::coerced(coercion) }));
    }

    let size = mappings[&storage].layout().expect("ABI values have sized layouts").size();

    if windows_x64_abi(abi, target) {
        // Win64 packs the entire aggregate into one integer register, even when its fields are floats.
        return Ok(matches!(size, 1 | 2 | 4 | 8).then(|| {
            let bits = u16::try_from(size * 8).expect("Win64 aggregate width fits u16");

            DirectValue::coerced(one_piece(CodegenAbiScalar::Integer(
                NonZeroU16::new(bits).expect("nonempty aggregate"),
            )))
        }));
    }

    Ok((size <= pointer_layout(target).size().saturating_mul(2)).then(DirectValue::default))
}

/// Returns the type whose ABI a value has. A transparent product has the ABI of its field.
pub(super) fn transparent_storage(mut ty: TypeId, mappings: &BTreeMap<TypeId, CodegenTypeMapping>) -> TypeId {
    loop {
        let mapping = &mappings[&ty];

        match mapping.kind() {
            CodegenTypeKind::Aggregate(fields)
                if mapping
                    .layout()
                    .is_some_and(|layout| layout.contract() == TargetLayoutContract::Transparent) =>
            {
                let [field] = fields.as_ref() else {
                    panic!("a transparent product has one storage field, got {mapping:?}");
                };

                ty = field.ty();
            }
            _ => return ty,
        }
    }
}

pub(super) fn is_aggregate(kind: &CodegenTypeKind) -> bool {
    matches!(
        kind,
        CodegenTypeKind::Aggregate(_)
            | CodegenTypeKind::Nullable { .. }
            | CodegenTypeKind::Array { .. }
            | CodegenTypeKind::Union { .. }
    )
}

pub(super) fn indirect_parameter_kind(abi: CallableAbi, target: &CodegenTarget) -> CodegenIndirectParameterKind {
    if arm64::applies(abi, target) || windows_x64_abi(abi, target) {
        return CodegenIndirectParameterKind::Reference;
    }

    CodegenIndirectParameterKind::ByValue
}

fn integer_width(kind: &CodegenTypeKind) -> Option<NonZeroU16> {
    match kind {
        CodegenTypeKind::Boolean => Some(NonZeroU16::MIN),
        CodegenTypeKind::SignedInteger(width) | CodegenTypeKind::UnsignedInteger(width) => Some(*width),
        _ => None,
    }
}

/// Returns the extension of an integer below 32 bits where C code relies on it.
fn integer_extension(
    kind: &CodegenTypeKind,
    abi: CallableAbi,
    target: &CodegenTarget,
) -> Option<CodegenIntegerExtension> {
    let extends_integers = sysv::applies(abi, target)
        || arm64::applies(abi, target) && target.machine().object_format() == ObjectFormat::MachO;

    match kind {
        CodegenTypeKind::Boolean if extends_integers || windows_x64_abi(abi, target) => {
            Some(CodegenIntegerExtension::Zero)
        }
        CodegenTypeKind::SignedInteger(width) if extends_integers && width.get() < 32 => {
            Some(CodegenIntegerExtension::Sign)
        }
        CodegenTypeKind::UnsignedInteger(width) if extends_integers && width.get() < 32 => {
            Some(CodegenIntegerExtension::Zero)
        }
        _ => None,
    }
}

fn one_piece(scalar: CodegenAbiScalar) -> CodegenAggregateCoercion {
    CodegenAggregateCoercion::new([CodegenAbiPiece { offset_bytes: 0, scalar }])
}

fn windows_x64_abi(abi: CallableAbi, target: &CodegenTarget) -> bool {
    abi != CallableAbi::Bray
        && matches!(
            NativeTarget::for_identity(target.profile().identity()),
            Some(NativeTarget::X86_64WindowsMsvc)
        )
}
