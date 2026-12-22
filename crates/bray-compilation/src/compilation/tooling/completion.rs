use std::collections::BTreeMap;

use bray_bound_tree::{BoundExpression, BoundReferenceTarget, BoundUnit};
use bray_declarations::SyntaxAnchor;
use bray_source::{SourceId, SourceSpan, TextSize};
use bray_symbols::{
    AnySymbolId, LocalBindingSymbolId, ModuleSymbolId, NameAccess, SymbolKind, SymbolName, SymbolOrigin, TypeId,
};
use bray_syntax::{
    SourceSyntaxNode, SyntaxKind, SyntaxWalkControl, SyntaxWalkEvent, UsingDeclarationSyntax, walk_direct_child_nodes,
    walk_syntax_node,
};

use super::lookup::declaration_for_syntax;
use crate::compilation::binder::{binding_query_error, using_path_candidates};
use crate::compilation::state::Compilation;
use crate::fact::{CancellationToken, FactQueryError, QueryPriority};

/// One ordinary name visible to completion lookup at a source position.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CompletionCandidate {
    name: String,
    kind: SymbolKind,
    symbol: Option<AnySymbolId>,
    distance: usize,
}

impl CompletionCandidate {
    /// Creates a candidate for a name that no symbol identity backs, such as a parameter name of a callable type.
    pub(super) fn new(name: impl Into<String>, kind: SymbolKind) -> Self {
        Self { name: name.into(), kind, symbol: None, distance: 0 }
    }

    /// Creates a candidate for one exact symbol, `distance` scopes out from the position.
    pub(super) fn for_symbol(name: impl Into<String>, symbol: AnySymbolId, distance: usize) -> Self {
        Self {
            name: name.into(),
            kind: symbol.kind(),
            symbol: Some(symbol),
            distance,
        }
    }

    /// Returns the symbol the name selects, when one symbol backs it.
    pub const fn symbol(&self) -> Option<AnySymbolId> {
        self.symbol
    }

    /// Returns how many enclosing declarations lie between the position and the scope that declares the name.
    ///
    /// A member of the innermost enclosing declaration has distance 0. A receiver's members and other names that do
    /// not come from an enclosing scope also have distance 0.
    pub const fn distance(&self) -> usize {
        self.distance
    }

    /// Returns the visible ordinary name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Returns the semantic category of the visible symbol.
    pub const fn kind(&self) -> SymbolKind {
        self.kind
    }
}

impl Compilation {
    /// Returns declaration-backed names visible from one source position.
    pub fn completion_candidates_at(
        &self,
        source_id: SourceId,
        position: TextSize,
        cancellation: &CancellationToken,
        priority: QueryPriority,
    ) -> Result<Vec<CompletionCandidate>, FactQueryError> {
        self.run_semantic_query(cancellation, priority, || {
            // The symbol graph knows only the declarations of the product's selected modules.
            let declarations = self.product_source_graph()?.declarations();

            let declaration = self
                .syntax_at(source_id, position, cancellation, priority)?
                .and_then(|syntax| declaration_for_syntax(declarations, syntax.syntax()));

            let graph = self.symbol_graph()?;
            let mut owners = Vec::new();

            if let Some(symbol) = declaration.and_then(|declaration| graph.symbol_for_declaration(declaration.id())) {
                let mut current = Some(symbol);

                while let Some(symbol) = current {
                    owners.push(symbol);
                    current = graph.containing_symbol(symbol);
                }
            }

            let mut candidates = BTreeMap::<String, (AnySymbolId, usize)>::new();

            for symbol in graph.symbols() {
                cancellation.check()?;

                let origin = graph.symbol_origin(symbol);

                let owner_distance = graph
                    .containing_symbol(symbol)
                    .and_then(|owner| owners.iter().position(|candidate| *candidate == owner))
                    .filter(|_| is_accessible_completion_symbol(graph, symbol, origin));

                let is_global_module = matches!(symbol, AnySymbolId::Module(_))
                    && matches!(origin, Some(SymbolOrigin::Imported | SymbolOrigin::CompilerKnown))
                    && graph.symbol_visibility(symbol).is_none_or(|visibility| visibility.is_public());

                // The compiler-known environment declares names that every module sees, such as `i32`.
                let environment = AnySymbolId::from(graph.compiler_known_environment().id());

                let is_ambient = graph.containing_symbol(symbol) == Some(environment)
                    && graph.symbol_visibility(symbol).is_none_or(|visibility| visibility.is_public());

                let outermost = (is_global_module || is_ambient).then_some(owners.len());

                let Some(distance) = owner_distance.or(outermost) else {
                    continue;
                };

                let Some(name) = graph.member_name(symbol) else {
                    continue;
                };

                // The nearest declaration of a name shadows those further out.
                let entry = candidates.entry(name.as_str().to_owned()).or_insert((symbol, distance));

                if distance < entry.1 {
                    *entry = (symbol, distance);
                }
            }

            Ok(candidates
                .into_iter()
                .map(|(name, (symbol, distance))| CompletionCandidate::for_symbol(name, symbol, distance))
                .collect())
        })
    }
}

