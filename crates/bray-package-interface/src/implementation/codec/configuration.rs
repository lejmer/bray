use bray_base::StableDigestHasher;
use bray_runtime_interface::{
    ExecutionLaneRequirement, PanicAbiIdentity, ProtectedFrameAbiOperation, ProtectedFrameAbiVersions, RuntimeAbiRole,
    RuntimeAbiVersion, RuntimeCapability, RuntimeIdentity, RuntimeRequirements,
};
use bray_target::{
    Endianness, ObjectFormat, TargetArchitecture, TargetCpu, TargetIdentity, TargetMachineProperties,
    TargetMachinePropertiesError, TargetPropertyKind,
};
use std::hash::Hasher;
use std::num::{NonZeroU16, NonZeroU32};

use crate::decode::DecodeBudget;
use crate::{InterfaceLimit, InterfaceValidationContext, InterfaceValidationError, InterfaceValidationField};
use bray_base::{WireEncoder, WireReader};
use bray_diagnostics::DiagnosticSemanticValueDefect as Defect;

use super::super::{
    PackageImplementationConfiguration, PackageImplementationTargetProperties, PackageImplementationTargetProperty,
    PackageImplementationTargetPropertyValue, identity::TargetPropertiesError,
};
use super::wire::{checked_u32, invalid_discriminant, read_string, wire_error, write_string};

pub(super) fn write_configuration(encoder: &mut WireEncoder, configuration: &PackageImplementationConfiguration) {
    write_target_properties(encoder, configuration.target_properties());

    match configuration.runtime() {
        Some(runtime) => {
            encoder.write_u8(1);
            write_string(encoder, runtime.as_str());
        }
        None => encoder.write_u8(0),
    }

    encoder.write_u16(configuration.runtime_abi().major());
    encoder.write_u16(configuration.runtime_abi().minor());
    write_string(encoder, configuration.panic_abi().as_str());
}

pub(in crate::implementation) fn configuration_identity(
    configuration: &PackageImplementationConfiguration,
) -> [u8; 32] {
    let mut encoder = WireEncoder::new();

    write_configuration(&mut encoder, configuration);

    let mut digest = StableDigestHasher::new();

    digest.write(b"bray.package-implementation.configuration.v1");
    digest.write(encoder.bytes());

    digest.finalize()
}

pub(super) fn read_configuration(
    reader: &mut WireReader<'_>,
    budget: &mut DecodeBudget,
) -> Result<PackageImplementationConfiguration, InterfaceValidationError> {
    let target = read_target_properties(reader, budget)?;

    let runtime = match reader.read_u8().map_err(wire_error(InterfaceValidationField::RuntimeKind))? {
        0 => None,
        1 => Some(
            RuntimeIdentity::try_new(read_string(reader, budget.limits(), InterfaceValidationField::RuntimeIdentity)?)
                .expect("the string reader rejects an empty string"),
        ),
        actual => {
            return Err(invalid_discriminant(InterfaceValidationField::RuntimeKind, u64::from(actual)));
        }
    };

    let runtime_abi = RuntimeAbiVersion::new(
        reader
            .read_u16()
            .map_err(wire_error(InterfaceValidationField::RuntimeRequirements))?,
        reader
            .read_u16()
            .map_err(wire_error(InterfaceValidationField::RuntimeRequirements))?,
    );

    let panic_abi =
        PanicAbiIdentity::try_new(read_string(reader, budget.limits(), InterfaceValidationField::PanicAbi)?)
            .expect("the string reader rejects an empty string");

    Ok(PackageImplementationConfiguration::new(target, runtime, runtime_abi, panic_abi))
}

fn write_target_properties(encoder: &mut WireEncoder, target: &PackageImplementationTargetProperties) {
    write_string(encoder, target.identity().as_str());
    write_cpu(encoder, target.cpu());
    write_machine(encoder, target.machine());
    encoder.write_u16(u16::try_from(target.properties().len()).unwrap_or(u16::MAX));

    for property in target.properties() {
        let ordinal = TargetPropertyKind::ALL
            .iter()
            .position(|kind| *kind == property.kind())
            .and_then(|ordinal| u16::try_from(ordinal).ok())
            .unwrap_or(u16::MAX);

        encoder.write_u16(ordinal);

        match property.value() {
            PackageImplementationTargetPropertyValue::String(value) => {
                encoder.write_u8(0);
                write_string(encoder, value.as_str());
            }
            PackageImplementationTargetPropertyValue::Usize(value) => {
                encoder.write_u8(1);
                encoder.write_u64(*value);
            }
            PackageImplementationTargetPropertyValue::Boolean(value) => {
                encoder.write_u8(2);
                encoder.write_u8(u8::from(*value));
            }
        }
    }
}

