use std::collections::BTreeMap;

use bray_declarations::{
    DeclarationChunkResult, DeclarationId, DeclarationKind, DeclarationTable, ModulePartId, SyntaxAnchor,
    merge_selected_declaration_chunks, trusted_module_diagnostics,
};
use bray_diagnostics::DiagnosticBag;
use bray_source::SourceSnapshot;
use bray_symbols::{AnySymbolId, ModuleContributionGate, ProductKind, SymbolGraph};

use super::Compilation;
use crate::fact::{CompilationFactKey, FactQueryError};

/// Enabled source declarations for one selected package product and target.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct ProductSourceGraph {
    product_kind: ProductKind,
    declarations: DeclarationTable,
    contribution_gates: BTreeMap<SyntaxAnchor, ModuleContributionGate>,
    /// The module part that contributes each declaration.
    module_parts: BTreeMap<DeclarationId, ModulePartId>,
    diagnostics: DiagnosticBag,
}

impl ProductSourceGraph {
    fn new(
        product_kind: ProductKind,
        declarations: DeclarationTable,
        contribution_gates: BTreeMap<SyntaxAnchor, ModuleContributionGate>,
        diagnostics: DiagnosticBag,
    ) -> Self {
        let module_parts = declarations
            .module_parts()
            .iter()
            .flat_map(|part| part.declarations().iter().map(|declaration| (*declaration, part.id())))
            .collect();

        Self {
            product_kind,
            declarations,
            contribution_gates,
            module_parts,
            diagnostics,
        }
    }

    /// Returns the selected package-product category.
    pub const fn product_kind(&self) -> ProductKind {
        self.product_kind
    }

    /// Returns declarations contributed by enabled module parts.
    pub const fn declarations(&self) -> &DeclarationTable {
        &self.declarations
    }

    /// Returns diagnostics produced while selecting and merging contributions.
    pub const fn diagnostics(&self) -> &DiagnosticBag {
        &self.diagnostics
    }

    pub(super) fn contribution_gate(&self, syntax: SyntaxAnchor) -> Option<&ModuleContributionGate> {
        self.contribution_gates.get(&syntax)
    }

    /// Returns the gate of the module part that contributes a source symbol.
    pub(super) fn symbol_contribution_gate(
        &self,
        symbols: &SymbolGraph,
        symbol: AnySymbolId,
    ) -> Option<&ModuleContributionGate> {
        let declaration = symbols.symbol_key(symbol)?.source_declaration_id()?;
        let part = self.declarations.module_part(*self.module_parts.get(&declaration)?)?;

        self.contribution_gate(part.syntax_anchor())
    }
}

impl Compilation {
    /// Returns enabled source declarations for the selected product and target.
    pub fn product_source_graph(&self) -> Result<&ProductSourceGraph, FactQueryError> {
        self.evaluate_frozen_query(CompilationFactKey::ProductSourceGraph, &self.state.product_source_graph, || {
            self.compute_product_source_graph()
        })
        .as_ref()
        .map_err(Clone::clone)
    }

    fn compute_product_source_graph(&self) -> Result<ProductSourceGraph, FactQueryError> {
        let chunks = self.declaration_chunks();
        let mut contribution_gates = BTreeMap::new();
        let mut gate_diagnostics = DiagnosticBag::new();

        let parts = chunks.iter().flat_map(|chunk| chunk.chunk().module_parts());

        // A condition is bound in the table and the symbols of all module parts. Most packages have no conditions, so
        // they never need these.
        if parts.clone().any(|part| !part.surface().directives().is_empty()) {
            for part in self.declaration_table().module_parts() {
                let gate = self.module_contribution_gate(part.id())?;

                gate_diagnostics.add_range(gate.diagnostics().iter().cloned());

                // The graph retains each gate after releasing its Arc-backed query result.
                contribution_gates.insert(part.syntax_anchor(), gate.value().clone());
            }
        } else {
            contribution_gates.extend(parts.map(|part| (part.syntax_anchor(), ModuleContributionGate::new(true, []))));
        }

        let selected = merge_selected_declaration_chunks(
            chunks,
            |part| {
                contribution_gates
                    .get(&part.syntax_anchor())
                    .is_some_and(ModuleContributionGate::is_enabled)
            },
            |declaration| {
                self.product_kind() == ProductKind::Test
                    || declaration.kind() != DeclarationKind::Function
                    || !declaration
                        .surface()
                        .directives()
                        .iter()
                        .any(|directive| directive.syntax_kind() == bray_syntax::SyntaxKind::TestDirective)
            },
        );

        let (declarations, declaration_diagnostics) = selected.into_parts();

        if let Some(profile) = self.state.fact_runtime.profile() {
            profile.record_metric(
                bray_profile::ProfileMetricKind::Declarations,
                u64::try_from(declarations.declarations().len()).unwrap_or(u64::MAX),
            );
        }

        let diagnostics = gate_diagnostics.merged(&declaration_diagnostics);

        Ok(ProductSourceGraph::new(
            self.product_kind(),
            declarations,
            contribution_gates,
            diagnostics,
        ))
    }

