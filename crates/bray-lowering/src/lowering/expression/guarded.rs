use bray_bound_tree::{
    BoundExpressionId, CheckedMemoryOperationKind, ConstructionInputId, ConstructionTarget, MemoryAddressKind,
    SelectedArgument, SelectedCall,
};
use bray_compiler_known::{CompilerKnownDeclarationKey, ImplementationHook};
use bray_ir::{
    MirBlockId, MirConstruction, MirConstructionInput, MirFieldReference, MirMemoryOperation, MirOperationKind,
    MirProjectionKind, MirSourceAnchor,
};
use bray_symbols::{BorrowKind, NamedTypeSymbolId, StructFieldSymbolId, TypeData};

use super::super::LoweringError;
use super::super::block::LoweredExpression;
use super::super::lowerer::Lowerer;

impl Lowerer<'_> {
    /// Lowers `guarded` to the construction of guarded storage, and `guarded_address` to the address of its content.
    pub(super) fn lower_guarded_call(
        &mut self,
        expression: BoundExpressionId,
        current: MirBlockId,
        source: MirSourceAnchor,
        selection: &SelectedCall,
    ) -> Result<Option<LoweredExpression>, LoweringError> {
        let hook = match selection.implementation_hook() {
            Some(hook @ (ImplementationHook::GuardedNew | ImplementationHook::GuardedAddress)) => hook,
            _ => return Ok(None),
        };

        let [argument @ SelectedArgument::Explicit { .. }] = selection.arguments() else {
            panic!("a guarded storage call retains its one explicit input");
        };

        let lowered = self.lower_selected_argument_input(expression, argument, current, &source)?;

        let Some(current) = lowered.block else {
            return Ok(Some(lowered));
        };

        let input = lowered.value.expect("a guarded storage call retains its staged input");
        let content = self.guarded_content();
        let result_type = self.expression_type(expression);

        let result = if hook == ImplementationHook::GuardedNew {
            let TypeData::Named {
                definition: NamedTypeSymbolId::Struct(definition), ..
            } = *self.input.semantic_values().type_data(result_type)
            else {
                panic!("guarded storage is a compiler-known struct, found {result_type:?}");
            };

            let construction = MirConstruction::new(
                ConstructionTarget::Struct(definition),
                [MirConstructionInput::new(
                    ConstructionInputId::StructField(content),
                    0,
                    input,
                )],
            );

            self.push_typed_value_operation(
                expression,
                current,
                source.clone(),
                MirOperationKind::Construct(construction),
                result_type,
            )?
        } else {
            let storage_borrow = self.builder.operand_type(&input);

            let TypeData::Borrow { target: storage, .. } = *self.input.semantic_values().type_data(storage_borrow)
            else {
                panic!("guarded_address takes a borrow of guarded storage, found {storage_borrow:?}");
            };

            let [pointee] = self.named_type_arguments(storage)[..] else {
                panic!("guarded storage has one type argument, found {storage:?}");
            };

            let borrowed = self.materialize_synthetic_place(current, source.clone(), input, storage_borrow)?;

            let place = borrowed
                .project(MirProjectionKind::Dereference, storage)
                .project(MirProjectionKind::Field(MirFieldReference::Struct(content)), pointee);

            let kind = BorrowKind::Shared;

            let content_borrow = self
                .input
                .semantic_values()
                .intern_type(TypeData::Borrow { kind, target: pointee })?;

            let reborrow = self.push_typed_value_operation(
                expression,
                current,
                source.clone(),
                MirOperationKind::Borrow { kind, place },
                content_borrow,
            )?;

            let address = MirMemoryOperation::new(
                CheckedMemoryOperationKind::Address { kind: MemoryAddressKind::Shared, pointee },
                [reborrow],
                [content_borrow],
                Some(result_type),
            );

            self.push_typed_value_operation(
                expression,
                current,
                source.clone(),
                MirOperationKind::Memory(Box::new(address)),
                result_type,
            )?
        };

        Ok(Some(LoweredExpression::continuing(current, Some(result), source)))
    }

    /// Returns the field that holds the content of guarded storage.
    fn guarded_content(&self) -> StructFieldSymbolId {
        let key = CompilerKnownDeclarationKey::try_new("GuardedValue").expect("guarded content has a catalog key");

        self.input
            .available_compiler_known_symbols()
            .declaration_symbol(&key)
            .expect("a call that uses guarded storage has its content field")
    }
}
