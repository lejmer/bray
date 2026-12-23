use bray_codegen::{CodegenFailure, CodegenParameterMapping, CodegenResultMapping};
use bray_ir::{MirStorageId, MirStorageKind};
use inkwell::module::Linkage;
use inkwell::values::PointerValue;
use std::collections::BTreeMap;

use super::core::UnitTranslator;
use super::support::{llvm, pointer_value};
use crate::translation::frame::{FRAME_COMPLETION_FIELD, frame_storage_field_index};

impl<'context> UnitTranslator<'context, '_, '_, '_> {
    pub(super) fn initialize_native_static_storage(
        &mut self,
        storage: MirStorageId,
        destination: PointerValue<'context>,
    ) -> Result<(), CodegenFailure> {
        let mapping = self
            .request
            .mappings()
            .native_static_storage(self.instance.key(), storage)
            .expect("checked MIR translation requires an established mapping or value");

        let global = match mapping.direction() {
            bray_symbols::ForeignCallableDirection::Import => {
                let pointee = self.types.map(mapping.pointee_type())?;

                let global = self
                    .module
                    .get_global(mapping.symbol().as_str())
                    .unwrap_or_else(|| self.module.add_global(pointee, None, mapping.symbol().as_str()));

                let optional = mapping.presence() == bray_symbols::NativeSymbolPresence::Optional;

                global.set_linkage(if optional {
                    Linkage::ExternalWeak
                } else {
                    Linkage::External
                });

                if mapping.duration() == bray_symbols::StaticStorageDuration::ExactThread {
                    global.set_thread_local(true);
                }

                global
            }
            bray_symbols::ForeignCallableDirection::Export => self
                .module
                .get_global(mapping.symbol().as_str())
                .expect("checked MIR translation requires an established mapping or value"),
        };

        llvm(self.builder.build_store(destination, global.as_pointer_value()))?;

        Ok(())
    }

    pub(super) fn static_storage_pointer(
        &mut self,
        storage: MirStorageId,
    ) -> Result<PointerValue<'context>, CodegenFailure> {
        let mapping = self
            .request
            .mappings()
            .static_storage(self.instance.key(), storage)
            .expect("checked MIR translation requires an established mapping or value");

        let accessor = self
            .module
            .get_function(&mapping.accessor_name())
            .expect("checked MIR translation requires an established mapping or value");

        let pointer = llvm(self.builder.build_call(accessor, &[], "static.access"))?
            .try_as_basic_value()
            .basic()
            .and_then(pointer_value)
            .expect("checked MIR translation requires an established mapping or value");

        Ok(pointer)
    }

    pub(super) fn create_storages(&mut self) -> Result<(), CodegenFailure> {
        if let Some(frame_context) = self.frame_context {
            let dispatch = self
                .frame_dispatch
                .expect("checked MIR translation requires an established mapping or value");

            self.builder.position_at_end(dispatch);

            let pointer = self.frame_context_pointer()?;

            for (id, storage) in self.unit.storages_with_ids() {
                if matches!(storage.kind(), MirStorageKind::Static(_) | MirStorageKind::BorrowedParameter(_)) {
                    continue;
                }

                if !self.frame_broadcast && matches!(storage.kind(), MirStorageKind::BroadcastLocal) {
                    continue;
                }

                let storage = if matches!(storage.kind(), MirStorageKind::FrameCompletion) {
                    llvm(self.builder.build_struct_gep(
                        frame_context,
                        pointer,
                        FRAME_COMPLETION_FIELD,
                        "frame.completed.result",
                    ))?
                } else if matches!(storage.kind(), MirStorageKind::BroadcastLocal) {
                    llvm(
                        self.builder
                            .build_alloca(self.types.map(storage.ty())?, &format!("storage.{}", id.slot())),
                    )?
                } else {
                    llvm(self.builder.build_struct_gep(
                        frame_context,
                        pointer,
                        frame_storage_field_index(id)?,
                        &format!("storage.{}", id.slot()),
                    ))?
                };

                self.storages.insert(id, storage);

                if matches!(
                    self.unit.storage(id).map(bray_ir::MirStorage::kind),
                    Some(MirStorageKind::NativeStatic(_))
                ) {
                    self.initialize_native_static_storage(id, storage)?;
                }
            }

            return Ok(());
        }

        let entry = self.block(self.unit.entry());

        self.builder.position_at_end(entry);

        for (id, storage) in self.unit.storages_with_ids() {
            if matches!(storage.kind(), MirStorageKind::Static(_) | MirStorageKind::BorrowedParameter(_)) {
                continue;
            }

            let ty = self.types.map(storage.ty())?;

            // Resident reports and local outcome aliases rest in an outcome's report slot.
            let outcome = match (self.panic_report_context, &self.resident_report) {
                (Some(context), Some(resident)) if resident.storage() == id => Some(context),
                _ if self.local_outcome_aliases.contains(&id) => Some(self.local_call_outcome()?),
                _ => None,
            };

            let pointer = if let Some(outcome) = outcome {
                let outcome_type = crate::native::run_outcome_type(self.types.context(), self.request.target());

                llvm(
                    self.builder
                        .build_struct_gep(outcome_type, outcome, 2, &format!("storage.{}", id.slot())),
                )?
            } else if self.returned_results.contains_storage(id)
                && let Some(result) = self.result_storage(storage.ty())
            {
                result
            } else {
                llvm(self.builder.build_alloca(ty, &format!("storage.{}", id.slot())))?
            };

            self.storages.insert(id, pointer);

            if matches!(storage.kind(), MirStorageKind::NativeStatic(_)) {
                self.initialize_native_static_storage(id, pointer)?;
            }
        }

        Ok(())
    }

    pub(super) fn bind_parameters(&mut self) -> Result<(), CodegenFailure> {
        if self.frame_context.is_some() {
            return Ok(());
        }

        let mut llvm_index = usize::from(matches!(self.signature.result(), CodegenResultMapping::Indirect { .. }));

        let parameter_storages = self
            .unit
            .storages_with_ids()
            .filter_map(|(id, storage)| match storage.kind() {
                MirStorageKind::Parameter(position) | MirStorageKind::BorrowedParameter(position) => {
                    Some((position, id))
                }
                _ => None,
            })
            .collect::<BTreeMap<_, _>>();

        for (position, mapping) in self.signature.parameters().iter().enumerate() {
            let storage = u32::try_from(position)
                .ok()
                .and_then(|position| parameter_storages.get(&position).copied());

            match mapping {
                CodegenParameterMapping::Ignore => {}
                CodegenParameterMapping::Direct { ty, coercion, .. } => {
                    let value = self
                        .function
                        .get_nth_param(crate::conversion::resource_limit(
                            llvm_index,
                            bray_diagnostics::DiagnosticCodegenResource::AbiParameterIndex,
                        )?)
                        .expect("checked MIR translation requires an established mapping or value");

                    if let Some(storage) = storage {
                        let value = if let Some(coercion) = coercion {
                            let values = (0..coercion.pieces().len())
                                .map(|index| {
                                    Ok(self
                                        .function
                                        .get_nth_param(crate::conversion::resource_limit(
                                            llvm_index + index,
                                            bray_diagnostics::DiagnosticCodegenResource::AbiParameterIndex,
                                        )?)
                                        .expect("ABI parameters match their classified signature"))
                                })
                                .collect::<Result<Vec<_>, _>>()?;

                            self.decode_abi_pieces(*ty, coercion, &values)?
                        } else {
                            value
                        };

                        if matches!(
                            self.unit.storage(storage).map(bray_ir::MirStorage::kind),
                            Some(MirStorageKind::BorrowedParameter(_))
                        ) {
                            let pointer = pointer_value(value)
                                .expect("checked MIR translation requires an established mapping or value");

                            self.storages.insert(storage, pointer);
                        } else {
                            let destination = self.storage(storage)?;

                            if coercion.is_some() {
                                self.store_value(destination, value, *ty)?;
                            } else {
                                llvm(self.builder.build_store(destination, value))?;
                            }
                        }
                    }

                    llvm_index += mapping.machine_value_count();
                }
                CodegenParameterMapping::Indirect { pointee, .. } => {
                    let source = self
                        .function
                        .get_nth_param(crate::conversion::resource_limit(
                            llvm_index,
                            bray_diagnostics::DiagnosticCodegenResource::AbiParameterIndex,
                        )?)
                        .and_then(pointer_value)
                        .expect("checked MIR translation requires an established mapping or value");

                    let value = self.place_value(source, *pointee, "parameter.indirect")?;

                    if let Some(storage) = storage {
                        let destination = self.storage(storage)?;

                        self.store_value(destination, value, *pointee)?;
                    }

                    llvm_index += 1;
                }
            }
        }

        Ok(())
    }
}
