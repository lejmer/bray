use bray_bound_tree::{BoundSourceAnchor, BoundUnitKey};
use bray_declarations::{DeclarationId, discover_source_unit_declarations};
use bray_parser::parse_source_unit;
use bray_source::{SourceId, SourceIdentity, SourceOrigin, SourceSnapshot, SourceVersion};
use bray_symbols::{ModulePathKey, PackageIdentity, SymbolKey, SymbolKind, SymbolOrigin, SymbolRootKey};

use super::{lowered_mir, source_function_body_key, source_symbol_body_key, valid_key};
use crate::Compilation;

/// Returns the symbol graph of a compilation whose symbols build.
pub(crate) fn symbol_graph(compilation: &Compilation) -> &bray_symbols::SymbolGraph {
    compilation
        .symbol_graph()
        .unwrap_or_else(|error| panic!("test symbol graph must build: {error:?}"))
}

/// Lowers a source function without errors and returns the type of its first parameter.
pub(crate) fn source_function_parameter_type(compilation: &Compilation, name: &str) -> bray_symbols::TypeId {
    let lowered = compilation
        .lowered_unit(source_function_body_key(compilation, name))
        .unwrap_or_else(|error| panic!("fixture `{name}` must lower: {error:?}"));

    assert!(!lowered.diagnostics().has_errors(), "{name}: {lowered:#?}");

    lowered_mir(&lowered)
        .storages()
        .iter()
        .find(|storage| matches!(storage.kind(), bray_ir::MirStorageKind::Parameter(0)))
        .unwrap_or_else(|| panic!("fixture `{name}` must retain its first parameter"))
        .ty()
}

pub(crate) fn source_module_function_body_key(compilation: &Compilation, module: &[&str], name: &str) -> BoundUnitKey {
    let symbols = compilation.symbol_graph().expect("source function declarations are available");

    let function = symbols
        .functions()
        .iter()
        .find(|function| {
            let symbol = function.id().into();

            function.origin() == SymbolOrigin::Source
                && symbols.member_name(symbol).is_some_and(|member| member.as_str() == name)
                && symbols
                    .containing_module(symbol)
                    .is_some_and(|owner| owner.path().segments().eq(module.iter().copied()))
        })
        .unwrap_or_else(|| panic!("source module {module:?} has no function {name}"));

    source_symbol_body_key(compilation, symbols, function.id().into())
}

pub(crate) fn source_named_trait_callable_fulfillment_body_key(
    compilation: &Compilation,
    implementation_name: &str,
    member_name: &str,
) -> BoundUnitKey {
    let symbols = compilation
        .symbol_graph()
        .unwrap_or_else(|error| panic!("symbol graph must be available: {error:?}"));

    let implementation = symbols
        .named_trait_implementations()
        .iter()
        .find(|implementation| {
            implementation.origin() == SymbolOrigin::Source
                && symbols
                    .member_name(implementation.id().into())
                    .is_some_and(|name| name.as_str() == implementation_name)
        })
        .unwrap_or_else(|| panic!("source named trait implementation {implementation_name} must exist"));

    let member = symbols
        .trait_callable_fulfillments()
        .iter()
        .find(|member| {
            member.origin() == SymbolOrigin::Source
                && symbols.containing_symbol(member.id().into()) == Some(implementation.id().into())
                && symbols
                    .member_name(member.id().into())
                    .is_some_and(|name| name.as_str() == member_name)
        })
        .unwrap_or_else(|| panic!("source trait callable fulfillment {implementation_name}.{member_name} must exist"));

    source_symbol_body_key(compilation, symbols, member.id().into())
}

pub(crate) fn callable_body_key(declaration: u32) -> BoundUnitKey {
    valid_key(BoundUnitKey::callable_body(
        symbol_key(SymbolKind::Function, declaration),
        source_anchor(),
    ))
}

fn source_anchor() -> BoundSourceAnchor {
    let snapshot = match SourceSnapshot::new(
        SourceId::new(0),
        SourceIdentity::new(0),
        SourceOrigin::virtual_source("compilation-test"),
        SourceVersion::new(1),
        "module example;",
    ) {
        Ok(snapshot) => snapshot,
        Err(error) => panic!("test source must be representable: {error:?}"),
    };

    let syntax = parse_source_unit(&snapshot);
    let declarations = discover_source_unit_declarations(syntax.source_unit());

    let [module] = declarations.chunk().module_parts() else {
        panic!("test source must produce one module part");
    };

    BoundSourceAnchor::new(module.syntax_anchor(), SourceVersion::new(1))
}

fn symbol_key(kind: SymbolKind, declaration: u32) -> SymbolKey {
    let Some(package) = PackageIdentity::try_new("example.package") else {
        panic!("test package identity must be valid");
    };

    let Ok(path) = ModulePathKey::try_new(["example"]) else {
        panic!("test module path must be valid");
    };

    let owner = SymbolKey::module(SymbolRootKey::Package(package), path);

    let Some(key) = SymbolKey::source_declaration(owner, kind, DeclarationId::new(declaration)) else {
        panic!("test declaration kind must be source-declared");
    };

    key
}

