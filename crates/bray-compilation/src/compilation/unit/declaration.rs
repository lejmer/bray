use std::collections::BTreeMap;

use bray_bound_tree::{BoundUnitKey, BoundUnitKind};
use bray_declarations::{DeclarationKind, DeclarationRecord, SyntaxAnchor};
use bray_source::{SourceId, SourceSnapshot};
use bray_symbols::{AnySymbolId, PredicateDefinitionSymbolId, SymbolGraph, SymbolKey};
use bray_syntax::{
    LambdaExpressionSyntax, SyntaxCast, SyntaxKind, SyntaxWalkControl, SyntaxWalkEvent, walk_source_unit,
};

use super::syntax_index::{ClauseSource, SemanticSyntaxIndex, is_clause};
use crate::compilation::{
    Compilation, SemanticDataKind, SemanticQueryContext, SemanticQueryFailure, SemanticQueryViolation,
};
use crate::fact::{CompilationFactKey, FactCell, FactQueryError};

/// The units that the surface of one source declares. An edit inside a body keeps them.
#[derive(Hash)]
pub(in crate::compilation) struct DeclaredUnitIndex {
    keys: Box<[BoundUnitKey]>,
    primary: BTreeMap<(SymbolKey, BoundUnitKind), BoundUnitKey>,
}

impl DeclaredUnitIndex {
    fn new(keys: Vec<BoundUnitKey>) -> Result<Self, FactQueryError> {
        let mut primary = BTreeMap::new();

        for key in &keys {
            if !matches!(
                key.kind(),
                BoundUnitKind::CallableBody
                    | BoundUnitKind::ConstantTemplate
                    | BoundUnitKind::PredicateDefinition
                    | BoundUnitKind::RuntimeDefault
            ) {
                continue;
            }

            // The lookup index shares stable identities with the ordered unit inventory.
            let identity = (key.declared_owner().clone(), key.kind());

            if primary.insert(identity, key.clone()).is_some() {
                return Err(SemanticQueryFailure::contract(
                    SemanticQueryContext::Unit(key.clone()),
                    SemanticQueryViolation::CountMismatch {
                        data: SemanticDataKind::BoundUnit,
                        expected: 1,
                        actual: 2,
                    },
                )
                .into());
            }
        }

        Ok(Self { keys: keys.into_boxed_slice(), primary })
    }
}

/// The parts of one source that an edit inside a body can change.
#[derive(Hash)]
pub(in crate::compilation) struct SourceBodies {
    /// The units of the clauses in the bodies. A lambda there can have clauses of its own.
    units: Box<[BoundUnitKey]>,
    /// The trusted lambdas of the whole source, also of contributions that the product leaves out.
    trusted_lambdas: Box<[SyntaxAnchor]>,
}

impl Compilation {
    /// Returns every unit of the product in source order.
    pub(in crate::compilation) fn declared_unit_keys(&self) -> Result<Vec<BoundUnitKey>, FactQueryError> {
        let sources = self.sources().iter().map(SourceSnapshot::source_id).collect::<Vec<_>>();

        let units = self
            .map_queries(sources.len(), |index| self.source_unit_keys(sources[index]))
            .into_iter()
            .collect::<Result<Vec<_>, _>>()?;

        Ok(units.concat())
    }

    /// Returns the units of one source: the ones of its surface and then the ones in its bodies. Generated sources have
    /// none.
    pub(in crate::compilation) fn source_unit_keys(
        &self,
        source_id: SourceId,
    ) -> Result<Vec<BoundUnitKey>, FactQueryError> {
        if self.sources().get(source_id).is_none() {
            return Ok(Vec::new());
        }

        // The list shares the Arc-backed keys of the lists that it joins.
        Ok([
            &*self.declared_units(source_id)?.keys,
            &*self.source_bodies(source_id)?.units,
        ]
        .concat())
    }

    fn declared_units(&self, source_id: SourceId) -> Result<&DeclaredUnitIndex, FactQueryError> {
        self.evaluate_query(
            CompilationFactKey::DeclaredUnits(source_id),
            source_cell(&self.state.declared_units, source_id),
            || DeclaredUnitIndex::new(self.compute_declared_unit_keys(source_id)?),
        )
        .as_ref()
        .map_err(Clone::clone)
    }

