use std::collections::{BTreeMap, BTreeSet};

use bray_bound_tree::{BoundCallableTarget, BoundUnitKey, BoundUnitKind, SemanticSelection};
use bray_diagnostics::DiagnosticBag;
use bray_symbols::SymbolKey;

use crate::compilation::Compilation;
use crate::fact::{CancellationToken, FactQueryError};

impl Compilation {
    /// Reports the contract clauses and predicate definitions that depend on themselves.
    ///
    /// A condition depends on the declarations it calls: on their contracts, and on the bodies that a condition can
    /// unfold. A condition that reaches itself that way is reported.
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
        let mut pending = conditions.values().flatten().cloned().collect::<Vec<_>>();

        while let Some(key) = pending.pop() {
            if edges.contains_key(&key) {
                continue;
            }

            // Checking a condition can need the contracts it calls, so checking the units of a cycle can need
            // themselves. Each condition on such a cycle depends on itself.
            let targets = match self.condition_dependencies(&key, &conditions, cancellation) {
                Ok(targets) => targets,
                Err(FactQueryError::Cycle(cycle)) => {
                    checking_cycles.extend(
                        cycle
                            .facts()
                            .iter()
                            .filter_map(|fact| fact.bound_unit_key())
                            .filter(|unit| is_condition(unit))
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
            if (recursive.contains(key) || checking_cycles.contains(key)) && is_condition(key) {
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
            if let SemanticSelection::Predicate(application) = entry.selection() {
                declaration(application.predicate().into_any(), &mut targets);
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

/// Returns the units that lie on a cycle of `edges`: those in a strongly connected component with more than one unit,
/// and those that depend on themselves.
fn units_on_cycles(edges: &BTreeMap<BoundUnitKey, BTreeSet<BoundUnitKey>>) -> BTreeSet<&BoundUnitKey> {
    let nodes = edges.keys().collect::<Vec<_>>();

    let index_of = nodes
        .iter()
        .enumerate()
        .map(|(index, node)| (*node, index))
        .collect::<BTreeMap<_, _>>();

    let successors = nodes
        .iter()
        .map(|node| {
            edges[*node]
                .iter()
                .filter_map(|target| index_of.get(target).copied())
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();

    // Tarjan's algorithm with an explicit stack, so that deep call chains cannot overflow the thread stack.
    let mut order = vec![usize::MAX; nodes.len()];
    let mut low = vec![0; nodes.len()];
    let mut on_stack = vec![false; nodes.len()];
    let mut stack = Vec::new();
    let mut next = 0;
    let mut recursive = BTreeSet::new();

    for start in 0..nodes.len() {
        if order[start] != usize::MAX {
            continue;
        }

        let mut frames = vec![(start, 0)];

        order[start] = next;
        low[start] = next;
        next += 1;
        stack.push(start);
        on_stack[start] = true;

        while let Some(&mut (node, ref mut edge)) = frames.last_mut() {
            if let Some(&target) = successors[node].get(*edge) {
                *edge += 1;

                if order[target] == usize::MAX {
                    order[target] = next;
                    low[target] = next;
                    next += 1;
                    stack.push(target);
                    on_stack[target] = true;
                    frames.push((target, 0));
                } else if on_stack[target] {
                    low[node] = low[node].min(order[target]);
                }

                continue;
            }

            frames.pop();

            if let Some(&(parent, _)) = frames.last() {
                low[parent] = low[parent].min(low[node]);
            }

            if low[node] != order[node] {
                continue;
            }

            let mut component = Vec::new();

            loop {
                let member = stack.pop().expect("a component's root is on the stack");

                on_stack[member] = false;
                component.push(member);

                if member == node {
                    break;
                }
            }

            if component.len() > 1 || successors[node].contains(&node) {
                recursive.extend(component.into_iter().map(|member| nodes[member]));
            }
        }
    }

    recursive
}
