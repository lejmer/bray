use std::sync::Arc;

use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticArgName, DiagnosticBag, DiagnosticId, DiagnosticKind, DiagnosticLabel,
    DiagnosticLabelKind, DiagnosticNameKind, DiagnosticNote, DiagnosticNoteKind, DiagnosticResult, DiagnosticSnippet,
    SeverityKind,
};
use bray_source::SourceSpan;
use bray_symbols::{AccessPathRoot, BorrowKind, MemberLookupResult, SymbolOrdinal};
use bray_syntax::{
    AccessExpressionSyntax, BorrowsClauseSyntax, CallOperationSyntax, DependencyEntrySyntax,
    ElementIndexOperationSyntax, EnsuresClauseSyntax, ExpressionSyntax, MemberAccessOperationSyntax,
    ParameterListSyntax, SliceIndexOperationSyntax, SourceSyntaxNode, SyntaxKind, SyntaxNodeView, SyntaxWalkControl,
    TargetSelectionOperationSyntax, WritesClauseSyntax, walk_direct_child_nodes,
};

use crate::lookup::{NameReference, lookup_diagnostic};

/// What the `borrows(...)` and `writes(...)` clauses of a declaration name, with nothing for a clause that it lacks, and
/// the `isolated(...)` postconditions of its `ensures(...)` clauses.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct AccessPathClauses {
    /// The storage that the result can keep borrowed. The steps after each root are resolved once the types of the
    /// parameters are known.
    pub borrows: Option<Arc<[ClausePath]>>,
    /// The storage that a call can change.
    pub writes: Option<Arc<[ClausePath]>>,
    /// Each `isolated(storage = ..., from = ...)` postcondition, as the storage and the path that it is isolated from.
    pub isolated: Arc<[(ClausePath, ClausePath)]>,
}

/// An entry of a clause whose steps still need the types of the parameters.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ClausePath {
    root: AccessPathRoot,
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
        Diagnostic::new(
            DiagnosticId::new(self.span.range().start().bytes()),
            DiagnosticKind::BindingUnresolvedName,
            SeverityKind::Error,
        )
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
    pub const fn root(&self) -> AccessPathRoot {
        self.root
    }

    /// Returns the steps after the root, in source order.
    pub fn steps(&self) -> &[ClauseStep] {
        &self.steps
    }

    /// Returns the kind of the borrow that the entry writes, or none for an entry that names the value of the path.
    pub const fn borrow(&self) -> Option<BorrowKind> {
        self.borrow
    }

    /// Returns where the source writes the entry.
    pub const fn span(&self) -> SourceSpan {
        self.span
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
        Diagnostic::new(DiagnosticId::new(self.span.range().start().bytes()), kind, SeverityKind::Error)
            .with_primary_span(self.span)
            .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::InvalidDeclaration, self.span))
            .with_arg(DiagnosticArg::spelling(
                DiagnosticArgName::ReferencedName,
                self.spelling.clone(),
            ))
            .with_note(DiagnosticNote::new(note))
    }

    /// Whether what another entry names lies within what this one names, as [`AccessPath::covers`] says.
    ///
    /// [`AccessPath::covers`]: bray_symbols::AccessPath::covers
    fn covers(&self, other: &Self) -> bool {
        self.root == other.root
            && <bray_symbols::AccessPath>::covers_kind(self.borrow, other.borrow)
            && self.steps.len() <= other.steps.len()
            && self.steps.iter().zip(&other.steps).all(|(step, other)| match (step, other) {
                (ClauseStep::Field(step), ClauseStep::Field(other)) => step.name == other.name,
                (ClauseStep::TupleElement(step), ClauseStep::TupleElement(other)) => step == other,
                (ClauseStep::Target(_), ClauseStep::Target(_))
                | (ClauseStep::Element(_), ClauseStep::Element(_))
                | (ClauseStep::Range(..), ClauseStep::Range(..)) => true,
                _ => false,
            })
    }
}

/// Binds the unconditional `borrows(...)` and `writes(...)` clauses of a declaration.
///
/// Every clause sets a limit, so only what all clauses of one kind name is left.
pub fn bind_access_path_clauses(
    declaration: SyntaxNodeView<'_>,
    has_receiver: bool,
    is_constant: bool,
    parameters: &ParameterListSyntax,
) -> DiagnosticResult<AccessPathClauses> {
    let mut diagnostics = DiagnosticBag::new();
    let mut borrows = None;
    let mut writes = None;
    let mut isolated = Vec::new();

    walk_direct_child_nodes(&declaration, |child| {
        let mut bind = |paths: &mut dyn Iterator<Item = (AccessExpressionSyntax, Option<BorrowKind>)>,
                        is_write,
                        named: &mut Option<Vec<ClausePath>>| {
            let entries = distinct(paths.filter_map(|(path, borrow)| {
                let entry = bind_entry(&path, has_receiver, parameters, is_write, is_constant, &mut diagnostics)?;

                Some(ClausePath { borrow, ..entry })
            }));

            *named = Some(match named.take() {
                Some(named) => within_both(&named, &entries),
                None => entries,
            });
        };

        if let Some(clause) = child.cast::<BorrowsClauseSyntax>() {
            let mut entries = clause.entries().map(|entry| (entry.access_path(), entry_borrow(&entry)));

            bind(&mut entries, false, &mut borrows);
        } else if let Some(clause) = child.cast::<WritesClauseSyntax>() {
            bind(&mut clause.access_paths().map(|path| (path, None)), true, &mut writes);
        } else if let Some(clause) = child.cast::<EnsuresClauseSyntax>() {
            for expression in clause.expressions() {
                if let Some(call) = isolation_call(&expression) {
                    isolated.extend(bind_isolation(&expression, &call, has_receiver, parameters, &mut diagnostics));
                }
            }
        }

        SyntaxWalkControl::SkipChildren
    });

    DiagnosticResult::new(
        AccessPathClauses {
            borrows: borrows.map(Into::into),
            writes: writes.map(Into::into),
            isolated: isolated.into(),
        },
        diagnostics,
    )
}