    /// Returns the trusted lambdas of one source in source order.
    pub(in crate::compilation) fn trusted_lambdas(
        &self,
        source_id: SourceId,
    ) -> Result<&[SyntaxAnchor], FactQueryError> {
        Ok(&self.source_bodies(source_id)?.trusted_lambdas)
    }

    fn source_bodies(&self, source_id: SourceId) -> Result<&SourceBodies, FactQueryError> {
        let cell = source_cell(&self.state.source_bodies, source_id);

        self.evaluate_query(CompilationFactKey::SourceBodies(source_id), cell, || {
            let source = self.source_unit_syntax(source_id).expect("a loaded source has syntax");
            let mut trusted_lambdas = Vec::new();
            let mut has_clauses = false;

            walk_source_unit(source.source_unit(), |event| {
                if let SyntaxWalkEvent::EnterNode(node) = event {
                    if let Some(lambda) = LambdaExpressionSyntax::cast_from(node)
                        && lambda.callable_modifiers().trusted_token().is_some()
                    {
                        trusted_lambdas.push(SyntaxAnchor::from_node(&node));
                    }

                    has_clauses |= is_clause(node.kind()) && SyntaxAnchor::from_node(&node).body_region().is_some();
                }

                SyntaxWalkControl::Continue
            });

            // Few bodies have clauses, and only those need the index of the whole source.
            if !has_clauses {
                return Ok(SourceBodies {
                    units: Box::default(),
                    trusted_lambdas: trusted_lambdas.into_boxed_slice(),
                });
            }

            let symbols = self.symbol_graph()?;
            let declarations = self.product_source_graph()?.declarations().source_declarations(source_id);
            let chunk = self.declaration_chunk(source_id).expect("a loaded source has declarations");
            let syntax = SemanticSyntaxIndex::new(source.source_unit(), chunk.chunk());
            let mut keys = Vec::new();

            for declaration in declarations {
                let clauses = syntax
                    .clauses(declaration.syntax_anchor())
                    .iter()
                    .filter(|clause| clause.anchor().body_region().is_some())
                    .collect::<Vec<_>>();

                if clauses.is_empty() {
                    continue;
                }

                let Some(owner) = symbols
                    .symbol_for_declaration(declaration.id())
                    .and_then(|symbol| symbols.symbol_key(symbol))
                else {
                    continue;
                };

                self.push_clause_keys(&mut keys, owner, clauses, &syntax)?;
            }

            Ok(SourceBodies {
                units: keys.into_boxed_slice(),
                trusted_lambdas: trusted_lambdas.into_boxed_slice(),
            })
        })
        .as_ref()
        .map_err(Clone::clone)
    }

    pub(in crate::compilation) fn declared_unit_key(
        &self,
        owner: AnySymbolId,
        kind: BoundUnitKind,
    ) -> Result<Option<BoundUnitKey>, FactQueryError> {
        let symbols = self.symbol_graph()?;

        // A default value has no declaration of its own. It stands in the declaration that contains it.
        let declaration = symbols
            .declaration_syntax_anchor(owner)
            .or_else(|| symbols.declaration_syntax_anchor(symbols.containing_symbol(owner)?));

        let (Some(key), Some(declaration)) = (symbols.symbol_key(owner), declaration) else {
            return Ok(None);
        };

        if declaration.source_id().is_generated() {
            return Ok(None);
        }

        let units = self.declared_units(declaration.source_id())?;

        // Lookup and the returned request share Arc-backed identities with the immutable index.
        Ok(units.primary.get(&(key.clone(), kind)).cloned())
    }

    pub(in crate::compilation) fn predicate_definition_key(
        &self,
        owner: PredicateDefinitionSymbolId,
    ) -> Result<Option<BoundUnitKey>, FactQueryError> {
        self.declared_unit_key(owner.into_any(), BoundUnitKind::PredicateDefinition)
    }

