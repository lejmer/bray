use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use bray_binder::SymbolQueryProvider;
use bray_diagnostics::{DiagnosticBag, DiagnosticKind, DiagnosticRelatedLocationKind, DiagnosticResult};
use bray_symbols::{
    CallableSymbolId, ImplementationCoherenceQuery, ImplementationRequirementKey, ImplementationSymbolId,
    SymbolQueryRequest, TraitImplementationConformance, TraitImplementationConformanceQuery, TraitMemberFulfillmentId,
    TraitMemberRequirementId, TraitRequirementConformance, TraitRequirementResolution,
};

use super::compatibility::{CompatibilityContext, fulfillment_is_compatible, subject_lifecycle_is_compatible};
use super::diagnostic::conformance_diagnostic;
use super::inherited::FulfilledMember;
use super::member::{
    MemberSlot, constant_names, fulfillment_kind, implementation_fulfillments, member_slot, requirement_has_default,
    requirement_kind, sort_by_symbol_key, subject_lifecycle_fulfillments, trait_requirements,
    type_fulfillment_bindings,
};
use crate::compilation::Compilation;
use crate::compilation::binder::binding_query_error;
use crate::compilation::execution_guarantees::ContractComparison;
use crate::fact::{CancellationToken, CompilationFactKey, FactQueryError};

impl Compilation {
    /// Returns fulfillment validity for one trait implementation declaration.
    pub fn trait_implementation_conformance(
        &self,
        implementation: ImplementationSymbolId,
    ) -> Result<
        Arc<
            bray_diagnostics::DiagnosticResult<
                <TraitImplementationConformanceQuery as bray_symbols::SemanticQueryContract>::Value,
            >,
        >,
        FactQueryError,
    > {
        self.trait_implementation_conformance_with_cancellation(implementation, &self.state.cancellation)
    }

    pub(in crate::compilation) fn trait_implementation_conformance_with_cancellation(
        &self,
        implementation: ImplementationSymbolId,
        cancellation: &CancellationToken,
    ) -> Result<
        Arc<
            bray_diagnostics::DiagnosticResult<
                <TraitImplementationConformanceQuery as bray_symbols::SemanticQueryContract>::Value,
            >,
        >,
        FactQueryError,
    > {
        if matches!(implementation, ImplementationSymbolId::Inherent(_)) {
            let symbol = implementation.into_any();

            return Err(crate::compilation::SemanticQueryFailure::contract(
                crate::compilation::SemanticQueryContext::Symbol(symbol),
                crate::compilation::SemanticQueryViolation::UnexpectedSymbolKind {
                    expected: crate::compilation::SemanticSymbolCategory::TraitImplementation,
                    actual: symbol.kind(),
                },
            )
            .into());
        }

        let cell = self.state.trait_implementation_conformance.cell(implementation);

        let result = cell.get_or_compute(
            &self.state.fact_runtime,
            CompilationFactKey::TraitImplementationConformance(implementation),
            cancellation,
            || {
                self.compute_trait_implementation_conformance(implementation, cancellation)
                    .map(Arc::new)
            },
        )?;

        Ok(Arc::clone(result))
    }