/// Returns whether a predicate expression is a call of the built-in storage predicate `isolated`. Its arguments are
/// access paths, so the declaration's clauses bind it, not the predicate expressions.
pub fn is_isolation(expression: &ExpressionSyntax) -> bool {
    isolation_call(expression).is_some()
}

/// Returns the call operation of a call of `isolated`.
fn isolation_call(expression: &ExpressionSyntax) -> Option<CallOperationSyntax> {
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
            Some(path) => *slot = bind_entry(&path, has_receiver, parameters, is_from, false, diagnostics),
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

/// Returns the entries that name what lies within the storage that both lists name.
/// Returns the kind of the borrow that an entry of a `borrows(...)` clause writes.
fn entry_borrow(entry: &DependencyEntrySyntax) -> Option<BorrowKind> {
    entry.ampersand_token().map(|_| match entry.mut_keyword() {
        Some(_) => BorrowKind::Mutable,
        None => BorrowKind::Shared,
    })
}

fn within_both(first: &[ClausePath], second: &[ClausePath]) -> Vec<ClausePath> {
    let within = |entry: &&ClausePath, other: &[ClausePath]| other.iter().any(|other| other.covers(entry));

    distinct(
        first
            .iter()
            .filter(|entry| within(entry, second))
            .chain(second.iter().filter(|entry| within(entry, first)))
            .cloned(),
    )
}

/// Returns the entries without those that repeat an earlier one.
fn distinct(entries: impl Iterator<Item = ClausePath>) -> Vec<ClausePath> {
    let mut kept = Vec::<ClausePath>::new();

    for entry in entries {
        if !kept.iter().any(|other| other.covers(&entry) && entry.covers(other)) {
            kept.push(entry);
        }
    }

    kept
}

fn bind_entry(
    path: &AccessExpressionSyntax,
    has_receiver: bool,
    parameters: &ParameterListSyntax,
    is_write: bool,
    is_constant: bool,
    diagnostics: &mut DiagnosticBag,
) -> Option<ClausePath> {
    let source = path.source();

    let (root, entry) = if let Some(token) = path.self_token() {
        (token, has_receiver.then_some(AccessPathRoot::Receiver))
    } else {
        // The parser reports a path without a root.
        let token = path.identifier_token()?;
        let name = token.text(source.text());

        let position = parameters
            .parameters()
            .position(|parameter| parameter.identifier_token().text(parameter.source().text()) == name);

        let root = position
            .map(|position| AccessPathRoot::Parameter(ordinal(position)))
            .or_else(|| (is_write && name == Some("external")).then_some(AccessPathRoot::External));

        (token, root)
    };

    let span = SourceSpan::new(source.source_id(), path.range());
    let spelling = DiagnosticSnippet::from_source(source, path.range());

    let Some(entry) = entry else {
        let reference = NameReference::new(root.text(source.text()).unwrap_or_default(), source, root.range());

        diagnostics.add(
            lookup_diagnostic(&reference, DiagnosticNameKind::Value, &MemberLookupResult::<(), ()>::NotFound)
                .expect("a name that isn't found has a diagnostic"),
        );

        return None;
    };

    let steps = clause_steps(path, has_receiver, parameters, diagnostics);

    match (entry, steps) {
        (AccessPathRoot::External, Ok(steps)) if steps.is_empty() && is_constant => {
            diagnostics.add(constant_external_write(SourceSpan::new(source.source_id(), root.range())));

            None
        }
        // `external` names storage outside the program, which has no parts.
        (AccessPathRoot::External, Ok(steps)) if !steps.is_empty() => {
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
        return bind_entry(&path, has_receiver, parameters, false, false, diagnostics)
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
    Diagnostic::new(
        DiagnosticId::new(span.range().start().bytes()),
        DiagnosticKind::CheckingAccessPathClauseUnsupported,
        SeverityKind::Error,
    )
    .with_primary_span(span)
    .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::InvalidDeclaration, span))
    .with_arg(DiagnosticArg::spelling(DiagnosticArgName::ReferencedName, spelling))
}

fn constant_external_write(entry: SourceSpan) -> Diagnostic {
    Diagnostic::new(
        DiagnosticId::new(entry.start().bytes()),
        DiagnosticKind::CheckingConstantWritesExternal,
        SeverityKind::Error,
    )
    .with_primary_span(entry)
    .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::ConstantExternalWrite, entry))
    .with_note(DiagnosticNote::new(DiagnosticNoteKind::RemoveExternalWrite))
}
