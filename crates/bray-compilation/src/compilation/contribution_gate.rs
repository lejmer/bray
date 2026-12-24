use std::sync::Arc;

use bray_binder::malformed_directive_argument_diagnostic;
use bray_bound_tree::{
    AnyBoundNodeId, BoundExpression, BoundOperator, BoundReferenceTarget, BoundUnit, BoundUnitKey, BoundUnitKind,
    BoundWalkControl, BoundWalkEvent, walk_bound_unit_view,
};
use bray_checker::{
    ConstantChecker, ConstantForm, ConstantTermInput, DefaultConstantChecker, constant_eligibility_diagnostic,
    evaluate_constant_term, semantic_unit_context,
};
use bray_compiler_known::RepresentationRole;
use bray_declarations::ModulePartId;
use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticBag, DiagnosticKind, DiagnosticLabel, DiagnosticLabelKind,
    DiagnosticLayoutMeasure, DiagnosticName, DiagnosticNote, DiagnosticNoteKind, DiagnosticRelatedLocation,
    DiagnosticRelatedLocationKind, DiagnosticResult, DiagnosticTargetDependency, DiagnosticTargetValue, SeverityKind,
};
use bray_source::SourceSpan;
use bray_symbols::{
    AnyConstantDefinitionId, AnySymbolId, ConstantInstanceKey, ConstantValueData, ConstantValueId, ConstantValueKind,
    DirectiveArgumentName, DirectiveArgumentTemplate, DirectiveKind, DirectiveSurface, DirectiveTemplate,
    IntegerConstant, IntegerSign, ModuleContributionGate, ModuleSymbol, NamedTypeSymbolId, ProductKind, StructSymbolId,
    TargetDependency, TargetInput, TargetLayoutDependency, TargetPropertyDependency, TargetTrailingLayout, TypeId,
};
use bray_target::{TargetPropertyKind, TargetPropertyValue};

use super::Compilation;
use super::binder::bind_module_part_directives_for_selection;
use super::checker::checker_result;
use super::constant::{CompilationConstantTemplateResolver, collect_constant_references};
use super::diagnostics::source_diagnostic;
use super::directive::first_directive;
use super::semantic_error::{SemanticDataKind, SemanticQueryContext, SemanticQueryFailure, SemanticQueryViolation};
use super::substitution::{empty_substitution, named_type};

use crate::fact::{CancellationToken, CompilationFactKey, FactQueryError};

impl Compilation {
    /// Returns the cached target and product availability of one raw module contribution.
    ///
    /// The ID belongs to this compilation's unselected declaration table. This
    /// preserves availability evidence independently of checked product entries.
    pub fn module_contribution_gate(
        &self,
        part: ModulePartId,
    ) -> Result<Arc<DiagnosticResult<ModuleContributionGate>>, FactQueryError> {
        self.module_contribution_gate_with_cancellation(part, &self.state.cancellation)
    }

    pub(in crate::compilation) fn module_contribution_gate_with_cancellation(
        &self,
        part: ModulePartId,
        cancellation: &CancellationToken,
    ) -> Result<Arc<DiagnosticResult<ModuleContributionGate>>, FactQueryError> {
        let cell = self.state.module_contribution_gates.cell(part);

        let result = cell.get_or_compute(
            &self.state.fact_runtime,
            CompilationFactKey::ModuleContributionGate(part),
            cancellation,
            || self.compute_module_contribution_gate(part, cancellation).map(Arc::new),
        )?;

        Ok(Arc::clone(result))
    }

    /// Returns the first dependency that the selected target doesn't satisfy, with the selected value.
    pub(in crate::compilation) fn target_dependency_mismatch(
        &self,
        dependencies: &[TargetDependency],
    ) -> Result<Option<(TargetDependency, Option<TargetDependency>)>, FactQueryError> {
        for dependency in dependencies {
            let selected = self.target_dependency(dependency.input())?;

            if selected != Some(*dependency) {
                return Ok(Some((*dependency, selected)));
            }
        }

        Ok(None)
    }

