use std::collections::BTreeMap;
use std::sync::Arc;

use bray_binder::{BindingQueryContext, SymbolQueryProvider};
use bray_bound_tree::BoundUnitKind;
use bray_declarations::DeclarationRecord;
use bray_diagnostics::{DiagnosticBag, DiagnosticResult};
use bray_symbols::{
    AnyConstantDefinitionId, AnySymbolId, CallableContractSet, CallableContractsQuery, CallableDefinitionId,
    CallableSymbolId, ConstantInstanceKey, ImplementationSymbolId, ModuleSurfaceQuery, NamedTypeSymbolId, SymbolOrigin,
    SymbolQueryKind, SymbolQueryRequest,
};

use super::unit::unit_order_key;
use crate::compilation::Compilation;
use crate::compilation::source_graph::ProductSourceGraph;
use crate::compilation::substitution::empty_substitution;
use crate::fact::{
    BatchWork, CancellationToken, CompilationFactKey, DiagnosticPublicationOrder, FactQueryError,
    OrderedDiagnosticCollection, SymbolQueryKey, publish_diagnostics,
};

#[derive(Hash)]
pub(in crate::compilation) struct SemanticDiagnosticPublication {
    diagnostics: DiagnosticBag,
    callable_contracts: BTreeMap<CallableSymbolId, Arc<DiagnosticResult<CallableContractSet>>>,
}

type CheckedDeclarations = (
    Vec<DiagnosticBag>,
    BTreeMap<CallableSymbolId, Arc<DiagnosticResult<CallableContractSet>>>,
);

impl Compilation {
    /// Returns diagnostics produced by binding and semantic analysis of this package.
    pub fn semantic_diagnostics(&self) -> &DiagnosticBag {
        crate::compilation::boundary::expect_uncancelled_query(
            "semantic_diagnostics",
            self.semantic_diagnostics_with_cancellation(&self.state.cancellation),
        )
    }

    pub(in crate::compilation) fn semantic_diagnostics_with_cancellation(
        &self,
        cancellation: &CancellationToken,
    ) -> Result<&DiagnosticBag, FactQueryError> {
        self.query_with_cancellation(
            CompilationFactKey::SemanticDiagnostics,
            &self.state.semantic_diagnostics,
            cancellation,
            |cancellation| self.compute_semantic_diagnostics(cancellation),
        )
        .map(|publication| &publication.diagnostics)
    }

    pub(in crate::compilation) fn published_callable_contract(
        &self,
        callable: CallableSymbolId,
        cancellation: &CancellationToken,
    ) -> Result<Option<Arc<DiagnosticResult<CallableContractSet>>>, FactQueryError> {
        let Some(publication) = self
            .state
            .semantic_diagnostics
            .get_if_published(&CompilationFactKey::SemanticDiagnostics)
        else {
            return Ok(None);
        };

        let Some(contracts) = publication.callable_contracts.get(&callable) else {
            return Ok(None);
        };

        let key =
            CompilationFactKey::from(SymbolQueryKey::new(callable.into_any(), SymbolQueryKind::CallableContracts));

        self.state.fact_runtime.check_request_cycle(&key)?;
        cancellation.check()?;
        self.state.fact_runtime.record_answered_request(&key)?;

        Ok(Some(Arc::clone(contracts)))
    }

    /// Returns diagnostics for the current whole-package check request.
    pub fn check_diagnostics(&self) -> &DiagnosticBag {
        crate::compilation::boundary::expect_uncancelled_query(
            "check_diagnostics",
            self.check_diagnostics_with_cancellation(&self.state.cancellation),
        )
    }

    pub(in crate::compilation) fn check_diagnostics_with_cancellation(
        &self,
        cancellation: &CancellationToken,
    ) -> Result<&DiagnosticBag, FactQueryError> {
        self.query_with_cancellation(
            CompilationFactKey::CheckDiagnostics,
            &self.state.check_diagnostics,
            cancellation,
            |cancellation| self.compute_check_diagnostics(cancellation),
        )
    }

