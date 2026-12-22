use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroU64;

use bray_binder::BindingQueryContext;
use bray_bound_tree::CheckedMemoryOperationKind;
use bray_checker::CheckerRequestContext;
use bray_codegen::{
    CodegenInstanceTypeMapping, CodegenParameterMapping, CodegenResultMapping, CodegenTarget, CodegenTypeKind,
    CodegenTypeMapping, TargetAddressSpaceKind,
};
use bray_diagnostics::DiagnosticBag;
use bray_ir::{MirPatternPredicate, MirTerminatorKind, MirUnit, MirUnitKey};
use bray_symbols::{GenericSubstitutionId, NamedTypeSymbolId, SelfTypeContext, TypeData, TypeId};
use bray_target::{TargetLayoutContract, TargetValueLayout};

use super::super::super::CodegenPreparationError;
use super::super::super::Compilation;
use super::super::super::binder::binding_query_error;
use super::super::super::checker::{CompilationCheckerContext, checker_result};
use super::super::super::constant::CompilationConstantTemplateResolver;
use super::super::super::substitution::open_named_type;
use super::super::specialization::ConcreteCodegenInstance;
use super::contextual_self::{codegen_instance_contextual_self, implementation_subject, substitute_contextual_self};
use super::support::{
    callable_type_signature, closed_array_length, codegen_checker_error, pointer_layout, pointer_mapping,
    target_layout_contract,
};
use crate::DependencyInterfaceInput;
use crate::fact::{CancellationToken, FactQueryError};

/// One recursive pass that maps checked types to codegen type mappings for a target.
pub(super) struct CodegenTypeRealization<'pass> {
    pub(super) target: &'pass CodegenTarget,
    pub(super) cancellation: &'pass CancellationToken,
    /// Completed mappings, shared with the caller across passes.
    pub(super) mappings: &'pass mut BTreeMap<TypeId, CodegenTypeMapping>,
    /// Types whose mapping is under construction. Reaching one again means a recursive value type.
    pub(super) pending: BTreeSet<TypeId>,
}

impl<'pass> CodegenTypeRealization<'pass> {
    pub(super) const fn new(
        target: &'pass CodegenTarget,
        cancellation: &'pass CancellationToken,
        mappings: &'pass mut BTreeMap<TypeId, CodegenTypeMapping>,
    ) -> Self {
        Self {
            target,
            cancellation,
            mappings,
            pending: BTreeSet::new(),
        }
    }
}

