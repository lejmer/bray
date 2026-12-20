use bray_bound_tree::{CheckedMemoryOperationKind, InlineAssemblyContract, MemoryOrder};
use bray_ir::MirMemoryOperation;

use crate::{ExecutableTemplateField, ImportedSemantics, InterfaceMalformedCause, InterfaceSymbolResolver};

use super::super::support::{broken_rule, malformed, read_bool, read_u32, unknown_tag};
use super::unit::{Decoder, ExecutableTemplateDecodeError};
use bray_diagnostics::DiagnosticExecutableTemplateRule as Rule;
use bray_diagnostics::DiagnosticInterfaceSemanticSubject as Subject;

impl<R: InterfaceSymbolResolver> Decoder<'_, '_, R> {
    pub(super) fn memory_operation(&mut self) -> Result<MirMemoryOperation, ExecutableTemplateDecodeError> {
        let kind = self.memory_kind()?;
        let operands = self.operands()?;
        let type_count = self.count(ExecutableTemplateField::OperandTypeCount)?;
        let mut operand_types = self.items(type_count)?;

        for _ in 0..type_count {
            operand_types.push(self.ty()?);
        }

        let field = ExecutableTemplateField::MemoryResultType;

        let result_type = match read_u32(&mut self.reader, field)? {
            0 => None,
            1 => Some(self.ty()?),
            other => return Err(unknown_tag(field, other)),
        };

        validate_decoded_protected_memory_types(&kind, &operand_types, result_type, self.semantics)?;

        validate_decoded_atomic_result(&kind, result_type, self.semantics)?;

        let operation = MirMemoryOperation::new(kind, operands, operand_types, result_type)
            .with_inline_assembly_symbols(self.callable_references()?);

        Ok(operation)
    }

