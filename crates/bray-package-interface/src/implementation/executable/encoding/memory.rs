use bray_bound_tree::CheckedMemoryOperationKind;
use bray_ir::MirMemoryOperation;
use bray_symbols::TypeId;

use super::super::support::{write_bool, write_count};
use super::unit::{Encoder, ExecutableTemplateEncodeContext, ExecutableTemplateEncodeError};

impl<C: ExecutableTemplateEncodeContext> Encoder<'_, C> {
    pub(super) fn memory_operation(
        &mut self,
        operation: &MirMemoryOperation,
    ) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        self.memory_kind(operation.kind())?;
        self.operands(operation.operands())?;
        write_count(&mut self.wire, operation.operand_types().len());

        for ty in operation.operand_types() {
            self.ty(*ty)?;
        }

        match operation.result_type() {
            Some(ty) => {
                self.wire.write_u32(1);
                self.ty(ty)?;
            }
            None => self.wire.write_u32(0),
        }

        self.callable_references(operation.inline_assembly_symbols())?;

        Ok(())
    }

    fn memory_kind(
        &mut self,
        kind: &CheckedMemoryOperationKind,
    ) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        use bray_bound_tree::CheckedMemoryOperationKind as Kind;

        match *kind {
            Kind::UninitFrom { element } => {
                self.wire.write_u32(59);
                self.ty(element)?;
            }
            Kind::UninitNew { element } => {
                self.wire.write_u32(48);
                self.ty(element)?;
            }
            Kind::UninitPointer { kind, element } => {
                self.wire.write_u32(49);
                self.memory_address_kind(kind);
                self.ty(element)?;
            }
            Kind::UninitWrite { element } => {
                self.wire.write_u32(50);
                self.ty(element)?;
            }
            Kind::UninitAssumeInitialized { element } => {
                self.wire.write_u32(51);
                self.ty(element)?;
            }
            Kind::UninitMove { element } => {
                self.wire.write_u32(52);
                self.ty(element)?;
            }
            Kind::BorrowFrom { kind, pointee } => {
                self.wire.write_u32(53);
                self.memory_address_kind(kind);
                self.ty(pointee)?;
            }
            Kind::BorrowRangeFrom { kind, element } => {
                self.wire.write_u32(61);
                self.memory_address_kind(kind);
                self.ty(element)?;
            }
            Kind::Address { kind, pointee } => {
                self.wire.write_u32(0);
                self.memory_address_kind(kind);
                self.ty(pointee)?;
            }
            Kind::Null { pointee } => {
                self.wire.write_u32(1);
                self.ty(pointee)?;
            }
            Kind::IsNull { pointee } => {
                self.wire.write_u32(2);
                self.ty(pointee)?;
            }
            Kind::ByteAddress { pointee } => {
                self.wire.write_u32(60);
                self.ty(pointee)?;
            }
            Kind::Offset { unit, pointee } => {
                self.wire.write_u32(3);

                self.wire.write_u32(match unit {
                    bray_bound_tree::MemoryOffsetUnit::Element => 0,
                    bray_bound_tree::MemoryOffsetUnit::Byte => 1,
                });

                self.ty(pointee)?;
            }
            Kind::Reinterpret { source, target } => {
                self.wire.write_u32(4);
                self.ty(source)?;
                self.ty(target)?;
            }
            Kind::CallableFromPointer { callable } => {
                self.wire.write_u32(54);
                self.ty(callable)?;
            }
            Kind::PointerFromCallable { callable } => {
                self.wire.write_u32(55);
                self.ty(callable)?;
            }
            Kind::Read { pointee, kind } => {
                self.wire.write_u32(5);
                self.ty(pointee)?;

                self.wire.write_u32(match kind {
                    bray_bound_tree::MemoryReadKind::Copy => 0,
                    bray_bound_tree::MemoryReadKind::Move => 1,
                });
            }
            Kind::Write { pointee } => {
                self.wire.write_u32(6);
                self.ty(pointee)?;
            }
            Kind::Copy { pointee, kind } => {
                self.wire.write_u32(7);
                self.ty(pointee)?;

                self.wire.write_u32(match kind {
                    bray_bound_tree::MemoryCopyKind::NonOverlapping => 0,
                    bray_bound_tree::MemoryCopyKind::Overlapping => 1,
                });
            }
            Kind::LayoutQuery { ty, kind } => {
                self.wire.write_u32(8);
                self.ty(ty)?;

                self.wire.write_u32(match kind {
                    bray_bound_tree::MemoryLayoutQueryKind::Size => 0,
                    bray_bound_tree::MemoryLayoutQueryKind::Alignment => 1,
                    bray_bound_tree::MemoryLayoutQueryKind::Stride => 2,
                    bray_bound_tree::MemoryLayoutQueryKind::Layout => 3,
                    bray_bound_tree::MemoryLayoutQueryKind::Trailing => 4,
                    bray_bound_tree::MemoryLayoutQueryKind::LayoutStatus => 5,
                });
            }
            Kind::RawAllocate => self.wire.write_u32(9),
            Kind::RawBufferPush { element } => {
                self.wire.write_u32(57);
                self.ty(element)?;
            }
            Kind::RawBufferPop { element } => {
                self.wire.write_u32(58);
                self.ty(element)?;
            }
            Kind::RawBufferAllocate => self.wire.write_u32(56),
            Kind::RawDeallocate => self.wire.write_u32(10),
            Kind::Allocate => self.wire.write_u32(11),
            Kind::Deallocate => self.wire.write_u32(12),
            Kind::RawBufferCapacity => self.wire.write_u32(13),
            Kind::RawBufferInitializedCount => self.wire.write_u32(14),
            Kind::RawBufferPointer => self.wire.write_u32(15),
            Kind::RawBufferInitializedSlice => self.wire.write_u32(16),
            Kind::RawBufferInitializedSliceMut => self.wire.write_u32(17),
            Kind::RawBufferSparePointer { element } => {
                self.wire.write_u32(18);
                self.ty(element)?;
            }
            Kind::RawBufferSetInitializedCount => self.wire.write_u32(19),
            Kind::RawBufferRelease { element } => {
                self.wire.write_u32(20);
                self.ty(element)?;
            }
            Kind::RawBufferReplace { element } => {
                self.wire.write_u32(21);
                self.ty(element)?;
            }
            Kind::ByteBufferFill => self.wire.write_u32(22),
            Kind::RawBufferRelocate { element } => {
                self.wire.write_u32(23);
                self.ty(element)?;
            }
            Kind::RawBufferGrow { element } => {
                self.wire.write_u32(62);
                self.ty(element)?;
            }
            Kind::ByteBufferRead => self.wire.write_u32(24),
            Kind::SequenceLength => self.wire.write_u32(25),
            Kind::CallbackState { state } => {
                self.wire.write_u32(26);
                self.ty(state)?;
            }
            Kind::VolatileRead { pointee, address_space, kind } => {
                self.wire.write_u32(28);
                self.ty(pointee)?;

                self.wire.write_u32(match address_space {
                    bray_bound_tree::VolatileAddressSpace::Host => 0,
                    bray_bound_tree::VolatileAddressSpace::Device => 1,
                });

                self.wire.write_u32(match kind {
                    bray_bound_tree::MemoryReadKind::Copy => 0,
                    bray_bound_tree::MemoryReadKind::Move => 1,
                });
            }
            Kind::VolatileWrite { pointee, address_space } => {
                self.wire.write_u32(29);
                self.ty(pointee)?;

                self.wire.write_u32(match address_space {
                    bray_bound_tree::VolatileAddressSpace::Host => 0,
                    bray_bound_tree::VolatileAddressSpace::Device => 1,
                });
            }
            Kind::ExposeAddress { pointee } => {
                self.wire.write_u32(30);
                self.ty(pointee)?;
            }
            Kind::FromExposedAddress { pointee } => {
                self.wire.write_u32(31);
                self.ty(pointee)?;
            }
            Kind::CompareAddress { pointee, comparison } => {
                self.wire.write_u32(32);
                self.ty(pointee)?;

                self.wire.write_u32(match comparison {
                    bray_bound_tree::PointerAddressComparison::Equal => 0,
                    bray_bound_tree::PointerAddressComparison::Less => 1,
                });
            }
            Kind::Fence { compiler_only, order } => {
                self.wire.write_u32(33);
                write_bool(&mut self.wire, compiler_only);
                self.wire.write_u32(order.to_u32());
            }
            Kind::CatastrophicAbort => self.wire.write_u32(34),
            Kind::DebuggerTrap => self.wire.write_u32(35),
            Kind::UnreachableTermination => self.wire.write_u32(36),
            Kind::SpinLoopHint => self.wire.write_u32(37),
            Kind::TargetFeatureEnabled { feature } => {
                self.wire.write_u32(38);
                self.constant_value(feature)?;
            }
            Kind::InlineAssembly { inputs, output, labels, ref contract } => {
                self.inline_assembly_kind(inputs, output, labels, **contract)?
            }
            Kind::AtomicInitialize { value } => self.atomic_value_kind(40, value)?,
            Kind::AtomicLoad { value, order } => self.atomic_ordered_value_kind(41, value, order)?,
            Kind::AtomicStore { value, order } => {
                self.atomic_ordered_value_kind(42, value, order)?;
            }
            Kind::AtomicExchange { value, order } => {
                self.atomic_ordered_value_kind(43, value, order)?;
            }
            Kind::AtomicCompareExchange { value, weak, success, failure } => {
                self.atomic_compare_exchange_kind(value, weak, success, failure)?
            }
            Kind::AtomicFetch { value, kind, order } => {
                self.atomic_fetch_kind(value, kind, order)?;
            }
            Kind::AtomicWait { value, order } => {
                self.atomic_ordered_value_kind(46, value, order)?;
            }
            Kind::AtomicNotify { value, all } => self.atomic_notify_kind(value, all)?,
        }

        Ok(())
    }

    fn atomic_value_kind(&mut self, tag: u32, value: TypeId) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        self.wire.write_u32(tag);

        self.ty(value)
    }

    fn atomic_ordered_value_kind(
        &mut self,
        tag: u32,
        value: TypeId,
        order: bray_bound_tree::MemoryOrder,
    ) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        self.atomic_value_kind(tag, value)?;
        self.atomic_order(order);

        Ok(())
    }

    fn atomic_compare_exchange_kind(
        &mut self,
        value: TypeId,
        weak: bool,
        success: bray_bound_tree::MemoryOrder,
        failure: bray_bound_tree::MemoryOrder,
    ) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        self.atomic_value_kind(44, value)?;
        write_bool(&mut self.wire, weak);
        self.atomic_order(success);
        self.atomic_order(failure);

        Ok(())
    }

    fn atomic_fetch_kind(
        &mut self,
        value: TypeId,
        kind: bray_bound_tree::AtomicFetchKind,
        order: bray_bound_tree::MemoryOrder,
    ) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        self.atomic_value_kind(45, value)?;

        self.wire.write_u32(match kind {
            bray_bound_tree::AtomicFetchKind::Add => 0,
            bray_bound_tree::AtomicFetchKind::Subtract => 1,
            bray_bound_tree::AtomicFetchKind::And => 2,
            bray_bound_tree::AtomicFetchKind::Or => 3,
            bray_bound_tree::AtomicFetchKind::Xor => 4,
        });

        self.atomic_order(order);

        Ok(())
    }

    fn atomic_notify_kind(&mut self, value: TypeId, all: bool) -> Result<(), ExecutableTemplateEncodeError<C::Error>> {
        self.atomic_value_kind(47, value)?;
        write_bool(&mut self.wire, all);

        Ok(())
    }

    fn atomic_order(&mut self, order: bray_bound_tree::MemoryOrder) {
        self.wire.write_u32(order.to_u32());
    }

    fn memory_address_kind(&mut self, kind: bray_bound_tree::MemoryAddressKind) {
        self.wire.write_u32(match kind {
            bray_bound_tree::MemoryAddressKind::Shared => 0,
            bray_bound_tree::MemoryAddressKind::Mutable => 1,
        });
    }
}
