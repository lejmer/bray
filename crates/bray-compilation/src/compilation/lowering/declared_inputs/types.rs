use bray_binder::SymbolQueryProvider;
use bray_bound_tree::{BoundUnitKey, BoundUnitKind};
use bray_diagnostics::DiagnosticBag;
use bray_symbols::{
    CallableDefinitionId, CallableInstanceData, CallableSymbolId, CallableTypeData, GenericOwnerId,
    PredicateDefinitionSymbolId, PredicateSignatureTemplateQuery, SymbolQueryRequest, TypeData, TypeId,
};

use super::super::super::Compilation;
use crate::compilation::binder::{binding_query_error, visible_generic_parameters};
use crate::compilation::checker::CompilationCheckerContext;
use crate::compilation::substitution::identity_substitution;
use crate::compilation::template::predicate_template_inputs;
use crate::fact::{CancellationToken, FactQueryError};

impl Compilation {
    /// Returns the types of the inputs that the declaration or the lambda of a body names, from a receiver on.
    pub(in crate::compilation) fn input_types(
        &self,
        key: &BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<Vec<TypeId>, FactQueryError> {
        if key.kind() == BoundUnitKind::AnonymousCallable {
            let parameters = self.lambda_type(key, cancellation)?.parameters();

            return Ok(parameters.iter().map(|parameter| parameter.ty()).collect());
        }

        if key.kind() == BoundUnitKind::PredicateDefinition {
            return self.predicate_inputs(key, cancellation);
        }

        // Nothing else has inputs that a clause could speak of.
        match self.body_callable(key)? {
            Some(callable) => Ok(self.declared_inputs(callable, cancellation)?.0),
            None => Ok(Vec::new()),
        }
    }

    /// Returns the types of the parameters of the predicate that a body defines.
    fn predicate_inputs(
        &self,
        key: &BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<Vec<TypeId>, FactQueryError> {
        let owner = self
            .symbol_graph()?
            .symbol_for_key(key.declared_owner())
            .expect("a predicate body keeps its declaration");

        let predicate = PredicateDefinitionSymbolId::try_from_any(owner).expect("a predicate body defines a predicate");

        let signature = self
            .binding_context(cancellation)?
            .resolve_symbol_query(SymbolQueryRequest::<PredicateSignatureTemplateQuery>::new(predicate))
            .map_err(binding_query_error)?;

        Ok(predicate_template_inputs(self, signature.value(), Vec::new())?
            .into_iter()
            .map(|input| input.ty)
            .collect())
    }

    /// Returns the types of the inputs of a declaration, from a receiver on, and the type of its result.
    pub(in crate::compilation::lowering) fn declared_inputs(
        &self,
        callable: CallableSymbolId,
        cancellation: &CancellationToken,
    ) -> Result<(Vec<TypeId>, TypeId), FactQueryError> {
        let symbols = self.symbol_graph()?;
        let owner = callable.into_any();

        let substitution = identity_substitution(
            self.semantic_value_store()?,
            GenericOwnerId::try_new(owner).expect("a callable is a generic owner"),
            &visible_generic_parameters(symbols, owner),
        )?;

        let definition = CallableDefinitionId::try_new(owner).expect("a contract belongs to a callable definition");
        let context = self.binding_context(cancellation)?;

        // The check of the declaration reports what is wrong with its signature.
        let signature = self
            .resolve_callable_signature_types(
                &context,
                CallableInstanceData::new(definition, substitution),
                &CompilationCheckerContext::new(context),
                &mut DiagnosticBag::new(),
            )?
            .expect("a lowered unit has a checked signature");

        let receiver = signature.receiver().map(|receiver| receiver.ty());

        let inputs = receiver
            .into_iter()
            .chain(signature.parameters().iter().map(|parameter| parameter.ty()))
            .collect();

        Ok((inputs, signature.result()))
    }

    /// Returns the callable type of the lambda that a body belongs to.
    pub(in crate::compilation::lowering) fn lambda_type(
        &self,
        key: &BoundUnitKey,
        cancellation: &CancellationToken,
    ) -> Result<&CallableTypeData, FactQueryError> {
        let ty = self.anonymous_callable_type(key, cancellation)?;

        let TypeData::Callable(callable) = self.semantic_value_store()?.type_data(ty) else {
            panic!("a lambda has a callable type: {ty:?}");
        };

        Ok(callable)
    }
}
