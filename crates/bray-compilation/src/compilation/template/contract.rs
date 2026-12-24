use std::sync::Arc;

use bray_binder::{BindingQueryContext, SymbolQueryProvider};
use bray_bound_tree::{BoundUnitKey, CheckedTemplate, CheckedTemplateInputKind, CheckedTemplateKind};
use bray_checker::{ConstantCallTarget, ConstantContractEntry};
use bray_diagnostics::{DiagnosticBag, DiagnosticName, DiagnosticResult};
use bray_package_interface::InterfaceConstantCode;
use bray_source::SourceSpan;
use bray_symbols::{
    CallableContractTemplate, CallableContractTemplateQuery, CallableDefinitionId, CallableSignatureQuery,
    GenericDeclarationTemplateQuery, GenericOwnerId, SymbolOrdinal, SymbolQueryRequest,
};

use super::{SourceTemplateInput, callable_template_inputs, generic_template_inputs, template_result};
use crate::compilation::{
    Compilation,
    binder::{binding_query_error, imported_declaration_template_at},
    constant::imported_code,
};
use crate::fact::{CancellationToken, FactQueryError};

/// One asserted `ensures` entry of a source callable.
pub(in crate::compilation) struct AssertedPostconditionEntry {
    pub(in crate::compilation) ordinal: SymbolOrdinal,
    /// The entry's checked meaning, with its assertion.
    pub(in crate::compilation) predicate: bray_symbols::PredicateSemanticSummary,
    /// The guards of every group that encloses the entry.
    pub(in crate::compilation) guards: Vec<SymbolOrdinal>,
    /// Whether the entry comes from the trait member that the callable fulfills.
    pub(in crate::compilation) is_inherited: bool,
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
            .resolve_symbol_query(SymbolQueryRequest::<bray_symbols::CallablePredicateContractsQuery>::new(
                callable,
            ))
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

        // The entries past the callable's own contract come from the trait member that it fulfills, which has no guards
        // around them.
        let first = crate::compilation::binder::own_entry_count(&binding, callable).map_err(binding_query_error)?;

        let entries = asserted
            .into_iter()
            .map(|(ordinal, predicate)| {
                let is_inherited = ordinal.raw() >= first;

                AssertedPostconditionEntry {
                    ordinal,
                    predicate,
                    guards: if is_inherited {
                        Vec::new()
                    } else {
                        template.enclosing_guards(ordinal)
                    },
                    is_inherited,
                }
            })
            .collect();

