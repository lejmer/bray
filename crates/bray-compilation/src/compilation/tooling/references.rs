use std::collections::BTreeMap;

use bray_bound_tree::{BoundExpression, BoundReferenceTarget, SemanticSelection};
use bray_declarations::SyntaxAnchor;
use bray_source::{SourceId, StableRange, TextSize};
use bray_syntax::{SourceSyntaxNode, SyntaxWalkControl, SyntaxWalkEvent, walk_syntax_node};

use super::lookup::{SemanticAvailability, declaration_for_syntax};
use crate::compilation::state::Compilation;
use crate::fact::{CancellationToken, FactQueryError, QueryPriority};

#[derive(Clone, Debug, Default, Eq, Hash, PartialEq)]
pub(in crate::compilation) struct SourceReferenceIndex {
    pub(in crate::compilation) references: BTreeMap<BoundReferenceTarget, Vec<SyntaxAnchor>>,
}

impl Compilation {
    /// Returns every source occurrence that resolves to the symbol at a position.
    pub fn references_at(
        &self,
        source_id: SourceId,
        position: TextSize,
        cancellation: &CancellationToken,
        priority: QueryPriority,
    ) -> Result<SemanticAvailability<Vec<SyntaxAnchor>>, FactQueryError> {
        let target = match self.symbol_at(source_id, position, cancellation, priority)? {
            SemanticAvailability::Available(target) => target,
            SemanticAvailability::Recovered(Some(target)) => {
                return self
                    .references_to(target, cancellation, priority)
                    .map(|references| SemanticAvailability::Recovered(Some(references)));
            }
            SemanticAvailability::Recovered(None) => {
                return Ok(SemanticAvailability::Recovered(None));
            }
            SemanticAvailability::Unavailable => {
                return Ok(SemanticAvailability::Unavailable);
            }
        };

        self.references_to(target, cancellation, priority)
            .map(SemanticAvailability::Available)
    }

    fn references_to(
        &self,
        target: BoundReferenceTarget,
        cancellation: &CancellationToken,
        priority: QueryPriority,
    ) -> Result<Vec<SyntaxAnchor>, FactQueryError> {
        self.run_semantic_query(cancellation, priority, || {
            let mut references = Vec::new();

            for source in self.sources() {
                cancellation.check()?;

                if let Some(index) = self.source_reference_index(source.source_id(), cancellation, priority)? {
                    references.extend(index.references.get(&target).into_iter().flatten().copied());
                }
            }

            references.sort_by_key(|syntax| {
                (
                    syntax.source_id(),
                    syntax.full_range().start(),
                    syntax.full_range().end(),
                    syntax.syntax_kind(),
                )
            });

            references.dedup_by(|left, right| {
                left.source_id() == right.source_id() && left.full_range() == right.full_range()
            });

            Ok(references)
        })
    }

    pub(in crate::compilation) fn source_reference_index(
        &self,
        source_id: SourceId,
        cancellation: &CancellationToken,
        priority: QueryPriority,
    ) -> Result<Option<&SourceReferenceIndex>, FactQueryError> {
        let Some(index) = source_id.to_index() else {
            return Ok(None);
        };

        let Some(cell) = self.state.source_reference_indexes.get(index) else {
            return Ok(None);
        };

        cell.get_or_compute_with_priority(
            &self.state.fact_runtime,
            crate::fact::CompilationFactKey::SourceReferenceIndex(source_id),
            cancellation,
            priority,
            || self.build_source_reference_index(source_id, cancellation, priority),
        )
        .map(Some)
    }

