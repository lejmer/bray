use std::sync::Arc;

use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticArgName, DiagnosticBag, DiagnosticKind, DiagnosticLabel, DiagnosticLabelKind,
    DiagnosticNote, DiagnosticNoteKind, DiagnosticResult, DiagnosticSnippet, SeverityKind,
};
use bray_source::SourceSpan;
use bray_symbols::{AccessPathRoot, BorrowKind, NameAccess, SymbolOrdinal};
use bray_syntax::{
    AccessExpressionSyntax, BorrowsClauseSyntax, CallOperationSyntax, DependencyEntrySyntax,
    ElementIndexOperationSyntax, EnsuresClauseSyntax, ExpressionSyntax, GenericArgumentListSyntax,
    MemberAccessOperationSyntax, ParameterListSyntax, RequiresClauseSyntax, SliceIndexOperationSyntax,
    SourceSyntaxNode, SyntaxKind, SyntaxNodeView, SyntaxWalkControl, TargetSelectionOperationSyntax,
    WritesClauseSyntax, walk_direct_child_nodes,
};

use crate::lookup::{NameReference, NamedPath, access_path_tokens, unresolved_name};

/// The entries of the `borrows(...)` and `writes(...)` clauses of a declaration, and the `isolated(...)` conditions of its
/// `requires(...)` and `ensures(...)` clauses.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct AccessPathClauses {
    /// The entries of each `borrows(...)` clause, which name storage that the result can keep borrowed. Statics and the
    /// steps after each root are resolved once the types of the parameters are known.
    pub borrows: Vec<Vec<ClausePath>>,
    /// The entries of each `writes(...)` clause, which name storage that a call can change.
    pub writes: Vec<Vec<ClausePath>>,
    /// Each `isolated(storage = ..., from = ...)` condition that a call requires, as the storage and the path that it is
    /// isolated from.
    pub required: Arc<[(ClausePath, ClausePath)]>,
    /// Each `isolated(storage = ..., from = ...)` postcondition, as the storage and the path that it is isolated from.
    pub isolated: Arc<[(ClausePath, ClausePath)]>,
    /// Whether the declaration is `const`, so it can change only what its inputs lead to.
    pub is_constant: bool,
}

/// What an entry starts from.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ClauseRoot {
    /// An input of the declaration or `external`.
    Known(AccessPathRoot),
    /// The names that an entry starts with when the first isn't one of the declaration's inputs. The first ones name a
    /// static, and the entry's steps have all after the first.
    Named(NamedPath),
}

/// An entry of a clause that still needs name lookup and the types of the parameters.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ClausePath {
    root: ClauseRoot,
    steps: Box<[ClauseStep]>,
    /// The kind of an entry of a `borrows(...)` clause written as a borrow, such as `&item.name`.
    borrow: Option<BorrowKind>,
    span: SourceSpan,
    spelling: DiagnosticSnippet,
}

/// A step of an entry after its root, where the source writes it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ClauseStep {
    /// A field, by name.
    Field(ClauseName),
    /// An element of a tuple, by position.
    TupleElement(u32),
    /// `.*`.
    Target(ClauseName),
    /// `[i]`, with its index.
    Element(ClauseBound),
    /// `[a..b]`, with the bounds that the source writes.
    Range(Option<ClauseBound>, Option<ClauseBound>),
    /// The generic arguments of a static, as in `CACHE<i32>`.
    Arguments(GenericArgumentListSyntax),
}

/// A name or a selector in an entry, where the source writes it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ClauseName {
    name: String,
    span: SourceSpan,
    spelling: DiagnosticSnippet,
}

/// An index or a bound of a range in an entry.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ClauseBound {
    /// An integer literal.
    Literal,
    /// A path from an input whose value is the index.
    Path(ClausePath),
}

impl ClauseName {
    /// Returns the name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Returns where the source writes the name.
    pub const fn span(&self) -> SourceSpan {
        self.span
    }

    /// Returns a name that isn't found.
    pub fn unknown(&self) -> Diagnostic {
        Diagnostic::new(DiagnosticKind::BindingUnresolvedName, SeverityKind::Error)
            .with_primary_span(self.span)
            .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::NameReference, self.span))
            .with_arg(DiagnosticArg::spelling(
                DiagnosticArgName::ReferencedName,
                self.spelling.clone(),
            ))
    }
}

