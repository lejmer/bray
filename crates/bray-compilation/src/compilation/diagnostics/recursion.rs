use std::collections::{BTreeMap, BTreeSet};

use bray_base::strongly_connected_components;
use bray_bound_tree::{BoundCallableTarget, BoundUnitKey, BoundUnitKind};
use bray_diagnostics::DiagnosticBag;
use bray_symbols::SymbolKey;

use crate::compilation::Compilation;
use crate::fact::{CancellationToken, FactQueryError};

impl Compilation {
    /// Reports the contract clauses and predicate definitions that depend on themselves.
    ///
    /// A condition depends on the declarations it calls: on their contracts, and on the bodies and default values that a
    /// condition can unfold. A condition that reaches itself that way is reported.
    pub(super) fn recursive_conditions(
        &self,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticBag, FactQueryError> {
        let mut conditions = BTreeMap::<SymbolKey, Vec<BoundUnitKey>>::new();

        for key in self.declared_unit_keys()? {
            if is_condition(key) {
                conditions.entry(key.declared_owner().clone()).or_default().push(key.clone());
            }
        }

        let mut edges = BTreeMap::<BoundUnitKey, BTreeSet<BoundUnitKey>>::new();
        let mut checking_cycles = BTreeSet::new();

        let guards = self.declared_unit_keys()?.iter().filter(|key| is_guard(key));
        let mut pending = conditions.values().flatten().chain(guards).cloned().collect::<Vec<_>>();

        while let Some(key) = pending.pop() {
            if edges.contains_key(&key) {
                continue;
            }

            // Checking a condition can need the contracts it calls, so checking the units of a cycle can need
            // themselves. Each condition on such a cycle depends on itself. A guard can call its own declaration, but it
            // can't be a part of the type that it is checked with.
            let targets = match self.condition_dependencies(&key, &conditions, cancellation) {
                Ok(targets) => targets,
                Err(FactQueryError::Cycle(cycle)) => {
                    checking_cycles.extend(
                        cycle
                            .facts()
                            .iter()
                            .filter_map(|fact| fact.bound_unit_key())
                            .filter(|unit| is_condition(unit) || is_guard(unit))
                            .cloned(),
                    );

                    BTreeSet::new()
                }
                Err(error) => return Err(error),
            };

            pending.extend(targets.iter().filter(|target| !edges.contains_key(*target)).cloned());
            edges.insert(key, targets);
        }

        let recursive = units_on_cycles(&edges);
        let mut diagnostics = DiagnosticBag::new();

        for key in self.declared_unit_keys()? {
            if checking_cycles.contains(key) || recursive.contains(key) && is_condition(key) {
                diagnostics.add(self.recursive_condition_diagnostic(key, cancellation)?);
            }
        }

        Ok(diagnostics)
    }

    /// Returns the units that the condition or body `key` depends on.
    fn condition_dependencies(
        &self,
        key: &BoundUnitKey,
        conditions: &BTreeMap<SymbolKey, Vec<BoundUnitKey>>,
        cancellation: &CancellationToken,
    ) -> Result<BTreeSet<BoundUnitKey>, FactQueryError> {
        let symbols = self.symbol_graph()?;
        let mut targets = BTreeSet::new();

        let declaration = |owner: bray_symbols::AnySymbolId, targets: &mut BTreeSet<BoundUnitKey>| {
            if let Some(owner) = symbols.symbol_key(owner) {
                targets.extend(conditions.get(owner).into_iter().flatten().cloned());
            }
        };

        let behavior = self.selected_body_behavior_with_cancellation(key.clone(), cancellation)?;

        for call in behavior.result().value().calls() {
            match call.target() {
                BoundCallableTarget::Declaration(instance) => {
                    declaration(instance.definition().callable_symbol().into_any(), &mut targets);

                    if let Some(body) = self.callable_body_key(instance.definition())?
                        && self.unit_requires_constant_evaluation(&body, cancellation)?
                    {
                        targets.insert(body);
                    }
                }
                BoundCallableTarget::TraitView { member, .. } => {
                    declaration(member.definition().callable_symbol().into_any(), &mut targets);
                }
                _ => {}
            }

            targets.extend(call.anonymous_unit().cloned());
        }

        let semantics = self.expression_semantics_with_cancellation(key.clone(), cancellation)?;

        for entry in semantics.result().value().selections().entries() {
            // A trait's predicate depends on what it means for the type that it is named on, where the type tells it.
            if let Some(predicate) = entry.selection().predicate()
                && let Some(body) = self.predicate_body(predicate, &[], cancellation)?
            {
                declaration(body.predicate.definition().into_any(), &mut targets);
            }

            for provider in entry.selection().inputs().filter_map(|input| input.default_provider()) {
                targets.extend(self.declared_unit_key(provider.symbol(), BoundUnitKind::RuntimeDefault)?);
            }
        }

        Ok(targets)
    }
}

/// Whether `key` is a predicate definition or a `requires` or `ensures` clause, whose meaning its callers rely on.
/// An execution guarantee's guard can call its own declaration.
fn is_condition(key: &BoundUnitKey) -> bool {
    match key.kind() {
        BoundUnitKind::PredicateDefinition => true,
        BoundUnitKind::ContractClause => matches!(
            key.source().syntax().syntax_kind(),
            bray_syntax::SyntaxKind::RequiresClause | bray_syntax::SyntaxKind::EnsuresClause
        ),
        _ => false,
    }
}

fn is_guard(key: &BoundUnitKey) -> bool {
    key.kind() == BoundUnitKind::ContractClause
        && key.source().syntax().syntax_kind() == bray_syntax::SyntaxKind::WhenClause
}

/// Returns the units that lie on a cycle of `edges`: those in a strongly connected component with more than one unit,
/// and those that depend on themselves.
fn units_on_cycles(edges: &BTreeMap<BoundUnitKey, BTreeSet<BoundUnitKey>>) -> BTreeSet<&BoundUnitKey> {
    let nodes = edges.keys().collect::<Vec<_>>();

    let successors = |node: usize| edges[nodes[node]].iter().filter_map(|target| nodes.binary_search(&target).ok());

    strongly_connected_components(0..nodes.len(), successors)
        .into_iter()
        .filter(|component| component.len() > 1 || edges[nodes[component[0]]].contains(nodes[component[0]]))
        .flatten()
        .map(|node| nodes[node])
        .collect()
}