    pub(super) fn build_source_reference_index(
        &self,
        source_id: SourceId,
        cancellation: &CancellationToken,
        priority: QueryPriority,
    ) -> Result<SourceReferenceIndex, FactQueryError> {
        let graph = self.symbol_graph()?;
        let declarations = self.product_source_graph()?.declarations();
        let mut references = BTreeMap::<BoundReferenceTarget, Vec<SyntaxAnchor>>::new();

        for declaration in declarations
            .declarations()
            .iter()
            .filter(|declaration| declaration.source_id() == source_id)
        {
            cancellation.check()?;

            let Some(symbol) = graph.symbol_for_declaration(declaration.id()) else {
                continue;
            };

            push_reference(
                &mut references,
                BoundReferenceTarget::Surface(symbol),
                declaration.syntax_anchor(),
            );
        }

        for bound in self.bound_units_for_source(source_id, cancellation, priority)? {
            cancellation.check()?;

            let unit = bound.value();

            for symbol in unit
                .local_symbols()
                .bindings()
                .iter()
                .map(|symbol| symbol.id().into())
                .chain(unit.local_symbols().constants().iter().map(|symbol| symbol.id().into()))
                .chain(
                    unit.local_symbols()
                        .anonymous_callables()
                        .iter()
                        .map(|symbol| symbol.id().into()),
                )
                .chain(
                    unit.local_symbols()
                        .anonymous_parameters()
                        .iter()
                        .map(|symbol| symbol.id().into()),
                )
                .chain(
                    unit.local_symbols()
                        .postcondition_results()
                        .iter()
                        .map(|symbol| symbol.id().into()),
                )
            {
                let Some(syntax) = unit.local_symbols().syntax_anchor(symbol) else {
                    continue;
                };

                push_reference(&mut references, BoundReferenceTarget::Local(symbol), syntax);
            }

            let has_checked_references = unit.tree().expressions().any(|(_, expression)| {
                matches!(
                    expression,
                    BoundExpression::PatternReference(_)
                        | BoundExpression::MemberAccess(_)
                        | BoundExpression::StructConstruction(_)
                        | BoundExpression::UnqualifiedVariant(_)
                )
            });

            let expressions = if has_checked_references {
                Some(self.expression_semantics_with_cancellation(unit.key().clone(), cancellation)?)
            } else {
                None
            };

            for (expression_id, expression) in unit.tree().expressions() {
                cancellation.check()?;

                let target = match expression {
                    BoundExpression::Name(reference) => Some(reference.target().declared()),
                    BoundExpression::PatternReference(_) => expressions
                        .as_ref()
                        .and_then(|expressions| expressions.result().value().selections().expression(expression_id))
                        .and_then(|selection| match selection {
                            SemanticSelection::Reference(target) => Some(*target),
                            _ => None,
                        }),
                    BoundExpression::MemberAccess(_) | BoundExpression::TraitQualifiedMember(_) => expressions
                        .as_ref()
                        .and_then(|expressions| expressions.result().value().selections().expression(expression_id))
                        .and_then(|selection| match selection {
                            SemanticSelection::CallableReference(reference) => {
                                Some(BoundReferenceTarget::Surface(reference.callable().definition().symbol()))
                            }
                            _ => None,
                        }),
                    _ => None,
                };

                let reference = self.reference_anchor(expression);

                if let Some(target) = target {
                    push_reference(&mut references, target, reference);
                }

                if let Some(selection) = expressions
                    .as_ref()
                    .and_then(|expressions| expressions.result().value().selections().expression(expression_id))
                {
                    index_selection_references(&mut references, reference, selection);
                }
            }

            if unit.tree().patterns().any(|(_, pattern)| {
                pattern.is_contextual_name()
                    || pattern.target().is_some()
                    || matches!(
                        pattern.kind(),
                        bray_bound_tree::BoundPatternKind::Product | bray_bound_tree::BoundPatternKind::Variant
                    )
            }) {
                // Pattern publication retains its Arc-backed unit key independently of this index.
                let patterns = self.patterns_with_cancellation(unit.key().clone(), cancellation)?;

                let checked = patterns.result().value();

                let targets = checked.patterns().iter().filter_map(|pattern| match pattern.target() {
                    Some(bray_bound_tree::BoundPatternTarget::Surface(target)) => Some((pattern.pattern(), target)),
                    _ => None,
                });

                for (pattern, target) in targets.chain(checked.member_references().iter().copied()) {
                    cancellation.check()?;

                    let anchor = unit
                        .tree()
                        .pattern(pattern)
                        .expect("checked pattern belongs to bound unit")
                        .origin()
                        .source_anchor();

                    push_reference(&mut references, BoundReferenceTarget::Surface(target), anchor);
                }
            }
        }

        self.index_source_paths(source_id, cancellation, &mut references)?;

        for anchors in references.values_mut() {
            anchors.sort_by_key(reference_sort_key);
            anchors.dedup();
        }

        Ok(SourceReferenceIndex { references })
    }

    /// Locates a reference at its own syntax. An expression origin reports the whole expression,
    /// such as `app.identity<bool>`, so a name or member reference is anchored at the node its
    /// origin names. A call keeps the whole call, because its node is only the argument list.
    fn reference_anchor(&self, expression: &BoundExpression) -> SyntaxAnchor {
        let origin = expression.origin().source_anchor();

        if matches!(expression, BoundExpression::Call(_) | BoundExpression::ErrorCall(_)) {
            return origin;
        }

        let node = self
            .syntax_tree()
            .find_node(
                origin.source_id(),
                origin.syntax_kind(),
                origin.full_range(),
                origin.is_recovered(),
            )
            .expect("a bound reference retains its source syntax");

        SyntaxAnchor::from_node(&node)
    }

