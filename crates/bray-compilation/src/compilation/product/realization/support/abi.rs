use std::collections::BTreeMap;
use std::num::{NonZeroU8, NonZeroU16};

use bray_codegen::{
    CodegenAbiPiece, CodegenAbiScalar, CodegenAggregateCoercion, CodegenFieldLayout, CodegenIndirectParameterKind,
    CodegenTarget, CodegenTypeKind, CodegenTypeMapping,
};
use bray_symbols::{CallableAbi, TypeId};
use bray_target::{ObjectFormat, TargetArchitecture, TargetValueLayout};

use super::layout::pointer_layout;

pub(in crate::compilation::product::realization) fn is_aggregate(kind: &CodegenTypeKind) -> bool {
    matches!(
        kind,
        CodegenTypeKind::Aggregate(_)
            | CodegenTypeKind::Nullable { .. }
            | CodegenTypeKind::Array { .. }
            | CodegenTypeKind::Union { .. }
    )
}

fn windows_x64_abi(abi: CallableAbi, target: &CodegenTarget) -> bool {
    abi != CallableAbi::Bray
        && matches!(
            bray_target::NativeTarget::for_profile(target.profile()),
            Some(bray_target::NativeTarget::X86_64WindowsMsvc)
        )
}

/// Selects the registers of an aggregate that `indirect_abi_value` passes directly.
///
/// Win64 packs the entire aggregate into one integer register, even when its fields are floats or narrower integers. The
/// 64-bit Arm ABIs do the same with one or two registers, except that equal floats use one vector register each.
pub(in crate::compilation::product::realization) fn direct_abi_coercion(
    abi: CallableAbi,
    variadic: bool,
    kind: &CodegenTypeKind,
    layout: TargetValueLayout,
    target: &CodegenTarget,
    mappings: &BTreeMap<TypeId, CodegenTypeMapping>,
) -> Option<CodegenAggregateCoercion> {
    if !is_aggregate(kind) {
        return None;
    }

    let scalar = if windows_x64_abi(abi, target) {
        assert!(
            matches!(layout.size(), 1 | 2 | 4 | 8),
            "direct Win64 aggregate fits one register"
        );

        let bits = u16::try_from(layout.size() * 8).expect("Win64 aggregate width fits u16");

        CodegenAbiScalar::Integer(NonZeroU16::new(bits).expect("nonempty aggregate"))
    } else if arm64_abi(abi, target) {
        match homogeneous_floats(variadic, kind, layout, target, mappings) {
            Some((bits, count)) => CodegenAbiScalar::ConsecutiveFloats { bits, count },
            None if layout.size() <= 8 => CodegenAbiScalar::Integer(NonZeroU16::new(64).expect("nonzero width")),
            None if arm64_argument_alignment(kind, layout, target, mappings) < 16 => {
                CodegenAbiScalar::ConsecutiveIntegers
            }
            None => CodegenAbiScalar::Integer(NonZeroU16::new(128).expect("nonzero width")),
        }
    } else {
        return None;
    };

    Some(CodegenAggregateCoercion::new([CodegenAbiPiece { offset_bytes: 0, scalar }]))
}

pub(in crate::compilation::product::realization) fn indirect_abi_value(
    abi: CallableAbi,
    variadic: bool,
    kind: &CodegenTypeKind,
    layout: TargetValueLayout,
    target: &CodegenTarget,
    mappings: &BTreeMap<TypeId, CodegenTypeMapping>,
) -> bool {
    if !is_aggregate(kind) {
        return false;
    }

    if windows_x64_abi(abi, target) {
        return !matches!(layout.size(), 1 | 2 | 4 | 8);
    }

    if arm64_abi(abi, target) && homogeneous_floats(variadic, kind, layout, target, mappings).is_some() {
        return false;
    }

    layout.size() > pointer_layout(target).size().saturating_mul(2)
}

pub(in crate::compilation::product::realization) fn indirect_parameter_kind(
    abi: CallableAbi,
    target: &CodegenTarget,
) -> CodegenIndirectParameterKind {
    if arm64_abi(abi, target) || windows_x64_abi(abi, target) {
        return CodegenIndirectParameterKind::Reference;
    }

    CodegenIndirectParameterKind::ByValue
}

fn arm64_abi(abi: CallableAbi, target: &CodegenTarget) -> bool {
    abi != CallableAbi::Bray && target.machine().architecture() == TargetArchitecture::Aarch64
}

/// Returns the alignment that selects between a register pair and one 128-bit value.
///
/// The Linux ABI ignores an alignment that the aggregate itself raises above the alignment of its fields.
fn arm64_argument_alignment(
    kind: &CodegenTypeKind,
    layout: TargetValueLayout,
    target: &CodegenTarget,
    mappings: &BTreeMap<TypeId, CodegenTypeMapping>,
) -> u64 {
    if target.machine().object_format() != ObjectFormat::Elf {
        return layout.alignment().get();
    }

    let alignment = |field: &CodegenFieldLayout| {
        let layout = mappings[&field.ty()].layout().expect("ABI fields have sized layouts");

        layout.alignment().get()
    };

    match kind {
        CodegenTypeKind::Aggregate(fields) => fields.iter().map(alignment).max(),
        CodegenTypeKind::Union { variants, .. } => {
            variants.iter().flat_map(|variant| variant.fields()).map(alignment).max()
        }
        _ => None,
    }
    .unwrap_or_else(|| layout.alignment().get())
}

/// Returns the width and number of the floats when an aggregate consists of one to four equal floats.
///
/// Variadic functions on Windows pass such an aggregate like any other.
fn homogeneous_floats(
    variadic: bool,
    kind: &CodegenTypeKind,
    layout: TargetValueLayout,
    target: &CodegenTarget,
    mappings: &BTreeMap<TypeId, CodegenTypeMapping>,
) -> Option<(NonZeroU16, NonZeroU8)> {
    if variadic && target.machine().object_format() == ObjectFormat::Coff {
        return None;
    }

    let mut width = None;
    let count = count_floats(kind, mappings, &mut width)?;
    let width = width?;

    // Padding makes an aggregate ineligible.
    if count > 4 || layout.size() != count * u64::from(width.get()) / 8 {
        return None;
    }

    Some((width, NonZeroU8::new(u8::try_from(count).ok()?)?))
}

fn count_floats(
    kind: &CodegenTypeKind,
    mappings: &BTreeMap<TypeId, CodegenTypeMapping>,
    width: &mut Option<NonZeroU16>,
) -> Option<u64> {
    let mut count_fields = |fields: &[CodegenFieldLayout]| {
        fields.iter().try_fold(0_u64, |count, field| {
            count.checked_add(count_floats(mappings.get(&field.ty())?.kind(), mappings, width)?)
        })
    };

    match kind {
        CodegenTypeKind::Float(bits) => (*width.get_or_insert(*bits) == *bits).then_some(1),
        CodegenTypeKind::Aggregate(fields) => count_fields(fields),
        CodegenTypeKind::Union { tag: None, variants } => variants
            .iter()
            .try_fold(0, |count, variant| Some(count.max(count_fields(variant.fields())?))),
        CodegenTypeKind::Array { element, length } => {
            count_floats(mappings.get(element)?.kind(), mappings, width)?.checked_mul(*length)
        }
        _ => None,
    }
}
