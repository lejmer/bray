//! Public-API compilation fixtures shared by the integration test targets and the library's
//! unit tests.
//!
//! The library includes this file from its test support, so it names compiler items through
//! `bray_compilation` and uses only the public compiler API.

use std::sync::Arc;

use bray_bound_tree::{
    BoundExpressionId, BoundSourceAnchor, BoundUnitKey, CheckedExpressionTypes, CheckedSemanticSelections,
    SemanticSelection, SemanticSelectionEntry,
};
use bray_compilation::{Compilation, CompilationOptions, CompilationRequest, WorkerBudget};
use bray_compiler_known::RepresentationRole;
use bray_diagnostics::{DiagnosticBag, DiagnosticKind, DiagnosticResult};
use bray_source::{SourceIdentity, SourceInput, SourceVersion};
use bray_symbols::{
    AnySymbolId, FunctionSymbolId, NamedTypeSymbolId, PackageIdentity, SymbolGraph, SymbolOrigin, TypeData,
};

/// An `await` in a synchronous callable, which is reported as an await outside an async callable.
pub(crate) const AWAIT_IN_SYNCHRONOUS_CALLABLE_SOURCE: &str = r#"
module app;

func main()
{
    await child();
}

async func child() -> i32
{
    return 1;
}
"#;

/// A single call to the null memory operation, whose availability depends on the target.
pub(crate) const NULL_POINTER_SOURCE: &str = r#"
module app;

using core.memory;

func main()
{
    let pointer = core.memory.null<i32>();
}
"#;

pub(crate) fn package_identity() -> PackageIdentity {
    match PackageIdentity::try_new("test.package") {
        Some(identity) => identity,
        None => panic!("test package identity must be valid"),
    }
}

pub(crate) fn source_input(text: &str, version: u32) -> SourceInput {
    SourceInput::virtual_text(
        SourceIdentity::new(version),
        format!("source-{version}"),
        SourceVersion::new(u64::from(version)),
        text,
    )
}

pub(crate) fn diagnostic_kinds(diagnostics: &DiagnosticBag) -> Vec<DiagnosticKind> {
    diagnostics.iter().map(|diagnostic| diagnostic.kind()).collect()
}

pub(crate) fn only_call_selection(selections: &CheckedSemanticSelections) -> &SemanticSelectionEntry {
    let mut calls = selections
        .entries()
        .iter()
        .filter(|entry| matches!(entry.selection(), SemanticSelection::Call(_)));

    let Some(call) = calls.next() else {
        panic!("semantic selections must contain one selected call: {selections:?}");
    };

    assert!(
        calls.next().is_none(),
        "semantic selections must contain only one selected call"
    );

    call
}

pub(crate) fn compilation(source: &str) -> Compilation {
    compilation_with_options(source, CompilationOptions::default())
}

pub(crate) fn compilation_with_target_operations(source: &str, raw_memory: bool, allocation: bool) -> Compilation {
    let baseline = bray_compilation::SelectedTarget::baseline();
    let profile = baseline.profile();
    let baseline_properties = profile.properties();

    let properties = bray_target::TargetProperties::new(
        baseline_properties.identity().clone(),
        baseline_properties.scalars(),
        baseline_properties.atomics(),
        baseline_properties.abis(),
        baseline_properties.c_abi(),
        baseline_properties.address_spaces(),
        baseline_properties.alignments(),
        bray_target::TargetOperationSupport::new(raw_memory, allocation, raw_memory),
    );

    let profile =
        bray_target::TargetProfile::try_new(profile.identity().clone(), profile.machine().clone(), properties)
            .unwrap_or_else(|error| panic!("test target profile must be valid: {error:?}"));

    let options = CompilationOptions::new(
        WorkerBudget::serial(),
        bray_symbols::ProductKind::Library,
        bray_compilation::SelectedTarget::new(profile, baseline.runtime_abi()),
    );

    compilation_with_options(source, options)
}