impl ClausePath {
    /// Returns the storage that the entry starts from.
    pub const fn root(&self) -> &ClauseRoot {
        &self.root
    }

    /// Returns the steps after the root, in source order.
    pub fn steps(&self) -> &[ClauseStep] {
        &self.steps
    }

    /// Returns where the source writes the entry.
    pub const fn span(&self) -> SourceSpan {
        self.span
    }

    /// Returns the kind of the borrow that the entry writes, or none for an entry that names the value of the path.
    pub const fn borrow(&self) -> Option<BorrowKind> {
        self.borrow
    }

    /// Returns an entry that has no form in a clause.
    pub fn unsupported(&self) -> Diagnostic {
        unsupported(self.span, self.spelling.clone())
    }

    /// Returns an entry that borrows mutably what the call is lent only shared.
    pub fn mutable_through_shared(&self) -> Diagnostic {
        self.invalid_borrow(
            DiagnosticKind::CheckingBorrowsEntryMutableThroughShared,
            DiagnosticNoteKind::BorrowEntryShared,
        )
    }

    /// Returns an entry that borrows storage that the call owns.
    pub fn owned_input(&self) -> Diagnostic {
        self.invalid_borrow(
            DiagnosticKind::CheckingBorrowsEntryOwnedInput,
            DiagnosticNoteKind::NameOwnedEntryValue,
        )
    }

    fn invalid_borrow(&self, kind: DiagnosticKind, note: DiagnosticNoteKind) -> Diagnostic {
        Diagnostic::new(kind, SeverityKind::Error)
            .with_primary_span(self.span)
            .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::InvalidDeclaration, self.span))
            .with_arg(DiagnosticArg::spelling(
                DiagnosticArgName::ReferencedName,
                self.spelling.clone(),
            ))
            .with_note(DiagnosticNote::new(note))
    }

    /// Returns an entry of a `const` declaration that names storage that its inputs don't lead to.
    pub fn constant_outside_write(&self) -> Diagnostic {
        Diagnostic::new(DiagnosticKind::CheckingConstantWritesOutside, SeverityKind::Error)
            .with_primary_span(self.span)
            .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::ConstantOutsideWrite, self.span))
            .with_note(DiagnosticNote::new(DiagnosticNoteKind::RemoveOutsideWrite))
    }
}

/// Binds the unconditional `borrows(...)` and `writes(...)` clauses of a declaration, and the `isolated(...)` conditions
/// of its unconditional `requires(...)` and `ensures(...)` clauses. Only a trusted declaration can vouch for a
/// postcondition.
pub fn bind_access_path_clauses(
    declaration: SyntaxNodeView<'_>,
    has_receiver: bool,
    is_constant: bool,
    is_trusted: bool,
    parameters: &ParameterListSyntax,
) -> DiagnosticResult<AccessPathClauses> {
    let mut diagnostics = DiagnosticBag::new();
    let mut borrows = Vec::new();
    let mut writes = Vec::new();
    let mut required = Vec::new();
    let mut isolated = Vec::new();

    walk_direct_child_nodes(&declaration, |child| {
        let mut bind = |path, borrow| {
            let entry = bind_entry(&path, has_receiver, parameters, true, &mut diagnostics)?;

            Some(ClausePath { borrow, ..entry })
        };

        if let Some(clause) = child.cast::<BorrowsClauseSyntax>() {
            let entries = clause.entries();

            borrows.push(
                entries
                    .filter_map(|entry| bind(entry.access_path(), entry_borrow(&entry)))
                    .collect(),
            );
        } else if let Some(clause) = child.cast::<WritesClauseSyntax>() {
            writes.push(clause.access_paths().filter_map(|path| bind(path, None)).collect());
        } else if let Some(clause) = child.cast::<RequiresClauseSyntax>() {
            let conditions = clause.expressions();

            required.extend(bind_isolations(conditions, false, has_receiver, parameters, &mut diagnostics));
        } else if let Some(clause) = child.cast::<EnsuresClauseSyntax>() {
            let conditions = clause.expressions();

            isolated.extend(bind_isolations(
                conditions,
                is_trusted,
                has_receiver,
                parameters,
                &mut diagnostics,
            ));
        }

        SyntaxWalkControl::SkipChildren
    });

    DiagnosticResult::new(
        AccessPathClauses {
            borrows,
            writes,
            required: required.into(),
            isolated: isolated.into(),
            is_constant,
        },
        diagnostics,
    )
}

