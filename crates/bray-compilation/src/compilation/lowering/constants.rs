//! What the flow checker knows about constants that depend on generic parameters.

use bray_checker::flow::{CalledBody, value_facts};
use bray_checker::{ConstantReferenceResolution, TypeNormalizer};
use bray_diagnostics::DiagnosticBag;
use bray_symbols::{
    AnyConstantDefinitionId, AnySymbolId, CallFacts, CheckedConstraintKind, ConstantCode, ConstantDefinitionState,
    ConstantInstanceKey, ConstantTermData, ConstantTermId, GenericSubstitutionId, ImplementationRequirementKey,
    SelfTypeContext, TypeData, TypeId,
};

use super::super::Compilation;
use crate::fact::{CancellationToken, FactQueryError};

/// A constant that a condition names, for the arguments of the generic parameters around it.
struct NamedConstant {
    /// The declaration that says what the constant is.
    declaration: AnySymbolId,
    substitution: Option<GenericSubstitutionId>,
    contextual_self: Option<(SelfTypeContext, TypeId)>,
    /// The definition that has the value, when the types tell which one it is.
    instance: Option<ConstantInstanceKey>,
}

impl Compilation {
    /// Returns the type of a constant and no value.
    pub(super) fn declared_constant(
        &self,
        constant: ConstantTermId,
        cancellation: &CancellationToken,
    ) -> Result<CalledBody, FactQueryError> {
        if let ConstantTermData::Code(code) = self.semantic_value_store()?.constant_term_data(constant) {
            return self.waiting_code(code, cancellation);
        }

        let named = self.constant_declaration(constant, &[], cancellation)?;

        self.constant_body(&named, CallFacts::new([], 0, false), cancellation)
    }

    /// Returns the type and the value of a constant. The value can name other constants as long as a type is open.
    /// `constraints` hold in the body that the proof is about.
    pub(super) fn named_constant(
        &self,
        constant: ConstantTermId,
        constraints: &[CheckedConstraintKind],
        cancellation: &CancellationToken,
    ) -> Result<CalledBody, FactQueryError> {
        if let ConstantTermData::Code(code) = self.semantic_value_store()?.constant_term_data(constant) {
            return self.waiting_code(code, cancellation);
        }

        let named = self.constant_declaration(constant, constraints, cancellation)?;

        let facts = match self.constant_value(&named, cancellation)? {
            Some(value) => {
                value_facts(self.semantic_value_store()?, value, 0).map_err(FactQueryError::SemanticValueStore)?
            }
            None => CallFacts::new([], 0, false),
        };

        self.constant_body(&named, facts, cancellation)
    }

    /// Returns the type of a constant expression that waits for generic arguments. Its value is unknown until then.
    fn waiting_code(
        &self,
        code: &ConstantCode,
        cancellation: &CancellationToken,
    ) -> Result<CalledBody, FactQueryError> {
        let TypeData::Callable(callable) = self.semantic_value_store()?.type_data(code.ty) else {
            panic!("code has a callable type: {code:?}");
        };

        let checker = self.checker_context(cancellation)?;

        Ok(CalledBody {
            body: code.owner,
            constant_type: Some(TypeNormalizer::new(&checker, None).normalize_type(callable.result())?),
            facts: CallFacts::new([], 0, false),
            is_selection: false,
        })
    }

    fn constant_body(
        &self,
        named: &NamedConstant,
        facts: CallFacts,
        cancellation: &CancellationToken,
    ) -> Result<CalledBody, FactQueryError> {
        let values = self.semantic_value_store()?;
        let context = self.binding_context(cancellation)?;
        let declared = self.declared_constant_type(&context, named.declaration, cancellation)?;

        let constant_type = declared
            .value()
            .map(|ty| {
                let ty = named
                    .substitution
                    .map_or(Ok(ty), |substitution| values.substitute_type(ty, substitution));

                let ty = match named.contextual_self {
                    Some((context, subject)) => {
                        ty.and_then(|ty| values.substitute_contextual_self(ty, context, subject))
                    }
                    None => ty,
                };

                let checker = self.checker_context(cancellation)?;

                TypeNormalizer::new(&checker, None)
                    .normalize_type(ty.map_err(FactQueryError::SemanticValueStore)?)
                    .map_err(FactQueryError::from)
            })
            .transpose()?;

        Ok(CalledBody {
            body: named.declaration,
            constant_type,
            facts,
            is_selection: false,
        })
    }

