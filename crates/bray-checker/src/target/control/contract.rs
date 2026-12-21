use bray_bound_tree::{InlineAssemblyConstraint, InlineAssemblyConstraintError, InlineAssemblyOperandKind};
use bray_compiler_known::{IntegerRepresentation, RepresentationRole};
use bray_target::{InlineAssemblyOptions, TargetControlSupport};

/// Why one constraint is not usable on the selected target.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum ConstraintRejection {
    /// The constraint does not parse.
    Structure(InlineAssemblyConstraintError),
    /// The target has no register class of this name. The range locates the class in the constraint.
    RegisterClass {
        class: (usize, usize),
    },
    /// The target has no physical register of this name. The range locates the register in the constraint.
    PhysicalRegister {
        register: (usize, usize),
    },
}

/// Why one clobber is not usable for the selected target and options.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum ClobberRejection {
    /// Pure assembly names the `memory` clobber.
    PureMemory,
    /// An `abi:` clobber names no ABI.
    EmptyAbi,
    /// An `abi:` clobber names an ABI that the target does not define.
    Abi,
    /// The clobber names neither a portable clobber nor a target register.
    Unknown,
}

/// Why a value type does not fit a register constraint class.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum RegisterTypeMismatch {
    /// The type has no machine representation.
    NoRepresentation,
    /// The type has a machine representation that is neither a number nor a pointer.
    NotScalar,
    /// An integer goes to a floating-point class.
    IntegerInFloatingClass,
    /// A pointer goes to a floating-point class.
    PointerInFloatingClass,
    /// A floating-point value goes to a general-purpose class.
    FloatingInIntegerClass,
    /// The value is wider than the class.
    TooWide {
        width: u16,
        limit: u16,
    },
}

pub(super) fn parse_constraint(
    control: TargetControlSupport,
    constraint: &str,
) -> Result<InlineAssemblyConstraint<'_>, ConstraintRejection> {
    let parsed = InlineAssemblyConstraint::try_parse(constraint).map_err(ConstraintRejection::Structure)?;

    // Parsing fixes the class of immediate, symbol, memory and label constraints, so only registers need the target.
    if !matches!(
        parsed.kind(),
        InlineAssemblyOperandKind::Input
            | InlineAssemblyOperandKind::Output
            | InlineAssemblyOperandKind::LateOutput
            | InlineAssemblyOperandKind::InOut
            | InlineAssemblyOperandKind::EarlyInOut
    ) {
        return Ok(parsed);
    }

    // The class ends the constraint, before the closing brace of an explicit register.
    let end = constraint.len() - usize::from(parsed.explicit());
    let class = (end - parsed.class().len(), parsed.class().len());

    if parsed.explicit() {
        if !control.supports_physical_register(parsed.class()) {
            return Err(ConstraintRejection::PhysicalRegister { register: class });
        }
    } else if parsed.class() != "r" && control.register_constraint(parsed.class()).is_none() {
        return Err(ConstraintRejection::RegisterClass { class });
    }

    Ok(parsed)
}

pub(super) fn check_clobber(
    control: TargetControlSupport,
    clobber: &str,
    options: InlineAssemblyOptions,
) -> Result<(), ClobberRejection> {
    if options.pure() && clobber == "memory" {
        return Err(ClobberRejection::PureMemory);
    }

    if control.supports_clobber(clobber) || control.supports_register(clobber) {
        return Ok(());
    }

    match clobber.strip_prefix("abi:") {
        Some("") => Err(ClobberRejection::EmptyAbi),
        Some(abi) if control.supports_clobber_abi(abi) => Ok(()),
        Some(_) => Err(ClobberRejection::Abi),
        None => Err(ClobberRejection::Unknown),
    }
}

pub(super) fn feature_name_valid(feature: &str) -> bool {
    feature
        .bytes()
        .all(|value| value.is_ascii_alphanumeric() || matches!(value, b'_' | b'-' | b'.'))
}

pub(super) fn check_register_type(
    representation: Option<RepresentationRole>,
    class: &str,
    pointer_width: u16,
) -> Result<(), RegisterTypeMismatch> {
    let role = representation.ok_or(RegisterTypeMismatch::NoRepresentation)?;
    let floating_class = floating_register_class(class);
    let limit = register_width_limit(class, pointer_width);

    let width = if matches!(role, RepresentationRole::RawPointer | RepresentationRole::DevicePointer) {
        if floating_class {
            return Err(RegisterTypeMismatch::PointerInFloatingClass);
        }

        pointer_width
    } else if let Some(integer) = role.integer_representation() {
        if floating_class {
            return Err(RegisterTypeMismatch::IntegerInFloatingClass);
        }

        match integer {
            IntegerRepresentation::Signed(width) | IntegerRepresentation::Unsigned(width) => width,
            IntegerRepresentation::TargetSigned | IntegerRepresentation::TargetUnsigned => pointer_width,
        }
    } else {
        let width = match role {
            RepresentationRole::ScalarR16 => 16,
            RepresentationRole::ScalarR32 => 32,
            RepresentationRole::ScalarR64 => 64,
            RepresentationRole::ScalarR128 => 128,
            _ => return Err(RegisterTypeMismatch::NotScalar),
        };

        if !floating_class {
            return Err(RegisterTypeMismatch::FloatingInIntegerClass);
        }

        width
    };

    if width > limit {
        return Err(RegisterTypeMismatch::TooWide { width, limit });
    }

    Ok(())
}

