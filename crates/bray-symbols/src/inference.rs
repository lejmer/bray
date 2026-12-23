use std::collections::{BTreeMap, BTreeSet};

use bray_declarations::{ContainerId, DeclarationId, DeclarationKind, DeclarationTable, SyntaxAnchor};
use bray_source::SourceId;
use bray_syntax::{
    AccessExpressionSyntax, ExpressionSyntax, GenericArgumentListSyntax, GenericArgumentSyntax,
    InherentImplementationDeclarationSyntax, NamedTraitImplementationDeclarationSyntax, PathSyntax, SourceSyntaxNode,
    SyntaxCast, SyntaxTree, SyntaxWalkControl, SyntaxWalkEvent, TypeExpressionSyntax,
    UnnamedTraitImplementationDeclarationSyntax, walk_syntax_node,
};

use crate::allocator::SymbolIdAllocator;
use crate::build::OwnerIdentity;
use crate::graph::SymbolGraphBuilder;
use crate::record::DeclarationSymbolIdentity;
use crate::{
    AnySymbolId, GenericConstParameterSymbolId, GenericParameterSymbolId, GenericTypeParameterSymbolId,
    MemberLookupResult, MemberValidity, SymbolGraphBuildError, SymbolName, SymbolOrdinal, SynthesizedSymbolKey,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ParameterKind {
    Type,
    Const,
}

struct InferredParameter {
    name: SymbolName,
    kind: ParameterKind,
    sources: Vec<SyntaxAnchor>,
}

pub(crate) fn push_inferred_implementation_parameters<'syntax>(
    graph: &mut SymbolGraphBuilder,
    declarations: &DeclarationTable,
    syntax: &impl Fn(SourceId) -> &'syntax SyntaxTree,
    module_owners: &BTreeMap<ContainerId, OwnerIdentity>,
    source_identities: &BTreeMap<DeclarationId, OwnerIdentity>,
    allocator: &mut SymbolIdAllocator,
) -> Result<(), SymbolGraphBuildError> {
    for declaration in declarations.declarations() {
        if !is_implementation(declaration.kind()) {
            continue;
        }

        let owner = source_identities
            .get(&declaration.id())
            .ok_or(SymbolGraphBuildError::MissingSourceSymbol { declaration: declaration.id() })?;

        let module =
            module_owners
                .get(&declaration.owning_container())
                .ok_or(SymbolGraphBuildError::MissingModuleOwner {
                    declaration: declaration.id(),
                    container: declaration.owning_container(),
                })?;

        let lookup = HeaderLookup::new(graph, module.id);
        let parameters = infer_parameters(declaration, syntax(declaration.syntax_anchor().source_id()), &lookup);

        for (ordinal, parameter) in parameters.into_iter().enumerate() {
            let ordinal = SymbolOrdinal::new(
                u32::try_from(ordinal).map_err(|_| SymbolGraphBuildError::SymbolCapacityExceeded { index: ordinal })?,
            );

            let raw_id = allocator.next()?;

            // Synthesized keys share the implementation's immutable key storage.
            let (id, synthesized_key) = match parameter.kind {
                ParameterKind::Type => (
                    GenericParameterSymbolId::from(GenericTypeParameterSymbolId::from_symbol_id(raw_id)),
                    SynthesizedSymbolKey::inferred_implementation_type_parameter(owner.key.clone(), ordinal),
                ),
                ParameterKind::Const => (
                    GenericParameterSymbolId::from(GenericConstParameterSymbolId::from_symbol_id(raw_id)),
                    SynthesizedSymbolKey::inferred_implementation_const_parameter(owner.key.clone(), ordinal),
                ),
            };

            let identity = DeclarationSymbolIdentity::inferred_implementation_parameter(
                crate::SymbolKey::synthesized(synthesized_key),
                owner.id,
                parameter.name,
                parameter.sources,
            );

            if let Err(symbol_kind) = graph.push_inferred_parameter(id, identity) {
                return Err(SymbolGraphBuildError::InvalidSourceSymbolKind {
                    declaration: declaration.id(),
                    declaration_kind: declaration.kind(),
                    symbol_kind,
                });
            }
        }
    }

    Ok(())
}