/// Binds the calls of `isolated` among the conditions of a clause. `can_vouch` tells whether `trusted` can stand in front
/// of one.
fn bind_isolations(
    conditions: impl Iterator<Item = ExpressionSyntax>,
    can_vouch: bool,
    has_receiver: bool,
    parameters: &ParameterListSyntax,
    diagnostics: &mut DiagnosticBag,
) -> Vec<(ClausePath, ClausePath)> {
    conditions
        .filter_map(|condition| {
            let call = isolation_call(&condition)?;

            if !can_vouch && is_vouched_isolation(&condition) {
                diagnostics.add(misplaced_trust(&condition));
            }

            bind_isolation(&condition, &call, has_receiver, parameters, diagnostics)
        })
        .collect()
}

/// Returns whether a predicate expression is a call of the built-in storage predicate `isolated`. Its arguments are
/// access paths, so the declaration's clauses bind it, not the predicate expressions.
pub fn is_isolation(expression: &ExpressionSyntax) -> bool {
    isolation_call(expression).is_some()
}

/// Returns whether a predicate expression is a call of `isolated` with `trusted` in front of it. The author of the
/// declaration vouches for such a condition.
pub fn is_vouched_isolation(expression: &ExpressionSyntax) -> bool {
    vouched_condition(expression).is_some_and(|condition| isolation_call(&condition).is_some())
}

/// Returns the condition behind `trusted`.
fn vouched_condition(expression: &ExpressionSyntax) -> Option<ExpressionSyntax> {
    let boundary = expression.primary_expression()?.trust_boundary_expressions().next()?;

    Some(boundary.expression())
}

fn misplaced_trust(condition: &ExpressionSyntax) -> Diagnostic {
    let span = SourceSpan::new(condition.source().source_id(), condition.range());

    Diagnostic::new(
        DiagnosticId::new(span.range().start().bytes()),
        DiagnosticKind::CheckingMisplacedTrustedIsolation,
        SeverityKind::Error,
    )
    .with_primary_span(span)
    .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::RedundantTrustBoundary, span))
    .with_note(DiagnosticNote::new(DiagnosticNoteKind::VouchInTrustedPostcondition))
}

/// Returns the call operation of a call of `isolated`, also behind `trusted`.
fn isolation_call(expression: &ExpressionSyntax) -> Option<CallOperationSyntax> {
    if let Some(condition) = vouched_condition(expression) {
        return isolation_call(&condition);
    }

    let call = expression.call_operations().next()?;
    let callee = expression.expressions().next()?.primary_expression()?.access_expression()?;

    let mut steps = 0;

    walk_direct_child_nodes(&callee, |_| {
        steps += 1;

        SyntaxWalkControl::Stop
    });

    let name = callee.identifier_token()?;

    (steps == 0 && name.text(callee.source().text()) == Some("isolated")).then_some(call)
}

/// Binds the arguments of a call of `isolated`, which name the storage and the path, or `external`, that it is isolated
/// from.
fn bind_isolation(
    expression: &ExpressionSyntax,
    call: &CallOperationSyntax,
    has_receiver: bool,
    parameters: &ParameterListSyntax,
    diagnostics: &mut DiagnosticBag,
) -> Option<(ClausePath, ClausePath)> {
    let source = expression.source();
    let mut storage = None;
    let mut from = None;
    let mut complete = true;

    for argument in call.argument_list().arguments() {
        let name = argument.identifier_token().and_then(|token| token.text(source.text()));
        let path = argument_path(&argument.expression());

        let (slot, is_from) = match name {
            Some("storage") if storage.is_none() => (&mut storage, false),
            Some("from") if from.is_none() => (&mut from, true),
            _ => {
                complete = false;

                continue;
            }
        };

        match path {
            Some(path) => *slot = bind_entry(&path, has_receiver, parameters, is_from, diagnostics),
            None => complete = false,
        }
    }

    match (storage, from) {
        (Some(storage), Some(from)) if complete => Some((storage, from)),
        _ => {
            let range = expression.range();

            diagnostics.add(unsupported(
                SourceSpan::new(source.source_id(), range),
                DiagnosticSnippet::from_source(source, range),
            ));

            None
        }
    }
}