    fn memory_kind(&mut self) -> Result<CheckedMemoryOperationKind, ExecutableTemplateDecodeError> {
        use bray_bound_tree::CheckedMemoryOperationKind as Kind;

        let field = ExecutableTemplateField::MemoryOperation;

        match read_u32(&mut self.reader, field)? {
            59 => Ok(Kind::UninitFrom { element: self.ty()? }),
            48 => Ok(Kind::UninitNew { element: self.ty()? }),
            49 => Ok(Kind::UninitPointer {
                kind: self.memory_address_kind()?,
                element: self.ty()?,
            }),
            50 => Ok(Kind::UninitWrite { element: self.ty()? }),
            51 => Ok(Kind::UninitAssumeInitialized { element: self.ty()? }),
            52 => Ok(Kind::UninitMove { element: self.ty()? }),
            53 => Ok(Kind::BorrowFrom {
                kind: self.memory_address_kind()?,
                pointee: self.ty()?,
            }),
            61 => Ok(Kind::BorrowRangeFrom {
                kind: self.memory_address_kind()?,
                element: self.ty()?,
            }),
            0 => Ok(Kind::Address {
                kind: self.memory_address_kind()?,
                pointee: self.ty()?,
            }),
            1 => Ok(Kind::Null { pointee: self.ty()? }),
            2 => Ok(Kind::IsNull { pointee: self.ty()? }),
            60 => Ok(Kind::ByteAddress { pointee: self.ty()? }),
            3 => Ok(Kind::Offset {
                unit: match read_u32(&mut self.reader, ExecutableTemplateField::MemoryOffsetUnit)? {
                    0 => bray_bound_tree::MemoryOffsetUnit::Element,
                    1 => bray_bound_tree::MemoryOffsetUnit::Byte,
                    other => return Err(unknown_tag(ExecutableTemplateField::MemoryOffsetUnit, other)),
                },
                pointee: self.ty()?,
            }),
            4 => Ok(Kind::Reinterpret { source: self.ty()?, target: self.ty()? }),
            54 => Ok(Kind::CallableFromPointer { callable: self.ty()? }),
            55 => Ok(Kind::PointerFromCallable { callable: self.ty()? }),
            5 => Ok(Kind::Read {
                pointee: self.ty()?,
                kind: match read_u32(&mut self.reader, ExecutableTemplateField::MemoryReadKind)? {
                    0 => bray_bound_tree::MemoryReadKind::Copy,
                    1 => bray_bound_tree::MemoryReadKind::Move,
                    other => return Err(unknown_tag(ExecutableTemplateField::MemoryReadKind, other)),
                },
            }),
            6 => Ok(Kind::Write { pointee: self.ty()? }),
            7 => Ok(Kind::Copy {
                pointee: self.ty()?,
                kind: match read_u32(&mut self.reader, ExecutableTemplateField::MemoryCopyKind)? {
                    0 => bray_bound_tree::MemoryCopyKind::NonOverlapping,
                    1 => bray_bound_tree::MemoryCopyKind::Overlapping,
                    other => return Err(unknown_tag(ExecutableTemplateField::MemoryCopyKind, other)),
                },
            }),
            8 => Ok(Kind::LayoutQuery {
                ty: self.ty()?,
                kind: match read_u32(&mut self.reader, ExecutableTemplateField::MemoryLayoutQuery)? {
                    0 => bray_bound_tree::MemoryLayoutQueryKind::Size,
                    1 => bray_bound_tree::MemoryLayoutQueryKind::Alignment,
                    2 => bray_bound_tree::MemoryLayoutQueryKind::Stride,
                    3 => bray_bound_tree::MemoryLayoutQueryKind::Layout,
                    4 => bray_bound_tree::MemoryLayoutQueryKind::Trailing,
                    5 => bray_bound_tree::MemoryLayoutQueryKind::LayoutStatus,
                    other => return Err(unknown_tag(ExecutableTemplateField::MemoryLayoutQuery, other)),
                },
            }),
            9 => Ok(Kind::RawAllocate),
            57 => Ok(Kind::RawBufferPush { element: self.ty()? }),
            58 => Ok(Kind::RawBufferPop { element: self.ty()? }),
            56 => Ok(Kind::RawBufferAllocate),
            10 => Ok(Kind::RawDeallocate),
            11 => Ok(Kind::Allocate),
            12 => Ok(Kind::Deallocate),
            13 => Ok(Kind::RawBufferCapacity),
            14 => Ok(Kind::RawBufferInitializedCount),
            15 => Ok(Kind::RawBufferPointer),
            16 => Ok(Kind::RawBufferInitializedSlice),
            17 => Ok(Kind::RawBufferInitializedSliceMut),
            18 => Ok(Kind::RawBufferSparePointer { element: self.ty()? }),
            19 => Ok(Kind::RawBufferSetInitializedCount),
            20 => Ok(Kind::RawBufferRelease { element: self.ty()? }),
            21 => Ok(Kind::RawBufferReplace { element: self.ty()? }),
            22 => Ok(Kind::ByteBufferFill),
            23 => Ok(Kind::RawBufferRelocate { element: self.ty()? }),
            24 => Ok(Kind::ByteBufferRead),
            25 => Ok(Kind::SequenceLength),
            26 => Ok(Kind::CallbackState { state: self.ty()? }),
            28 => Ok(Kind::VolatileRead {
                pointee: self.ty()?,
                address_space: match read_u32(&mut self.reader, ExecutableTemplateField::VolatileAddressSpace)? {
                    0 => bray_bound_tree::VolatileAddressSpace::Host,
                    1 => bray_bound_tree::VolatileAddressSpace::Device,
                    other => return Err(unknown_tag(ExecutableTemplateField::VolatileAddressSpace, other)),
                },
                kind: match read_u32(&mut self.reader, ExecutableTemplateField::MemoryReadKind)? {
                    0 => bray_bound_tree::MemoryReadKind::Copy,
                    1 => bray_bound_tree::MemoryReadKind::Move,
                    other => return Err(unknown_tag(ExecutableTemplateField::MemoryReadKind, other)),
                },
            }),
            29 => Ok(Kind::VolatileWrite {
                pointee: self.ty()?,
                address_space: match read_u32(&mut self.reader, ExecutableTemplateField::VolatileAddressSpace)? {
                    0 => bray_bound_tree::VolatileAddressSpace::Host,
                    1 => bray_bound_tree::VolatileAddressSpace::Device,
                    other => return Err(unknown_tag(ExecutableTemplateField::VolatileAddressSpace, other)),
                },
            }),
            30 => Ok(Kind::ExposeAddress { pointee: self.ty()? }),
            31 => Ok(Kind::FromExposedAddress { pointee: self.ty()? }),
            32 => Ok(Kind::CompareAddress {
                pointee: self.ty()?,
                comparison: match read_u32(&mut self.reader, ExecutableTemplateField::PointerAddressComparison)? {
                    0 => bray_bound_tree::PointerAddressComparison::Equal,
                    1 => bray_bound_tree::PointerAddressComparison::Less,
                    other => return Err(unknown_tag(ExecutableTemplateField::PointerAddressComparison, other)),
                },
            }),
            33 => {
                let compiler_only = read_bool(&mut self.reader, ExecutableTemplateField::FenceCompilerOnly)?;

                let order = self.atomic_order()?;

                if !order.valid_for_fence() {
                    return Err(malformed(InterfaceMalformedCause::Unsupported {
                        field: ExecutableTemplateField::FenceOrder.into(),
                    }));
                }

                Ok(Kind::Fence { compiler_only, order })
            }
            34 => Ok(Kind::CatastrophicAbort),
            35 => Ok(Kind::DebuggerTrap),
            36 => Ok(Kind::UnreachableTermination),
            37 => Ok(Kind::SpinLoopHint),
            38 => Ok(Kind::TargetFeatureEnabled { feature: self.constant_value()? }),
            39 => {
                let inputs = self.ty()?;

                let field = ExecutableTemplateField::InlineAssemblyOutput;

                let output = match read_u32(&mut self.reader, field)? {
                    0 => None,
                    1 => Some(self.ty()?),
                    other => return Err(unknown_tag(field, other)),
                };

                let field = ExecutableTemplateField::InlineAssemblyLabels;

                let labels = match read_u32(&mut self.reader, field)? {
                    0 => None,
                    1 => Some(self.ty()?),
                    other => return Err(unknown_tag(field, other)),
                };

                let contract = self.inline_assembly_contract(output.is_some())?;

                self.validate_inline_assembly_types(inputs, output, labels, contract)?;
                self.charge_items::<InlineAssemblyContract>(1)?;

                Ok(Kind::InlineAssembly { inputs, output, labels, contract: contract.into() })
            }
            40 => Ok(Kind::AtomicInitialize { value: self.ty()? }),
            41 => Ok(Kind::AtomicLoad { value: self.ty()?, order: self.atomic_order()? }),
            42 => Ok(Kind::AtomicStore { value: self.ty()?, order: self.atomic_order()? }),
            43 => Ok(Kind::AtomicExchange { value: self.ty()?, order: self.atomic_order()? }),
            44 => Ok(Kind::AtomicCompareExchange {
                value: self.ty()?,
                weak: read_bool(&mut self.reader, ExecutableTemplateField::AtomicCompareExchangeWeak)?,
                success: self.atomic_order()?,
                failure: self.atomic_order()?,
            }),
            45 => Ok(Kind::AtomicFetch {
                value: self.ty()?,
                kind: match read_u32(&mut self.reader, ExecutableTemplateField::AtomicFetchKind)? {
                    0 => bray_bound_tree::AtomicFetchKind::Add,
                    1 => bray_bound_tree::AtomicFetchKind::Subtract,
                    2 => bray_bound_tree::AtomicFetchKind::And,
                    3 => bray_bound_tree::AtomicFetchKind::Or,
                    4 => bray_bound_tree::AtomicFetchKind::Xor,
                    other => return Err(unknown_tag(ExecutableTemplateField::AtomicFetchKind, other)),
                },
                order: self.atomic_order()?,
            }),
            46 => Ok(Kind::AtomicWait { value: self.ty()?, order: self.atomic_order()? }),
            47 => Ok(Kind::AtomicNotify {
                value: self.ty()?,
                all: read_bool(&mut self.reader, ExecutableTemplateField::AtomicNotifyAll)?,
            }),
            other => Err(unknown_tag(field, other)),
        }
    }

