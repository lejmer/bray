use bray_binder::SymbolQueryProvider;
use bray_checker::CheckerRequestContext;
use bray_ir::MirUnitKey;
use bray_symbols::{CallableSignatureQuery, SymbolQueryRequest};

use crate::compilation::binder::binding_query_error;
use crate::compilation::{CodegenPreparationError, Compilation};
use crate::fact::CancellationToken;

impl Compilation {
    pub(in crate::compilation::product) fn codegen_callable_template(
        &self,
        definition: bray_symbols::CallableDefinitionId,
        cancellation: &CancellationToken,
    ) -> Result<MirUnitKey, CodegenPreparationError> {
        if let Some(body) = self.callable_body_key(definition)? {
            return Ok(MirUnitKey::Bound(body));
        }

        if self.compiler_provided_heap_method(definition).is_some()
            || self.compiler_provided_hook(definition, cancellation)?.is_some()
        {
            return Ok(MirUnitKey::CompilerProvidedCallable(definition));
        }

        let skeleton = self.imported_symbol_skeleton_result_with_cancellation(cancellation)?;

        let Some(address) = skeleton
            .value()
            .as_ref()
            .and_then(|skeleton| skeleton.imported_semantic_address(definition.callable_symbol().into_any()))
        else {
            return self.codegen_external_callable_template(definition, cancellation);
        };

        let binding_context = self.binding_context(cancellation)?;

        let signature = binding_context
            .resolve_symbol_query(SymbolQueryRequest::<CallableSignatureQuery>::new(definition.callable_symbol()))
            .map_err(binding_query_error)?;

        if !signature.value().has_body() {
            return self.codegen_external_callable_template(definition, cancellation);
        }

        let template = self.imported_executable_template_key_with_cancellation(
            crate::fact::ImportedExecutableTemplateAddress::root(address),
            definition.callable_symbol().into_any(),
            cancellation,
        )?;

        if let Some(template) = template.value() {
            return Ok(MirUnitKey::ImportedExecutable(*template));
        }

        let diagnostics = signature.diagnostics().merged(template.diagnostics());

        if diagnostics.has_errors() {
            return Err(CodegenPreparationError::Diagnostics(diagnostics));
        }

        self.codegen_external_callable_template(definition, cancellation)
    }

    fn compiler_provided_hook(
        &self,
        definition: bray_symbols::CallableDefinitionId,
        cancellation: &CancellationToken,
    ) -> Result<Option<bray_compiler_known::ImplementationHook>, CodegenPreparationError> {
        let hook = self
            .checker_context(cancellation)?
            .implementation_hook(definition.symbol())
            .map_err(crate::fact::FactQueryError::from)?;

        Ok(hook
            .filter(|hook| {
                hook.is_available()
                    && (hook.hook().is_numeric_policy()
                        || hook.hook().is_scalar_operator()
                        || hook.hook().is_string_comparison()
                        || hook.hook().is_type_form_comparison()
                        || hook.hook().is_generator_iteration())
            })
            .map(|hook| hook.hook()))
    }

    pub(in crate::compilation::product) fn codegen_compiler_provided_mir(
        &self,
        instance: &super::super::specialization::ConcreteCodegenInstance,
        unit: bray_ir::MirUnitId,
        cancellation: &CancellationToken,
    ) -> Result<bray_ir::MirUnit, CodegenPreparationError> {
        let definition = self.codegen_callable_definition(instance.key())?;

        let Some(hook) = self.compiler_provided_hook(definition, cancellation)? else {
            return self.codegen_heap_method_mir(instance, unit, cancellation);
        };

        let callable = instance
            .callable_instance()
            .expect("compiler-provided callable body retains its selected instance");

        let signature = self.codegen_instance_signature(instance, cancellation)?;

        let parameters = signature
            .parameters()
            .iter()
            .map(|parameter| match parameter {
                bray_codegen::CodegenParameterMapping::Direct { ty, .. } => *ty,
                bray_codegen::CodegenParameterMapping::Indirect { pointee, .. } => *pointee,
                bray_codegen::CodegenParameterMapping::Ignore => {
                    panic!("compiler-provided callable parameter has represented storage")
                }
            })
            .collect::<Vec<_>>();

        let result = match signature.result() {
            bray_codegen::CodegenResultMapping::Direct { ty, .. } => *ty,
            bray_codegen::CodegenResultMapping::Indirect { pointee, .. } => *pointee,
            bray_codegen::CodegenResultMapping::Void => {
                panic!("compiler-provided callable produces a represented result")
            }
        };

        if hook.is_generator_iteration() {
            return bray_lowering::lower_generator_callable(
                self.semantic_value_store()?,
                self.available_compiler_known_symbols(),
                unit,
                callable,
                hook,
                &parameters,
                result,
                instance.key().target(),
            )
            .map_err(Into::into);
        }

        if hook.is_type_form_comparison() {
            return bray_lowering::lower_type_form_comparison(
                self.semantic_value_store()?,
                self.available_compiler_known_symbols(),
                unit,
                callable,
                hook,
                &parameters,
                result,
                instance.key().target(),
                &self.codegen_type_form_parts(callable, cancellation)?,
                self.codegen_owned_borrow(&parameters, cancellation)?,
            )
            .map_err(Into::into);
        }

        let checks = match integer_operator(hook) {
            Some((operator, unary)) => {
                let checker = self.checker_context(cancellation)?;

                self.integer_operator_checks(&checker, operator, unary, result, cancellation)?
            }
            None => std::sync::Arc::from([]),
        };

        bray_lowering::lower_numeric_callable(
            self.semantic_value_store()?,
            self.available_compiler_known_symbols(),
            unit,
            callable,
            hook,
            &parameters,
            result,
            instance.key().target(),
            &checks,
        )
        .map_err(Into::into)
    }