fn register_width_limit(class: &str, pointer_width: u16) -> u16 {
    if class == "reg_byte" {
        8
    } else if class == "sreg" {
        32
    } else if matches!(class, "dreg" | "freg") {
        64
    } else if class.contains("xmm") || matches!(class, "qreg" | "vreg") {
        128
    } else if class.contains("ymm") {
        256
    } else if class.contains("zmm") {
        512
    } else {
        pointer_width
    }
}

fn floating_register_class(class: &str) -> bool {
    class.contains("xmm")
        || class.contains("ymm")
        || class.contains("zmm")
        || matches!(class, "x" | "w" | "f" | "v" | "sreg" | "dreg" | "qreg" | "vreg" | "freg")
}

#[cfg(test)]
mod tests {
    use bray_bound_tree::{InlineAssemblyConstraintError, InlineAssemblyOperandKind as Kind};
    use bray_compiler_known::RepresentationRole;
    use bray_target::{InlineAssemblyOptions, NativeTarget, TargetArchitecture, TargetControlSupport};

    use super::{
        ClobberRejection, ConstraintRejection, RegisterTypeMismatch, check_clobber, check_register_type,
        parse_constraint,
    };

    #[test]
    fn x86_64_constraints_are_classified_or_name_their_failing_part() {
        let control = TargetControlSupport::for_architecture(TargetArchitecture::X86_64);
        let kind = |constraint| parse_constraint(control, constraint).map(|parsed| parsed.kind());

        assert_eq!(kind("+{rax}"), Ok(Kind::InOut));
        assert_eq!(kind("+&reg"), Ok(Kind::EarlyInOut));
        assert_eq!(kind("=&reg"), Ok(Kind::Output));
        assert_eq!(kind("=reg"), Ok(Kind::LateOutput));
        assert_eq!(kind("reg"), Ok(Kind::Input));
        assert_eq!(kind("i"), Ok(Kind::Immediate));
        assert_eq!(kind("s"), Ok(Kind::Symbol));
        assert_eq!(kind("m"), Ok(Kind::Memory));
        assert_eq!(kind("label"), Ok(Kind::Label));

        assert_eq!(kind("={x0}"), Err(ConstraintRejection::PhysicalRegister { register: (2, 2) }));
        assert_eq!(kind("=unknown"), Err(ConstraintRejection::RegisterClass { class: (1, 7) }));
        assert_eq!(kind("rax"), Err(ConstraintRejection::RegisterClass { class: (0, 3) }));
        assert_eq!(kind("{reg}"), Err(ConstraintRejection::PhysicalRegister { register: (1, 3) }));

        assert_eq!(
            kind("&reg"),
            Err(ConstraintRejection::Structure(InlineAssemblyConstraintError::ModifierInClass))
        );
    }

    #[test]
    fn register_types_name_the_class_rule_they_break() {
        let check = |role, class| check_register_type(Some(role), class, 64);

        assert_eq!(check(RepresentationRole::ScalarI8, "reg_byte"), Ok(()));
        assert_eq!(check(RepresentationRole::ScalarI32, "reg"), Ok(()));
        assert_eq!(check(RepresentationRole::ScalarR32, "xmm"), Ok(()));
        assert_eq!(check(RepresentationRole::RawPointer, "reg"), Ok(()));

        assert_eq!(
            check(RepresentationRole::ScalarI32, "reg_byte"),
            Err(RegisterTypeMismatch::TooWide { width: 32, limit: 8 })
        );

        assert_eq!(
            check(RepresentationRole::ScalarR32, "reg"),
            Err(RegisterTypeMismatch::FloatingInIntegerClass)
        );

        assert_eq!(
            check(RepresentationRole::ScalarI32, "xmm"),
            Err(RegisterTypeMismatch::IntegerInFloatingClass)
        );

        assert_eq!(
            check(RepresentationRole::DevicePointer, "xmm"),
            Err(RegisterTypeMismatch::PointerInFloatingClass)
        );

        assert_eq!(check(RepresentationRole::Unit, "reg"), Err(RegisterTypeMismatch::NotScalar));

        assert_eq!(
            check_register_type(None, "reg", 64),
            Err(RegisterTypeMismatch::NoRepresentation)
        );
    }

    #[test]
    fn windows_x86_64_clobbers_name_the_rule_they_break() {
        let profile = NativeTarget::X86_64WindowsMsvc.profile();
        let control = TargetControlSupport::for_profile(&profile);
        let impure = InlineAssemblyOptions::try_new(0).expect("empty inline assembly options are valid");
        let pure = InlineAssemblyOptions::try_new(1).expect("the pure inline assembly option is valid");

        for clobber in ["memory", "rax", "abi:C"] {
            assert_eq!(check_clobber(control, clobber, impure), Ok(()), "{clobber}");
        }

        assert_eq!(check_clobber(control, "memory", pure), Err(ClobberRejection::PureMemory));
        assert_eq!(check_clobber(control, "x0", impure), Err(ClobberRejection::Unknown));
        assert_eq!(check_clobber(control, "abi:unknown", impure), Err(ClobberRejection::Abi));
        assert_eq!(check_clobber(control, "abi:", impure), Err(ClobberRejection::EmptyAbi));
    }
}
