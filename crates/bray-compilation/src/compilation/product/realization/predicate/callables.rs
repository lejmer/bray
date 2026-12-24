use bray_binder::BindingQueryContext;
use bray_diagnostics::DiagnosticBag;
use bray_ir::{MirCall, MirCallTarget, MirCallableReference, MirDefaultOwner, MirOperand};
use bray_lowering::PredicateLoweringContext;
use bray_symbols::{
    CallImplementation, CallableDefinitionId, CallableInstanceData, CallableSignature, GenericSubstitutionId,
    ImplementationInstanceId, TypeData, TypeId,
};

use super::super::synthetic::CompilationSyntheticLoweringContext;
use crate::compilation::checker::CompilationCheckerContext;
use crate::compilation::{CodegenPreparationError, binder::binding_query_error};
use crate::fact::FactQueryError;

impl CompilationSyntheticLoweringContext<'_> {
    pub(super) fn predicate_callable_signature(
        &self,
        callable: CallableInstanceData,
        implementation: Option<CallImplementation>,
        witnesses: &[ImplementationInstanceId],
    ) -> Result<(CallableSignature, Vec<TypeId>), CodegenPreparationError> {
        let binding = self.compilation.binding_context(self.cancellation)?;
        let symbol = callable.definition().symbol();

        let contextual_self = match implementation {
            Some(CallImplementation::Selected(implementation)) => {
                self.compilation
                    .implementation_self_context(symbol, implementation, self.cancellation)?
            }
            Some(CallImplementation::Required(requirement)) => {
                match binding.enclosing_self_type_context(symbol).map_err(binding_query_error)? {
                    // A condition can name its subject as the `Self` of the implementation that it is checked for.
                    Some(context) => Some((context, self.predicate_type(requirement.subject())?)),
                    None => None,
                }
            }
            None => None,
        };

        let checker = CompilationCheckerContext::new(binding)
            .with_implementation_witnesses(
                witnesses
                    .iter()
                    .copied()
                    .chain(implementation.and_then(CallImplementation::selected)),
            )
            .with_contextual_self(contextual_self)?;

        let mut diagnostics = DiagnosticBag::new();

        let signature =
            self.compilation
                .resolve_callable_signature_types(&binding, callable, &checker, &mut diagnostics)?;

        if diagnostics.has_errors() {
            return Err(CodegenPreparationError::Diagnostics(diagnostics));
        }

        let signature = signature.expect("checked callable signature has its demanded constant inputs");

        let parameters = signature
            .input_types(self.values)
            .map_err(FactQueryError::SemanticValueStore)?
            .into_iter()
            .map(|ty| self.predicate_type(ty))
            .collect::<Result<_, _>>()?;

        Ok((signature, parameters))
    }

    /// Returns the callable that declares the parameter which a default value is for, and the position of the parameter.
    pub(super) fn default_parameter(
        &self,
        provider: bray_symbols::DefaultValueProvider,
    ) -> Result<(CallableDefinitionId, u32), CodegenPreparationError> {
        let bray_symbols::DefaultValueProvider::CallableParameter(_) = provider else {
            panic!("checked template invocation has a callable parameter provider");
        };

        let binding = self.compilation.binding_context(self.cancellation)?;

        let subject = binding
            .runtime_default_subject(provider.symbol())
            .map_err(binding_query_error)?
            .expect("checked default invocation retains its subject");

        let bray_symbols::AnySymbolId::CallableParameter(parameter) = subject else {
            panic!("callable default retains its parameter");
        };

        let parameter = binding
            .callable_parameter(parameter)
            .map_err(binding_query_error)?
            .expect("checked default invocation retains its parameter declaration");

        let definition = CallableDefinitionId::try_new(parameter.owner().into_any())
            .expect("parameter owner is a callable definition");

        Ok((definition, parameter.ordinal()))
    }

    pub(super) fn default_value_call(
        &self,
        provider: bray_symbols::DefaultValueProvider,
        substitution: GenericSubstitutionId,
        implementation: Option<CallImplementation>,
        witnesses: &[ImplementationInstanceId],
        inputs: Vec<MirOperand>,
    ) -> Result<(MirCall, Vec<TypeId>), CodegenPreparationError> {
        let (definition, ordinal) = self.default_parameter(provider)?;

        let ordinal = usize::try_from(ordinal).expect("parameter ordinal fits host");
        let callable = CallableInstanceData::new(definition, substitution);

        let (signature, parameters) = self.predicate_callable_signature(callable, implementation, witnesses)?;

        let expected = ordinal + usize::from(signature.receiver().is_some());

        assert_eq!(inputs.len(), expected, "default invocation supplies exactly its earlier inputs");

        let data = self.values.type_data(signature.callable_type());

        let TypeData::Callable(ty) = data else {
            panic!("checked default owner has a callable signature");
        };

        let result = self.predicate_type(signature.parameters()[ordinal].ty())?;

        let parameters = parameters
            .into_iter()
            .take(expected)
            .map(|target| {
                self.values
                    .intern_type(TypeData::Borrow { kind: bray_symbols::BorrowKind::Mutable, target })
                    .map_err(FactQueryError::SemanticValueStore)
                    .map_err(CodegenPreparationError::from)
            })
            .collect::<Result<Vec<_>, _>>()?;

        let call = MirCall::protocol(
            MirCallTarget::DefaultValue {
                owner: MirDefaultOwner::Callable(bray_ir::MirCallableSelection::new(
                    MirCallableReference::new(callable, ty.abi()),
                    implementation.and_then(CallImplementation::required),
                    None,
                    witnesses.iter().copied(),
                )),
                provider,
            },
            bray_bound_tree::BoundCallResult::Immediate(result),
            inputs,
            [],
        );

        Ok((call, parameters))
    }
}
