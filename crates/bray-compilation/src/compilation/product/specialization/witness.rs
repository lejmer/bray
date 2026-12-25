use std::collections::BTreeMap;

use bray_codegen::CodegenImplementationWitness;
use bray_symbols::{
    AnySymbolId, ConstraintChoice, ConstraintReference, GenericOwnerId, GenericSubstitutionId,
    ImplementationInstanceData, ImplementationInstanceId, ImplementationRequirementKey, ImplementationSelection,
};

use super::instance::ConcreteCodegenInstance;
use crate::compilation::CodegenPreparationError;
use crate::compilation::Compilation;
use crate::compilation::implementation::implementation_instance_requirement;
use crate::compilation::product::realization::substitute_contextual_self_in_substitution;
use crate::compilation::product::{ProductDataKind, ProductQueryContext, ProductQueryFailure};
use crate::fact::{CancellationToken, FactQueryError};

impl Compilation {
    pub(super) fn concrete_codegen_matching_witness(
        &self,
        witnesses: impl IntoIterator<Item = ImplementationInstanceId>,
        requirement: ImplementationRequirementKey,
        cancellation: &CancellationToken,
    ) -> Result<Option<ImplementationInstanceId>, CodegenPreparationError> {
        for witness in witnesses {
            if requirement == self.concrete_codegen_witness_requirement(witness, cancellation)? {
                return Ok(Some(witness));
            }
        }

        Ok(None)
    }

    fn concrete_codegen_witness_requirement(
        &self,
        witness: ImplementationInstanceId,
        cancellation: &CancellationToken,
    ) -> Result<ImplementationRequirementKey, CodegenPreparationError> {
        let binding_context = self.binding_context(cancellation)?;

        implementation_instance_requirement(&binding_context, witness).map_err(CodegenPreparationError::from)
    }

    pub(in crate::compilation::product) fn concrete_codegen_forwarded_constraint_witnesses(
        &self,
        owner: &ConcreteCodegenInstance,
        symbol: AnySymbolId,
        substitution: GenericSubstitutionId,
        direct_witnesses: &[ImplementationInstanceId],
        cancellation: &CancellationToken,
    ) -> Result<Vec<ImplementationInstanceId>, CodegenPreparationError> {
        let available = direct_witnesses
            .iter()
            .chain(owner.implementation_witnesses())
            .copied()
            .collect::<Vec<_>>();

        self.concrete_codegen_callable_witnesses(symbol, substitution, &available, cancellation)
    }

    /// Returns the implementations that satisfy the trait constraints of a callable and of the type or implementation
    /// that contains it.
    pub(in crate::compilation::product) fn concrete_codegen_callable_witnesses(
        &self,
        symbol: AnySymbolId,
        substitution: GenericSubstitutionId,
        available: &[ImplementationInstanceId],
        cancellation: &CancellationToken,
    ) -> Result<Vec<ImplementationInstanceId>, CodegenPreparationError> {
        let mut forwarded = Vec::new();

        // A member also dispatches through the constraints of the type or the implementation that contains it.
        for declaration in self.constrained_declarations(symbol, cancellation)? {
            forwarded.extend(self.concrete_codegen_constraint_witnesses(
                declaration,
                substitution,
                available,
                cancellation,
            )?);
        }

        Ok(forwarded)
    }

    pub(in crate::compilation::product) fn concrete_codegen_implementation_constraint_witnesses(
        &self,
        implementation: ImplementationInstanceId,
        cancellation: &CancellationToken,
    ) -> Result<Vec<ImplementationInstanceId>, CodegenPreparationError> {
        let values = self.semantic_value_store()?;

        let instance = values.implementation_instance_data(implementation);

        let owner = GenericOwnerId::try_new(instance.definition().into_any()).ok_or_else(|| {
            ProductQueryFailure::missing(
                ProductQueryContext::Implementation(implementation),
                ProductDataKind::GenericOwner,
            )
        })?;

        self.concrete_codegen_constraint_witnesses(owner, instance.substitution(), &[], cancellation)
    }

