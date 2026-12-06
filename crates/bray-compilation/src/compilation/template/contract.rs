use std::sync::Arc;

use bray_binder::{BindingQueryContext, SymbolQueryProvider};
use bray_bound_tree::{
    BoundUnitKey, CheckedTemplate, CheckedTemplateInputKind, CheckedTemplateKind,
};
use bray_checker::{ConstantCallTarget, ConstantContractEntry};
use bray_declarations::SyntaxAnchor;
use bray_diagnostics::{DiagnosticBag, DiagnosticName, DiagnosticResult};
use bray_source::SourceSpan;
use bray_symbols::{
    CallableContractTemplate, CallableContractTemplateQuery, CallableDefinitionId,
    CallableSignatureQuery, GenericDeclarationTemplateQuery, GenericOwnerId, SymbolOrdinal,
    SymbolQueryRequest,
};

use super::{SourceTemplateInput, callable_template_inputs, generic_template_inputs};
use crate::compilation::{
    Compilation,
    binder::{binding_query_error, imported_declaration_template_at},
};
use crate::fact::{CancellationToken, FactQueryError};

/// One asserted `ensures` entry of a source callable.
pub(in crate::compilation) struct AssertedPostconditionEntry {
    pub(in crate::compilation) ordinal: SymbolOrdinal,
    /// The entry's checked meaning, with its assertion.
    pub(in crate::compilation) predicate: bray_symbols::PredicateSemanticSummary,
    pub(in crate::compilation) span: bray_source::SourceSpan,
    /// The guards of every group that encloses the entry.
    pub(in crate::compilation) guards: Vec<SymbolOrdinal>,
}