    fn compute_check_diagnostics(&self, cancellation: &CancellationToken) -> Result<DiagnosticBag, FactQueryError> {
        let diagnostics = self.state.fact_runtime.map_indexed(4, |index| {
            cancellation.check()?;

            let diagnostics = match index {
                0 => self.source_diagnostics(),
                1 => self.syntax_tree_result().diagnostics(),
                2 => self.imported_diagnostics(),
                3 => self.semantic_diagnostics_with_cancellation(cancellation)?,
                _ => unreachable!("scheduled diagnostic index must be in range"),
            };

            cancellation.check()?;

            Ok::<_, FactQueryError>(diagnostics)
        })?;

        let diagnostics = diagnostics.into_iter().collect::<Result<Vec<_>, _>>()?;

        Ok(publish_diagnostics(
            self.state.fact_runtime.profile(),
            ordered_diagnostic_collections(diagnostics),
        ))
    }

    /// Reports whether the package sources can be bound and semantically analyzed.
    ///
    /// Recovered nameless parameters cannot form complete callable signatures, and any unit can
    /// depend on those signatures. Other syntax recovery still binds into recovered units.
    pub(in crate::compilation) fn admits_semantic_analysis(&self) -> bool {
        !self.source_diagnostics().has_errors() && !self.has_incomplete_callable_parameters()
    }

    fn has_incomplete_callable_parameters(&self) -> bool {
        if !self.syntax_tree_result().diagnostics().has_errors() {
            return false;
        }

        // The parser reports a missing name, so only the sources with errors can lack one.
        self.sources()
            .iter()
            .filter_map(|source| self.source_unit_syntax(source.source_id()))
            .filter(|syntax| syntax.diagnostics().has_errors())
            .any(|syntax| has_nameless_parameter(syntax.source_unit()))
    }

    fn compute_semantic_diagnostics(
        &self,
        cancellation: &CancellationToken,
    ) -> Result<SemanticDiagnosticPublication, FactQueryError> {
        if !self.admits_semantic_analysis() {
            return Ok(SemanticDiagnosticPublication {
                diagnostics: DiagnosticBag::new(),
                callable_contracts: BTreeMap::new(),
            });
        }

        // A condition that depends on itself can't be checked, so its report is the only one.
        let recursive = self.recursive_conditions(cancellation)?;

        if !recursive.is_empty() {
            return Ok(SemanticDiagnosticPublication {
                diagnostics: recursive,
                callable_contracts: BTreeMap::new(),
            });
        }

        let source_graph = self.product_source_graph()?;

        self.evaluate_definitions_in_order(source_graph.declarations().declarations(), cancellation)?;

        // Neither needs the result of the other, and both take a similar time in a small package.
        let checked = self.state.fact_runtime.map_indexed(2, |index| match index {
            0 => self.check_declarations(source_graph, cancellation).map(Some),
            _ => self.implementation_coherence_diagnostics(cancellation).map(|_| None),
        })?;

        let (sources, checked_contracts) = checked
            .into_iter()
            .collect::<Result<Vec<_>, _>>()?
            .swap_remove(0)
            .expect("the first item must check the declarations");

        let coherence = self.implementation_coherence_diagnostics(cancellation)?;
        let execution_guarantees = self.execution_guarantee_diagnostics()?;
        let callable_overloads = self.callable_overload_diagnostics(cancellation)?;
        let foreign_callables = self.foreign_callable_diagnostics(cancellation)?;
        let product = self.product_semantics_with_cancellation(cancellation)?;
        let trusted_modules = self.trusted_module_diagnostics()?;

        let mut bags = [source_graph.diagnostics(), &trusted_modules]
            .into_iter()
            .chain(sources.iter())
            .chain([
                coherence,
                execution_guarantees,
                callable_overloads,
                foreign_callables,
                product.diagnostics(),
            ])
            .collect::<Vec<_>>();

        // Incomplete binding must not turn absent reference data into warnings about unused imports and variables.
        let mut unused = Vec::new();

        if !self.syntax_tree_result().diagnostics().has_errors() && bags.iter().all(|bag| !bag.has_errors()) {
            unused.push(self.unused_using_diagnostics(cancellation)?);

            let sources = self.sources().iter().map(|source| source.source_id()).collect::<Vec<_>>();

            unused.extend(self.check_each(&sources, cancellation, |source| {
                self.unread_variable_diagnostics(*source, cancellation)
            })?);
        }

        bags.extend(&unused);

        let collections = ordered_diagnostic_collections(bags);

        Ok(SemanticDiagnosticPublication {
            diagnostics: publish_diagnostics(self.state.fact_runtime.profile(), collections),
            callable_contracts: checked_contracts,
        })
    }