pub(crate) fn assert_boolean_constants(compilation: &Compilation, expected: &[(&str, bool)]) {
    let graph = compilation.symbol_graph().expect("constant symbols must publish");

    let values = compilation.semantic_value_store().expect("constant values must publish");

    for (name, expected) in expected {
        let constant = graph
            .constants()
            .iter()
            .find(|constant| {
                graph
                    .member_name(constant.id().into())
                    .is_some_and(|member| member.as_str() == *name)
            })
            .expect("expected source constant must exist");

        let definition = bray_symbols::AnyConstantDefinitionId::Constant(constant.id());

        let owner =
            bray_symbols::GenericOwnerId::try_new(definition.into_any()).expect("constant retains its generic owner");

        let substitution =
            bray_symbols::GenericSubstitutionData::try_new(owner, [], []).expect("constant has no generic arguments");

        let substitution = values
            .intern_generic_substitution(substitution)
            .expect("non-generic constant has an empty substitution");

        let result = compilation
            .constant_instance(bray_symbols::ConstantInstanceKey::new(definition, substitution, None))
            .expect("constant instance must evaluate");

        assert!(result.diagnostics().is_empty(), "{name}: {:#?}", result.diagnostics());

        assert_eq!(
            values.constant_value_data(result.value().value()).kind(),
            &bray_symbols::ConstantValueKind::Boolean(*expected),
            "{name}"
        );
    }
}

pub(crate) fn diagnostic_source_fragments(
    compilation: &Compilation,
    diagnostics: &bray_diagnostics::DiagnosticBag,
) -> Vec<(bray_source::SourceSpan, String)> {
    diagnostics
        .iter()
        .flat_map(|diagnostic| {
            diagnostic
                .primary_span()
                .into_iter()
                .chain(diagnostic.labels().iter().map(|label| label.span()))
        })
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .map(|span| {
            let source = compilation.source(span.source_id()).expect("test diagnostic source must exist");

            let text = source
                .text_slice(span.range())
                .expect("test diagnostic span must belong to its source");

            (span, text.to_owned())
        })
        .collect()
}

/// Returns the diagnostics that checking reports inside the declaration that owns a unit, such as the errors for the
/// execution promises and postconditions that its body doesn't keep.
pub(crate) fn declaration_diagnostics(
    compilation: &Compilation,
    key: &BoundUnitKey,
) -> bray_diagnostics::DiagnosticBag {
    let symbols = symbol_graph(compilation);

    let anchor = symbols
        .symbol_for_key(key.declared_owner())
        .and_then(|symbol| symbols.declaration_syntax_anchor(symbol))
        .expect("test unit must have a declaration in source");

    let mut found = bray_diagnostics::DiagnosticBag::new();

    for diagnostic in compilation.check_diagnostics().iter() {
        if diagnostic.primary_span().is_some_and(|span| {
            span.source_id() == anchor.source_id() && anchor.full_range().contains_range(span.range())
        }) {
            found.add(diagnostic.clone());
        }
    }

    found
}

/// Returns the operations a body can reach once it runs. An async body first checks for cancellation, which ends its
/// captures as they were when it was called.
pub(crate) fn executing_operations(mir: &bray_ir::MirUnit) -> Vec<&bray_ir::MirOperationKind> {
    let block = |id| mir.block(id).expect("fixture MIR block must exist");

    let mut pending = vec![match block(mir.entry()).terminator().kind() {
        bray_ir::MirTerminatorKind::Branch { else_edge, .. } if *mir.kind() != bray_ir::MirUnitKind::Synchronous => {
            else_edge.target()
        }
        _ => mir.entry(),
    }];

    let mut visited = std::collections::BTreeSet::new();

    while let Some(id) = pending.pop() {
        if visited.insert(id) {
            block(id).terminator().kind().for_each_successor(|target| pending.push(target));
        }
    }

    visited
        .into_iter()
        .flat_map(|id| block(id).operations())
        .map(|id| mir.operation(*id).expect("fixture MIR operation must exist").kind())
        .collect()
}

/// Returns how many cleanup operations end a reported error in `mir`. Each one keeps the caller's continuation, so its
/// lifecycle can suspend.
pub(crate) fn reported_error_ends(mir: &bray_ir::MirUnit) -> usize {
    let reported = mir
        .operations()
        .iter()
        .filter_map(|operation| match operation.kind() {
            bray_ir::MirOperationKind::Async(bray_ir::MirAsyncOperation::ReportCleanupIncident {
                incident, ..
            }) => Some(incident),
            _ => None,
        })
        .collect::<Vec<_>>();

    let mut ends = 0;

    for operation in mir.operations() {
        if let bray_ir::MirOperationKind::Cleanup { place, collection, .. } = operation.kind()
            && reported.contains(&place)
        {
            let collection = collection.as_deref().expect("a cleanup in a body borrows its collection");

            assert!(
                collection.retention().is_some(),
                "the end of a reported error keeps its continuation"
            );

            ends += 1;
        }
    }

    ends
}