    /// Reports each module whose headers and trusted code disagree about `trusted`.
    ///
    /// This reads the bodies, because a lambda can be trusted. The source graph depends only on the surface.
    pub(super) fn trusted_module_diagnostics(&self) -> Result<DiagnosticBag, FactQueryError> {
        // A syntax error can hide trusted code or change the name of a module.
        if self.syntax_tree_result().diagnostics().has_errors() {
            return Ok(DiagnosticBag::new());
        }

        let source_graph = self.product_source_graph()?;
        let mut sources = Vec::with_capacity(self.source_count());

        for source in self.sources().iter() {
            let chunk = self
                .declaration_chunk(source.source_id())
                .expect("the declaration chunks match the sources")
                .chunk();

            sources.push((chunk, self.trusted_lambdas(chunk.source_id())?));
        }

        Ok(trusted_module_diagnostics(sources, |part| {
            source_graph
                .contribution_gate(part.syntax_anchor())
                .is_some_and(ModuleContributionGate::is_enabled)
        }))
    }

    /// Returns the declarations of each source, in source order.
    pub(super) fn declaration_chunks(&self) -> Vec<&DeclarationChunkResult> {
        let sources = self.sources().iter().map(SourceSnapshot::source_id).collect::<Vec<_>>();

        self.map_queries(sources.len(), |index| {
            self.declaration_chunk(sources[index])
                .expect("the declaration chunks match the sources")
        })
    }
}

#[cfg(test)]
mod tests {
    use std::ptr;

    use bray_declarations::DeclarationName;
    use bray_diagnostics::{DiagnosticArg, DiagnosticKind};
    use bray_source::{SourceIdentity, SourceInput, SourceVersion};
    use bray_symbols::{ProductKind, SymbolOrigin};
    use bray_syntax::SyntaxKind;

    use super::ProductSourceGraph;
    use crate::WorkerBudget;
    use crate::test_support::compilation_with_sources_product_and_worker_budget;

    #[test]
    fn product_source_graphs_are_send_and_sync() {
        fn assert_send_sync<T: Send + Sync>() {}

        assert_send_sync::<ProductSourceGraph>();
    }

    #[test]
    fn a_package_without_conditions_has_one_symbol_graph() {
        let compilation = compilation(&["module app; func present() {}"], ProductKind::Library);

        assert!(has_declaration(source_graph(&compilation), "present"));
        assert!(compilation.symbol_graph().is_ok());
        assert!(compilation.state.discovery_symbol_graph.get().is_none());
        assert!(compilation.state.declaration_table_result.get().is_none());
    }

    #[test]
    fn repeated_and_concurrent_product_source_graph_demand_is_stable() {
        let compilation = compilation(&["module app;"], ProductKind::Library);

        let graphs = std::thread::scope(|scope| {
            let first = scope.spawn(|| compilation.product_source_graph());
            let second = scope.spawn(|| compilation.product_source_graph());

            [first, second].map(|thread| {
                thread
                    .join()
                    .unwrap_or_else(|_| panic!("source graph demand must not panic"))
                    .unwrap_or_else(|error| panic!("source graph demand must complete: {error:?}"))
            })
        });

        assert!(ptr::eq(graphs[0], graphs[1]));
        assert_eq!(graphs[0], graphs[1]);
    }