    /// Checks the declarations of the types and statics of the source.
    /// Checks every source declaration and its body, and returns the contracts of the callables with their diagnostics.
    fn check_declarations(
        &self,
        source_graph: &ProductSourceGraph,
        cancellation: &CancellationToken,
    ) -> Result<CheckedDeclarations, FactQueryError> {
        let symbols = self.symbol_graph()?;

        // Publication owns diagnostic bags after their analysis results are released.
        let mut sources = Vec::new();
        let binder = self.binding_context(cancellation)?;

        for module in symbols
            .modules()
            .iter()
            .filter(|module| module.origin() == SymbolOrigin::Source)
        {
            let surface = binder
                .resolve_symbol_query(SymbolQueryRequest::<ModuleSurfaceQuery>::new(module.id()))
                .map_err(crate::compilation::binder::binding_query_error)?;

            sources.push(surface.diagnostics().clone());
        }

        let callables = source_graph
            .declarations()
            .declarations()
            .iter()
            .filter_map(|declaration| symbols.symbol_for_declaration(declaration.id()))
            .filter_map(CallableSymbolId::try_from_any)
            .collect::<Vec<_>>();

        let checked_callables = self.check_each(&callables, cancellation, |callable| {
            let signature = self.signature_type_diagnostics(*callable, cancellation)?;

            let body = match CallableDefinitionId::try_new(callable.into_any()) {
                Some(definition) => self.callable_body_key(definition)?,
                None => None,
            };

            // The worker that checks a body returns the contracts of its callable.
            let contracts = match body {
                Some(_) => None,
                None => Some(
                    binder
                        .resolve_symbol_query(SymbolQueryRequest::<CallableContractsQuery>::new(*callable))
                        .map_err(crate::compilation::binder::binding_query_error)?,
                ),
            };

            Ok((signature, contracts))
        })?;

        let mut callable_order = BTreeMap::new();
        let contract_start = sources.len();
        let mut checked_contracts = BTreeMap::new();
        let mut signatures = Vec::new();

        for (ordinal, (callable, (signature, contracts))) in callables.into_iter().zip(checked_callables).enumerate() {
            callable_order.insert(callable, ordinal);
            signatures.push(signature);

            let Some(contracts) = contracts else {
                sources.push(DiagnosticBag::new());

                continue;
            };

            sources.push(contracts.diagnostics().clone());
            checked_contracts.insert(callable, contracts);
        }

        sources.extend(signatures);

        sources.extend(self.type_declaration_diagnostics(cancellation)?);

        let implementations = symbols
            .unnamed_trait_implementations()
            .iter()
            .filter(|symbol| symbol.origin() == SymbolOrigin::Source)
            .map(|symbol| ImplementationSymbolId::from(symbol.id()))
            .chain(
                symbols
                    .named_trait_implementations()
                    .iter()
                    .filter(|symbol| symbol.origin() == SymbolOrigin::Source)
                    .map(|symbol| ImplementationSymbolId::from(symbol.id())),
            )
            .collect::<Vec<_>>();

        let checked_implementations = self.check_each(&implementations, cancellation, |implementation| {
            let coherence = binder
                .resolve_symbol_query(SymbolQueryRequest::<bray_symbols::ImplementationCoherenceQuery>::new(
                    *implementation,
                ))
                .map_err(crate::compilation::binder::binding_query_error)?;

            // The parser already reported a header without a trait.
            if coherence.diagnostics().has_errors() || coherence.value().trait_application().is_none() {
                // Diagnostic publication owns this source bag after the query result is released.
                return Ok(vec![coherence.diagnostics().clone()]);
            }

            let conformance = self.trait_implementation_conformance(*implementation)?;
            let mut diagnostics = vec![conformance.diagnostics().clone()];

            // A trait's requirements can call functions that an implementation with errors lacks.
            if !conformance.diagnostics().has_errors() {
                diagnostics.push(self.implementation_requirement_diagnostics(*implementation, cancellation)?);
            }

            Ok(diagnostics)
        })?;

        sources.extend(checked_implementations.into_iter().flatten());

        // Scheduled diagnostics retain shared identities independently of the inventory.
        let mut roots = self.declared_unit_keys()?.into_iter().map(unit_order_key).collect::<Vec<_>>();

        // Larger units usually take longer to check. Starting them first keeps
        // the longest work from trailing the batch. Publication restores
        // source order below.
        roots.sort_by_cached_key(|(_, _, _, key)| std::cmp::Reverse(self.text_span(key.source().span()).range().len()));

        let mut units = self
            .state
            .fact_runtime
            .complete_batch(roots, cancellation, |(_, _, _, key)| {
                // Contract and unit diagnostics reuse the body that this worker checks.
                let contracts = if key.kind() == BoundUnitKind::CallableBody {
                    let callable = symbols
                        .symbol_for_key(key.declared_owner())
                        .and_then(CallableSymbolId::try_from_any)
                        .expect("declared callable body must have a callable owner");

                    let output = self.published_source_output(key, cancellation)?;

                    let contracts = match output.and_then(|output| output.callable_contract.as_ref().map(Arc::clone)) {
                        Some(contracts) => contracts,
                        None => binder
                            .resolve_symbol_query(SymbolQueryRequest::<CallableContractsQuery>::new(callable))
                            .map_err(crate::compilation::binder::binding_query_error)?,
                    };

                    let ordinal = *callable_order
                        .get(&callable)
                        .expect("declared callable body must have a diagnostic publication order");

                    Some((ordinal, callable, contracts))
                } else {
                    None
                };

                let (sources, nested) = self.semantic_unit_diagnostic_work(key, cancellation)?;

                Ok::<_, FactQueryError>(BatchWork::new((contracts, sources), nested))
            })
            .map_err(|error| error.into_fact_query_error())?;

        units.sort_unstable_by(|left, right| left.0.cmp(&right.0));

        for (_, (contracts, unit_sources)) in units {
            if let Some((ordinal, callable, contracts)) = contracts {
                sources[contract_start + ordinal] = contracts.diagnostics().clone();
                checked_contracts.insert(callable, contracts);
            }

            sources.extend(unit_sources);
        }

        Ok((sources, checked_contracts))
    }