    fn atomic_order(&mut self) -> Result<MemoryOrder, ExecutableTemplateDecodeError> {
        let raw = read_u32(&mut self.reader, ExecutableTemplateField::MemoryOrder)?;

        MemoryOrder::from_u64(u64::from(raw)).ok_or_else(|| unknown_tag(ExecutableTemplateField::MemoryOrder, raw))
    }

    fn memory_address_kind(&mut self) -> Result<bray_bound_tree::MemoryAddressKind, ExecutableTemplateDecodeError> {
        let field = ExecutableTemplateField::MemoryAddressKind;

        match read_u32(&mut self.reader, field)? {
            0 => Ok(bray_bound_tree::MemoryAddressKind::Shared),
            1 => Ok(bray_bound_tree::MemoryAddressKind::Mutable),
            other => Err(unknown_tag(field, other)),
        }
    }
}

fn validate_decoded_protected_memory_types(
    kind: &CheckedMemoryOperationKind,
    operands: &[bray_symbols::TypeId],
    result: Option<bray_symbols::TypeId>,
    semantics: &ImportedSemantics,
) -> Result<(), ExecutableTemplateDecodeError> {
    let uninit = compiler_known_key("Uninit");
    let data_pointer = compiler_known_key("DataPointer");

    check_protected_memory_types(
        kind,
        operands,
        result,
        |ty, wrapper| {
            let expected = match wrapper {
                ProtectedMemoryWrapper::Uninit => &uninit,
                ProtectedMemoryWrapper::DataPointer => &data_pointer,
            };

            semantics.compiler_known_type_argument(ty, expected)
        },
        |ty, kind| semantics.borrow_target(ty, kind),
    )
}

