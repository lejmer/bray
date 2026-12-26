use std::sync::{Arc, OnceLock};

use bray_declarations::SyntaxAnchor;
use bray_diagnostics::{DiagnosticBag, DiagnosticSnippet};
use bray_source::{SourceId, SourceSnapshot, SourceSpan, SourceStore, SourceVersion, TextSpan};
use bray_symbols::{AvailableCompilerKnownSymbols, CompilerKnownSymbolProvider, PackageIdentity};
use bray_syntax::{PreparsedSyntaxFragment, SourceSyntaxNode, SyntaxTree};

use crate::fact::CompilationInputKey;
use crate::{CompilationOptions, CompilationProfileReport, WorkerBudget};

use super::Compilation;

fn shared_catalog() -> &'static Arc<CompilerKnownSymbolProvider> {
    // rust-style: allow(global-mutable-state, reason = "the generated catalog never changes, so all compilations share one")
    static PROVIDER: OnceLock<Arc<CompilerKnownSymbolProvider>> = OnceLock::new();

    PROVIDER.get_or_init(|| {
        let provider = CompilerKnownSymbolProvider::build()
            .unwrap_or_else(|error| panic!("compiler-known symbol provider is invalid: {error:?}"));

        Arc::new(provider)
    })
}

/// Returns a tree that resolves only the declarations of the shared catalog.
pub(super) fn shared_catalog_tree() -> &'static SyntaxTree {
    // rust-style: allow(global-mutable-state, reason = "the generated catalog never changes, so all compilations share its syntax")
    static TREE: OnceLock<SyntaxTree> = OnceLock::new();

    TREE.get_or_init(|| SyntaxTree::compilation_unit([]).with_generated(shared_catalog_syntax()))
}

/// Returns the syntax of the shared catalog's declarations, which every compilation's syntax tree resolves.
pub(super) fn shared_catalog_syntax() -> Arc<bray_syntax::GeneratedSyntax> {
    // rust-style: allow(global-mutable-state, reason = "the generated catalog never changes, so all compilations share its syntax")
    static SYNTAX: OnceLock<Arc<bray_syntax::GeneratedSyntax>> = OnceLock::new();

    Arc::clone(SYNTAX.get_or_init(|| Arc::new(CompilerKnownSymbolProvider::declaration_syntax())))
}

/// Returns the syntax of one declaration of the shared catalog.
pub(in crate::compilation) fn catalog_fragment(source_id: SourceId) -> &'static PreparsedSyntaxFragment {
    shared_catalog_tree()
        .generated_shared()
        .fragment(source_id)
        .expect("the catalog holds every generated declaration")
}

impl Compilation {
    /// Returns the source package identity selected for this compilation.
    pub fn package_identity(&self) -> &PackageIdentity {
        self.record_input(CompilationInputKey::PackageIdentity);

        &self.state.package_identity
    }

    /// Returns the authority governing this source package's identity.
    pub fn package_source_authority(&self) -> crate::PackageSourceAuthority {
        self.record_input(CompilationInputKey::PackageSourceAuthority);

        self.state.package_source_authority
    }

    /// Returns an immutable profile snapshot when profiling is enabled.
    pub fn profile_report(&self) -> Option<CompilationProfileReport> {
        self.state.fact_runtime.profile_report()
    }

    /// Returns the compilation options.
    pub fn options(&self) -> &CompilationOptions {
        &self.state.options
    }

    /// Returns the compiler-owned CPU worker budget.
    pub fn worker_budget(&self) -> WorkerBudget {
        self.state.options.worker_budget()
    }

    /// Returns the selected target.
    pub fn selected_target(&self) -> &crate::SelectedTarget {
        self.record_input(CompilationInputKey::SelectedTarget);

        self.state.options.selected_target()
    }

    /// Returns the compiler-known symbols available for the selected target.
    ///
    /// The first request prepares them, so that work which needs none can start before.
    pub fn available_compiler_known_symbols(&self) -> &AvailableCompilerKnownSymbols {
        let target = self.selected_target();

        self.state
            .available_compiler_known_symbols
            .get_or_init(|| Arc::clone(shared_catalog()).available_symbols(|rule| target.supports(rule)))
    }

    /// Returns the loaded source snapshots.
    pub fn sources(&self) -> &SourceStore {
        self.record_input(CompilationInputKey::SourceSet);

        &self.state.sources
    }

