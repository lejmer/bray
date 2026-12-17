use bray_compiler_known::{COMPILER_KNOWN_CATALOG, RecognizedStandardLibraryScopeId};
use bray_symbols::{
    AnySymbolId, ModuleOwnerId, ModulePathKey, PackageSymbolId, RecognizedStandardLibraryDeclarations, SymbolGraph,
};

use bray_binder::BindingQueryContext;
use bray_checker::ImplementationHookResolution;

use super::Compilation;
use super::binder::{CompilationBindingContext, binding_query_error};
use crate::fact::{CancellationToken, FactQueryError};

/// Imported standard-library declarations recognized for every target and for the selected one.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(in crate::compilation) struct ImportedStandardLibraryRecognition {
    pub(in crate::compilation) all: RecognizedStandardLibraryDeclarations,
    pub(in crate::compilation) available: RecognizedStandardLibraryDeclarations,
}

impl std::hash::Hash for ImportedStandardLibraryRecognition {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        // The matches identify the recognition. Hashing the shared imported
        // skeleton again would repeat the import fingerprint.
        self.all.declarations().hash(state);
        self.available.declarations().hash(state);
    }
}

impl ImportedStandardLibraryRecognition {
    /// Returns the implementation hook of a recognized declaration and whether the selected target
    /// provides that declaration.
    pub(in crate::compilation) fn implementation_hook(
        &self,
        symbol: AnySymbolId,
    ) -> Option<ImplementationHookResolution> {
        let descriptor =
            COMPILER_KNOWN_CATALOG.recognized_standard_library_declaration(self.all.descriptor(symbol)?)?;

        Some(ImplementationHookResolution::new(
            descriptor.implementation_hook()?,
            self.available.descriptor(symbol).is_some(),
        ))
    }

    /// Returns the recognized callable that implements a hook, when the selected target provides it.
    pub(in crate::compilation) fn callable(
        &self,
        hook: bray_compiler_known::ImplementationHook,
    ) -> Option<bray_symbols::CallableSymbolId> {
        let descriptor = COMPILER_KNOWN_CATALOG
            .recognized_standard_library_declarations()
            .iter()
            .find(|descriptor| descriptor.implementation_hook() == Some(hook))?;

        self.available
            .declaration_symbol::<bray_symbols::FunctionSymbolId>(descriptor.key())
            .and_then(|function| bray_symbols::CallableSymbolId::try_from_any(function.into()))
    }
}

impl Compilation {
    pub(in crate::compilation) fn raw_buffer_element(
        &self,
        definition: bray_symbols::NamedTypeSymbolId,
        substitution: bray_symbols::GenericSubstitutionId,
        cancellation: &CancellationToken,
    ) -> Result<Option<bray_symbols::TypeId>, FactQueryError> {
        let context = self.binding_context(cancellation)?;

        if !recognized_declaration(&context, definition.into_any(), "StandardRawBuffer")? {
            return Ok(None);
        }

        let arguments = self.semantic_value_store()?.generic_substitution_data(substitution);

        let [binding] = arguments.bindings() else {
            panic!("recognized RawBuffer {definition:?} requires exactly one type argument, got {arguments:?}");
        };

        let bray_symbols::GenericArgument::Type(element) = binding.argument() else {
            panic!("recognized RawBuffer {definition:?} requires an element type, got {binding:?}");
        };

        Ok(Some(element))
    }
}

pub(super) fn recognized_declaration(
    context: &CompilationBindingContext<'_>,
    symbol: AnySymbolId,
    key: &str,
) -> Result<bool, FactQueryError> {
    let key = bray_compiler_known::RecognizedStandardLibraryDeclarationKey::try_new(key)
        .expect("recognized declaration key is valid");

    let descriptor = COMPILER_KNOWN_CATALOG
        .recognized_standard_library_declaration_by_key(&key)
        .expect("recognized declaration is present");

    let bray_compiler_known::RecognizedStandardLibraryDeclarationOwner::Scope(scope) = descriptor.owner() else {
        unreachable!("recognized declaration belongs directly to its standard-library scope");
    };

    let path = COMPILER_KNOWN_CATALOG
        .recognized_standard_library_scope(scope)
        .expect("recognized owner has a scope")
        .path();

    let Some(symbol_key) = context.symbol_key(symbol).map_err(binding_query_error)? else {
        return Ok(false);
    };

    Ok(match symbol_key.data() {
        bray_symbols::SymbolKeyData::SourceDeclaration { owner, .. } => {
            context.compilation().package_source_authority().is_standard_library()
                && context
                    .member_name(symbol)
                    .map_err(binding_query_error)?
                    .map(bray_symbols::SymbolName::as_str)
                    == descriptor.identity().name()
                && matches!(owner.data(), bray_symbols::SymbolKeyData::Module { owner: bray_symbols::SymbolRootKey::Package(package), path: module } if package.as_str() == bray_standard_library::PUBLIC_STANDARD_LIBRARY_PACKAGE_IDENTITY && module.segments().eq(path.segments()))
        }
        bray_symbols::SymbolKeyData::External(key) => {
            if key.package_identity().as_str() != bray_standard_library::PUBLIC_STANDARD_LIBRARY_PACKAGE_IDENTITY {
                return Ok(false);
            }

            context
                .compilation()
                .imported_standard_library_recognition(context.cancellation())?
                .and_then(|recognition| recognition.available.descriptor(symbol))
                == Some(descriptor.id())
        }
        _ => false,
    })
}

pub(super) fn source_standard_library_scope_owner(
    symbols: &SymbolGraph,
    package: PackageSymbolId,
    scope: RecognizedStandardLibraryScopeId,
) -> Option<AnySymbolId> {
    let scope = COMPILER_KNOWN_CATALOG.recognized_standard_library_scope(scope)?;

    // Catalog paths hold one or more catalog identifiers.
    let path = ModulePathKey::try_new(scope.path().segments())
        .unwrap_or_else(|error| panic!("recognized standard-library scope path: {error:?}"));

    let module = symbols.module_by_path(ModuleOwnerId::from(package), &path)?;

    Some(module.id().into())
}