impl Compilation {
    pub(super) fn operation_referent_types(
        &self,
        unit: &MirUnit,
        instance: &ConcreteCodegenInstance,
        cancellation: &CancellationToken,
    ) -> Result<BTreeSet<TypeId>, CodegenPreparationError> {
        let values = self.semantic_value_store()?;
        let mut demanded = BTreeSet::new();

        for operation in unit.operations() {
            let bray_ir::MirOperationKind::Memory(memory) = operation.kind() else {
                continue;
            };

            let owners = match memory.kind() {
                CheckedMemoryOperationKind::RawBufferPush { .. }
                | CheckedMemoryOperationKind::RawBufferPop { .. }
                | CheckedMemoryOperationKind::RawBufferCapacity
                | CheckedMemoryOperationKind::RawBufferInitializedCount
                | CheckedMemoryOperationKind::RawBufferPointer
                | CheckedMemoryOperationKind::RawBufferInitializedSlice
                | CheckedMemoryOperationKind::RawBufferInitializedSliceMut
                | CheckedMemoryOperationKind::RawBufferSparePointer { .. }
                | CheckedMemoryOperationKind::RawBufferSetInitializedCount
                | CheckedMemoryOperationKind::RawBufferRelease { .. }
                | CheckedMemoryOperationKind::RawBufferReplace { .. } => 1,
                CheckedMemoryOperationKind::RawBufferRelocate { .. } => 2,
                _ => continue,
            };

            for owner in memory.operand_types().iter().take(owners) {
                let owner =
                    self.concrete_codegen_type(*owner, instance.substitution(), Some(instance), cancellation)?;

                let TypeData::Borrow { target, .. } = *values.type_data(owner) else {
                    panic!("checked raw-buffer operations borrow their represented owners");
                };

                // These operations access the buffer header through its borrow,
                // even when no by-value owner appears in this codegen unit.
                demanded.insert(target);
            }
        }

        for block in unit.blocks() {
            let MirTerminatorKind::PatternBranch {
                subject,
                predicate: MirPatternPredicate::ActiveUnionVariant(_),
                ..
            } = block.terminator().kind()
            else {
                continue;
            };

            let subject = unit
                .operand_type(subject)
                .expect("validated MIR pattern subject must have a type");

            let mut ty = self.concrete_codegen_type(subject, instance.substitution(), Some(instance), cancellation)?;

            while let TypeData::Borrow { target, .. } = values.type_data(ty) {
                demanded.insert(*target);
                ty = *target;
            }
        }

        let assemblies = unit
            .operations()
            .iter()
            .filter_map(|operation| match operation.kind() {
                bray_ir::MirOperationKind::Memory(memory) => match memory.kind() {
                    bray_bound_tree::CheckedMemoryOperationKind::InlineAssembly { contract, .. } => Some(**contract),
                    _ => None,
                },
                _ => None,
            })
            .chain(unit.blocks().iter().filter_map(|block| match block.terminator().kind() {
                MirTerminatorKind::InlineAssembly(assembly) => Some(assembly.contract()),
                _ => None,
            }));

        for contract in assemblies {
            for operand in contract
                .operands()
                .filter(|operand| operand.kind() == bray_bound_tree::InlineAssemblyOperandKind::Memory)
            {
                let pointer =
                    self.concrete_codegen_type(operand.ty(), instance.substitution(), Some(instance), cancellation)?;

                let target = self
                    .available_compiler_known_symbols()
                    .unary_representation_argument(values, bray_compiler_known::RepresentationRole::RawPointer, pointer)
                    .expect("checked assembly memory operands have a raw pointer type");

                // LLVM's elementtype attribute describes the accessed object. The pointer
                // itself does not demand that object's layout for other operations.
                demanded.insert(target);
            }
        }

        Ok(demanded)
    }

    #[cfg(test)]
    pub(super) fn codegen_types(
        &self,
        demanded: BTreeSet<TypeId>,
        substitution: Option<GenericSubstitutionId>,
        target: &CodegenTarget,
        cancellation: &CancellationToken,
    ) -> Result<Vec<CodegenTypeMapping>, CodegenPreparationError> {
        let mut mappings = BTreeMap::new();
        let mut instance_mappings = Vec::new();

        self.extend_codegen_types(
            demanded,
            substitution,
            &mut CodegenTypeRealization::new(target, cancellation, &mut mappings),
            None,
            &mut instance_mappings,
        )?;

        Ok(mappings.into_values().collect())
    }

    pub(super) fn extend_codegen_types(
        &self,
        demanded: BTreeSet<TypeId>,
        substitution: Option<GenericSubstitutionId>,
        realization: &mut CodegenTypeRealization<'_>,
        instance: Option<&ConcreteCodegenInstance>,
        instance_mappings: &mut Vec<CodegenInstanceTypeMapping>,
    ) -> Result<(), CodegenPreparationError> {
        for template in demanded {
            let ty = self.concrete_codegen_type(template, substitution, instance, realization.cancellation)?;

            self.codegen_type(ty, realization)?;

            if template != ty {
                let mapping = realization
                    .mappings
                    .get(&ty)
                    .cloned()
                    .ok_or(CodegenPreparationError::UnsupportedType(ty))?;

                if let Some(instance) = instance {
                    // Published mappings own instance identities independently of realization.
                    instance_mappings.push(CodegenInstanceTypeMapping::new(instance.key().clone(), template, ty));
                } else {
                    let mapping = mapping
                        .representation_for(template)
                        .with_backend_type(ty)
                        .with_behavior(mapping.behavior());

                    realization.mappings.insert(template, mapping);
                }
            }
        }

        self.classify_codegen_callable_types(realization)?;

        Ok(())
    }

