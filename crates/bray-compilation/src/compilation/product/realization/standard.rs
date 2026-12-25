use bray_codegen::CodegenTarget;
use bray_compiler_known::{
    COMPILER_KNOWN_CATALOG, RecognizedStandardLibraryDeclarationKey, RecognizedStandardLibraryDeclarationOwner,
};
use bray_ir::MirStandardLibraryHelper;
use bray_symbols::{
    CallableDefinitionId, CallableInstanceData, ExactSymbolId, FunctionSymbolId, MemberLookupResult, PackageIdentity,
};

use super::super::super::{CodegenPreparationError, Compilation};
use super::super::specialization::ConcreteCodegenInstance;
use crate::compilation::standard_library::source_standard_library_scope_owner;
use crate::compilation::substitution::empty_substitution;
use crate::fact::CancellationToken;

impl Compilation {
    pub(super) fn concrete_standard_library_helper(
        &self,
        helper: MirStandardLibraryHelper,
        target: &CodegenTarget,
        cancellation: &CancellationToken,
    ) -> Result<ConcreteCodegenInstance, CodegenPreparationError> {
        let callable = self.standard_library_helper_callable(helper, cancellation)?;

        self.concrete_codegen_callable(callable, [], target, cancellation)
    }

    pub(in crate::compilation) fn standard_library_helper_callable(
        &self,
        helper: MirStandardLibraryHelper,
        cancellation: &CancellationToken,
    ) -> Result<CallableInstanceData, CodegenPreparationError> {
        let key = RecognizedStandardLibraryDeclarationKey::try_new(standard_library_helper_key(helper))
            .expect("every standard library helper has a valid catalog key");

        let function = if self.package_source_authority().is_standard_library()
            && bray_standard_library::is_public_standard_library_package(self.package_identity())
        {
            self.source_standard_library_function(&key)?
        } else {
            self.imported_standard_library_function(&key, cancellation)?
        };

        let definition = function
            .and_then(|function| CallableDefinitionId::try_new(function.into()))
            .unwrap_or_else(|| panic!("the standard library doesn't declare {helper:?}"));

        let substitution = empty_substitution(self.semantic_value_store()?, definition.symbol())?;

        Ok(CallableInstanceData::new(definition, substitution))
    }

    fn source_standard_library_function(
        &self,
        key: &RecognizedStandardLibraryDeclarationKey,
    ) -> Result<Option<FunctionSymbolId>, CodegenPreparationError> {
        let Some(descriptor) = COMPILER_KNOWN_CATALOG.recognized_standard_library_declaration_by_key(key) else {
            return Ok(None);
        };

        let RecognizedStandardLibraryDeclarationOwner::Scope(scope) = descriptor.owner() else {
            return Ok(None);
        };

        let graph = self.symbol_graph()?;

        let Some(package) = graph
            .packages()
            .iter()
            .find(|package| package.identity() == self.package_identity())
        else {
            return Ok(None);
        };

        let Some(owner) = source_standard_library_scope_owner(graph, package.id(), scope) else {
            return Ok(None);
        };

        let Some(name) = descriptor.identity().name() else {
            return Ok(None);
        };

        let MemberLookupResult::Found(symbol) = graph.lookup_member(owner, name) else {
            return Ok(None);
        };

        Ok(FunctionSymbolId::try_from_any(symbol))
    }

    fn imported_standard_library_function(
        &self,
        key: &RecognizedStandardLibraryDeclarationKey,
        cancellation: &CancellationToken,
    ) -> Result<Option<FunctionSymbolId>, CodegenPreparationError> {
        let Some(package) = PackageIdentity::try_new(bray_standard_library::PUBLIC_STANDARD_LIBRARY_PACKAGE_IDENTITY)
        else {
            return Ok(None);
        };

        let imported = self.imported_symbol_skeleton_result_with_cancellation(cancellation)?;

        if imported.diagnostics().has_errors() {
            // Preserve the dependency's exact failure beyond the borrowed query result.
            return Err(CodegenPreparationError::Diagnostics(imported.diagnostics().clone()));
        }

        if !imported
            .value()
            .as_ref()
            .is_some_and(|imported| imported.package_by_identity(&package).is_some())
        {
            if self.dependency_interfaces().iter().any(|input| input.package() == &package) {
                return Ok(None);
            }

            return Err(CodegenPreparationError::MissingStandardLibrary);
        };

        Ok(self
            .imported_standard_library_recognition(cancellation)?
            .and_then(|recognition| recognition.available.declaration_symbol(key)))
    }
}

