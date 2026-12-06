use bray_compiler_known::{COMPILER_KNOWN_CATALOG, RecognizedStandardLibraryScopeId};
use bray_symbols::{
    AnySymbolId, ModuleOwnerId, ModulePathKey, PackageSymbolId,
    RecognizedStandardLibraryDeclarations, SymbolGraph,
};

use bray_binder::BindingQueryContext;
use bray_bound_tree::{
    BoundReferenceTarget, ConstructionInputId, ConstructionTarget, SelectedConstruction,
    SelectedConstructionInput,
};
use bray_checker::{ExecutionCondition, ImplementationHookResolution, TrustedCallContract};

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
        let descriptor = COMPILER_KNOWN_CATALOG
            .recognized_standard_library_declaration(self.all.descriptor(symbol)?)?;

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

        let arguments = self
            .semantic_value_store()?
            .generic_substitution_data(substitution);

        let [binding] = arguments.bindings() else {
            panic!(
                "recognized RawBuffer {definition:?} requires exactly one type argument, got {arguments:?}"
            );
        };

        let bray_symbols::GenericArgument::Type(element) = binding.argument() else {
            panic!("recognized RawBuffer {definition:?} requires an element type, got {binding:?}");
        };

        Ok(Some(element))
    }

    pub(super) fn trusted_storage_formation(
        &self,
        owner: bray_bound_tree::BoundExpressionId,
        construction: &SelectedConstruction,
        cancellation: &CancellationToken,
    ) -> Result<Option<TrustedCallContract>, FactQueryError> {
        let ConstructionTarget::Struct(structure) = construction.target() else {
            return Ok(None);
        };

        let context = self.binding_context(cancellation)?;

        let allocation =
            recognized_declaration(&context, structure.into(), "StandardRawAllocation")?;

        let buffer = recognized_declaration(&context, structure.into(), "StandardRawBuffer")?;

        if !allocation && !buffer {
            return Ok(None);
        }

        let mut contract = TrustedCallContract {
            completes: true,
            ..Default::default()
        };

        let mut fields = std::collections::BTreeMap::new();

        let staged = construction
            .inputs()
            .iter()
            .any(|input| matches!(input, SelectedConstructionInput::Default { .. }));

        for input in construction.inputs() {
            if let SelectedConstructionInput::Explicit {
                input: ConstructionInputId::StructField(field),
                ordinal,
                ..
            }
            | SelectedConstructionInput::Default {
                input: ConstructionInputId::StructField(field),
                ordinal,
                ..
            } = input
            {
                let reference = BoundReferenceTarget::Surface((*field).into());

                let site = if staged {
                    bray_bound_tree::BoundExecutionSite::CallInput {
                        expression: owner,
                        ordinal: bray_symbols::SymbolOrdinal::new(*ordinal),
                    }
                } else {
                    let SelectedConstructionInput::Explicit { expression, .. } = input else {
                        unreachable!("unstaged formation has explicit inputs");
                    };

                    (*expression).into()
                };

                contract.arguments.insert(reference, site);

                if let Some(name) = context
                    .member_name((*field).into())
                    .map_err(binding_query_error)?
                {
                    if name.as_str() == "pointer" {
                        contract.transferred_inputs.push(reference);
                    }

                    fields.insert(name.as_str(), ExecutionCondition::new(bray_checker::ExecutionConditionKind::Input(reference.into())));
                }
            }
        }

        let Some(pointer) = fields.get("pointer") else {
            contract.requirements.push(ExecutionCondition::unknown());

            return Ok(Some(contract));
        };

        let values = self.semantic_value_store()?;
        let data = values.type_data(construction.result_type());

        let bray_symbols::TypeData::Named { substitution, .. } = data else {
            unreachable!("selected structure construction retains its named result type");
        };

        let arguments = values
            .generic_substitution_data(*substitution)
            .bindings()
            .iter()
            .map(|binding| binding.argument())
            .collect::<Vec<_>>();

        let predicate = |key: &str,
                         generic: &[bray_symbols::GenericArgument],
                         arguments: Vec<ExecutionCondition>|
         -> Result<_, FactQueryError> {
            let key = bray_compiler_known::CompilerKnownDeclarationKey::try_new(key)
                .expect("closed memory predicate key is valid");

            let symbol = context
                .symbols()
                .compiler_known_provider()
                .declaration_symbol::<bray_symbols::PredicateSymbolId>(&key)
                .expect("available raw storage owner requires its core predicate declarations");

            let substitution = storage_contract_substitution(&context, symbol.into(), generic)?;

            Ok(ExecutionCondition::new(bray_checker::ExecutionConditionKind::Trusted(std::sync::Arc::new(
                ExecutionCondition::new(bray_checker::ExecutionConditionKind::Predicate(symbol.into(), substitution, arguments.into())),
            ))))
        };

        if allocation {
            let (Some(bytes), Some(align)) = (fields.get("bytes"), fields.get("align")) else {
                contract.requirements.push(ExecutionCondition::unknown());

                return Ok(Some(contract));
            };

            contract.requirements.push(predicate(
                "OwnedAllocation",
                &[],
                vec![pointer.clone(), bytes.clone(), align.clone()],
            )?);
        } else {
            let (Some(capacity), Some(initialized)) =
                (fields.get("capacity"), fields.get("initialized"))
            else {
                contract.requirements.push(ExecutionCondition::unknown());

                return Ok(Some(contract));
            };

            let owner = context
                .containing_symbol(structure.into())
                .map_err(binding_query_error)?
                .expect("selected storage owner belongs to its recognized module");

            let usize = self.compiler_known_type(bray_compiler_known::RepresentationRole::ScalarUsize)?;

            let layout_query = |name: &str| -> Result<_, FactQueryError> {
                let bray_symbols::MemberLookupResult::Found(symbol) = context
                    .lookup_member(owner, name)
                    .map_err(binding_query_error)?
                else {
                    return Ok(ExecutionCondition::unknown());
                };

                let definition = bray_symbols::CallableDefinitionId::try_new(symbol)
                    .expect("standard memory layout query is callable");

                let substitution = storage_contract_substitution(&context, symbol, &arguments)?;

                Ok(ExecutionCondition::new(bray_checker::ExecutionConditionKind::Call(
                    bray_symbols::CallableInstanceData::new(definition, substitution),
                    None,
                    std::sync::Arc::new([]),
                    [].into(),
                    Some(bray_checker::ExecutionCallResult::new(values, usize)),
                )))
            };

            let bytes = ExecutionCondition::new(bray_checker::ExecutionConditionKind::Operation(
                bray_bound_tree::BoundOperator::Multiply,
                vec![layout_query("stride_of")?, capacity.clone()].into(),
            ));

            contract.requirements.extend([
                predicate(
                    "OwnedAllocation",
                    &[],
                    vec![pointer.clone(), bytes, layout_query("align_of")?],
                )?,
                predicate(
                    "ValidWrite",
                    &arguments,
                    vec![pointer.clone(), capacity.clone()],
                )?,
                predicate("AlignedFor", &arguments, vec![pointer.clone()])?,
                predicate(
                    "InitializedRangeAs",
                    &arguments,
                    vec![pointer.clone(), initialized.clone()],
                )?,
                ExecutionCondition::new(bray_checker::ExecutionConditionKind::Operation(
                    bray_bound_tree::BoundOperator::LessEqual,
                    vec![initialized.clone(), capacity.clone()].into(),
                )),
            ]);
        }

        for condition in &contract.requirements {
            if matches!(condition.kind(), bray_checker::ExecutionConditionKind::Trusted(_)) {
                contract.guarantees.push(condition.clone());

                contract
                    .witness_subjects
                    .push((condition.clone(), ExecutionCondition::result()));
            } else {
                contract.postconditions.push(condition.clone());
            }
        }

        Ok(Some(contract))
    }
}