    /// Finds the declaration that says what a constant is.
    fn constant_declaration(
        &self,
        constant: ConstantTermId,
        constraints: &[CheckedConstraintKind],
        cancellation: &CancellationToken,
    ) -> Result<NamedConstant, FactQueryError> {
        let values = self.semantic_value_store()?;

        let instance = match values.constant_term_data(constant) {
            ConstantTermData::Parameter(parameter) => {
                return Ok(NamedConstant {
                    declaration: (*parameter).into(),
                    substitution: None,
                    contextual_self: None,
                    instance: None,
                });
            }
            ConstantTermData::DefinitionApplication { definition, substitution, selected_implementation } => {
                ConstantInstanceKey::new(*definition, *substitution, *selected_implementation)
            }
            ConstantTermData::TraitConstant { requirement, member } => {
                let context = self.binding_context(cancellation)?;
                let checker = self.checker_context(cancellation)?;
                let mut normalizer = TypeNormalizer::new(&checker, None);

                let requirement = ImplementationRequirementKey::new(
                    normalizer.normalize_type(requirement.subject())?,
                    normalizer.normalize_trait_application(requirement.trait_application())?,
                );

                let implementation = self.selected_implementation(requirement, constraints, cancellation)?;

                // What is wrong with an implementation is reported where it is declared.
                let selected = match implementation {
                    Some(_) => self.selected_trait_constant_instance(
                        &context,
                        requirement,
                        *member,
                        implementation,
                        &mut DiagnosticBag::new(),
                    )?,
                    None => None,
                };

                let Some(selected) = selected else {
                    let application = values.trait_application_data(requirement.trait_application());

                    return Ok(NamedConstant {
                        declaration: (*member).into(),
                        substitution: Some(application.substitution()),
                        contextual_self: Some((
                            SelfTypeContext::Trait(application.definition()),
                            requirement.subject(),
                        )),
                        instance: None,
                    });
                };

                selected
            }
            other => panic!("{other:?} names no constant"),
        };

        let declaration = instance.definition().into_any();

        let contextual_self = match instance.selected_implementation() {
            Some(implementation) => self.implementation_self_context(declaration, implementation, cancellation)?,
            None => None,
        };

        Ok(NamedConstant {
            declaration,
            substitution: Some(instance.substitution()),
            contextual_self,
            instance: Some(instance),
        })
    }

    fn constant_value(
        &self,
        named: &NamedConstant,
        cancellation: &CancellationToken,
    ) -> Result<Option<ConstantTermId>, FactQueryError> {
        let values = self.semantic_value_store()?;

        let Some(instance) = named.instance else {
            return Ok(None);
        };

        let mut diagnostics = DiagnosticBag::new();

        let resolved = self.resolve_constant_instance_reference(
            instance,
            bray_checker::ConstantEvaluationLimits::default().call_depth(),
            cancellation,
            &mut diagnostics,
        )?;

        if diagnostics.has_errors() {
            return Ok(None);
        }

        let value = match resolved {
            ConstantReferenceResolution::Value(value) => ConstantTermData::Value(value),
            ConstantReferenceResolution::Evaluated(value) => ConstantTermData::Value(value.value()),
            // Another implementation can replace the value that a trait gives.
            ConstantReferenceResolution::Term(_)
                if !matches!(instance.definition(), AnyConstantDefinitionId::TraitMember(_))
                    || instance.selected_implementation().is_some() =>
            {
                let definition = self.constant_definition_with_cancellation(instance.definition(), cancellation)?;

                let ConstantDefinitionState::Defined(definition) = definition.value() else {
                    return Ok(None);
                };

                let Some(term) = definition.term() else {
                    return Ok(None);
                };

                let value = values.substitute_constant_term(term, instance.substitution());

                let value = match named.contextual_self {
                    Some((context, subject)) => value
                        .and_then(|value| values.substitute_contextual_self_in_constant_term(value, context, subject)),
                    None => value,
                };

                return value.map(Some).map_err(FactQueryError::SemanticValueStore);
            }
            _ => return Ok(None),
        };

        values
            .intern_constant_term(value)
            .map(Some)
            .map_err(FactQueryError::SemanticValueStore)
    }
}