    fn index_source_paths(
        &self,
        source_id: SourceId,
        cancellation: &CancellationToken,
        references: &mut BTreeMap<BoundReferenceTarget, Vec<SyntaxAnchor>>,
    ) -> Result<(), FactQueryError> {
        let syntax = self
            .source_unit_syntax(source_id)
            .unwrap_or_else(|| panic!("indexed {source_id:?} has no syntax"));

        let declarations = self.product_source_graph()?.declarations();
        let symbols = self.symbol_graph()?;
        let binder = self.binding_context(cancellation)?;
        let mut paths = Vec::new();

        walk_syntax_node(syntax.source_unit(), |event| {
            if let SyntaxWalkEvent::EnterNode(node) = event
                && let Some(path) = node.cast::<bray_syntax::PathSyntax>()
                && !path.is_recovered()
                && let Some(declaration) = declaration_for_syntax(declarations, SyntaxAnchor::from_node(&path))
                && !matches!(
                    declaration.kind(),
                    bray_declarations::DeclarationKind::Module | bray_declarations::DeclarationKind::Using
                )
            {
                paths.push((declaration, path));
            }

            SyntaxWalkControl::Continue
        });

        for (declaration, path) in paths {
            cancellation.check()?;

            let module = self.source_module_for_declaration(symbols, declaration)?;
            let owner = symbols.symbol_for_declaration(declaration.id()).unwrap_or(module.id().into());
            let source = SyntaxAnchor::from_node(&path);
            let tokens = path.tokens().collect::<Vec<_>>();

            let binding = crate::compilation::binder::type_binder(&binder, owner)
                .and_then(|binder| binder.bind_surface_path(&path))
                .map_err(crate::compilation::binder::binding_query_error)?;

            if let bray_symbols::MemberLookupResult::Found(target) = binding {
                push_reference(references, BoundReferenceTarget::Surface(target), source);

                // A single name is already resolved in the full lexical type scope.
                if tokens.len() == 1 {
                    continue;
                }
            }

            // Preserve the written namespace even when the final target is re-exported.
            // Prefix syntax shares the original immutable source and token storage.
            for length in (1..=tokens.len()).step_by(2) {
                let mut prefix = bray_syntax::PathSyntax::builder(path.source().clone());

                for token in &tokens[..length] {
                    match token.kind() {
                        bray_syntax::SyntaxKind::IdentifierToken => prefix.push_identifier_token(token.clone()),
                        bray_syntax::SyntaxKind::DotToken => prefix.push_dot_token(token.clone()),
                        _ => unreachable!("path syntax contains only identifiers and dots"),
                    }
                }

                let binding = binder
                    .bind_surface_path(module.id(), &prefix.build(), bray_binder::NameAccess::Internal)
                    .map_err(crate::compilation::binder::binding_query_error)?;

                if let bray_symbols::MemberLookupResult::Found(target) = binding.value() {
                    push_reference(references, BoundReferenceTarget::Surface(*target), source);

                    break;
                }
            }
        }

        Ok(())
    }
}

fn index_selection_references(
    references: &mut BTreeMap<BoundReferenceTarget, Vec<SyntaxAnchor>>,
    source: SyntaxAnchor,
    selection: &SemanticSelection,
) {
    match selection {
        SemanticSelection::Operation(bray_bound_tree::SelectedOperation::Member(member)) => {
            push_reference(references, BoundReferenceTarget::Surface(member.member()), source);
        }
        SemanticSelection::Operation(bray_bound_tree::SelectedOperation::Construction(construction)) => {
            let target = match construction.target() {
                bray_bound_tree::ConstructionTarget::Struct(target) => target.into(),
                bray_bound_tree::ConstructionTarget::UnionVariant(target) => target.into(),
                bray_bound_tree::ConstructionTarget::TypeForm { .. } => return,
            };

            push_reference(references, BoundReferenceTarget::Surface(target), source);

            for input in construction.inputs() {
                if let bray_bound_tree::SelectedConstructionInput::Explicit { input, .. } = input {
                    push_reference(references, BoundReferenceTarget::Surface(input.symbol()), source);
                }
            }
        }
        _ => {}
    }
}

fn push_reference(
    references: &mut BTreeMap<BoundReferenceTarget, Vec<SyntaxAnchor>>,
    target: BoundReferenceTarget,
    anchor: SyntaxAnchor,
) {
    references.entry(target).or_default().push(anchor);
}

fn reference_sort_key(reference: &SyntaxAnchor) -> (SourceId, StableRange, bray_syntax::SyntaxKind) {
    (reference.source_id(), reference.full_range(), reference.syntax_kind())
}