pub(crate) fn compilation_with_options(source: &str, options: CompilationOptions) -> Compilation {
    compilation_with_sources_and_options(&[source], options)
}

pub(crate) fn compilation_with_sources_and_options(sources: &[&str], options: CompilationOptions) -> Compilation {
    let request = CompilationRequest::with_options(package_identity(), source_inputs(sources), options);

    match Compilation::load(request) {
        Ok(compilation) => compilation,
        Err(error) => panic!("test compilation must load: {error:?}"),
    }
}

pub(crate) fn compilation_with_sources_and_worker_budget(sources: &[&str], worker_budget: WorkerBudget) -> Compilation {
    compilation_with_sources_product_and_worker_budget(sources, bray_symbols::ProductKind::Library, worker_budget)
}

pub(crate) fn compilation_with_sources_product_and_worker_budget(
    sources: &[&str],
    product_kind: bray_symbols::ProductKind,
    worker_budget: WorkerBudget,
) -> Compilation {
    let request = CompilationRequest::with_options(
        package_identity(),
        source_inputs(sources),
        CompilationOptions::new(worker_budget, product_kind, bray_compilation::SelectedTarget::baseline()),
    );

    match Compilation::load(request) {
        Ok(compilation) => compilation,
        Err(error) => panic!("test compilation must load: {error:?}"),
    }
}

pub(crate) fn source_inputs(sources: &[&str]) -> Vec<SourceInput> {
    sources
        .iter()
        .copied()
        .enumerate()
        .map(|(index, source)| match u32::try_from(index) {
            Ok(version) => source_input(source, version),
            Err(_) => panic!("test source index must fit in u32"),
        })
        .collect()
}

pub(crate) fn source_callable_body_key(compilation: &Compilation) -> BoundUnitKey {
    let symbols = match compilation.symbol_graph() {
        Ok(symbols) => symbols,
        Err(error) => panic!("test symbol graph must build: {error:?}"),
    };

    source_callable_body_key_from_symbols(compilation, symbols)
}

pub(crate) fn source_function_body_key(compilation: &Compilation, name: &str) -> BoundUnitKey {
    let symbols = compilation
        .symbol_graph()
        .unwrap_or_else(|error| panic!("symbol graph must be available: {error:?}"));

    let function = source_function(compilation, name);

    source_symbol_body_key(compilation, symbols, function.into())
}

pub(crate) fn source_trait_callable_fulfillment_body_key(compilation: &Compilation, name: &str) -> BoundUnitKey {
    let symbols = compilation
        .symbol_graph()
        .unwrap_or_else(|error| panic!("symbol graph must be available: {error:?}"));

    let member = symbols
        .trait_callable_fulfillments()
        .iter()
        .find(|member| {
            member.origin() == SymbolOrigin::Source
                && symbols
                    .member_name(member.id().into())
                    .is_some_and(|member_name| member_name.as_str() == name)
        })
        .unwrap_or_else(|| panic!("source trait callable fulfillment {name} must exist"));

    source_symbol_body_key(compilation, symbols, member.id().into())
}

pub(crate) fn source_trait_callable_member_body_key(compilation: &Compilation, name: &str) -> BoundUnitKey {
    let symbols = compilation
        .symbol_graph()
        .unwrap_or_else(|error| panic!("symbol graph must be available: {error:?}"));

    let member = symbols
        .trait_callable_members()
        .iter()
        .find(|member| {
            member.origin() == SymbolOrigin::Source
                && symbols
                    .member_name(member.id().into())
                    .is_some_and(|member_name| member_name.as_str() == name)
        })
        .unwrap_or_else(|| panic!("source trait callable member {name} must exist"));

    source_symbol_body_key(compilation, symbols, member.id().into())
}