    fn compute_trait_implementation_conformance(
        &self,
        implementation: ImplementationSymbolId,
        cancellation: &CancellationToken,
    ) -> Result<
        bray_diagnostics::DiagnosticResult<
            <TraitImplementationConformanceQuery as bray_symbols::SemanticQueryContract>::Value,
        >,
        FactQueryError,
    > {
        cancellation.check()?;

        let symbols = self.symbol_graph()?;
        let values = self.semantic_value_store()?;
        let binding_context = self.binding_context(cancellation)?;

        let coherence = binding_context
            .resolve_symbol_query(SymbolQueryRequest::<ImplementationCoherenceQuery>::new(implementation))
            .map_err(binding_query_error)?;

        let imported = self.imported_symbol_skeleton_result_with_cancellation(cancellation)?;

        let mut diagnostics = coherence.diagnostics().merged(imported.diagnostics());
        let imported = imported.value().as_deref();

        let Some(trait_application) = coherence.value().trait_application() else {
            return Err(crate::compilation::SemanticQueryFailure::contract(
                crate::compilation::SemanticQueryContext::Symbol(implementation.into_any()),
                crate::compilation::SemanticQueryViolation::Missing(
                    crate::compilation::SemanticDataKind::TraitApplication,
                ),
            )
            .into());
        };

        diagnostics = diagnostics.merged(&self.implementation_condition_diagnostics(
            implementation,
            coherence.value().subject(),
            trait_application,
            cancellation,
        )?);

        let trait_application_data = values.trait_application_data(trait_application);

        let trait_symbol = symbols
            .trait_symbol(trait_application_data.definition())
            .or_else(|| imported.and_then(|symbols| symbols.trait_symbol(trait_application_data.definition())))
            .ok_or_else(|| {
                crate::compilation::SemanticQueryFailure::contract(
                    crate::compilation::SemanticQueryContext::Symbol(trait_application_data.definition().into()),
                    crate::compilation::SemanticQueryViolation::Missing(crate::compilation::SemanticDataKind::Symbol),
                )
            })?;

        let mut requirements = trait_requirements(trait_symbol);
        let mut fulfillments = implementation_fulfillments(symbols, implementation)?;

        // A member that leaves out its name is a syntax error already.
        fulfillments.retain(|fulfillment| {
            !fulfillment_kind(*fulfillment).has_name() || symbols.member_name(fulfillment.symbol()).is_some()
        });

        sort_by_symbol_key(symbols, imported, &mut requirements, |requirement| requirement.symbol())?;

        sort_by_symbol_key(symbols, imported, &mut fulfillments, |fulfillment| fulfillment.symbol())?;

        let mut fulfillments_by_slot = BTreeMap::<_, Vec<_>>::new();

        for fulfillment in &fulfillments {
            let slot = member_slot(symbols, imported, fulfillment.symbol(), fulfillment_kind(*fulfillment))?;

            fulfillments_by_slot.entry(slot).or_default().push(*fulfillment);
        }

        let constant_names = constant_names(
            &binding_context,
            implementation,
            ImplementationRequirementKey::new(coherence.value().subject(), trait_application),
            &requirements,
            &mut diagnostics,
        )?;

        let type_bindings = type_fulfillment_bindings(
            symbols,
            imported,
            &binding_context,
            &requirements,
            &fulfillments_by_slot,
            &mut diagnostics,
        )?;

        let subject_lifecycle =
            subject_lifecycle_fulfillments(self, values, coherence.value().subject(), cancellation, &mut diagnostics)?;

        let compatibility = CompatibilityContext::new(
            symbols,
            imported,
            &binding_context,
            coherence.value().subject(),
            trait_application,
            &type_bindings,
            &constant_names,
        );

        let mut checked = Vec::with_capacity(requirements.len());
        let mut requirement_slots = BTreeSet::new();
        let mut duplicate_fulfillments = Vec::new();

        for requirement in requirements {
            cancellation.check()?;

            let slot = member_slot(symbols, imported, requirement.symbol(), requirement_kind(requirement))?;

            if !matches!(
                requirement,
                TraitMemberRequirementId::Finalizer(_) | TraitMemberRequirementId::Destructor(_)
            ) {
                requirement_slots.insert(slot.clone());
            }

            let matching_fulfillments = fulfillments_by_slot.get(&slot);

            let fulfillment = matching_fulfillments.and_then(|matches| matches.first()).copied();

            let resolution = if matches!(
                requirement,
                TraitMemberRequirementId::Finalizer(_) | TraitMemberRequirementId::Destructor(_)
            ) {
                match subject_lifecycle.get(&slot).copied() {
                    Some((symbol, fulfillment)) => match subject_lifecycle_is_compatible(
                        &compatibility,
                        requirement,
                        fulfillment,
                        &mut diagnostics,
                    )? {
                        None => TraitRequirementResolution::SubjectLifecycle(symbol),
                        Some(mismatch) => {
                            diagnostics.add(conformance_diagnostic(
                                symbols,
                                DiagnosticKind::CheckingIncompatibleTraitFulfillment,
                                implementation.into_any(),
                                &slot,
                                Some(self.diagnostic_trait_mismatch(
                                    implementation.into_any(),
                                    mismatch,
                                    cancellation,
                                )?),
                                [(DiagnosticRelatedLocationKind::RequirementOrigin, requirement.symbol())],
                            )?);

                            TraitRequirementResolution::Incompatible(symbol)
                        }
                    },
                    None => missing_fulfillment(symbols, implementation, &slot, requirement, &mut diagnostics)?,
                }
            } else {
                match fulfillment {
                    Some(fulfillment) => {
                        match fulfillment_is_compatible(&compatibility, requirement, fulfillment, &mut diagnostics)? {
                            None => TraitRequirementResolution::Explicit(fulfillment),
                            Some(mismatch) => {
                                diagnostics.add(conformance_diagnostic(
                                    symbols,
                                    DiagnosticKind::CheckingIncompatibleTraitFulfillment,
                                    fulfillment.symbol(),
                                    &slot,
                                    Some(self.diagnostic_trait_mismatch(
                                        implementation.into_any(),
                                        mismatch,
                                        cancellation,
                                    )?),
                                    [(DiagnosticRelatedLocationKind::RequirementOrigin, requirement.symbol())],
                                )?);

                                TraitRequirementResolution::Incompatible(fulfillment.symbol())
                            }
                        }
                    }
                    None if requirement_has_default(&binding_context, requirement, &mut diagnostics)? => {
                        TraitRequirementResolution::TraitDefault
                    }
                    None => missing_fulfillment(symbols, implementation, &slot, requirement, &mut diagnostics)?,
                }
            };

            let resolution =
                self.execution_checked_resolution(requirement, resolution, &mut diagnostics, cancellation)?;

            checked.push(TraitRequirementConformance::new(requirement, resolution));

            if let Some(matches) = matching_fulfillments {
                duplicate_fulfillments.extend(report_duplicate_fulfillments(
                    symbols,
                    &slot,
                    matches,
                    &mut diagnostics,
                )?);
            }
        }

        let extra_fulfillments =
            report_extra_fulfillments(symbols, imported, &requirement_slots, fulfillments, &mut diagnostics)?;

        let conformance = TraitImplementationConformance::new(
            implementation,
            trait_application,
            checked,
            extra_fulfillments,
            duplicate_fulfillments,
        );

        Ok(DiagnosticResult::new(conformance, diagnostics))
    }