fn read_target_properties(
    reader: &mut WireReader<'_>,
    budget: &mut DecodeBudget,
) -> Result<PackageImplementationTargetProperties, InterfaceValidationError> {
    let identity =
        TargetIdentity::try_new(read_string(reader, budget.limits(), InterfaceValidationField::TargetIdentity)?)
            .expect("the string reader rejects an empty string");

    let cpu = read_cpu(reader)?;
    let machine = read_machine(reader)?;

    let count = usize::from(reader.read_u16().map_err(wire_error(InterfaceValidationField::RecordCount))?);

    if count != TargetPropertyKind::ALL.len() {
        return Err(malformed(crate::InterfaceMalformedCause::ValueMismatch {
            field: InterfaceValidationField::RecordCount,
            expected: TargetPropertyKind::ALL.len() as u64,
            actual: count as u64,
        }));
    }

    let mut properties = budget.allocate_items_with_minimum(
        reader,
        InterfaceValidationContext::Artifact,
        InterfaceValidationField::TargetProperty,
        count,
        3,
    )?;

    for (position, expected) in TargetPropertyKind::ALL.iter().enumerate() {
        let ordinal = usize::from(reader.read_u16().map_err(wire_error(InterfaceValidationField::Ordinal))?);

        if ordinal != position {
            return Err(malformed(crate::InterfaceMalformedCause::ValueMismatch {
                field: InterfaceValidationField::Ordinal,
                expected: position as u64,
                actual: ordinal as u64,
            }));
        }

        let kind = *expected;

        let value = match reader
            .read_u8()
            .map_err(wire_error(InterfaceValidationField::TargetPropertyValueKind))?
        {
            0 => PackageImplementationTargetPropertyValue::String(
                bray_base::NonEmptySharedStr::try_new(read_string(
                    reader,
                    budget.limits(),
                    InterfaceValidationField::TargetProperty,
                )?)
                .expect("the string reader rejects an empty string"),
            ),
            1 => PackageImplementationTargetPropertyValue::Usize(
                reader
                    .read_u64()
                    .map_err(wire_error(InterfaceValidationField::TargetProperty))?,
            ),
            2 => PackageImplementationTargetPropertyValue::Boolean(
                match reader
                    .read_u8()
                    .map_err(wire_error(InterfaceValidationField::TargetPropertyBoolean))?
                {
                    0 => false,
                    1 => true,
                    actual => {
                        return Err(invalid_discriminant(
                            InterfaceValidationField::TargetPropertyBoolean,
                            u64::from(actual),
                        ));
                    }
                },
            ),
            actual => {
                return Err(invalid_discriminant(
                    InterfaceValidationField::TargetPropertyValueKind,
                    u64::from(actual),
                ));
            }
        };

        properties.push(PackageImplementationTargetProperty::new(kind, value));
    }

    PackageImplementationTargetProperties::try_from_parts(identity, cpu, machine, properties).map_err(|error| {
        match error {
            TargetPropertiesError::ValueKind { property, expected, actual } => {
                malformed(crate::InterfaceMalformedCause::TargetPropertyValueKind { property, expected, actual })
            }
            TargetPropertiesError::MachineMismatch(kind) => {
                let defect = match kind {
                    TargetPropertyKind::IdentityName => Defect::TargetIdentityNameMismatch,
                    TargetPropertyKind::IdentityArchitecture => Defect::TargetArchitectureMismatch,
                    TargetPropertyKind::PointerBits => Defect::TargetPointerBitsMismatch,
                    TargetPropertyKind::PointerBytes => Defect::TargetPointerBytesMismatch,
                    TargetPropertyKind::EndianLittle => Defect::TargetLittleEndianMismatch,
                    TargetPropertyKind::EndianBig => Defect::TargetBigEndianMismatch,
                    kind => unreachable!("only machine-derived properties can disagree with the machine: {kind:?}"),
                };

                invalid_semantic_value(InterfaceValidationField::TargetProperty, defect)
            }
        }
    })
}