    fn compute_declared_unit_keys(&self, source_id: SourceId) -> Result<Vec<BoundUnitKey>, FactQueryError> {
        let symbols = self.symbol_graph()?;
        let declarations = self.product_source_graph()?.declarations().source_declarations(source_id);

        let [surface] = self
            .surface_syntax(source_id)
            .expect("a loaded source has syntax")
            .source_units()
        else {
            panic!("a surface tree holds one source");
        };

        let chunk = self.declaration_chunk(source_id).expect("a loaded source has declarations");

        let syntax_index = SemanticSyntaxIndex::new(surface, chunk.chunk());

        let mut keys = Vec::new();

        for declaration in declarations {
            let Some(symbol) = symbols.symbol_for_declaration(declaration.id()) else {
                continue;
            };

            // Stable symbol keys are Arc-backed and retained by each bound-unit key.
            let owner = symbols.symbol_key(symbol).cloned().ok_or_else(|| {
                FactQueryError::from(SemanticQueryFailure::contract(
                    SemanticQueryContext::Symbol(symbol),
                    SemanticQueryViolation::Missing(SemanticDataKind::SymbolKey),
                ))
            })?;

            self.push_primary_unit_key(&mut keys, declaration, owner.clone(), &syntax_index)?;

            self.push_surface_unit_keys(&mut keys, declaration, symbol, owner, symbols, &syntax_index)?;
        }

        Ok(keys)
    }

    fn push_primary_unit_key(
        &self,
        keys: &mut Vec<BoundUnitKey>,
        declaration: &DeclarationRecord,
        owner: SymbolKey,
        syntax: &SemanticSyntaxIndex,
    ) -> Result<(), FactQueryError> {
        let anchor = declaration.syntax_anchor();

        if callable_body_kind(declaration.kind()) && syntax.has_callable_body(anchor) {
            let context = SemanticQueryContext::SymbolKey(owner.clone());

            push_key(keys, BoundUnitKey::callable_body(owner, anchor), context)?;

            return Ok(());
        }

        let constructor = match declaration.kind() {
            DeclarationKind::Constant | DeclarationKind::Static | DeclarationKind::TraitConstantMember => {
                BoundUnitKey::constant_template
            }
            DeclarationKind::Predicate | DeclarationKind::TraitPredicateMember => BoundUnitKey::predicate_definition,
            _ => return Ok(()),
        };

        let Some(expression) = syntax.surface_expression(anchor) else {
            return Ok(());
        };

        let context = SemanticQueryContext::SymbolKey(owner.clone());

        push_key(keys, constructor(owner, expression), context)
    }

    fn push_surface_unit_keys(
        &self,
        keys: &mut Vec<BoundUnitKey>,
        declaration: &DeclarationRecord,
        symbol: AnySymbolId,
        owner: SymbolKey,
        symbols: &SymbolGraph,
        syntax: &SemanticSyntaxIndex,
    ) -> Result<(), FactQueryError> {
        if !declaration.surface().constraints().is_empty()
            || declaration
                .surface()
                .contract_clauses()
                .iter()
                .any(|anchor| anchor.syntax_kind() == SyntaxKind::WithClause)
        {
            use bray_binder::SymbolQueryProvider;

            let generic = self
                .binding_context(&self.state.cancellation)?
                .resolve_symbol_query(
                    bray_symbols::SymbolQueryRequest::<bray_symbols::GenericDeclarationTemplateQuery>::new(
                        bray_symbols::GenericOwnerId::try_new(symbol)
                            .expect("static constraints belong to a generic owner"),
                    ),
                )
                .map_err(crate::compilation::binder::binding_query_error)?;

            for constraint in generic.value().constraints() {
                if let bray_symbols::GenericConstraintTemplate::Source { unit, .. } = constraint {
                    push_key(
                        keys,
                        BoundUnitKey::constraint(owner.clone(), *unit),
                        SemanticQueryContext::SymbolKey(owner.clone()),
                    )?;
                }
            }
        }

        self.push_clause_keys(keys, &owner, syntax.clauses(declaration.syntax_anchor()), syntax)?;

        let Some(default) = declaration.surface().runtime_default() else {
            return Ok(());
        };

        let Some(expression) = syntax.surface_expression(default) else {
            return Ok(());
        };

        let provider = symbols.runtime_default_provider(symbol).ok_or_else(|| {
            FactQueryError::from(SemanticQueryFailure::contract(
                SemanticQueryContext::Symbol(symbol),
                SemanticQueryViolation::Missing(SemanticDataKind::RuntimeDefault),
            ))
        })?;

        // Synthesized provider keys are Arc-backed and retained by the runtime-default unit key.
        let provider = symbols.symbol_key(provider).cloned().ok_or_else(|| {
            FactQueryError::from(SemanticQueryFailure::contract(
                SemanticQueryContext::Symbol(provider),
                SemanticQueryViolation::Missing(SemanticDataKind::SymbolKey),
            ))
        })?;

        if default != declaration.syntax_anchor() {
            self.push_clause_keys(keys, &provider, syntax.clauses(default), syntax)?;
        }

        let context = SemanticQueryContext::SymbolKey(provider.clone());

        push_key(keys, BoundUnitKey::runtime_default(provider, expression), context)
    }