    /// Checks the execution contract of the fulfillment a requirement selected. An explicit or
    /// lifecycle fulfillment whose contract does not conform makes the requirement incompatible.
    fn execution_checked_resolution(
        &self,
        requirement: TraitMemberRequirementId,
        resolution: TraitRequirementResolution,
        diagnostics: &mut DiagnosticBag,
        cancellation: &CancellationToken,
    ) -> Result<TraitRequirementResolution, FactQueryError> {
        let selected = match resolution {
            TraitRequirementResolution::Explicit(fulfillment) => Some(fulfillment.symbol()),
            TraitRequirementResolution::SubjectLifecycle(symbol) => Some(symbol),
            _ => None,
        };

        let Some(selected) = selected else {
            return Ok(resolution);
        };

        let context = self.binding_context(cancellation)?;

        let member = match CallableSymbolId::try_from_any(selected) {
            Some(selected) => FulfilledMember::of(&context, selected).map_err(binding_query_error)?,
            None => None,
        };

        let comparison = ContractComparison {
            member: member.as_ref(),
            ..ContractComparison::default()
        };

        let conformance =
            self.execution_contract_conformance(requirement.symbol(), selected, comparison, cancellation)?;

        let valid = *conformance.value();

        diagnostics.add_range(conformance.into_parts().1);

        Ok(if valid {
            resolution
        } else {
            TraitRequirementResolution::Incompatible(selected)
        })
    }
}

/// Reports a requirement that has no fulfillment and no default.
fn missing_fulfillment(
    symbols: &bray_symbols::SymbolGraph,
    implementation: ImplementationSymbolId,
    slot: &MemberSlot,
    requirement: TraitMemberRequirementId,
    diagnostics: &mut DiagnosticBag,
) -> Result<TraitRequirementResolution, FactQueryError> {
    diagnostics.add(conformance_diagnostic(
        symbols,
        DiagnosticKind::CheckingMissingTraitFulfillment,
        implementation.into_any(),
        slot,
        None,
        [(DiagnosticRelatedLocationKind::RequirementOrigin, requirement.symbol())],
    )?);

    Ok(TraitRequirementResolution::Missing)
}

/// Reports every fulfillment after the first in one member slot and returns those duplicates.
fn report_duplicate_fulfillments(
    symbols: &bray_symbols::SymbolGraph,
    slot: &MemberSlot,
    matches: &[TraitMemberFulfillmentId],
    diagnostics: &mut DiagnosticBag,
) -> Result<Vec<TraitMemberFulfillmentId>, FactQueryError> {
    let mut duplicates = Vec::new();

    for (index, duplicate) in matches.iter().copied().enumerate().skip(1) {
        diagnostics.add(conformance_diagnostic(
            symbols,
            DiagnosticKind::CheckingDuplicateTraitFulfillment,
            duplicate.symbol(),
            slot,
            None,
            matches[..index]
                .iter()
                .copied()
                .map(|previous| (DiagnosticRelatedLocationKind::FirstDeclaration, previous.symbol())),
        )?);

        duplicates.push(duplicate);
    }

    Ok(duplicates)
}