fn write_cpu(encoder: &mut WireEncoder, cpu: TargetCpu) {
    encoder.write_u8(match cpu {
        TargetCpu::Generic => 0,
        TargetCpu::X86_64 => 1,
        TargetCpu::X86_64V2 => 2,
        TargetCpu::X86_64V3 => 3,
        TargetCpu::X86_64V4 => 4,
        TargetCpu::AppleM1 => 5,
    });
}

fn read_cpu(reader: &mut WireReader<'_>) -> Result<TargetCpu, InterfaceValidationError> {
    match reader.read_u8().map_err(wire_error(InterfaceValidationField::Cpu))? {
        0 => Ok(TargetCpu::Generic),
        1 => Ok(TargetCpu::X86_64),
        2 => Ok(TargetCpu::X86_64V2),
        3 => Ok(TargetCpu::X86_64V3),
        4 => Ok(TargetCpu::X86_64V4),
        5 => Ok(TargetCpu::AppleM1),
        actual => Err(invalid_discriminant(InterfaceValidationField::Cpu, u64::from(actual))),
    }
}

fn write_machine(encoder: &mut WireEncoder, machine: &TargetMachineProperties) {
    encoder.write_u8(match machine.architecture() {
        TargetArchitecture::X86 => 0,
        TargetArchitecture::X86_64 => 1,
        TargetArchitecture::Arm => 2,
        TargetArchitecture::Aarch64 => 3,
        TargetArchitecture::Riscv32 => 4,
        TargetArchitecture::Riscv64 => 5,
        TargetArchitecture::PowerPc64 => 6,
        TargetArchitecture::Wasm32 => 7,
        TargetArchitecture::Wasm64 => 8,
    });

    encoder.write_u8(match machine.object_format() {
        ObjectFormat::Coff => 0,
        ObjectFormat::Elf => 1,
        ObjectFormat::MachO => 2,
        ObjectFormat::WebAssembly => 3,
        ObjectFormat::Xcoff => 4,
    });

    encoder.write_u8(match machine.endianness() {
        Endianness::Little => 0,
        Endianness::Big => 1,
    });

    encoder.write_u16(machine.pointer_width_bits().get());
    encoder.write_u32(machine.pointer_alignment_bytes().get());
    encoder.write_u32(machine.stack_alignment_bytes().get());
}

fn read_machine(reader: &mut WireReader<'_>) -> Result<TargetMachineProperties, InterfaceValidationError> {
    let architecture = match reader.read_u8().map_err(wire_error(InterfaceValidationField::Architecture))? {
        0 => TargetArchitecture::X86,
        1 => TargetArchitecture::X86_64,
        2 => TargetArchitecture::Arm,
        3 => TargetArchitecture::Aarch64,
        4 => TargetArchitecture::Riscv32,
        5 => TargetArchitecture::Riscv64,
        6 => TargetArchitecture::PowerPc64,
        7 => TargetArchitecture::Wasm32,
        8 => TargetArchitecture::Wasm64,
        actual => {
            return Err(invalid_discriminant(InterfaceValidationField::Architecture, u64::from(actual)));
        }
    };

    let object_format = match reader.read_u8().map_err(wire_error(InterfaceValidationField::ObjectFormat))? {
        0 => ObjectFormat::Coff,
        1 => ObjectFormat::Elf,
        2 => ObjectFormat::MachO,
        3 => ObjectFormat::WebAssembly,
        4 => ObjectFormat::Xcoff,
        actual => {
            return Err(invalid_discriminant(InterfaceValidationField::ObjectFormat, u64::from(actual)));
        }
    };

    let endianness = match reader.read_u8().map_err(wire_error(InterfaceValidationField::Endianness))? {
        0 => Endianness::Little,
        1 => Endianness::Big,
        actual => {
            return Err(invalid_discriminant(InterfaceValidationField::Endianness, u64::from(actual)));
        }
    };

    let pointer_width =
        NonZeroU16::new(reader.read_u16().map_err(wire_error(InterfaceValidationField::PointerWidth))?).ok_or(
            invalid_semantic_value(InterfaceValidationField::PointerWidth, Defect::NonZeroIntegerZero),
        )?;

    let pointer_alignment = NonZeroU32::new(
        reader
            .read_u32()
            .map_err(wire_error(InterfaceValidationField::PointerAlignment))?,
    )
    .ok_or(invalid_semantic_value(
        InterfaceValidationField::PointerAlignment,
        Defect::NonZeroIntegerZero,
    ))?;

    let stack_alignment = NonZeroU32::new(
        reader
            .read_u32()
            .map_err(wire_error(InterfaceValidationField::StackAlignment))?,
    )
    .ok_or(invalid_semantic_value(
        InterfaceValidationField::StackAlignment,
        Defect::NonZeroIntegerZero,
    ))?;

    TargetMachineProperties::try_new(
        architecture,
        object_format,
        endianness,
        pointer_width,
        pointer_alignment,
        stack_alignment,
    )
    .map_err(|error| match error {
        TargetMachinePropertiesError::PointerWidthNotWholeBytes => {
            invalid_semantic_value(InterfaceValidationField::PointerWidth, Defect::NotWholeBytes)
        }
        TargetMachinePropertiesError::PointerAlignmentNotPowerOfTwo => {
            invalid_semantic_value(InterfaceValidationField::PointerAlignment, Defect::NotPowerOfTwo)
        }
        TargetMachinePropertiesError::StackAlignmentNotPowerOfTwo => {
            invalid_semantic_value(InterfaceValidationField::StackAlignment, Defect::NotPowerOfTwo)
        }
    })
}

