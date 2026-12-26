use std::num::NonZeroU64;

use bray_codegen::{CodegenTarget, CodegenTypeKind, CodegenTypeMapping, TargetAddressSpaceKind};
use bray_compiler_known::RepresentationRole;
use bray_symbols::{GenericArgument, GenericSubstitutionId, TypeId};
use bray_target::{TargetLayoutContract, TargetScalarKind, TargetValueLayout};

use super::super::super::{CodegenPreparationError, Compilation};
use super::support::{atomic_representation_for_type, atomic_storage_role, pointer_mapping, scalar_mapping};
use super::types::CodegenTypeRealization;

impl Compilation {
    pub(super) fn codegen_compiler_known_type(
        &self,
        ty: TypeId,
        role: RepresentationRole,
        substitution: GenericSubstitutionId,
        realization: &mut CodegenTypeRealization<'_>,
    ) -> Result<Option<CodegenTypeMapping>, CodegenPreparationError> {
        if matches!(role, RepresentationRole::Unit | RepresentationRole::Never) {
            return Ok(Some(CodegenTypeMapping::new(
                ty,
                TargetValueLayout::new(0, NonZeroU64::MIN, TargetLayoutContract::Default),
                CodegenTypeKind::Unit,
            )));
        }

        if matches!(
            role,
            RepresentationRole::RawPointer | RepresentationRole::FunctionPointer | RepresentationRole::DevicePointer
        ) {
            return self.codegen_indirect_pointer_type(ty, role, substitution, realization.target);
        }

        if role == RepresentationRole::Atomic {
            return self.codegen_atomic_type(ty, substitution, realization).map(Some);
        }

        if let Some(scalar) = super::super::super::representation::target_scalar(role) {
            return scalar_mapping(self, ty, role, scalar, realization).map(Some);
        }

        match role {
            RepresentationRole::Uninit => {
                let values = self.semantic_value_store()?;

                let element = self
                    .available_compiler_known_symbols()
                    .unary_representation_argument(values, role, ty)
                    .unwrap_or_else(|| panic!("checked native UnresolvedType contract failed: {:?}", ty));

                self.codegen_type(element, realization)?;

                let element_mapping = realization
                    .mappings
                    .get(&element)
                    .unwrap_or_else(|| panic!("checked native UnresolvedType contract failed: {:?}", element));

                // Storage without a value can have any bit pattern.
                Ok(Some(element_mapping.representation_for(ty).with_unused_patterns(None)))
            }
            RepresentationRole::String => self.codegen_string_type(ty, realization).map(Some),
            RepresentationRole::Range => {
                let element = self
                    .available_compiler_known_symbols()
                    .unary_representation_argument(self.semantic_value_store()?, role, ty)
                    .unwrap_or_else(|| panic!("checked native UnresolvedType contract failed: {:?}", ty));

                self.codegen_aggregate_type(
                    ty,
                    [(None, element), (None, element)],
                    TargetLayoutContract::Default,
                    None,
                    None,
                    realization,
                )
                .map(Some)
            }
            RepresentationRole::PanicReport => {
                let u32 = self.codegen_representation_type(RepresentationRole::ScalarU32)?;
                let u64 = self.codegen_representation_type(RepresentationRole::ScalarU64)?;
                let i64 = self.codegen_representation_type(RepresentationRole::ScalarI64)?;
                let usize = self.codegen_representation_type(RepresentationRole::ScalarUsize)?;
                let pointer = self.codegen_opaque_pointer_type()?;

                let fields = bray_runtime_interface::NATIVE_PANIC_REPORT_FIELDS.map(|field| match field {
                    bray_runtime_interface::RuntimeAbiType::U32 => u32,
                    bray_runtime_interface::RuntimeAbiType::U64 => u64,
                    bray_runtime_interface::RuntimeAbiType::I64 => i64,
                    bray_runtime_interface::RuntimeAbiType::Usize => usize,
                    bray_runtime_interface::RuntimeAbiType::Pointer => pointer,
                    _ => panic!("panic report field has an unsupported native ABI type"),
                });

                self.codegen_aggregate_type(
                    ty,
                    fields.map(|field| (None, field)),
                    TargetLayoutContract::C,
                    None,
                    None,
                    realization,
                )
                .map(|mapping| Some(mapping.with_behavior(Some(bray_codegen::CodegenTypeBehavior::PanicReport))))
            }
            RepresentationRole::Future => {
                let pointer = self.codegen_opaque_pointer_type()?;

                self.codegen_aggregate_type(
                    ty,
                    [(None, pointer), (None, pointer)],
                    TargetLayoutContract::C,
                    None,
                    None,
                    realization,
                )
                .map(Some)
            }
            RepresentationRole::Task => {
                scalar_mapping(self, ty, RepresentationRole::ScalarU64, TargetScalarKind::U64, realization).map(Some)
            }
            RepresentationRole::Result | RepresentationRole::RunResult | RepresentationRole::ConversionError => {
                Ok(None)
            }
            RepresentationRole::BooleanTrue
            | RepresentationRole::BooleanFalse
            | RepresentationRole::UnitValue
            | RepresentationRole::NoneValue => {
                panic!("checked native UnresolvedType contract failed: {:?}", ty)
            }
            RepresentationRole::Unit
            | RepresentationRole::Never
            | RepresentationRole::Atomic
            | RepresentationRole::RawPointer
            | RepresentationRole::FunctionPointer
            | RepresentationRole::DevicePointer
            | RepresentationRole::ScalarBool
            | RepresentationRole::ScalarChar
            | RepresentationRole::ScalarI8
            | RepresentationRole::ScalarI16
            | RepresentationRole::ScalarI32
            | RepresentationRole::ScalarI64
            | RepresentationRole::ScalarI128
            | RepresentationRole::ScalarU8
            | RepresentationRole::ScalarU16
            | RepresentationRole::ScalarU32
            | RepresentationRole::ScalarU64
            | RepresentationRole::ScalarU128
            | RepresentationRole::ScalarIsize
            | RepresentationRole::ScalarUsize
            | RepresentationRole::ScalarR16
            | RepresentationRole::ScalarR32
            | RepresentationRole::ScalarR64
            | RepresentationRole::ScalarR128
            | RepresentationRole::ScalarC32
            | RepresentationRole::ScalarC64
            | RepresentationRole::ScalarC128
            | RepresentationRole::ScalarC256 => {
                panic!("checked native UnresolvedType contract failed: {:?}", ty)
            }
        }
    }

