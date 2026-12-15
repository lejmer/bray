use bray_binder::BindingQueryContext;
use bray_bound_tree::{BoundExpression, BoundReferenceTarget};
use bray_declarations::SyntaxAnchor;
use bray_source::{SourceId, TextRange, TextSize};
use bray_symbols::{AnySymbolId, NamedTypeSymbolId, SymbolKind, TypeData};
use bray_syntax::{
    SourceSyntaxNode, SyntaxKind, SyntaxNodeView, SyntaxWalkControl, SyntaxWalkEvent, walk_direct_child_nodes,
    walk_syntax_node,
};

use super::completion::CompletionCandidate;
use crate::compilation::binder::binding_query_error;
use crate::compilation::state::Compilation;
use crate::fact::{CancellationToken, FactQueryError, QueryPriority};

/// What a source position accepts, for completion that does not follow a `.`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CompletionPosition {
    /// A position that accepts any visible name, such as an expression.
    Any,
    /// A type position. It accepts types, type parameters and modules.
    Type,
    /// The pattern of a match arm. It accepts the variants of the subject's union, and the types and modules
    /// that can qualify a variant.
    Pattern(Vec<CompletionCandidate>),
    /// The start of a call argument. It accepts the callee's parameters that no argument names yet, and any
    /// visible name.
    Argument(Vec<CompletionCandidate>),
}

/// The syntax that decides a completion position.
enum PositionSyntax {
    Any,
    Type,
    Pattern {
        subject: SyntaxAnchor,
    },
    Argument {
        call: SyntaxAnchor,
        named: Vec<String>,
    },
}

impl Compilation {
    /// Returns what the position accepts, for completion that does not follow a `.`.
    pub fn completion_position_at(
        &self,
        source_id: SourceId,
        position: TextSize,
        cancellation: &CancellationToken,
        priority: QueryPriority,
    ) -> Result<CompletionPosition, FactQueryError> {
        self.run_semantic_query(cancellation, priority, || match self.position_syntax_at(source_id, position) {
            PositionSyntax::Any => Ok(CompletionPosition::Any),
            PositionSyntax::Type => Ok(CompletionPosition::Type),
            PositionSyntax::Pattern { subject } => {
                Ok(CompletionPosition::Pattern(self.subject_variants(subject, cancellation)?))
            }
            PositionSyntax::Argument { call, named } => Ok(CompletionPosition::Argument(self.unnamed_parameters(
                call,
                &named,
                cancellation,
            )?)),
        })
    }

    /// Lists the variants of the union that a match subject has.
    fn subject_variants(
        &self,
        subject: SyntaxAnchor,
        cancellation: &CancellationToken,
    ) -> Result<Vec<CompletionCandidate>, FactQueryError> {
        let Some((bound, expression)) = self.bound_expression_for_syntax(subject, cancellation)? else {
            return Ok(Vec::new());
        };

        let key = bound.value().key().clone();
        let binding_context = self.binding_context_for(&key, cancellation)?;
        let semantics = self.expression_semantics_with_cancellation(key, cancellation)?;

        let Some(result) = semantics.result().value().types().expression(expression) else {
            return Ok(Vec::new());
        };

        let TypeData::Named { definition: NamedTypeSymbolId::Union(union), .. } =
            binding_context.semantic_values().type_data(result.ty())
        else {
            return Ok(Vec::new());
        };

        let members = binding_context.members((*union).into()).map_err(binding_query_error)?;

        Ok(members
            .iter()
            .filter(|member| matches!(member.id(), AnySymbolId::UnionVariant(_)))
            .map(|member| CompletionCandidate::new(member.name().as_str(), SymbolKind::UnionVariant))
            .collect())
    }

    /// Lists the parameters of the callee at `call` that no argument in `named` supplies.
    fn unnamed_parameters(
        &self,
        call: SyntaxAnchor,
        named: &[String],
        cancellation: &CancellationToken,
    ) -> Result<Vec<CompletionCandidate>, FactQueryError> {
        let Some((key, bound)) = self.bound_unit_for_syntax(call, cancellation)? else {
            return Ok(Vec::new());
        };

        let callee = bound.value().tree().expressions().find_map(|(_, expression)| {
            let BoundExpression::Call(expression) = expression else {
                return None;
            };

            let anchor = expression.origin().source_anchor().syntax();

            (anchor.syntax_kind() == call.syntax_kind() && anchor.full_range() == call.full_range())
                .then(|| expression.callee())
        });

        let Some(callee) = callee else {
            return Ok(Vec::new());
        };

        let binding_context = self.binding_context_for(&key, cancellation)?;
        let values = binding_context.semantic_values();
        let semantics = self.expression_semantics_with_cancellation(key, cancellation)?;

        // A call that does not check yet, such as one with an unfinished argument, leaves its callee
        // without a type. A named callee still has its declared signature.
        let checked = semantics
            .result()
            .value()
            .types()
            .expression(callee)
            .filter(|result| !result.is_recovered())
            .and_then(|result| match values.type_data(result.ty()) {
                TypeData::Callable(callable) => Some(parameter_names(callable.parameters())),
                _ => None,
            });

        let parameters = match checked {
            Some(parameters) => parameters,
            None => {
                let Some(BoundExpression::Name(name)) = bound.value().tree().expression(callee) else {
                    return Ok(Vec::new());
                };

                let BoundReferenceTarget::Surface(symbol) = name.target() else {
                    return Ok(Vec::new());
                };

                let Some(signature) = self.callable_signature_template(symbol)? else {
                    return Ok(Vec::new());
                };

                // A signature with errors may lack a callable type.
                if signature.diagnostics().has_errors() {
                    return Ok(Vec::new());
                }

                signature
                    .value()
                    .parameter_names(values)
                    .expect("a callable signature without errors has a callable type")
                    .iter()
                    .map(|name| name.as_str().to_owned())
                    .collect()
            }
        };

        Ok(parameters
            .into_iter()
            .filter(|name| !named.contains(name))
            .map(|name| CompletionCandidate::new(name, SymbolKind::CallableParameter))
            .collect())
    }