const fn invalid_semantic_value(field: InterfaceValidationField, defect: Defect) -> InterfaceValidationError {
    malformed(crate::InterfaceMalformedCause::InvalidSemanticValue { field, defect })
}

const fn malformed(cause: crate::InterfaceMalformedCause) -> InterfaceValidationError {
    InterfaceValidationError::Malformed {
        context: crate::InterfaceValidationContext::Artifact,
        cause,
    }
}

pub(super) fn write_runtime_requirements(encoder: &mut WireEncoder, requirements: &RuntimeRequirements) {
    match requirements.runtime() {
        Some(runtime) => {
            encoder.write_u8(1);
            write_string(encoder, runtime.as_str());
        }
        None => encoder.write_u8(0),
    }

    write_version(encoder, requirements.abi_version());

    match requirements.frame_abi() {
        Some(frame_abi) => {
            encoder.write_u8(1);

            for operation in ProtectedFrameAbiOperation::ALL {
                write_version(encoder, frame_abi.operation(operation));
            }
        }
        None => encoder.write_u8(0),
    }

    write_string(encoder, requirements.target().as_str());
    write_string(encoder, requirements.panic_abi().as_str());
    write_ordinals(encoder, RuntimeAbiRole::ALL, requirements.roles());
    write_ordinals(encoder, RuntimeCapability::ALL, requirements.capabilities());

    write_ordinals(encoder, ExecutionLaneRequirement::ALL, requirements.lanes());
}

pub(in crate::implementation) fn runtime_requirements_identity<'a>(
    requirements: impl IntoIterator<Item = &'a RuntimeRequirements>,
) -> [u8; 32] {
    let mut requirements = requirements.into_iter().collect::<Vec<_>>();

    requirements.sort_unstable();

    let mut encoder = WireEncoder::new();

    encoder.write_u32(checked_u32(requirements.len()));

    for requirement in requirements {
        write_runtime_requirements(&mut encoder, requirement);
    }

    let mut digest = StableDigestHasher::new();

    digest.write(b"bray.package-implementation.runtime-requirements.v1");
    digest.write(encoder.bytes());

    digest.finalize()
}