fn is_implementation(kind: DeclarationKind) -> bool {
    matches!(
        kind,
        DeclarationKind::InherentImplementation
            | DeclarationKind::UnnamedTraitImplementation
            | DeclarationKind::NamedTraitImplementation
    )
}

fn infer_parameters(
    declaration: &bray_declarations::DeclarationRecord,
    syntax: &SyntaxTree,
    lookup: &HeaderLookup<'_>,
) -> Vec<InferredParameter> {
    let mut collector = ParameterCollector::new(lookup);
    let anchor = declaration.syntax_anchor();

    match declaration.kind() {
        DeclarationKind::InherentImplementation => {
            if let Some(declaration) = anchor.find_descendant::<InherentImplementationDeclarationSyntax>(|_| syntax) {
                collector.collect_type_expression(declaration.implementation_subject().type_expression());
            }
        }
        DeclarationKind::UnnamedTraitImplementation => {
            if let Some(declaration) = anchor.find_descendant::<UnnamedTraitImplementationDeclarationSyntax>(|_| syntax)
            {
                collector.collect_type_expression(declaration.implementation_subject().type_expression());
                collector.collect_trait_application(&declaration.trait_application());
            }
        }
        DeclarationKind::NamedTraitImplementation => {
            if let Some(declaration) = anchor.find_descendant::<NamedTraitImplementationDeclarationSyntax>(|_| syntax) {
                collector.collect_type_expression(declaration.implementation_subject().type_expression());
                collector.collect_trait_application(&declaration.trait_application());
            }
        }
        _ => {}
    }

    collector.finish()
}

struct HeaderLookup<'graph> {
    graph: &'graph SymbolGraphBuilder,
    source_names: BTreeMap<&'graph str, HeaderNameResolution>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum HeaderNameResolution {
    NotFound,
    Unique(AnySymbolId),
    Occupied,
}

impl<'graph> HeaderLookup<'graph> {
    fn new(graph: &'graph SymbolGraphBuilder, module: AnySymbolId) -> Self {
        let mut source_names = BTreeMap::new();

        for entry in graph.source_member_entries(module) {
            let resolution = if entry.validity() == MemberValidity::Valid {
                HeaderNameResolution::Unique(entry.id())
            } else {
                HeaderNameResolution::Occupied
            };

            source_names
                .entry(entry.name().as_str())
                .and_modify(|current| {
                    *current = combine_name_resolutions(*current, resolution);
                })
                .or_insert(resolution);
        }

        Self { graph, source_names }
    }

    fn resolve_name(&self, name: &str) -> HeaderNameResolution {
        let source = self.source_names.get(name).copied().unwrap_or(HeaderNameResolution::NotFound);

        let compiler_known = self.graph.compiler_known_provider();
        let ambient = compiler_known.environment().id().into();

        let compiler_known = match compiler_known.lookup_member_with_access(ambient, name, |_, _| true) {
            MemberLookupResult::Found(candidate) => HeaderNameResolution::Unique(candidate),
            MemberLookupResult::NotFound => HeaderNameResolution::NotFound,
            MemberLookupResult::UndeclaredDependency => {
                panic!("identity-only header lookup cannot produce a source dependency failure")
            }
            MemberLookupResult::WrongKind(_)
            | MemberLookupResult::Ambiguous(_)
            | MemberLookupResult::Inaccessible(_)
            | MemberLookupResult::Malformed(_) => HeaderNameResolution::Occupied,
        };

        combine_name_resolutions(source, compiler_known)
    }

    fn generic_parameter_kinds(&self, owner: AnySymbolId) -> Vec<ParameterKind> {
        let source_children = self.graph.relationship_children(owner);

        let children = if source_children.is_empty() {
            self.graph.compiler_known_provider().completion_children(owner)
        } else {
            source_children
        };

        children
            .iter()
            .filter_map(|child| match child {
                AnySymbolId::GenericTypeParameter(_) => Some(ParameterKind::Type),
                AnySymbolId::GenericConstParameter(_) => Some(ParameterKind::Const),
                _ => None,
            })
            .collect()
    }
}

