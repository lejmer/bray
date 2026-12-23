//! Decides which `when(...)` groups of a contract have a static guard, and what those guards require.
//!
//! A static guard is a condition that a `with(...)` clause accepts. It holds or fails for each set of generic arguments,
//! where any other guard holds or fails for each call. Names decide which one it is, so the decision reads the bound
//! guard and never its checked meaning, which can depend on the contracts of what it calls.

use std::collections::{BTreeMap, BTreeSet};

use bray_binder::{BindingError, BindingQueryContext, BindingQueryError, BoundUnitBindingError, BoundUnitComputation};
use bray_bound_tree::{BoundExpression, BoundReferenceTarget, BoundSourceAnchor, BoundUnitKey, BoundUnitKind};
use bray_declarations::SyntaxAnchor;
use bray_diagnostics::{DiagnosticBag, DiagnosticResult};
use bray_symbols::{
    AnySymbolId, CheckedConstraintKind, PredicateDefinitionState, PredicateDefinitionSymbolId, PredicateDomain,
    SymbolOrdinal,
};
use bray_syntax::{SyntaxNodeView, SyntaxWalkControl, WhenClauseSyntax, walk_direct_child_nodes};

use super::super::binding::binder_error;
use super::super::declaration_body::checked_source_predicate_sequence;
use super::super::surface::{syntax_node_for_anchor, with_declaration_root};
use super::super::template::type_constraint_template;
use super::constraint::resolve_type_constraint;
use crate::compilation::binder::{BindingQueryResult, CompilationBindingContext, binding_query_error};
use crate::compilation::execution_guarantees::local_unit_inputs;
use crate::fact::FactQueryError;

/// The `when(...)` groups of one contract whose own guards are static conditions.
pub(in crate::compilation) type StaticGroups = BTreeSet<SyntaxAnchor>;

/// A `when(...)` group with a static guard, and each group with a static guard on the way to it with what that guard
/// requires, outermost first. The last of them is the group itself.
pub(in crate::compilation) type StaticGuardGroup = Vec<(SyntaxAnchor, CheckedConstraintKind)>;

/// What a contract belongs to: a declaration, or a lambda or a callable type inside one.
#[derive(Clone, Copy)]
pub(in crate::compilation) struct ContractOwner {
    declaration: AnySymbolId,
    header: Option<BoundSourceAnchor>,
}

impl ContractOwner {
    pub(in crate::compilation) const fn declaration(declaration: AnySymbolId) -> Self {
        Self { declaration, header: None }
    }

    /// Returns the owner of the contract of the lambda or the callable type at `header`.
    pub(in crate::compilation) const fn callable_type(declaration: AnySymbolId, header: BoundSourceAnchor) -> Self {
        Self { declaration, header: Some(header) }
    }

    /// Returns the owner of the contract that a body or a clause belongs to.
    pub(in crate::compilation) fn of_unit(context: &CompilationBindingContext<'_>, key: &BoundUnitKey) -> Self {
        let declaration = context
            .symbols()
            .symbol_for_key(key.declared_owner())
            .expect("a unit belongs to a declaration");

        let header = match key.kind() {
            BoundUnitKind::AnonymousCallable => Some(key.source()),
            _ => key.callable_type_header(),
        };

        Self { declaration, header }
    }