    /// Replaces the associated types in a requirement, such as `[i32; 3](Iterable).Cursor`, with the types that the
    /// available implementations and the declared ones give them.
    pub(super) fn normalize_codegen_requirement(
        &self,
        available: &[ImplementationInstanceId],
        requirement: ImplementationRequirementKey,
        cancellation: &CancellationToken,
    ) -> Result<ImplementationRequirementKey, CodegenPreparationError> {
        let context = self
            .checker_context(cancellation)?
            .with_implementation_witnesses(available.iter().copied());

        let mut normalizer = bray_checker::TypeNormalizer::new(&context, None);

        let subject = normalizer
            .normalize_type(requirement.subject())
            .map_err(crate::compilation::product::realization::codegen_checker_error)?;

        let application = normalizer
            .normalize_trait_application(requirement.trait_application())
            .map_err(crate::compilation::product::realization::codegen_checker_error)?;

        let diagnostics = normalizer.take_diagnostics();

        if diagnostics.has_errors() {
            return Err(CodegenPreparationError::Diagnostics(diagnostics));
        }

        Ok(ImplementationRequirementKey::new(subject, application))
    }

    pub(in crate::compilation::product) fn concrete_codegen_requirement_witness(
        &self,
        available: impl IntoIterator<Item = ImplementationInstanceId>,
        requirement: ImplementationRequirementKey,
        cancellation: &CancellationToken,
    ) -> Result<ImplementationInstanceId, CodegenPreparationError> {
        let available = available.into_iter().collect::<Vec<_>>();
        let requirement = self.normalize_codegen_requirement(&available, requirement, cancellation)?;
        let realized = self.realize_codegen_requirement(requirement)?;

        if let Some(witness) = self.concrete_codegen_matching_witness(available, realized, cancellation)? {
            return Ok(witness);
        }

        // Selection matches implementation headers as they are written, so it takes the requirement as written too.

        let selection = self.implementation_selection_result_with_cancellation(requirement, cancellation)?;

        if selection.diagnostics().has_errors() {
            return Err(CodegenPreparationError::Diagnostics(selection.diagnostics().clone()));
        }

        let ImplementationSelection::Selected(witness) = selection.value() else {
            panic!(
                "product ImplementationSelectionMismatch construction failed: requirement={:?}, actual={:?}",
                requirement,
                selection.value()
            );
        };

        self.realize_codegen_witness(*witness)
    }

    /// Returns the implementations that satisfy the trait constraints of a declaration. Those that the substitution
    /// states come first, then the `available` ones, and then the ones that this package selects.
    pub(in crate::compilation::product) fn concrete_codegen_constraint_witnesses(
        &self,
        owner: GenericOwnerId,
        substitution: GenericSubstitutionId,
        available: &[ImplementationInstanceId],
        cancellation: &CancellationToken,
    ) -> Result<Vec<ImplementationInstanceId>, CodegenPreparationError> {
        let (requirements, diagnostics) = self.constraint_requirements(owner, substitution, cancellation)?.into_parts();

        if diagnostics.has_errors() {
            return Err(CodegenPreparationError::Diagnostics(diagnostics));
        }

        let data = self.semantic_value_store()?.generic_substitution_data(substitution);

        requirements
            .into_iter()
            .map(
                |requirement| match data.choice(&ConstraintReference::new(owner, requirement.position)) {
                    Some(ConstraintChoice::Implementation { implementation, nested }) => {
                        let instance = self.stated_implementation_instance(
                            *implementation,
                            nested,
                            requirement.required,
                            cancellation,
                        )?;

                        self.realize_codegen_witness(instance)
                    }
                    Some(choice @ ConstraintChoice::Constraint { .. }) => {
                        panic!("a concrete instance names the implementations of its constraints: {choice:?}")
                    }
                    None => self.concrete_codegen_requirement_witness(
                        available.iter().copied(),
                        requirement.required,
                        cancellation,
                    ),
                },
            )
            .collect()
    }

    pub(super) fn concrete_codegen_demand_witnesses(
        &self,
        witnesses: &[ImplementationInstanceId],
        owner_substitution: Option<GenericSubstitutionId>,
        contextual_self: Option<(bray_symbols::SelfTypeContext, bray_symbols::TypeId)>,
    ) -> Result<Vec<ImplementationInstanceId>, CodegenPreparationError> {
        let values = self.semantic_value_store()?;

        witnesses
            .iter()
            .map(|witness| -> Result<_, CodegenPreparationError> {
                let data = values.implementation_instance_data(*witness);

                let substitution = match owner_substitution {
                    Some(owner) => values
                        .substitute_generic_substitution(data.substitution(), owner)
                        .map_err(FactQueryError::SemanticValueStore)?,
                    None => data.substitution(),
                };

                let substitution = substitute_contextual_self_in_substitution(values, substitution, contextual_self)?;

                let substitution = self.realize_codegen_substitution(substitution)?;

                values
                    .intern_implementation_instance(ImplementationInstanceData::new(data.definition(), substitution))
                    .map_err(|error| FactQueryError::SemanticValueStore(error).into())
            })
            .collect()
    }

