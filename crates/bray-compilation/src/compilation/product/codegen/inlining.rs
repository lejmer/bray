use std::collections::BTreeMap;
use std::num::NonZeroU16;

use bray_bound_tree::BoundOperator;
use bray_checker::{fold_machine_integer_binary, fold_machine_integer_truncate, fold_machine_integer_unary};
use bray_codegen::{
    CodegenCallSite, CodegenOptions, CodegenTarget, DebugInformationMode, OptimizationLevel, RuntimeObservationMode,
    SizePreference, demanded_callable_instance_for_call,
};
use bray_compiler_known::{IntegerRepresentation, RepresentationRole};
use bray_ir::{MirCall, MirCallableReference, MirOperationId, MirUnit, MirUnitKey};
use bray_lowering::{ConcreteMirContext, InlineSignature, InlineSitePolicy, InliningContext};
use bray_symbols::{
    ConstantTermId, ConstantValueId, ConstantValueKind, IntegerConstant, NamedTypeSymbolId, SemanticValueStore, TypeId,
};

use super::super::super::{CodegenPreparationError, Compilation};
use super::super::specialization::{ConcreteCodegenCallee, ConcreteCodegenInstance};
use crate::fact::CancellationToken;

/// Selects which call sites code generation options allow the inliner to expand.
/// Returns `None` when the options exclude inlining.
pub(super) fn inline_site_policy(options: CodegenOptions) -> Option<InlineSitePolicy> {
    if options.optimization() != OptimizationLevel::Full
        || options.debug_information() == DebugInformationMode::Full
        || options.runtime_observations() == RuntimeObservationMode::Memory
        || options.size_preference() == SizePreference::MinimumSize
    {
        return None;
    }

    Some(match options.size_preference() {
        SizePreference::Size => InlineSitePolicy::ConstantArguments,
        _ => InlineSitePolicy::AllCalls,
    })
}

/// Specialization inputs that lowering demands while it simplifies and inlines concrete MIR.
pub(super) struct ConcreteMirQueries<'compilation> {
    compilation: &'compilation Compilation,
    values: &'compilation SemanticValueStore,
    target: &'compilation CodegenTarget,
    options: CodegenOptions,
    cancellation: &'compilation CancellationToken,
}

impl<'compilation> ConcreteMirQueries<'compilation> {
    pub(super) fn new(
        compilation: &'compilation Compilation,
        target: &'compilation CodegenTarget,
        options: CodegenOptions,
        cancellation: &'compilation CancellationToken,
    ) -> Result<Self, CodegenPreparationError> {
        Ok(Self {
            compilation,
            values: compilation.semantic_value_store()?,
            target,
            options,
            cancellation,
        })
    }
}

impl ConcreteMirQueries<'_> {
    fn pointer_width_bits(&self) -> NonZeroU16 {
        self.compilation
            .selected_target()
            .target()
            .profile()
            .machine()
            .pointer_width_bits()
    }
}

impl ConcreteMirContext for ConcreteMirQueries<'_> {
    type Instance = ConcreteCodegenInstance;
    type Error = CodegenPreparationError;

    fn semantic_values(&self) -> &SemanticValueStore {
        self.values
    }

    fn representation_role(&self, definition: NamedTypeSymbolId) -> Option<RepresentationRole> {
        crate::compilation::foreign::compiler_known_representation(self.compilation, definition)
    }

    fn fold_integer_unary(
        &self,
        operator: BoundOperator,
        operand: &IntegerConstant,
        role: RepresentationRole,
    ) -> ConstantValueKind {
        fold_machine_integer_unary(operator, operand, role, self.pointer_width_bits())
    }

    fn fold_integer_binary(
        &self,
        operator: BoundOperator,
        left: &IntegerConstant,
        right: &IntegerConstant,
        representation: IntegerRepresentation,
    ) -> Option<ConstantValueKind> {
        fold_machine_integer_binary(operator, left, right, representation, self.pointer_width_bits())
    }

    fn fold_integer_truncate(
        &self,
        operand: &IntegerConstant,
        source: IntegerRepresentation,
        target: IntegerRepresentation,
    ) -> ConstantValueKind {
        fold_machine_integer_truncate(operand, source, target, self.pointer_width_bits())
    }

    fn check_cancelled(&self) -> Result<(), Self::Error> {
        Ok(self.cancellation.check()?)
    }

    fn substituted_type(&self, instance: &Self::Instance, ty: TypeId) -> Result<TypeId, Self::Error> {
        Ok(self
            .compilation
            .substitute_codegen_type(ty, instance.substitution(), self.cancellation)?)
    }

    fn concrete_constant(
        &self,
        instance: &Self::Instance,
        term: ConstantTermId,
        ty: TypeId,
    ) -> Result<ConstantValueId, Self::Error> {
        self.compilation.codegen_constant(term, ty, instance, self.cancellation)
    }
}

