use std::hash::Hash;

use bray_base::StableDigestHasher;
use bray_binder::BindingQueryContext;
use bray_codegen::{CodegenGenericArgument, CodegenValueKey};
use bray_symbols::{
    AnySymbolId, CallableInstanceId, ConstantTermId, ConstantValueId, ConstantValueKind, GenericArgument,
    GenericSubstitutionId, ImplementationInstanceId, SemanticValueStore, TraitApplicationId, TypeId,
};

use crate::compilation::binder::{CompilationBindingContext, binding_query_error};
use crate::compilation::product::{ProductDataKind, ProductQueryContext, ProductQueryFailure, ProductValueKind};
use crate::fact::FactQueryError;

pub(in crate::compilation) fn structural_type_identity(
    values: &SemanticValueStore,
    binding_context: &CompilationBindingContext<'_>,
    ty: TypeId,
) -> Result<[u8; 32], FactQueryError> {
    StructuralValueEncoder::type_identity(values, binding_context, ty)
}

pub(in crate::compilation) fn structural_dependency_order<'a, T>(
    values: &SemanticValueStore,
    binding_context: &CompilationBindingContext<'_>,
    items: &'a [T],
    encode: impl Fn(&mut StructuralValueEncoder<'_, '_>, &T) -> Result<(), FactQueryError>,
) -> Result<Vec<&'a T>, FactQueryError> {
    let encoder = StructuralValueEncoder {
        values,
        binding_context,
        digest: StableDigestHasher::new(),
        allow_static_address: true,
    };

    let mut ordered = items
        .iter()
        .map(|item| encoder.item_identity(item, &encode).map(|identity| (identity, item)))
        .collect::<Result<Vec<_>, _>>()?;

    ordered.sort_unstable_by_key(|(identity, _)| *identity);

    Ok(ordered.into_iter().map(|(_, item)| item).collect())
}

pub(in crate::compilation) struct StructuralValueEncoder<'binding_context, 'compilation> {
    pub(super) values: &'binding_context SemanticValueStore,
    pub(super) binding_context: &'binding_context CompilationBindingContext<'compilation>,
    pub(super) digest: StableDigestHasher,
    pub(super) allow_static_address: bool,
}

impl<'binding_context, 'compilation> StructuralValueEncoder<'binding_context, 'compilation> {
    pub(super) fn type_identity(
        values: &'binding_context SemanticValueStore,
        binding_context: &'binding_context CompilationBindingContext<'compilation>,
        ty: TypeId,
    ) -> Result<[u8; 32], FactQueryError> {
        let argument = Self::argument_key(values, binding_context, GenericArgument::Type(ty))?;

        let CodegenGenericArgument::Type(key) = argument else {
            return Err(ProductQueryFailure::unexpected_kind(
                ProductQueryContext::Type(ty),
                ProductValueKind::TypeArgument,
                ProductValueKind::ConstantArgument,
            )
            .into());
        };

        Ok(key.digest())
    }

    pub(super) fn argument_key(
        values: &'binding_context SemanticValueStore,
        binding_context: &'binding_context CompilationBindingContext<'compilation>,
        argument: GenericArgument,
    ) -> Result<CodegenGenericArgument, FactQueryError> {
        let (domain, kind) = match argument {
            GenericArgument::Type(_) => (b"bray.codegen-concrete-type.v1".as_slice(), CodegenArgumentKind::Type),
            GenericArgument::Constant(_) => {
                (b"bray.codegen-concrete-constant.v1".as_slice(), CodegenArgumentKind::Constant)
            }
        };

        let mut encoder = Self {
            values,
            binding_context,
            digest: StableDigestHasher::new(),
            allow_static_address: false,
        };

        encoder.bytes(domain);

        match argument {
            GenericArgument::Type(ty) => encoder.ty(ty)?,
            GenericArgument::Constant(term) => encoder.constant_term(term)?,
        }

        let key = CodegenValueKey::new(encoder.digest.finalize());

        Ok(match kind {
            CodegenArgumentKind::Type => CodegenGenericArgument::Type(key),
            CodegenArgumentKind::Constant => CodegenGenericArgument::Constant(key),
        })
    }

    pub(super) fn ty(&mut self, id: TypeId) -> Result<(), FactQueryError> {
        self.value(self.values.type_data(id))
    }

    pub(super) fn constant_term(&mut self, id: ConstantTermId) -> Result<(), FactQueryError> {
        self.value(self.values.constant_term_data(id))
    }