    fn push_clause_keys<'clause>(
        &self,
        keys: &mut Vec<BoundUnitKey>,
        owner: &SymbolKey,
        clauses: impl IntoIterator<Item = &'clause ClauseSource>,
        syntax: &SemanticSyntaxIndex,
    ) -> Result<(), FactQueryError> {
        for clause in clauses {
            if syntax.surface_expression(clause.anchor()).is_none() {
                continue;
            }

            let key = match clause.callable() {
                Some(callable) => Some(BoundUnitKey::callable_type_clause(owner.clone(), callable, clause.anchor())),
                None => BoundUnitKey::contract_clause(owner.clone(), clause.anchor()),
            };

            push_key(keys, key, SemanticQueryContext::SymbolKey(owner.clone()))?;
        }

        Ok(())
    }
}

/// Returns the cell of one loaded source.
fn source_cell<T>(cells: &[FactCell<T>], source_id: SourceId) -> &FactCell<T> {
    source_id
        .to_index()
        .and_then(|index| cells.get(index))
        .expect("every loaded source has a cache")
}

fn callable_body_kind(kind: DeclarationKind) -> bool {
    matches!(
        kind,
        DeclarationKind::Function
            | DeclarationKind::TraitCallableMember
            | DeclarationKind::TypeConstructorMember
            | DeclarationKind::FinalizerMember
            | DeclarationKind::DestructorMember
            | DeclarationKind::ScopeEnterMember
            | DeclarationKind::ScopeExitMember
            | DeclarationKind::TypeCallableMember
    )
}

fn push_key(
    keys: &mut Vec<BoundUnitKey>,
    key: Option<BoundUnitKey>,
    context: SemanticQueryContext,
) -> Result<(), FactQueryError> {
    let key = key.ok_or_else(|| {
        FactQueryError::from(SemanticQueryFailure::contract(
            context,
            SemanticQueryViolation::Missing(SemanticDataKind::BoundUnit),
        ))
    })?;

    keys.push(key);

    Ok(())
}

#[cfg(test)]
mod tests {
    use bray_bound_tree::BoundUnitKind;
    use bray_source::SourceId;

    use super::DeclaredUnitIndex;

    use crate::test_support::{compilation, source_input};

    #[test]
    fn mixed_static_clauses_have_one_unit_per_predicate() {
        let compilation = compilation(
            r#"
            module app;

            const func supported<T>() -> bool
            {
                return true;
            }

            func constrained<T>()
                with(T: Copyable, supported<T>())
                requires(true)
            {
            }
        "#,
        );

        let index = compilation
            .declared_units(SourceId::new(0))
            .expect("fixture declarations must bind their units");

        let constraints = index
            .keys
            .iter()
            .filter(|key| key.kind() == BoundUnitKind::Constraint)
            .collect::<Vec<_>>();

        assert_eq!(constraints.len(), 1);

        assert_eq!(constraints[0].source().syntax_kind(), bray_syntax::SyntaxKind::Expression);

        assert_eq!(
            index
                .keys
                .iter()
                .filter(|key| key.kind() == BoundUnitKind::ContractClause)
                .count(),
            1
        );
    }

