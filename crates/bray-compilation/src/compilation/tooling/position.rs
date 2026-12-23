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
use super::keyword;
use super::lookup::SemanticAvailability;
use crate::compilation::binder::binding_query_error;
use crate::compilation::state::Compilation;
use crate::fact::{CancellationToken, FactQueryError, QueryPriority};

/// What a source position accepts, for completion that does not follow a `.`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CompletionPosition {
    /// A position that accepts any visible name but no keyword, such as after an operand.
    Any,
    /// A position that only a keyword can begin, such as the start of an item, a type member or a match arm. It
    /// accepts these keywords.
    Keywords(&'static [&'static str]),
    /// The start of an expression or a block item. It accepts any visible name and these keywords.
    Expression(&'static [&'static str]),
    /// A type position. It accepts types, type parameters and modules.
    Type,
    /// A case pattern. It accepts the variants of the union the pattern matches, and the types and modules
    /// that can qualify a variant.
    Pattern(Vec<CompletionCandidate>),
    /// The start of a call argument. It accepts the callee's parameters that no argument names yet, and any
    /// visible name.
    Argument(Vec<CompletionCandidate>),
}

impl CompletionPosition {
    /// Returns the keywords that the grammar allows to begin the word at this position.
    pub const fn keywords(&self) -> &'static [&'static str] {
        match self {
            Self::Any => &[],
            Self::Keywords(keywords) | Self::Expression(keywords) => keywords,
            Self::Argument(_) => keyword::EXPRESSION,
            Self::Type => keyword::TYPE,
            Self::Pattern(_) => keyword::PATTERN,
        }
    }
}