    pub(in crate::compilation::product) fn concrete_codegen_witnesses(
        &self,
        witnesses: impl IntoIterator<Item = ImplementationInstanceId>,
        cancellation: &CancellationToken,
    ) -> Result<Vec<(CodegenImplementationWitness, ImplementationInstanceId)>, CodegenPreparationError> {
        let values = self.semantic_value_store()?;
        let binding_context = self.binding_context(cancellation)?;
        let mut concrete = BTreeMap::new();

        for witness in witnesses {
            let witness = self.realize_codegen_witness(witness)?;
            let data = values.implementation_instance_data(witness);

            let definition = self.portable_codegen_symbol_key(&binding_context, data.definition().into_any())?;

            let specialization = self.codegen_specialization(data.substitution())?;

            let identity =
                CodegenImplementationWitness::try_new(definition.clone(), specialization).unwrap_or_else(|| {
                    let actual = definition.kind();

                    panic!(
                        "implementation witness requires an implementation key: key={definition:?}, actual={actual:?}"
                    );
                });

            match concrete.insert(identity.clone(), witness) {
                Some(existing) if existing != witness => {
                    panic!(
                        "product ConflictingImplementationWitness construction failed: identity={:?}, existing={:?}, actual={:?}",
                        identity, existing, witness
                    );
                }
                Some(_) | None => {}
            }
        }

        Ok(concrete.into_iter().collect())
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::codegen::test_support::{
        imported_consumer, reachability_for_compilation, unchecked_imported_consumer,
    };
    use bray_diagnostics::{DiagnosticArg, DiagnosticKind, DiagnosticNote, DiagnosticNoteKind};
    use bray_ir::MirUnitKey;

    /// A type whose destructor or finalizer calls a trait member through a constraint of the type.
    fn ending_library(visibility: &str, end: &str) -> String {
        format!(
            r#"
            module templates;

            {visibility}trait Ending
            {{
                func end()
                    executes(pure, total);
            }}

            struct Owner<T>
                with(T: Ending)
            {{
                internal value: T;

                {end}

                func peek() -> &T
                {{
                    return &self.value;
                }}
            }}

            struct Child {{}}

            impl ChildEnding = Child(Ending)
            {{
                func end()
                    executes(pure, total) {{}}
            }}

            func make() -> Owner<Child>
            {{
                return {{ value = Child {{}} }};
            }}

            func finish<T>(pos owner: Owner<T>)
                with(T: Ending, disposable<T>())
            {{
                owner.peek().end();
            }}

            struct Holder
            {{
                internal owner: Owner<Child>;
            }}

            func make_holder() -> Holder
            {{
                return {{ owner = make() }};
            }}

            struct Pair<T>
            {{
                internal first: T;
                internal second: T;
            }}

            impl PairEnding = Pair<T>(Ending)
                with(T: Ending)
            {{
                func end()
                    executes(pure, total)
                {{
                    self.first.end();
                    self.second.end();
                }}
            }}

            func make_nested() -> Owner<Pair<Child>>
            {{
                return {{ value = Pair<Child> {{ first = Child {{}}, second = Child {{}} }} }};
            }}
            "#
        )
    }

    #[test]
    fn an_imported_value_uses_the_implementations_of_its_type() {
        // An implementation of the consumer satisfies the same constraint, and must not be mixed in.
        let own = "impl OtherEnding = example.dependency.templates.Child(example.dependency.templates.Ending) { func end() executes(pure, total) {} }";

        for (visibility, declaration) in [("", ""), ("internal ", ""), ("", own)] {
            for end in [
                "destruct() { self.value.end(); }",
                "finalize() { self.value.end(); }",
            ] {
                for body in [
                    "let owner = example.dependency.templates.make(); _ = owner.peek();",
                    "example.dependency.templates.finish(example.dependency.templates.make());",
                    "let owners = [example.dependency.templates.make()]; _ = owners;",
                    "_ = example.dependency.templates.make_holder();",
                    "let owner = example.dependency.templates.make_nested(); _ = owner.peek();",
                ] {
                    let consumer = imported_consumer(
                        &ending_library(visibility, end),
                        &format!(
                            "module app;\n\nusing example.dependency.templates;\n\n{declaration}\n\nfunc main()\n{{\n{body}\n}}\n"
                        ),
                    );

                    let reachability = reachability_for_compilation(
                        &consumer,
                        crate::BuildConfiguration::Development.codegen_options(),
                    );

                    let own_bodies = reachability
                        .graph()
                        .instances()
                        .iter()
                        .filter(|instance| matches!(instance.key().template(), MirUnitKey::Bound(_)))
                        .count();

                    assert_eq!(own_bodies, 1, "only `main` is a body of the consumer: {end}, {body}");
                }
            }
        }
    }

    #[test]
    fn a_generic_trait_member_uses_the_implementations_of_its_arguments() {
        let consumer = imported_consumer(
            r#"
                module templates;

                trait Ending
                {
                    func end()
                        executes(pure, total);
                }

                struct Owner<T>
                    with(T: Ending)
                {
                    internal value: T;

                    func peek() -> &T
                    {
                        return &self.value;
                    }
                }

                struct Child {}

                impl ChildEnding = Child(Ending)
                {
                    func end()
                        executes(pure, total) {}
                }

                func make() -> Owner<Child>
                {
                    return { value = Child {} };
                }

                trait Visitor
                {
                    func visit<T>(pos owner: &Owner<T>)
                        with(T: Ending);
                }

                struct Walker {}

                impl WalkerVisitor = Walker(Visitor)
                {
                    func visit<T>(pos owner: &Owner<T>)
                        with(T: Ending)
                    {
                        owner.peek().end();
                    }
                }

                func make_walker() -> Walker
                {
                    return {};
                }
            "#,
            r#"
                module app;

                using example.dependency.templates;
                using example.dependency.templates.WalkerVisitor;

                func main()
                {
                    let owner = example.dependency.templates.make();

                    example.dependency.templates.make_walker().visit(&owner);
                }
            "#,
        );

        for configuration in [
            crate::BuildConfiguration::Development,
            crate::BuildConfiguration::Release,
        ] {
            reachability_for_compilation(&consumer, configuration.codegen_options());
        }
    }

    #[test]
    fn types_with_different_implementations_differ() {
        let library = ending_library("", "destruct() { self.value.end(); }");

        let consumer = |declarations: &str| {
            format!(
                r#"
                module app;
                using example.dependency.templates;
                {declarations}

                func take(pos owner: example.dependency.templates.Owner<example.dependency.templates.Child>)
                {{
                    _ = owner.peek();
                }}

                func peek<T>(pos owner: &example.dependency.templates.Owner<T>)
                    with(T: example.dependency.templates.Ending)
                {{
                    owner.peek().end();
                }}

                func main()
                {{
                    let owner = example.dependency.templates.make();

                    peek(&owner);
                    take(owner);
                }}
                "#
            )
        };

        imported_consumer(&library, &consumer("using example.dependency.templates.ChildEnding;"));

        let mixed = unchecked_imported_consumer(
            &library,
            &consumer(
                "impl OtherEnding = example.dependency.templates.Child(example.dependency.templates.Ending) { func end() executes(pure, total) {} }",
            ),
            &[],
        );

        let diagnostics = mixed.check_diagnostics().iter().collect::<Vec<_>>();

        assert_eq!(diagnostics.len(), 2, "each call mixes two implementations: {diagnostics:#?}");

        for mismatch in diagnostics {
            assert_eq!(mismatch.kind(), DiagnosticKind::CheckingIncompatibleExpressionType);

            assert_eq!(
                mismatch.notes(),
                [
                    DiagnosticNote::new(DiagnosticNoteKind::UseSameImplementation)
                        .with_arg(DiagnosticArg::referenced_name(bray_testing::diagnostic_name(
                            "example.dependency.templates.ChildEnding"
                        )))
                        .with_arg(DiagnosticArg::declaration_name(bray_testing::diagnostic_name(
                            "app.OtherEnding"
                        )))
                ]
            );
        }
    }
}