/// Returns the access path that an argument of a storage predicate is, when it is one.
fn argument_path(expression: &ExpressionSyntax) -> Option<AccessExpressionSyntax> {
    let mut children = 0;

    walk_direct_child_nodes(expression, |_| {
        children += 1;

        SyntaxWalkControl::Continue
    });

    if children != 1 || expression.operator_token().is_some() {
        return None;
    }

    expression.primary_expression()?.access_expression()
}

/// Returns the kind of the borrow that an entry of a `borrows(...)` clause writes.
fn entry_borrow(entry: &DependencyEntrySyntax) -> Option<BorrowKind> {
    entry.ampersand_token().map(|_| match entry.mut_keyword() {
        Some(_) => BorrowKind::Mutable,
        None => BorrowKind::Shared,
    })
}

/// Binds the root and the steps of an entry. A name that isn't an input is left for name lookup, except `external` where
/// it has a meaning.
fn bind_entry(
    path: &AccessExpressionSyntax,
    has_receiver: bool,
    parameters: &ParameterListSyntax,
    external_is_supported: bool,
    diagnostics: &mut DiagnosticBag,
) -> Option<ClausePath> {
    let source = path.source();
    let span = SourceSpan::new(source.source_id(), path.range());
    let spelling = DiagnosticSnippet::from_source(source, path.range());

    let Some((path, access)) = ungrouped(path) else {
        diagnostics.add(unsupported(span, spelling));

        return None;
    };

    let root = if let Some(token) = path.self_token() {
        if !has_receiver {
            let reference = NameReference::new(token.text(source.text()).unwrap_or_default(), source, token.range());

            diagnostics.add(unresolved_name(&reference));

            return None;
        }

        ClauseRoot::Known(AccessPathRoot::Receiver)
    } else {
        // The parser reports a path without a root.
        let name = path.identifier_token()?.text(source.text());

        let position = parameters
            .parameters()
            .position(|parameter| parameter.identifier_token().text(parameter.source().text()) == name);

        match position {
            Some(position) => ClauseRoot::Known(AccessPathRoot::Parameter(ordinal(position))),
            None if external_is_supported && name == Some("external") => ClauseRoot::Known(AccessPathRoot::External),
            None => ClauseRoot::Named(NamedPath::new(source, access_path_tokens(&path), access)),
        }
    };

    let steps = clause_steps(&path, has_receiver, parameters, diagnostics);

    match (root, steps) {
        // `external` names storage outside the program, which has no parts.
        (ClauseRoot::Known(AccessPathRoot::External), Ok(steps)) if !steps.is_empty() => {
            diagnostics.add(unsupported(span, spelling));

            None
        }
        (root, Ok(steps)) => Some(ClausePath { root, steps, borrow: None, span, spelling }),
        (_, Err(Unbound::Reported)) => None,
        (_, Err(Unbound::SelfMember(member))) => {
            diagnostics.add(crate::binding::expression::self_member(member));

            None
        }
        (_, Err(Unbound::NoForm)) => {
            diagnostics.add(unsupported(span, spelling));

            None
        }
    }
}

/// Returns the path inside parentheses and after `internal`, with the access that its names have. A path in parentheses
/// that more steps follow has no form in a clause.
fn ungrouped(path: &AccessExpressionSyntax) -> Option<(AccessExpressionSyntax, NameAccess)> {
    let mut path = path.clone();
    let mut access = NameAccess::Local;

    loop {
        let inner = path.access_expressions().next();

        let Some(inner) = inner else {
            return Some((path, access));
        };

        let mut parts = 0;

        walk_direct_child_nodes(&path, |_| {
            parts += 1;

            SyntaxWalkControl::Continue
        });

        if parts > 1 {
            return None;
        }

        if path.internal_token().is_some() {
            access = NameAccess::Internal;
        }

        path = inner;
    }
}

/// Why the steps of an entry have no meaning.
enum Unbound {
    /// A step has no form in a clause.
    NoForm,
    /// The path has `self` as a member, which only `old` in a postcondition has.
    SelfMember(SourceSpan),
    /// A path in a bound has an error that is already reported.
    Reported,
}