impl Compilation {
    /// Returns the checked type of each local binding in the bound unit at a source position.
    ///
    /// A binding whose type was recovered from an error is left out.
    pub fn local_binding_types_at(
        &self,
        source_id: SourceId,
        position: TextSize,
        cancellation: &CancellationToken,
        priority: QueryPriority,
    ) -> Result<Vec<(LocalBindingSymbolId, TypeId)>, FactQueryError> {
        let Some(source) = self.syntax_at(source_id, position, cancellation, priority)? else {
            return Ok(Vec::new());
        };

        self.run_semantic_query(cancellation, priority, || {
            let Some((key, _)) = self.bound_unit_for_syntax(source.syntax(), cancellation)? else {
                return Ok(Vec::new());
            };

            let patterns = self.patterns_with_cancellation(key, cancellation)?;

            Ok(patterns
                .result()
                .value()
                .binding_types()
                .iter()
                .filter(|entry| !entry.is_recovered())
                .map(|entry| (entry.binding(), entry.ty()))
                .collect())
        })
    }
}

impl Compilation {
    /// Returns the members that can complete the name after the `.` of a member access on a value.
    ///
    /// Returns `None` when the position is not in the member name of such an access, so the names visible in the
    /// enclosing scopes apply instead. The answer comes from the receiver alone and does not visit other symbols.
    pub fn member_completion_candidates_at(
        &self,
        source_id: SourceId,
        position: TextSize,
        cancellation: &CancellationToken,
        priority: QueryPriority,
    ) -> Result<Option<Vec<CompletionCandidate>>, FactQueryError> {
        self.run_semantic_query(cancellation, priority, || {
            if let Some(path) = self.using_path_syntax_at(source_id, position) {
                return self.using_path_completion(path, cancellation).map(Some);
            }

            let Some(access) = self.member_access_syntax_at(source_id, position) else {
                return Ok(None);
            };

            let Some((key, bound)) = self.bound_unit_for_syntax(access.operation, cancellation)? else {
                return Ok(None);
            };

            let expression = bound.value().tree().expressions().find_map(|(id, expression)| {
                let anchor = expression.origin().source_anchor().syntax();

                (matches!(expression, BoundExpression::MemberAccess(_))
                    && anchor.syntax_kind() == access.operation.syntax_kind()
                    && anchor.full_range() == access.operation.full_range())
                .then_some(id)
            });

            let members: Vec<(SymbolName, AnySymbolId)> = if let Some(expression) = expression {
                let binding_context = self.binding_context_for(&key, cancellation)?;
                let semantics = self.expression_semantics_with_cancellation(key, cancellation)?;

                self.member_access_candidates(&binding_context, bound.value(), expression, semantics.result().value())?
            } else if access.module_path
                && let Some((module, name_access)) = module_path_receiver(bound.value(), &access)
            {
                let binding_context = self.binding_context_for(&key, cancellation)?;
                let span = SourceSpan::new(source_id, access.operation.range());

                bray_binder::member_name_candidates(&binding_context, module.into(), span, name_access)
                    .map_err(binding_query_error)?
                    .into_iter()
                    .collect()
            } else {
                return Ok(None);
            };

            Ok(Some(
                members
                    .into_iter()
                    .map(|(name, member)| CompletionCandidate::for_symbol(name.as_str(), member, 0))
                    .collect(),
            ))
        })
    }

    /// Lists the names that can follow the module path before the cursor in a `using` declaration.
    fn using_path_completion(
        &self,
        path: UsingPathSyntax,
        cancellation: &CancellationToken,
    ) -> Result<Vec<CompletionCandidate>, FactQueryError> {
        let declarations = self.product_source_graph()?.declarations();

        // A module that the product does not select has no symbols.
        let Some(declaration) = declaration_for_syntax(declarations, path.declaration) else {
            return Ok(Vec::new());
        };

        let part = declarations
            .module_parts()
            .iter()
            .find(|part| {
                declarations
                    .using_declarations(part.id())
                    .is_some_and(|usings| usings.contains(&declaration.id()))
            })
            .expect("a using declaration belongs to a module part");

        let Some(module) = self.symbol_graph()?.module_for_part(part.id()) else {
            return Ok(Vec::new());
        };

        let binding_context = self.binding_context(cancellation)?;

        let candidates = using_path_candidates(&binding_context, module.id(), &path.prefix, path.span, path.access)
            .map_err(binding_query_error)?;

        Ok(candidates
            .into_iter()
            .map(|(name, member)| CompletionCandidate::for_symbol(name.as_str(), member, 0))
            .collect())
    }

