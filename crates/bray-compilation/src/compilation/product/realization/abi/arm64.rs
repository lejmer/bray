use std::collections::BTreeMap;
use std::num::{NonZeroU8, NonZeroU16};

use bray_codegen::{
    CodegenAbiPiece, CodegenAbiScalar, CodegenAggregateCoercion, CodegenFieldLayout, CodegenTarget, CodegenTypeKind,
    CodegenTypeMapping, CodegenValueAttribute,
};
use bray_symbols::{CallableAbi, TypeId};
use bray_target::{ObjectFormat, TargetArchitecture};

use crate::compilation::CodegenPreparationError;

/// The widths of the floats that can use one vector register each.
const FLOAT_WIDTHS: [u16; 4] = [16, 32, 64, 128];

pub(super) fn applies(abi: CallableAbi, target: &CodegenTarget) -> bool {
    abi != CallableAbi::Bray && target.machine().architecture() == TargetArchitecture::Aarch64
}

/// Selects the registers of an aggregate, or returns nothing when a pointer to the aggregate is passed.
///
/// The aggregate uses one or two integer registers, except that equal floats use one vector register each. The attribute
/// applies to a parameter that is passed on the stack.
pub(super) fn coercion(
    ty: TypeId,
    variadic: bool,
    target: &CodegenTarget,
    mappings: &BTreeMap<TypeId, CodegenTypeMapping>,
) -> Result<Option<(CodegenAggregateCoercion, Option<CodegenValueAttribute>)>, CodegenPreparationError> {
    let size = mappings[&ty].layout().expect("ABI values have sized layouts").size();
    let alignment = argument_alignment(ty, target, mappings);

    let (scalar, attribute) = match homogeneous_floats(ty, variadic, target, mappings)? {
        Some((bits, count)) => {
            // Only the Linux ABI aligns floats on the stack more strictly than one of them.
            let aligned = target.machine().object_format() == ObjectFormat::Elf && alignment >= 16;

            (
                CodegenAbiScalar::ConsecutiveFloats { bits, count },
                aligned.then_some(CodegenValueAttribute::StackAlignment16),
            )
        }
        None if size > 16 => return Ok(None),
        None if size <= 8 => (CodegenAbiScalar::Integer(NonZeroU16::new(64).expect("nonzero width")), None),
        None if alignment < 16 => (CodegenAbiScalar::ConsecutiveIntegers, None),
        None => (CodegenAbiScalar::Integer(NonZeroU16::new(128).expect("nonzero width")), None),
    };

    let coercion = CodegenAggregateCoercion::new([CodegenAbiPiece { offset_bytes: 0, scalar }]);

    Ok(Some((coercion, attribute)))
}

/// Returns the alignment that decides how an aggregate is placed.
///
/// The Linux ABI ignores an alignment that the aggregate itself raises above the alignment of its fields.
fn argument_alignment(ty: TypeId, target: &CodegenTarget, mappings: &BTreeMap<TypeId, CodegenTypeMapping>) -> u64 {
    let alignment = |ty: TypeId| {
        let layout = mappings[&ty].layout().expect("ABI values have sized layouts");

        layout.alignment().get()
    };

    if target.machine().object_format() != ObjectFormat::Elf {
        return alignment(ty);
    }

    match mappings[&ty].kind() {
        CodegenTypeKind::Aggregate(fields) => fields.iter().map(|field| alignment(field.ty())).max(),
        CodegenTypeKind::Union { variants, .. } => {
            let fields = variants.iter().flat_map(|variant| variant.fields());

            fields.map(|field| alignment(field.ty())).max()
        }
        _ => None,
    }
    .unwrap_or_else(|| alignment(ty))
}

/// Returns the width and number of the floats when an aggregate consists of one to four equal floats.
///
/// Variadic functions on Windows pass such an aggregate like any other.
fn homogeneous_floats(
    ty: TypeId,
    variadic: bool,
    target: &CodegenTarget,
    mappings: &BTreeMap<TypeId, CodegenTypeMapping>,
) -> Result<Option<(NonZeroU16, NonZeroU8)>, CodegenPreparationError> {
    if variadic && target.machine().object_format() == ObjectFormat::Coff {
        return Ok(None);
    }

    let mut floats = Floats { width: None, opaque: None };

    let Some(count) = floats.count(ty, mappings) else {
        return Ok(None);
    };

    let bits = mappings[&ty].layout().expect("ABI values have sized layouts").size() * 8;

    if let Some(opaque) = floats.opaque {
        let may_hold_floats = |width: u16| bits.is_multiple_of(width.into()) && bits / u64::from(width) <= 4;

        let ambiguous = match floats.width {
            Some(width) => may_hold_floats(width.get()),
            None => FLOAT_WIDTHS.into_iter().any(may_hold_floats),
        };

        // Size and alignment alone cannot distinguish integers from floats.
        return if ambiguous {
            Err(CodegenPreparationError::UnsupportedType(opaque))
        } else {
            Ok(None)
        };
    }

    let Some(width) = floats.width else {
        return Ok(None);
    };

    // Padding makes an aggregate ineligible.
    if count > 4 || bits != count * u64::from(width.get()) {
        return Ok(None);
    }

    let count = u8::try_from(count).ok().and_then(NonZeroU8::new);

    Ok(count.map(|count| (width, count)))
}

/// What the parts of an aggregate have shown so far.
struct Floats {
    width: Option<NonZeroU16>,
    /// A part with storage that has no described fields.
    opaque: Option<TypeId>,
}

impl Floats {
    /// Counts the floats of a type, or returns nothing when it holds anything else.
    fn count(&mut self, ty: TypeId, mappings: &BTreeMap<TypeId, CodegenTypeMapping>) -> Option<u64> {
        let mapping = &mappings[&ty];

        match mapping.kind() {
            CodegenTypeKind::Float(bits) => (*self.width.get_or_insert(*bits) == *bits).then_some(1),
            CodegenTypeKind::Aggregate(fields) => {
                if fields.is_empty() && mapping.layout().expect("ABI fields have sized layouts").size() != 0 {
                    self.opaque = Some(ty);
                }

                self.count_fields(fields, mappings)
            }
            CodegenTypeKind::Union { tag: None, variants } => variants.iter().try_fold(0, |count, variant| {
                Some(count.max(self.count_fields(variant.fields(), mappings)?))
            }),
            // An array without elements also makes an aggregate ineligible.
            CodegenTypeKind::Array { element, length } if *length > 0 => {
                self.count(*element, mappings)?.checked_mul(*length)
            }
            _ => None,
        }
    }

    fn count_fields(
        &mut self,
        fields: &[CodegenFieldLayout],
        mappings: &BTreeMap<TypeId, CodegenTypeMapping>,
    ) -> Option<u64> {
        fields
            .iter()
            .try_fold(0_u64, |count, field| count.checked_add(self.count(field.ty(), mappings)?))
    }
}