#[derive(Clone, Copy)]
enum ProtectedMemoryWrapper {
    Uninit,
    DataPointer,
}

/// Checks the operand types and then the result type of a protected memory operation.
///
/// Unit validation reports an operand type count other than the kind takes, so this check leaves that shape to it.
fn check_protected_memory_types(
    kind: &CheckedMemoryOperationKind,
    operands: &[bray_symbols::TypeId],
    result: Option<bray_symbols::TypeId>,
    mut wrapper_argument: impl FnMut(bray_symbols::TypeId, ProtectedMemoryWrapper) -> Option<bray_symbols::TypeId>,
    mut borrow_target: impl FnMut(bray_symbols::TypeId, bray_symbols::BorrowKind) -> Option<bray_symbols::TypeId>,
) -> Result<(), ExecutableTemplateDecodeError> {
    use bray_bound_tree::CheckedMemoryOperationKind as Kind;
    use bray_symbols::BorrowKind;

    let operand = |position: u32, holds: bool| {
        if holds {
            Ok(())
        } else {
            Err(broken_rule::<ExecutableTemplateDecodeError>(
                Rule::ProtectedMemoryOperandType,
                Some(Subject::Operand(position)),
            ))
        }
    };

    let result = |holds: &mut dyn FnMut(bray_symbols::TypeId) -> bool| match result {
        None => Err(malformed(InterfaceMalformedCause::Missing {
            field: ExecutableTemplateField::MemoryResultType.into(),
        })),
        Some(result) if holds(result) => Ok(()),
        Some(_) => Err(broken_rule(Rule::ProtectedMemoryResultType, None)),
    };

    match (kind, operands) {
        (&Kind::UninitFrom { element }, &[value]) => {
            operand(0, value == element)?;

            result(&mut |ty| wrapper_argument(ty, ProtectedMemoryWrapper::Uninit) == Some(element))
        }
        (&Kind::UninitNew { element }, []) => {
            result(&mut |ty| wrapper_argument(ty, ProtectedMemoryWrapper::Uninit) == Some(element))
        }
        (&Kind::UninitPointer { kind, element }, &[storage]) => {
            operand(
                0,
                borrow_target(storage, address_borrow_kind(kind))
                    .and_then(|storage| wrapper_argument(storage, ProtectedMemoryWrapper::Uninit))
                    == Some(element),
            )?;

            result(&mut |ty| wrapper_argument(ty, ProtectedMemoryWrapper::DataPointer) == Some(element))
        }
        (&Kind::UninitWrite { element }, &[storage, value]) => {
            operand(
                0,
                borrow_target(storage, BorrowKind::Mutable)
                    .and_then(|storage| wrapper_argument(storage, ProtectedMemoryWrapper::Uninit))
                    == Some(element),
            )?;

            operand(1, value == element)?;

            result(&mut |ty| borrow_target(ty, BorrowKind::Mutable) == Some(element))
        }
        (&Kind::UninitAssumeInitialized { element }, &[storage]) => {
            operand(0, wrapper_argument(storage, ProtectedMemoryWrapper::Uninit) == Some(element))?;

            result(&mut |ty| ty == element)
        }
        (&Kind::UninitMove { element }, &[storage]) => {
            operand(
                0,
                borrow_target(storage, BorrowKind::Mutable)
                    .and_then(|storage| wrapper_argument(storage, ProtectedMemoryWrapper::Uninit))
                    == Some(element),
            )?;

            result(&mut |ty| ty == element)
        }
        (&Kind::BorrowFrom { kind, pointee }, &[authority, pointer]) => {
            let borrow = address_borrow_kind(kind);

            // A raw place is borrowed under a shared borrow of the pointer, whatever kind of borrow it makes.
            operand(
                0,
                borrow_target(authority, BorrowKind::Shared).is_some() || borrow_target(authority, borrow).is_some(),
            )?;

            operand(
                1,
                wrapper_argument(pointer, ProtectedMemoryWrapper::DataPointer) == Some(pointee),
            )?;

            result(&mut |ty| borrow_target(ty, borrow) == Some(pointee))
        }
        (&Kind::BorrowRangeFrom { kind, element }, &[authority, pointer, _, _]) => {
            let borrow = address_borrow_kind(kind);

            operand(0, borrow_target(authority, BorrowKind::Shared).is_some())?;

            operand(
                1,
                wrapper_argument(pointer, ProtectedMemoryWrapper::DataPointer) == Some(element),
            )?;

            result(&mut |ty| borrow_target(ty, borrow).is_some())
        }
        _ => Ok(()),
    }
}

