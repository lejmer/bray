use super::common::validate_record_count;
use crate::semantic::codec::common::{SemanticDecodeContext, map_wire_error};
use crate::semantic::codec::record::RecordTable;
use crate::semantic::codec::traversal::decode_value;
use crate::semantic::model::InterfaceSemantics;
use crate::wire::WireReader;
use crate::{InterfaceValidationError, ValidatedInterfaceSection};

pub(super) struct TypeRecordTables<'bytes> {
    pub(super) substitutions: RecordTable<'bytes>,
    pub(super) trait_applications: RecordTable<'bytes>,
    pub(super) callable_instances: RecordTable<'bytes>,
    pub(super) implementation_instances: RecordTable<'bytes>,
    pub(super) types: RecordTable<'bytes>,
}

pub(super) fn decode_type_tables<'bytes>(
    section: ValidatedInterfaceSection<'bytes>,
    context: &mut SemanticDecodeContext,
) -> Result<TypeRecordTables<'bytes>, InterfaceValidationError> {
    let mut reader = WireReader::new(section.bytes());

    let substitutions = RecordTable::read_from(&mut reader, context, section.tag())?;
    let trait_applications = RecordTable::read_from(&mut reader, context, section.tag())?;
    let callable_instances = RecordTable::read_from(&mut reader, context, section.tag())?;
    let implementation_instances = RecordTable::read_from(&mut reader, context, section.tag())?;
    let types = RecordTable::read_from(&mut reader, context, section.tag())?;

    validate_record_count(
        section,
        [
            substitutions.len(),
            trait_applications.len(),
            callable_instances.len(),
            implementation_instances.len(),
            types.len(),
        ],
    )?;

    reader.finish().map_err(map_wire_error)?;

    Ok(TypeRecordTables {
        substitutions,
        trait_applications,
        callable_instances,
        implementation_instances,
        types,
    })
}

pub(super) fn decode_types(
    section: ValidatedInterfaceSection<'_>,
    context: &mut SemanticDecodeContext,
) -> Result<InterfaceSemantics, InterfaceValidationError> {
    let tables = decode_type_tables(section, context)?;

    let substitutions = tables.substitutions.decode_all(context, decode_value)?;

    let trait_applications = tables.trait_applications.decode_all(context, decode_value)?;

    let callable_instances = tables.callable_instances.decode_all(context, decode_value)?;

    let implementation_instances = tables.implementation_instances.decode_all(context, decode_value)?;

    let types = tables.types.decode_all(context, decode_value)?;

    Ok(InterfaceSemantics::new()
        .with_applications(substitutions, trait_applications, callable_instances, implementation_instances)
        .with_values(types, [], []))
}

pub(super) struct ConstantRecordTables<'bytes> {
    pub(super) values: RecordTable<'bytes>,
    pub(super) terms: RecordTable<'bytes>,
}

pub(super) fn decode_constant_tables<'bytes>(
    section: ValidatedInterfaceSection<'bytes>,
    context: &mut SemanticDecodeContext,
) -> Result<ConstantRecordTables<'bytes>, InterfaceValidationError> {
    let mut reader = WireReader::new(section.bytes());

    let values = RecordTable::read_from(&mut reader, context, section.tag())?;
    let terms = RecordTable::read_from(&mut reader, context, section.tag())?;

    validate_record_count(section, [values.len(), terms.len()])?;

    reader.finish().map_err(map_wire_error)?;

    Ok(ConstantRecordTables { values, terms })
}

