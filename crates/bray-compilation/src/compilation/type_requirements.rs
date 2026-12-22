//! What the declarations of types and traits require of every value.

use std::collections::BTreeSet;
use std::sync::Arc;

use bray_binder::BindingQueryContext;
use bray_bound_tree::BoundUnitKey;
use bray_checker::body::{TypeRequirement, TypeRequirements};
use bray_declarations::SyntaxAnchor;
use bray_diagnostics::{DiagnosticBag, DiagnosticResult};
use bray_symbols::{
    AnySymbolId, ConstantTermId, PredicateDomain, PredicateSemanticSummary, SymbolOrigin, TypeData, TypeId, TypeWalk,
};
use bray_syntax::{SyntaxKind, SyntaxWalkControl, walk_direct_child_nodes};
use bray_target::TargetPropertyKind;

use super::Compilation;
use super::binder::{
    binding_query_error, callable_clause_conditions, compiler_known_type_requirements, imported_type_requirements,
    target_mismatch,
};
use crate::fact::{CancellationToken, CompilationFactKey, FactQueryError};

impl Compilation {
    /// Returns what a struct, a union or a trait requires of every value. The conditions speak of the value as their
    /// first input, and of its type as the declaration itself does.
    ///
    /// A clause with errors requires nothing here. Its own check reports them.
    pub(in crate::compilation) fn declared_type_requirements(
        &self,
        declaration: AnySymbolId,
        cancellation: &CancellationToken,
    ) -> Result<Arc<DiagnosticResult<Vec<PredicateSemanticSummary>>>, FactQueryError> {
        let cell = self.state.declared_type_requirements.cell(declaration)?;

        cell.get_or_compute(
            &self.state.fact_runtime,
            CompilationFactKey::DeclaredTypeRequirements(declaration),
            cancellation,
            || self.find_type_requirements(declaration, cancellation).map(Arc::new),
        )
        .map(Arc::clone)
    }