/// The syntax that decides a completion position.
pub(super) enum PositionSyntax {
    Any,
    Keywords(&'static [&'static str]),
    Expression(&'static [&'static str]),
    Type,
    Pattern {
        pattern: SyntaxAnchor,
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
            PositionSyntax::Keywords(keywords) => Ok(CompletionPosition::Keywords(keywords)),
            PositionSyntax::Expression(keywords) => Ok(CompletionPosition::Expression(keywords)),
            PositionSyntax::Type => Ok(CompletionPosition::Type),
            // A pattern whose type is not known yet accepts any name.
            PositionSyntax::Pattern { pattern } => Ok(self
                .pattern_variants(pattern, cancellation)?
                .map_or(CompletionPosition::Any, CompletionPosition::Pattern)),
            PositionSyntax::Argument { call, named } => Ok(CompletionPosition::Argument(self.unnamed_parameters(
                call,
                &named,
                cancellation,
            )?)),
        })
    }

    /// Returns where completion at `position` applies.
    ///
    /// Whitespace and comments at the end of a source belong to no syntax. When the syntax before them is
    /// unfinished, such as a call without its `)` or a block without its `}`, the cursor there is still inside that
    /// syntax, so completion applies where the last real token ends.
    pub fn completion_offset(&self, source_id: SourceId, position: TextSize) -> TextSize {
        let Some(syntax) = self.source_unit_syntax(source_id) else {
            return position;
        };

        let (previous, last) = syntax
            .source_unit()
            .tokens()
            .fold((None, None), |(_, last), token| (last, Some(token)));

        match (previous, last) {
            (Some(previous), Some(end))
                if previous.is_missing()
                    && end.full_range().start() <= position
                    && previous.range().start() < position =>
            {
                previous.range().start()
            }
            _ => position,
        }
    }

    /// Lists the variants of the union that the case pattern at `pattern` matches.
    ///
    /// A match arm's pattern matches the subject. A pattern for a payload field matches the field's type. Returns
    /// `None` when the pattern's type is not known, and no variants when it is not a union.
    fn pattern_variants(
        &self,
        pattern: SyntaxAnchor,
        cancellation: &CancellationToken,
    ) -> Result<Option<Vec<CompletionCandidate>>, FactQueryError> {
        let Some((key, bound)) = self.bound_unit_for_syntax(pattern, cancellation)? else {
            return Ok(None);
        };

        let Some((id, bound_pattern)) = bound.value().tree().patterns().find(|(_, candidate)| {
            let anchor = candidate.origin().source_anchor();

            anchor.syntax_kind() == pattern.syntax_kind() && anchor.full_range() == pattern.full_range()
        }) else {
            return Ok(None);
        };

        let checked = self.patterns_with_cancellation(key.clone(), cancellation)?;
        let binding_context = self.binding_context_for(&key, cancellation)?;

        // The checker knows the type of a nested pattern even when the binder did not.
        let ty = checked
            .result()
            .value()
            .pattern(id)
            .map_or(bound_pattern.input_type(), |entry| entry.input_type());

        let union = match binding_context.semantic_values().type_data(ty) {
            TypeData::Error => return Ok(None),
            TypeData::Named { definition: NamedTypeSymbolId::Union(union), .. } => *union,
            _ => return Ok(Some(Vec::new())),
        };

        let members = binding_context.members(union.into()).map_err(binding_query_error)?;

        Ok(Some(
            members
                .iter()
                .filter(|member| matches!(member.id(), AnySymbolId::UnionVariant(_)))
                .map(|member| CompletionCandidate::for_symbol(member.name().as_str(), member.id(), 0))
                .collect(),
        ))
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

            let anchor = expression.origin().source_anchor();

            (anchor.syntax_kind() == call.syntax_kind() && anchor.full_range() == call.full_range())
                .then(|| expression.callee())
        });

        let binding_context = self.binding_context_for(&key, cancellation)?;
        let values = binding_context.semantic_values();
        let semantics = self.expression_semantics_with_cancellation(key, cancellation)?;

        // A call that does not check yet, such as one with an unfinished argument, leaves its callee
        // without a type.
        let checked = callee.and_then(|callee| {
            semantics
                .result()
                .value()
                .types()
                .expression(callee)
                .filter(|result| !result.is_recovered())
                .and_then(|result| match values.type_data(result.ty()) {
                    TypeData::Callable(callable) => Some(parameter_names(callable.parameters())),
                    _ => None,
                })
        });

        if let Some(parameters) = checked {
            return Ok(unnamed(parameters, named));
        }

        // A named callee still has its declared signature. A call that the parser recovered without its `)` binds
        // no call at all, but the name before it still selects the callee.
        let symbol = match callee.map(|callee| bound.value().tree().expression(callee)) {
            Some(Some(BoundExpression::Name(name))) => Some(name.target().declared()),
            Some(_) => None,
            None => self.callee_name_before(call, cancellation)?,
        };

        let Some(BoundReferenceTarget::Surface(symbol)) = symbol else {
            return Ok(Vec::new());
        };

        let Some(signature) = self.callable_signature_template(symbol)? else {
            return Ok(Vec::new());
        };

        // A signature with errors may lack a callable type.
        if signature.diagnostics().has_errors() {
            return Ok(Vec::new());
        }

        let parameters = signature
            .value()
            .parameter_names(values)
            .expect("a callable signature without errors has a callable type")
            .iter()
            .map(|name| name.as_str().to_owned())
            .collect();

        Ok(unnamed(parameters, named))
    }

    /// Returns what the name directly before the `(` of `call` refers to.
    fn callee_name_before(
        &self,
        call: SyntaxAnchor,
        cancellation: &CancellationToken,
    ) -> Result<Option<BoundReferenceTarget>, FactQueryError> {
        let Some(syntax) = self.source_unit_syntax(call.source_id()) else {
            return Ok(None);
        };

        let start = call.text_range(syntax.source_unit().source()).start();

        let previous = syntax
            .source_unit()
            .tokens()
            .take_while(|token| token.range().end() <= start)
            .filter(|token| !token.is_missing() && !token.kind().is_trivia())
            .last();

        let Some(name) = previous.filter(|token| token.kind() == SyntaxKind::IdentifierToken) else {
            return Ok(None);
        };

        match self.symbol_at(call.source_id(), name.range().start(), cancellation, QueryPriority::Interactive)? {
            SemanticAvailability::Available(target) | SemanticAvailability::Recovered(Some(target)) => Ok(Some(target)),
            SemanticAvailability::Recovered(None) | SemanticAvailability::Unavailable => Ok(None),
        }
    }

    /// Classifies the innermost syntax at a position that decides what completion offers.
    fn position_syntax_at(&self, source_id: SourceId, position: TextSize) -> PositionSyntax {
        let Some(syntax) = self.source_unit_syntax(source_id) else {
            return PositionSyntax::Any;
        };

        let source_unit = syntax.source_unit();
        let text = source_unit.source().text();
        let mut found = PositionSyntax::Any;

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
                // The innermost pattern decides, so a payload field's pattern wins over the arm's pattern.
                SyntaxKind::CasePattern => found = PositionSyntax::Pattern { pattern: SyntaxAnchor::from_node(&node) },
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

        match found {
            PositionSyntax::Any => keyword::word_start_position(source_unit, text, position),
            found => found,
        }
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

/// Turns the parameter names that no argument in `named` supplies into completion candidates.
fn unnamed(parameters: Vec<String>, named: &[String]) -> Vec<CompletionCandidate> {
    parameters
        .into_iter()
        .filter(|name| !named.contains(name))
        .map(|name| CompletionCandidate::new(name, SymbolKind::CallableParameter))
        .collect()
}

fn parameter_names(parameters: &[bray_symbols::CallableParameterData]) -> Vec<String> {
    parameters
        .iter()
        .map(|parameter| parameter.name().as_str().to_owned())
        .collect()
}