    pub(in crate::compilation::product) fn concrete_codegen_type(
        &self,
        ty: TypeId,
        substitution: Option<GenericSubstitutionId>,
        instance: Option<&ConcreteCodegenInstance>,
        cancellation: &CancellationToken,
    ) -> Result<TypeId, CodegenPreparationError> {
        let ty = self.substitute_codegen_type(ty, substitution, cancellation)?;
        let binding_context = self.binding_context(cancellation)?;

        let contextual_self = instance
            .map(|instance| codegen_instance_contextual_self(&binding_context, instance))
            .transpose()?
            .flatten();

        let ty = substitute_contextual_self(binding_context.semantic_values(), ty, contextual_self)?;

        let checker = CompilationCheckerContext::new(binding_context).with_implementation_witnesses(
            instance
                .into_iter()
                .flat_map(ConcreteCodegenInstance::implementation_witnesses)
                .copied(),
        );

        let mut normalizer = bray_checker::TypeNormalizer::new(&checker, substitution);

        let ty = normalizer.normalize_type(ty).map_err(codegen_checker_error)?;

        let diagnostics = normalizer.take_diagnostics();

        if diagnostics.has_errors() {
            return Err(CodegenPreparationError::Diagnostics(diagnostics));
        }

        Ok(ty)
    }

    pub(in crate::compilation::product) fn normalize_codegen_callable_arguments(
        &self,
        callable: bray_symbols::CallableInstanceData,
        owner: &ConcreteCodegenInstance,
        cancellation: &CancellationToken,
    ) -> Result<bray_symbols::CallableInstanceData, CodegenPreparationError> {
        let values = self.semantic_value_store()?;
        let data = values.generic_substitution_data(callable.substitution());

        if data.bindings().is_empty() {
            return Ok(callable);
        }

        let binding_context = self.binding_context(cancellation)?;
        let contextual_self = codegen_instance_contextual_self(&binding_context, owner)?;

        let checker = CompilationCheckerContext::new(binding_context)
            .with_implementation_witnesses(owner.implementation_witnesses().iter().copied());

        let mut diagnostics = DiagnosticBag::new();

        // An unconstrained callee does not inherit the caller's associated-type witnesses.
        let arguments = data
            .bindings()
            .iter()
            .map(|binding| match binding.argument() {
                bray_symbols::GenericArgument::Type(ty) => self
                    .concrete_codegen_type(ty, None, Some(owner), cancellation)
                    .map(bray_symbols::GenericArgument::Type),
                bray_symbols::GenericArgument::Constant(term) => {
                    let bray_symbols::GenericParameterSymbolId::Const(parameter) = binding.parameter() else {
                        panic!("constant callable binding retains its parameter kind");
                    };

                    let normalized = checker
                        .normalize_constant_argument(parameter, callable.substitution(), contextual_self, term)
                        .map_err(codegen_checker_error)?;

                    diagnostics.extend(normalized.diagnostics().iter().cloned());

                    Ok(bray_symbols::GenericArgument::Constant(*normalized.value()))
                }
            })
            .collect::<Result<Vec<_>, _>>()?;

        if diagnostics.has_errors() {
            return Err(CodegenPreparationError::Diagnostics(diagnostics));
        }

        let substitution = bray_symbols::GenericSubstitutionData::try_new(
            data.owner(),
            data.bindings().iter().map(|binding| binding.parameter()),
            arguments,
        )
        .expect("normalizing callable arguments preserves selected parameter kinds");

        let substitution = values
            .intern_generic_substitution(substitution)
            .map_err(FactQueryError::SemanticValueStore)?;

        Ok(bray_symbols::CallableInstanceData::new(callable.definition(), substitution))
    }

    pub(in crate::compilation::product) fn substitute_codegen_type(
        &self,
        ty: TypeId,
        substitution: Option<GenericSubstitutionId>,
        cancellation: &CancellationToken,
    ) -> Result<TypeId, FactQueryError> {
        let ty = self.resolve_codegen_contextual_self(ty, cancellation)?;

        let Some(substitution) = substitution else {
            return Ok(ty);
        };

        let values = self.semantic_value_store()?;

        let ty = values
            .substitute_type(ty, substitution)
            .map_err(FactQueryError::SemanticValueStore)?;

        let data = values.type_data(ty);

        match data {
            TypeData::ContextualSelf(SelfTypeContext::NamedType(definition)) => {
                let binding = self.binding_context(cancellation)?;
                let declared = open_named_type(&binding, *definition)?;

                values
                    .substitute_type(declared, substitution)
                    .map_err(FactQueryError::SemanticValueStore)
            }
            TypeData::Borrow { kind, target } => {
                let target = self.substitute_codegen_type(*target, Some(substitution), cancellation)?;

                values
                    .intern_type(TypeData::Borrow { kind: *kind, target })
                    .map_err(FactQueryError::SemanticValueStore)
            }
            _ => Ok(ty),
        }
    }

