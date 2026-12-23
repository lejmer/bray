use super::super::core::UnitTranslator;
use super::super::support::{extract_value, insert_value, llvm, pointer_value};
use bray_codegen::{
    CodegenCallableSignature, CodegenFailure, CodegenFieldLayout, CodegenParameterMapping, CodegenResultMapping,
};
use bray_ir::{MirOperand, MirOperation, MirOperationId, MirPlace};
use bray_symbols::{BorrowKind, CallableAbi, TypeId};
use inkwell::AddressSpace;
use inkwell::module::Linkage;
use inkwell::values::{BasicValueEnum, PointerValue, UnnamedAddress};

/// What the witness table of an owned view holds before the entries of the trait. The table of a borrowed view starts
/// with the entries of the trait, and a view points to those entries in both cases.
#[derive(Clone, Copy)]
enum HiddenEntry {
    Borrow,
    BorrowMut,
    Destroy,
    Release,
}

impl HiddenEntry {
    const COUNT: u64 = 4;

    /// Returns how many entries this one lies before the entries of the trait.
    const fn distance(self) -> u64 {
        Self::COUNT - self as u64
    }
}

impl<'context, 'module, 'request, 'types> UnitTranslator<'context, 'module, 'request, 'types> {
    pub(super) fn translate_trait_view(
        &mut self,
        id: MirOperationId,
        operation: &MirOperation,
        operand: &MirOperand,
        is_owned: bool,
        entries: &[Option<bray_ir::MirTraitViewEntry>],
    ) -> Result<BasicValueEnum<'context>, CodegenFailure> {
        let pointer = self.types.context().ptr_type(AddressSpace::default());
        let helpers = self.operation_helpers(id)?;
        let mut helpers = helpers.iter();

        let mut table = Vec::with_capacity(entries.len());

        if is_owned {
            for helper in helpers
                .by_ref()
                .take(usize::try_from(HiddenEntry::COUNT).expect("the count is small"))
            {
                let address = self
                    .helper_address(helper)?
                    .expect("a box is reached and destroyed by compiled code");

                table.push(pointer_value(address).expect("the address of a function is a pointer"));
            }
        }

        let entries = entries.iter().map(|entry| match entry {
            None => Ok(pointer.const_null()),
            Some(entry) => {
                let helper = helpers.next().expect("view table retains each selected callable helper");

                assert!(matches!(helper.reference(), bray_ir::MirHelperReference::TraitViewEntry(retained) if retained.as_ref() == entry), "view table entry retains its selected helper: {id:?}");

                if matches!(entry, bray_ir::MirTraitViewEntry::Consuming(_)) {
                    let method = helper.symbol().expect("a view callable has its selected symbol");

                    return crate::mapping::consuming_entry(self.module, self.request.mappings(), method, self.types);
                }

                Ok(pointer_value(self.helper_address(helper)?.expect("view callable has its selected address")).expect("view callable address is a pointer"))
            }
        }).collect::<Result<Vec<_>, CodegenFailure>>()?;

        table.extend(entries);

        assert!(helpers.next().is_none(), "view table consumes each selected callable helper");

        let initializer = pointer.const_array(&table);

        let table = self.module.add_global(initializer.get_type(), None, "view.witness");

        table.set_linkage(Linkage::Private);
        table.set_constant(true);
        table.set_unnamed_address(UnnamedAddress::Global);
        table.set_initializer(&initializer);

        let data = self.operand(operand)?;
        let result = self.operation_result_type(operation);

        if is_owned {
            let first = self.types.context().i64_type().const_int(HiddenEntry::COUNT, false);
            let stride = u64::from(self.types.target_data().get_pointer_byte_size(None));
            let witnesses = self.dynamic_offset_pointer(table.as_pointer_value(), first, stride)?;

            return self.construct_positional_product(result, &[data, witnesses.into()]);
        }