impl InliningContext for ConcreteMirQueries<'_> {
    type InstanceKey = bray_codegen::CodegenInstanceKey;

    fn instance_key(&self, instance: &Self::Instance) -> Self::InstanceKey {
        instance.key().clone()
    }

    fn instance_template<'instance>(&self, instance: &'instance Self::Instance) -> &'instance MirUnitKey {
        instance.key().template()
    }

    fn signature(&self, instance: &Self::Instance) -> Result<InlineSignature, Self::Error> {
        let signature = self.compilation.codegen_instance_signature(instance, self.cancellation)?;

        Ok(InlineSignature {
            abi: signature.abi(),
            variadic: signature.is_variadic(),
            parameters: signature.parameters().len(),
            panic_report_context: signature.has_panic_report_context(),
        })
    }

    fn direct_callee(
        &self,
        owner: &Self::Instance,
        operation: MirOperationId,
        call: &MirCall,
    ) -> Result<Option<Self::Instance>, Self::Error> {
        let demand = demanded_callable_instance_for_call(CodegenCallSite::Operation(operation), call)
            .expect("direct call has a concrete demand");

        let callee = self
            .compilation
            .concrete_codegen_callee(owner, &demand, None, self.target, self.cancellation)?;

        Ok(match callee {
            ConcreteCodegenCallee::Instance(callee) => Some(callee),
            ConcreteCodegenCallee::Conversion(_) => None,
        })
    }

    fn prepared_body(&self, instance: &Self::Instance) -> Result<MirUnit, Self::Error> {
        let basic = self.options.with_optimization(OptimizationLevel::Basic);

        self.compilation
            .optimized_mir_for_plan(instance, None, basic, self.target, self.cancellation)
    }

    fn concrete_type(&self, instance: &Self::Instance, ty: TypeId) -> Result<TypeId, Self::Error> {
        self.compilation
            .concrete_codegen_type(ty, instance.substitution(), Some(instance), self.cancellation)
    }

    fn has_substitution_bindings(&self, instance: &Self::Instance) -> bool {
        instance
            .substitution()
            .is_some_and(|substitution| !self.values.generic_substitution_data(substitution).bindings().is_empty())
    }

    fn concrete_callables(
        &self,
        instance: &Self::Instance,
        body: &MirUnit,
    ) -> Result<BTreeMap<MirCallableReference, MirCallableReference>, Self::Error> {
        self.compilation.concrete_mir_callables(instance, body, self.cancellation)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};
    use std::sync::Arc;

    use bray_codegen::{CodegenOptions, DebugInformationMode, OptimizationLevel, SizePreference};
    use bray_ir::{MirOperand, MirOperationKind, MirTerminatorKind, MirUnitKey, inline_call};
    use bray_package_interface::{
        InterfaceLanguageRevision, InterfaceProductIdentity, InterfaceProductKind, InterfaceValidationLimits,
        InterfaceValidationPolicy, PackageImplementationArtifact, PackageInterfaceIdentity, encode_package_interface,
    };
    use bray_symbols::PackageIdentity;

    use crate::fact::CancellationToken;

    fn reachability(
        source: &str,
        options: CodegenOptions,
    ) -> super::super::super::specialization::ConcreteCodegenReachability {
        let compilation = crate::test_support::compilation_with_product(source, bray_symbols::ProductKind::Executable);

        reachability_for_compilation(&compilation, options)
    }

    fn reachability_for_compilation(
        compilation: &crate::Compilation,
        options: CodegenOptions,
    ) -> super::super::super::specialization::ConcreteCodegenReachability {
        let cancellation = CancellationToken::new();

        let target = compilation.selected_target().target().codegen_target().expect("test target");

        let semantic = compilation.product_semantics().expect("product semantics");

        let roots = compilation
            .product_root_instances(semantic.value(), None, &target, &cancellation)
            .expect("root instances");

        compilation
            .codegen_reachability(roots, None, &target, options, false, &cancellation)
            .expect("reachability must close")
    }

    fn direct_calls(graph: &super::super::super::specialization::ConcreteCodegenReachability) -> usize {
        graph
            .graph()
            .instances()
            .iter()
            .map(|instance| {
                instance
                    .mir()
                    .operations()
                    .iter()
                    .filter(|operation| matches!(operation.kind(), MirOperationKind::Call(_)))
                    .count()
            })
            .sum()
    }

    #[test]
    fn full_inlines_scalar_wrapper_before_dependency_discovery() {
        let source = r#"
            module app;

            func unused() {}

            func enabled(pos value: bool) -> bool
            {
                return value;
            }

            func main()
            {
                if enabled(false)
                {
                    unused();
                }
            }
        "#;

        let compilation = crate::test_support::compilation_with_product(source, bray_symbols::ProductKind::Executable);

        let release = crate::BuildConfiguration::Release.codegen_options();

        let full_debug = CodegenOptions::new(
            OptimizationLevel::Full,
            release.size_preference(),
            DebugInformationMode::Full,
            release.reproducibility(),
            release.runtime_observations(),
        );

        let none = reachability_for_compilation(&compilation, CodegenOptions::default());

        let basic =
            reachability_for_compilation(&compilation, crate::BuildConfiguration::Development.codegen_options());

        let full = reachability_for_compilation(&compilation, release);

        let timed = reachability_for_compilation(
            &compilation,
            crate::BuildConfiguration::TimedRelease {
                inner_iterations: std::num::NonZeroU64::new(3).expect("nonzero iterations"),
            }
            .codegen_options(),
        );

        let observed =
            reachability_for_compilation(&compilation, crate::BuildConfiguration::ObservedRelease.codegen_options());

        let debug = reachability_for_compilation(&compilation, full_debug);

        assert!(none.graph().instances().len() > full.graph().instances().len());
        assert!(basic.graph().instances().len() > full.graph().instances().len());
        assert_eq!(full.graph().instances().len(), 1);
        assert_eq!(timed.graph().instances().len(), 1);
        assert!(observed.graph().instances().len() > full.graph().instances().len());
        assert!(debug.graph().instances().len() > full.graph().instances().len());
        assert!(direct_calls(&basic) > 0);
        assert_eq!(direct_calls(&full), 0);
        assert_eq!(direct_calls(&timed), 0);
        assert_eq!(full.graph().instances()[0].mir().validate(), Ok(()));
    }

    #[test]
    fn an_edited_function_is_inlined_with_its_new_body() {
        let source = |version, text: &str| {
            bray_source::SourceInput::virtual_text(
                bray_source::SourceIdentity::new(1),
                "main.bray",
                bray_source::SourceVersion::new(version),
                text.to_owned(),
            )
        };

        let text = r#"
            module app;

            func repeated(pos value: bool) -> bool
            {
                if value
                {
                    return repeated(false);
                }

                return value;
            }

            func edited() -> bool
            {
                return false;
            }

            func main()
            {
                if edited() {}
            }
        "#;

        let release = crate::BuildConfiguration::Release.codegen_options();

        let previous = crate::test_support::compilation_with_product(text, bray_symbols::ProductKind::Executable)
            .updated_sources(vec![source(0, text)]);

        assert_eq!(direct_calls(&reachability_for_compilation(&previous, release)), 0);

        // The caller stays as it is, but it holds a copy of the edited body.
        let edited = text.replace("return false;", "return repeated(true);");
        let updated = previous.updated_sources(vec![source(1, &edited)]);

        assert!(direct_calls(&reachability_for_compilation(&updated, release)) > 0);
    }

    #[test]
    fn scalar_splices_keep_named_arguments_in_declaration_order() {
        let full = reachability(
            r"
            module app;
            func unused() {}
            func select(first: bool, second: bool) -> bool {
                return first && !second;
            }
            func main() {
                if select(second = false, first = true) {} else { unused(); }
            }
        ",
            crate::BuildConfiguration::Release.codegen_options(),
        );

        assert_eq!(full.graph().instances().len(), 1);
        assert_eq!(direct_calls(&full), 0);
    }

    #[test]
    fn nonunwinding_call_splice_keeps_following_operations() {
        let source = r#"
            module app;
            func unused() {}
            func identity(pos value: bool) -> bool { return value; }
            func main() {
                if !identity(true) { unused(); }
            }
        "#;

        let full = reachability(source, crate::BuildConfiguration::Release.codegen_options());

        assert_eq!(direct_calls(&full), 0);
        assert_eq!(full.graph().instances().len(), 1);
        assert_eq!(full.graph().instances()[0].mir().validate(), Ok(()));
    }

    #[test]
    fn recursive_calls_close_without_query_cycles() {
        let mutual = r#"
            module app;

            func first(pos value: bool) -> bool
            {
                if value { return second(false); }
                return false;
            }

            func second(pos value: bool) -> bool
            {
                if value { return first(false); }
                return false;
            }

            func main()
            {
                if first(false) {}
            }
        "#;

        let direct = r#"
            module app;

            func recur(pos value: bool) -> bool
            {
                if value { return recur(false); }
                return false;
            }

            func main()
            {
                if recur(false) {}
            }
        "#;

        for source in [direct, mutual] {
            let full = reachability(source, crate::BuildConfiguration::Release.codegen_options());

            for instance in full.graph().instances() {
                assert_eq!(instance.mir().validate(), Ok(()), "{:?}", instance.key());
            }
        }
    }

    #[test]
    fn nested_scalar_wrappers_inline_into_the_final_body() {
        let source = r#"
            module app;

            func unused() {}

            func inner(pos value: bool) -> bool
            {
                return value;
            }

            func outer(pos value: bool) -> bool
            {
                return inner(value);
            }

            func main()
            {
                if outer(false) { unused(); }
            }
        "#;

        let basic = reachability(source, crate::BuildConfiguration::Development.codegen_options());

        let full = reachability(source, crate::BuildConfiguration::Release.codegen_options());

        assert!(basic.graph().instances().len() > full.graph().instances().len());
        assert_eq!(full.graph().instances().len(), 1);
        assert_eq!(direct_calls(&full), 0);
    }

    #[test]
    fn call_free_constructors_inline_into_their_callers() {
        let source = r#"
            module app;

            struct Pair
            {
                first: i32;
                second: i32;
            }

            func unused() {}

            func empty_pair() -> Pair
            {
                return { first = 0, second = 0 };
            }

            func main()
            {
                let pair: Pair = empty_pair();

                if pair.first == 1 { unused(); }
            }
        "#;

        let full = reachability(source, crate::BuildConfiguration::Release.codegen_options());

        assert_eq!(full.graph().instances().len(), 1);
        assert_eq!(direct_calls(&full), 0);
    }

    #[test]
    fn inline_budget_leaves_later_calls_and_is_repeatable() {
        let mut source = String::from(
            r#"
            module app;

            func unused() {}

            func enabled(pos value: bool) -> bool
            {
                let a = !value;
                let b = !a;
                let c = !b;
                let d = !c;
                let e = !d;
                let f = !e;
                let g = !f;
                let h = !g;
                return h;
            }

            func main()
            {
        "#,
        );

        for _ in 0..30 {
            source.push_str("if enabled(false) { unused(); }\n");
        }

        source.push_str("}\n");

        let compilation = crate::test_support::compilation_with_product(&source, bray_symbols::ProductKind::Executable);

        let basic =
            reachability_for_compilation(&compilation, crate::BuildConfiguration::Development.codegen_options());

        let first = reachability_for_compilation(&compilation, crate::BuildConfiguration::Release.codegen_options());

        let second = reachability_for_compilation(&compilation, crate::BuildConfiguration::Release.codegen_options());

        assert!(direct_calls(&first) > 0);
        assert!(direct_calls(&first) < direct_calls(&basic));
        assert_eq!(first.graph(), second.graph());
    }

    #[test]
    fn arithmetic_with_overflow_policy_keeps_the_call() {
        let source = r#"
            module app;

            func increment(pos value: i32) -> i32
            {
                return value + 1;
            }

            func main()
            {
                if increment(1) == 2 {}
            }
        "#;

        let full = reachability(source, crate::BuildConfiguration::Release.codegen_options());

        assert!(direct_calls(&full) > 0);

        for instance in full.graph().instances() {
            assert_eq!(instance.mir().validate(), Ok(()), "{:?}", instance.key());
        }
    }

    #[test]
    fn borrowed_arguments_inline_while_owned_cleanup_keeps_its_boundary() {
        let borrowed = r#"
            module app;

            func borrow_identity(pos value: &bool) -> &bool
            {
                return value;
            }

            func main()
            {
                let value: bool = false;
                let held: &bool = borrow_identity(&value);
            }
        "#;

        let owned = r#"
            module app;

            struct Flag
            {
                value: bool;

                destruct()
                {
                }
            }

            func inspect(pos value: Flag) -> bool
            {
                return value.value;
            }

            func main()
            {
                let value: Flag = Flag { value = false, };
                if inspect(value) {}
            }
        "#;

        let borrowed = reachability(borrowed, crate::BuildConfiguration::Release.codegen_options());

        assert_eq!(direct_calls(&borrowed), 0);

        let owned = reachability(owned, crate::BuildConfiguration::Release.codegen_options());

        assert!(direct_calls(&owned) > 0);
    }

    #[test]
    fn concrete_generic_scalar_wrapper_with_local_store_inlines() {
        let source = r#"
            module app;

            func unused() {}

            func identity<T>(pos value: T) -> T
            {
                let copy: T = value;
                return copy;
            }

            func main()
            {
                if identity<bool>(false)
                {
                    unused();
                }
            }
        "#;

        let basic = reachability(source, crate::BuildConfiguration::Development.codegen_options());

        let full = reachability(source, crate::BuildConfiguration::Release.codegen_options());

        assert!(direct_calls(&basic) > 0);
        assert_eq!(direct_calls(&full), 0);
        assert_eq!(full.graph().instances().len(), 1);

        for instance in full.graph().instances() {
            assert_eq!(instance.mir().validate(), Ok(()), "{:?}", instance.key());
        }
    }

    #[test]
    fn size_preferences_keep_repeated_dynamic_calls() {
        let source = r#"
            module app;

            func enabled(pos value: bool) -> bool
            {
                return value;
            }

            func repeated(pos value: bool) -> bool
            {
                let first: bool = enabled(value);
                let second: bool = enabled(value);
                return first && second;
            }
        "#;

        let compilation = crate::test_support::compilation_with_product(source, bray_symbols::ProductKind::Library);

        let release = crate::BuildConfiguration::Release.codegen_options();

        let options = |size| {
            CodegenOptions::new(
                release.optimization(),
                size,
                release.debug_information(),
                release.reproducibility(),
                release.runtime_observations(),
            )
        };

        let default = reachability_for_compilation(&compilation, options(SizePreference::None));
        let size = reachability_for_compilation(&compilation, options(SizePreference::Size));

        let minimum = reachability_for_compilation(&compilation, options(SizePreference::MinimumSize));

        assert_eq!(direct_calls(&default), 0);
        assert_eq!(direct_calls(&size), 2);
        assert_eq!(direct_calls(&minimum), 2);

        for instance in size.graph().instances() {
            assert_eq!(instance.mir().validate(), Ok(()), "{:?}", instance.key());
        }
    }

    #[test]
    fn async_boundary_does_not_inline() {
        let source = r#"
            module app;

            async func enabled(pos value: bool) -> bool
            {
                return value;
            }

            async func main()
            {
                if await enabled(false) {}
            }
        "#;

        let full = reachability(source, crate::BuildConfiguration::Release.codegen_options());

        let instances = full.graph().instances();

        let frames = instances
            .iter()
            .filter(|instance| instance.mir().frame_descriptor().is_some())
            .count();

        assert_eq!(frames, 2, "the caller and the awaited function keep their own frames");

        assert!(
            instances
                .iter()
                .flat_map(|instance| instance.mir().operations())
                .any(|operation| matches!(
                    operation.kind(),
                    MirOperationKind::Async(bray_ir::MirAsyncOperation::CreateFrame { .. })
                )),
            "the awaited call creates its frame instead of being inlined"
        );
    }

    #[test]
    fn scalar_splice_passes_the_argument_to_a_branching_callee() {
        let compilation = crate::test_support::compilation_with_product(
            r#"
            module app;

            func select(pos value: bool) -> bool
            {
                if value
                {
                    return false;
                }
                return true;
            }

            func caller(pos value: bool) -> bool
            {
                return !value == select(value);
            }

            func main()
            {
                if caller(false) {}
            }
        "#,
            bray_symbols::ProductKind::Executable,
        );

        let graph = reachability_for_compilation(&compilation, CodegenOptions::default());

        let body = |name| {
            let key = crate::test_support::source_function_body_key(&compilation, name);

            graph
                .graph()
                .instances()
                .iter()
                .find(|instance| instance.mir().key() == &MirUnitKey::Bound(key.clone()))
                .expect("source function is reachable")
                .mir()
        };

        let caller = body("caller");
        let callee = body("select");

        assert!(callee.blocks().len() > 1, "regression covers callee control-flow forwarding");

        assert!(
            caller.operations().iter().any(|operation| matches!(
                operation.kind(),
                MirOperationKind::Unary { operator: bray_ir::MirUnaryOperator::Not, .. }
            )),
            "caller retains the prefix value used after the call"
        );

        let (site, _) = caller
            .operations_with_ids()
            .find(|(_, operation)| matches!(operation.kind(), MirOperationKind::Call(_)))
            .expect("caller retains its selected call");

        let inlined = inline_call(
            bray_mir_construction::MirConstructionCapability::obtain(),
            caller,
            site,
            callee,
            &BTreeMap::new(),
            &BTreeMap::new(),
            bray_ir::MirInlineParameters::Scalar,
        )
        .expect("MIR capacity")
        .expect("scalar call is eligible");

        assert_eq!(inlined.validate(), Ok(()));

        // The callee reads its parameter from storage, and the splice turns that read into the passed argument.
        assert!(
            inlined.blocks().iter().any(|block| matches!(
                (block.parameters(), block.terminator().kind()),
                ([argument], MirTerminatorKind::Branch { condition: MirOperand::Value(condition), .. })
                    if condition == argument
            )),
            "the callee branches on the argument it received"
        );
    }

    #[test]
    fn cross_file_splice_preserves_callee_source() {
        let compilation = crate::Compilation::load(crate::CompilationRequest::with_options(
            crate::test_support::package_identity(),
            vec![
                crate::test_support::source_input(
                    "module app; func identity(pos value: bool) -> bool { return value; }",
                    0,
                ),
                crate::test_support::source_input("module app; func main() { if identity(false) {} }", 1),
            ],
            crate::CompilationOptions::new(
                crate::WorkerBudget::serial(),
                bray_symbols::ProductKind::Executable,
                crate::SelectedTarget::baseline(),
            ),
        ));

        assert!(
            compilation.check_diagnostics().is_empty(),
            "{:#?}",
            compilation.check_diagnostics()
        );

        let basic =
            reachability_for_compilation(&compilation, crate::BuildConfiguration::Development.codegen_options());

        let caller = basic
            .graph()
            .instances()
            .iter()
            .find(|instance| {
                instance
                    .mir()
                    .operations()
                    .iter()
                    .any(|operation| matches!(operation.kind(), MirOperationKind::Call(_)))
            })
            .expect("caller instance");

        let callee = basic
            .graph()
            .instances()
            .iter()
            .find(|instance| instance.key() != caller.key())
            .expect("callee instance");

        let (site, operation) = caller
            .mir()
            .operations_with_ids()
            .find(|(_, operation)| matches!(operation.kind(), MirOperationKind::Call(_)))
            .expect("call site");

        let inlined = inline_call(
            bray_mir_construction::MirConstructionCapability::obtain(),
            caller.mir(),
            site,
            callee.mir(),
            &BTreeMap::new(),
            &BTreeMap::new(),
            bray_ir::MirInlineParameters::Scalar,
        )
        .expect("MIR capacity")
        .expect("scalar splice");

        assert_ne!(operation.source(), callee.mir().blocks()[0].source());

        assert!(
            inlined
                .blocks()
                .iter()
                .any(|block| block.source() == callee.mir().blocks()[0].source())
        );

        assert_eq!(inlined.validate(), Ok(()));
    }

    fn imported_consumer(library_source: &str, consumer_source: &str) -> crate::Compilation {
        imported_consumer_with_native_inputs(library_source, consumer_source, &[])
    }

    fn imported_consumer_with_native_inputs(
        library_source: &str,
        consumer_source: &str,
        native_links: &[bray_symbols::NativeLinkRequirement],
    ) -> crate::Compilation {
        let package = PackageIdentity::try_new("example.dependency").expect("package identity");
        let product = InterfaceProductIdentity::try_new("library").expect("product identity");

        let identity = PackageInterfaceIdentity::try_new(
            package.clone(),
            crate::test_support::package_version(),
            product.clone(),
            InterfaceProductKind::Library,
            "public",
        )
        .expect("interface identity");

        let revision = InterfaceLanguageRevision::new(0);
        let export = crate::PackageInterfaceExportRequest::new(identity, revision);

        let library = crate::Compilation::load(
            crate::CompilationRequest::with_options(
                package.clone(),
                vec![crate::test_support::source_input(library_source, 0)],
                crate::CompilationOptions::new(
                    crate::WorkerBudget::serial(),
                    bray_symbols::ProductKind::Library,
                    crate::SelectedTarget::baseline(),
                )
                .with_native_link_inputs(native_links.iter().cloned()),
            )
            .with_package_interface_export(export)
            .with_dependency_interfaces([crate::test_support::runtime_standard_library_dependency(
                &crate::SelectedTarget::baseline(),
            )]),
        );

        assert!(!library.check_diagnostics().has_errors(), "{:#?}", library.check_diagnostics());

        let bundle = library
            .package_interface_export_bundle()
            .expect("export bundle")
            .as_ref()
            .expect("valid export");

        let interface = encode_package_interface(bundle).expect("encoded interface");
        let policy = InterfaceValidationPolicy::new(revision);

        let implementation = PackageImplementationArtifact::try_from_export_bundle(
            &interface,
            bundle,
            InterfaceValidationLimits::default(),
        )
        .expect("implementation artifact");

        let dependency = crate::DependencyInterfaceInput::new(
            package,
            product,
            "dependency.brayi",
            interface.shared_bytes(),
            policy,
        )
        .with_implementation_artifact("dependency.brayimpl", Arc::new(implementation));

        let consumer = crate::Compilation::load(
            crate::CompilationRequest::with_options(
                crate::test_support::package_identity(),
                vec![crate::test_support::source_input(consumer_source, 0)],
                crate::CompilationOptions::new(
                    crate::WorkerBudget::serial(),
                    bray_symbols::ProductKind::Executable,
                    crate::SelectedTarget::baseline(),
                )
                .with_native_link_inputs(native_links.iter().cloned()),
            )
            .with_dependency_interfaces([
                dependency,
                crate::test_support::runtime_standard_library_dependency(&crate::SelectedTarget::baseline()),
            ]),
        );

        assert!(consumer.check_diagnostics().is_empty(), "{:#?}", consumer.check_diagnostics());

        consumer
    }

    #[test]
    fn imported_transfer_leaves_keep_native_demand_separate_at_every_optimization_level() {
        use super::super::super::realization::NativeBoundaryMapping;

        let native_links = [bray_symbols::NativeLinkRequirement::new(
            bray_base::NonEmptySharedStr::try_new("fixture").expect("fixture library name"),
            bray_symbols::NativeLinkKind::System,
        )];

        let library = r#"
            trusted module transfers;

            @link(name = "fixture", kind = system)
            @symbol(name = "fixture_read")
            @abi(c)
            extern trusted internal func native_read(pos length: i32) -> i32 uses(foreign_call);

            @link(name = "fixture", kind = system)
            @symbol(name = "fixture_write")
            @abi(c)
            extern trusted internal func native_write(pos length: i32) -> i32 uses(foreign_call);

            internal func request_length(pos length: i32) -> i32
            {
                return if length > 127 { yield 127; } else { yield length; };
            }

            internal func transfer_result(pos count: i32, progress: &mut i32) -> i32
            {
                if count < 0 { return -1; }
                progress.* = count;
                return 0;
            }

            trusted func read(pos length: i32, progress: &mut i32) -> i32
                uses(foreign_call)
            {
                progress.* = 0;
                if length == 0 { return 0; }
                let count: i32 = trusted native_read(request_length(length));
                return transfer_result(count, progress = progress);
            }

            trusted func write(pos length: i32, progress: &mut i32) -> i32
                uses(foreign_call)
            {
                progress.* = 0;
                if length == 0 { return 0; }
                let count: i32 = trusted native_write(request_length(length));
                return transfer_result(count, progress = progress);
            }
        "#;

        for operation in ["read", "write"] {
            let source = format!(
                "module app; using example.dependency.transfers; \
                 func main() -> i32 {{ let mut progress: i32 = 0; \
                 return example.dependency.transfers.{operation}(4, progress = &mut progress); }}"
            );

            let consumer = imported_consumer_with_native_inputs(library, &source, &native_links);

            for options in [
                CodegenOptions::default(),
                crate::BuildConfiguration::Development.codegen_options(),
                crate::BuildConfiguration::Release.codegen_options(),
            ] {
                let graph = reachability_for_compilation(&consumer, options);

                let keeps_imported_bodies = graph
                    .graph()
                    .instances()
                    .iter()
                    .any(|instance| matches!(instance.key().template(), MirUnitKey::ImportedExecutable(_)));

                // The imported calls keep their non-unwinding behavior, so release builds inline them all.
                assert_eq!(keeps_imported_bodies, options.optimization() != OptimizationLevel::Full);

                for instance in graph.graph().instances() {
                    assert_eq!(instance.mir().validate(), Ok(()), "{:?}", instance.key());
                }

                let symbols = graph
                    .graph()
                    .external_instances()
                    .iter()
                    .filter_map(|instance| {
                        match consumer
                            .codegen_native_boundary(
                                graph.instance(instance).expect("reachable concrete instance"),
                                &BTreeSet::new(),
                                &CancellationToken::new(),
                            )
                            .expect("native boundary")
                        {
                            Some(NativeBoundaryMapping::Direct { name, .. }) => Some(name),
                            _ => None,
                        }
                    })
                    .collect::<Vec<_>>();

                assert_eq!(symbols.len(), 1, "{symbols:?}");
                assert_eq!(symbols[0].as_str(), format!("fixture_{operation}"));
            }
        }
    }

    #[test]
    fn source_and_imported_static_borrowed_adapters_inline_before_outcome_lowering() {
        let adapter = r#"
            module adapters;
            struct Sink { mut length: usize; }
            struct Failure { detail: string; }
            func checked_length(pos count: usize) -> usize { assert(count != 0); return count; }
            func checked_count<T>(pos count: usize) -> Result<usize, Failure> {
                assert(count != 0);
                return Ok(count);
            }
            trait Writer {
                mut func write(pos bytes: &[u8]) -> Result<usize, Failure>;
                mut func complete(pos bytes: &[u8]) -> usize {
                    let length: usize = match consume checked_count<Self>(bytes.length()) {
                        case Ok(count) { yield count; }
                        case Error(_) { panic("length failed"); }
                    };
                    let mut written: usize = 0;
                    while written < length {
                        let result: Result<usize, Failure> = self.write(&bytes[written..length]);
                        match result {
                            case Ok(count) {
                                if count == length - written { return length; }
                            }
                            case Error(_) {}
                        }
                        match consume result {
                            case Ok(count) {
                                assert(count > 0 && count <= length - written);
                                written += count;
                            }
                            case Error(error) { panic("write failed"); }
                        }
                    }
                    return length;
                }
            }
            impl SinkWriter = Sink(Writer) {
                mut func write(pos bytes: &[u8]) -> Result<usize, Failure> {
                    let count: usize = checked_length(bytes.length());
                    self.length = count;
                    return Ok(count);
                }
            }
        "#;

        let source = crate::Compilation::load(
            crate::CompilationRequest::with_options(
                crate::test_support::package_identity(),
                vec![crate::test_support::source_input(
                    &format!(
                        "{adapter} func main() {{ let mut sink: Sink = {{ length = 0 }}; let bytes: [u8; 4] = [1; 4]; assert(sink.complete(&bytes[..]) == 4); assert(sink.length == 4); }}"
                    ),
                    0,
                )],
                crate::CompilationOptions::new(
                    crate::WorkerBudget::serial(),
                    bray_symbols::ProductKind::Executable,
                    crate::SelectedTarget::baseline(),
                ),
            )
            .with_dependency_interfaces([
                crate::test_support::runtime_standard_library_dependency(
                    &crate::SelectedTarget::baseline(),
                ),
            ]),
        );

        let imported = imported_consumer(
            adapter,
            r"
            module app;
            using example.dependency.adapters;
            using example.dependency.adapters.SinkWriter;
            func main() {
                let mut sink: example.dependency.adapters.Sink = { length = 0 };
                let bytes: [u8; 4] = [1; 4];
                assert(sink.complete(&bytes[..]) == 4);
                assert(sink.length == 4);
            }
        ",
        );

        for compilation in [&source, &imported] {
            assert!(
                !compilation.check_diagnostics().has_errors(),
                "{:?}",
                compilation.check_diagnostics()
            );

            for configuration in [
                crate::BuildConfiguration::Development,
                crate::BuildConfiguration::Release,
                crate::BuildConfiguration::TimedRelease {
                    inner_iterations: std::num::NonZeroU64::new(3).expect("nonzero iterations"),
                },
            ] {
                let graph = reachability_for_compilation(compilation, configuration.codegen_options());

                let retained_adapter =
                    graph
                        .graph()
                        .instances()
                        .iter()
                        .any(|instance| match instance.key().template() {
                            MirUnitKey::Bound(key) => {
                                matches!(
                                    key.declared_owner().kind(),
                                    bray_symbols::SymbolKind::TraitCallableFulfillment
                                        | bray_symbols::SymbolKind::TraitCallableMember
                                )
                            }
                            MirUnitKey::ImportedExecutable(key) => {
                                matches!(
                                    key.owner().kind(),
                                    bray_symbols::SymbolKind::TraitCallableFulfillment
                                        | bray_symbols::SymbolKind::TraitCallableMember
                                )
                            }
                            _ => false,
                        });

                assert_eq!(retained_adapter, configuration == crate::BuildConfiguration::Development);

                if configuration != crate::BuildConfiguration::Development {
                    let values = compilation.semantic_value_store().expect("semantic values");
                    let mut type_arguments = 0;

                    for instance in graph.graph().instances() {
                        let concrete = graph.instance(instance.key()).expect("concrete instance");

                        let Some(substitution) = concrete.substitution() else {
                            continue;
                        };

                        for binding in values.generic_substitution_data(substitution).bindings() {
                            if let bray_symbols::GenericArgument::Type(ty) = binding.argument() {
                                assert!(!matches!(values.type_data(ty), bray_symbols::TypeData::ContextualSelf(_)));

                                type_arguments += 1;
                            }
                        }
                    }

                    assert!(type_arguments > 0, "the generic helper remains a closed call");
                }

                for instance in graph.graph().instances() {
                    assert_eq!(instance.mir().validate(), Ok(()), "{:?}", instance.key());
                }
            }
        }
    }

    #[test]
    fn imported_scalar_template_inlines_at_concrete_call() {
        let consumer = imported_consumer(
            r#"
                module templates;

                func identity(pos value: bool) -> bool
                {
                    return value;
                }
            "#,
            r#"
                module app;

                using example.dependency.templates.identity;

                func main()
                {
                    if example.dependency.templates.identity(false) {}
                }
            "#,
        );

        let basic = reachability_for_compilation(&consumer, crate::BuildConfiguration::Development.codegen_options());

        let full = reachability_for_compilation(&consumer, crate::BuildConfiguration::Release.codegen_options());

        assert!(
            basic
                .graph()
                .instances()
                .iter()
                .any(|instance| { matches!(instance.key().template(), MirUnitKey::ImportedExecutable(_)) })
        );

        let imported = basic
            .graph()
            .instances()
            .iter()
            .find(|instance| matches!(instance.key().template(), MirUnitKey::ImportedExecutable(_)))
            .expect("imported MIR instance");

        let caller = basic
            .graph()
            .instances()
            .iter()
            .find(|instance| matches!(instance.key().template(), MirUnitKey::Bound(_)))
            .expect("source caller");

        let (site, operation) = caller
            .mir()
            .operations_with_ids()
            .find(|(_, operation)| matches!(operation.kind(), MirOperationKind::Call(_)))
            .expect("imported call site");

        let inlined = inline_call(
            bray_mir_construction::MirConstructionCapability::obtain(),
            caller.mir(),
            site,
            imported.mir(),
            &BTreeMap::new(),
            &BTreeMap::new(),
            bray_ir::MirInlineParameters::Scalar,
        )
        .expect("MIR capacity")
        .expect("scalar splice");

        assert_eq!(inlined.validate(), Ok(()));
        assert_ne!(imported.mir().blocks()[0].source(), operation.source());

        assert!(
            inlined
                .blocks()
                .iter()
                .any(|block| block.source() == imported.mir().blocks()[0].source())
        );

        assert_eq!(full.graph().instances().len(), 1);
        assert_eq!(direct_calls(&full), 0);
    }

    #[test]
    fn imported_concrete_generic_wrapper_with_local_store_inlines() {
        let consumer = imported_consumer(
            r#"
                module templates;

                func identity<T>(pos value: T) -> T
                {
                    let copy: T = value;
                    return copy;
                }
            "#,
            r#"
                module app;

                using example.dependency.templates.identity;

                func main()
                {
                    if example.dependency.templates.identity<bool>(false) {}
                }
            "#,
        );

        let basic = reachability_for_compilation(&consumer, crate::BuildConfiguration::Development.codegen_options());

        let full = reachability_for_compilation(&consumer, crate::BuildConfiguration::Release.codegen_options());

        assert!(direct_calls(&basic) > 0);
        assert_eq!(direct_calls(&full), 0);
        assert_eq!(full.graph().instances().len(), 1);

        for instance in full.graph().instances() {
            assert_eq!(instance.mir().validate(), Ok(()), "{:?}", instance.key());
        }
    }
}