pub(super) fn read_runtime_requirements(
    reader: &mut WireReader<'_>,
    budget: &mut DecodeBudget,
) -> Result<RuntimeRequirements, InterfaceValidationError> {
    let runtime = match reader.read_u8().map_err(wire_error(InterfaceValidationField::RuntimeKind))? {
        0 => None,
        1 => Some(
            RuntimeIdentity::try_new(read_string(reader, budget.limits(), InterfaceValidationField::RuntimeIdentity)?)
                .expect("the string reader rejects an empty string"),
        ),
        actual => {
            return Err(invalid_discriminant(InterfaceValidationField::RuntimeKind, u64::from(actual)));
        }
    };

    let abi_version = read_version(reader)?;

    let frame_abi = match reader.read_u8().map_err(wire_error(InterfaceValidationField::FrameAbi))? {
        0 => None,
        1 => Some(ProtectedFrameAbiVersions::new(
            read_version(reader)?,
            read_version(reader)?,
            read_version(reader)?,
            read_version(reader)?,
            read_version(reader)?,
        )),
        actual => {
            return Err(invalid_discriminant(InterfaceValidationField::FrameAbi, u64::from(actual)));
        }
    };

    let target =
        TargetIdentity::try_new(read_string(reader, budget.limits(), InterfaceValidationField::TargetIdentity)?)
            .expect("the string reader rejects an empty string");

    let panic_abi =
        PanicAbiIdentity::try_new(read_string(reader, budget.limits(), InterfaceValidationField::PanicAbi)?)
            .expect("the string reader rejects an empty string");

    let roles = read_ordinals(reader, budget, RuntimeAbiRole::ALL)?;
    let capabilities = read_ordinals(reader, budget, RuntimeCapability::ALL)?;

    let lanes = read_ordinals(reader, budget, ExecutionLaneRequirement::ALL)?;

    Ok(RuntimeRequirements::new(
        runtime,
        abi_version,
        frame_abi,
        target,
        panic_abi,
        roles,
        capabilities,
        lanes,
    ))
}

fn write_version(encoder: &mut WireEncoder, version: RuntimeAbiVersion) {
    encoder.write_u16(version.major());
    encoder.write_u16(version.minor());
}

fn read_version(reader: &mut WireReader<'_>) -> Result<RuntimeAbiVersion, InterfaceValidationError> {
    Ok(RuntimeAbiVersion::new(
        reader
            .read_u16()
            .map_err(wire_error(InterfaceValidationField::RuntimeRequirements))?,
        reader
            .read_u16()
            .map_err(wire_error(InterfaceValidationField::RuntimeRequirements))?,
    ))
}

fn write_ordinals<T: Copy + Eq, const N: usize>(encoder: &mut WireEncoder, universe: [T; N], values: &[T]) {
    encoder.write_u32(checked_u32(values.len()));

    for value in values {
        let ordinal = universe
            .iter()
            .position(|candidate| candidate == value)
            .and_then(|ordinal| u16::try_from(ordinal).ok())
            .unwrap_or(u16::MAX);

        encoder.write_u16(ordinal);
    }
}

pub(super) fn read_ordinals<T: Copy + Ord, const N: usize>(
    reader: &mut WireReader<'_>,
    budget: &mut DecodeBudget,
    universe: [T; N],
) -> Result<Vec<T>, InterfaceValidationError> {
    let count = reader.read_u32().map_err(wire_error(InterfaceValidationField::RecordCount))?;

    budget.limits().check(InterfaceLimit::RecordCount, u64::from(count))?;

    let count = usize::try_from(count).map_err(|_| {
        malformed(crate::InterfaceMalformedCause::NumericOverflow {
            field: InterfaceValidationField::RecordCount,
            value: u64::from(count),
            target: crate::InterfaceIntegerTarget::Usize,
        })
    })?;

    let mut values: Vec<T> = budget.allocate_items_with_minimum(
        reader,
        InterfaceValidationContext::Artifact,
        InterfaceValidationField::Ordinal,
        count,
        2,
    )?;

    for _ in 0..count {
        let ordinal = usize::from(reader.read_u16().map_err(wire_error(InterfaceValidationField::Ordinal))?);

        let value =
            universe
                .get(ordinal)
                .copied()
                .ok_or(malformed(crate::InterfaceMalformedCause::InvalidDiscriminant {
                    field: InterfaceValidationField::Ordinal,
                    actual: ordinal as u64,
                }))?;

        if let Some(previous) = values.last() {
            let field = InterfaceValidationField::Ordinal;
            let index = values.len() as u64;

            match previous.cmp(&value) {
                std::cmp::Ordering::Less => {}
                std::cmp::Ordering::Equal => {
                    return Err(malformed(crate::InterfaceMalformedCause::DuplicateAt { field, index }));
                }
                std::cmp::Ordering::Greater => {
                    return Err(malformed(crate::InterfaceMalformedCause::OrderingViolationAt { field, index }));
                }
            }
        }

        values.push(value);
    }

    Ok(values)
}