impl Compilation {
    /// Returns the asserted `ensures` entries of a source callable. An imported callable has no
    /// source groups, so it has none.
    pub(in crate::compilation) fn asserted_postcondition_entries(
        &self,
        callable: bray_symbols::CallableSymbolId,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticResult<Vec<AssertedPostconditionEntry>>, FactQueryError> {
        let binding = self.binding_context(cancellation)?;

        let clauses = binding
            .resolve_symbol_query(SymbolQueryRequest::<
                bray_symbols::CallablePredicateContractsQuery,
            >::new(callable))
            .map_err(binding_query_error)?;

        let mut diagnostics = clauses.diagnostics().clone();

        let asserted = clauses
            .value()
            .iter()
            .filter(|clause| clause.kind() == bray_symbols::CallableContractClauseKind::Ensures)
            .filter_map(|clause| Some((clause.ordinal(), clause.predicate()?)))
            .filter(|(_, predicate)| predicate.assertion().is_some())
            .collect::<Vec<_>>();

        if asserted.is_empty() || diagnostics.has_errors() {
            return Ok(DiagnosticResult::new(Vec::new(), diagnostics));
        }

        let template = binding
            .resolve_symbol_query(SymbolQueryRequest::<CallableContractTemplateQuery>::new(callable))
            .map_err(binding_query_error)?;

        diagnostics.add_range(template.diagnostics().iter().cloned());

        let CallableContractTemplate::Source(template) = template.value() else {
            return Ok(DiagnosticResult::new(Vec::new(), diagnostics));
        };

        let entries = asserted
            .into_iter()
            .map(|(ordinal, predicate)| {
                let entry = template
                    .expressions()
                    .iter()
                    .find(|entry| entry.ordinal() == ordinal)
                    .expect("checked contract entry retains its source expression");

                let anchor = entry.expression().syntax();

                AssertedPostconditionEntry {
                    ordinal,
                    predicate,
                    span: bray_source::SourceSpan::new(anchor.source_id(), anchor.range()),
                    guards: template.enclosing_guards(ordinal),
                }
            })
            .collect();

        Ok(DiagnosticResult::new(entries, diagnostics))
    }

    /// Returns the asserted postconditions of the constant callable body `key` and the checks of
    /// those that the body doesn't prove, which it evaluates when it completes.
    pub(in crate::compilation) fn constant_postconditions(
        &self,
        key: &BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticResult<ConstantPostconditions>, FactQueryError> {
        let certified = self.certified_execution_with_cancellation(key.clone(), cancellation)?;
        let mut diagnostics = certified.result().diagnostics().clone();

        if diagnostics.has_errors() {
            return Ok(DiagnosticResult::new(ConstantPostconditions::default(), diagnostics));
        }

        let proven = &certified.result().value().postconditions;

        let postconditions = if key.kind() == bray_bound_tree::BoundUnitKind::AnonymousCallable {
            let (entries, errors) =
                self.anonymous_asserted_postcondition_entries(key, cancellation)?.into_parts();

            diagnostics.add_range(errors);

            let sources = entries.iter().map(|entry| entry.entry.clone()).collect();

            let entries = entries.into_iter().map(|entry| {
                let source = |expression| (entry.clause, expression);

                (entry.span, entry.guards.into_iter().map(source).collect(), source(entry.expression))
            });

            ConstantPostconditions {
                checks: postcondition_checks(entries, proven, &mut diagnostics, |(clause, expression)| {
                    self.anonymous_clause_template(key, clause, expression, cancellation)
                })?,
                entries: sources,
            }
        } else {
            let callable = self
                .symbol_graph()?
                .symbol_for_key(key.declared_owner())
                .and_then(CallableDefinitionId::try_new)
                .expect("constant callable body retains its callable");

            let (entries, errors) = self
                .asserted_postcondition_entries(callable.callable_symbol(), cancellation)?
                .into_parts();

            diagnostics.add_range(errors);

            let arguments =
                self.declared_condition_arguments(callable.callable_symbol(), cancellation)?;

            let sources = entries
                .iter()
                .map(|entry| contract_entry(Some(entry.span), entry.predicate, &arguments))
                .collect();

            let entries =
                entries.into_iter().map(|entry| (entry.span, entry.guards, entry.ordinal));

            ConstantPostconditions {
                checks: postcondition_checks(entries, proven, &mut diagnostics, |ordinal| {
                    self.declared_predicate_template(callable, ordinal, cancellation)
                })?,
                entries: sources,
            }
        };

        if diagnostics.has_errors() {
            return Ok(DiagnosticResult::new(ConstantPostconditions::default(), diagnostics));
        }

        Ok(DiagnosticResult::new(postconditions, diagnostics))
    }

    /// Returns the asserted postcondition that the check at position `entry` of the body template
    /// of `target` names, after the check failed. An imported template names the asserted
    /// postconditions of its callable first. The lambdas that it applied have no entries in
    /// this package.
    pub(in crate::compilation) fn constant_postcondition_entry(
        &self,
        target: &ConstantCallTarget,
        entry: u32,
        cancellation: &CancellationToken,
    ) -> Result<ConstantContractEntry, FactQueryError> {
        let entry = usize::try_from(entry).expect("postcondition position fits host");

        let key = match target {
            ConstantCallTarget::Declaration(callable) => {
                let Some(key) = self.callable_body_key(callable.definition())? else {
                    let callable = callable.definition().callable_symbol();

                    let clauses = self
                        .binding_context(cancellation)?
                        .resolve_symbol_query(SymbolQueryRequest::<
                            bray_symbols::CallablePredicateContractsQuery,
                        >::new(callable))
                        .map_err(binding_query_error)?;

                    let predicate = clauses
                        .value()
                        .iter()
                        .filter(|clause| {
                            clause.kind() == bray_symbols::CallableContractClauseKind::Ensures
                        })
                        .filter_map(|clause| clause.predicate())
                        .filter(|predicate| predicate.assertion().is_some())
                        .nth(entry);

                    let Some(predicate) = predicate else {
                        return Ok(ConstantContractEntry::default());
                    };

                    let arguments = self.declared_condition_arguments(callable, cancellation)?;

                    return Ok(contract_entry(None, predicate, &arguments));
                };

                key
            }
            ConstantCallTarget::Anonymous(key, _) => key.clone(),
            ConstantCallTarget::Default(_, _) | ConstantCallTarget::Predicate(_) => {
                panic!("only a callable body checks asserted postconditions")
            }
        };

        let body = self.constant_body_template(key, cancellation)?;

        Ok(body
            .result()
            .value()
            .as_ref()
            .and_then(|body| body.postconditions.get(entry))
            .expect("failed postcondition check names an entry of its template")
            .clone())
    }

    /// Names the inputs of the declared callable `callable`, receiver first, as its contract
    /// conditions read them.
    pub(in crate::compilation) fn declared_condition_arguments(
        &self,
        callable: bray_symbols::CallableSymbolId,
        cancellation: &CancellationToken,
    ) -> Result<Arc<[Option<DiagnosticName>]>, FactQueryError> {
        let signature = self
            .binding_context(cancellation)?
            .resolve_symbol_query(SymbolQueryRequest::<CallableSignatureQuery>::new(callable))
            .map_err(binding_query_error)?;

        // An imported parameter keeps its name only in the callable type.
        let parameters = match signature.value().callable_type() {
            bray_symbols::TypeExpressionTemplate::Callable(callable) => {
                callable.parameters().iter().map(|parameter| parameter.name().clone()).collect()
            }
            bray_symbols::TypeExpressionTemplate::Resolved(ty) => {
                parameter_names(self.semantic_value_store()?, *ty)
            }
            ty => panic!("callable {callable:?} has a callable type, not {ty:?}"),
        };

        Ok(argument_names(
            &parameters,
            signature.value().receiver().is_some(),
            signature.value().parameters().len(),
        ))
    }

    /// Returns the callable type of the anonymous callable `key`.
    pub(in crate::compilation) fn anonymous_callable_type(
        &self,
        key: &BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<bray_symbols::TypeId, FactQueryError> {
        let declared =
            self.declared_value_type_templates_with_cancellation(key.clone(), cancellation)?;

        let template = declared
            .result()
            .value()
            .callable_type()
            .expect("anonymous callable retains its checked callable type");

        super::resolved_input_type(self, template)
    }

    /// Returns the asserted `ensures` entries of the anonymous callable `owner` in source order.
    fn anonymous_asserted_postcondition_entries(
        &self,
        owner: &BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticResult<Vec<AnonymousAssertedPostcondition>>, FactQueryError> {
        let binding = self.binding_context(cancellation)?;
        let syntax = self.execution_declaration_node(owner.source().syntax())?;

        let lexical = self
            .symbol_graph()?
            .symbol_for_key(owner.declared_owner())
            .expect("anonymous callable retains its lexical declaration");

        let values = self.semantic_value_store()?;
        let boolean = self.target_property_type(bray_target::TargetPropertyKind::ScalarBool)?;
        let mut diagnostics = DiagnosticBag::new();
        let mut entries = Vec::new();
        let mut arguments = None;

        for source in crate::compilation::binder::callable_postcondition_sources(syntax) {
            let (clause, errors) = crate::compilation::binder::callable_clause_entries(
                &binding,
                lexical,
                syntax,
                source.clause,
            )
            .map_err(binding_query_error)?
            .into_parts();

            diagnostics.add_range(errors);

            // The guards of the clause's groups come first, then its own entries in order.
            let asserted = clause.entries.iter().filter(|entry| !entry.guard).zip(&source.expressions);

            for (entry, expression) in asserted {
                let Some(span) = entry.assertion else {
                    continue;
                };

                // Without a message, a failed check names its condition over every parameter.
                let condition = if entry.message == Some(None) {
                    bray_checker::execution_condition_term(
                        values,
                        &entry.condition,
                        &clause.inputs,
                        boolean,
                    )?
                } else {
                    None
                };

                let arguments = match &arguments {
                    Some(arguments) => Arc::clone(arguments),
                    None => {
                        let names =
                            parameter_names(values, self.anonymous_callable_type(owner, cancellation)?);

                        Arc::clone(arguments.insert(argument_names(&names, false, names.len())))
                    }
                };

                entries.push(AnonymousAssertedPostcondition {
                    span,
                    entry: ConstantContractEntry {
                        origin: Some(span),
                        condition,
                        arguments,
                    },
                    clause: source.clause,
                    expression: *expression,
                    guards: source.guards.clone(),
                });
            }
        }

        Ok(DiagnosticResult::new(entries, diagnostics))
    }

    /// Produces the same checked expression for native checks and closed constant invocation.
    pub(in crate::compilation) fn declared_predicate_template(
        &self,
        callable: CallableDefinitionId,
        ordinal: SymbolOrdinal,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticResult<Option<CheckedTemplate>>, FactQueryError> {
        let binding = self.binding_context(cancellation)?;
        let owner = callable.symbol();

        if let Some(address) = binding
            .imported_semantic_address(owner)
            .map_err(binding_query_error)?
        {
            return imported_declaration_template_at(
                &binding,
                address,
                CheckedTemplateKind::CallableContract,
                ordinal,
            )
            .map(|template| {
                template.map(|template| template.map(|template| template.template().clone()))
            })
            .map_err(binding_query_error);
        }

        let source = binding
            .resolve_symbol_query(SymbolQueryRequest::<CallableContractTemplateQuery>::new(
                callable.callable_symbol(),
            ))
            .map_err(binding_query_error)?;

        let signature = binding
            .resolve_symbol_query(SymbolQueryRequest::<CallableSignatureQuery>::new(
                callable.callable_symbol(),
            ))
            .map_err(binding_query_error)?;

        let diagnostics =
            DiagnosticBag::merged_all([source.diagnostics(), signature.diagnostics()]);

        if diagnostics.has_errors() {
            return Ok(DiagnosticResult::new(None, diagnostics));
        }

        let CallableContractTemplate::Source(source) = source.value() else {
            panic!("local contract entry retains its source contract");
        };

        let expression = source
            .expressions()
            .iter()
            .find(|expression| expression.ordinal() == ordinal)
            .expect("selected contract entry retains its source expression");

        let predicate = crate::compilation::binder::contract_entry_predicate(
            &binding,
            callable.callable_symbol(),
            source.expressions(),
            ordinal,
        )
        .map_err(binding_query_error)?;

        if predicate.diagnostics().has_errors() {
            return Ok(DiagnosticResult::new(None, predicate.into_parts().1));
        }

        let predicate = predicate
            .into_parts()
            .0
            .expect("checked contract entry retains its meaning");

        let generic = if let Some(owner) = GenericOwnerId::try_new(owner) {
            let generic = binding
                .resolve_symbol_query(SymbolQueryRequest::<GenericDeclarationTemplateQuery>::new(
                    owner,
                ))
                .map_err(binding_query_error)?;

            if generic.diagnostics().has_errors() {
                return Ok(DiagnosticResult::new(None, generic.diagnostics().clone()));
            }

            generic.value().parameters().to_vec()
        } else {
            Vec::new()
        };

        let owner = binding
            .symbol_key(owner)
            .map_err(binding_query_error)?
            .expect("source requirement owner retains its stable key")
            .clone();

        let key =
            BoundUnitKey::contract_clause(owner, self.bound_source(expression.unit_syntax())?)
                .expect("callable owns its selected contract clause");

        self.checked_source_template(
            key,
            CheckedTemplateKind::CallableContract,
            expression.expression().syntax(),
            callable_template_inputs(self, signature.value(), generic)?,
            predicate.dependency_contract(),
            cancellation,
        )
        .map(|template| template.map(|template| template.map(|template| template.template)))
    }

    pub(in crate::compilation) fn constant_requirement_template(
        &self,
        target: &ConstantCallTarget,
        index: usize,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticResult<Option<CheckedTemplate>>, FactQueryError> {
        let binding = self.binding_context(cancellation)?;

        match target {
            ConstantCallTarget::Declaration(callable) => {
                let clauses = binding
                    .resolve_symbol_query(SymbolQueryRequest::<
                        bray_symbols::CallablePredicateContractsQuery,
                    >::new(
                        callable.definition().callable_symbol()
                    ))
                    .map_err(binding_query_error)?;

                if clauses.diagnostics().has_errors() {
                    return Ok(DiagnosticResult::new(None, clauses.diagnostics().clone()));
                }

                let clause = clauses
                    .value()
                    .iter()
                    .filter(|clause| {
                        clause.kind() == bray_symbols::CallableContractClauseKind::Requires
                    })
                    .nth(index)
                    .expect("constant invocation retains its selected requirement");

                self.declared_predicate_template(callable.definition(), clause.ordinal(), cancellation)
            }
            ConstantCallTarget::Anonymous(owner, _) => {
                let syntax = self.execution_declaration_node(owner.source().syntax())?;

                let (clause, expression) =
                    crate::compilation::binder::callable_requirement_source(syntax, index);

                self.anonymous_clause_template(owner, clause, expression, cancellation)
            }
            ConstantCallTarget::Default(_, _) | ConstantCallTarget::Predicate(_) => {
                panic!("declaration expressions have no independent caller requirements")
            }
        }
    }

    /// Returns the checked template of one entry `expression` of a contract `clause` of the
    /// anonymous callable `owner`, over its parameters.
    fn anonymous_clause_template(
        &self,
        owner: &BoundUnitKey,
        clause: bray_declarations::SyntaxAnchor,
        expression: bray_declarations::SyntaxAnchor,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticResult<Option<CheckedTemplate>>, FactQueryError> {
        let key = BoundUnitKey::callable_type_clause(
            owner.declared_owner().clone(),
            owner.source(),
            self.bound_source(clause)?,
        );

        let declared =
            self.declared_value_type_templates_with_cancellation(key.clone(), cancellation)?;

        if declared.result().diagnostics().has_errors() {
            return Ok(DiagnosticResult::new(None, declared.result().diagnostics().clone()));
        }

        let references = self.execution_unit_inputs(&key, cancellation)?;

        let mut inputs = references
            .into_iter()
            .enumerate()
            .map(|(ordinal, reference)| {
                let template = declared
                    .result()
                    .value()
                    .evidence()
                    .iter()
                    .find(|evidence| {
                        evidence.term() == bray_bound_tree::DeclaredValueTypeTerm::Value(reference)
                    })
                    .expect("clause formal input retains its established type");

                Ok(SourceTemplateInput::new(
                    CheckedTemplateInputKind::Parameter(SymbolOrdinal::new(
                        u32::try_from(ordinal).expect("clause ordinal fits compiler identity"),
                    )),
                    Some(reference),
                    super::resolved_input_type(self, template.template())?,
                ))
            })
            .collect::<Result<Vec<_>, FactQueryError>>()?;

        let lexical = self
            .symbol_graph()?
            .symbol_for_key(owner.declared_owner())
            .expect("anonymous contract clause retains its lexical declaration");

        inputs.extend(generic_template_inputs(
            self,
            crate::compilation::binder::visible_generic_parameters(self.symbol_graph()?, lexical),
        )?);

        self.checked_source_template(
            key,
            CheckedTemplateKind::CallableContract,
            expression,
            inputs,
            self.semantic_value_store()?.empty_dependency_contract_template()?,
            cancellation,
        )
        .map(|template| template.map(|template| template.map(|template| template.template)))
    }
}

/// One asserted postcondition that a constant callable body checks when it completes.
pub(in crate::compilation) struct ConstantPostconditionCheck {
    /// The entry's position among the asserted postconditions of the callable.
    pub(in crate::compilation) entry: u32,
    /// The guards of the groups that enclose the entry, which the body evaluates at entry.
    pub(in crate::compilation) guards: Vec<CheckedTemplate>,
    /// The condition, which reads the parameters and the result.
    pub(in crate::compilation) condition: CheckedTemplate,
}

/// The asserted postconditions of a constant callable body.
#[derive(Default)]
pub(in crate::compilation) struct ConstantPostconditions {
    /// Every asserted postcondition of the callable in order, which its checks name by position.
    pub(in crate::compilation) entries: Vec<ConstantContractEntry>,
    /// The checks of the entries that the body doesn't prove.
    pub(in crate::compilation) checks: Vec<ConstantPostconditionCheck>,
}

/// One asserted `ensures` entry of an anonymous callable.
struct AnonymousAssertedPostcondition {
    span: SourceSpan,
    /// What a failed check of the entry shows.
    entry: ConstantContractEntry,
    clause: SyntaxAnchor,
    expression: SyntaxAnchor,
    /// The guards of the `when` groups that enclose the clause.
    guards: Vec<SyntaxAnchor>,
}

/// Builds the checks of the asserted postconditions `entries` that aren't `proven`. Each entry
/// has its source, the template sources of its guards and the template source of its condition.
fn postcondition_checks<S>(
    entries: impl IntoIterator<Item = (SourceSpan, Vec<S>, S)>,
    proven: &std::collections::BTreeSet<SourceSpan>,
    diagnostics: &mut DiagnosticBag,
    mut template: impl FnMut(S) -> Result<DiagnosticResult<Option<CheckedTemplate>>, FactQueryError>,
) -> Result<Vec<ConstantPostconditionCheck>, FactQueryError> {
    let mut checks = Vec::new();

    for (position, (span, guards, condition)) in entries.into_iter().enumerate() {
        if proven.contains(&span) {
            continue;
        }

        let mut checked = |source| {
            let (template, errors) = template(source)?.into_parts();

            diagnostics.add_range(errors);

            Ok::<_, FactQueryError>(template)
        };

        let guards = guards.into_iter().map(&mut checked).collect::<Result<Option<Vec<_>>, _>>()?;

        if let (Some(guards), Some(condition)) = (guards, checked(condition)?) {
            checks.push(ConstantPostconditionCheck {
                entry: u32::try_from(position).expect("postcondition position fits a template"),
                guards,
                condition,
            });
        }
    }

    Ok(checks)
}

/// Describes the contract entry `predicate` that a failed check names, with its `origin`. Only
/// an entry asserted without a message names its condition, over the inputs that `arguments`
/// names.
pub(in crate::compilation) fn contract_entry(
    origin: Option<SourceSpan>,
    predicate: bray_symbols::PredicateSemanticSummary,
    arguments: &Arc<[Option<DiagnosticName>]>,
) -> ConstantContractEntry {
    let condition = (predicate.assertion() == Some(None)).then(|| {
        predicate
            .condition()
            .expect("asserted contract entry retains its checked condition")
    });

    ConstantContractEntry {
        origin,
        condition,
        arguments: Arc::clone(arguments),
    }
}

/// Returns the parameter names of the callable type `ty`.
pub(in crate::compilation) fn parameter_names(
    values: &bray_symbols::SemanticValueStore,
    ty: bray_symbols::TypeId,
) -> Vec<bray_symbols::CallableParameterName> {
    let bray_symbols::TypeData::Callable(callable) = values.type_data(ty) else {
        panic!("callable {ty:?} has a callable type");
    };

    callable.parameters().iter().map(|parameter| parameter.name().clone()).collect()
}

/// Names the inputs of a callable with `explicit` parameters, receiver first, from the parameter
/// names of its callable type. A callable type may list a receiver among its parameters, so the
/// explicit parameters are its last ones.
pub(in crate::compilation) fn argument_names(
    parameters: &[bray_symbols::CallableParameterName],
    receiver: bool,
    explicit: usize,
) -> Arc<[Option<DiagnosticName>]> {
    let explicit = parameters
        .len()
        .checked_sub(explicit)
        .map(|first| &parameters[first..])
        .expect("a callable type lists every explicit parameter");

    receiver
        .then(|| DiagnosticName::keyword(bray_syntax::SyntaxKind::SelfValueKeyword))
        .into_iter()
        .chain(explicit.iter().map(DiagnosticName::of))
        .map(Some)
        .collect()
}