    /// Returns the path before the segment at a source position in a `using` declaration, when a `.`
    /// precedes that segment.
    fn using_path_syntax_at(&self, source_id: SourceId, position: TextSize) -> Option<UsingPathSyntax> {
        let syntax = self.source_unit_syntax(source_id)?;
        let mut using = None;

        walk_syntax_node(syntax.source_unit(), |event| {
            let SyntaxWalkEvent::EnterNode(node) = event else {
                return SyntaxWalkControl::Continue;
            };

            let full_range = node.full_range();

            if position < full_range.start() || full_range.end() < position {
                return SyntaxWalkControl::SkipChildren;
            }

            let Some(declaration) = node.cast::<UsingDeclarationSyntax>() else {
                return SyntaxWalkControl::Continue;
            };

            let path = declaration.path();
            let mut prefix = Vec::new();
            let mut follows_dot = false;

            for token in path.tokens().filter(|token| !token.is_missing()) {
                let range = token.range();

                // The identifier that reaches the cursor is the segment being completed.
                if position <= range.end() && token.kind() == SyntaxKind::IdentifierToken || position <= range.start() {
                    break;
                }

                match token.kind() {
                    SyntaxKind::DotToken => follows_dot = true,
                    SyntaxKind::IdentifierToken => {
                        let Some(name) = token.text(path.source().text()).and_then(SymbolName::try_new) else {
                            return SyntaxWalkControl::Stop;
                        };

                        prefix.push(name);
                        follows_dot = false;
                    }
                    _ => return SyntaxWalkControl::Stop,
                }
            }

            if follows_dot && !prefix.is_empty() {
                using = Some(UsingPathSyntax {
                    declaration: SyntaxAnchor::from_node(&node),
                    prefix,
                    span: SourceSpan::new(source_id, path.range()),
                    access: if declaration.internal_keyword().is_some() {
                        NameAccess::Internal
                    } else {
                        NameAccess::Public
                    },
                });
            }

            SyntaxWalkControl::Stop
        });

        using
    }

    /// Returns the innermost member access whose member name, after its `.`, contains a source position.
    fn member_access_syntax_at(&self, source_id: SourceId, position: TextSize) -> Option<MemberAccessSyntax> {
        let syntax = self.source_unit_syntax(source_id)?;
        let mut access = None;

        walk_syntax_node(syntax.source_unit(), |event| {
            let SyntaxWalkEvent::EnterNode(node) = event else {
                return SyntaxWalkControl::Continue;
            };

            let full_range = node.full_range();

            if position < full_range.start() || full_range.end() < position {
                return SyntaxWalkControl::SkipChildren;
            }

            // Only member accesses can precede the operation when its receiver is a module path.
            let mut module_path = node.kind() == SyntaxKind::AccessExpression;

            walk_direct_child_nodes(&node, |operation| {
                let range = operation.range();

                if operation.kind() == SyntaxKind::MemberAccessOperation
                    && range.start() < position
                    && position <= range.end()
                {
                    access = Some(MemberAccessSyntax {
                        expression: SyntaxAnchor::from_node(&node),
                        operation: SyntaxAnchor::from_node(&operation),
                        module_path,
                    });

                    return SyntaxWalkControl::Stop;
                }

                module_path &= operation.kind() == SyntaxKind::MemberAccessOperation;

                SyntaxWalkControl::Continue
            });

            SyntaxWalkControl::Continue
        });

        access
    }
}

/// The module path before a completion position in a `using` declaration.
struct UsingPathSyntax {
    declaration: SyntaxAnchor,
    prefix: Vec<SymbolName>,
    span: SourceSpan,
    /// The access the declaration's path uses, as when the declaration is bound.
    access: NameAccess,
}

/// A member access operation at a completion position, with the expression it belongs to.
struct MemberAccessSyntax {
    expression: SyntaxAnchor,
    operation: SyntaxAnchor,
    /// Whether only member accesses precede the operation in an access expression.
    module_path: bool,
}

/// Returns the module that the dotted path before `access` names, and the access its members use.
///
/// The binder binds a module path as a name for the module, anchored at the access expression or at
/// the member access that names it. The receiver is the last such name before the operation.
fn module_path_receiver(unit: &BoundUnit, access: &MemberAccessSyntax) -> Option<(ModuleSymbolId, NameAccess)> {
    let expression = access.expression.full_range();
    let operation = access.operation.full_range();

    unit.tree()
        .expressions()
        .filter_map(|(_, bound)| {
            let BoundExpression::Name(name) = bound else {
                return None;
            };

            let BoundReferenceTarget::Surface(AnySymbolId::Module(module)) = name.target() else {
                return None;
            };

            let anchor = bound.origin().source_anchor().syntax();

            let names_path = (anchor.syntax_kind() == access.expression.syntax_kind()
                && anchor.full_range() == expression)
                || (anchor.syntax_kind() == SyntaxKind::MemberAccessOperation
                    && expression.contains_range(anchor.full_range())
                    && anchor.full_range().end() <= operation.start());

            names_path.then_some((module, name.name_access()))
        })
        .last()
}

fn is_accessible_completion_symbol(
    graph: &bray_symbols::SymbolGraph,
    symbol: AnySymbolId,
    origin: Option<SymbolOrigin>,
) -> bool {
    matches!(origin, Some(SymbolOrigin::Source))
        || graph.symbol_visibility(symbol).is_none_or(|visibility| visibility.is_public())
}