    #[test]
    fn primary_declaration_lookups_share_one_inventory() {
        let compilation = compilation(
            r#"
        module app;

        static STORED: i32 = 1;

        const FIXED: i32 = 2;

        predicate valid() = true;

        func check(value: i32 = 3)
            requires(true)
            ensures(true) {}
        "#,
        );

        let index = compilation
            .declared_units(SourceId::new(0))
            .expect("fixture declarations must bind their units");

        let symbols = compilation
            .symbol_graph()
            .expect("fixture compilation must build its symbol graph");

        assert_eq!(index.primary.len(), 5);
        assert_eq!(index.keys.len(), 7);

        for key in index.primary.values() {
            let owner = symbols
                .symbol_for_key(key.declared_owner())
                .expect("fixture `symbol_for_key` call must succeed");

            assert_eq!(
                compilation
                    .declared_unit_key(owner, key.kind())
                    .expect("fixture `declared_unit_key` call must succeed"),
                Some(key.clone()),
            );
        }

        let callable = index
            .keys
            .iter()
            .find(|key| key.kind() == BoundUnitKind::CallableBody)
            .expect("fixture lookup must find its expected value");

        let callable_owner = symbols
            .symbol_for_key(callable.declared_owner())
            .expect("fixture `symbol_for_key` call must succeed");

        assert_eq!(
            compilation
                .declared_unit_key(callable_owner, BoundUnitKind::ConstantTemplate,)
                .expect("fixture `declared_unit_key` call must succeed"),
            None
        );

        assert_eq!(
            compilation
                .declared_unit_key(callable_owner, BoundUnitKind::ContractClause,)
                .expect("fixture `declared_unit_key` call must succeed"),
            None
        );

        assert!(std::ptr::eq(
            index,
            compilation
                .declared_units(SourceId::new(0))
                .expect("fixture declarations must bind their units")
        ));

        assert_eq!(
            compilation
                .declared_unit_keys()
                .expect("fixture `declared_unit_keys` call must succeed"),
            *index.keys,
        );
    }

    #[test]
    fn concurrent_discovery_publishes_one_inventory() {
        let compilation = compilation(
            r"module app;

            static STORED: i32 = 1;
            func check() {}",
        );

        let barrier = std::sync::Barrier::new(4);

        std::thread::scope(|scope| {
            let requests = (0..4)
                .map(|_| {
                    let compilation = &compilation;
                    let barrier = &barrier;

                    scope.spawn(move || {
                        barrier.wait();

                        compilation
                            .declared_units(SourceId::new(0))
                            .expect("fixture declarations must bind their units")
                    })
                })
                .collect::<Vec<_>>();

            let inventories = requests
                .into_iter()
                .map(|request| request.join().expect("fixture worker must join successfully"))
                .collect::<Vec<_>>();

            assert!(inventories.iter().all(|index| {
                std::ptr::eq(
                    *index,
                    compilation
                        .declared_units(SourceId::new(0))
                        .expect("fixture declarations must bind their units"),
                )
            }));

            assert_eq!(
                compilation
                    .declared_unit_keys()
                    .expect("fixture `declared_unit_keys` call must succeed")
                    .len(),
                2
            );
        });
    }

    #[test]
    fn declared_inventory_is_reused_only_for_unchanged_sources() {
        const SOURCE: &str = r"module app;

        static STORED: i32 = 1;";

        let previous = compilation(SOURCE);

        let index = previous
            .declared_units(SourceId::new(0))
            .expect("fixture declarations must bind their units");

        let unchanged = previous.updated_sources(vec![source_input(SOURCE, 0)]);

        assert!(std::ptr::eq(
            index,
            unchanged
                .declared_units(SourceId::new(0))
                .expect("fixture declarations must bind their units")
        ));

        let changed = previous.updated_sources(vec![source_input(
            r"module app;

                static REPLACED: i32 = 2;
                func check() {}",
            1,
        )]);

        assert!(changed.state.declared_units[0].get().is_none());

        assert_eq!(
            changed
                .declared_unit_keys()
                .expect("fixture `declared_unit_keys` call must succeed")
                .len(),
            2
        );

        assert_eq!(
            previous
                .declared_unit_keys()
                .expect("fixture `declared_unit_keys` call must succeed")
                .len(),
            1
        );

        assert!(!std::ptr::eq(
            index,
            changed
                .declared_units(SourceId::new(0))
                .expect("fixture declarations must bind their units")
        ));
    }

    #[test]
    fn duplicate_primary_units_retain_the_conflicting_identity() {
        let compilation = compilation(
            r"module app;

        static STORED: i32 = 1;",
        );

        let keys = compilation
            .declared_unit_keys()
            .expect("fixture `declared_unit_keys` call must succeed");

        let key = keys.first().expect("fixture sequence must contain its first item");

        assert_eq!(key.kind(), BoundUnitKind::ConstantTemplate);

        let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            DeclaredUnitIndex::new(vec![key.clone(), key.clone()])
        }))
        .err()
        .expect("compiler invariant must panic");

        let message = bray_testing::panic_payload_text(panic.as_ref());

        assert!(message.contains("CountMismatch"));
        assert!(message.contains("BoundUnit"));
        assert!(message.contains("expected: 1"));
        assert!(message.contains("actual: 2"));
    }
}