    fn codegen_atomic_type(
        &self,
        ty: TypeId,
        substitution: GenericSubstitutionId,
        realization: &mut CodegenTypeRealization<'_>,
    ) -> Result<CodegenTypeMapping, CodegenPreparationError> {
        let values = self.semantic_value_store()?;

        let substitution = values.generic_substitution_data(substitution);

        let [binding] = substitution.bindings() else {
            panic!("checked native UnresolvedType contract failed: {:?}", ty);
        };

        let GenericArgument::Type(value) = binding.argument() else {
            panic!("checked native UnresolvedType contract failed: {:?}", ty);
        };

        self.codegen_type(value, realization)?;

        let representation =
            atomic_representation_for_type(self, value, realization.target.profile(), realization.cancellation)?
                .ok_or(CodegenPreparationError::UnsupportedType(value))?;

        let storage_type = match atomic_storage_role(representation) {
            Some(role) => self.codegen_representation_type(role)?,
            None => value,
        };

        self.codegen_type(storage_type, realization)?;

        let storage_mapping = realization
            .mappings
            .get(&storage_type)
            .unwrap_or_else(|| panic!("checked native UnresolvedType contract failed: {:?}", storage_type));

        let storage_layout = storage_mapping
            .layout()
            .unwrap_or_else(|| panic!("checked native UnsizedTypeByValue contract failed: {:?}", storage_type));

        let binding_context = realization
            .target
            .profile()
            .properties()
            .atomics()
            .representation(representation);

        if !binding_context.is_available() {
            return Err(CodegenPreparationError::UnsupportedType(value));
        }

        Ok(CodegenTypeMapping::new(
            ty,
            TargetValueLayout::new(
                storage_layout.size(),
                binding_context.required_alignment(),
                storage_layout.contract(),
            ),
            storage_mapping.kind().clone(),
        )
        .with_backend_type(storage_type))
    }

    fn codegen_indirect_pointer_type(
        &self,
        ty: TypeId,
        role: RepresentationRole,
        substitution: GenericSubstitutionId,
        target: &CodegenTarget,
    ) -> Result<Option<CodegenTypeMapping>, CodegenPreparationError> {
        let substitution = self.semantic_value_store()?.generic_substitution_data(substitution);

        let [binding] = substitution.bindings() else {
            panic!("checked native UnresolvedType contract failed: {:?}", ty);
        };

        let GenericArgument::Type(pointee) = binding.argument() else {
            panic!("checked native UnresolvedType contract failed: {:?}", ty);
        };

        let address_space = match role {
            RepresentationRole::RawPointer => TargetAddressSpaceKind::Default,
            RepresentationRole::FunctionPointer => TargetAddressSpaceKind::Function,
            RepresentationRole::DevicePointer => TargetAddressSpaceKind::Device,
            _ => panic!("checked native UnresolvedType contract failed: {:?}", ty),
        };

        // Pointer layout is independent of the pointee. Operations demanding the
        // pointee's value representation realize it through their own type inputs.
        Ok(Some(pointer_mapping(ty, pointee, target, address_space)))
    }
}