    /// Returns the error that rejects an imported record when one of its target facts differs here.
    pub(in crate::compilation) fn target_mismatch_diagnostics(
        &self,
        owner: AnySymbolId,
        dependencies: &[TargetDependency],
    ) -> Result<DiagnosticBag, FactQueryError> {
        let mut diagnostics = DiagnosticBag::new();

        let Some((recorded, selected)) = self.target_dependency_mismatch(dependencies)? else {
            return Ok(diagnostics);
        };

        let context = self.checker_context(&self.state.cancellation)?;
        let name = DiagnosticName::qualified(&bray_checker::declaration_path(&context, owner)?);

        let (dependency, expected, actual) = match (recorded, selected) {
            (TargetDependency::Property(recorded), Some(TargetDependency::Property(selected))) => {
                let property = bray_checker::declaration_path(&context, AnySymbolId::from(recorded.property()))?;

                (
                    DiagnosticTargetDependency::Property(DiagnosticName::qualified(&property)),
                    self.diagnostic_target_value(recorded.value())?,
                    self.diagnostic_target_value(selected.value())?,
                )
            }
            (TargetDependency::Layout(recorded), Some(TargetDependency::Layout(selected))) => {
                let trailing = |layout: &TargetLayoutDependency| {
                    layout.trailing().map(|trailing| (trailing.offset(), trailing.stride()))
                };

                // A type has trailing storage on every target or on none.
                let ((recorded_offset, recorded_stride), (selected_offset, selected_stride)) =
                    match (trailing(&recorded), trailing(&selected)) {
                        (Some(recorded), Some(selected)) => (recorded, selected),
                        (None, None) => ((0, 0), (0, 0)),
                        mismatch => panic!("a type's trailing storage doesn't depend on the target: {mismatch:?}"),
                    };

                let measures = [
                    (DiagnosticLayoutMeasure::Size, recorded.size(), selected.size()),
                    (DiagnosticLayoutMeasure::Alignment, recorded.alignment(), selected.alignment()),
                    (DiagnosticLayoutMeasure::TrailingOffset, recorded_offset, selected_offset),
                    (DiagnosticLayoutMeasure::TrailingStride, recorded_stride, selected_stride),
                ];

                let (measure, expected, actual) = measures
                    .into_iter()
                    .find(|(_, expected, actual)| expected != actual)
                    .expect("differing layouts differ in one measure");

                (
                    DiagnosticTargetDependency::Layout {
                        ty: bray_checker::diagnostic_type(&context, recorded.ty())?,
                        measure,
                    },
                    DiagnosticTargetValue::Integer(expected),
                    DiagnosticTargetValue::Integer(actual),
                )
            }
            (recorded, selected) => {
                panic!("the selected target answers every recorded target dependency: {recorded:?} {selected:?}")
            }
        };

        diagnostics.add(
            Diagnostic::new(DiagnosticKind::BindingInterfaceTargetMismatch, SeverityKind::Error)
                .with_arg(DiagnosticArg::declaration_name(name))
                .with_arg(DiagnosticArg::target_dependency(dependency))
                .with_arg(DiagnosticArg::expected_target_value(expected))
                .with_arg(DiagnosticArg::actual_target_value(actual)),
        );

        Ok(diagnostics)
    }

    fn diagnostic_target_value(&self, value: ConstantValueId) -> Result<DiagnosticTargetValue, FactQueryError> {
        let values = self.semantic_value_store()?;

        Ok(match values.constant_value_data(value).kind() {
            kind @ ConstantValueKind::String(_) => DiagnosticTargetValue::String(
                bray_diagnostics::DiagnosticSnippet::of(&bray_checker::ConstantSpelling(kind)),
            ),
            ConstantValueKind::Boolean(value) => DiagnosticTargetValue::Boolean(*value),
            ConstantValueKind::Integer(value) => {
                DiagnosticTargetValue::Integer(value.to_u64().expect("target properties hold unsigned 64-bit integers"))
            }
            kind => panic!("target properties hold strings, Booleans or integers: {kind:?}"),
        })
    }

    /// Returns the selected target's value of one target dependency, if the target has one.
    pub(in crate::compilation) fn target_dependency(
        &self,
        input: TargetInput,
    ) -> Result<Option<TargetDependency>, FactQueryError> {
        match input {
            TargetInput::Property(symbol) => {
                let property = self
                    .available_compiler_known_symbols()
                    .provider()
                    .symbol_target_property(symbol);

                let Some(property) = property else {
                    return Ok(None);
                };

                Ok(Some(TargetDependency::Property(TargetPropertyDependency::new(
                    symbol,
                    self.target_property_value(property)?,
                ))))
            }
            TargetInput::Layout(ty) => {
                let layout = self.constant_memory_layout(ty, &self.state.cancellation)?;

                Ok(layout.value().map(|(layout, trailing)| {
                    TargetDependency::Layout(TargetLayoutDependency::new(
                        ty,
                        layout.size(),
                        layout.alignment().get(),
                        trailing.map(|(offset, stride)| TargetTrailingLayout::new(offset, stride)),
                    ))
                }))
            }
        }
    }

    pub(in crate::compilation) fn target_constant_value(
        &self,
        definition: AnyConstantDefinitionId,
    ) -> Result<Option<ConstantValueId>, FactQueryError> {
        let AnyConstantDefinitionId::Constant(symbol) = definition else {
            return Ok(None);
        };

        let Some(property) = self
            .available_compiler_known_symbols()
            .provider()
            .symbol_target_property(symbol)
        else {
            return Ok(None);
        };

        self.target_property_value(property).map(Some)
    }