    pub(super) fn resolve_codegen_contextual_self(
        &self,
        ty: TypeId,
        cancellation: &CancellationToken,
    ) -> Result<TypeId, FactQueryError> {
        let values = self.semantic_value_store()?;

        let data = values.type_data(ty);

        let TypeData::ContextualSelf(SelfTypeContext::Implementation(implementation)) = data else {
            return Ok(ty);
        };

        let binding_context = self.binding_context(cancellation)?;

        implementation_subject(&binding_context, *implementation)
    }

    pub(in crate::compilation::product) fn substitute_codegen_constant_term(
        &self,
        term: bray_symbols::ConstantTermId,
        instance: Option<&ConcreteCodegenInstance>,
        cancellation: &CancellationToken,
    ) -> Result<bray_symbols::ConstantTermId, CodegenPreparationError> {
        let values = self.semantic_value_store()?;

        let term = if let Some(substitution) = instance.and_then(ConcreteCodegenInstance::substitution) {
            values
                .substitute_constant_term(term, substitution)
                .map_err(FactQueryError::SemanticValueStore)?
        } else {
            term
        };

        let binding_context = self.binding_context(cancellation)?;

        let contextual_self = instance
            .map(|instance| codegen_instance_contextual_self(&binding_context, instance))
            .transpose()?
            .flatten();

        let term = match contextual_self {
            Some((context, subject)) => values
                .substitute_contextual_self_in_constant_term(term, context, subject)
                .map_err(FactQueryError::SemanticValueStore)?,
            None => term,
        };

        if !matches!(
            values.constant_term_data(term),
            bray_symbols::ConstantTermData::DefinitionApplication { .. }
                | bray_symbols::ConstantTermData::TraitConstant { .. }
                | bray_symbols::ConstantTermData::Code(_)
        ) {
            return self.realize_codegen_constant_argument(term);
        }

        let data = values.constant_term_data(term);

        if let bray_symbols::ConstantTermData::Code(code) = data {
            let bray_symbols::TypeData::Callable(callable) = values.type_data(code.ty) else {
                panic!("code has a callable type: {code:?}");
            };

            let value = self.evaluated_codegen_term(term, callable.result(), instance, cancellation)?;

            return values
                .intern_constant_term(bray_symbols::ConstantTermData::Value(value))
                .map_err(|error| FactQueryError::SemanticValueStore(error).into());
        }

        let mut hint = instance.and_then(ConcreteCodegenInstance::contextual_self_witness);

        if let bray_symbols::ConstantTermData::TraitConstant { requirement, .. } = data
            && let Some(instance) = instance
        {
            hint = crate::compilation::implementation::matching_implementation_witness(
                &binding_context,
                *requirement,
                instance.implementation_witnesses(),
            )?
            .or(hint);
        }

        let mut diagnostics = DiagnosticBag::new();

        let resolved = self.resolve_constant_term_reference(term, hint, cancellation, &mut diagnostics)?;

        if diagnostics.has_errors() {
            return Err(CodegenPreparationError::Diagnostics(diagnostics));
        }

        let value = match resolved {
            bray_checker::ConstantReferenceResolution::Value(value) => value,
            bray_checker::ConstantReferenceResolution::Evaluated(value) => value.value(),
            _ => panic!(
                "checked native constant reference must resolve to a closed value: {term:?}, reference: {data:?}"
            ),
        };

        values
            .intern_constant_term(bray_symbols::ConstantTermData::Value(value))
            .map_err(|error| FactQueryError::SemanticValueStore(error).into())
    }