    /// Classifies the innermost syntax at a position that decides what completion offers.
    fn position_syntax_at(&self, source_id: SourceId, position: TextSize) -> PositionSyntax {
        let Some(syntax) = self.source_unit_syntax(source_id) else {
            return PositionSyntax::Any;
        };

        let source_unit = syntax.source_unit();
        let text = source_unit.source().text();
        let mut found = PositionSyntax::Any;
        let mut subject = None;
        let mut arm_pattern = None;

        walk_syntax_node(source_unit, |event| {
            let SyntaxWalkEvent::EnterNode(node) = event else {
                return SyntaxWalkControl::Continue;
            };

            let full_range = node.full_range();

            if position < full_range.start() || full_range.end() < position {
                return SyntaxWalkControl::SkipChildren;
            }

            match node.kind() {
                SyntaxKind::TypeExpression => found = PositionSyntax::Type,
                SyntaxKind::TypeAnnotation if node.range().start() < position => found = PositionSyntax::Type,
                SyntaxKind::MatchExpression => {
                    subject = direct_child(&node, SyntaxKind::MatchSubject, |subject| {
                        direct_child(subject, SyntaxKind::Expression, |expression| {
                            Some(SyntaxAnchor::from_node(expression))
                        })
                    });
                }
                SyntaxKind::MatchArm => {
                    arm_pattern = direct_child(&node, SyntaxKind::CasePattern, |pattern| {
                        let range = pattern.full_range();

                        (range.start() <= position && position <= range.end()).then(|| SyntaxAnchor::from_node(pattern))
                    });
                }
                // A nested pattern matches a payload, not the subject.
                SyntaxKind::CasePattern => {
                    found = match subject {
                        Some(subject) if arm_pattern == Some(SyntaxAnchor::from_node(&node)) => {
                            PositionSyntax::Pattern { subject }
                        }
                        _ => PositionSyntax::Any,
                    };
                }
                SyntaxKind::CallOperation => {
                    if let Some(named) = direct_child(&node, SyntaxKind::ArgumentList, |arguments| {
                        argument_name_slot(arguments, text, position)
                    }) {
                        found = PositionSyntax::Argument { call: SyntaxAnchor::from_node(&node), named };
                    }
                }
                _ => {}
            }

            SyntaxWalkControl::Continue
        });

        found
    }
}

/// Applies `select` to the first direct child of `node` of `kind`.
fn direct_child<T>(
    node: &SyntaxNodeView<'_>,
    kind: SyntaxKind,
    mut select: impl FnMut(&SyntaxNodeView<'_>) -> Option<T>,
) -> Option<T> {
    let mut selected = None;

    walk_direct_child_nodes(node, |child| {
        if child.kind() != kind {
            return SyntaxWalkControl::Continue;
        }

        selected = select(&child);

        SyntaxWalkControl::Stop
    });

    selected
}

/// Returns the names that the arguments of `arguments` already supply, when `position` is where an argument
/// name can start: an empty argument, or a name with no `=` after it yet.
fn argument_name_slot(arguments: &SyntaxNodeView<'_>, text: &str, position: TextSize) -> Option<Vec<String>> {
    let range = arguments.range();

    if position <= range.start() {
        return None;
    }

    let mut named = Vec::new();
    let mut name_slot = true;

    walk_direct_child_nodes(arguments, |argument| {
        if argument.kind() != SyntaxKind::Argument {
            return SyntaxWalkControl::Continue;
        }

        let range = argument.range();

        if let Some((name, _)) = source_text(text, range).split_once('=') {
            named.push(name.trim().to_owned());
        }

        if range.contains(position) || range.end() == position {
            let before = source_text(text, TextRange::new(range.start(), position));

            name_slot = before.chars().all(|character| character.is_alphanumeric() || character == '_');
        }

        SyntaxWalkControl::Continue
    });

    name_slot.then_some(named)
}

fn source_text(text: &str, range: TextRange) -> &str {
    range
        .to_usize_range()
        .and_then(|range| text.get(range))
        .expect("a syntax range lies within its source text")
}

fn parameter_names(parameters: &[bray_symbols::CallableParameterData]) -> Vec<String> {
    parameters
        .iter()
        .map(|parameter| parameter.name().as_str().to_owned())
        .collect()
}