fn combine_name_resolutions(first: HeaderNameResolution, second: HeaderNameResolution) -> HeaderNameResolution {
    match (first, second) {
        (HeaderNameResolution::NotFound, result) | (result, HeaderNameResolution::NotFound) => result,
        (HeaderNameResolution::Unique(_), HeaderNameResolution::Unique(_))
        | (HeaderNameResolution::Unique(_), HeaderNameResolution::Occupied)
        | (HeaderNameResolution::Occupied, HeaderNameResolution::Unique(_))
        | (HeaderNameResolution::Occupied, HeaderNameResolution::Occupied) => HeaderNameResolution::Occupied,
    }
}

struct ParameterCollector<'lookup> {
    lookup: &'lookup HeaderLookup<'lookup>,
    indexes: BTreeMap<SymbolName, usize>,
    parameters: Vec<InferredParameter>,
}

impl<'lookup> ParameterCollector<'lookup> {
    fn new(lookup: &'lookup HeaderLookup<'lookup>) -> Self {
        Self {
            lookup,
            indexes: BTreeMap::new(),
            parameters: Vec::new(),
        }
    }

    fn collect_trait_application(&mut self, application: &bray_syntax::TraitApplicationSyntax) {
        let target = self.resolve_path(&application.path());

        for arguments in application.generic_argument_lists() {
            self.collect_arguments(arguments, target);
        }
    }

    fn collect_type_expression(&mut self, expression: TypeExpressionSyntax) {
        let mut nested = expression.type_expressions().peekable();

        if expression.generic_argument_lists().next().is_some() {
            // A generic operation such as `Buffer<M>`: the head path names the declaration, whose parameter kinds
            // decide how each argument is read.
            let head = expression
                .path()
                .or_else(|| nested.next_if(|head| head.path().is_some())?.path());

            let target = head.and_then(|path| self.resolve_path(&path));

            for arguments in expression.generic_argument_lists() {
                self.collect_arguments(arguments, target);
            }
        } else if let Some(path) = expression.path()
            && self.resolve_path(&path).is_none()
        {
            self.collect_path(&path, ParameterKind::Type);
        }

        for nested in nested {
            self.collect_type_expression(nested);
        }

        // An array extent is a constant, as in `[T; count]`.
        for extent in expression.expressions() {
            self.collect_constant_expression(&extent);
        }

        for application in expression.trait_applications() {
            self.collect_trait_application(&application);
        }

        for arguments in expression.type_form_argument_lists() {
            self.collect_paths(&arguments, ParameterKind::Type);
        }

        for parameters in expression.parameter_lists() {
            self.collect_callable_type_paths(&parameters);
        }

        for result in expression.callable_result_clauses() {
            self.collect_callable_type_paths(&result);
        }
    }

    /// Collects the type expressions inside a callable type's parameters or result.
    fn collect_callable_type_paths(&mut self, syntax: &impl bray_syntax::SyntaxWalkRoot) {
        let mut nested = Vec::new();

        walk_syntax_node(syntax, |event| {
            if let SyntaxWalkEvent::EnterNode(node) = event
                && let Some(expression) = TypeExpressionSyntax::cast_from(node)
            {
                nested.push(expression);

                return SyntaxWalkControl::SkipChildren;
            }

            SyntaxWalkControl::Continue
        });

        for expression in nested {
            self.collect_type_expression(expression);
        }
    }

    fn collect_arguments(&mut self, arguments: GenericArgumentListSyntax, target: Option<AnySymbolId>) {
        let kinds = target
            .map(|target| self.lookup.generic_parameter_kinds(target))
            .unwrap_or_default();

        for (ordinal, argument) in arguments.generic_arguments().enumerate() {
            self.collect_argument(argument, kinds.get(ordinal).copied());
        }
    }