    pub(super) fn constant_value(&mut self, id: ConstantValueId) -> Result<(), FactQueryError> {
        let data = self.values.constant_value_data(id);

        assert!(
            !matches!(data.kind(), ConstantValueKind::Borrowed(_) | ConstantValueKind::Place { .. }),
            "constant observation reached materialized output"
        );

        if matches!(data.kind(), ConstantValueKind::StaticAddress(_)) && !self.allow_static_address {
            return Err(ProductQueryFailure::UnsupportedConstantValue { value: id, kind: data.kind().clone() }.into());
        }

        self.value(data)
    }

    pub(super) fn substitution(&mut self, id: GenericSubstitutionId) -> Result<(), FactQueryError> {
        self.value(self.values.generic_substitution_data(id))
    }

    pub(super) fn trait_application(&mut self, id: TraitApplicationId) -> Result<(), FactQueryError> {
        self.value(self.values.trait_application_data(id))
    }

    pub(super) fn callable_instance(&mut self, id: CallableInstanceId) -> Result<(), FactQueryError> {
        self.value(self.values.callable_instance_data(id))
    }

    pub(super) fn implementation_instance(&mut self, id: ImplementationInstanceId) -> Result<(), FactQueryError> {
        self.value(self.values.implementation_instance_data(id))
    }

    pub(super) fn symbol(&mut self, id: AnySymbolId) -> Result<(), FactQueryError> {
        let key = self
            .binding_context
            .symbol_key(id)
            .map_err(binding_query_error)?
            .ok_or_else(|| ProductQueryFailure::missing(ProductQueryContext::Symbol(id), ProductDataKind::SymbolKey))?;

        key.hash(&mut self.digest);

        Ok(())
    }
}

enum CodegenArgumentKind {
    Type,
    Constant,
}

#[cfg(test)]
mod tests {
    use super::structural_type_identity;
    use bray_symbols::{
        CallableAbi, CallableConstness, CallableExecution, CallablePhaseBehaviors, CallableTrust, CallableTypeData,
        ExecutionProperty, TypeData,
    };

    #[test]
    fn callable_execution_properties_distinguish_specialization_identities() {
        let compilation = crate::test_support::compilation("module app;");

        let values = compilation
            .semantic_value_store()
            .expect("fixture compilation must provide its semantic value store");

        let context = compilation
            .binding_context(&compilation.state.cancellation)
            .expect("fixture compilation must provide a binding context");

        let result = values
            .intern_type(TypeData::Tuple([].into()))
            .expect("fixture type must be interned");

        let identities = [
            vec![],
            vec![ExecutionProperty::Pure],
            vec![ExecutionProperty::Total],
        ]
        .into_iter()
        .map(|properties| {
            let phases =
                CallablePhaseBehaviors::empty(CallableExecution::Synchronous).with_execution_properties(properties);

            let callable = CallableTypeData::new(
                [],
                result,
                CallableConstness::Runtime,
                CallableTrust::Safe,
                CallableAbi::Bray,
                CallableExecution::Synchronous,
            )
            .with_phase_behaviors(phases);

            let ty = values
                .intern_type(TypeData::Callable(callable))
                .expect("fixture type must be interned");

            structural_type_identity(values, &context, ty)
                .expect("fixture `structural_type_identity` call must succeed")
        })
        .collect::<std::collections::BTreeSet<_>>();

        assert_eq!(identities.len(), 3);
    }