    /// Returns the value of a constant that a body uses, for the arguments of one instance. `ty` is the type that the
    /// constant has in the body.
    pub(in crate::compilation::product) fn codegen_constant(
        &self,
        term: bray_symbols::ConstantTermId,
        ty: TypeId,
        instance: &ConcreteCodegenInstance,
        cancellation: &CancellationToken,
    ) -> Result<bray_symbols::ConstantValueId, CodegenPreparationError> {
        let term = self.substitute_codegen_constant_term(term, Some(instance), cancellation)?;
        let values = self.semantic_value_store()?;

        if let bray_symbols::ConstantTermData::Value(value) = values.constant_term_data(term) {
            return Ok(*value);
        }

        self.evaluated_codegen_term(term, ty, Some(instance), cancellation)
    }

    /// Returns the value of a term after the arguments of one instance replaced the generic parameters in it.
    fn evaluated_codegen_term(
        &self,
        term: bray_symbols::ConstantTermId,
        ty: TypeId,
        instance: Option<&ConcreteCodegenInstance>,
        cancellation: &CancellationToken,
    ) -> Result<bray_symbols::ConstantValueId, CodegenPreparationError> {
        let binding_context = self.binding_context(cancellation)?;

        // The check of a program reports a constant in its own source, so only an imported body can still have one that
        // fails. Its source belongs to the dependency.
        let span = match instance.map(|instance| instance.key().template()) {
            Some(MirUnitKey::ImportedExecutable(key)) => binding_context
                .imported_semantic_address(key.owner())
                .map_err(binding_query_error)?
                .and_then(|address| self.dependency_interface_input(address.interface()))
                .and_then(DependencyInterfaceInput::dependency_span),
            _ => None,
        };

        let substitution = instance.and_then(ConcreteCodegenInstance::substitution);
        let ty = self.concrete_codegen_type(ty, substitution, instance, cancellation)?;
        let witnesses = instance.map_or(&[][..], ConcreteCodegenInstance::implementation_witnesses);

        let context =
            CompilationCheckerContext::new(binding_context).with_implementation_witnesses(witnesses.iter().copied());

        let resolver =
            CompilationConstantTemplateResolver::new(self, cancellation).with_implementation_witnesses(witnesses);

        let evaluated = checker_result(bray_checker::evaluate_constant_term(&context, term, ty, &resolver, span))?;

        if evaluated.diagnostics().has_errors() {
            return Err(CodegenPreparationError::Diagnostics(evaluated.into_parts().1));
        }

        Ok(evaluated
            .value()
            .as_ref()
            .expect("an evaluation without an error has a value")
            .value())
    }

    pub(super) fn classify_codegen_callable_types(
        &self,
        realization: &mut CodegenTypeRealization<'_>,
    ) -> Result<(), CodegenPreparationError> {
        let mut classified = BTreeSet::new();

        loop {
            let callable = realization.mappings.values().find_map(|mapping| {
                if classified.contains(&mapping.ty()) {
                    return None;
                }

                let CodegenTypeKind::Callable(signature) = mapping.kind() else {
                    return None;
                };

                if signature
                    .parameters()
                    .iter()
                    .any(|parameter| !matches!(parameter, CodegenParameterMapping::Direct { .. }))
                    || matches!(signature.result(), CodegenResultMapping::Indirect { .. })
                {
                    return None;
                }

                // Signatures use shared slices. This clone releases the mapping borrow before recursion.
                Some((mapping.ty(), signature.as_ref().clone()))
            });

            let Some((ty, signature)) = callable else {
                break;
            };

            classified.insert(ty);

            self.codegen_signature_types(&signature, realization)?;

            let signature = self.classify_codegen_signature(signature, realization)?;

            realization.mappings.insert(
                ty,
                CodegenTypeMapping::new(
                    ty,
                    pointer_layout(realization.target),
                    CodegenTypeKind::Callable(signature.into()),
                ),
            );
        }

        Ok(())
    }