    fn type_declaration_diagnostics(
        &self,
        cancellation: &CancellationToken,
    ) -> Result<Vec<DiagnosticBag>, FactQueryError> {
        let symbols = self.symbol_graph()?;

        let types = symbols
            .structures()
            .iter()
            .filter(|symbol| symbol.origin() == SymbolOrigin::Source)
            .map(|symbol| NamedTypeSymbolId::from(symbol.id()))
            .chain(
                symbols
                    .unions()
                    .iter()
                    .filter(|symbol| symbol.origin() == SymbolOrigin::Source)
                    .map(|symbol| NamedTypeSymbolId::from(symbol.id())),
            )
            .collect::<Vec<_>>();

        let types = self.check_each(&types, cancellation, |subject| {
            Ok(vec![
                self.declared_type_representation(*subject)?.diagnostics().clone(),
                self.declared_type_condition_diagnostics(*subject, cancellation)?,
                self.field_type_diagnostics(*subject, cancellation)?,
                self.type_cycle_diagnostics(*subject, cancellation)?,
                self.declared_type_requirements(subject.into_any(), cancellation)?
                    .diagnostics()
                    .clone(),
            ])
        })?;

        let declarations = self
            .product_source_graph()?
            .declarations()
            .declarations()
            .iter()
            .filter_map(|declaration| symbols.symbol_for_declaration(declaration.id()))
            .collect::<Vec<_>>();

        let declarations = self.check_each(&declarations, cancellation, |declaration| {
            let mut diagnostics = vec![
                self.declared_type_diagnostics(*declaration, cancellation)?,
                self.constraint_type_diagnostics(*declaration, cancellation)?,
            ];

            if let AnySymbolId::TraitTypeFulfillment(member) = declaration {
                diagnostics.push(self.type_member_cycle_diagnostics(*member, cancellation)?);
            }

            Ok(diagnostics)
        })?;

        let statics = symbols
            .statics()
            .iter()
            .filter(|symbol| symbol.origin() == SymbolOrigin::Source)
            .collect::<Vec<_>>();

        let statics = self.check_each(&statics, cancellation, |declaration| {
            self.static_type_condition_diagnostics(declaration.id(), cancellation)
        })?;

        let traits = symbols
            .traits()
            .iter()
            .filter(|symbol| symbol.origin() == SymbolOrigin::Source)
            .collect::<Vec<_>>();

        let traits = self.check_each(&traits, cancellation, |subject| {
            Ok(vec![
                self.declared_type_requirements(subject.id().into(), cancellation)?
                    .diagnostics()
                    .clone(),
                self.restated_member_diagnostics(subject.id(), cancellation)?,
                self.total_method_diagnostics(subject.id(), cancellation)?,
            ])
        })?;

        Ok(types
            .into_iter()
            .chain(declarations)
            .flatten()
            .chain(statics)
            .chain(traits.into_iter().flatten())
            .collect())
    }

