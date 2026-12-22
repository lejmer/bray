use std::collections::HashMap;
use std::sync::Arc;

use bray_bound_tree::{BoundExpressionId, BoundReferenceTarget, BoundUnitKey};
use bray_declarations::{DeclarationId, DeclarationRecord, DeclarationTable, SyntaxAnchor};
use bray_source::{SourceId, TextRange, TextSize};
use bray_syntax::{SyntaxKind, SyntaxWalkControl, SyntaxWalkEvent, walk_syntax_node};

use super::lookup::{BoundUnitResult, SemanticAvailability, SyntaxContainers, expression_containers};
use crate::compilation::state::Compilation;
use crate::fact::{CancellationToken, FactQueryError, QueryPriority};

/// What an identifier in source text stands for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum IdentifierMeaning {
    /// The identifier names or declares this symbol.
    Symbol(BoundReferenceTarget),
    /// The identifier has no symbol of its own. This is the innermost declaration that contains it.
    Declaration(DeclarationId),
    /// Neither a symbol nor a declaration is known for the identifier.
    Unknown,
}

/// The parts of one bound unit that locate syntax in it.
struct UnitContainers {
    bound: BoundUnitResult,
    expressions: SyntaxContainers<BoundExpressionId>,
    nested: SyntaxContainers<BoundUnitKey>,
}

impl Compilation {
    /// Returns the meaning of every identifier that overlaps `range` in one source, with the position of each
    /// identifier, in source order.
    ///
    /// Each meaning is what [`Compilation::symbol_at`] and then [`Compilation::declaration_at`] answer for the
    /// identifier. This query visits the range once, so prefer it when more than a few identifiers are needed. It
    /// checks only the bodies that the range touches.
    pub fn identifier_meanings(
        &self,
        source_id: SourceId,
        range: TextRange,
        cancellation: &CancellationToken,
        priority: QueryPriority,
    ) -> Result<Vec<(TextSize, IdentifierMeaning)>, FactQueryError> {
        self.run_semantic_query(cancellation, priority, || {
            let identifiers = self.identifier_syntax(source_id, range);
            let symbols = self.symbol_graph()?;
            let product_declarations = self.product_source_graph()?.declarations();
            let mut declared = HashMap::new();

            for declaration in declarations_in_source(product_declarations, source_id) {
                declared.entry(declaration.syntax_anchor()).or_insert(declaration.id());
            }

            let declarations = SyntaxContainers::new(
                declarations_in_source(self.declaration_table(), source_id)
                    .map(|declaration| (declaration.syntax_anchor(), declaration.id())),
            );

            let units = self.declared_unit_containers(source_id)?;
            let mut opened_units = HashMap::new();
            let mut meanings = Vec::with_capacity(identifiers.len());

            for (position, syntax) in identifiers {
                cancellation.check()?;

                let symbol = match declared.get(&syntax) {
                    Some(declaration) => {
                        symbols.symbol_for_declaration(*declaration).map(BoundReferenceTarget::Surface)
                    }
                    None => match units.innermost(syntax) {
                        Some(unit) => self.symbol_in_unit(unit, syntax, &mut opened_units, cancellation)?,
                        None => None,
                    },
                };

                let meaning = match symbol {
                    Some(symbol) => IdentifierMeaning::Symbol(symbol),
                    None => declarations
                        .innermost(syntax)
                        .map_or(IdentifierMeaning::Unknown, |declaration| {
                            IdentifierMeaning::Declaration(*declaration)
                        }),
                };

                meanings.push((position, meaning));
            }

            Ok(meanings)
        })
    }

    /// Returns the position of every identifier that overlaps `range` with the innermost node that holds it.
    fn identifier_syntax(&self, source_id: SourceId, range: TextRange) -> Vec<(TextSize, SyntaxAnchor)> {
        let Some(syntax) = self.source_unit_syntax(source_id) else {
            return Vec::new();
        };

        let mut identifiers = Vec::new();
        let mut nodes = Vec::new();

        walk_syntax_node(syntax.source_unit(), |event| {
            match event {
                SyntaxWalkEvent::EnterNode(node) => {
                    // The walk still reports the end of a node whose children it skips.
                    nodes.push(SyntaxAnchor::from_node(&node));

                    if !node.full_range().overlaps(range) {
                        return SyntaxWalkControl::SkipChildren;
                    }
                }
                SyntaxWalkEvent::ExitNode(_) => {
                    nodes.pop();
                }
                SyntaxWalkEvent::Token(token) => {
                    if token.kind() == SyntaxKind::IdentifierToken
                        && !token.is_missing()
                        && token.range().overlaps(range)
                        && let Some(node) = nodes.last()
                    {
                        identifiers.push((token.range().start(), *node));
                    }
                }
            }

            SyntaxWalkControl::Continue
        });

        identifiers
    }

    fn declared_unit_containers(&self, source_id: SourceId) -> Result<SyntaxContainers<BoundUnitKey>, FactQueryError> {
        if !self.admits_semantic_analysis() {
            return Ok(SyntaxContainers::new([]));
        }

        let keys = self.declared_unit_keys()?.iter().filter_map(|key| {
            let syntax = key.source().syntax();

            // The index retains Arc-backed unit identities after the query result is dropped.
            (syntax.source_id() == source_id).then(|| (syntax, key.clone()))
        });

        Ok(SyntaxContainers::new(keys))
    }

