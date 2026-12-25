use crate::compilation::product::realization::names::native_entry_name;
use crate::compilation::product::realization::support::native_boundary_mapping;
use crate::compilation::product::specialization::{ConcreteCodegenInstance, ConcreteCodegenReachability};
use crate::compilation::product::visibility::symbol_is_publicly_reachable;
use crate::compilation::{CodegenPreparationError, Compilation};
use crate::fact::CancellationToken;
use bray_binder::SymbolQueryProvider;
use bray_checker::CheckerRequestContext;
use bray_codegen::{
    CodegenDefinitionVisibility, CodegenInstance, CodegenLinkage, CodegenNativeEntryMapping,
    CodegenPartitionCompatibility, CodegenTarget,
};
use bray_ir::{MirStorageKind, MirUnitKey, MirUnitKind};
use bray_runtime_interface::BinarySymbolName;
use bray_symbols::{CallableAbi, ProductIdentity};
use std::collections::BTreeSet;

const CALLBACK_BODY_LINKAGE: CodegenLinkage = CodegenLinkage::LinkOnce;

fn default_instance_linkage(
    instance: &CodegenInstance,
    roots: &BTreeSet<bray_codegen::CodegenInstanceKey>,
) -> CodegenLinkage {
    // Package-portable bodies may be emitted by their producer and consumers.
    match instance.key().template() {
        MirUnitKey::ImportedExecutable(_)
        | MirUnitKey::GeneratedLifecycle(_)
        | MirUnitKey::Predicate(_)
        | MirUnitKey::CompilerProvidedCallable(_) => CodegenLinkage::LinkOnce,
        MirUnitKey::Bound(unit) if unit.kind() == bray_bound_tree::BoundUnitKind::RuntimeDefault => {
            CodegenLinkage::LinkOnce
        }
        MirUnitKey::Bound(_)
        | MirUnitKey::ExecutableHost(_)
        | MirUnitKey::ExternalCallable(_)
        | MirUnitKey::ExternalRuntimeDefault(_) => {
            if roots.contains(instance.key()) {
                CodegenLinkage::Export
            } else {
                CodegenLinkage::Internal
            }
        }
    }
}

pub(in crate::compilation::product) enum NativeBoundaryMapping {
    Direct {
        name: BinarySymbolName,
        linkage: CodegenLinkage,
    },
    Callback {
        name: Option<BinarySymbolName>,
        linkage: CodegenLinkage,
        kind: bray_runtime_interface::NativeEntryKind,
    },
}

impl NativeBoundaryMapping {
    const fn definition_linkage(&self) -> CodegenLinkage {
        match self {
            Self::Direct { linkage, .. } => *linkage,
            Self::Callback { .. } => CALLBACK_BODY_LINKAGE,
        }
    }

    /// The linkage of the symbol that foreign code uses. It decides who can see the definition.
    const fn native_linkage(&self) -> CodegenLinkage {
        match self {
            Self::Direct { linkage, .. } | Self::Callback { linkage, .. } => *linkage,
        }
    }
}