    pub(super) fn codegen_type(
        &self,
        ty: TypeId,
        realization: &mut CodegenTypeRealization<'_>,
    ) -> Result<(), CodegenPreparationError> {
        if realization.mappings.contains_key(&ty) {
            return Ok(());
        }

        realization.cancellation.check()?;

        if !realization.pending.insert(ty) {
            panic!("checked native RecursiveValueType contract failed: {:?}", ty);
        }

        let values = self.semantic_value_store()?;

        let data = values.type_data(ty);

        let mapping = match data {
            TypeData::ExactInteger { bits, signed } => {
                let scalar = match bits.get() {
                    1..=8 => bray_target::TargetScalarKind::I8,
                    9..=16 => bray_target::TargetScalarKind::I16,
                    17..=32 => bray_target::TargetScalarKind::I32,
                    33..=64 => bray_target::TargetScalarKind::I64,
                    _ => bray_target::TargetScalarKind::I128,
                };

                let alignment = realization.target.profile().properties().scalars().alignment(scalar);
                let size = u64::from(bits.get()).div_ceil(8);

                CodegenTypeMapping::new(
                    ty,
                    TargetValueLayout::new(size, alignment, TargetLayoutContract::Default),
                    if *signed {
                        CodegenTypeKind::SignedInteger(*bits)
                    } else {
                        CodegenTypeKind::UnsignedInteger(*bits)
                    },
                )
            }
            TypeData::Named { definition, substitution } => {
                self.codegen_named_type(ty, *definition, *substitution, realization)?
            }
            TypeData::Tuple(elements) => self.codegen_aggregate_type(
                ty,
                elements.iter().copied().map(|element| (None, element)),
                TargetLayoutContract::Default,
                None,
                None,
                realization,
            )?,
            TypeData::Array { element, length } => {
                self.codegen_type(*element, realization)?;

                let length = closed_array_length(values, *length)?;

                let element_layout = realization
                    .mappings
                    .get(element)
                    .and_then(CodegenTypeMapping::layout)
                    .unwrap_or_else(|| panic!("checked native UnsizedTypeByValue contract failed: {:?}", *element));

                CodegenTypeMapping::new(
                    ty,
                    TargetValueLayout::new(
                        element_layout
                            .size()
                            .checked_mul(length)
                            .ok_or(CodegenPreparationError::LayoutOverflow(ty))?,
                        element_layout.alignment(),
                        TargetLayoutContract::Default,
                    ),
                    CodegenTypeKind::Array { element: *element, length },
                )
            }
            TypeData::FlexibleArray(_) => {
                panic!("checked native UnsizedTypeByValue contract failed: {:?}", ty);
            }
            TypeData::Borrow { kind, target: pointee } => {
                self.codegen_indirection_type(ty, *pointee, Some(*kind), realization)?
            }
            TypeData::OwnedIndirection { storage, target: pointee } => {
                let pointee_data = values.type_data(*pointee);

                if matches!(pointee_data, TypeData::TraitView(_)) {
                    self.codegen_type(*pointee, realization)?;

                    // The box of the value that the view hides is its storage policy, whatever type the value has.
                    let metadata = self.compiler_known_type(bray_compiler_known::RepresentationRole::ScalarUsize)?;
                    let witnesses = self.indirection_metadata_pointer(metadata, bray_symbols::BorrowKind::Shared)?;

                    self.codegen_aggregate_type(
                        ty,
                        [(None, *storage), (None, witnesses)],
                        TargetLayoutContract::Default,
                        None,
                        None,
                        realization,
                    )?
                } else if matches!(pointee_data, TypeData::Slice(_)) {
                    self.codegen_indirection_type(ty, *pointee, None, realization)?
                } else {
                    self.codegen_type(*storage, realization)?;

                    let policy = realization
                        .mappings
                        .get(storage)
                        .unwrap_or_else(|| panic!("checked native UnresolvedType contract failed: {:?}", *storage));

                    if policy.layout().is_none() {
                        panic!("checked native UnsizedTypeByValue contract failed: {:?}", *storage);
                    }

                    policy.representation_for(ty)
                }
            }
            TypeData::Callable(callable) => {
                let signature =
                    callable_type_signature(self, callable, bray_symbols::CallableInvocation::for_abi(callable.abi()))?;

                CodegenTypeMapping::new(
                    ty,
                    pointer_layout(realization.target),
                    CodegenTypeKind::Callable(signature.into()),
                )
            }
            TypeData::Slice(element) => {
                self.codegen_type(*element, realization)?;

                CodegenTypeMapping::new_unsized(ty, CodegenTypeKind::UnsizedSlice { element: *element })
            }
            TypeData::Generator(element) => self.codegen_generator_type(ty, *element, realization)?,
            TypeData::Nullable(element) => self.codegen_nullable_type(ty, *element, realization)?,
            TypeData::TraitView(_) => CodegenTypeMapping::new_unsized(ty, CodegenTypeKind::UnsizedTraitView),
            TypeData::Error
            | TypeData::TypeParameter(_)
            | TypeData::ContextualSelf(_)
            | TypeData::TypeValuedMemberProjection { .. } => {
                panic!("checked native UnresolvedType contract failed: {:?}", ty);
            }
        };

        // No type is larger than the size limit, in bytes or in array elements.
        let limit = realization.target.profile().machine().size_limit();

        if mapping.layout().is_some_and(|layout| layout.size() > limit)
            || matches!(mapping.kind(), CodegenTypeKind::Array { length, .. } if *length > limit)
        {
            return Err(CodegenPreparationError::LayoutOverflow(ty));
        }

        realization.pending.remove(&ty);
        realization.mappings.insert(ty, mapping);

        Ok(())
    }