/// Returns the steps of a path after its root, in source order.
fn clause_steps(
    path: &AccessExpressionSyntax,
    has_receiver: bool,
    parameters: &ParameterListSyntax,
    diagnostics: &mut DiagnosticBag,
) -> Result<Box<[ClauseStep]>, Unbound> {
    let source = path.source();

    let name = |token: bray_syntax::SyntaxToken| {
        Some(ClauseName {
            name: token.text(source.text())?.to_owned(),
            span: SourceSpan::new(source.source_id(), token.range()),
            spelling: DiagnosticSnippet::from_source(source, token.range()),
        })
    };

    let mut bound = |expression: &ExpressionSyntax| clause_bound(expression, has_receiver, parameters, diagnostics);

    let mut steps = Ok(Vec::new());

    walk_direct_child_nodes(path, |child| {
        let step = if let Some(member) = child.cast::<MemberAccessOperationSyntax>() {
            match (member.identifier_token(), member.tuple_element_index_token()) {
                (Some(token), _) => name(token).map(ClauseStep::Field).ok_or(Unbound::NoForm),
                (None, Some(token)) => token
                    .text(source.text())
                    .and_then(|text| text.parse().ok())
                    .map(ClauseStep::TupleElement)
                    .ok_or(Unbound::NoForm),
                (None, None) => Err(member.self_token().map_or(Unbound::NoForm, |token| {
                    Unbound::SelfMember(SourceSpan::new(source.source_id(), token.range()))
                })),
            }
        } else if let Some(target) = child.cast::<TargetSelectionOperationSyntax>() {
            name(target.dot_star_token()).map(ClauseStep::Target).ok_or(Unbound::NoForm)
        } else if let Some(element) = child.cast::<ElementIndexOperationSyntax>() {
            bound(&element.expression()).map(ClauseStep::Element)
        } else if let Some(slice) = child.cast::<SliceIndexOperationSyntax>() {
            let dot_dot = slice.dot_dot_token().range().start();
            let mut start = None;
            let mut end = None;

            slice
                .expressions()
                .try_for_each(|expression| {
                    let side = if expression.full_range().end() <= dot_dot {
                        &mut start
                    } else {
                        &mut end
                    };

                    *side = Some(bound(&expression)?);

                    Ok(())
                })
                .map(|()| ClauseStep::Range(start, end))
        } else if let Some(arguments) = child.cast::<GenericArgumentListSyntax>() {
            Ok(ClauseStep::Arguments(arguments))
        } else {
            Err(Unbound::NoForm)
        };

        match (step, steps.as_mut()) {
            (Ok(step), Ok(steps)) => {
                steps.push(step);

                SyntaxWalkControl::Continue
            }
            (Err(error), _) => {
                steps = Err(error);

                SyntaxWalkControl::Stop
            }
            (Ok(_), Err(_)) => unreachable!("the walk stops at the first step without a meaning"),
        }
    });

    steps.map(Into::into)
}

/// Returns an index or a bound in an entry: an integer literal, or a path from an input.
fn clause_bound(
    expression: &ExpressionSyntax,
    has_receiver: bool,
    parameters: &ParameterListSyntax,
    diagnostics: &mut DiagnosticBag,
) -> Result<ClauseBound, Unbound> {
    let mut children = 0;

    walk_direct_child_nodes(expression, |_| {
        children += 1;

        SyntaxWalkControl::Continue
    });

    if children != 1 || expression.operator_token().is_some() {
        return Err(Unbound::NoForm);
    }

    let primary = expression.primary_expression().ok_or(Unbound::NoForm)?;

    if let Some(path) = primary.access_expression() {
        return bind_entry(&path, has_receiver, parameters, false, diagnostics)
            .map(ClauseBound::Path)
            .ok_or(Unbound::Reported);
    }

    primary
        .primary_token()
        .is_some_and(|token| {
            matches!(
                token.kind(),
                SyntaxKind::DecimalIntegerLiteralToken
                    | SyntaxKind::BinaryIntegerLiteralToken
                    | SyntaxKind::HexadecimalIntegerLiteralToken
            )
        })
        .then_some(ClauseBound::Literal)
        .ok_or(Unbound::NoForm)
}

fn ordinal(position: usize) -> SymbolOrdinal {
    SymbolOrdinal::new(u32::try_from(position).expect("a declaration has fewer than u32::MAX parameters"))
}

fn unsupported(span: SourceSpan, spelling: DiagnosticSnippet) -> Diagnostic {
    Diagnostic::new(DiagnosticKind::CheckingAccessPathClauseUnsupported, SeverityKind::Error)
        .with_primary_span(span)
        .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::InvalidDeclaration, span))
        .with_arg(DiagnosticArg::spelling(DiagnosticArgName::ReferencedName, spelling))
}
