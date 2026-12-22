use std::collections::BTreeMap;

use bray_bound_tree::{BoundUnitKey, BoundUnitKind};
use bray_declarations::{DeclarationKind, DeclarationRecord};
use bray_symbols::{AnySymbolId, PredicateDefinitionSymbolId, SymbolGraph, SymbolKey};
use bray_syntax::SyntaxKind;

use super::syntax_index::{ClauseSource, SemanticSyntaxIndex};
use crate::compilation::{
    Compilation, SemanticDataKind, SemanticQueryContext, SemanticQueryFailure, SemanticQueryViolation,
};
use crate::fact::{CompilationFactKey, FactQueryError};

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

impl Compilation {
    fn declared_units(&self) -> Result<&DeclaredUnitIndex, FactQueryError> {
        self.evaluate_query(CompilationFactKey::DeclaredUnits, &self.state.declared_units, || {
            DeclaredUnitIndex::new(self.compute_declared_unit_keys()?)
        })
        .as_ref()
        .map_err(Clone::clone)
    }

    pub(in crate::compilation) fn declared_unit_keys(&self) -> Result<&[BoundUnitKey], FactQueryError> {
        Ok(&self.declared_units()?.keys)
    }

    pub(in crate::compilation) fn declared_unit_key(
        &self,
        owner: AnySymbolId,
        kind: BoundUnitKind,
    ) -> Result<Option<BoundUnitKey>, FactQueryError> {
        let symbols = self.symbol_graph()?;

        let Some(owner) = symbols.symbol_key(owner) else {
            return Ok(None);
        };

        // Lookup and the returned request share Arc-backed identities with the immutable index.
        Ok(self.declared_units()?.primary.get(&(owner.clone(), kind)).cloned())
    }

    pub(in crate::compilation) fn predicate_definition_key(
        &self,
        owner: PredicateDefinitionSymbolId,
    ) -> Result<Option<BoundUnitKey>, FactQueryError> {
        self.declared_unit_key(owner.into_any(), BoundUnitKind::PredicateDefinition)
    }

    #[cfg(test)]
    pub(in crate::compilation) fn declared_unit_keys_for_test(&self) -> Result<Vec<BoundUnitKey>, FactQueryError> {
        // Test callers reorder or retain their own unit inventory.
        Ok(self.declared_unit_keys()?.to_vec())
    }

    fn compute_declared_unit_keys(&self) -> Result<Vec<BoundUnitKey>, FactQueryError> {
        let symbols = self.symbol_graph()?;
        let declarations = self.product_source_graph()?.declarations();
        let syntax_indexes = self.semantic_syntax_indexes();

        let mut keys = Vec::new();

        for declaration in declarations.declarations() {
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

            let syntax_index = declaration
                .source_id()
                .to_index()
                .and_then(|index| syntax_indexes.get(index))
                .unwrap_or_else(|| panic!("declaration {:?} belongs to a loaded source", declaration.id()));

            self.push_primary_unit_key(&mut keys, declaration, owner.clone(), syntax_index)?;

            self.push_surface_unit_keys(&mut keys, declaration, symbol, owner, symbols, syntax_index)?;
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

            push_key(keys, BoundUnitKey::callable_body(owner, self.bound_source(anchor)?), context)?;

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

        push_key(keys, constructor(owner, self.bound_source(expression)?), context)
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
                        BoundUnitKey::constraint(owner.clone(), self.bound_source(*unit)?),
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

        push_key(
            keys,
            BoundUnitKey::runtime_default(provider, self.bound_source(expression)?),
            context,
        )
    }

    fn push_clause_keys(
        &self,
        keys: &mut Vec<BoundUnitKey>,
        owner: &SymbolKey,
        clauses: &[ClauseSource],
        syntax: &SemanticSyntaxIndex,
    ) -> Result<(), FactQueryError> {
        for clause in clauses {
            if syntax.surface_expression(clause.anchor()).is_none() {
                continue;
            }

            let source = self.bound_source(clause.anchor())?;

            let key = match clause.callable() {
                Some(callable) => Some(BoundUnitKey::callable_type_clause(
                    owner.clone(),
                    self.bound_source(callable)?,
                    source,
                )),
                None => BoundUnitKey::contract_clause(owner.clone(), source),
            };

            push_key(keys, key, SemanticQueryContext::SymbolKey(owner.clone()))?;
        }

        Ok(())
    }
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
            .declared_units()
            .expect("fixture declarations must bind their units");

        let constraints = index
            .keys
            .iter()
            .filter(|key| key.kind() == BoundUnitKind::Constraint)
            .collect::<Vec<_>>();

        assert_eq!(constraints.len(), 1);

        assert_eq!(
            constraints[0].source().syntax().syntax_kind(),
            bray_syntax::SyntaxKind::Expression
        );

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
            .declared_units()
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
                .declared_units()
                .expect("fixture declarations must bind their units")
        ));

        assert!(std::ptr::eq(
            index.keys.as_ref(),
            compilation
                .declared_unit_keys()
                .expect("fixture `declared_unit_keys` call must succeed"),
        ));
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
                            .declared_units()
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
                        .declared_units()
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

        let index = previous.declared_units().expect("fixture declarations must bind their units");

        let unchanged = previous
            .updated_sources(vec![source_input(SOURCE, 0)])
            .expect("fixture `updated_sources` call must succeed");

        assert!(std::ptr::eq(
            index,
            unchanged.declared_units().expect("fixture declarations must bind their units")
        ));

        let changed = previous
            .updated_sources(vec![source_input(
                r"module app;

                static REPLACED: i32 = 2;
                func check() {}",
                1,
            )])
            .expect("fixture `updated_sources` call must succeed");

        assert!(changed.state.declared_units.get().is_none());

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
            changed.declared_units().expect("fixture declarations must bind their units")
        ));
    }

    #[test]
    fn duplicate_primary_units_retain_the_conflicting_identity() {
        let compilation = compilation(
            r"module app;

        static STORED: i32 = 1;",
        );

        let key = compilation
            .declared_unit_keys()
            .expect("fixture `declared_unit_keys` call must succeed")
            .first()
            .expect("fixture sequence must contain its first item");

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