        Ok(DiagnosticResult::new(entries, diagnostics))
    }

    /// Returns whether the contract conditions of the declared callable `callable` read a
    /// receiver, and the names of the parameters that they read after it.
    pub(in crate::compilation) fn declared_condition_parameters(
        &self,
        callable: bray_symbols::CallableSymbolId,
        cancellation: &CancellationToken,
    ) -> Result<(bool, Vec<bray_symbols::CallableParameterName>), FactQueryError> {
        let signature = self
            .binding_context(cancellation)?
            .resolve_symbol_query(SymbolQueryRequest::<CallableSignatureQuery>::new(callable))
            .map_err(binding_query_error)?;

        // An imported parameter keeps its name only in the callable type.
        let parameters = match signature.value().callable_type() {
            bray_symbols::TypeExpressionTemplate::Callable(callable) => {
                callable.parameters().iter().map(|parameter| parameter.name().clone()).collect()
            }
            bray_symbols::TypeExpressionTemplate::Resolved(ty) => parameter_names(self.semantic_value_store()?, *ty),
            ty => panic!("callable {callable:?} has a callable type, not {ty:?}"),
        };

        Ok((
            signature.value().receiver().is_some(),
            explicit_parameters(&parameters, signature.value().parameters().len()).to_vec(),
        ))
    }

    /// Returns the callable type of the anonymous callable `key`.
    pub(in crate::compilation) fn anonymous_callable_type(
        &self,
        key: &BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<bray_symbols::TypeId, FactQueryError> {
        let declared = self.declared_value_type_templates_with_cancellation(key.clone(), cancellation)?;

        let template = declared
            .result()
            .value()
            .callable_type()
            .expect("anonymous callable retains its checked callable type");

        super::resolved_input_type(self, template)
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

        if let Some(address) = binding.imported_semantic_address(owner).map_err(binding_query_error)? {
            return imported_declaration_template_at(&binding, address, CheckedTemplateKind::CallableContract, ordinal)
                .map(|template| template.map(|template| template.map(|template| template.template().clone())))
                .map_err(binding_query_error);
        }

        // An entry past the member's own contract is one that it takes on from the trait member it fulfills.
        if let Some(fulfilled) =
            crate::compilation::implementation::FulfilledMember::of(&binding, callable.callable_symbol())
                .map_err(binding_query_error)?
            && let first = crate::compilation::binder::own_entry_count(&binding, callable.callable_symbol())
                .map_err(binding_query_error)?
            && ordinal.raw() >= first
        {
            let requirement = CallableDefinitionId::try_new(fulfilled.requirement.into_any())
                .expect("a trait member is a callable definition");

            let (template, diagnostics) = self
                .declared_predicate_template(requirement, SymbolOrdinal::new(ordinal.raw() - first), cancellation)?
                .into_parts();

            let template = template
                .map(|template| fulfilled.apply(&binding, &template))
                .transpose()
                .map_err(binding_query_error)?;

            return Ok(DiagnosticResult::new(template, diagnostics));
        }

        let source = binding
            .resolve_symbol_query(SymbolQueryRequest::<CallableContractTemplateQuery>::new(
                callable.callable_symbol(),
            ))
            .map_err(binding_query_error)?;

        let signature = binding
            .resolve_symbol_query(SymbolQueryRequest::<CallableSignatureQuery>::new(callable.callable_symbol()))
            .map_err(binding_query_error)?;

        let diagnostics = DiagnosticBag::merged_all([source.diagnostics(), signature.diagnostics()]);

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

        predicate.into_parts().0.expect("checked contract entry retains its meaning");

        let generic = if let Some(owner) = GenericOwnerId::try_new(owner) {
            let generic = binding
                .resolve_symbol_query(SymbolQueryRequest::<GenericDeclarationTemplateQuery>::new(owner))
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

        let key = BoundUnitKey::contract_clause(owner, expression.unit_syntax())
            .expect("callable owns its selected contract clause");

        let built = self.checked_source_template(
            key,
            CheckedTemplateKind::CallableContract,
            expression.expression().syntax(),
            callable_template_inputs(self, signature.value(), generic)?,
            cancellation,
        )?;

        Ok(template_result(&built))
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
                    .resolve_symbol_query(SymbolQueryRequest::<bray_symbols::CallablePredicateContractsQuery>::new(
                        callable.definition().callable_symbol(),
                    ))
                    .map_err(binding_query_error)?;

                if clauses.diagnostics().has_errors() {
                    return Ok(DiagnosticResult::new(None, clauses.diagnostics().clone()));
                }

                let clause = clauses
                    .value()
                    .iter()
                    .filter(|clause| clause.kind() == bray_symbols::CallableContractClauseKind::Requires)
                    .nth(index)
                    .expect("constant invocation retains its selected requirement");

                self.declared_predicate_template(callable.definition(), clause.ordinal(), cancellation)
            }
            ConstantCallTarget::Code(lambda) => {
                let Some(owner) = &self.constant_code_unit(lambda) else {
                    let code = InterfaceConstantCode::NestedRequirement {
                        code: lambda.ordinal,
                        index: u32::try_from(index)
                            .expect("a lambda expression has fewer conditions than source bytes"),
                    };

                    let address = imported_code(&binding, lambda, code)?;

                    return Ok(self.imported_constant_code(address, cancellation)?.0);
                };

                let syntax = self.execution_declaration_node(owner.source())?;

                let (clause, expression) = crate::compilation::binder::callable_requirement_source(syntax, index);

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
        let key = Self::callable_clause_key(owner, clause);
        let declared = self.declared_value_type_templates_with_cancellation(key.clone(), cancellation)?;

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
                    .find(|evidence| evidence.term() == bray_bound_tree::DeclaredValueTypeTerm::Value(reference))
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

        let built =
            self.checked_source_template(key, CheckedTemplateKind::CallableContract, expression, inputs, cancellation)?;

        Ok(template_result(&built))
    }
}

/// Returns the condition that a failed check of the contract entry `predicate` names. Only an
/// entry asserted without a message names it.
fn asserted_condition(predicate: bray_symbols::PredicateSemanticSummary) -> Option<bray_symbols::ConstantTermId> {
    (predicate.assertion() == Some(None)).then(|| {
        predicate
            .condition()
            .expect("asserted contract entry retains its checked condition")
    })
}

/// Describes the contract entry `predicate` that a failed check names, with its `origin`. Its
/// condition reads the inputs that `arguments` names.
pub(in crate::compilation) fn contract_entry(
    origin: Option<SourceSpan>,
    predicate: bray_symbols::PredicateSemanticSummary,
    arguments: Arc<[Option<DiagnosticName>]>,
) -> ConstantContractEntry {
    ConstantContractEntry {
        origin,
        condition: asserted_condition(predicate),
        arguments,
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

/// Returns the last `explicit` of the parameter names of a callable type. A callable type may
/// list a receiver among its parameters, so the explicit parameters are its last ones.
pub(in crate::compilation) fn explicit_parameters(
    parameters: &[bray_symbols::CallableParameterName],
    explicit: usize,
) -> &[bray_symbols::CallableParameterName] {
    parameters
        .len()
        .checked_sub(explicit)
        .map(|first| &parameters[first..])
        .expect("a callable type lists every explicit parameter")
}