    fn module_contribution_gate_key(
        &self,
        module: &ModuleSymbol,
        argument: &DirectiveArgumentTemplate,
    ) -> Result<BoundUnitKey, FactQueryError> {
        // The unit key retains the module's Arc-backed identity after this graph lookup.
        BoundUnitKey::target_gate(module.key().clone(), argument.expression().syntax()).ok_or_else(|| {
            SemanticQueryFailure::contract(
                SemanticQueryContext::SymbolKey(module.key().clone()),
                SemanticQueryViolation::Missing(SemanticDataKind::BoundUnit),
            )
            .into()
        })
    }

    fn compute_module_contribution_gate(
        &self,
        part: ModulePartId,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticResult<ModuleContributionGate>, FactQueryError> {
        let declarations = self.declaration_table();

        let fact = CompilationFactKey::ModuleContributionGate(part);

        let part = declarations.module_part(part).ok_or_else(|| {
            FactQueryError::from(SemanticQueryFailure::contract(
                SemanticQueryContext::Fact(fact.clone()),
                SemanticQueryViolation::Missing(SemanticDataKind::DeclarationRecord),
            ))
        })?;

        let symbols = self.discovery_symbol_graph()?;

        let module = symbols.module_for_part(part.id()).ok_or_else(|| {
            FactQueryError::from(SemanticQueryFailure::contract(
                SemanticQueryContext::Fact(fact),
                SemanticQueryViolation::Missing(SemanticDataKind::Symbol),
            ))
        })?;

        let context = self.discovery_binding_context(cancellation)?;

        let directives = bind_module_part_directives_for_selection(&context, module.id(), part)
            .map_err(super::binder::binding_query_error)?;

        let (directives, mut diagnostics) = directives.into_parts();

        add_duplicate_gate_diagnostics(&directives, &mut diagnostics);

        let test_directive = first_directive(&directives, DirectiveKind::Test);

        if let Some(directive) = test_directive
            && !directive.arguments().is_empty()
        {
            let spelling = self.anchor_snippet(directive.syntax());

            diagnostics.add(
                source_diagnostic(directive.syntax(), DiagnosticKind::CheckingInvalidTestModuleDirective)
                    .with_arg(DiagnosticArg::actual_count(
                        u64::try_from(directive.arguments().len()).unwrap_or(u64::MAX),
                    ))
                    .with_arg(DiagnosticArg::token_text(spelling))
                    .with_label(DiagnosticLabel::primary(
                        DiagnosticLabelKind::InvalidProductConfiguration,
                        directive.syntax().span(),
                    ))
                    .with_note(DiagnosticNote::new(DiagnosticNoteKind::TestDirectiveRequirements)),
            );
        }

        let test_enabled = test_directive.is_none_or(|_| self.product_kind() == ProductKind::Test);

        let target_gate = match first_directive(&directives, DirectiveKind::Target) {
            Some(directive) => match directive.arguments() {
                [argument] if *argument.name() == DirectiveArgumentName::Positional => {
                    let key = self.module_contribution_gate_key(module, argument)?;

                    self.evaluate_module_target_gate(key, cancellation)?
                }
                arguments => {
                    // Binding the directive already reports an argument with broken syntax.
                    if !diagnostics.has_errors() {
                        let syntax = arguments
                            .last()
                            .map_or(directive.syntax(), |argument| argument.expression().syntax());

                        diagnostics.add(malformed_directive_argument_diagnostic(
                            syntax.span(),
                            DiagnosticNoteKind::WriteOneConditionInGate,
                        ));
                    }

                    DiagnosticResult::without_diagnostics(ModuleContributionGate::new(false, []))
                }
            },
            None => DiagnosticResult::without_diagnostics(ModuleContributionGate::new(true, [])),
        };

        let (target_gate, target_diagnostics) = target_gate.into_parts();

        diagnostics.add_range(target_diagnostics);

        // The combined gate retains the target gate's Arc-backed dependency identities.
        Ok(DiagnosticResult::new(
            ModuleContributionGate::new(
                test_enabled && target_gate.is_enabled(),
                target_gate.dependencies().iter().cloned(),
            ),
            diagnostics,
        ))
    }

    fn evaluate_module_target_gate(
        &self,
        key: BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticResult<ModuleContributionGate>, FactQueryError> {
        if key.kind() != BoundUnitKind::TargetGate {
            return Err(SemanticQueryFailure::contract(
                SemanticQueryContext::Unit(key),
                SemanticQueryViolation::Unsupported(SemanticDataKind::BoundUnit),
            )
            .into());
        }

        // Independently cached semantic results retain the same Arc-backed unit identity.
        let bound = self.bound_unit_with_cancellation(key.clone(), cancellation)?;

        // The published gate owns its diagnostics.
        let mut diagnostics = bound.result().diagnostics().clone();

        // Checking any other expression could need the declarations that this gate selects.
        if !diagnostics.has_errors()
            && let Some(source) = self.expression_outside_target_gate(bound.result().value())
        {
            diagnostics.add(constant_eligibility_diagnostic(bound.result().value(), source));
        }

        if diagnostics.has_errors() {
            return Ok(DiagnosticResult::new(ModuleContributionGate::new(false, []), diagnostics));
        }

        let semantics = self.expression_semantics_with_cancellation(key.clone(), cancellation)?;
        let patterns = self.patterns_with_cancellation(key.clone(), cancellation)?;
        let context = self.checker_context_for(&key, cancellation)?;

        let semantic_context = semantic_unit_context(context.symbols(), bound.result().value());

        let mut dependencies = Vec::new();

        let references = collect_constant_references(
            bound.result().value(),
            semantics.result().value().selections(),
            |_, target, _| {
                let Some(dependency) = self.target_gate_reference(target)? else {
                    return Ok(None);
                };

                let values = self.semantic_value_store()?;
                let property = AnyConstantDefinitionId::Constant(dependency.property());
                let substitution = empty_substitution(values, property.into_any())?;

                let term = values
                    .intern_constant_term(ConstantInstanceKey::new(property, substitution, None).into())
                    .map_err(FactQueryError::SemanticValueStore)?;

                dependencies.push(dependency);

                Ok(Some(term))
            },
        )?;

        let input = ConstantTermInput::new(semantics.result().value().types(), semantics.result().value().selections())
            .with_references(references);

        let unit = bray_checker::CheckerUnitView::new(bound.result().value(), &semantic_context, &context);
        let term = checker_result(DefaultConstantChecker.check_constant_term(unit, &input))?;

        diagnostics = DiagnosticBag::merged_all([
            &diagnostics,
            semantics.result().diagnostics(),
            patterns.result().diagnostics(),
            term.diagnostics(),
        ]);

        let enabled = match term.into_parts().0 {
            _ if diagnostics.has_errors() => false,
            ConstantForm::Term(term) => {
                let syntax = key.source();
                let resolver = CompilationConstantTemplateResolver::new(self, cancellation);

                let evaluated = checker_result(evaluate_constant_term(
                    &context,
                    term,
                    self.target_property_type(TargetPropertyKind::ScalarBool)?,
                    &resolver,
                    Some(syntax.span()),
                ))?;

                diagnostics = diagnostics.merged(evaluated.diagnostics());

                match evaluated.value() {
                    Some(value) => {
                        let read = value.usage().targets().as_slice();

                        // The gate depends on the properties that the evaluation read.
                        dependencies.retain(|dependency| read.contains(&TargetInput::Property(dependency.property())));

                        self.target_gate_is_enabled(value.value(), &diagnostics)?
                    }
                    None => false,
                }
            }
            ConstantForm::Code(inexpressible) => {
                diagnostics.add(inexpressible);

                false
            }
        };

        Ok(DiagnosticResult::new(
            ModuleContributionGate::new(enabled, dependencies),
            diagnostics,
        ))
    }

    /// Finds the first expression that a target gate can't contain.
    fn expression_outside_target_gate(&self, unit: &BoundUnit) -> Option<SourceSpan> {
        let provider = self.available_compiler_known_symbols().provider();
        let mut outside = None;

        let _outcome = walk_bound_unit_view(unit.view(), unit.root(), |event| {
            let BoundWalkEvent::Enter(AnyBoundNodeId::Expression(id)) = event else {
                return BoundWalkControl::Continue;
            };

            let expression = unit.view().expression(id).expect("walked gate expression exists");

            let is_permitted = match expression {
                BoundExpression::Literal(_) | BoundExpression::UnresolvedReference(_) | BoundExpression::Error(_) => {
                    true
                }
                BoundExpression::Name(name) => matches!(
                    name.target(),
                    BoundReferenceTarget::Surface(AnySymbolId::Constant(symbol))
                        if provider.symbol_target_property(symbol).is_some()
                ),
                BoundExpression::Unary(operation) => operation.operator() == BoundOperator::LogicalNot,
                BoundExpression::Binary(operation) => {
                    operation.operator().is_logical() || operation.operator().is_comparison()
                }
                _ => false,
            };

            if is_permitted {
                return BoundWalkControl::Continue;
            }

            outside = Some(expression.origin().source_anchor().span());

            BoundWalkControl::Stop
        });

        outside
    }

    fn target_gate_reference(
        &self,
        target: BoundReferenceTarget,
    ) -> Result<Option<TargetPropertyDependency>, FactQueryError> {
        let BoundReferenceTarget::Surface(AnySymbolId::Constant(symbol)) = target else {
            return Ok(None);
        };

        let provider = self.available_compiler_known_symbols().provider();

        let Some(property) = provider.symbol_target_property(symbol) else {
            return Ok(None);
        };

        let value = self.target_property_value(property)?;

        Ok(Some(TargetPropertyDependency::new(symbol, value)))
    }

    fn target_gate_is_enabled(
        &self,
        value: ConstantValueId,
        diagnostics: &DiagnosticBag,
    ) -> Result<bool, FactQueryError> {
        if diagnostics.has_errors() {
            return Ok(false);
        }

        let value = self.semantic_value_store()?.constant_value_data(value);

        match value.kind() {
            ConstantValueKind::Boolean(value) => Ok(*value),
            ConstantValueKind::Error => Ok(false),
            _ => Ok(false),
        }
    }

    pub(in crate::compilation) fn target_property_value(
        &self,
        property: TargetPropertyKind,
    ) -> Result<ConstantValueId, FactQueryError> {
        let property_value = self.requested_target().profile().property(property);

        let value = match property_value {
            TargetPropertyValue::String(value) => ConstantValueKind::String(Arc::from(value)),
            TargetPropertyValue::Usize(value) => ConstantValueKind::Integer(unsigned_integer(value)),
            TargetPropertyValue::Boolean(value) => ConstantValueKind::Boolean(value),
        };

        let ty = self.target_property_type(property)?;

        self.semantic_value_store()?
            .intern_constant_value(ConstantValueData::new(ty, value))
            .map_err(FactQueryError::SemanticValueStore)
    }

    pub(in crate::compilation) fn target_property_type(
        &self,
        property: TargetPropertyKind,
    ) -> Result<TypeId, FactQueryError> {
        let role = match self.requested_target().profile().property(property) {
            TargetPropertyValue::String(_) => RepresentationRole::String,
            TargetPropertyValue::Usize(_) => RepresentationRole::ScalarUsize,
            TargetPropertyValue::Boolean(_) => RepresentationRole::ScalarBool,
        };

        let definition = self
            .available_compiler_known_symbols()
            .representation_symbol::<StructSymbolId>(role)
            .ok_or_else(|| {
                FactQueryError::from(SemanticQueryFailure::contract(
                    SemanticQueryContext::CompilerKnownRepresentation(role),
                    SemanticQueryViolation::Missing(SemanticDataKind::Symbol),
                ))
            })?;

        named_type(self.semantic_value_store()?, NamedTypeSymbolId::Struct(definition))
    }
}

fn add_duplicate_gate_diagnostics(directives: &DirectiveSurface, diagnostics: &mut DiagnosticBag) {
    for kind in [DirectiveKind::Target, DirectiveKind::Test] {
        let matching = directives
            .directives()
            .iter()
            .filter(|directive| directive.kind() == kind)
            .collect::<Vec<_>>();

        for (index, directive) in matching.iter().copied().enumerate().skip(1) {
            diagnostics.add(duplicate_module_contribution_directive(directive, &matching[..index]));
        }
    }
}

fn duplicate_module_contribution_directive(directive: &DirectiveTemplate, prior: &[&DirectiveTemplate]) -> Diagnostic {
    let syntax = directive.syntax();
    let span = syntax.span();

    let mut diagnostic = Diagnostic::new(
        DiagnosticKind::CheckingDuplicateModuleContributionDirective,
        SeverityKind::Error,
    )
    .with_arg(DiagnosticArg::actual_syntax_kind(syntax.syntax_kind()))
    .with_primary_span(span)
    .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::DuplicateModuleContribution, span));