    fn collect_argument(&mut self, argument: GenericArgumentSyntax, kind: Option<ParameterKind>) {
        match kind {
            Some(ParameterKind::Type) => {
                for expression in argument.type_expressions() {
                    self.collect_type_expression(expression);
                }
            }
            Some(ParameterKind::Const) => self.collect_constant_argument(&argument),
            None => {
                for expression in argument.type_expressions() {
                    self.collect_type_expression(expression);
                }

                for expression in argument.expressions() {
                    self.collect_constant_expression(&expression);
                }
            }
        }
    }

    fn collect_constant_argument(&mut self, argument: &GenericArgumentSyntax) {
        for expression in argument.type_expressions() {
            match expression.path() {
                Some(path) => self.collect_path(&path, ParameterKind::Const),
                // The type in `Buffer<T>.SIZE` or `T(Sized).SIZE`.
                None => self.collect_type_expression(expression),
            }
        }

        for expression in argument.expressions() {
            self.collect_constant_expression(&expression);
        }
    }

    fn collect_constant_expression(&mut self, expression: &ExpressionSyntax) {
        let mut call_starts = BTreeSet::new();

        walk_syntax_node(expression, |event| {
            let SyntaxWalkEvent::EnterNode(node) = event else {
                return SyntaxWalkControl::Continue;
            };

            if let Some(expression) = ExpressionSyntax::cast_from(node) {
                call_starts.extend(expression.call_operations().map(|call| call.full_range().start()));

                let calls = expression.call_operations().collect::<Vec<_>>();

                // The declaration that `Buffer<T>.SIZE` or `size<T>()` names decides how each argument is read.
                let lists = expression
                    .generic_argument_lists()
                    .chain(calls.iter().flat_map(|call| call.generic_argument_lists()))
                    .collect::<Vec<_>>();

                for arguments in lists {
                    self.collect_arguments(arguments, self.applied_declaration(&expression));
                }
            }

            if GenericArgumentListSyntax::cast_from(node).is_some() {
                return SyntaxWalkControl::SkipChildren;
            }

            if let Some(path) = PathSyntax::cast_from(node) {
                self.collect_path(&path, ParameterKind::Const);

                return SyntaxWalkControl::SkipChildren;
            }

            // A name in an expression is the root of an access expression, as in `[T; count]`. A name that is called, as
            // in `[T; count()]`, is a function and never a parameter.
            if let Some(access) = AccessExpressionSyntax::cast_from(node)
                && !call_starts.contains(&access.full_range().end())
                && let Some(identifier) = access.identifier_token()
                && let Some(text) = identifier.text(access.source().text())
            {
                self.collect_name(text, SyntaxAnchor::from_node(&access), ParameterKind::Const);
            }

            SyntaxWalkControl::Continue
        });
    }

    /// Returns the declaration that an expression calls or gives generic arguments to.
    fn applied_declaration(&self, expression: &ExpressionSyntax) -> Option<AnySymbolId> {
        let applied = expression.expressions().next()?.primary_expression()?.access_expression()?;

        self.resolve_text(applied.identifier_token()?.text(applied.source().text())?)
    }

    fn collect_paths(&mut self, syntax: &impl bray_syntax::SyntaxWalkRoot, kind: ParameterKind) {
        walk_syntax_node(syntax, |event| {
            if let SyntaxWalkEvent::EnterNode(node) = event
                && let Some(path) = PathSyntax::cast_from(node)
            {
                self.collect_path(&path, kind);

                return SyntaxWalkControl::SkipChildren;
            }

            SyntaxWalkControl::Continue
        });
    }

    fn collect_path(&mut self, path: &PathSyntax, kind: ParameterKind) {
        let Some(text) = path_text(path) else {
            return;
        };

        self.collect_name(text, SyntaxAnchor::from_node(path), kind);
    }

    fn collect_name(&mut self, text: &str, source: SyntaxAnchor, kind: ParameterKind) {
        let Some(name) = SymbolName::try_new(text) else {
            return;
        };

        if let Some(index) = self.indexes.get(&name).copied() {
            self.parameters[index].sources.push(source);

            return;
        }

        if self.lookup.resolve_name(text) != HeaderNameResolution::NotFound {
            return;
        }

        // The index and record share the name's immutable text storage.
        self.indexes.insert(name.clone(), self.parameters.len());

        self.parameters.push(InferredParameter { name, kind, sources: vec![source] });
    }