    #[test]
    fn test_only_source_units_contribute_only_to_test_products() {
        let sources = [
            concat!("@test\n", "module app.tests;\n", "\n", "func only_test()\n", "{\n", "}\n",),
            concat!("module app;\n", "\n", "func ordinary()\n", "{\n", "}\n"),
        ];

        let library = compilation(&sources, ProductKind::Library);
        let test = compilation(&sources, ProductKind::Test);

        assert!(!has_declaration(source_graph(&library), "only_test"));
        assert!(has_discovered_declaration(&library, "only_test"));
        assert_eq!(library.symbol_graph().map(source_function_count), Ok(1));

        assert!(has_declaration(source_graph(&test), "only_test"));
        assert_eq!(test.symbol_graph().map(source_function_count), Ok(2));
    }

    #[test]
    fn disabled_block_module_suffixes_do_not_remove_source_unit_prefixes() {
        let source = concat!(
            "module app;\n",
            "\n",
            "func ordinary()\n",
            "{\n",
            "}\n",
            "\n",
            "@test\n",
            "module app.tests\n",
            "{\n",
            "    func only_test()\n",
            "    {\n",
            "    }\n",
            "}\n",
            "\n",
            "@target(false)\n",
            "module app.disabled\n",
            "{\n",
            "    func unavailable()\n",
            "    {\n",
            "    }\n",
            "}\n",
        );

        let library = compilation(&[source], ProductKind::Library);
        let test = compilation(&[source], ProductKind::Test);

        let library_graph = source_graph(&library);
        let test_graph = source_graph(&test);

        assert!(has_declaration(library_graph, "ordinary"));
        assert!(!has_declaration(library_graph, "only_test"));
        assert!(!has_declaration(library_graph, "unavailable"));
        assert_eq!(library_graph.declarations().module_parts().len(), 1);

        assert!(has_declaration(test_graph, "ordinary"));
        assert!(has_declaration(test_graph, "only_test"));
        assert!(!has_declaration(test_graph, "unavailable"));
        assert_eq!(test_graph.declarations().module_parts().len(), 2);
    }

    #[test]
    fn disabled_source_unit_prefixes_do_not_remove_block_module_suffixes() {
        let source = concat!(
            "@test\n",
            "module app;\n",
            "\n",
            "func only_test()\n",
            "{\n",
            "}\n",
            "\n",
            "module app.production\n",
            "{\n",
            "    func ordinary()\n",
            "    {\n",
            "    }\n",
            "}\n",
        );

        let library = compilation(&[source], ProductKind::Library);
        let test = compilation(&[source], ProductKind::Test);

        let library_graph = source_graph(&library);
        let test_graph = source_graph(&test);

        assert!(!has_declaration(library_graph, "only_test"));
        assert!(has_declaration(library_graph, "ordinary"));
        assert_eq!(library_graph.declarations().module_parts().len(), 1);

        assert!(has_declaration(test_graph, "only_test"));
        assert!(has_declaration(test_graph, "ordinary"));
        assert_eq!(test_graph.declarations().module_parts().len(), 2);
    }

    #[test]
    fn test_functions_contribute_only_to_test_products() {
        let source = concat!(
            "module app;\n",
            "\n",
            "@test\n",
            "func only_test()\n",
            "{\n",
            "}\n",
            "\n",
            "func ordinary()\n",
            "{\n",
            "}\n",
        );

        let library = compilation(&[source], ProductKind::Library);
        let test = compilation(&[source], ProductKind::Test);

        assert!(!has_declaration(source_graph(&library), "only_test"));
        assert!(has_discovered_declaration(&library, "only_test"));

        assert!(has_declaration(source_graph(&test), "only_test"));
    }

    #[test]
    fn test_directives_on_other_declarations_remain_available_for_validation() {
        let source = concat!("module app;\n", "\n", "@test\n", "struct InvalidTest\n", "{\n", "}\n",);

        let library = compilation(&[source], ProductKind::Library);

        assert!(has_declaration(source_graph(&library), "InvalidTest"));
    }

    #[test]
    fn target_gates_remove_disabled_contributions_before_symbol_identity() {
        let sources = [
            concat!("@target(false)\n", "module app;\n", "\n", "func disabled()\n", "{\n", "}\n",),
            concat!("module app;\n", "\n", "func enabled()\n", "{\n", "}\n",),
        ];

        let compilation = compilation(&sources, ProductKind::Library);
        let graph = source_graph(&compilation);

        assert!(!has_declaration(graph, "disabled"));
        assert!(has_declaration(graph, "enabled"));
        assert_eq!(compilation.symbol_graph().map(source_function_count), Ok(1));
    }