    for prior in prior {
        let prior = prior.syntax();

        diagnostic = diagnostic.with_related_location(DiagnosticRelatedLocation::new(
            DiagnosticRelatedLocationKind::FirstDeclaration,
            prior.span(),
        ));
    }

    diagnostic
}

fn unsigned_integer(value: u64) -> IntegerConstant {
    let bytes = value.to_be_bytes();

    let first = bytes.iter().position(|byte| *byte != 0).unwrap_or(bytes.len());

    IntegerConstant::new(IntegerSign::NonNegative, bytes[first..].iter().copied())
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use bray_diagnostics::{DiagnosticArg, DiagnosticKind, DiagnosticNoteKind};
    use bray_symbols::{
        AnyConstantDefinitionId, ConstantInstanceKey, ConstantValueKind, SymbolOrigin, TargetPropertyDependency,
    };
    use bray_target::TargetPropertyKind;

    use crate::test_support::{
        compilation, compilation_with_sources_and_target_profile, compilation_with_target_profile,
        encoded_semantic_dependency, package_identity, source_input,
    };
    use crate::{Compilation, CompilationRequest};

    #[test]
    fn target_gates_publish_exact_dependencies_and_selected_results() {
        let enabled = compilation("@target(target.scalar.U64) module app;");
        let enabled_gate = module_gate(&enabled);

        assert!(
            enabled_gate.diagnostics().is_empty(),
            "{:?}, dependencies: {:?}",
            enabled_gate.diagnostics(),
            enabled_gate.value().dependencies()
        );

        assert!(enabled_gate.value().is_enabled());

        let [dependency] = enabled_gate.value().dependencies() else {
            panic!("target gate must retain one exact target dependency");
        };

        assert_dependency(&enabled, dependency, TargetPropertyKind::ScalarU64);

        let disabled = compilation("@target(target.atomic.U128) module app;");
        let disabled_gate = module_gate(&disabled);

        assert!(disabled_gate.diagnostics().is_empty(), "{:?}", disabled_gate.diagnostics());

        assert!(!disabled_gate.value().is_enabled());

        let [dependency] = disabled_gate.value().dependencies() else {
            panic!("target gate must retain one exact target dependency");
        };

        assert_dependency(&disabled, dependency, TargetPropertyKind::AtomicU128);
    }

    #[test]
    fn target_gates_use_ordinary_constant_boolean_operators() {
        let negated = compilation("@target(!target.atomic.U128) module app;");
        let gate = module_gate(&negated);

        assert!(gate.diagnostics().is_empty(), "{:?}", gate.diagnostics());
        assert!(gate.value().is_enabled());

        let [dependency] = gate.value().dependencies() else {
            panic!("target gate must retain one exact target dependency");
        };

        assert_dependency(&negated, dependency, TargetPropertyKind::AtomicU128);

        let composed = compilation("@target(target.scalar.U64 && !target.atomic.U128) module app;");
        let gate = module_gate(&composed);

        assert!(gate.diagnostics().is_empty(), "{:?}", gate.diagnostics());
        assert!(gate.value().is_enabled());
        assert_eq!(gate.value().dependencies().len(), 2);
    }

    #[test]
    fn target_gates_use_ordinary_constant_comparisons() {
        let compilation = compilation("@target(target.pointer.BITS == 64) module app;");
        let gate = module_gate(&compilation);

        assert!(gate.diagnostics().is_empty(), "{:?}", gate.diagnostics());
        assert!(gate.value().is_enabled());

        let [dependency] = gate.value().dependencies() else {
            panic!("target gate must retain one exact target dependency");
        };

        assert_dependency(&compilation, dependency, TargetPropertyKind::PointerBits);
    }

    #[test]
    fn target_gates_compare_c_abi_scalar_spellings() {
        let compilation = compilation("@target(target.c.LONG == \"i64\") module app;");
        let gate = module_gate(&compilation);

        assert!(gate.diagnostics().is_empty(), "{:?}", gate.diagnostics());
        assert!(gate.value().is_enabled());

        let [dependency] = gate.value().dependencies() else {
            panic!("target gate must retain the exact C ABI target dependency");
        };

        assert_dependency(&compilation, dependency, TargetPropertyKind::CLong);
    }

    #[test]
    fn target_gates_select_each_c_scalar_mapping_independently() {
        let baseline = crate::SelectedTarget::baseline();
        let baseline_profile = baseline.profile();
        let baseline_properties = baseline_profile.properties();

        let c_abi = bray_target::TargetCDataModel::try_new(&[(
            bray_target::TargetCScalarKind::Int,
            bray_target::TargetScalarKind::I32,
        )])
        .unwrap_or_else(|| panic!("mixed C registry fixture must be valid"));

        let properties = bray_target::TargetProperties::new(
            baseline_properties.identity().clone(),
            baseline_properties.scalars(),
            baseline_properties.atomics(),
            baseline_properties.abis(),
            c_abi,
            baseline_properties.address_spaces(),
            baseline_properties.alignments(),
            baseline_properties.operations(),
        );

        let profile = bray_target::TargetProfile::try_new(
            baseline_profile.identity().clone(),
            baseline_profile.machine().clone(),
            properties,
        )
        .unwrap_or_else(|error| panic!("mixed C registry target must be valid: {error:?}"));

        let available =
            compilation_with_target_profile("@target(target.c.INT == \"i32\") module app;", profile.clone());

        let unavailable =
            compilation_with_target_profile("@target(target.c.UNSIGNED_INT == \"u32\") module app;", profile.clone());

        let explicitly_unavailable = compilation_with_target_profile(
            "@target(target.c.UNSIGNED_INT == \"unavailable\") module app;",
            profile.clone(),
        );

        let standard_library = compilation_with_sources_and_target_profile(
            &[
                include_str!("../../../../standard-library/std/src/ffi/c/int.bray"),
                include_str!("../../../../standard-library/std/src/ffi/c/unsigned_int.bray"),
                include_str!("../../../../standard-library/std/src/ffi/c/double.bray"),
                "trusted module std.ffi.c; trusted predicate witnessed();",
            ],
            profile,
        );

        let symbols = standard_library
            .symbol_graph()
            .unwrap_or_else(|error| panic!("mixed C registry symbols must build: {error:?}"));

        let structures = symbols
            .structures()
            .iter()
            .filter(|structure| structure.origin() == SymbolOrigin::Source)
            .filter_map(|structure| symbols.member_name(structure.id().into()))
            .map(|name| name.as_str())
            .collect::<Vec<_>>();

        assert!(module_gate(&available).value().is_enabled());
        assert!(!module_gate(&unavailable).value().is_enabled());
        assert!(module_gate(&explicitly_unavailable).value().is_enabled());
        assert_eq!(structures, ["Int"]);
    }

    #[test]
    fn target_gate_dependencies_exclude_short_circuited_references() {
        let compilation = compilation("@target(target.scalar.U64 || target.atomic.U64) module app;");

        let gate = module_gate(&compilation);

        assert!(gate.diagnostics().is_empty(), "{:?}", gate.diagnostics());
        assert!(gate.value().is_enabled());

        let [dependency] = gate.value().dependencies() else {
            panic!("target gate must retain only the evaluated target dependency");
        };

        assert_dependency(&compilation, dependency, TargetPropertyKind::ScalarU64);
    }

    #[test]
    fn repeated_and_concurrent_target_gate_demand_is_stable() {
        let compilation = compilation("@target(target.scalar.U64) module app;");

        let [part] = compilation.declaration_table().module_parts() else {
            panic!("fixture must contain one module contribution");
        };

        let results = std::thread::scope(|scope| {
            let first = scope.spawn(|| compilation.module_contribution_gate(part.id()));
            let second = scope.spawn(|| compilation.module_contribution_gate(part.id()));

            [first, second].map(|thread| {
                thread
                    .join()
                    .unwrap_or_else(|_| panic!("target gate demand must not panic"))
                    .unwrap_or_else(|error| panic!("target gate demand must complete: {error:?}"))
            })
        });

        assert!(Arc::ptr_eq(&results[0], &results[1]));
        assert_eq!(results[0], results[1]);
    }

    #[test]
    fn non_boolean_target_gates_publish_disabled_recovered_results() {
        let compilation = compilation("@target(target.pointer.BITS) module app;");
        let gate = module_gate(&compilation);

        assert!(!compilation.check_diagnostics().is_empty());
        assert!(!gate.diagnostics().is_empty());
        assert!(!gate.value().is_enabled());

        let [dependency] = gate.value().dependencies() else {
            panic!("target gate must retain its selected target dependency");
        };

        assert_dependency(&compilation, dependency, TargetPropertyKind::PointerBits);
    }

    #[test]
    fn target_gates_reject_expressions_that_need_declarations() {
        for gate in [
            "available()",
            "available",
            "AVAILABLE",
            "app.AVAILABLE",
            "Point { x = 1 }.x == 1",
            "target.identity.SYSTEM.missing",
            "target.identity.SYSTEM.length() == 5",
            "target.identity.SYSTEM[0] == 1",
            "\"a\" + \"b\" == \"ab\"",
            "[true; 2][0]",
            "(true, false).0",
            "all([true])",
            "lambda() -> bool { return true; }()",
        ] {
            let compilation = compilation(&format!(
                "@target({gate}) module app; const AVAILABLE: bool = true; struct Point {{ x: i32; }} \
                 func available() -> bool {{ return true; }}"
            ));

            let result = module_gate(&compilation);

            assert!(
                result
                    .diagnostics()
                    .iter()
                    .filter(|diagnostic| diagnostic.kind() == DiagnosticKind::CheckingInvalidConstantExpression)
                    .any(|diagnostic| {
                        diagnostic
                            .notes()
                            .iter()
                            .any(|note| note.kind() == DiagnosticNoteKind::UseTargetPropertiesInGate)
                    }),
                "{gate}: {:?}",
                result.diagnostics()
            );

            assert!(!result.value().is_enabled(), "{gate}");
            assert!(compilation.check_diagnostics().has_errors(), "{gate}");
        }
    }

    #[test]
    fn target_gates_have_only_built_in_operators() {
        const OPERANDS: [&str; 9] = [
            "target.identity.SYSTEM",
            "target.pointer.BITS",
            "target.atomic.U64",
            "1",
            "2i",
            "1.5",
            "'a'",
            "\"a\"",
            "b\"a\"",
        ];

        for left in OPERANDS {
            for right in OPERANDS {
                for operator in ["==", "!=", "<", ">=", "&&", "||"] {
                    let compilation = compilation(&format!("@target({left} {operator} {right}) module app;"));

                    // Every combination gives a value or an error.
                    let gate = module_gate(&compilation);

                    assert!(
                        !gate.value().is_enabled() || !gate.diagnostics().has_errors(),
                        "{left} {operator} {right}"
                    );
                }
            }
        }

        let ordered = compilation("@target(target.identity.SYSTEM < \"windows\") module app;");

        assert!(module_gate(&ordered).diagnostics().has_errors());
    }

    #[test]
    fn target_gates_have_one_positional_condition() {
        for arguments in ["", "true, false", "true, true", "x = true"] {
            let compilation = compilation(&format!("@target({arguments}) module app;"));
            let gate = module_gate(&compilation);

            assert!(!gate.value().is_enabled(), "{arguments}");

            let kinds = gate
                .diagnostics()
                .iter()
                .map(|diagnostic| diagnostic.kind())
                .collect::<Vec<_>>();

            assert_eq!(kinds, [DiagnosticKind::BindingMalformedDirectiveArgument], "{arguments}");
        }
    }

    #[test]
    fn test_modules_have_no_arguments() {
        for argument in ["1", "true", "\"a\"", "x = 1", "missing", "call()"] {
            for source in [
                format!("@test({argument}) module app;"),
                format!("module app; @test({argument}) module inner {{}}"),
            ] {
                let kinds = compilation(&source)
                    .check_diagnostics()
                    .iter()
                    .map(|diagnostic| diagnostic.kind())
                    .collect::<Vec<_>>();

                assert_eq!(kinds, [DiagnosticKind::CheckingInvalidTestModuleDirective], "{source}");
            }
        }
    }

    #[test]
    fn target_gates_report_unknown_names() {
        for gate in ["targt.identity.SYSTEM == \"linux\"", "missing", "!missing"] {
            let compilation = compilation(&format!("@target({gate}) module app;"));
            let result = module_gate(&compilation);

            let kinds = result
                .diagnostics()
                .iter()
                .map(|diagnostic| diagnostic.kind())
                .collect::<Vec<_>>();

            assert_eq!(kinds, [DiagnosticKind::BindingUnresolvedName], "{gate}");
        }
    }

    #[test]
    fn target_gates_cannot_name_dependencies() {
        let fixture = bray_package_interface::test_support::encoded_semantic_test_interface();
        let source = format!("@target({}.AVAILABLE) module app;", fixture.package.as_str());

        let compilation = Compilation::load(
            CompilationRequest::new(package_identity(), vec![source_input(&source, 0)])
                .with_dependency_interfaces([encoded_semantic_dependency(&fixture)]),
        );

        assert!(module_gate(&compilation).diagnostics().has_errors());
        assert!(compilation.check_diagnostics().has_errors());
    }

    #[test]
    fn malformed_target_gates_do_not_contribute_to_the_selected_graph() {
        let compilation = compilation("@target() module app;");
        let gate = module_gate(&compilation);

        assert!(!gate.diagnostics().is_empty());
        assert!(!gate.value().is_enabled());

        assert!(
            compilation
                .product_source_graph()
                .unwrap_or_else(|error| panic!("source graph must be available: {error:?}"))
                .declarations()
                .module_parts()
                .is_empty()
        );
    }

    #[test]
    fn module_test_directives_reject_entry_constraints() {
        let compilation = compilation("@test(serial) module app;");
        let gate = module_gate(&compilation);

        assert!(
            gate.diagnostics()
                .iter()
                .any(|diagnostic| diagnostic.kind() == DiagnosticKind::CheckingInvalidTestModuleDirective)
        );

        bray_testing::assert_goal_state_diagnostic_kind(
            gate.diagnostics(),
            DiagnosticKind::CheckingInvalidTestModuleDirective,
        );

        let diagnostic = gate
            .diagnostics()
            .by_kind(DiagnosticKind::CheckingInvalidTestModuleDirective)
            .next()
            .unwrap_or_else(|| panic!("invalid module test directive must be produced"));

        assert_eq!(diagnostic.args().first(), Some(&DiagnosticArg::actual_count(1)));

        assert_eq!(diagnostic.args().len(), 2);
    }

    #[test]
    fn target_properties_are_ordinary_selected_target_constants() {
        let compilation = compilation("module app;");
        let provider = compilation.available_compiler_known_symbols().provider();

        let symbol = provider
            .target_property_symbol(TargetPropertyKind::ScalarU64)
            .unwrap_or_else(|| panic!("compiler-known target property must be available"));

        let definition = AnyConstantDefinitionId::Constant(symbol);

        let substitution = crate::compilation::substitution::empty_substitution(
            compilation
                .semantic_value_store()
                .unwrap_or_else(|error| panic!("semantic values must be available: {error:?}")),
            definition.into_any(),
        )
        .unwrap_or_else(|error| panic!("target property substitution must be valid: {error:?}"));

        let instance = ConstantInstanceKey::new(definition, substitution, None);

        let value = compilation
            .constant_instance(instance)
            .unwrap_or_else(|error| panic!("target property instance must be available: {error:?}"));

        assert!(value.diagnostics().is_empty());

        let data = compilation
            .semantic_value_store()
            .unwrap_or_else(|error| panic!("semantic values must be available: {error:?}"))
            .constant_value_data(value.value().value());

        assert_eq!(data.kind(), &ConstantValueKind::Boolean(true));
    }

    fn module_gate(
        compilation: &crate::Compilation,
    ) -> Arc<bray_diagnostics::DiagnosticResult<bray_symbols::ModuleContributionGate>> {
        let [part] = compilation.declaration_table().module_parts() else {
            panic!("fixture must contain one module contribution");
        };

        compilation
            .module_contribution_gate(part.id())
            .unwrap_or_else(|error| panic!("target gate must be available: {error:?}"))
    }

    fn assert_dependency(
        compilation: &crate::Compilation,
        dependency: &TargetPropertyDependency,
        expected: TargetPropertyKind,
    ) {
        let provider = compilation.available_compiler_known_symbols().provider();

        assert_eq!(provider.symbol_target_property(dependency.property()), Some(expected));

        assert_eq!(
            dependency.value(),
            compilation
                .target_property_value(expected)
                .unwrap_or_else(|error| panic!("selected target property must be available: {error:?}"))
        );
    }
}