pub(crate) fn source_type_callable_member_body_key(compilation: &Compilation, name: &str) -> BoundUnitKey {
    let symbols = compilation
        .symbol_graph()
        .unwrap_or_else(|error| panic!("symbol graph must be available: {error:?}"));

    let member = symbols
        .type_callable_members()
        .iter()
        .find(|member| {
            member.origin() == SymbolOrigin::Source
                && symbols
                    .member_name(member.id().into())
                    .is_some_and(|member_name| member_name.as_str() == name)
        })
        .unwrap_or_else(|| panic!("source type callable member {name} must exist"));

    source_symbol_body_key(compilation, symbols, member.id().into())
}

pub(crate) fn source_symbol_body_key(
    compilation: &Compilation,
    symbols: &SymbolGraph,
    symbol: AnySymbolId,
) -> BoundUnitKey {
    let Some(key) = symbols.symbol_key(symbol) else {
        panic!("source callable must retain its symbol key");
    };

    let Some(anchor) = symbols.declaration_syntax_anchor(symbol) else {
        panic!("source callable must retain its syntax anchor");
    };

    let Some(source) = compilation.source(anchor.source_id()) else {
        panic!("callable source must be loaded");
    };

    valid_key(BoundUnitKey::callable_body(
        key.clone(),
        BoundSourceAnchor::new(anchor, source.version()),
    ))
}

pub(crate) fn source_function(compilation: &Compilation, name: &str) -> FunctionSymbolId {
    let symbols = compilation
        .symbol_graph()
        .unwrap_or_else(|error| panic!("symbol graph must be available: {error:?}"));

    symbols
        .functions()
        .iter()
        .find(|function| {
            function.origin() == SymbolOrigin::Source
                && symbols
                    .member_name(function.id().into())
                    .is_some_and(|member_name| member_name.as_str() == name)
        })
        .map(bray_symbols::FunctionSymbol::id)
        .unwrap_or_else(|| panic!("source function {name} must exist"))
}

pub(crate) fn source_callable_body_key_from_symbols(compilation: &Compilation, symbols: &SymbolGraph) -> BoundUnitKey {
    let Some(function) = symbols
        .functions()
        .iter()
        .find(|function| function.origin() == SymbolOrigin::Source)
    else {
        panic!("test compilation must contain a source function");
    };

    let Some(anchor) = function.syntax_anchor() else {
        panic!("source function must retain its syntax anchor");
    };

    let Some(source) = compilation.source(anchor.source_id()) else {
        panic!("function source must be loaded");
    };

    // Stable symbol keys share their immutable identity storage.
    valid_key(BoundUnitKey::callable_body(
        function.key().clone(),
        BoundSourceAnchor::new(anchor, source.version()),
    ))
}

pub(crate) fn valid_key(key: Option<BoundUnitKey>) -> BoundUnitKey {
    match key {
        Some(key) => key,
        None => panic!("test owner must support the requested unit category"),
    }
}

pub(crate) fn diagnostic_at_call(
    diagnostic: &bray_diagnostics::Diagnostic,
    source: bray_source::SourceId,
    caller: &str,
    call: &str,
) -> bool {
    let start = caller.rfind(call).expect("fixture contains the checked call");
    let end = start + caller[start..].find(';').expect("checked call ends in a semicolon");

    diagnostic.primary_span().is_some_and(|span| {
        span.source_id() == source && (span.start().bytes() as usize) < end && (span.end().bytes() as usize) > start
    })
}

pub(crate) fn source_constant_value(compilation: &Compilation, name: &str) -> Arc<bray_symbols::ConstantValueData> {
    let graph = compilation.symbol_graph().expect("test symbol graph must publish");

    let constant = graph
        .constants()
        .iter()
        .find(|constant| {
            constant.origin() == bray_symbols::SymbolOrigin::Source
                && graph
                    .member_name(constant.id().into())
                    .is_some_and(|member| member.as_str() == name)
        })
        .unwrap_or_else(|| panic!("source constant {name} must exist"));

    let definition = bray_symbols::AnyConstantDefinitionId::Constant(constant.id());

    let values = compilation.semantic_value_store().expect("test semantic values must publish");

    let owner = bray_symbols::GenericOwnerId::try_new(definition.into_any())
        .expect("constant definition owns its generic environment");

    let substitution = bray_symbols::GenericSubstitutionData::try_new(owner, [], [])
        .expect("closed source constant has no generic arguments");

    let substitution = values
        .intern_generic_substitution(substitution)
        .expect("closed source constant has its empty substitution");

    let result = compilation
        .constant_instance(bray_symbols::ConstantInstanceKey::new(definition, substitution, None))
        .expect("closed source constant must evaluate");

    assert!(result.diagnostics().is_empty(), "{:#?}", result.diagnostics());

    values.shared_constant_value_data(result.value().value())
}

