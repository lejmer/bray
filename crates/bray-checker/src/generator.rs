use std::collections::{BTreeMap, BTreeSet};

use bray_bound_tree::{
    BoundBlockItem, BoundExpression, BoundReferenceTarget, BoundStructuredExpressionKind, CheckedExpressionSemantics,
    SemanticSelection,
};
use bray_compiler_known::{ImplementationHook, RepresentationRole};
use bray_symbols::{BorrowKind, TypeData};

use crate::{CheckerRequestContext, CheckerUnitView};

/// Finds the boolean generators that a body only observes, so that lowering and templates can fold them.
pub fn generator_observations<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    semantics: &CheckedExpressionSemantics,
) -> bray_bound_tree::GeneratorObservations {
    let producers = request
        .unit()
        .tree()
        .expressions()
        .filter_map(|(id, expression)| {
            let BoundExpression::Structured(expression) = expression else {
                return None;
            };

            if expression.kind() != BoundStructuredExpressionKind::GeneralGenerator {
                return None;
            }

            let ty = semantics.types().expression(id)?;

            if ty.is_recovered() {
                return None;
            }

            let TypeData::Generator(element) = *request.semantic_values().type_data(ty.ty()) else {
                return None;
            };

            (request
                .available_compiler_known_symbols()
                .type_representation(request.semantic_values(), element)
                == Some(RepresentationRole::ScalarBool))
            .then_some(id)
        })
        .collect::<BTreeSet<_>>();

    if producers.is_empty() {
        return bray_bound_tree::GeneratorObservations::default();
    }

    let mut initializers = BTreeMap::new();
    let mut invalid_bindings = BTreeSet::new();

    for (_, block) in request.unit().tree().blocks() {
        for item in block.items() {
            if let BoundBlockItem::LocalBinding(binding) = item {
                for symbol in binding.bindings() {
                    initializers.insert(*symbol, binding.initializer());

                    if binding.bindings().len() != 1
                        || request
                            .view()
                            .pattern(binding.pattern())
                            .expect("checked binding retains its pattern")
                            .is_mutable()
                    {
                        invalid_bindings.insert(*symbol);
                    }
                }
            }
        }
    }

    let mut aliases = BTreeMap::new();

    for (id, _) in request.unit().tree().expressions() {
        let mut current = id;
        let mut seen = BTreeSet::new();

        while seen.insert(current) {
            if producers.contains(&current) {
                aliases.insert(id, current);
                break;
            }

            let Some(BoundExpression::Name(name)) = request.view().expression(current) else {
                break;
            };

            let BoundReferenceTarget::Local(bray_symbols::AnyLocalSymbolId::Binding(binding)) = name.target() else {
                break;
            };

            let Some(initializer) = initializers.get(&binding) else {
                break;
            };

            current = *initializer;
        }
    }

    let mut invalid = invalid_bindings
        .iter()
        .filter_map(|binding| initializers.get(binding).and_then(|id| aliases.get(id)).copied())
        .collect::<BTreeSet<_>>();

    // A fold observes a generator it consumes, or one it reads through a shared borrow.
    let mut observed = BTreeSet::new();
    let mut folds = BTreeMap::new();

    for (id, expression) in request.unit().tree().expressions() {
        let BoundExpression::Structured(fold) = expression else {
            continue;
        };

        if !matches!(
            fold.kind(),
            BoundStructuredExpressionKind::BooleanAllFold | BoundStructuredExpressionKind::BooleanAnyFold
        ) {
            continue;
        }

        let Some(SemanticSelection::Iteration(selected)) = semantics.selections().expression(id) else {
            continue;
        };

        let hooks = (
            request
                .available_compiler_known_symbols()
                .symbol_implementation(selected.iterate().definition().symbol()),
            request
                .available_compiler_known_symbols()
                .symbol_implementation(selected.next().definition().symbol()),
        );

        let source = selected.source();

        let alias = match (hooks, request.view().expression(source)) {
            ((Some(ImplementationHook::GeneratorMoveIterate), Some(ImplementationHook::GeneratorMoveNext)), _) => {
                source
            }
            (
                (Some(ImplementationHook::GeneratorSharedIterate), Some(ImplementationHook::GeneratorSharedNext)),
                Some(BoundExpression::Structured(borrow)),
            ) if borrow.kind() == BoundStructuredExpressionKind::Borrow
                && borrow.borrow_kind() == Some(BorrowKind::Shared) =>
            {
                let [operand] = borrow.operands() else {
                    panic!("checked borrow {source:?} has its sole operand");
                };

                *operand
            }
            _ => continue,
        };

        if let Some(producer) = aliases.get(&alias) {
            observed.extend([(id, source), (source, alias)]);
            folds.insert(id, *producer);
        }
    }

    for (id, expression) in request.unit().tree().expressions() {
        for child in expression.child_expressions() {
            if let Some(producer) = aliases.get(&child)
                && !observed.contains(&(id, child))
            {
                invalid.insert(*producer);
            }
        }
    }

    aliases.retain(|_, producer| !invalid.contains(producer));
    folds.retain(|_, producer| !invalid.contains(producer));

    let bindings = initializers
        .into_iter()
        .filter_map(|(binding, initializer)| aliases.get(&initializer).map(|producer| (binding, *producer)))
        .collect();

    let ranges = producers
        .difference(&invalid)
        .map(|producer| {
            request
                .view()
                .expression(*producer)
                .expect("generator producer exists")
                .origin()
                .source_anchor()
                .syntax()
        })
        .collect::<Vec<_>>();

    let members = request
        .unit()
        .tree()
        .expressions()
        .filter_map(|(id, expression)| {
            let anchor = expression.origin().source_anchor().syntax();

            ranges
                .iter()
                .any(|range| {
                    range.source_id() == anchor.source_id() && range.full_range().contains_range(anchor.full_range())
                })
                .then_some(id)
        })
        .collect();

    bray_bound_tree::GeneratorObservations::from_checked_parts(aliases, bindings, folds, members)
}