impl Compilation {
    #[expect(
        clippy::too_many_arguments,
        reason = "an instance's linkage depends on the product's roots, reachability and platform service overrides on its target"
    )]
    pub(in crate::compilation::product) fn codegen_emitted_symbol_boundary(
        &self,
        product: &ProductIdentity,
        instance: &CodegenInstance,
        platform_overrides: &BTreeSet<bray_runtime_interface::PlatformServiceRole>,
        target: &CodegenTarget,
        roots: &BTreeSet<bray_codegen::CodegenInstanceKey>,
        reachability: &ConcreteCodegenReachability,
        cancellation: &CancellationToken,
    ) -> Result<(BinarySymbolName, CodegenLinkage, Option<CodegenNativeEntryMapping>), CodegenPreparationError> {
        match instance.mir().kind() {
            MirUnitKind::ExecutableHost(host) => Ok((host.native_entry().clone(), CodegenLinkage::Export, None)),
            MirUnitKind::Synchronous | MirUnitKind::ProtectedAsyncFrame(_) => {
                let realization = reachability
                    .instance(instance.key())
                    .expect("retained codegen instance must have a concrete realization");

                let boundary = self.codegen_native_boundary(realization, platform_overrides, cancellation)?;

                self.codegen_callable_symbol_boundary(
                    product,
                    target,
                    realization,
                    boundary,
                    default_instance_linkage(instance, roots),
                    cancellation,
                )
            }
        }
    }

    pub(in crate::compilation::product) fn codegen_callable_symbol_boundary(
        &self,
        product: &bray_symbols::ProductIdentity,
        target: &CodegenTarget,
        realization: &ConcreteCodegenInstance,
        boundary: Option<NativeBoundaryMapping>,
        default_linkage: CodegenLinkage,
        cancellation: &CancellationToken,
    ) -> Result<(BinarySymbolName, CodegenLinkage, Option<CodegenNativeEntryMapping>), CodegenPreparationError> {
        match boundary {
            Some(NativeBoundaryMapping::Callback { name, linkage, kind }) => {
                let body_name = self.generated_callable_symbol_name(
                    product,
                    target,
                    CALLBACK_BODY_LINKAGE,
                    realization,
                    cancellation,
                )?;

                let entry_name = name.unwrap_or_else(|| native_entry_name(&body_name));

                Ok((
                    body_name,
                    CALLBACK_BODY_LINKAGE,
                    Some(CodegenNativeEntryMapping::new(entry_name, linkage).with_kind(kind)),
                ))
            }
            Some(NativeBoundaryMapping::Direct { name, linkage }) => Ok((name, linkage, None)),
            None => self
                .generated_callable_symbol_name(product, target, default_linkage, realization, cancellation)
                .map(|name| (name, default_linkage, None)),
        }
    }

    pub(in crate::compilation::product) fn codegen_partition_compatibility(
        &self,
        instance: &CodegenInstance,
        realization: &ConcreteCodegenInstance,
        product: &ProductIdentity,
        roots: &BTreeSet<bray_codegen::CodegenInstanceKey>,
        cancellation: &CancellationToken,
    ) -> Result<CodegenPartitionCompatibility, CodegenPreparationError> {
        let package = self.codegen_instance_package(instance.key(), product.package(), cancellation)?;

        let (linkage, visible_linkage) = match instance.mir().kind() {
            MirUnitKind::ExecutableHost(_) => (CodegenLinkage::Export, CodegenLinkage::Export),
            MirUnitKind::Synchronous | MirUnitKind::ProtectedAsyncFrame(_) => {
                match self.codegen_native_boundary(realization, &BTreeSet::new(), cancellation)? {
                    Some(boundary) => (boundary.definition_linkage(), boundary.native_linkage()),
                    None => {
                        let linkage = default_instance_linkage(instance, roots);

                        (linkage, linkage)
                    }
                }
            }
        };

        let visibility = match visible_linkage {
            CodegenLinkage::Private => CodegenDefinitionVisibility::Unit,
            CodegenLinkage::Internal | CodegenLinkage::LinkOnce | CodegenLinkage::Common => {
                CodegenDefinitionVisibility::Product
            }
            CodegenLinkage::External
            | CodegenLinkage::Weak
            | CodegenLinkage::Fallback
            | CodegenLinkage::Import
            | CodegenLinkage::Export => CodegenDefinitionVisibility::Public,
        };

        // Imported anchors carry their producer namespace in MIR, but static
        // mappings can still attach a consumer-local finalizer source.
        let source_namespace = match instance.key().template() {
            MirUnitKey::ImportedExecutable(_)
                if realization.static_instance().is_none()
                    && !instance.mir().storages().iter().any(|storage| {
                        matches!(storage.kind(), MirStorageKind::Static(_) | MirStorageKind::NativeStatic(_))
                    }) =>
            {
                [0; 32]
            }
            _ => product.source_namespace(),
        };

        let (independent, storage_dependencies) =
            self.codegen_native_publication_metadata(instance, realization, cancellation)?;

        let mut compatibility = CodegenPartitionCompatibility::new(package, source_namespace, linkage, visibility)
            .with_native_storage_dependencies_identity(storage_dependencies);

        if independent {
            compatibility = compatibility.with_native_selection_boundary();
        }

        Ok(compatibility)
    }

    pub(in crate::compilation::product) fn codegen_selected_native_boundary(
        &self,
        selected: &crate::compilation::product::codegen::reuse::SelectedNativeUnit,
        realization: &ConcreteCodegenInstance,
        cancellation: &CancellationToken,
    ) -> Result<(BinarySymbolName, CodegenLinkage, Option<CodegenNativeEntryMapping>), CodegenPreparationError> {
        let signature = self.codegen_instance_signature(realization, cancellation)?;

        let entry = (signature.abi() != CallableAbi::Bray && signature.has_panic_report_context())
            .then(|| CodegenNativeEntryMapping::new(native_entry_name(&selected.symbol), CodegenLinkage::Import));

        // Explicit native exports are selected through their published boundary instead.
        Ok((selected.symbol.clone(), CodegenLinkage::Import, entry))
    }

    pub(in crate::compilation::product) fn codegen_native_boundary(
        &self,
        realization: &ConcreteCodegenInstance,
        platform_overrides: &BTreeSet<bray_runtime_interface::PlatformServiceRole>,
        cancellation: &CancellationToken,
    ) -> Result<Option<NativeBoundaryMapping>, CodegenPreparationError> {
        if let Some(ty) = realization.anonymous_callable_type() {
            let data = self.semantic_value_store()?.type_data(ty);

            let bray_symbols::TypeData::Callable(callable) = data else {
                panic!("anonymous callable realization must retain its callable type");
            };

            return Ok(
                (callable.abi() != CallableAbi::Bray).then_some(NativeBoundaryMapping::Callback {
                    name: None,
                    linkage: CodegenLinkage::LinkOnce,
                    kind: self.source_callback_entry_kind(realization, None, cancellation)?,
                }),
            );
        }

        let instance = realization.key();

        if matches!(
            instance.template(),
            MirUnitKey::GeneratedLifecycle(_)
                | MirUnitKey::ExecutableHost(_)
                | MirUnitKey::Predicate(_)
                | MirUnitKey::ExternalRuntimeDefault(_)
        ) {
            return Ok(None);
        }

        if instance.template().belongs_to_static() {
            return Ok(None);
        }

        if self.codegen_runtime_default_provider(instance, cancellation)?.is_some() {
            return Ok(None);
        }

        let definition = self.codegen_callable_definition(instance)?;

        let bray_symbols::CallableSymbolId::Function(function) = definition.callable_symbol() else {
            return Ok(None);
        };

        if let MirUnitKey::Bound(_) = instance.template()
            && let Some(role) = crate::compilation::foreign::runtime::runtime_role(self, function)?
        {
            let symbol = role
                .native_symbol()
                .unwrap_or_else(|| panic!("checked native InvalidSymbolName contract failed"));

            let name = BinarySymbolName::try_new(symbol)
                .unwrap_or_else(|| panic!("checked native InvalidSymbolName contract failed"));

            if let Some(kind) = bray_runtime_interface::NativeEntryKind::for_runtime_role(role) {
                return Ok(Some(NativeBoundaryMapping::Callback {
                    name: Some(name),
                    linkage: CodegenLinkage::Export,
                    kind,
                }));
            }

            return Ok(Some(NativeBoundaryMapping::Direct { name, linkage: CodegenLinkage::Export }));
        }

        let platform_service = match instance.template() {
            MirUnitKey::Bound(_) => crate::compilation::foreign::platform::platform_service_role(self, function)?,
            MirUnitKey::ImportedExecutable(key) => key.platform_service(),
            MirUnitKey::GeneratedLifecycle(_)
            | MirUnitKey::ExecutableHost(_)
            | MirUnitKey::ExternalCallable(_)
            | MirUnitKey::CompilerProvidedCallable(_)
            | MirUnitKey::Predicate(_)
            | MirUnitKey::ExternalRuntimeDefault(_) => None,
        };

        if let Some(role) = platform_service {
            let name = BinarySymbolName::try_new(role.native_symbol())
                .unwrap_or_else(|| panic!("checked native InvalidSymbolName contract failed"));

            let linkage = if platform_overrides.contains(&role) {
                CodegenLinkage::Import
            } else if matches!(instance.template(), MirUnitKey::Bound(_))
                && !self.package_source_authority().is_standard_library()
            {
                // Another package binds a service to replace the one of the standard library.
                CodegenLinkage::Export
            } else {
                CodegenLinkage::Fallback
            };

            return Ok(Some(NativeBoundaryMapping::Direct { name, linkage }));
        }

        let contract = self.foreign_callable_contract_with_cancellation(function, cancellation)?;

        if let Some(contract) = contract.value() {
            let name = contract
                .symbol()
                .identity()
                .name()
                .unwrap_or_else(|| panic!("checked native InvalidSymbolName contract failed"));

            return native_boundary_mapping(name, contract.direction(), contract.symbol().binding()).map(Some);
        }

        let boundary = self.imported_native_boundary_with_cancellation(function.into(), cancellation)?;

        if let Some(boundary) = boundary {
            let name = boundary
                .symbol()
                .identity()
                .name()
                .unwrap_or_else(|| panic!("checked native InvalidSymbolName contract failed"));

            return native_boundary_mapping(name, boundary.direction(), boundary.symbol().binding()).map(Some);
        }

        let binding_context = self.binding_context(cancellation)?;

        let signature = binding_context
            .resolve_symbol_query(bray_symbols::SymbolQueryRequest::<bray_symbols::CallableSignatureQuery>::new(
                function.into(),
            ))
            .map_err(crate::compilation::binder::binding_query_error)?;

        let values = self.semantic_value_store()?;

        let abi = match signature.value().callable_type() {
            bray_symbols::TypeExpressionTemplate::Callable(callable) => callable.abi(),
            bray_symbols::TypeExpressionTemplate::Resolved(ty) => {
                let data = values.type_data(*ty);

                let bray_symbols::TypeData::Callable(callable) = data else {
                    panic!("callable signature must retain a callable type");
                };

                callable.abi()
            }
            _ => panic!("callable signature must retain a callable type"),
        };

        Ok(
            (signature.value().invocation() == bray_symbols::CallableInvocation::Bray && abi != CallableAbi::Bray)
                .then_some(NativeBoundaryMapping::Callback {
                    name: None,
                    linkage: CodegenLinkage::LinkOnce,
                    kind: self.source_callback_entry_kind(realization, Some(function), cancellation)?,
                }),
        )
    }

    /// Selects the native entry of a source callback.
    ///
    /// Runtime source passes callbacks that foreign code cannot name only to its own native
    /// services. They run under the runtime's existing native entry, because attaching them as
    /// foreign callbacks would re-enter the runtime that called them.
    ///
    /// The standard entry of a new thread attaches that thread itself, because it has to report
    /// a refused attachment to the creating thread.
    fn source_callback_entry_kind(
        &self,
        realization: &ConcreteCodegenInstance,
        function: Option<bray_symbols::FunctionSymbolId>,
        cancellation: &CancellationToken,
    ) -> Result<bray_runtime_interface::NativeEntryKind, CodegenPreparationError> {
        use bray_runtime_interface::NativeEntryKind;

        if let Some(function) = function
            && let Some(kind) = self.thread_entry_kind(function, cancellation)?
        {
            return Ok(kind);
        }

        if !matches!(realization.key().template(), MirUnitKey::Bound(_)) || self.runtime_roles().is_empty() {
            return Ok(NativeEntryKind::ForeignCallback);
        }

        let public = match function {
            Some(function) => symbol_is_publicly_reachable(
                self.product_source_graph()?.declarations(),
                self.symbol_graph()?,
                function.into(),
            ),
            None => false,
        };

        Ok(if public {
            NativeEntryKind::ForeignCallback
        } else {
            NativeEntryKind::RuntimeValue
        })
    }

    fn thread_entry_kind(
        &self,
        function: bray_symbols::FunctionSymbolId,
        cancellation: &CancellationToken,
    ) -> Result<Option<bray_runtime_interface::NativeEntryKind>, CodegenPreparationError> {
        use bray_compiler_known::ImplementationHook;
        use bray_runtime_interface::NativeEntryKind;

        let hook = self
            .checker_context(cancellation)?
            .implementation_hook(function.into())
            .map_err(crate::fact::FactQueryError::from)?
            .filter(|hook| hook.is_available())
            .map(|hook| hook.hook());

        Ok(match hook {
            Some(ImplementationHook::NativeThreadEntry) => Some(NativeEntryKind::RuntimeValue),
            Some(ImplementationHook::AttachedThreadEntry) => Some(NativeEntryKind::ThreadCallback),
            _ => None,
        })
    }

    pub(in crate::compilation::product::realization) fn codegen_runtime_source_role(
        &self,
        instance: &bray_codegen::CodegenInstanceKey,
    ) -> Result<Option<bray_runtime_interface::RuntimeAbiRole>, CodegenPreparationError> {
        let MirUnitKey::Bound(unit) = instance.template() else {
            return Ok(None);
        };

        if self.runtime_roles().is_empty() || unit.kind() != bray_bound_tree::BoundUnitKind::CallableBody {
            return Ok(None);
        }

        let definition = self.codegen_callable_definition(instance)?;

        let bray_symbols::CallableSymbolId::Function(function) = definition.callable_symbol() else {
            return Ok(None);
        };

        crate::compilation::foreign::runtime::runtime_role(self, function).map_err(Into::into)
    }
}