/// Returns the lowering result of a named source function body.
pub(crate) fn source_function_lowering(
    compilation: &Compilation,
    name: &str,
) -> Arc<DiagnosticResult<Option<bray_lowering::LoweredUnit>>> {
    compilation
        .lowered_unit(source_function_body_key(compilation, name))
        .unwrap_or_else(|error| panic!("fixture `{name}` must lower: {error:?}"))
}

/// Returns the diagnostics of checking a named source function body.
pub(crate) fn source_function_diagnostics(compilation: &Compilation, name: &str) -> DiagnosticBag {
    compilation
        .lowered_unit(source_function_body_key(compilation, name))
        .unwrap_or_else(|error| panic!("fixture `{name}` must reach lowering: {error:?}"))
        .diagnostics()
        .clone()
}

/// Returns the MIR of a lowering result that published its unit.
pub(crate) fn lowered_mir(lowered: &DiagnosticResult<Option<bray_lowering::LoweredUnit>>) -> &bray_ir::MirUnit {
    lowered
        .value()
        .as_ref()
        .expect("fixture lowering must publish its unit")
        .mir()
        .expect("fixture unit must retain its MIR")
}

pub(crate) fn pattern_compilation(body: &str) -> Compilation {
    compilation(&format!("module app;\nfunc main()\n{{\n{body}}}\n",))
}

pub(crate) fn assert_expression_representation(
    compilation: &Compilation,
    types: &CheckedExpressionTypes,
    expression: BoundExpressionId,
    expected: RepresentationRole,
) {
    let Some(result) = types.expression(expression) else {
        panic!("selected expression must have a final type");
    };

    assert_type_representation(compilation, result.ty(), expected);
}

pub(crate) fn assert_type_representation(
    compilation: &Compilation,
    ty: bray_symbols::TypeId,
    expected: RepresentationRole,
) {
    assert_eq!(type_representation(compilation, ty), Some(expected));
}

pub(crate) fn type_representation(compilation: &Compilation, ty: bray_symbols::TypeId) -> Option<RepresentationRole> {
    let values = match compilation.semantic_value_store() {
        Ok(values) => values,
        Err(error) => panic!("semantic values must be available: {error:?}"),
    };

    let data = values.type_data(ty);

    let TypeData::Named { definition, .. } = data else {
        return None;
    };

    match definition {
        NamedTypeSymbolId::Struct(definition) => compilation
            .available_compiler_known_symbols()
            .symbol_representation(*definition),
        NamedTypeSymbolId::Union(definition) => compilation
            .available_compiler_known_symbols()
            .symbol_representation(*definition),
    }
}

/// Trusted functions that state who ends a value kept in storage without cleanup. A fixture appends them to a trusted
/// module that uses `core.memory`.
#[allow(dead_code, reason = "each including test target uses its own subset of the shared fixtures")]
pub(crate) const CLEANUP_TAKEOVER_SOURCE: &str = r"
trusted const func take_over<T>(pos value: &T)
    ensures(trusted core.memory.cleanup_taken_over<T>(value = value))
    executes(pure, total) {}

trusted const func kept<T>(pos value: T) -> Uninit<T>
    ensures(trusted core.memory.uninit_initialized<T>(storage = &result))
    executes(pure, total)
{
    trusted take_over<T>(&value);

    return core.memory.uninit_from<T>(value);
}
";