    /// Returns diagnostics produced while loading source inputs.
    pub fn source_diagnostics(&self) -> &bray_diagnostics::DiagnosticBag {
        self.record_input(CompilationInputKey::SourceDiagnostics);

        &self.state.source_diagnostics
    }

    /// Returns the loaded source snapshot for `source_id`.
    pub fn source(&self, source_id: SourceId) -> Option<&SourceSnapshot> {
        self.record_input(CompilationInputKey::Source(source_id));

        self.state.sources.get(source_id)
    }

    /// Returns the text that a reported span covers in this compilation.
    ///
    /// # Panics
    ///
    /// Panics when the compilation does not hold the source of the span.
    pub fn text_span(&self, span: SourceSpan) -> TextSpan {
        let source = self
            .syntax_source(span.source_id())
            .unwrap_or_else(|| panic!("source of {span:?} must belong to the compilation"));

        span.resolve(source)
    }

    /// Returns the text of one source anchor and the version of its source.
    pub(in crate::compilation) fn anchor_text(&self, source: SyntaxAnchor) -> (TextSpan, SourceVersion) {
        let snapshot = self
            .syntax_source(source.source_id())
            .unwrap_or_else(|| panic!("source of {source:?} must belong to the compilation"));

        (source.span().resolve(snapshot), snapshot.version())
    }

    /// Returns the source of one anchored node. Only the text of the surface or the body with that node may be read.
    pub(in crate::compilation) fn anchor_source(&self, anchor: SyntaxAnchor) -> &SourceSnapshot {
        if anchor.source_id().is_generated() {
            return catalog_fragment(anchor.source_id()).source();
        }

        let [source_unit] = self.syntax(anchor).source_units() else {
            panic!("the syntax of {anchor:?} has one source unit");
        };

        source_unit.source()
    }

    /// Returns the source text of one anchored node.
    pub(in crate::compilation) fn anchor_slice(&self, anchor: SyntaxAnchor) -> &str {
        let source = self.anchor_source(anchor);

        source
            .text_slice(anchor.text_range(source))
            .expect("an anchor covers text of its source")
    }

    /// Returns the source text of one anchored node for a message.
    pub(in crate::compilation) fn anchor_snippet(&self, anchor: SyntaxAnchor) -> DiagnosticSnippet {
        let source = self.anchor_source(anchor);

        DiagnosticSnippet::from_source(source, anchor.text_range(source))
    }

    /// Returns the syntax errors of the source around one anchored node. Only the ones in the surface or the body with
    /// that node may be read. An update never keeps a surface or a body with an error, so none of them can be outdated.
    pub(in crate::compilation) fn anchor_syntax_diagnostics(&self, anchor: SyntaxAnchor) -> Option<&DiagnosticBag> {
        // The syntax is the recorded dependency.
        self.syntax(anchor);

        anchor
            .source_id()
            .to_index()
            .and_then(|index| self.state.source_unit_syntax.get(index)?.get())
            .map(|source| source.result().diagnostics())
    }

    /// Returns the source snapshot with `source_id`, also for generated syntax. The syntax of a built-in declaration
    /// comes from the catalog, which the syntax tree resolves, not from a loaded source.
    pub(in crate::compilation) fn syntax_source(&self, source_id: SourceId) -> Option<&SourceSnapshot> {
        if source_id.is_generated() {
            return Some(catalog_fragment(source_id).source());
        }

        self.source(source_id)
    }

    /// Returns the loaded source text for `source_id`.
    pub fn source_text(&self, source_id: SourceId) -> Option<&str> {
        self.record_input(CompilationInputKey::Source(source_id));

        self.state.sources.text(source_id)
    }

    /// Returns the number of loaded source snapshots.
    pub fn source_count(&self) -> usize {
        self.record_input(CompilationInputKey::SourceSet);

        self.state.sources.len()
    }

    /// Returns whether this compilation has no source snapshots.
    pub fn is_empty(&self) -> bool {
        self.record_input(CompilationInputKey::SourceSet);

        self.state.sources.is_empty()
    }

    pub(in crate::compilation) fn compiler_known_provider(&self) -> &Arc<CompilerKnownSymbolProvider> {
        shared_catalog()
    }
}