const fn address_borrow_kind(kind: bray_bound_tree::MemoryAddressKind) -> bray_symbols::BorrowKind {
    match kind {
        bray_bound_tree::MemoryAddressKind::Shared => bray_symbols::BorrowKind::Shared,
        bray_bound_tree::MemoryAddressKind::Mutable => bray_symbols::BorrowKind::Mutable,
    }
}

fn validate_decoded_atomic_result(
    kind: &CheckedMemoryOperationKind,
    result: Option<bray_symbols::TypeId>,
    semantics: &ImportedSemantics,
) -> Result<(), ExecutableTemplateDecodeError> {
    let CheckedMemoryOperationKind::AtomicCompareExchange { value, .. } = kind else {
        return Ok(());
    };

    let result = result.ok_or_else(|| {
        malformed::<ExecutableTemplateDecodeError>(InterfaceMalformedCause::Missing {
            field: ExecutableTemplateField::AtomicCompareExchangeResult.into(),
        })
    })?;

    let elements = semantics
        .tuple_element_types(result)
        .ok_or_else(|| broken_rule::<ExecutableTemplateDecodeError>(Rule::CompareExchangeResultNotTuple, None))?;

    let boolean = compiler_known_key("Bool");

    check_compare_exchange_result_elements(*value, &elements, |ty| semantics.is_compiler_known_type(ty, &boolean))
        .map_err(|rule| broken_rule(rule, None))
}

pub(super) fn validate_decoded_nullable_query_types(
    operand_type: bray_symbols::TypeId,
    nullable_type: bray_symbols::TypeId,
    result_type: bray_symbols::TypeId,
    semantics: &ImportedSemantics,
) -> Result<(), ExecutableTemplateDecodeError> {
    let boolean = compiler_known_key("Bool");

    check_nullable_query_types(
        operand_type,
        nullable_type,
        result_type,
        |ty| semantics.nullable_element_type(ty),
        |ty| semantics.is_compiler_known_type(ty, &boolean),
        |ty, kind| semantics.borrow_target(ty, kind),
    )
    .map_err(|rule| broken_rule(rule, None))
}