    #[test]
    fn guarded_callable_identities_are_independent_of_domain_and_store_order() {
        let mut by_store_order = Vec::new();

        for order in [[false, true], [true, false]] {
            let compilation = crate::test_support::compilation("module app;");

            let values = compilation.semantic_value_store().expect("fixture semantic store");

            let context = compilation
                .binding_context(&compilation.state.cancellation)
                .expect("fixture binding context");

            let result = values.intern_type(TypeData::Tuple([].into())).expect("fixture result type");

            let boolean = compilation
                .target_property_type(bray_target::TargetPropertyKind::ScalarBool)
                .expect("fixture boolean type");

            let mut terms = std::collections::BTreeMap::new();

            for flag in order {
                let value = values
                    .intern_constant_value(bray_symbols::ConstantValueData::new(
                        boolean,
                        bray_symbols::ConstantValueKind::Boolean(flag),
                    ))
                    .expect("fixture boolean");

                terms.insert(
                    flag,
                    values
                        .intern_constant_term(bray_symbols::ConstantTermData::Value(value))
                        .expect("fixture boolean term"),
                );
            }

            let mut identities = Vec::new();

            for reversed in [false, true] {
                let mut promises = [false, true].map(|flag| {
                    let entry = bray_symbols::PredicateSemanticSummary::new()
                        .with_condition(Some(terms[&flag]), bray_symbols::PredicateDomain::Value);

                    let property = if flag {
                        ExecutionProperty::Pure
                    } else {
                        ExecutionProperty::Total
                    };

                    bray_symbols::CallableExecutionPromise::new([entry], [property])
                });

                if reversed {
                    promises.reverse();
                }

                let phases =
                    CallablePhaseBehaviors::empty(CallableExecution::Synchronous).with_execution_promises(promises);

                let ty = values
                    .intern_type(TypeData::Callable(
                        CallableTypeData::new(
                            [],
                            result,
                            CallableConstness::Runtime,
                            CallableTrust::Safe,
                            CallableAbi::Bray,
                            CallableExecution::Synchronous,
                        )
                        .with_phase_behaviors(phases),
                    ))
                    .expect("fixture callable");

                identities.push(structural_type_identity(values, &context, ty).expect("guarded callable identity"));
            }

            assert_eq!(identities[0], identities[1]);
            by_store_order.push(identities[0]);
        }

        assert_eq!(by_store_order[0], by_store_order[1]);
    }

    #[test]
    fn callable_predicate_identities_cover_condition_domain_assertion_and_phase_independently_of_interning() {
        let mut by_interning_order = Vec::new();

        for order in [[false, true], [true, false]] {
            let compilation = crate::test_support::compilation("module app;");

            let values = compilation
                .semantic_value_store()
                .expect("fixture compilation must provide its semantic value store");

            let context = compilation
                .binding_context(&compilation.state.cancellation)
                .expect("fixture compilation must provide a binding context");

            let boolean = compilation
                .target_property_type(bray_target::TargetPropertyKind::ScalarBool)
                .expect("fixture `target_property_type` call must succeed");

            let result = values
                .intern_type(TypeData::Tuple([].into()))
                .expect("fixture type must be interned");

            let mut conditions = Vec::new();

            for value in order {
                let value = values
                    .intern_constant_value(bray_symbols::ConstantValueData::new(
                        boolean,
                        bray_symbols::ConstantValueKind::Boolean(value),
                    ))
                    .expect("fixture constant value must be interned");

                conditions.push(
                    values
                        .intern_constant_term(bray_symbols::ConstantTermData::Value(value))
                        .expect("fixture constant term must be interned"),
                );
            }

            // Any string constant can stand for an explicit assertion message.
            let message = compilation
                .target_property_value(bray_target::TargetPropertyKind::IdentityName)
                .expect("fixture target name must be a constant string");

            let mut identities = std::collections::BTreeSet::new();

            for (domain, assertion) in [
                bray_symbols::PredicateDomain::Value,
                bray_symbols::PredicateDomain::Storage,
                bray_symbols::PredicateDomain::Trusted,
                bray_symbols::PredicateDomain::Execution,
            ]
            .into_iter()
            .flat_map(|domain| {
                [
                    (domain, None),
                    (domain, Some(None)),
                    (domain, Some(Some(message))),
                ]
            }) {
                for condition in &conditions {
                    let predicate = bray_symbols::PredicateSemanticSummary::new()
                        .with_condition(Some(*condition), domain)
                        .with_assertion(assertion);

                    for guarantee in [false, true] {
                        for asynchronous in [false, true] {
                            let phase = bray_symbols::CallablePhaseBehavior::empty().with_may_unwind(false);

                            let phases = if asynchronous {
                                CallablePhaseBehaviors::asynchronous(phase.clone(), phase)
                            } else {
                                CallablePhaseBehaviors::synchronous(phase)
                            }
                            .with_predicates((!guarantee).then_some(predicate), guarantee.then_some(predicate));

                            let dependencies = phases.execution();

                            let callable = CallableTypeData::new(
                                [],
                                result,
                                CallableConstness::Runtime,
                                CallableTrust::Safe,
                                CallableAbi::Bray,
                                dependencies,
                            )
                            .with_phase_behaviors(phases);

                            let ty = values
                                .intern_type(TypeData::Callable(callable))
                                .expect("fixture type must be interned");

                            identities.insert(
                                structural_type_identity(values, &context, ty)
                                    .expect("fixture `structural_type_identity` call must succeed"),
                            );
                        }
                    }
                }
            }

            assert_eq!(identities.len(), 96);
            by_interning_order.push(identities);
        }

        assert_eq!(by_interning_order[0], by_interning_order[1]);
    }
}