    /// Returns the errors for the types and traits of other packages whose requirements were checked for another target.
    pub(in crate::compilation) fn foreign_requirement_errors(
        &self,
        declarations: impl IntoIterator<Item = AnySymbolId>,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticBag, FactQueryError> {
        let symbols = self.symbol_graph()?;
        let mut errors = DiagnosticBag::new();

        for declaration in declarations {
            // The check of a declaration in this package reports what is wrong with its own requirements.
            if symbols.symbol_origin(declaration) != Some(SymbolOrigin::Source) {
                errors = errors.merged(self.declared_type_requirements(declaration, cancellation)?.diagnostics());
            }
        }

        Ok(errors)
    }

    /// Returns what the proofs of a body have to know about types: what each of them requires of its values, where it
    /// requires something. A reference to a value counts as the value. This leaves out what a type is known to satisfy
    /// because it implements a trait.
    pub(in crate::compilation) fn type_requirements(
        &self,
        types: impl IntoIterator<Item = TypeId>,
        cancellation: &CancellationToken,
    ) -> Result<TypeRequirements, FactQueryError> {
        let values = self.semantic_value_store()?;
        let mut requirements = TypeRequirements::new();

        for ty in types.into_iter().map(|ty| values.unborrowed_type(ty)).collect::<BTreeSet<_>>() {
            let TypeData::Named { definition, substitution } = values.type_data(ty) else {
                continue;
            };

            let declaration = definition.into_any();
            let declared = self.declared_type_requirements(declaration, cancellation)?;

            // A condition about the thread, such as `main_thread_execution()`, holds where the value is created, and the
            // value never leaves that thread, so it is checked and known like a condition over the value.
            let [conditions, trusted] = [false, true].map(|trusted| {
                declared
                    .value()
                    .iter()
                    .filter(|requirement| (requirement.domain() == PredicateDomain::Trusted) == trusted)
                    .map(|requirement| {
                        requirement
                            .condition()
                            .map(|condition| values.substitute_constant_term(condition, *substitution))
                            .transpose()
                    })
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(FactQueryError::SemanticValueStore)
            });

            let (conditions, trusted) = (conditions?, trusted?);

            if !conditions.is_empty() || !trusted.is_empty() {
                requirements.insert(
                    ty,
                    TypeRequirement {
                        declaration,
                        conditions,
                        trusted,
                        implied: Vec::new(),
                        implied_trusted: Vec::new(),
                        traits: Vec::new(),
                    },
                );
            }
        }

        Ok(requirements)
    }

    /// Returns the conditions about the thread, such as `main_thread_execution()`, that the types of values of `types`
    /// and of their parts require. A value of such a type never leaves the thread where it was created, so a body that
    /// receives one runs where they hold.
    pub(in crate::compilation) fn held_thread_conditions(
        &self,
        types: &[TypeId],
        cancellation: &CancellationToken,
    ) -> Result<Vec<ConstantTermId>, FactQueryError> {
        let values = self.semantic_value_store()?;
        let mut found = Vec::new();

        // The list can miss conditions of a type that contains ever larger versions of itself. A body then only knows
        // less about its thread, and no static can have such a type, because it isn't disposable.
        let mut walk = TypeWalk::new(values, types.iter().copied());

        while let Some(ty) = walk.next_type() {
            cancellation.check()?;

            match values.type_data(ty) {
                // Only what the type shows counts, so an open type or a trait view adds nothing.
                TypeData::Error
                | TypeData::ExactInteger { .. }
                | TypeData::Callable(_)
                | TypeData::TraitView(_)
                | TypeData::Generator(_)
                | TypeData::TypeParameter(_)
                | TypeData::ContextualSelf(_)
                | TypeData::TypeValuedMemberProjection { .. } => {}
                TypeData::Tuple(elements) => walk.add_parts(elements.iter().copied()),
                TypeData::Borrow { target: element, .. }
                | TypeData::Array { element, .. }
                | TypeData::FlexibleArray(element)
                | TypeData::Slice(element)
                | TypeData::Nullable(element)
                | TypeData::OwnedIndirection { target: element, .. } => walk.add_parts([*element]),
                TypeData::Named { definition, substitution } => {
                    let declared = self.declared_type_requirements(definition.into_any(), cancellation)?;

                    for requirement in declared.value() {
                        if requirement.domain() != PredicateDomain::Execution {
                            continue;
                        }

                        if let Some(condition) = requirement.condition() {
                            let condition = values
                                .substitute_constant_term(condition, *substitution)
                                .map_err(FactQueryError::SemanticValueStore)?;

                            if !found.contains(&condition) {
                                found.push(condition);
                            }
                        }
                    }

                    if let Some((_, content)) = self.basic_content_of(*definition, *substitution)? {
                        walk.add_parts([content]);
                    } else if let Some(fields) = self.type_fields(*definition, *substitution, cancellation)? {
                        walk.add_parts(fields.into_iter().map(|part| part.ty));
                    }
                }
            }
        }

        Ok(found)
    }

    /// Returns the units of the clauses in which a type or a trait of this package says what it requires of its values.
    pub(in crate::compilation) fn type_requirement_keys(
        &self,
        declaration: AnySymbolId,
    ) -> Result<Vec<BoundUnitKey>, FactQueryError> {
        let symbols = self.symbol_graph()?;

        let Some(anchor) = symbols.declaration_syntax_anchor(declaration) else {
            return Ok(Vec::new());
        };

        let mut clauses = Vec::new();

        walk_direct_child_nodes(&self.execution_declaration_node(anchor)?, |node| {
            if node.kind() == SyntaxKind::RequiresClause {
                clauses.push(SyntaxAnchor::from_node(&node));
            }

            SyntaxWalkControl::Continue
        });

        clauses
            .into_iter()
            .map(|clause| {
                let owner = symbols.symbol_key(declaration).expect("a declared type has a key");

                Ok(BoundUnitKey::contract_clause(owner.clone(), self.bound_source(clause)?)
                    .expect("a type or a trait owns its requirements"))
            })
            .collect()
    }

    fn find_type_requirements(
        &self,
        declaration: AnySymbolId,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticResult<Vec<PredicateSemanticSummary>>, FactQueryError> {
        let context = self.binding_context(cancellation)?;

        if let Some(address) = context.imported_semantic_address(declaration).map_err(binding_query_error)? {
            let requirements = imported_type_requirements(&context, address).map_err(binding_query_error)?;
            let rejection = target_mismatch(&context, declaration, address).map_err(binding_query_error)?;

            return Ok(DiagnosticResult::new(requirements, rejection));
        }

        let symbols = context.symbols();
        let mut requirements = Vec::new();
        let mut diagnostics = DiagnosticBag::new();

        if symbols.declaration_syntax_anchor(declaration).is_none() {
            return compiler_known_type_requirements(&context, declaration).map_err(binding_query_error);
        }

        let keys = self.type_requirement_keys(declaration)?;

        if keys.is_empty() {
            return Ok(DiagnosticResult::without_diagnostics(requirements));
        }

        let boolean = self.target_property_type(TargetPropertyKind::ScalarBool)?;

        for key in keys {
            let entries = self.contract_clause_entries(key, cancellation)?;
            let entries = entries.result();

            diagnostics.add_range(entries.diagnostics().iter().cloned());

            if entries.diagnostics().has_errors() {
                continue;
            }

            let conditions =
                callable_clause_conditions(&context, entries.value(), boolean).map_err(binding_query_error)?;

            requirements.extend(
                conditions
                    .into_iter()
                    .map(|(_, term, domain)| PredicateSemanticSummary::new().with_condition(term, domain)),
            );
        }

        Ok(DiagnosticResult::new(requirements, diagnostics))
    }
}