/// Checks the queried type, the result type and the operand type of a nullable query, in that order.
fn check_nullable_query_types(
    operand_type: bray_symbols::TypeId,
    nullable_type: bray_symbols::TypeId,
    result_type: bray_symbols::TypeId,
    mut nullable_element: impl FnMut(bray_symbols::TypeId) -> Option<bray_symbols::TypeId>,
    is_boolean: impl FnOnce(bray_symbols::TypeId) -> bool,
    mut borrow_target: impl FnMut(bray_symbols::TypeId, bray_symbols::BorrowKind) -> Option<bray_symbols::TypeId>,
) -> Result<(), Rule> {
    if nullable_element(nullable_type).is_none() {
        return Err(Rule::NullableQueryTypeNotNullable);
    }

    if !is_boolean(result_type) {
        return Err(Rule::NullableQueryResultNotBoolean);
    }

    if operand_type != nullable_type
        && borrow_target(operand_type, bray_symbols::BorrowKind::Shared) != Some(nullable_type)
    {
        return Err(Rule::NullableQueryOperandType);
    }

    Ok(())
}

/// Checks that a compare-exchange result holds the exchanged value and a Boolean, in that order.
fn check_compare_exchange_result_elements(
    value: bray_symbols::TypeId,
    elements: &[bray_symbols::TypeId],
    is_boolean: impl FnOnce(bray_symbols::TypeId) -> bool,
) -> Result<(), Rule> {
    let [actual, boolean] = elements else {
        return Err(Rule::CompareExchangeResultArity);
    };

    if *actual != value {
        return Err(Rule::CompareExchangeResultValue);
    }

    if !is_boolean(*boolean) {
        return Err(Rule::CompareExchangeResultFlag);
    }

    Ok(())
}

fn compiler_known_key(name: &str) -> bray_compiler_known::CompilerKnownDeclarationKey {
    bray_compiler_known::CompilerKnownDeclarationKey::try_new(name)
        .unwrap_or_else(|| panic!("compiler-known declaration key `{name}` is a valid literal"))
}

#[cfg(test)]
mod tests {
    use bray_bound_tree::{CheckedMemoryOperationKind, MemoryAddressKind};
    use bray_symbols::{BorrowKind, SemanticValueStore, TypeData, TypeId};

    use bray_diagnostics::DiagnosticInterfaceSemanticSubject as Subject;

    use super::super::super::support::{broken_rule, malformed};
    use super::super::unit::ExecutableTemplateDecodeError;
    use super::{
        ProtectedMemoryWrapper, Rule, check_compare_exchange_result_elements, check_nullable_query_types,
        check_protected_memory_types,
    };
    use crate::{ExecutableTemplateField, InterfaceMalformedCause};

    #[derive(Clone, Copy)]
    struct ProtectedTypeFixture {
        element: TypeId,
        other: TypeId,
        uninit: TypeId,
        pointer: TypeId,
        shared_storage: TypeId,
        mutable_storage: TypeId,
        shared_authority: TypeId,
        mutable_authority: TypeId,
        shared_result: TypeId,
        mutable_result: TypeId,
    }

    impl ProtectedTypeFixture {
        fn check(
            self,
            kind: CheckedMemoryOperationKind,
            operands: &[TypeId],
            result: Option<TypeId>,
        ) -> Result<(), ExecutableTemplateDecodeError> {
            check_protected_memory_types(
                &kind,
                operands,
                result,
                |ty, wrapper| match (ty, wrapper) {
                    (ty, ProtectedMemoryWrapper::Uninit) if ty == self.uninit => Some(self.element),
                    (ty, ProtectedMemoryWrapper::DataPointer) if ty == self.pointer => Some(self.element),
                    _ => None,
                },
                |ty, kind| match (ty, kind) {
                    (ty, BorrowKind::Shared) if ty == self.shared_storage => Some(self.uninit),
                    (ty, BorrowKind::Mutable) if ty == self.mutable_storage => Some(self.uninit),
                    (ty, BorrowKind::Shared) if ty == self.shared_authority => Some(self.other),
                    (ty, BorrowKind::Mutable) if ty == self.mutable_authority => Some(self.other),
                    (ty, BorrowKind::Shared) if ty == self.shared_result => Some(self.element),
                    (ty, BorrowKind::Mutable) if ty == self.mutable_result => Some(self.element),
                    _ => None,
                },
            )
        }
    }