fn standard_library_helper_key(helper: MirStandardLibraryHelper) -> &'static str {
    match helper {
        MirStandardLibraryHelper::MemoryAllocate => "StandardRuntimeMemoryAllocate",
        MirStandardLibraryHelper::MemoryReallocate => "StandardRuntimeMemoryReallocate",
        MirStandardLibraryHelper::MemoryDeallocate => "StandardRuntimeMemoryDeallocate",
        MirStandardLibraryHelper::StringScalarCount => "StandardRuntimeStringScalarCount",
        MirStandardLibraryHelper::StringEquals => "StandardRuntimeStringEquals",
        MirStandardLibraryHelper::StringCompare => "StandardRuntimeStringCompare",
        MirStandardLibraryHelper::StringScalarAt => "StandardRuntimeStringScalarAt",
        MirStandardLibraryHelper::StringScalarSlice => "StandardRuntimeStringScalarSlice",
        MirStandardLibraryHelper::StringFromUtf8 => "StandardRuntimeStringFromUtf8",
        MirStandardLibraryHelper::CharacterScalarValue => "StandardRuntimeCharacterScalarValue",
        MirStandardLibraryHelper::CharacterFromScalarValue => "StandardRuntimeCharacterFromScalarValue",
        MirStandardLibraryHelper::CharacterUtf8Length => "StandardRuntimeCharacterUtf8Length",
        MirStandardLibraryHelper::CharacterUtf8Byte => "StandardRuntimeCharacterUtf8Byte",
        MirStandardLibraryHelper::CharacterIsAlphabetic => "StandardRuntimeCharacterIsAlphabetic",
        MirStandardLibraryHelper::CharacterIsNumeric => "StandardRuntimeCharacterIsNumeric",
        MirStandardLibraryHelper::CharacterIsWhitespace => "StandardRuntimeCharacterIsWhitespace",
    }
}

#[cfg(test)]
mod tests {
    use bray_binder::BindingQueryContext;
    use bray_compiler_known::{COMPILER_KNOWN_CATALOG, RecognizedStandardLibraryDeclarationKey};
    use bray_diagnostics::DiagnosticBag;
    use bray_ir::MirStandardLibraryHelper;
    use bray_symbols::{ExecutionProperty, PackageIdentity, TypeData};

    use crate::compilation::generic_constraint::KnownConditions;
    use crate::fact::CancellationToken;
    use crate::test_support::{RUNTIME_MEMORY_SOURCE, source_input};
    use crate::{Compilation, CompilationRequest};

    #[test]
    fn demanded_helpers_report_an_absent_standard_library_dependency() {
        let compilation = crate::test_support::compilation("module app; func value() -> u8 { return 1; }");

        for helper in MirStandardLibraryHelper::ALL {
            assert!(matches!(
                compilation.standard_library_helper_callable(helper, &CancellationToken::new()),
                Err(crate::CodegenPreparationError::MissingStandardLibrary)
            ));
        }
    }

    #[test]
    fn every_mir_standard_library_helper_has_a_catalog_declaration() {
        for helper in MirStandardLibraryHelper::ALL {
            let key = RecognizedStandardLibraryDeclarationKey::try_new(super::standard_library_helper_key(helper))
                .unwrap_or_else(|| panic!("standard-library helper key must be valid"));

            assert!(
                COMPILER_KNOWN_CATALOG
                    .recognized_standard_library_declaration_by_key(&key)
                    .is_some(),
                "{helper:?} has no catalog declaration",
            );
        }
    }

    /// The compiler reads no outcome after these calls and reserves no room for a panic report.
    #[test]
    fn the_functions_that_free_and_reallocate_memory_promise_total() {
        let compilation = crate::test_support::production_standard_library_compilation(
            crate::SelectedTarget::baseline(),
            "module app;",
        );

        let cancellation = CancellationToken::new();

        let context = compilation
            .binding_context(&cancellation)
            .unwrap_or_else(|error| panic!("the standard library must bind: {error:?}"));

        for helper in [
            MirStandardLibraryHelper::MemoryDeallocate,
            MirStandardLibraryHelper::MemoryReallocate,
        ] {
            let callable = compilation
                .standard_library_helper_callable(helper, &cancellation)
                .unwrap_or_else(|error| panic!("the standard library must declare {helper:?}: {error:?}"));

            let signature = compilation
                .resolve_callable_instance_signature(
                    &context,
                    callable,
                    &KnownConditions::default(),
                    &mut DiagnosticBag::new(),
                )
                .unwrap_or_else(|error| panic!("the signature must resolve: {error:?}"))
                .expect("a memory function has a signature");

            let TypeData::Callable(callable) = context.semantic_values().type_data(signature.callable_type()) else {
                panic!("a function has a callable type");
            };

            assert!(
                callable
                    .phase_behaviors()
                    .invocation()
                    .execution_properties()
                    .contains(&ExecutionProperty::Total),
                "{helper:?} promises total"
            );
        }
    }

    #[test]
    fn source_runtime_memory_helpers_are_recognized() {
        let package = PackageIdentity::try_new(bray_standard_library::PUBLIC_STANDARD_LIBRARY_PACKAGE_IDENTITY)
            .unwrap_or_else(|| panic!("standard-library package identity must be valid"));

        let source = source_input(RUNTIME_MEMORY_SOURCE, 0);

        let request = CompilationRequest::new(package, vec![source]).with_standard_library_source_authority();

        let compilation = Compilation::load(request);

        assert!(
            !compilation.check_diagnostics().has_errors(),
            "{:#?}",
            compilation.check_diagnostics()
        );

        let target = compilation
            .selected_target()
            .codegen_target()
            .unwrap_or_else(|error| panic!("code generation target must resolve: {error:?}"));

        for helper in [
            MirStandardLibraryHelper::MemoryAllocate,
            MirStandardLibraryHelper::MemoryReallocate,
            MirStandardLibraryHelper::MemoryDeallocate,
        ] {
            compilation
                .concrete_standard_library_helper(helper, &target, &CancellationToken::new())
                .unwrap_or_else(|error| panic!("runtime memory helper must realize: {error:?}"));
        }
    }
}