    fn resolve_path(&self, path: &PathSyntax) -> Option<AnySymbolId> {
        self.resolve_text(path_text(path)?)
    }

    fn resolve_text(&self, name: &str) -> Option<AnySymbolId> {
        match self.lookup.resolve_name(name) {
            HeaderNameResolution::Unique(candidate) => Some(candidate),
            HeaderNameResolution::NotFound | HeaderNameResolution::Occupied => None,
        }
    }

    fn finish(self) -> Vec<InferredParameter> {
        self.parameters
    }
}

fn path_text(path: &PathSyntax) -> Option<&str> {
    let mut identifiers = path.identifier_tokens();
    let identifier = identifiers.next()?;

    if identifiers.next().is_some() {
        return None;
    }

    identifier.text(path.source().text())
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use crate::{PackageIdentity, SymbolGraph, SymbolKeyData, SymbolOrdinal, SymbolOrigin, SynthesizedSymbolRole};

    #[test]
    fn unresolved_implementation_names_publish_typed_parameter_identities() {
        let graph = graph(&[concat!(
            "module app;\n",
            "struct Buffer<T, const count: usize>\n",
            "{\n",
            "}\n",
            "trait Comparable<T>\n",
            "{\n",
            "}\n",
            "impl Buffer<T, count>(Comparable<T>)\n",
            "{\n",
            "}\n",
        )]);

        let implementation = source_unnamed_trait_implementation(&graph);

        let [type_parameter] = implementation.generic_type_parameters() else {
            panic!("implementation should infer one type parameter");
        };

        let [const_parameter] = implementation.generic_const_parameters() else {
            panic!("implementation should infer one constant parameter");
        };

        let Some(type_parameter) = graph.generic_type_parameter(*type_parameter) else {
            panic!("inferred type parameter ID should resolve");
        };

        let Some(const_parameter) = graph.generic_const_parameter(*const_parameter) else {
            panic!("inferred constant parameter ID should resolve");
        };

        assert_eq!(type_parameter.inferred_name().map(|name| name.as_str()), Some("T"));

        assert_eq!(const_parameter.inferred_name().map(|name| name.as_str()), Some("count"));

        assert_eq!(type_parameter.origin(), SymbolOrigin::Synthesized);
        assert_eq!(const_parameter.origin(), SymbolOrigin::Synthesized);
        assert_eq!(type_parameter.ordinal(), 0);
        assert_eq!(const_parameter.ordinal(), 1);
        assert_eq!(type_parameter.inference_sources().len(), 2);
        assert_eq!(const_parameter.inference_sources().len(), 1);

        let SymbolKeyData::Synthesized(type_key) = type_parameter.key().data() else {
            panic!("inferred type parameter should use a synthesized key");
        };

        let SymbolKeyData::Synthesized(const_key) = const_parameter.key().data() else {
            panic!("inferred constant parameter should use a synthesized key");
        };

        assert_eq!(type_key.role(), SynthesizedSymbolRole::InferredImplementationTypeParameter);

        assert_eq!(type_key.ordinal(), Some(SymbolOrdinal::new(0)));

        assert_eq!(const_key.role(), SynthesizedSymbolRole::InferredImplementationConstParameter);

        assert_eq!(const_key.ordinal(), Some(SymbolOrdinal::new(1)));
    }

    #[test]
    fn type_form_subjects_infer_parameters_in_every_part() {
        let graph = graph(&[concat!(
            "module app;\n",
            "trait Comparable<T>\n",
            "{\n",
            "}\n",
            "impl (&[First; count]?, func(value: Second) -> Third)(Comparable<First>)\n",
            "{\n",
            "}\n",
        )]);

        let implementation = source_unnamed_trait_implementation(&graph);

        let type_names = implementation
            .generic_type_parameters()
            .iter()
            .map(|parameter| {
                graph
                    .generic_type_parameter(*parameter)
                    .and_then(|parameter| parameter.inferred_name())
                    .map(|name| name.as_str().to_owned())
            })
            .collect::<Vec<_>>();

        let const_names = implementation
            .generic_const_parameters()
            .iter()
            .map(|parameter| {
                graph
                    .generic_const_parameter(*parameter)
                    .and_then(|parameter| parameter.inferred_name())
                    .map(|name| name.as_str().to_owned())
            })
            .collect::<Vec<_>>();

        assert_eq!(
            type_names,
            [
                Some("First".to_owned()),
                Some("Second".to_owned()),
                Some("Third".to_owned())
            ]
        );

        assert_eq!(const_names, [Some("count".to_owned())]);
    }

    #[test]
    fn ordinary_source_and_compiler_known_names_are_not_inferred() {
        let graph = graph(&[concat!(
            "module app;\n",
            "struct Existing\n",
            "{\n",
            "}\n",
            "const width: usize = 1;\n",
            "struct Buffer<T, const count: usize>\n",
            "{\n",
            "}\n",
            "impl Buffer<Existing, width>\n",
            "{\n",
            "}\n",
            "impl Buffer<i32, 1>\n",
            "{\n",
            "}\n",
        )]);

        let implementations = graph
            .inherent_implementations()
            .iter()
            .filter(|implementation| implementation.origin() == SymbolOrigin::Source)
            .collect::<Vec<_>>();

        assert_eq!(implementations.len(), 2);

        for implementation in implementations {
            assert!(implementation.generic_type_parameters().is_empty());
            assert!(implementation.generic_const_parameters().is_empty());
        }
    }

    #[test]
    fn with_clauses_do_not_introduce_implementation_parameters() {
        let graph = graph(&[concat!(
            "module app;\n",
            "struct Buffer<T>\n",
            "{\n",
            "}\n",
            "impl Buffer<i32> with(T: i32)\n",
            "{\n",
            "}\n",
        )]);

        let implementation = source_implementation(&graph);

        assert!(implementation.generic_type_parameters().is_empty());
        assert!(implementation.generic_const_parameters().is_empty());
    }

    #[test]
    fn repeated_and_concurrent_construction_is_deterministic() {
        let source = Arc::<str>::from(concat!(
            "module app;\n",
            "struct Buffer<T>\n",
            "{\n",
            "}\n",
            "impl Buffer<T>\n",
            "{\n",
            "}\n",
        ));

        let expected = graph(&[source.as_ref()]);
        let mut workers = Vec::new();

        for _ in 0..4 {
            let source = Arc::clone(&source);

            workers.push(std::thread::spawn(move || graph(&[source.as_ref()])));
        }

        for worker in workers {
            let actual = match worker.join() {
                Ok(graph) => graph,
                Err(_) => panic!("symbol construction worker should not panic"),
            };

            assert_eq!(actual, expected);
        }
    }

    fn graph(source_texts: &[&str]) -> SymbolGraph {
        let (declarations, syntax) = crate::test_support::declarations_and_syntax(source_texts);

        let Some(package) = PackageIdentity::try_new("test.package") else {
            panic!("test package identity should be valid");
        };

        match SymbolGraph::build_source(package, &declarations, &syntax) {
            Ok(graph) => graph,
            Err(error) => panic!("test symbol graph should build: {error:?}"),
        }
    }

    fn source_implementation(graph: &SymbolGraph) -> &crate::InherentImplementationSymbol {
        let implementations = graph
            .inherent_implementations()
            .iter()
            .filter(|implementation| implementation.origin() == SymbolOrigin::Source)
            .collect::<Vec<_>>();

        let [implementation] = implementations.as_slice() else {
            panic!("test source should declare one inherent implementation");
        };

        implementation
    }

    fn source_unnamed_trait_implementation(graph: &SymbolGraph) -> &crate::UnnamedTraitImplementationSymbol {
        let implementations = graph
            .unnamed_trait_implementations()
            .iter()
            .filter(|implementation| implementation.origin() == SymbolOrigin::Source)
            .collect::<Vec<_>>();

        let [implementation] = implementations.as_slice() else {
            panic!("test source should declare one unnamed trait implementation");
        };

        implementation
    }
}