    #[test]
    fn malformed_protected_memory_shapes_are_rejected_before_mir() {
        let fixture = protected_type_fixture();
        let element = fixture.element;

        let valid = [
            (
                CheckedMemoryOperationKind::UninitNew { element },
                Vec::new(),
                Some(fixture.uninit),
            ),
            (
                CheckedMemoryOperationKind::UninitPointer { kind: MemoryAddressKind::Shared, element },
                vec![fixture.shared_storage],
                Some(fixture.pointer),
            ),
            (
                CheckedMemoryOperationKind::UninitPointer { kind: MemoryAddressKind::Mutable, element },
                vec![fixture.mutable_storage],
                Some(fixture.pointer),
            ),
            (
                CheckedMemoryOperationKind::UninitWrite { element },
                vec![fixture.mutable_storage, element],
                Some(fixture.mutable_result),
            ),
            (
                CheckedMemoryOperationKind::UninitAssumeInitialized { element },
                vec![fixture.uninit],
                Some(element),
            ),
            (
                CheckedMemoryOperationKind::UninitMove { element },
                vec![fixture.mutable_storage],
                Some(element),
            ),
            (
                CheckedMemoryOperationKind::BorrowFrom { kind: MemoryAddressKind::Shared, pointee: element },
                vec![fixture.shared_authority, fixture.pointer],
                Some(fixture.shared_result),
            ),
            (
                CheckedMemoryOperationKind::BorrowFrom { kind: MemoryAddressKind::Mutable, pointee: element },
                vec![fixture.mutable_authority, fixture.pointer],
                Some(fixture.mutable_result),
            ),
            (
                CheckedMemoryOperationKind::UninitFrom { element },
                vec![element],
                Some(fixture.uninit),
            ),
        ];

        for (kind, operands, result) in &valid {
            assert_eq!(fixture.check(kind.clone(), operands, *result), Ok(()));
        }

        let operand = |position| broken_rule(Rule::ProtectedMemoryOperandType, Some(Subject::Operand(position)));
        let result_type = || broken_rule(Rule::ProtectedMemoryResultType, None);

        let malformed: [(
            CheckedMemoryOperationKind,
            Vec<TypeId>,
            Option<TypeId>,
            ExecutableTemplateDecodeError,
        ); 11] = [
            (valid[0].0.clone(), Vec::new(), Some(fixture.other), result_type()),
            (valid[1].0.clone(), vec![fixture.mutable_storage], valid[1].2, operand(0)),
            (valid[2].0.clone(), vec![fixture.shared_storage], valid[2].2, operand(0)),
            (
                valid[3].0.clone(),
                vec![fixture.mutable_storage, fixture.other],
                valid[3].2,
                operand(1),
            ),
            (valid[4].0.clone(), vec![fixture.other], valid[4].2, operand(0)),
            (valid[5].0.clone(), vec![fixture.shared_storage], valid[5].2, operand(0)),
            (
                valid[6].0.clone(),
                vec![fixture.mutable_authority, fixture.pointer],
                valid[6].2,
                operand(0),
            ),
            (
                valid[7].0.clone(),
                vec![fixture.mutable_authority, fixture.pointer],
                Some(fixture.shared_result),
                result_type(),
            ),
            (valid[8].0.clone(), vec![fixture.other], valid[8].2, operand(0)),
            (valid[8].0.clone(), vec![element], Some(element), result_type()),
            (
                valid[8].0.clone(),
                vec![element],
                None,
                malformed(InterfaceMalformedCause::Missing {
                    field: ExecutableTemplateField::MemoryResultType.into(),
                }),
            ),
        ];

        for (kind, operands, result, error) in malformed {
            assert_eq!(fixture.check(kind, &operands, result), Err(error));
        }

        // Unit validation reports an operand type count other than the kind takes.
        assert_eq!(fixture.check(valid[8].0.clone(), &[], valid[8].2), Ok(()));
    }