pub(super) fn decode_constants(
    section: ValidatedInterfaceSection<'_>,
    context: &mut SemanticDecodeContext,
    semantics: &mut InterfaceSemantics,
) -> Result<(), InterfaceValidationError> {
    let tables = decode_constant_tables(section, context)?;

    let values = tables.values.decode_all(context, decode_value)?;
    let terms = tables.terms.decode_all(context, decode_value)?;

    semantics.constant_values = values.into();
    semantics.constant_terms = terms.into();

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::decode_semantics;
    use super::super::test_support::{
        OwnedSection, Resolver, encoded_section_views, interface_surface, local_by_kind as symbol_reference,
        owned_section_views, owned_sections, record_range,
    };
    use crate::semantic::codec::encode_semantics;
    use crate::test_support::{callable_type, module_key as test_module_key, named_key};
    use crate::{
        DependencyInterfaceId, InterfaceAbiDependency, InterfaceCallableContract, InterfaceConstantTerm,
        InterfaceConstantValue, InterfaceConstantValueId, InterfaceConstantValueKind, InterfaceConstraint,
        InterfaceGenericSubstitution, InterfaceGenericSubstitutionId, InterfaceImplementationRecord,
        InterfaceSemanticInternError, InterfaceSemantics, InterfaceSourceProvenance, InterfaceSymbolReference,
        InterfaceTargetPropertyDependency, InterfaceTraitApplication, InterfaceTraitApplicationId, InterfaceType,
        InterfaceTypeId, InterfaceValidationError, InterfaceValidationLimits,
    };
    use bray_symbols::{
        CallableAbi, CallableExecution, ConstantSymbolId, ConstantTermData, ConstantValueKind, ExternalSymbolKey,
        FunctionSymbolId, InherentImplementationSymbolId, IntegerConstant, IntegerSign, ModuleSymbolId,
        NamedTypeSymbolId, PackageIdentity, PackageSymbolId, SelfTypeContext, SemanticValueStore, StructFieldSymbolId,
        StructSymbolId, SymbolId, SymbolKind, SymbolName, SymbolOrdinal, TargetSizedIntegerType, TraitSymbolId,
        TypeData, UnionPayloadFieldSymbolId, UnionSymbolId, UnionVariantSymbolId,
    };
    use bray_symbols::{
        CallableContractClause, CallableContractSet, CallableExecutionPromise, CallableExecutionRequirement,
        CallablePhaseBehavior, CallablePhaseBehaviors, CheckedConstraint, PredicateSemanticSummary,
    };

    #[test]
    fn semantic_sections_round_trip_and_intern_without_persisting_local_value_ids() {
        let (surface, semantics) = fixture();

        let limits = InterfaceValidationLimits::default();

        let sections = encode_semantics(&semantics, &surface, limits)
            .unwrap_or_else(|error| panic!("semantic encoding failed: {error:?}"));

        let views = encoded_section_views(&sections);

        let decoded = decode_semantics(&views, &surface, limits)
            .unwrap_or_else(|error| panic!("semantic decoding failed: {error:?}"));

        assert_eq!(decoded, semantics);

        let store =
            SemanticValueStore::try_new().unwrap_or_else(|error| panic!("semantic store creation failed: {error:?}"));

        let resolver = resolver(&surface);

        let imported = decoded
            .intern(&store, &resolver, &std::collections::BTreeSet::new())
            .unwrap_or_else(|error| panic!("semantic interning failed: {error:?}"));

        assert_eq!(imported.types().len(), 4);
        assert_eq!(imported.constant_values().len(), 1);
        assert_eq!(imported.constant_terms().len(), 1);
        assert_eq!(imported.constraints().len(), 1);
        assert_eq!(imported.callable_contracts().len(), 1);

        let callable_contract = imported.callable_contracts()[0].contract();

        assert_eq!(callable_contract.invocation_preconditions().len(), 1);
        assert_eq!(callable_contract.static_constraints().len(), 1);

        assert!(
            callable_contract.static_constraints()[0]
                .trait_satisfaction_requirement()
                .is_some()
        );

        assert_eq!(callable_contract.normal_completion_postconditions().len(), 1);

        assert_eq!(
            callable_contract
                .deferred_execution_behavior()
                .map(|behavior| behavior.may_unwind()),
            Some(true)
        );

        let contextual = store.type_data(imported.types()[1]);

        assert_eq!(
            contextual,
            &TypeData::ContextualSelf(SelfTypeContext::NamedType(NamedTypeSymbolId::Struct(
                StructSymbolId::from_symbol_id(symbol_id(&surface, SymbolKind::Struct))
            )))
        );

        let generator = store.type_data(imported.types()[2]);

        assert_eq!(generator, &TypeData::Generator(imported.types()[0]));

        let callable = store.type_data(imported.types()[3]);

        let TypeData::Callable(callable) = callable else {
            panic!("fourth imported type must be callable");
        };

        assert_eq!(callable.execution(), CallableExecution::Asynchronous);

        assert!(callable.phase_behaviors().deferred_execution().is_some());

        let deferred = callable
            .phase_behaviors()
            .deferred_execution()
            .unwrap_or_else(|| panic!("async callable type must retain deferred behavior"));

        assert!(deferred.may_unwind());

        assert_eq!(deferred.execution_requirements().len(), 1);
    }

    #[test]
    fn target_sized_integer_terms_reject_invalid_types_and_round_trip() {
        let surface = interface_surface(package_identity(), [], []);

        let semantics = InterfaceSemantics::new().with_values(
            [],
            [],
            [InterfaceConstantTerm::IntegerLiteral {
                ty: TargetSizedIntegerType::Usize,
                value: IntegerConstant::new(IntegerSign::NonNegative, [4]),
            }],
        );

        let limits = InterfaceValidationLimits::default();

        let sections = encode_semantics(&semantics, &surface, limits)
            .unwrap_or_else(|error| panic!("semantic encoding failed: {error:?}"));

        let views = encoded_section_views(&sections);

        let decoded = decode_semantics(&views, &surface, limits)
            .unwrap_or_else(|error| panic!("semantic decoding failed: {error:?}"));

        assert_eq!(decoded, semantics);

        let mut malformed = owned_sections(&sections);

        let Some((_, _, constants)) = malformed
            .iter_mut()
            .find(|(tag, _, _)| *tag == crate::InterfaceSectionTag::Constants)
        else {
            panic!("constant section must be encoded");
        };

        constants[12..16].copy_from_slice(&3_u32.to_le_bytes());

        assert_eq!(
            decode_owned(&malformed, &surface, limits),
            Err(crate::InterfaceValidationError::TrailingBytes {
                context: crate::InterfaceValidationContext::Section(
                    crate::InterfaceSectionTag::SemanticRecordDirectory,
                ),
                offset: 19,
                count: 14,
            })
        );

        let store =
            SemanticValueStore::try_new().unwrap_or_else(|error| panic!("semantic store creation failed: {error:?}"));

        let imported = decoded
            .intern(&store, &resolver(&surface), &std::collections::BTreeSet::new())
            .unwrap_or_else(|error| panic!("semantic interning failed: {error:?}"));

        let term = store.constant_term_data(imported.constant_terms()[0]);

        assert!(matches!(
            term,
            ConstantTermData::IntegerLiteral {
                ty: TargetSizedIntegerType::Usize,
                value,
            } if value.magnitude() == [4]
        ));
    }

    #[test]
    fn scalar_conversion_terms_round_trip_and_intern() {
        let surface = interface_surface(package_identity(), [], []);

        let semantics = InterfaceSemantics::new().with_values(
            [InterfaceType::Tuple([].into())],
            [InterfaceConstantValue::new(
                InterfaceTypeId::new(0),
                InterfaceConstantValueKind::Unit,
            )],
            [
                InterfaceConstantTerm::Value(InterfaceConstantValueId::new(0)),
                InterfaceConstantTerm::Conversion {
                    operand: crate::InterfaceConstantTermId::new(0),
                    target: InterfaceTypeId::new(0),
                },
            ],
        );

        let limits = InterfaceValidationLimits::default();

        let sections = encode_semantics(&semantics, &surface, limits)
            .unwrap_or_else(|error| panic!("semantic encoding failed: {error:?}"));

        let views = encoded_section_views(&sections);

        let decoded = decode_semantics(&views, &surface, limits)
            .unwrap_or_else(|error| panic!("semantic decoding failed: {error:?}"));

        assert_eq!(decoded, semantics);

        let store =
            SemanticValueStore::try_new().unwrap_or_else(|error| panic!("semantic store creation failed: {error:?}"));

        let imported = decoded
            .intern(&store, &resolver(&surface), &std::collections::BTreeSet::new())
            .unwrap_or_else(|error| panic!("semantic interning failed: {error:?}"));

        let term = store.constant_term_data(imported.constant_terms()[1]);

        assert!(matches!(
            term,
            ConstantTermData::Conversion { operand, target }
                if *operand == imported.constant_terms()[0] && *target == imported.types()[0]
        ));
    }

    #[test]
    fn aggregate_values_and_open_terms_round_trip_with_field_identities() {
        let surface = semantic_surface([]);
        let structure_field = symbol_reference(&surface, SymbolKind::StructField);
        let variant = symbol_reference(&surface, SymbolKind::UnionVariant);
        let payload_field = symbol_reference(&surface, SymbolKind::UnionPayloadField);

        let semantics = InterfaceSemantics::new().with_values(
            [InterfaceType::Tuple([].into())],
            [
                InterfaceConstantValue::new(InterfaceTypeId::new(0), InterfaceConstantValueKind::Unit),
                InterfaceConstantValue::new(
                    InterfaceTypeId::new(0),
                    InterfaceConstantValueKind::Product(
                        [(structure_field.clone(), InterfaceConstantValueId::new(0))].into(),
                    ),
                ),
                InterfaceConstantValue::new(
                    InterfaceTypeId::new(0),
                    InterfaceConstantValueKind::Union {
                        variant: variant.clone(),
                        fields: [(payload_field.clone(), InterfaceConstantValueId::new(0))].into(),
                    },
                ),
            ],
            [
                InterfaceConstantTerm::Value(InterfaceConstantValueId::new(0)),
                InterfaceConstantTerm::Product([(structure_field, crate::InterfaceConstantTermId::new(0))].into()),
                InterfaceConstantTerm::Union {
                    variant,
                    fields: [(payload_field, crate::InterfaceConstantTermId::new(0))].into(),
                },
            ],
        );

        let limits = InterfaceValidationLimits::default();

        let sections = encode_semantics(&semantics, &surface, limits)
            .unwrap_or_else(|error| panic!("aggregate semantic encoding failed: {error:?}"));

        let views = encoded_section_views(&sections);

        let decoded = decode_semantics(&views, &surface, limits)
            .unwrap_or_else(|error| panic!("aggregate semantic decoding failed: {error:?}"));

        assert_eq!(decoded, semantics);

        let store =
            SemanticValueStore::try_new().unwrap_or_else(|error| panic!("semantic store creation failed: {error:?}"));

        let imported = decoded
            .intern(&store, &resolver(&surface), &std::collections::BTreeSet::new())
            .unwrap_or_else(|error| panic!("aggregate semantic interning failed: {error:?}"));

        let product = store.constant_value_data(imported.constant_values()[1]);

        let ConstantValueKind::Product(fields) = product.kind() else {
            panic!("second aggregate constant must remain a product");
        };

        assert!(matches!(
            fields.as_ref(),
            [field] if field.0.kind() == SymbolKind::StructField
                && field.1 == imported.constant_values()[0]
        ));

        let union = store.constant_term_data(imported.constant_terms()[2]);

        assert!(matches!(
            union,
            ConstantTermData::Union { variant, fields }
                if variant.kind() == SymbolKind::UnionVariant
                    && matches!(
                        fields.as_ref(),
                        [field] if field.0.kind() == SymbolKind::UnionPayloadField
                            && field.1 == imported.constant_terms()[0]
                    )
        ));
    }

    #[test]
    fn semantic_interning_rejects_wrong_symbol_categories() {
        let (surface, semantics) = fixture();

        let store =
            SemanticValueStore::try_new().unwrap_or_else(|error| panic!("semantic store creation failed: {error:?}"));

        let mut resolver = resolver(&surface);

        let function = symbol_reference(&surface, SymbolKind::Function);

        let InterfaceSymbolReference::Local(function_id) = function else {
            panic!("test function must be local");
        };

        resolver.replace_symbol(function_id, StructSymbolId::from_symbol_id(SymbolId::new(99)).into());

        assert_eq!(
            semantics.intern(&store, &resolver, &std::collections::BTreeSet::new()),
            Err(InterfaceSemanticInternError::InvalidSymbolKind(function))
        );
    }

    #[test]
    fn semantic_interning_rejects_trait_applications_on_inherent_implementations() {
        let (surface, semantics) = fixture();

        let store =
            SemanticValueStore::try_new().unwrap_or_else(|error| panic!("semantic store creation failed: {error:?}"));

        let resolver = resolver(&surface);

        let structure = symbol_reference(&surface, SymbolKind::Struct);
        let implementation = symbol_reference(&surface, SymbolKind::InherentImplementation);
        let trait_definition = symbol_reference(&surface, SymbolKind::Trait);

        let semantics = semantics
            .with_applications(
                [
                    InterfaceGenericSubstitution::new(structure, []),
                    InterfaceGenericSubstitution::new(trait_definition.clone(), []),
                ],
                [InterfaceTraitApplication::new(
                    trait_definition,
                    InterfaceGenericSubstitutionId::new(1),
                )],
                [],
                [],
            )
            .with_implementations(
                [InterfaceImplementationRecord::new(
                    implementation.clone(),
                    InterfaceTypeId::new(0),
                    Some(InterfaceTraitApplicationId::new(0)),
                )],
                [],
            );

        assert_eq!(
            semantics.intern(&store, &resolver, &std::collections::BTreeSet::new()),
            Err(InterfaceSemanticInternError::InvalidSymbolKind(implementation))
        );
    }

    #[test]
    fn semantic_decoding_rejects_unknown_tags_and_declared_count_mismatches() {
        let (surface, semantics) = fixture();

        let limits = InterfaceValidationLimits::default();

        let sections = encode_semantics(&semantics, &surface, limits)
            .unwrap_or_else(|error| panic!("semantic encoding failed: {error:?}"));

        let mut owned = owned_sections(&sections);

        let Some(types_index) = owned
            .iter_mut()
            .position(|(tag, _, _)| *tag == crate::InterfaceSectionTag::SemanticTypes)
        else {
            panic!("semantic type section must be encoded");
        };

        let type_range = record_range(&owned[types_index].2, 4, 0);

        owned[types_index].2[type_range.start..type_range.start + 4].copy_from_slice(&99_u32.to_le_bytes());

        assert_eq!(
            decode_owned(&owned, &surface, limits),
            Err(crate::InterfaceValidationError::Malformed {
                context: crate::InterfaceValidationContext::Record {
                    section: crate::InterfaceSectionTag::SemanticTypes,
                    index: 0,
                },
                cause: crate::InterfaceMalformedCause::InvalidDiscriminant {
                    field: crate::InterfaceValidationField::Type,
                    actual: 99,
                },
            })
        );

        owned[types_index].2[type_range.start..type_range.start + 4].copy_from_slice(&1_u32.to_le_bytes());

        owned[types_index].1 += 1;

        assert_eq!(
            decode_owned(&owned, &surface, limits),
            Err(crate::InterfaceValidationError::Malformed {
                context: crate::InterfaceValidationContext::Section(crate::InterfaceSectionTag::SemanticTypes,),
                cause: crate::InterfaceMalformedCause::CountMismatch {
                    field: crate::InterfaceValidationField::RecordCount,
                    expected: 8,
                    actual: 7,
                },
            })
        );
    }

    #[test]
    fn semantic_strings_and_graph_depth_obey_loader_limits() {
        let (surface, semantics) = fixture();

        let limits = InterfaceValidationLimits::default().with_string_length(3);

        assert_eq!(
            encode_semantics(&semantics, &surface, limits),
            Err(InterfaceValidationError::ResourceLimitExceeded {
                limit: crate::InterfaceLimit::StringLength,
                actual: 11,
                maximum: 3,
            })
        );
    }

    #[test]
    fn cyclic_structural_type_graphs_are_rejected() {
        let surface = interface_surface(package_identity(), [], []);

        let semantics =
            InterfaceSemantics::new().with_values([InterfaceType::Nullable(InterfaceTypeId::new(0))], [], []);

        assert_eq!(
            encode_semantics(&semantics, &surface, InterfaceValidationLimits::default()),
            Err(crate::semantic::codec::malformed(crate::InterfaceMalformedCause::Cycle {
                field: crate::InterfaceValidationField::Type,
                index: 0,
            }))
        );
    }

    #[test]
    fn dependency_symbol_references_round_trip_with_stable_external_keys() {
        let limits = InterfaceValidationLimits::default();

        let package = PackageIdentity::try_new("dependency.package")
            .unwrap_or_else(|| panic!("dependency package identity must be valid"));

        let surface = semantic_surface([package.clone()]);
        let mut semantics = semantics(&surface);

        let owner = ExternalSymbolKey::package(package);

        let name = SymbolName::try_new("pointer_width").unwrap_or_else(|| panic!("target property name must be valid"));

        let key = ExternalSymbolKey::named(owner, SymbolKind::Constant, name)
            .unwrap_or_else(|| panic!("constant external key must be valid"));

        let dependency_record = InterfaceSymbolReference::Dependency { dependency: DependencyInterfaceId::new(0), key };

        let abi_dependencies = semantics.abi_dependencies().to_vec();

        semantics = semantics.with_target_dependencies(
            [InterfaceTargetPropertyDependency::new(
                symbol_reference(&surface, SymbolKind::Function),
                bray_symbols::TargetDependency::Property(bray_symbols::TargetPropertyDependency::new(
                    dependency_record,
                    InterfaceConstantValueId::new(0),
                )),
            )],
            abi_dependencies,
        );

        let sections = encode_semantics(&semantics, &surface, limits)
            .unwrap_or_else(|error| panic!("semantic encoding failed: {error:?}"));

        let views = encoded_section_views(&sections);

        assert_eq!(decode_semantics(&views, &surface, limits), Ok(semantics));

        let constrained_limits = limits.with_external_reference_count(1);

        assert_eq!(
            decode_semantics(&views, &surface, constrained_limits),
            Err(InterfaceValidationError::ResourceLimitExceeded {
                limit: crate::InterfaceLimit::ExternalReferenceCount,
                actual: 2,
                maximum: 1,
            })
        );
    }

    #[test]
    fn noncanonical_surface_record_order_is_rejected_before_encoding() {
        let (surface, base) = fixture();

        let constraint = base.constraints()[0].clone();

        let semantics = base
            .clone()
            .with_contracts([constraint.clone(), constraint], base.callable_contracts().iter().cloned());

        assert_eq!(
            encode_semantics(&semantics, &surface, InterfaceValidationLimits::default()),
            Err(InterfaceValidationError::Malformed {
                context: crate::InterfaceValidationContext::SemanticRecord {
                    kind: crate::InterfaceSemanticRecordKind::GenericConstraint,
                    index: 1,
                },
                cause: crate::InterfaceMalformedCause::DeclarationRule {
                    rule: bray_diagnostics::DiagnosticInterfaceDeclarationRule::RecordOrder,
                    subject: None,
                },
            })
        );
    }

    #[test]
    fn guarded_callable_type_domains_roundtrip_and_reject_result_entry_terms() {
        for (argument, valid) in [(0, true), (1, false)] {
            let (surface, mut semantics) = fixture();

            let term = crate::InterfaceConstantTermId::new(
                u32::try_from(semantics.constant_terms.len()).expect("fixture term count fits"),
            );

            semantics.constant_terms = semantics
                .constant_terms
                .iter()
                .cloned()
                .chain([InterfaceConstantTerm::CallableArgument(SymbolOrdinal::new(
                    argument,
                ))])
                .collect();

            let mut ty = semantics.types[3].clone();

            let InterfaceType::Callable(callable) = &mut ty else {
                panic!("fixture type is callable")
            };

            let predicate =
                PredicateSemanticSummary::new().with_condition(Some(term), bray_symbols::PredicateDomain::Value);

            let clauses = bray_symbols::AccessClauses::new(
                Some(std::sync::Arc::from([bray_symbols::AccessPath::new(
                    bray_symbols::AccessPathRoot::Parameter(SymbolOrdinal::new(0)),
                    [],
                )])),
                None,
                [],
                [],
            );

            let phase_behaviors = CallablePhaseBehaviors::synchronous(callable.phase_behaviors().invocation().clone())
                .with_execution_promises([CallableExecutionPromise::new(
                    [predicate],
                    [bray_symbols::ExecutionProperty::Pure],
                )
                .with_clauses(clauses.clone())])
                .with_clauses(clauses);

            *callable = callable.clone().with_phase_behaviors(phase_behaviors);

            semantics.types = semantics.types.iter().cloned().chain([ty]).collect();

            let encoded = encode_semantics(&semantics, &surface, InterfaceValidationLimits::default());

            if valid {
                assert!(encoded.is_ok(), "argument {argument}: {encoded:?}");
            } else {
                assert_eq!(
                    encoded,
                    Err(crate::semantic::codec::broken_rule(
                        bray_diagnostics::DiagnosticInterfaceSemanticRule::TermArgumentOutOfRange,
                        Some(bray_diagnostics::DiagnosticInterfaceSemanticSubject::Parameter(argument)),
                    )),
                );
            }

            if let Ok(sections) = encoded {
                let decoded = decode_semantics(
                    &encoded_section_views(&sections),
                    &surface,
                    InterfaceValidationLimits::default(),
                )
                .expect("guarded callable domains decode");

                assert_eq!(decoded, semantics);

                let store = SemanticValueStore::try_new().expect("fixture semantic store");

                let imported = decoded
                    .intern(&store, &resolver(&surface), &std::collections::BTreeSet::new())
                    .expect("guarded callable domains intern");

                let ty = store.type_data(*imported.types().last().expect("new callable type"));

                let TypeData::Callable(callable) = ty else {
                    panic!("imported type stays callable")
                };

                let body = callable.phase_behaviors().body();

                let [promise] = body.execution_promises() else {
                    panic!("the imported type keeps its one promise: {body:?}");
                };

                for clauses in [body.clauses(), promise.clauses()] {
                    assert_eq!(
                        clauses.borrows(),
                        Some(
                            [bray_symbols::AccessPath::new(
                                bray_symbols::AccessPathRoot::Parameter(SymbolOrdinal::new(0)),
                                [],
                            )]
                            .as_slice()
                        )
                    );
                }
            }
        }
    }

    fn fixture() -> (crate::PackageInterfaceSurface, InterfaceSemantics) {
        let surface = semantic_surface([]);
        let semantics = semantics(&surface);

        (surface, semantics)
    }

    fn semantics(surface: &crate::PackageInterfaceSurface) -> InterfaceSemantics {
        let struct_reference = symbol_reference(surface, SymbolKind::Struct);
        let trait_reference = symbol_reference(surface, SymbolKind::Trait);
        let constant_reference = symbol_reference(surface, SymbolKind::Constant);
        let function_reference = symbol_reference(surface, SymbolKind::Function);

        let provenance = InterfaceSourceProvenance::try_new(function_reference.clone(), "source.bray", 4)
            .unwrap_or_else(|rule| panic!("source provenance must be valid: {rule:?}"));

        let predicate = PredicateSemanticSummary::new();

        let deferred = CallablePhaseBehavior::new(
            [],
            [CallableExecutionRequirement::new(
                function_reference.clone(),
            )],
        );

        InterfaceSemantics::new()
            .with_applications(
                [
                    InterfaceGenericSubstitution::new(struct_reference.clone(), []),
                    InterfaceGenericSubstitution::new(trait_reference.clone(), []),
                ],
                [InterfaceTraitApplication::new(
                    trait_reference,
                    InterfaceGenericSubstitutionId::new(1),
                )],
                [],
                [],
            )
            .with_values(
                [
                    InterfaceType::Named {
                        definition: struct_reference.clone(),
                        substitution: InterfaceGenericSubstitutionId::new(0),
                    },
                    InterfaceType::ContextualSelf(struct_reference.clone()),
                    InterfaceType::Generator(InterfaceTypeId::new(0)),
                    callable_type(
                        [("arg", InterfaceTypeId::new(0))],
                        InterfaceTypeId::new(0),
                        CallablePhaseBehaviors::asynchronous(
                            crate::test_support::callable_phase_behavior(),
                            deferred.clone(),
                        ),
                    ),
                ],
                [InterfaceConstantValue::new(
                    InterfaceTypeId::new(0),
                    InterfaceConstantValueKind::Boolean(true),
                )],
                [InterfaceConstantTerm::Value(InterfaceConstantValueId::new(
                    0,
                ))],
            )
            .with_contracts(
                [InterfaceConstraint::new(
                    struct_reference,
                    CheckedConstraint::new(SymbolOrdinal::new(0), predicate),
                )],
                [InterfaceCallableContract::new(
                    function_reference.clone(),
                    CallableContractSet::new(
                        [
                            CallableContractClause::new(
                                SymbolOrdinal::new(0),
                                bray_symbols::CallableContractClauseKind::Requires,
                                predicate,
                            ),
                            CallableContractClause::new(
                                SymbolOrdinal::new(1),
                                bray_symbols::CallableContractClauseKind::Ensures,
                                predicate,
                            ),
                            CallableContractClause::trait_satisfaction(
                                SymbolOrdinal::new(2),
                                InterfaceTypeId::new(0),
                                crate::InterfaceTraitApplicationId::new(0),
                            ),
                        ],
                        crate::test_support::callable_phase_behavior(),
                        Some(deferred),
                    ),
                )],
            )
            .with_target_dependencies(
                [InterfaceTargetPropertyDependency::new(
                    function_reference.clone(),
                    bray_symbols::TargetDependency::Property(bray_symbols::TargetPropertyDependency::new(
                        constant_reference,
                        InterfaceConstantValueId::new(0),
                    )),
                )],
                [InterfaceAbiDependency::new(
                    function_reference,
                    CallableAbi::Bray,
                )],
            )
            .with_provenance([provenance])
    }

    fn semantic_surface(dependencies: impl IntoIterator<Item = PackageIdentity>) -> crate::PackageInterfaceSurface {
        let module = test_module_key(package_identity(), "semantic");
        let structure = named_key(module.clone(), SymbolKind::Struct, "record");
        let union = named_key(module.clone(), SymbolKind::Union, "choice");
        let variant = named_key(union.clone(), SymbolKind::UnionVariant, "some");

        let symbols = [
            structure.clone(),
            named_key(structure, SymbolKind::StructField, "value"),
            union,
            variant.clone(),
            named_key(variant, SymbolKind::UnionPayloadField, "value"),
            named_key(module.clone(), SymbolKind::Constant, "answer"),
            named_key(module.clone(), SymbolKind::Function, "run"),
            named_key(module.clone(), SymbolKind::Trait, "contract"),
            ExternalSymbolKey::ordinal(module, SymbolKind::InherentImplementation, SymbolOrdinal::new(0))
                .unwrap_or_else(|| panic!("test implementation key must be valid")),
        ];

        interface_surface(package_identity(), symbols, dependencies)
    }

    fn package_identity() -> PackageIdentity {
        PackageIdentity::try_new("example.semantic").unwrap_or_else(|| panic!("test package identity must be valid"))
    }

    fn symbol_id(surface: &crate::PackageInterfaceSurface, kind: SymbolKind) -> SymbolId {
        let InterfaceSymbolReference::Local(id) = symbol_reference(surface, kind) else {
            panic!("test symbol must be local");
        };

        SymbolId::new(id.raw())
    }

    fn resolver(surface: &crate::PackageInterfaceSurface) -> Resolver {
        let keys = surface
            .symbols()
            .symbols()
            .iter()
            .map(|identity| identity.key().clone())
            .collect();

        let symbols = surface
            .symbols()
            .symbols()
            .iter()
            .map(|identity| {
                let id = SymbolId::new(identity.id().raw());

                match identity.kind() {
                    SymbolKind::Package => PackageSymbolId::from_symbol_id(id).into(),
                    SymbolKind::Module => ModuleSymbolId::from_symbol_id(id).into(),
                    SymbolKind::Struct => StructSymbolId::from_symbol_id(id).into(),
                    SymbolKind::StructField => StructFieldSymbolId::from_symbol_id(id).into(),
                    SymbolKind::Union => UnionSymbolId::from_symbol_id(id).into(),
                    SymbolKind::UnionVariant => UnionVariantSymbolId::from_symbol_id(id).into(),
                    SymbolKind::UnionPayloadField => UnionPayloadFieldSymbolId::from_symbol_id(id).into(),
                    SymbolKind::Constant => ConstantSymbolId::from_symbol_id(id).into(),
                    SymbolKind::Function => FunctionSymbolId::from_symbol_id(id).into(),
                    SymbolKind::Trait => TraitSymbolId::from_symbol_id(id).into(),
                    SymbolKind::InherentImplementation => InherentImplementationSymbolId::from_symbol_id(id).into(),
                    kind => panic!("unexpected test symbol kind: {kind:?}"),
                }
            })
            .collect();

        Resolver::new(symbols, keys)
    }

    fn decode_owned(
        owned: &[OwnedSection],
        surface: &crate::PackageInterfaceSurface,
        limits: InterfaceValidationLimits,
    ) -> Result<InterfaceSemantics, InterfaceValidationError> {
        let views = owned_section_views(owned);

        decode_semantics(&views, surface, limits)
    }
}