    fn with_root<R>(
        self,
        context: &CompilationBindingContext<'_>,
        consume: impl FnOnce(SyntaxNodeView<'_>) -> BindingQueryResult<R>,
    ) -> BindingQueryResult<R> {
        match self.header {
            Some(header) => consume(syntax_node_for_anchor(context, header.syntax())?),
            None => with_declaration_root(context, self.declaration, consume),
        }
    }

    /// Whether source declares the contract, so that each of its clauses has a unit.
    fn is_source(self, context: &CompilationBindingContext<'_>) -> bool {
        self.header.is_some() || context.symbols().declaration_syntax_anchor(self.declaration).is_some()
    }

    /// Returns the unit of a clause of the contract.
    pub(in crate::compilation) fn clause_key(
        self,
        context: &CompilationBindingContext<'_>,
        clause: SyntaxAnchor,
    ) -> BindingQueryResult<BoundUnitKey> {
        let owner = context
            .symbols()
            .symbol_key(self.declaration)
            .cloned()
            .expect("a declaration with a contract in source has a key");

        let source = context.compilation().bound_source(clause).map_err(binder_error)?;

        match self.header {
            Some(header) => Ok(BoundUnitKey::callable_type_clause(owner, header, source)),
            None => BoundUnitKey::contract_clause(owner, source).ok_or(BindingQueryError::Binding(
                BindingError::InvalidUnitKey { source, owner: self.declaration },
            )),
        }
    }
}

/// Returns the groups of a contract whose guards are static conditions.
pub(in crate::compilation) fn static_groups(
    context: &CompilationBindingContext<'_>,
    owner: ContractOwner,
) -> BindingQueryResult<StaticGroups> {
    owner.with_root(context, |root| {
        let mut groups = StaticGroups::new();

        for group in when_groups(root) {
            if is_static(context, owner, &group)? {
                groups.insert(SyntaxAnchor::from_node(&group));
            }
        }

        Ok(groups)
    })
}

/// Returns, for each `when(...)` group of a contract with a static guard, what the static guards on the way to it
/// require. The unit of a guard reports what is wrong with it. A group whose guard has no meaning is left out.
pub(in crate::compilation) fn static_guard_groups(
    context: &CompilationBindingContext<'_>,
    owner: ContractOwner,
) -> BindingQueryResult<Vec<StaticGuardGroup>> {
    guard_chains(context, owner, |_| true)
}

/// Returns, for each group of a declaration that promises `ensures(result matches ?_)` under static guards, what those
/// guards require. The promise holds for a type that meets all of them.
pub(in crate::compilation) fn present_result_guards(
    context: &CompilationBindingContext<'_>,
    declaration: AnySymbolId,
) -> BindingQueryResult<Vec<StaticGuardGroup>> {
    guard_chains(
        context,
        ContractOwner::declaration(declaration),
        WhenClauseSyntax::promises_present_result,
    )
}

fn guard_chains(
    context: &CompilationBindingContext<'_>,
    owner: ContractOwner,
    selects: impl Fn(&WhenClauseSyntax) -> bool,
) -> BindingQueryResult<Vec<StaticGuardGroup>> {
    owner.with_root(context, |root| {
        let mut guards = BTreeMap::new();
        let mut chains = Vec::new();

        for group in when_groups(root) {
            if !is_static(context, owner, &group)? {
                continue;
            }

            let anchor = SyntaxAnchor::from_node(&group);

            guards.insert(anchor, guard_condition(context, owner, &group)?);

            if !selects(&group) {
                continue;
            }

            // The groups come in source order, so those around a group come before it.
            let chain = guards
                .iter()
                .filter(|(around, _)| around.range().contains_range(anchor.range()))
                .map(|(around, condition)| condition.map(|condition| (*around, condition)))
                .collect::<Option<StaticGuardGroup>>();

            if let Some(mut chain) = chain {
                chain.sort_by_key(|(around, _)| around.range().start());
                chains.push(chain);
            }
        }

        Ok(chains)
    })
}

/// Returns what the static guards of the groups around a clause of a contract require, outermost first. The guard of a
/// group isn't around itself.
pub(in crate::compilation) fn enclosing_static_guards(
    context: &CompilationBindingContext<'_>,
    key: &BoundUnitKey,
) -> BindingQueryResult<Vec<CheckedConstraintKind>> {
    let owner = ContractOwner::of_unit(context, key);
    let clause = key.source().syntax();

    owner.with_root(context, |root| {
        let mut conditions = Vec::new();

        for group in when_groups(root) {
            let anchor = SyntaxAnchor::from_node(&group);

            if anchor != clause && anchor.range().contains_range(clause.range()) && is_static(context, owner, &group)? {
                conditions.extend(guard_condition(context, owner, &group)?);
            }
        }

        Ok(conditions)
    })
}

/// Returns the `when(...)` groups below a contract, each before the groups inside it.
fn when_groups(root: SyntaxNodeView<'_>) -> Vec<WhenClauseSyntax> {
    fn visit(node: &SyntaxNodeView<'_>, groups: &mut Vec<WhenClauseSyntax>) {
        walk_direct_child_nodes(node, |child| {
            if let Some(group) = child.cast::<WhenClauseSyntax>() {
                groups.push(group);
                visit(&child, groups);
            }

            SyntaxWalkControl::SkipChildren
        });
    }

    let mut groups = Vec::new();

    visit(&root, &mut groups);

    groups
}

fn is_static(
    context: &CompilationBindingContext<'_>,
    owner: ContractOwner,
    group: &WhenClauseSyntax,
) -> BindingQueryResult<bool> {
    if guard_template(context, owner, group)?.is_some() {
        return Ok(true);
    }

    // The clauses of a built-in declaration have no units. Its guards on values are about the call.
    if !owner.is_source(context) {
        return Ok(false);
    }

    let guard = owner.clause_key(context, SyntaxAnchor::from_node(group))?;

    reads_no_entry_state(context, guard)
}

/// Returns the template of a guard that is about types. Any other guard is an expression with a value.
fn guard_template(
    context: &CompilationBindingContext<'_>,
    owner: ContractOwner,
    group: &WhenClauseSyntax,
) -> BindingQueryResult<Option<DiagnosticResult<Option<bray_symbols::GenericConstraintTemplate>>>> {
    type_constraint_template(
        context,
        owner.declaration,
        SymbolOrdinal::new(0),
        SyntaxAnchor::from_node(group),
        &group.condition(),
    )
}

/// Returns what a static guard requires of the generic arguments.
fn guard_condition(
    context: &CompilationBindingContext<'_>,
    owner: ContractOwner,
    group: &WhenClauseSyntax,
) -> BindingQueryResult<Option<CheckedConstraintKind>> {
    if let Some(template) = guard_template(context, owner, group)? {
        let Some(template) = template.value() else {
            return Ok(None);
        };

        return Ok(resolve_type_constraint(context, template, &mut DiagnosticBag::new())?.map(|found| found.kind()));
    }

    let guard = owner.clause_key(context, SyntaxAnchor::from_node(group))?;
    let checked = checked_source_predicate_sequence(context, guard)?;

    Ok(checked.predicates.first().copied().map(CheckedConstraintKind::Predicate))
}

/// Whether the value of a guard is the same for every call with the same generic arguments: it reads no input and no
/// static, and asks for nothing about storage or about the thread that runs the call.
fn reads_no_entry_state(context: &CompilationBindingContext<'_>, guard: BoundUnitKey) -> BindingQueryResult<bool> {
    let compilation = context.compilation();
    let mut seen = BTreeSet::new();
    let mut pending = vec![guard];

    while let Some(key) = pending.pop() {
        let bound = compilation
            .bound_unit_with_cancellation(key, context.cancellation())
            .map_err(binder_error)?;

        let unit = bound.result().value();

        // The arguments of a predicate are part of the guard, so its parameters are no inputs of their own.
        let inputs = match unit.key().kind() {
            BoundUnitKind::ContractClause => local_unit_inputs(unit),
            _ => Vec::new(),
        };

        for (_, expression) in unit.tree().expressions() {
            let symbol = match expression {
                BoundExpression::Name(name) => match name.target() {
                    BoundReferenceTarget::Surface(symbol) => symbol,
                    BoundReferenceTarget::Entry(_) => return Ok(false),
                    local @ BoundReferenceTarget::Local(_) => {
                        if inputs.contains(&local) {
                            return Ok(false);
                        }

                        continue;
                    }
                },
                BoundExpression::UnresolvedReference(_)
                | BoundExpression::Error(_)
                | BoundExpression::ErrorCall(_)
                | BoundExpression::ErrorConversion(_)
                | BoundExpression::AnonymousCallable(_) => return Ok(false),
                _ => continue,
            };

            if matches!(
                symbol,
                AnySymbolId::Static(_) | AnySymbolId::CallableParameter(_) | AnySymbolId::ReceiverParameter(_)
            ) {
                return Ok(false);
            }

            let Some(predicate) = PredicateDefinitionSymbolId::try_from_any(symbol) else {
                continue;
            };

            if !seen.insert(predicate) {
                continue;
            }

            if let Some(definition) = compilation.predicate_definition_key(predicate).map_err(binder_error)? {
                pending.push(definition);
            } else if !states_value(context, predicate)? {
                return Ok(false);
            }
        }
    }

    Ok(true)
}

/// Whether a predicate without a definition in source is about values, and not about storage, the thread that runs the
/// call or something that only its caller knows.
fn states_value(
    context: &CompilationBindingContext<'_>,
    predicate: PredicateDefinitionSymbolId,
) -> BindingQueryResult<bool> {
    let definition = context
        .compilation()
        .predicate_definition_with_cancellation(predicate, context.cancellation())
        .map_err(binder_error)?;

    Ok(match definition.value() {
        PredicateDefinitionState::Defined(definition) => definition.domain() == PredicateDomain::Value,
        PredicateDefinitionState::Required => true,
        PredicateDefinitionState::OpaqueTrusted | PredicateDefinitionState::Error => false,
    })
}

/// Returns the errors of a guard that is about types, or nothing for any other clause. Such a guard has no value, so its
/// unit has no expression.
pub(in crate::compilation) fn type_guard_errors(
    context: &CompilationBindingContext<'_>,
    key: &BoundUnitKey,
) -> BindingQueryResult<Option<DiagnosticBag>> {
    let Some(group) = key.source().syntax().find_descendant::<WhenClauseSyntax>(context.syntax()) else {
        return Ok(None);
    };

    let Some(template) = guard_template(context, ContractOwner::of_unit(context, key), &group)? else {
        return Ok(None);
    };

    let (template, mut diagnostics) = template.into_parts();

    if let Some(template) = template {
        resolve_type_constraint(context, &template, &mut diagnostics)?;
    }

    Ok(Some(diagnostics))
}

/// Binds the clause of a declared contract.
pub(in crate::compilation) fn bind_declared_clause_unit(
    context: &CompilationBindingContext<'_>,
    unit: bray_bound_tree::BoundUnitId,
    key: BoundUnitKey,
) -> Result<BoundUnitComputation, BoundUnitBindingError<FactQueryError>> {
    let errors = type_guard_errors(context, &key)
        .map_err(binding_query_error)
        .map_err(BoundUnitBindingError::Upstream)?;

    match errors {
        Some(errors) => Ok(with_errors(
            bray_binder::bind_predicate_clause_expressions(context, unit, key, [])?,
            &errors,
        )),
        None => bray_binder::bind_contract_clause(context, unit, key),
    }
}

/// Adds the errors of a unit's surroundings to those of the unit.
pub(in crate::compilation::binder::symbol) fn with_errors(
    bound: BoundUnitComputation,
    errors: &DiagnosticBag,
) -> BoundUnitComputation {
    let (result, dependencies) = bound.into_parts();

    let (bound, diagnostics) = result.into_parts();

    BoundUnitComputation::new(DiagnosticResult::new(bound, diagnostics.merged(errors)), dependencies)
}
