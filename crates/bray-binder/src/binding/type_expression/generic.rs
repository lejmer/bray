use std::sync::Arc;

use bray_compiler_known::RepresentationRole;
use bray_source::{SourceSnapshot, TextRange};
use bray_symbols::{
    CallableContractSymbolId, ConstantExpressionExpectedType, GenericArgument, GenericArgumentTemplate, GenericOwnerId,
    GenericParameterSymbolId, GenericSubstitutionData, GenericSubstitutionShapeError, MemberLookupResult,
    NamedTypeSymbolId, StructSymbolId, TypeData, TypeExpressionTemplate, TypeId,
};
use bray_syntax::{
    GenericArgumentListSyntax, GenericArgumentSyntax, PathSyntax, SourceSyntaxNode, TypeExpressionSyntax,
};

use super::super::name::is_bytes_type_path;
use super::core::TypeExpressionBinder;
use crate::{BindingError, BindingQueryError, BindingQueryResult};

impl<Upstream> TypeExpressionBinder<'_, Upstream> {
    /// Binds explicit call arguments against one candidate's generic parameter list.
    pub fn bind_call_generic_arguments(
        mut self,
        arguments: &[GenericArgumentSyntax],
        parameters: &[GenericParameterSymbolId],
    ) -> BindingQueryResult<bray_diagnostics::DiagnosticResult<Vec<GenericArgumentTemplate>>, Upstream> {
        self.check_cancellation()?;

        let Some(parameters) = parameters.get(..arguments.len()) else {
            return Err(BindingQueryError::Binding(BindingError::GenericSubstitution(
                GenericSubstitutionShapeError::ArgumentCountMismatch {
                    parameter_count: parameters.len(),
                    argument_count: arguments.len(),
                },
            )));
        };

        let arguments = self.bind_generic_argument_syntaxes(arguments, parameters)?;

        self.check_cancellation()?;

        Ok(bray_diagnostics::DiagnosticResult::new(arguments, self.diagnostics))
    }

    /// Binds the generic arguments of a reference to a declaration with these generic parameters. There are none when
    /// their number is wrong, which is reported at `reference` in `source`.
    pub fn bind_reference_arguments(
        mut self,
        parameters: &[GenericParameterSymbolId],
        source: &SourceSnapshot,
        reference: TextRange,
        arguments: Option<&GenericArgumentListSyntax>,
    ) -> BindingQueryResult<bray_diagnostics::DiagnosticResult<Option<Vec<GenericArgumentTemplate>>>, Upstream> {
        let bound = if self.validate_generic_argument_count(source, reference, arguments, parameters.len())? {
            Some(self.bind_generic_arguments(arguments, parameters)?)
        } else {
            None
        };

        Ok(bray_diagnostics::DiagnosticResult::new(bound, self.diagnostics))
    }

    pub(super) fn bind_generic_named_type(
        &mut self,
        syntax: &TypeExpressionSyntax,
    ) -> BindingQueryResult<TypeExpressionTemplate, Upstream> {
        let mut nested = syntax.type_expressions();

        let Some(base) = nested.next() else {
            return Err(syntax_contract(syntax));
        };

        if nested.next().is_some() {
            return Err(syntax_contract(syntax));
        }

        let Some(path) = base.path() else {
            self.diagnostics.add(
                super::diagnostic::generic_diagnostic(
                    base.source(),
                    base.range(),
                    bray_diagnostics::DiagnosticKind::BindingGenericApplicationRequiresName,
                )
                .with_note(bray_diagnostics::DiagnosticNote::new(
                    bray_diagnostics::DiagnosticNoteKind::GenericApplicationRequiresDeclaredName,
                )),
            );

            return self.error_type_template();
        };

        let Some(arguments) = syntax.generic_argument_lists().next() else {
            return Err(syntax_contract(syntax));
        };

        if is_bytes_type_path(&path) {
            if !self.validate_generic_argument_count(path.source(), path.range(), Some(&arguments), 1)? {
                return self.error_type_template();
            }

            let argument = arguments
                .generic_arguments()
                .next()
                .expect("one byte extent follows its checked argument count");

            let element = self.bind_compiler_known_type(RepresentationRole::ScalarU8)?;
            let expected = self.bind_compiler_known_type_id(RepresentationRole::ScalarUsize)?;

            let length = self.bind_constant_argument(&argument, ConstantExpressionExpectedType::Resolved(expected))?;

            return Ok(TypeExpressionTemplate::Array { element: Arc::new(element), length });
        }

        self.bind_named_path(&path, Some(&arguments))
    }

    pub(super) fn bind_named_path(
        &mut self,
        path: &PathSyntax,
        arguments: Option<&GenericArgumentListSyntax>,
    ) -> BindingQueryResult<TypeExpressionTemplate, Upstream> {
        let resolved = self.bind_type_path(path)?;

        self.bind_resolved_type_reference(resolved, path.source(), path.range(), arguments)
    }

    /// Binds an already resolved type qualifier and checks its explicit generic arguments.
    ///
    /// `reference` locates the qualifier in `source` for diagnostics.
    pub fn bind_type_reference(
        mut self,
        symbol: bray_symbols::AnySymbolId,
        source: &SourceSnapshot,
        reference: TextRange,
        arguments: Option<&GenericArgumentListSyntax>,
    ) -> BindingQueryResult<bray_diagnostics::DiagnosticResult<TypeExpressionTemplate>, Upstream> {
        let resolved = crate::lookup::classify_type(crate::lookup::ResolvedName::Surface(symbol))
            .map(MemberLookupResult::Found)
            .unwrap_or(MemberLookupResult::NotFound);

        let ty = self.bind_resolved_type_reference(resolved, source, reference, arguments)?;

        Ok(bray_diagnostics::DiagnosticResult::new(ty, self.diagnostics))
    }

    fn bind_resolved_type_reference(
        &mut self,
        resolved: MemberLookupResult<crate::lookup::ResolvedTypeName, crate::lookup::ResolvedName>,
        source: &SourceSnapshot,
        reference: TextRange,
        arguments: Option<&GenericArgumentListSyntax>,
    ) -> BindingQueryResult<TypeExpressionTemplate, Upstream> {
        let expected = match &resolved {
            MemberLookupResult::Found(crate::lookup::ResolvedTypeName::Named(definition)) => {
                self.named_type_parameters(*definition)?.len()
            }
            MemberLookupResult::Found(crate::lookup::ResolvedTypeName::CallableContract(definition)) => {
                self.callable_contract_parameters(*definition)?.len()
            }
            MemberLookupResult::Found(
                crate::lookup::ResolvedTypeName::GenericParameter(_)
                | crate::lookup::ResolvedTypeName::TraitMember(_)
                | crate::lookup::ResolvedTypeName::InherentMember(_)
                | crate::lookup::ResolvedTypeName::TraitFulfillment(_),
            ) => 0,
            _ => return self.error_type_template(),
        };

        if !self.validate_generic_argument_count(source, reference, arguments, expected)? {
            return self.error_type_template();
        }

        match resolved {
            MemberLookupResult::Found(crate::lookup::ResolvedTypeName::Named(definition)) => {
                self.bind_named_type(definition, arguments)
            }
            MemberLookupResult::Found(crate::lookup::ResolvedTypeName::CallableContract(definition)) => {
                self.bind_callable_contract(definition, source, reference, arguments)
            }
            MemberLookupResult::Found(crate::lookup::ResolvedTypeName::GenericParameter(parameter)) => {
                let ty = self.intern_type(TypeData::TypeParameter(parameter))?;

                // A parameter of a refined trait stands for its argument in the application that the refinement refines.
                let Some(application) = self.refined_application else {
                    return Ok(TypeExpressionTemplate::Resolved(ty));
                };

                self.semantic_values
                    .substitute_type(ty, self.semantic_values.trait_application_data(application).substitution())
                    .map(TypeExpressionTemplate::Resolved)
                    .map_err(BindingQueryError::SemanticValue)
            }
            MemberLookupResult::Found(crate::lookup::ResolvedTypeName::TraitMember(member)) => {
                self.bind_contextual_trait_type_member(member)
            }
            MemberLookupResult::Found(crate::lookup::ResolvedTypeName::InherentMember(member)) => {
                self.bind_type_definition(member.into(), source, reference)
            }
            MemberLookupResult::Found(crate::lookup::ResolvedTypeName::TraitFulfillment(member)) => {
                self.bind_type_definition(member.into(), source, reference)
            }
            MemberLookupResult::NotFound
            | MemberLookupResult::UndeclaredDependency
            | MemberLookupResult::WrongKind(_)
            | MemberLookupResult::Ambiguous(_)
            | MemberLookupResult::Inaccessible(_)
            | MemberLookupResult::Malformed(_) => self.error_type_template(),
        }
    }

    pub(super) fn bind_callable_contract(
        &mut self,
        definition: CallableContractSymbolId,
        source: &SourceSnapshot,
        reference: TextRange,
        arguments: Option<&GenericArgumentListSyntax>,
    ) -> BindingQueryResult<TypeExpressionTemplate, Upstream> {
        let parameters = self.callable_contract_parameters(definition)?;
        let arguments = self.bind_generic_arguments(arguments, &parameters)?;
        let target = self.bind_type_definition(definition.into(), source, reference)?;

        if parameters.is_empty() {
            return Ok(target);
        }

        Ok(TypeExpressionTemplate::CallableContract {
            definition,
            target: Arc::new(target),
            parameters: Arc::from(parameters),
            arguments: Arc::from(arguments),
        })
    }

    /// Reports a definition that depends on itself through this reference, and returns `None` for it.
    pub(super) fn reported_cycle<T>(
        &mut self,
        result: BindingQueryResult<T, Upstream>,
        source: &SourceSnapshot,
        reference: TextRange,
    ) -> BindingQueryResult<Option<T>, Upstream> {
        match result {
            Err(BindingQueryError::Upstream(error)) if self.imports.is_cycle(&error) => {
                self.diagnostics
                    .add(super::diagnostic::cyclic_type_definition_diagnostic(source, reference));

                Ok(None)
            }
            result => result.map(Some),
        }
    }

    fn bind_type_definition(
        &mut self,
        definition: bray_symbols::AnySymbolId,
        source: &SourceSnapshot,
        reference: TextRange,
    ) -> BindingQueryResult<TypeExpressionTemplate, Upstream> {
        let value = self.imports.type_definition_value(definition);

        let Some(value) = self.reported_cycle(value, source, reference)? else {
            return self.error_type_template();
        };

        self.diagnostics.add_range(value.diagnostics().iter().cloned());

        Ok(value.value().clone())
    }

    pub(super) fn bind_named_type(
        &mut self,
        definition: NamedTypeSymbolId,
        arguments: Option<&GenericArgumentListSyntax>,
    ) -> BindingQueryResult<TypeExpressionTemplate, Upstream> {
        let parameters = self.named_type_parameters(definition)?;
        let arguments = self.bind_generic_arguments(arguments, &parameters)?;

        let resolved_arguments = arguments
            .iter()
            .map(GenericArgumentTemplate::resolved_argument)
            .collect::<Option<Vec<_>>>();

        let generator = self.symbols.compiler_known_provider().internal_type("GeneratorSurface") == Some(definition);

        let Some(resolved_arguments) = resolved_arguments else {
            assert!(!generator, "compiler-owned generator surfaces retain a resolved element type");

            return Ok(TypeExpressionTemplate::Named {
                definition,
                parameters: Arc::from(parameters),
                arguments: Arc::from(arguments),
            });
        };

        if generator {
            let [GenericArgument::Type(element)] = resolved_arguments.as_slice() else {
                panic!("compiler-owned generator surface has exactly one type argument");
            };

            return self
                .intern_type(TypeData::Generator(*element))
                .map(TypeExpressionTemplate::Resolved);
        }

        let Some(owner) = GenericOwnerId::try_new(definition.into_any()) else {
            return Err(BindingQueryError::Binding(BindingError::GenericOwnerUnavailable(
                definition.into_any(),
            )));
        };

        let substitution = GenericSubstitutionData::try_new(owner, parameters, resolved_arguments)
            .map_err(|error| BindingQueryError::Binding(BindingError::GenericSubstitution(error)))?;

        let substitution = self
            .semantic_values
            .intern_generic_substitution(substitution)
            .map_err(BindingQueryError::SemanticValue)?;

        self.intern_type(TypeData::Named { definition, substitution })
            .map(TypeExpressionTemplate::Resolved)
    }

    pub(super) fn bind_compiler_known_type(
        &mut self,
        role: RepresentationRole,
    ) -> BindingQueryResult<TypeExpressionTemplate, Upstream> {
        let definition = self
            .symbols
            .compiler_known_provider()
            .role_registry()
            .representation_symbol::<StructSymbolId>(role)
            .ok_or(BindingQueryError::Binding(
                BindingError::CompilerKnownRepresentationUnavailable(role),
            ))?;

        self.bind_named_type(definition.into(), None)
    }

    pub(super) fn bind_compiler_known_type_id(
        &mut self,
        role: RepresentationRole,
    ) -> BindingQueryResult<TypeId, Upstream> {
        let template = self.bind_compiler_known_type(role)?;

        self.require_resolved_type(&template)
    }

    pub(super) fn validate_generic_argument_count(
        &mut self,
        source: &SourceSnapshot,
        reference: TextRange,
        arguments: Option<&GenericArgumentListSyntax>,
        expected: usize,
    ) -> BindingQueryResult<bool, Upstream> {
        let actual = arguments.map_or(0, |arguments| arguments.generic_arguments().count());

        if expected == actual {
            return Ok(true);
        }

        self.diagnostics.add(
            super::diagnostic::generic_argument_count_diagnostic(source, reference, expected, actual)
                .map_err(|cause| BindingQueryError::Binding(BindingError::GenericSubstitution(cause)))?,
        );

        Ok(false)
    }

    pub(super) fn bind_generic_arguments(
        &mut self,
        arguments: Option<&GenericArgumentListSyntax>,
        parameters: &[GenericParameterSymbolId],
    ) -> BindingQueryResult<Vec<GenericArgumentTemplate>, Upstream> {
        let Some(arguments) = arguments else {
            return if parameters.is_empty() {
                Ok(Vec::new())
            } else {
                Err(BindingQueryError::Binding(BindingError::GenericSubstitution(
                    GenericSubstitutionShapeError::ArgumentCountMismatch {
                        parameter_count: parameters.len(),
                        argument_count: 0,
                    },
                )))
            };
        };

        let arguments = arguments.generic_arguments().collect::<Vec<_>>();

        self.bind_generic_argument_syntaxes(&arguments, parameters)
    }

    fn bind_generic_argument_syntaxes(
        &mut self,
        arguments: &[GenericArgumentSyntax],
        parameters: &[GenericParameterSymbolId],
    ) -> BindingQueryResult<Vec<GenericArgumentTemplate>, Upstream> {
        if arguments.len() != parameters.len() {
            return Err(BindingQueryError::Binding(BindingError::GenericSubstitution(
                GenericSubstitutionShapeError::ArgumentCountMismatch {
                    parameter_count: parameters.len(),
                    argument_count: arguments.len(),
                },
            )));
        }

        arguments
            .iter()
            .zip(parameters.iter().copied())
            .map(|(argument, parameter)| match parameter {
                GenericParameterSymbolId::Type(_) => {
                    let ty = if let Some(ty) = argument.type_expressions().next() {
                        self.bind_type(&ty)?
                    } else {
                        self.diagnostics.add(
                            super::diagnostic::generic_diagnostic(
                                argument.source(),
                                argument.range(),
                                bray_diagnostics::DiagnosticKind::BindingGenericArgumentMustBeType,
                            )
                            .with_note(bray_diagnostics::DiagnosticNote::new(
                                bray_diagnostics::DiagnosticNoteKind::GenericArgumentRequiresType,
                            )),
                        );

                        self.error_type_template()?
                    };

                    Ok(GenericArgumentTemplate::Type(ty))
                }
                GenericParameterSymbolId::Const(parameter) => self
                    .bind_constant_argument(argument, ConstantExpressionExpectedType::GenericParameter(parameter))
                    .map(GenericArgumentTemplate::Constant),
            })
            .collect()
    }
}

fn syntax_contract<Upstream>(syntax: &TypeExpressionSyntax) -> BindingQueryError<Upstream> {
    BindingQueryError::Binding(BindingError::SyntaxContract(bray_declarations::SyntaxAnchor::from_node(syntax)))
}