    #[test]
    fn inactive_contributions_do_not_create_split_module_conflicts() {
        let sources = ["@test\nmodule app;\n", "internal module app {}\n"];

        let library = compilation(&sources, ProductKind::Library);
        let test = compilation(&sources, ProductKind::Test);

        let library = source_graph(&library);

        assert_eq!(library.declarations().module_parts().len(), 1);

        assert!(
            library
                .diagnostics()
                .by_kind(DiagnosticKind::DeclarationConflictingModuleVisibility)
                .next()
                .is_none()
        );

        let test = source_graph(&test);

        assert_eq!(test.declarations().module_parts().len(), 2);

        assert_eq!(test.declarations().module_parts()[0].surface().visibility(), None);

        assert_eq!(
            test.declarations().module_parts()[1].surface().visibility(),
            Some(SyntaxKind::InternalKeyword)
        );

        assert!(
            test.diagnostics()
                .iter()
                .any(|diagnostic| { diagnostic.kind() == DiagnosticKind::DeclarationConflictingModuleVisibility }),
            "{:?}",
            test.diagnostics()
        );
    }

    #[test]
    fn duplicate_module_contribution_gates_are_diagnosed_structurally() {
        let source = concat!("@test\n", "@test\n", "@test\n", "module app;\n");
        let compilation = compilation(&[source], ProductKind::Test);

        let graph = compilation
            .product_source_graph()
            .unwrap_or_else(|error| panic!("test source graph must build: {error:?}"));

        let diagnostics = graph.diagnostics().iter().collect::<Vec<_>>();

        let [second, third] = diagnostics.as_slice() else {
            panic!("each duplicate contribution gate must produce one diagnostic");
        };

        for diagnostic in [second, third] {
            assert_eq!(diagnostic.kind(), DiagnosticKind::CheckingDuplicateModuleContributionDirective);

            assert_eq!(
                diagnostic.args(),
                &[DiagnosticArg::actual_syntax_kind(SyntaxKind::TestDirective)]
            );
        }

        assert_eq!(second.related_locations().len(), 1);
        assert_eq!(third.related_locations().len(), 2);

        bray_testing::assert_goal_state_diagnostic_kind(
            graph.diagnostics(),
            DiagnosticKind::CheckingDuplicateModuleContributionDirective,
        );
    }

    #[test]
    fn invalid_target_gates_disable_their_contributions_with_diagnostics() {
        let compilation = compilation(&["@target(missing.value)\nmodule app;\n"], ProductKind::Library);

        let graph = source_graph(&compilation);

        assert!(graph.declarations().module_parts().is_empty());
        assert!(graph.diagnostics().has_errors());
    }

    #[test]
    fn source_graph_selection_does_not_bind_unrelated_directive_arguments() {
        let compilation = compilation(&["@link(missing.value)\nmodule app;\n"], ProductKind::Library);

        let graph = source_graph(&compilation);

        assert!(graph.diagnostics().is_empty(), "{:?}", graph.diagnostics());
        assert_eq!(graph.declarations().module_parts().len(), 1);
    }

    const TRUSTED_LAMBDA: &str = "func main() { let check = trusted lambda() {}; _ = check; }";

    #[test]
    fn a_trusted_lambda_counts_as_a_trusted_declaration() {
        assert_eq!(
            trusted_module_errors(&[&format!("module app; {TRUSTED_LAMBDA}")], ProductKind::Library),
            [(
                DiagnosticKind::DeclarationTrustedOutsideTrustedModule,
                "trusted lambda() {}".to_owned()
            )]
        );

        assert_eq!(
            trusted_module_errors(&[&format!("trusted module app; {TRUSTED_LAMBDA}")], ProductKind::Library),
            []
        );

        // A default value is part of the surface and not of a body.
        assert_eq!(
            trusted_module_errors(
                &["module app; func run(entry: func() -> u32 = trusted lambda() -> u32 { return 1; }) {}"],
                ProductKind::Library
            )
            .len(),
            1
        );

        // Each lambda belongs to the module around it.
        assert_eq!(
            trusted_module_errors(
                &[&format!(
                    "trusted module app {{ func main() {{}} }} trusted module raw {{ {TRUSTED_LAMBDA} }}"
                )],
                ProductKind::Library
            ),
            [(
                DiagnosticKind::DeclarationTrustedModuleWithoutTrusted,
                "trusted module app { func main() {} }".to_owned()
            )]
        );
    }