    /// Returns the parts that a built-in comparison of a type form calls.
    fn codegen_type_form_parts(
        &self,
        callable: bray_symbols::CallableInstanceData,
        cancellation: &CancellationToken,
    ) -> Result<Vec<bray_lowering::TypeFormPart>, CodegenPreparationError> {
        let binding_context = self.binding_context(cancellation)?;

        let (parts, diagnostics) = self
            .type_form_parts(&binding_context, callable)?
            .expect("a type form comparison has parts")
            .into_parts();

        if diagnostics.has_errors() {
            return Err(CodegenPreparationError::Diagnostics(diagnostics));
        }

        Ok(parts)
    }

    /// Returns the storage policy's shared borrow that a built-in comparison of two boxes reaches their contents
    /// through, and nothing for any other comparison.
    fn codegen_owned_borrow(
        &self,
        parameters: &[bray_symbols::TypeId],
        cancellation: &CancellationToken,
    ) -> Result<Option<bray_bound_tree::StorageProtocolCall>, CodegenPreparationError> {
        let values = self.semantic_value_store()?;

        let left = parameters.first().expect("a type form comparison has two operands");

        let bray_symbols::TypeData::Borrow { target: form, .. } = values.type_data(*left) else {
            panic!("a type form comparison borrows its operands, not {left:?}");
        };

        let bray_symbols::TypeData::OwnedIndirection { storage, target } = values.type_data(*form) else {
            return Ok(None);
        };

        let member = bray_compiler_known::CompilerKnownDeclarationKey::try_new("StorageBorrow")
            .expect("the storage borrow has a valid key");

        let binding_context = self.binding_context(cancellation)?;

        let selected = crate::compilation::operation::selected_storage_callable(
            self,
            &binding_context,
            *storage,
            *target,
            &member,
            cancellation,
        )?;

        if selected.diagnostics().has_errors() {
            return Err(CodegenPreparationError::Diagnostics(selected.diagnostics().clone()));
        }

        let (_, _, callable, signature) = selected
            .value()
            .as_ref()
            .unwrap_or_else(|| panic!("checked box {storage:?} of {target:?} has a storage borrow"));

        let [parameter] = signature.parameters() else {
            panic!("a storage borrow has one parameter: {signature:?}");
        };

        Ok(Some(bray_bound_tree::StorageProtocolCall::new(
            *callable,
            signature.callable_type(),
            parameter.ty(),
            signature.result(),
        )))
    }

    fn codegen_external_callable_template(
        &self,
        definition: bray_symbols::CallableDefinitionId,
        cancellation: &CancellationToken,
    ) -> Result<MirUnitKey, CodegenPreparationError> {
        if let bray_symbols::CallableSymbolId::Function(function) = definition.callable_symbol() {
            let source = self.foreign_callable_contract_with_cancellation(function, cancellation)?;

            if source.diagnostics().has_errors() {
                return Err(CodegenPreparationError::Diagnostics(source.diagnostics().clone()));
            }

            let imported = self.imported_native_boundary_with_cancellation(function.into(), cancellation)?;

            if source
                .value()
                .as_ref()
                .is_some_and(|contract| contract.direction() == bray_symbols::ForeignCallableDirection::Import)
                || imported
                    .is_some_and(|contract| contract.direction() == bray_symbols::ForeignCallableDirection::Import)
            {
                return Ok(MirUnitKey::ExternalCallable(definition));
            }
        }

        let identity = self
            .binding_context(cancellation)
            .map(|context| self.portable_codegen_symbol_key(&context, definition.symbol()));

        panic!(
            "demanded callable {definition:?} ({identity:?}) has no executable body, compiler-provided implementation or native import"
        );
    }
}