    /// Evaluates those of the declared definitions that can lead back to themselves, in source order.
    ///
    /// The reference that closes a cycle gets the error, so it depends on the definition that is evaluated first. This
    /// runs before several threads ask for definitions. A constant of a generic type or a trait has no value of its own,
    /// so its cycles are found where its type is used.
    pub(in crate::compilation) fn evaluate_definitions_in_order(
        &self,
        declarations: &[DeclarationRecord],
        cancellation: &CancellationToken,
    ) -> Result<(), FactQueryError> {
        let binder = self.binding_context(cancellation)?;
        let symbols = self.symbol_graph()?;

        for declaration in declarations {
            cancellation.check()?;

            let Some(symbol) = symbols.symbol_for_declaration(declaration.id()) else {
                continue;
            };

            if let AnySymbolId::CallableContract(_)
            | AnySymbolId::InherentTypeMember(_)
            | AnySymbolId::TraitTypeFulfillment(_) = symbol
            {
                binder
                    .type_definition_value(symbol)
                    .map_err(crate::compilation::binder::binding_query_error)?;
            }

            if let Some(definition) = AnyConstantDefinitionId::try_from_any(symbol)
                && self.constant_can_evaluate_without_context(definition)?
            {
                let substitution = empty_substitution(self.semantic_value_store()?, symbol)?;
                let instance = ConstantInstanceKey::new(definition, substitution, None);

                self.constant_instance_with_cancellation(instance, cancellation)?;
            }
        }

        Ok(())
    }

    /// Checks declarations on all threads and returns the results in the order of the declarations.
    pub(in crate::compilation) fn check_each<T: Sync, R: Send>(
        &self,
        declarations: &[T],
        cancellation: &CancellationToken,
        check: impl Fn(&T) -> Result<R, FactQueryError> + Send + Sync,
    ) -> Result<Vec<R>, FactQueryError> {
        self.state
            .fact_runtime
            .map_indexed(declarations.len(), |index| {
                cancellation.check()?;

                check(&declarations[index])
            })?
            .into_iter()
            .collect()
    }
}

/// Reports whether recovery left a parameter of a callable or predicate without its name.
fn has_nameless_parameter(source_unit: &bray_syntax::SourceUnitSyntax) -> bool {
    let mut nameless = false;

    bray_syntax::walk_source_unit(source_unit, |event| {
        if let bray_syntax::SyntaxWalkEvent::EnterNode(node) = event {
            nameless = node
                .cast::<bray_syntax::ParameterSyntax>()
                .is_some_and(|parameter| parameter.identifier_token().is_missing())
                || node
                    .cast::<bray_syntax::PredicateParameterSyntax>()
                    .is_some_and(|parameter| parameter.identifier_token().is_missing());
        }

        if nameless {
            bray_syntax::SyntaxWalkControl::Stop
        } else {
            bray_syntax::SyntaxWalkControl::Continue
        }
    });

    nameless
}

pub(super) fn ordered_diagnostic_collections<'diagnostic>(
    diagnostics: impl IntoIterator<Item = &'diagnostic DiagnosticBag>,
) -> Vec<OrderedDiagnosticCollection> {
    diagnostics
        .into_iter()
        .enumerate()
        .map(|(ordinal, diagnostics)| {
            OrderedDiagnosticCollection::new(DiagnosticPublicationOrder::new(ordinal), diagnostics)
        })
        .collect()
}