        self.borrowed_view(result, data, table.as_pointer_value())
    }

    fn borrowed_view(
        &mut self,
        ty: TypeId,
        data: BasicValueEnum<'context>,
        witnesses: PointerValue<'context>,
    ) -> Result<BasicValueEnum<'context>, CodegenFailure> {
        let view = self.types.map(ty)?.into_struct_type().get_undef();
        let view = insert_value(&self.builder, view.into(), data, 0)?;

        insert_value(&self.builder, view, witnesses.into(), 1)
    }

    /// Borrows the value that a box of a trait view hides, with the borrow of its storage policy that the view keeps.
    pub(super) fn translate_hidden_borrow(
        &mut self,
        operation: &MirOperation,
        kind: BorrowKind,
        owner: &MirPlace,
    ) -> Result<BasicValueEnum<'context>, CodegenFailure> {
        let storage = self.place(owner)?;

        let entry = match kind {
            BorrowKind::Shared => HiddenEntry::Borrow,
            BorrowKind::Mutable => HiddenEntry::BorrowMut,
        };

        let (witnesses, function) = self.hidden_entry(storage, owner.ty(), entry)?;

        let pointer = self.witnesses_field(owner.ty()).ty();

        let signature = CodegenCallableSignature::new(
            [CodegenParameterMapping::direct(pointer, None, [])],
            CodegenResultMapping::direct(pointer, None, []),
            CallableAbi::Bray,
            false,
        )
        .with_panic_report_context();

        // A storage borrow is total, so the outcome stays empty.
        let context = self.checked_call_panic_report_context()?;
        let function_type = self.types.function_type(&signature)?;

        let data = self
            .invoke_indirect_with_panic_report_context(
                function_type,
                function,
                &signature,
                &[storage.into()],
                "view.borrow",
                Some(context),
            )?
            .expect("a storage borrow returns the address of the value");

        self.borrowed_view(self.operation_result_type(operation), data, witnesses)
    }

    /// Ends the box that a box of a trait view hides, which starts at the same address. A destruction, which knows whether
    /// the owner was `abandoned`, ends the value too. A release ends a box whose value has left.
    pub(super) fn invoke_hidden_end(
        &mut self,
        owner: &MirPlace,
        abandoned: Option<TypeId>,
        arguments: &[BasicValueEnum<'context>],
    ) -> Result<(), CodegenFailure> {
        let storage = self.place(owner)?;

        let entry = match abandoned {
            Some(_) => HiddenEntry::Destroy,
            None => HiddenEntry::Release,
        };

        let (_, function) = self.hidden_entry(storage, owner.ty(), entry)?;

        let pointer = self.witnesses_field(owner.ty()).ty();

        let parameters = [Some(pointer), abandoned, Some(pointer), Some(pointer)];

        let signature = CodegenCallableSignature::new(
            parameters
                .into_iter()
                .flatten()
                .map(|ty| CodegenParameterMapping::direct(ty, None, [])),
            CodegenResultMapping::Void,
            CallableAbi::Bray,
            false,
        );

        let function_type = self.types.function_type(&signature)?;

        let result = self.invoke_indirect_with_panic_report_context(
            function_type,
            function,
            &signature,
            arguments,
            "view.end",
            None,
        )?;

        assert!(result.is_none(), "the end of a box does not return a value");

        Ok(())
    }

    /// Returns the witness table of a box of a trait view, and one function that the table holds for the hidden box.
    fn hidden_entry(
        &mut self,
        storage: PointerValue<'context>,
        owner: TypeId,
        entry: HiddenEntry,
    ) -> Result<(PointerValue<'context>, PointerValue<'context>), CodegenFailure> {
        let field = self.witnesses_field(owner);
        let place = self.field_place(storage, &field)?;
        let pointer = self.types.context().ptr_type(AddressSpace::default());
        let witnesses = self.load(place, pointer.into(), "view.witnesses")?;
        let witnesses = pointer_value(witnesses).expect("the witnesses of a view are a table pointer");

        let distance = entry.distance() * u64::from(self.types.target_data().get_pointer_byte_size(None));
        let offset = self.types.context().i64_type().const_int(distance, false).const_neg();
        let address = self.dynamic_offset_pointer(witnesses, offset, 1)?;
        let function = llvm(self.builder.build_load(pointer, address, "view.hidden"))?;

        Ok((
            witnesses,
            pointer_value(function).expect("the address of a function is a pointer"),
        ))
    }

    fn witnesses_field(&self, owner: TypeId) -> CodegenFieldLayout {
        let [_, witnesses] = &*self.aggregate_fields(owner) else {
            panic!("a box of a trait view consists of its storage policy and its witnesses: {owner:?}");
        };

        witnesses.clone()
    }

    pub(super) fn translate_trait_view_method(
        &mut self,
        operation: &MirOperation,
        operand: &MirOperand,
        slot: bray_symbols::SymbolOrdinal,
    ) -> Result<BasicValueEnum<'context>, CodegenFailure> {
        let view = match operand {
            // A consumed value stays where it is until the method takes it, so its borrow says all there is to know.
            MirOperand::Move(value) if let Some(borrow) = value.dereferenced() => {
                self.operand(&MirOperand::Copy(borrow))?
            }
            borrow => self.operand(borrow)?,
        };

        let data = extract_value(&self.builder, view, 0)?;

        let table = pointer_value(extract_value(&self.builder, view, 1)?).expect("view witness is a table pointer");

        let pointer = self.types.context().ptr_type(AddressSpace::default());

        let index = self.types.context().i64_type().const_int(u64::from(slot.raw()), false);

        let stride = self.types.target_data().get_pointer_byte_size(None);
        let entry = self.dynamic_offset_pointer(table, index, u64::from(stride))?;
        let method = llvm(self.builder.build_load(pointer, entry, "view.method"))?;

        let result = self
            .types
            .map(self.operation_result_type(operation))?
            .into_struct_type()
            .get_undef();

        let result = insert_value(&self.builder, result.into(), method, 0)?;

        insert_value(&self.builder, result, data, 1)
    }
}