/// Reports and returns the fulfillments whose member slot no requirement claims.
fn report_extra_fulfillments(
    symbols: &bray_symbols::SymbolGraph,
    imported: Option<&bray_symbols::ImportedSymbolSkeleton>,
    requirement_slots: &BTreeSet<MemberSlot>,
    fulfillments: Vec<TraitMemberFulfillmentId>,
    diagnostics: &mut DiagnosticBag,
) -> Result<Vec<TraitMemberFulfillmentId>, FactQueryError> {
    let mut extra_fulfillments = Vec::new();

    for fulfillment in fulfillments {
        let slot = member_slot(symbols, imported, fulfillment.symbol(), fulfillment_kind(fulfillment))?;

        if !requirement_slots.contains(&slot) {
            extra_fulfillments.push(fulfillment);
        }
    }

    for fulfillment in &extra_fulfillments {
        let slot = member_slot(symbols, imported, fulfillment.symbol(), fulfillment_kind(*fulfillment))?;

        diagnostics.add(conformance_diagnostic(
            symbols,
            DiagnosticKind::CheckingExtraTraitFulfillment,
            fulfillment.symbol(),
            &slot,
            None,
            [],
        )?);
    }

    Ok(extra_fulfillments)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use bray_diagnostics::{
        DiagnosticArgValue, DiagnosticGenericParameterCategory, DiagnosticKind, DiagnosticRelatedLocationKind,
        DiagnosticTraitFulfillmentMismatch,
    };
    use bray_messages::DiagnosticRenderer;
    use bray_symbols::{ImplementationSymbolId, SymbolOrigin, TraitRequirementResolution};
    use bray_testing::assert_goal_state_diagnostic_kind;

    use crate::fact::CompilationFactKey;
    use crate::test_support::compilation;

    #[test]
    fn inherent_implementation_rejection_retains_the_exact_symbol_kind() {
        let compilation = compilation(concat!(
            "module app;\n",
            "\n",
            "struct Holder\n",
            "{\n",
            "}\n",
            "\n",
            "impl Holder\n",
            "{\n",
            "}\n",
        ));

        let symbols = compilation
            .symbol_graph()
            .unwrap_or_else(|error| panic!("symbol graph must be available: {error:?}"));

        let implementation = symbols
            .inherent_implementations()
            .iter()
            .find(|symbol| symbol.origin() == SymbolOrigin::Source)
            .map(|symbol| ImplementationSymbolId::from(symbol.id()))
            .unwrap_or_else(|| panic!("test source must declare one inherent implementation"));

        let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            compilation.trait_implementation_conformance(implementation)
        }))
        .expect_err("compiler invariant must panic");

        let message = bray_testing::panic_payload_text(panic.as_ref());

        assert!(message.contains("UnexpectedSymbolKind"));
        assert!(message.contains("TraitImplementation"));
        assert!(message.contains("InherentImplementation"));
    }

    #[test]
    fn complete_trait_implementations_publish_exact_fulfillment_links_once() {
        let compilation = compilation(concat!(
            "module app;\n",
            "\n",
            "struct Holder\n",
            "{\n",
            "}\n",
            "\n",
            "trait Provides\n",
            "{\n",
            "    const enabled: bool;\n",
            "    type Item;\n",
            "    func get() -> bool;\n",
            "    predicate valid(value: bool);\n",
            "    consume enter() -> bool;\n",
            "    exit(pos lease: bool);\n",
            "}\n",
            "\n",
            "impl Holder(Provides)\n",
            "{\n",
            "    const enabled: bool = true;\n",
            "    type Item = bool;\n",
            "    predicate valid(value: bool) = value;\n",
            "\n",
            "    func get() -> bool\n",
            "    {\n",
            "        return true;\n",
            "    }\n",
            "\n",
            "    consume enter() -> bool\n",
            "    {\n",
            "        return true;\n",
            "    }\n",
            "\n",
            "    exit(pos lease: bool)\n",
            "    {\n",
            "    }\n",
            "}\n",
        ));

        let implementation = source_implementation(&compilation);

        assert_eq!(
            compilation.state.trait_implementation_conformance.is_published(&implementation),
            Ok(false)
        );

        let first = compilation
            .trait_implementation_conformance(implementation)
            .unwrap_or_else(|error| panic!("conformance must publish: {error:?}"));

        let second = compilation
            .trait_implementation_conformance(implementation)
            .unwrap_or_else(|error| panic!("conformance must remain available: {error:?}"));

        assert!(Arc::ptr_eq(&first, &second));
        assert!(first.diagnostics().is_empty(), "{:?}", first.diagnostics());
        assert!(first.value().is_valid());

        assert!(
            first
                .value()
                .requirements()
                .iter()
                .all(|entry| matches!(entry.resolution(), TraitRequirementResolution::Explicit(_)))
        );

        let dependencies = compilation
            .state
            .fact_runtime
            .dependencies(&CompilationFactKey::TraitImplementationConformance(implementation))
            .unwrap_or_else(|error| panic!("dependencies must be readable: {error:?}"))
            .unwrap_or_else(|| panic!("conformance must be published"));

        assert!(dependencies.contains(&CompilationFactKey::SymbolGraph));
    }

    #[test]
    fn trusted_trait_implementations_must_stay_within_the_capability_envelope() {
        for (required, provided, valid) in [
            ("uses(raw_memory, unchecked_init)", "", true),
            ("uses(raw_memory, unchecked_init)", "uses(unchecked_init)", true),
            ("uses(raw_memory, unchecked_init)", "uses(unchecked_init, raw_memory)", true),
            ("uses(raw_memory)", "uses(raw_memory)", true),
            ("uses(raw_memory)", "uses(unchecked_init)", false),
            ("uses(raw_memory)", "uses(raw_memory, unchecked_init)", false),
            ("", "uses(raw_memory)", false),
            ("uses(raw_memory)", "uses(intrinsic)", false),
            ("uses(raw_memory)", "uses(foreign_call)", false),
        ] {
            for execution in ["", "async "] {
                let raw = if provided.contains("raw_memory") {
                    "_ = trusted core.memory.read<i32>(pointer);"
                } else {
                    ""
                };

                let initialization = if provided.contains("unchecked_init") {
                    "_ = trusted core.memory.move_initialized<i32>(storage);"
                } else {
                    ""
                };

                let source = format!(
                    "trusted module app; struct Holder {{}} \
                     trait Provides {{ trusted {execution}func get(\
                     pos pointer: DataPointer<i32>, pos storage: &mut Uninit<i32>) {required}; }} \
                     impl Holder(Provides) {{ trusted {execution}func get(\
                     pos pointer: DataPointer<i32>, pos storage: &mut Uninit<i32>) {provided} \
                     {{ {raw} {initialization} }} }}"
                );

                let compilation = compilation(&source);

                let result = compilation
                    .trait_implementation_conformance(source_implementation(&compilation))
                    .expect("capability envelope conformance must publish");

                assert_eq!(result.value().is_valid(), valid, "{source}");

                let kinds = crate::test_support::diagnostic_kinds(result.diagnostics());

                // The flow checker reports a listed capability that the body doesn't use.
                assert_eq!(
                    kinds,
                    if valid {
                        vec![]
                    } else {
                        vec![DiagnosticKind::CheckingIncompatibleTraitFulfillment]
                    },
                    "{source}"
                );
            }
        }
    }

    #[test]
    fn ordinary_trait_constructors_cannot_add_policy_parameters() {
        for name in ["Storage", "Provides"] {
            let source = format!(
                "trusted module app; struct Policy {{}} \
                 trait {name}<T> {{ trusted static func create(pos value: T) -> Self; }} \
                 impl Policy(app.{name}<i32>) {{ \
                 trusted static func create(pos value: i32, storage: i32 = 0) -> Self {{ loop {{}} }} }}"
            );

            let compilation = compilation(&source);

            let result = compilation
                .trait_implementation_conformance(source_implementation(&compilation))
                .expect("fixture `trait_implementation_conformance` call must succeed");

            assert!(!result.value().is_valid());

            assert!(
                result.diagnostics().iter().any(|diagnostic| {
                    diagnostic.kind() == DiagnosticKind::CheckingIncompatibleTraitFulfillment
                        && diagnostic.primary_span().is_some()
                }),
                "{source}: {:?}",
                result.diagnostics()
            );
        }
    }

    #[test]
    fn static_fulfillments_resolve_self_in_parameters_and_results() {
        for (required, provided, valid) in [
            ("Self", "Self", true),
            ("Self", "Holder", true),
            ("&Self", "&Self", true),
            ("&mut Self", "&mut Self", true),
            ("Self?", "Self?", true),
            ("Self", "i32", false),
        ] {
            let source = format!(
                "module app; struct Holder {{}} \
                 trait Provides {{ static func get(pos value: {required}) -> {required}; }} \
                 impl Holder(Provides) {{ static func get(pos value: {provided}) -> {provided} \
                 {{ return value; }} }}"
            );

            let compilation = compilation(&source);

            let result = compilation
                .trait_implementation_conformance(source_implementation(&compilation))
                .expect("static Self conformance must publish");

            assert_eq!(result.value().is_valid(), valid, "{source}: {:?}", result.diagnostics());

            if valid {
                let diagnostics = compilation.check_diagnostics();

                assert!(!diagnostics.has_errors(), "{source}: {diagnostics:?}");
            }
        }
    }

    #[test]
    fn missing_extra_and_incompatible_fulfillments_are_distinct() {
        let compilation = compilation(concat!(
            "module app;\n",
            "\n",
            "struct Holder\n",
            "{\n",
            "}\n",
            "\n",
            "trait Provides\n",
            "{\n",
            "    const enabled: bool;\n",
            "    type Item;\n",
            "    func get() -> bool;\n",
            "}\n",
            "\n",
            "impl Holder(Provides)\n",
            "{\n",
            "    const other: bool = true;\n",
            "\n",
            "    func get() -> i32\n",
            "    {\n",
            "        return 0;\n",
            "    }\n",
            "\n",
            "    overload get = {get}\n",
            "}\n",
        ));

        let result = compilation
            .trait_implementation_conformance(source_implementation(&compilation))
            .unwrap_or_else(|error| panic!("conformance must publish: {error:?}"));

        let kinds = crate::test_support::diagnostic_kinds(result.diagnostics());

        assert_eq!(
            kinds,
            [
                DiagnosticKind::CheckingIncompatibleTraitFulfillment,
                DiagnosticKind::CheckingMissingTraitFulfillment,
                DiagnosticKind::CheckingMissingTraitFulfillment,
                DiagnosticKind::CheckingExtraTraitFulfillment,
                DiagnosticKind::CheckingExtraTraitFulfillment,
            ]
        );

        assert!(!result.value().is_valid());
    }

    #[test]
    fn missing_trait_fulfillment_points_to_the_required_member() {
        let compilation = compilation(concat!(
            "module app;\n",
            "struct Holder {}\n",
            "trait Provides\n",
            "{\n",
            "    const enabled: bool;\n",
            "}\n",
            "impl Holder(Provides) {}\n",
        ));

        let result = compilation
            .trait_implementation_conformance(source_implementation(&compilation))
            .unwrap_or_else(|error| panic!("conformance must publish: {error:?}"));

        assert_goal_state_diagnostic_kind(result.diagnostics(), DiagnosticKind::CheckingMissingTraitFulfillment);

        let diagnostics = result.diagnostics().iter().collect::<Vec<_>>();

        let [diagnostic] = diagnostics.as_slice() else {
            panic!("test source must produce one missing-fulfillment diagnostic");
        };

        assert_eq!(diagnostic.related_locations().len(), 1);

        assert_eq!(
            diagnostic.related_locations()[0].kind(),
            DiagnosticRelatedLocationKind::RequirementOrigin
        );
    }

    #[test]
    fn extra_trait_fulfillment_identifies_the_unrequired_member() {
        let compilation = compilation(concat!(
            "module app;\n",
            "struct Holder {}\n",
            "trait Provides {}\n",
            "impl Holder(Provides)\n",
            "{\n",
            "    const extra: bool = true;\n",
            "}\n",
        ));

        let result = compilation
            .trait_implementation_conformance(source_implementation(&compilation))
            .unwrap_or_else(|error| panic!("conformance must publish: {error:?}"));

        assert_goal_state_diagnostic_kind(result.diagnostics(), DiagnosticKind::CheckingExtraTraitFulfillment);

        assert_eq!(
            crate::test_support::diagnostic_kinds(result.diagnostics()),
            [DiagnosticKind::CheckingExtraTraitFulfillment]
        );
    }

    #[test]
    fn omitted_callable_and_constant_defaults_remain_trait_owned() {
        let compilation = compilation(concat!(
            "module app;\n",
            "\n",
            "struct Holder\n",
            "{\n",
            "}\n",
            "\n",
            "trait Provides\n",
            "{\n",
            "    const enabled: bool = true;\n",
            "\n",
            "    func get() -> bool\n",
            "    {\n",
            "        return true;\n",
            "    }\n",
            "}\n",
            "\n",
            "impl Holder(Provides)\n",
            "{\n",
            "}\n",
        ));

        let result = compilation
            .trait_implementation_conformance(source_implementation(&compilation))
            .unwrap_or_else(|error| panic!("conformance must publish: {error:?}"));

        assert!(result.diagnostics().is_empty());
        assert!(result.value().is_valid());

        assert!(
            result
                .value()
                .requirements()
                .iter()
                .all(|entry| entry.resolution() == TraitRequirementResolution::TraitDefault)
        );
    }

    #[test]
    fn inferred_async_cancellation_does_not_change_trait_fulfillment_compatibility() {
        let compilation = compilation(concat!(
            "module app;\n",
            "\n",
            "struct Holder\n",
            "{\n",
            "}\n",
            "\n",
            "async func operation() -> i32\n",
            "{\n",
            "    return 1;\n",
            "}\n",
            "\n",
            "trait Provides\n",
            "{\n",
            "    async func get() -> i32;\n",
            "}\n",
            "\n",
            "impl Holder(Provides)\n",
            "{\n",
            "    async func get() -> i32\n",
            "    {\n",
            "        return await operation();\n",
            "    }\n",
            "}\n",
        ));

        assert_valid_conformance(&compilation);
    }

    #[test]
    fn generic_parameter_categories_must_match() {
        let compilation = compilation(concat!(
            "module app;\n",
            "\n",
            "struct Holder\n",
            "{\n",
            "}\n",
            "\n",
            "trait Provides\n",
            "{\n",
            "    func get<T>() -> bool;\n",
            "}\n",
            "\n",
            "impl Holder(Provides)\n",
            "{\n",
            "    func get<const N: usize>() -> bool\n",
            "    {\n",
            "        return true;\n",
            "    }\n",
            "}\n",
        ));

        let result = compilation
            .trait_implementation_conformance(source_implementation(&compilation))
            .unwrap_or_else(|error| panic!("conformance must publish: {error:?}"));

        assert_eq!(
            crate::test_support::diagnostic_kinds(result.diagnostics()),
            [DiagnosticKind::CheckingIncompatibleTraitFulfillment]
        );

        assert_goal_state_diagnostic_kind(result.diagnostics(), DiagnosticKind::CheckingIncompatibleTraitFulfillment);

        let diagnostics = result.diagnostics().iter().collect::<Vec<_>>();

        let [diagnostic] = diagnostics.as_slice() else {
            panic!("test source must produce one conformance diagnostic");
        };

        assert!(diagnostic.args().iter().any(|argument| matches!(
            argument.value(),
            DiagnosticArgValue::TraitFulfillmentMismatch(
                DiagnosticTraitFulfillmentMismatch::GenericParameterCategory {
                    ordinal: 0,
                    required: DiagnosticGenericParameterCategory::Type,
                    provided: DiagnosticGenericParameterCategory::Constant,
                }
            )
        )));

        assert!(
            diagnostic
                .related_locations()
                .iter()
                .any(|location| { location.kind() == DiagnosticRelatedLocationKind::RequirementOrigin })
        );

        assert_eq!(
            DiagnosticRenderer::english().render(diagnostic).message(),
            "trait fulfillment of 'get' is incompatible: generic parameter 1 is a constant parameter, but the trait requires a type parameter"
        );
    }

    #[test]
    fn generic_parameter_names_do_not_change_fulfillment_identity() {
        let compilation = compilation(concat!(
            "module app;\n",
            "\n",
            "struct Holder\n",
            "{\n",
            "}\n",
            "\n",
            "trait Provides\n",
            "{\n",
            "    func identity<T>(pos value: T) -> T;\n",
            "}\n",
            "\n",
            "impl Holder(Provides)\n",
            "{\n",
            "    func identity<U>(pos value: U) -> U\n",
            "    {\n",
            "        loop\n",
            "        {\n",
            "        }\n",
            "    }\n",
            "}\n",
        ));

        assert_valid_conformance(&compilation);
    }

    #[test]
    fn trait_arguments_are_substituted_inside_nested_callable_types() {
        let compilation = compilation(concat!(
            "module app;\n",
            "\n",
            "struct Holder<T>\n",
            "{\n",
            "    value: T;\n",
            "}\n",
            "\n",
            "impl Holder<T>(ElementIndex<usize>)\n",
            "{\n",
            "    type Output = T;\n",
            "\n",
            "    func index(pos selector: &usize) -> &T\n",
            "    {\n",
            "        return &self.value;\n",
            "    }\n",
            "}\n",
            "\n",
            "func select(pos holder: Holder<usize>) -> usize\n",
            "{\n",
            "    let selector: usize = 0;\n",
            "    let selected: &usize = &holder[selector];\n",
            "\n",
            "    return 0;\n",
            "}\n",
        ));

        assert_valid_conformance(&compilation);

        assert!(
            compilation.check_diagnostics().is_empty(),
            "{:?}",
            compilation.check_diagnostics()
        );
    }

    #[test]
    fn duplicate_fulfillments_are_not_reported_as_unknown_trait_members() {
        let compilation = compilation(concat!(
            "module app;\n",
            "\n",
            "struct Holder\n",
            "{\n",
            "}\n",
            "\n",
            "trait Provides\n",
            "{\n",
            "    func get() -> bool;\n",
            "}\n",
            "\n",
            "impl Holder(Provides)\n",
            "{\n",
            "    func get() -> bool\n",
            "    {\n",
            "        return true;\n",
            "    }\n",
            "\n",
            "    func get() -> bool\n",
            "    {\n",
            "        return false;\n",
            "    }\n",
            "}\n",
        ));

        let result = compilation
            .trait_implementation_conformance(source_implementation(&compilation))
            .unwrap_or_else(|error| panic!("conformance must publish: {error:?}"));

        assert_eq!(
            crate::test_support::diagnostic_kinds(result.diagnostics()),
            [DiagnosticKind::CheckingDuplicateTraitFulfillment]
        );

        assert!(result.value().extra_fulfillments().is_empty());
        assert_eq!(result.value().duplicate_fulfillments().len(), 1);
        assert!(!result.value().is_valid());

        assert_goal_state_diagnostic_kind(result.diagnostics(), DiagnosticKind::CheckingDuplicateTraitFulfillment);

        let diagnostics = result.diagnostics().iter().collect::<Vec<_>>();

        let [diagnostic] = diagnostics.as_slice() else {
            panic!("test source must produce one duplicate diagnostic");
        };

        assert_eq!(diagnostic.related_locations().len(), 1);

        assert_eq!(
            diagnostic.related_locations()[0].kind(),
            DiagnosticRelatedLocationKind::FirstDeclaration
        );
    }

    #[test]
    fn subject_lifecycle_declarations_satisfy_finalizer_and_destructor_requirements() {
        let compilation = compilation(concat!(
            "module app;\n",
            "\n",
            "struct Holder\n",
            "{\n",
            "    async finalize()\n",
            "    {\n",
            "    }\n",
            "\n",
            "    destruct()\n",
            "    {\n",
            "    }\n",
            "}\n",
            "\n",
            "trait Provides\n",
            "{\n",
            "    async finalize();\n",
            "    destruct();\n",
            "}\n",
            "\n",
            "impl Holder(Provides)\n",
            "{\n",
            "}\n",
        ));

        let result = compilation
            .trait_implementation_conformance(source_implementation(&compilation))
            .unwrap_or_else(|error| panic!("conformance must publish: {error:?}"));

        assert!(result.diagnostics().is_empty(), "{:?}", result.diagnostics());

        assert!(result.value().is_valid());

        assert!(
            result
                .value()
                .requirements()
                .iter()
                .all(|entry| matches!(entry.resolution(), TraitRequirementResolution::SubjectLifecycle(_)))
        );
    }

    /// Asserts that the only source implementation conforms without diagnostics.
    #[track_caller]
    fn assert_valid_conformance(compilation: &crate::Compilation) {
        let result = compilation
            .trait_implementation_conformance(source_implementation(compilation))
            .unwrap_or_else(|error| panic!("conformance must publish: {error:?}"));

        assert!(result.diagnostics().is_empty(), "{:?}", result.diagnostics());

        assert!(result.value().is_valid());
    }

    fn source_implementation(compilation: &crate::Compilation) -> ImplementationSymbolId {
        let symbols = compilation
            .symbol_graph()
            .unwrap_or_else(|error| panic!("symbol graph must be available: {error:?}"));

        symbols
            .unnamed_trait_implementations()
            .iter()
            .find(|symbol| symbol.origin() == SymbolOrigin::Source)
            .map(|symbol| ImplementationSymbolId::from(symbol.id()))
            .unwrap_or_else(|| panic!("test source must declare one trait implementation"))
    }
}