fn storage_contract_substitution(
    context: &CompilationBindingContext<'_>,
    symbol: AnySymbolId,
    arguments: &[bray_symbols::GenericArgument],
) -> Result<bray_symbols::GenericSubstitutionId, FactQueryError> {
    let parameters = if context.symbols().symbol_key(symbol).is_some() {
        super::binder::generic_parameter_ids(context.symbols(), symbol)
    } else {
        super::binder::generic_parameter_ids(
            context
                .imported_symbols()
                .map_err(binding_query_error)?
                .expect("selected imported storage contract retains its provider"),
            symbol,
        )
    }
    .map_err(binding_query_error)?;

    let owner = bray_symbols::GenericOwnerId::try_new(symbol)
        .expect("storage contract declaration owns its generic parameters");

    let substitution = bray_symbols::GenericSubstitutionData::try_new(
        owner,
        parameters,
        arguments.iter().copied(),
    )
    .expect("closed storage contract has its declared generic arity");

    context
        .semantic_values()
        .intern_generic_substitution(substitution)
        .map_err(FactQueryError::SemanticValueStore)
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

    let bray_compiler_known::RecognizedStandardLibraryDeclarationOwner::Scope(scope) =
        descriptor.owner()
    else {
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
            context
                .compilation()
                .package_source_authority()
                .is_standard_library()
                && context
                    .member_name(symbol)
                    .map_err(binding_query_error)?
                    .map(bray_symbols::SymbolName::as_str)
                    == descriptor.identity().name()
                && matches!(owner.data(), bray_symbols::SymbolKeyData::Module { owner: bray_symbols::SymbolRootKey::Package(package), path: module } if package.as_str() == bray_standard_library::PUBLIC_STANDARD_LIBRARY_PACKAGE_IDENTITY && module.segments().eq(path.segments()))
        }
        bray_symbols::SymbolKeyData::External(key) => {
            if key.package_identity().as_str()
                != bray_standard_library::PUBLIC_STANDARD_LIBRARY_PACKAGE_IDENTITY
            {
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
    let path = ModulePathKey::try_new(scope.path().segments())?;
    let module = symbols.module_by_path(ModuleOwnerId::from(package), &path)?;

    Some(module.id().into())
}