/// Returns the source operator of a built-in integer operator implementation, and whether it is the prefix form.
const fn integer_operator(
    hook: bray_compiler_known::ImplementationHook,
) -> Option<(bray_bound_tree::BoundOperator, bool)> {
    use bray_bound_tree::BoundOperator as Operator;
    use bray_compiler_known::ImplementationHook as Hook;

    Some(match hook {
        Hook::ScalarAdd => (Operator::Add, false),
        Hook::ScalarSubtract => (Operator::Subtract, false),
        Hook::ScalarMultiply => (Operator::Multiply, false),
        Hook::ScalarDivide => (Operator::Divide, false),
        Hook::ScalarRemainder => (Operator::Remainder, false),
        Hook::ScalarExponentiate => (Operator::Exponentiate, false),
        Hook::ScalarBitAnd => (Operator::BitwiseAnd, false),
        Hook::ScalarBitOr => (Operator::BitwiseOr, false),
        Hook::ScalarBitXor => (Operator::BitwiseXor, false),
        Hook::ScalarShiftLeft => (Operator::ShiftLeft, false),
        Hook::ScalarShiftRight => (Operator::ShiftRight, false),
        Hook::ScalarBitNot => (Operator::BitwiseNot, true),
        Hook::ScalarNegate => (Operator::Subtract, true),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use crate::fact::CancellationToken;
    use crate::test_support::{compilation, compilation_with_options, source_function};
    use crate::{CodegenPreparationError, CompilationOptions, SelectedTarget, WorkerBudget};
    use bray_base::NonEmptySharedStr;
    use bray_ir::MirUnitKey;
    use bray_symbols::{CallableDefinitionId, NativeLinkKind, NativeLinkRequirement, ProductKind};

    #[test]
    #[should_panic(expected = "has no executable body, compiler-provided implementation or native import")]
    fn demanded_callables_require_an_executable_implementation() {
        let compilation = compilation(
            r#"
                module app;

                func missing() -> i32;
            "#,
        );

        let function = source_function(&compilation, "missing");

        let definition =
            CallableDefinitionId::try_new(function.into()).expect("fixture callable definition id must be valid");

        let _ = compilation.codegen_callable_template(definition, &CancellationToken::new());
    }

    #[test]
    fn native_imports_require_a_valid_foreign_contract() {
        let options = CompilationOptions::new(WorkerBudget::serial(), ProductKind::Library, SelectedTarget::baseline())
            .with_native_link_inputs([NativeLinkRequirement::new(
                NonEmptySharedStr::try_new("native").expect("fixture non empty shared str must be valid"),
                NativeLinkKind::Dynamic,
            )]);

        let compilation = compilation_with_options(
            r#"trusted module app;
@link(name = "native")
@symbol(name = "native_read")
@abi(c)
extern trusted func native_read(pos value: i32) -> i32 uses(foreign_call);
"#,
            options,
        );

        let definition = CallableDefinitionId::try_new(source_function(&compilation, "native_read").into())
            .expect("fixture callable definition id must be valid");

        assert_eq!(
            compilation
                .codegen_callable_template(definition, &CancellationToken::new())
                .expect("fixture `codegen_callable_template` call must succeed"),
            MirUnitKey::ExternalCallable(definition)
        );

        let invalid = compilation_with_options(
            r#"module app;
@symbol(name = "invalid_read")
@abi(c)
extern func invalid_read(pos value: i32) -> i32;
"#,
            CompilationOptions::new(WorkerBudget::serial(), ProductKind::Library, SelectedTarget::baseline()),
        );

        let definition = CallableDefinitionId::try_new(source_function(&invalid, "invalid_read").into())
            .expect("fixture callable definition id must be valid");

        assert!(
            matches!(invalid.codegen_callable_template(definition, &CancellationToken::new()), Err(CodegenPreparationError::Diagnostics(diagnostics)) if diagnostics.has_errors())
        );
    }

    #[test]
    fn source_names_cannot_select_compiler_provided_heap_bodies() {
        for name in [
            "HeapStorageCreate",
            "create",
            "borrow",
            "borrow_mut",
            "destroy",
            "release",
        ] {
            let compilation = compilation(&format!("module app; func {name}() {{}}"));

            let definition = CallableDefinitionId::try_new(source_function(&compilation, name).into())
                .expect("fixture callable definition id must be valid");

            assert_eq!(compilation.compiler_provided_heap_method(definition), None);

            assert!(matches!(
                compilation
                    .codegen_callable_template(definition, &CancellationToken::new())
                    .expect("fixture `codegen_callable_template` call must succeed"),
                MirUnitKey::Bound(_)
            ));
        }
    }
}