#[cfg(test)]
mod tests {
    use bray_codegen::{CodegenInstance, CodegenInstanceKey, CodegenLinkage};
    use bray_ir::{
        MirBlockKind, MirHelperReference, MirImmediateValue, MirOperand, MirPredicateReference, MirSourceAnchor,
        MirTerminatorKind, MirUnitBuilder, MirUnitId, MirUnitKey, MirUnitKind,
    };
    use bray_symbols::{ConstantTermData, ConstantValueData, ConstantValueKind};
    use std::collections::BTreeSet;

    #[test]
    fn portable_predicate_definitions_use_link_once_even_as_roots() {
        let compilation = crate::test_support::compilation("module app;");

        let values = compilation
            .semantic_value_store()
            .expect("fixture compilation must provide its semantic value store");

        let boolean = compilation
            .codegen_representation_type(bray_compiler_known::RepresentationRole::ScalarBool)
            .expect("fixture type must have a code-generation representation");

        let value = values
            .intern_constant_value(ConstantValueData::new(boolean, ConstantValueKind::Boolean(true)))
            .expect("fixture constant value must be interned");

        let condition = values
            .intern_constant_term(ConstantTermData::Value(value))
            .expect("fixture constant term must be interned");

        let reference = MirPredicateReference::condition(condition, []);
        let helper = MirHelperReference::Predicate(reference.clone());
        let source = MirSourceAnchor::generated_helper(helper.clone());
        let target = bray_testing::test_mir_unit(2).target().clone();

        let mut builder = MirUnitBuilder::for_generated_helper(
            bray_mir_construction::MirConstructionCapability::obtain(),
            MirUnitId::new(2),
            MirUnitKey::Predicate(bray_ir::MirPredicateKey::new([3; 32], reference)),
            helper,
            MirUnitKind::Synchronous,
            target,
        );

        let entry = builder
            .push_block(source.clone(), MirBlockKind::Ordinary)
            .expect("fixture block must fit its identity space");

        builder.set_terminator(
            entry,
            source,
            MirTerminatorKind::Return {
                value: Some(MirOperand::Immediate {
                    value: MirImmediateValue::Boolean(true),
                    ty: boolean,
                }),
            },
        );

        let mir = builder.finish(entry);

        let instance = CodegenInstance::try_new(CodegenInstanceKey::non_generic(&mir), mir, [])
            .expect("fixture codegen instance must be valid");

        for roots in [BTreeSet::new(), BTreeSet::from([instance.key().clone()])] {
            assert_eq!(super::default_instance_linkage(&instance, &roots), CodegenLinkage::LinkOnce);
        }
    }
}