    fn protected_type_fixture() -> ProtectedTypeFixture {
        let values = SemanticValueStore::try_new()
            .unwrap_or_else(|error| panic!("test semantic values must be available: {error:?}"));

        let intern = |data| {
            values
                .intern_type(data)
                .unwrap_or_else(|error| panic!("test protected type must intern: {error:?}"))
        };

        let element = intern(TypeData::Error);
        let other = intern(TypeData::tuple([]));
        let uninit = intern(TypeData::tuple([element]));
        let pointer = intern(TypeData::Nullable(element));

        let shared_storage = intern(TypeData::Borrow { kind: BorrowKind::Shared, target: uninit });

        let mutable_storage = intern(TypeData::Borrow { kind: BorrowKind::Mutable, target: uninit });

        let shared_authority = intern(TypeData::Borrow { kind: BorrowKind::Shared, target: other });

        let mutable_authority = intern(TypeData::Borrow { kind: BorrowKind::Mutable, target: other });

        let shared_result = intern(TypeData::Borrow { kind: BorrowKind::Shared, target: element });

        let mutable_result = intern(TypeData::Borrow { kind: BorrowKind::Mutable, target: element });

        ProtectedTypeFixture {
            element,
            other,
            uninit,
            pointer,
            shared_storage,
            mutable_storage,
            shared_authority,
            mutable_authority,
            shared_result,
            mutable_result,
        }
    }

    #[test]
    fn imported_atomic_compare_exchange_requires_exact_value_boolean_result_tuple() {
        let values = SemanticValueStore::try_new()
            .unwrap_or_else(|error| panic!("test semantic values must be available: {error:?}"));

        let value = values
            .intern_type(TypeData::Error)
            .unwrap_or_else(|error| panic!("test atomic value type must intern: {error:?}"));

        let boolean = values
            .intern_type(TypeData::tuple([]))
            .unwrap_or_else(|error| panic!("test Boolean marker type must intern: {error:?}"));

        let other = values
            .intern_type(TypeData::tuple([value]))
            .unwrap_or_else(|error| panic!("test mismatched type must intern: {error:?}"));

        let is_boolean = |candidate| candidate == boolean;

        let check = |elements: &[TypeId]| check_compare_exchange_result_elements(value, elements, is_boolean);

        assert_eq!(check(&[value, boolean]), Ok(()));
        assert_eq!(check(&[other, boolean]), Err(Rule::CompareExchangeResultValue));
        assert_eq!(check(&[value, other]), Err(Rule::CompareExchangeResultFlag));
        assert_eq!(check(&[value]), Err(Rule::CompareExchangeResultArity));
    }

    #[test]
    fn imported_nullable_queries_require_exact_nullable_borrow_and_boolean_types() {
        let values = SemanticValueStore::try_new()
            .unwrap_or_else(|error| panic!("test semantic values must be available: {error:?}"));

        let element = values
            .intern_type(TypeData::Error)
            .unwrap_or_else(|error| panic!("test nullable element must intern: {error:?}"));

        let nullable = values
            .intern_type(TypeData::Nullable(element))
            .unwrap_or_else(|error| panic!("test nullable type must intern: {error:?}"));

        let boolean = values
            .intern_type(TypeData::tuple([]))
            .unwrap_or_else(|error| panic!("test Boolean marker type must intern: {error:?}"));

        let other = values
            .intern_type(TypeData::tuple([element]))
            .unwrap_or_else(|error| panic!("test mismatched type must intern: {error:?}"));

        let shared = values
            .intern_type(TypeData::Borrow { kind: BorrowKind::Shared, target: nullable })
            .unwrap_or_else(|error| panic!("test shared borrow must intern: {error:?}"));

        let mutable = values
            .intern_type(TypeData::Borrow { kind: BorrowKind::Mutable, target: nullable })
            .unwrap_or_else(|error| panic!("test mutable borrow must intern: {error:?}"));

        let check = |operand, nullable_type, result| {
            check_nullable_query_types(
                operand,
                nullable_type,
                result,
                |ty| (ty == nullable).then_some(element),
                |ty| ty == boolean,
                |ty, kind| match (ty, kind) {
                    (candidate, BorrowKind::Shared) if candidate == shared => Some(nullable),
                    (candidate, BorrowKind::Mutable) if candidate == mutable => Some(nullable),
                    _ => None,
                },
            )
        };

        assert_eq!(check(nullable, nullable, boolean), Ok(()));
        assert_eq!(check(shared, nullable, boolean), Ok(()));
        assert_eq!(check(mutable, nullable, boolean), Err(Rule::NullableQueryOperandType));
        assert_eq!(check(shared, other, boolean), Err(Rule::NullableQueryTypeNotNullable));
        assert_eq!(check(shared, nullable, other), Err(Rule::NullableQueryResultNotBoolean));
    }
}