    /// Returns the symbol that `syntax` names inside `unit` or the innermost unit nested in it.
    fn symbol_in_unit(
        &self,
        unit: &BoundUnitKey,
        syntax: SyntaxAnchor,
        opened: &mut HashMap<BoundUnitKey, UnitContainers>,
        cancellation: &CancellationToken,
    ) -> Result<Option<BoundReferenceTarget>, FactQueryError> {
        // Each lookup owns the Arc-backed identity of the unit it reached.
        let mut key = unit.clone();

        loop {
            if !opened.contains_key(&key) {
                opened.insert(key.clone(), self.unit_containers(&key, cancellation)?);
            }

            let unit = &opened[&key];

            let Some(nested) = unit.nested.innermost(syntax) else {
                let symbol = match unit.expressions.innermost(syntax) {
                    Some(expression) => {
                        self.expression_symbol(unit.bound.value(), *expression, syntax, cancellation)?
                    }
                    None => {
                        let local = unit.bound.value().local_symbols().symbol_for_syntax(syntax);

                        return Ok(local.map(BoundReferenceTarget::Local));
                    }
                };

                return Ok(match symbol {
                    SemanticAvailability::Available(symbol) | SemanticAvailability::Recovered(Some(symbol)) => {
                        Some(symbol)
                    }
                    SemanticAvailability::Recovered(None) | SemanticAvailability::Unavailable => None,
                });
            };

            key = nested.clone();
        }
    }

    fn unit_containers(
        &self,
        key: &BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<UnitContainers, FactQueryError> {
        // The result and the query request share the Arc-backed unit identity.
        let published = self.bound_unit_with_cancellation(key.clone(), cancellation)?;
        let bound = Arc::clone(published.result());

        Ok(UnitContainers {
            expressions: expression_containers(bound.value()),
            nested: SyntaxContainers::new(
                bound
                    .value()
                    .nested_units()
                    .iter()
                    .map(|nested| (nested.source().syntax(), nested.clone())),
            ),
            bound,
        })
    }
}

fn declarations_in_source(
    declarations: &DeclarationTable,
    source_id: SourceId,
) -> impl Iterator<Item = &DeclarationRecord> {
    declarations
        .declarations()
        .iter()
        .filter(move |declaration| declaration.source_id() == source_id)
}

#[cfg(test)]
mod tests {
    use bray_source::SourceId;
    use bray_syntax::SyntaxKind;

    use super::IdentifierMeaning;
    use crate::SemanticAvailability;
    use crate::fact::{CancellationToken, QueryPriority};
    use crate::test_support::compilation;

    #[test]
    fn identifier_meanings_match_the_position_queries() {
        assert_matches_position_queries(
            r#"
            module app;

            struct Point
            {
                x: i32;
                y: i32;
            }

            union Shape
            {
                Dot(center: Point);
                Empty;
            }

            impl Point
            {
                func sum() -> i32
                {
                    return self.x + self.y;
                }
            }

            func identity<T>(pos value: T) -> T
            {
                return value;
            }

            func main()
            {
                let point: Point = Point { x = 1, y = 2 };
                let shape: Shape = Shape.Dot(center = point);
                let double: func(pos value: i32) -> i32 = func(pos value: i32) -> i32 { return value + value; };

                match shape
                {
                    .Dot(center) => { _ = double(app.identity<i32>(center.sum())); }
                    .Empty => {}
                }
            }
            "#,
        );
    }

    #[test]
    fn identifier_meanings_match_the_position_queries_in_unfinished_source() {
        assert_matches_position_queries(
            r#"
            module app;

            func first(pos value: i32
            {
                let other: i32 = value.
                missing(valu
            }

            func second() { first(; }
            "#,
        );
    }

    fn assert_matches_position_queries(text: &str) {
        let compilation = compilation(text);
        let cancellation = CancellationToken::new();
        let source = SourceId::new(0);

        let everything = compilation
            .source(source)
            .unwrap_or_else(|| panic!("test source must exist"))
            .full_range();

        let meanings = compilation
            .identifier_meanings(source, everything, &cancellation, QueryPriority::Interactive)
            .unwrap_or_else(|error| panic!("identifier meanings must be available: {error:?}"));

        let syntax = compilation
            .source_unit_syntax(source)
            .unwrap_or_else(|| panic!("test source must have syntax"));

        let expected = syntax
            .source_unit()
            .tokens()
            .filter(|token| token.kind() == SyntaxKind::IdentifierToken && !token.is_missing())
            .map(|token| {
                let position = token.range().start();

                let symbol = compilation
                    .symbol_at(source, position, &cancellation, QueryPriority::Interactive)
                    .unwrap_or_else(|error| panic!("symbol query must complete: {error:?}"));

                let declaration = compilation
                    .declaration_at(source, position, &cancellation, QueryPriority::Interactive)
                    .unwrap_or_else(|error| panic!("declaration query must complete: {error:?}"));

                let meaning = match (value(symbol), value(declaration)) {
                    (Some(symbol), _) => IdentifierMeaning::Symbol(symbol),
                    (None, Some(declaration)) => IdentifierMeaning::Declaration(declaration),
                    (None, None) => IdentifierMeaning::Unknown,
                };

                (position, meaning)
            })
            .collect::<Vec<_>>();

        assert!(!expected.is_empty(), "the test source must contain identifiers");
        assert_eq!(meanings, expected);
    }

    fn value<T>(availability: SemanticAvailability<T>) -> Option<T> {
        match availability {
            SemanticAvailability::Available(value) => Some(value),
            SemanticAvailability::Recovered(value) => value,
            SemanticAvailability::Unavailable => None,
        }
    }
}