    pub(super) fn codegen_named_type(
        &self,
        ty: TypeId,
        definition: NamedTypeSymbolId,
        substitution: GenericSubstitutionId,
        realization: &mut CodegenTypeRealization<'_>,
    ) -> Result<CodegenTypeMapping, CodegenPreparationError> {
        let role = super::super::super::foreign::compiler_known_representation(self, definition);

        if let Some(role) = role
            && let Some(mapping) = self.codegen_compiler_known_type(ty, role, substitution, realization)?
        {
            return Ok(mapping);
        }

        if self
            .symbol_graph()?
            .compiler_known_provider()
            .heap_storage_policy()
            .is_some_and(|heap| definition == NamedTypeSymbolId::Struct(heap))
        {
            return Ok(pointer_mapping(ty, ty, realization.target, TargetAddressSpaceKind::Default));
        }

        match definition {
            NamedTypeSymbolId::Struct(structure) => {
                let representation = self.declared_type_representation_with_cancellation(
                    NamedTypeSymbolId::Struct(structure),
                    realization.cancellation,
                )?;

                let bray_symbols::DeclaredStorageShape::Structure(storage) = representation.value().storage() else {
                    panic!("checked native UnresolvedType contract failed: {:?}", ty);
                };

                if representation.value().is_incomplete() {
                    return Ok(CodegenTypeMapping::new_unsized(ty, CodegenTypeKind::Opaque));
                }

                if let Some(size) = representation.value().opaque_size() {
                    let alignment = representation
                        .value()
                        .alignment()
                        .and_then(NonZeroU64::new)
                        .unwrap_or_else(|| panic!("checked native UnresolvedType contract failed: {:?}", ty));

                    return Ok(CodegenTypeMapping::new(
                        ty,
                        TargetValueLayout::new(
                            size,
                            alignment,
                            target_layout_contract(representation.value().layout()),
                        ),
                        CodegenTypeKind::aggregate([]),
                    ));
                }

                let fields = storage
                    .iter()
                    .map(|field| {
                        let field_ty = self.resolve_codegen_type(field.ty(), substitution, realization.cancellation)?;

                        Ok((field.field().map(bray_ir::MirFieldReference::Struct), field_ty))
                    })
                    .collect::<Result<Vec<_>, FactQueryError>>()?;

                if let Some((_, flexible)) = fields.last()
                    && let TypeData::FlexibleArray(element) = self.semantic_value_store()?.type_data(*flexible)
                {
                    return self.codegen_flexible_aggregate_type(
                        ty,
                        &fields[..fields.len().saturating_sub(1)],
                        *element,
                        target_layout_contract(representation.value().layout()),
                        representation.value().alignment(),
                        realization,
                    );
                }

                self.codegen_aggregate_type(
                    ty,
                    fields,
                    target_layout_contract(representation.value().layout()),
                    representation.value().alignment(),
                    representation.value().packing(),
                    realization,
                )
            }
            NamedTypeSymbolId::Union(union) => self.codegen_union_type(ty, union, substitution, realization),
        }
    }
}