    #[test]
    fn a_part_that_the_product_leaves_out_can_hold_the_trusted_code() {
        for trusted in ["trusted func check() {}", TRUSTED_LAMBDA] {
            let sources = [
                "trusted module app; func ordinary() {}",
                &format!("@test trusted module app; {trusted}"),
            ];

            for product in [ProductKind::Library, ProductKind::Test] {
                assert_eq!(trusted_module_errors(&sources, product), [], "{trusted}");
            }
        }
    }

    #[test]
    fn a_syntax_error_can_hide_trusted_code() {
        for source in [
            "trusted module app; trusted func hello( {}",
            "trusted module app; trusted hello() {}",
            "trusted module app { trusted func }",
            "trusted module app; func hello() { let check = trusted lambda( {}; }",
        ] {
            assert_eq!(trusted_module_errors(&[source], ProductKind::Library), [], "{source}");
        }

        // The broken header gives the second source another module name.
        assert_eq!(
            trusted_module_errors(
                &[
                    "trusted module app; func main() {}",
                    "trusted modul app; trusted func hello() {}"
                ],
                ProductKind::Library
            ),
            []
        );
    }

    #[test]
    fn an_edit_in_a_body_can_add_the_trusted_lambda_and_keeps_the_source_graph() {
        let source = |version, body: &str| {
            SourceInput::virtual_text(
                SourceIdentity::new(1),
                "app",
                SourceVersion::new(version),
                format!("trusted module app; func main() {{ {body} }}"),
            )
        };

        let previous = compilation(&[], ProductKind::Library).updated_sources(vec![source(0, "")]);

        assert_eq!(errors_of(&previous).len(), 1);

        let updated = previous.updated_sources(vec![source(1, "_ = trusted lambda() {};")]);

        assert_eq!(errors_of(&updated), []);

        assert!(
            previous
                .state
                .product_source_graph
                .shares_storage_with(&updated.state.product_source_graph)
        );
    }

    fn trusted_module_errors(sources: &[&str], product_kind: ProductKind) -> Vec<(DiagnosticKind, String)> {
        errors_of(&compilation(sources, product_kind))
    }

    fn errors_of(compilation: &crate::Compilation) -> Vec<(DiagnosticKind, String)> {
        compilation
            .trusted_module_diagnostics()
            .unwrap_or_else(|error| panic!("the sources must have a source graph: {error:?}"))
            .iter()
            .map(|diagnostic| {
                let span = diagnostic.primary_span().expect("the error has a place");

                let source = compilation.source(span.source_id()).expect("the error lies in a source");

                let text = source
                    .text_slice(span.resolve(source).range())
                    .expect("the error lies in the text");

                (diagnostic.kind(), text.to_owned())
            })
            .collect()
    }

    fn compilation(sources: &[&str], product_kind: ProductKind) -> crate::Compilation {
        compilation_with_sources_product_and_worker_budget(sources, product_kind, WorkerBudget::serial())
    }

    fn has_declaration(graph: &ProductSourceGraph, name: &str) -> bool {
        graph
            .declarations()
            .declarations()
            .iter()
            .any(|declaration| declaration_name(declaration.name()) == Some(name))
    }

    fn has_discovered_declaration(compilation: &crate::Compilation, name: &str) -> bool {
        compilation
            .declaration_table()
            .declarations()
            .iter()
            .any(|declaration| declaration_name(declaration.name()) == Some(name))
    }

    fn declaration_name(name: Option<&DeclarationName>) -> Option<&str> {
        name.and_then(DeclarationName::as_identifier)
    }

    fn source_graph(compilation: &crate::Compilation) -> &ProductSourceGraph {
        compilation
            .product_source_graph()
            .unwrap_or_else(|error| panic!("test source graph must build: {error:?}"))
    }

    fn source_function_count(graph: &bray_symbols::SymbolGraph) -> usize {
        graph
            .functions()
            .iter()
            .filter(|function| function.origin() == SymbolOrigin::Source)
            .count()
    }
}
