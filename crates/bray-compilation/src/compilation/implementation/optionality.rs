//! Which declarations return `T` where the trait member that they stand for returns `T?`.

use bray_binder::{BindingQueryContext, SymbolQueryProvider};
use bray_checker::{CheckerRequestContext, TypeNormalizer};
use bray_symbols::{
    AnySymbolId, CallableSignatureQuery, CallableSymbolId, GenericSubstitutionId, ImplementationCoherenceQuery,
    ImplementationSymbolId, SelfTypeContext, SemanticValueStore, SymbolQueryRequest, TypeData, TypeExpressionTemplate,
    TypeId,
};

use super::fulfillment::{fulfilled_callable, implementation_instance_requirement, own_implementation_instance};
use crate::compilation::binder::{CompilationBindingContext, binding_query_error};
use crate::compilation::checker::CompilationCheckerContext;
use crate::compilation::trait_refinement::{refined_trait_application, refined_trait_member};
use crate::fact::FactQueryError;

/// Whether `callable` declares the result `T` where the trait member it stands for returns `T?`. The callable is a
/// trait implementation member or a member that a refinement restates.
///
/// Such a callable returns the trait member's `T?` at runtime, so calls through the trait member and through the
/// implementation share one function. Its body produces the present state, and a call that expects `T` reads it.
pub(in crate::compilation) fn presents_optional_trait_result(
    context: &CompilationBindingContext<'_>,
    callable: CallableSymbolId,
) -> Result<bool, FactQueryError> {
    let owner = context.containing_symbol(callable.into_any()).map_err(binding_query_error)?;

    let (member, implementation, application) = match (callable, owner) {
        (CallableSymbolId::TraitFulfillment(fulfillment), Some(owner)) => {
            let implementation = ImplementationSymbolId::try_from_any(owner)
                .expect("a trait implementation member belongs to an implementation");

            let coherence = context
                .resolve_symbol_query(SymbolQueryRequest::<ImplementationCoherenceQuery>::new(implementation))
                .map_err(binding_query_error)?;

            (
                fulfilled_callable(context, fulfillment)?,
                Some(implementation),
                coherence.value().trait_application(),
            )
        }
        (CallableSymbolId::TraitMember(member), Some(AnySymbolId::Trait(refinement))) => {
            let refined = refined_trait_member(context, member)?;

            (
                (refined != member).then_some(refined),
                None,
                refined_trait_application(context, refinement).map_err(binding_query_error)?,
            )
        }
        _ => return Ok(false),
    };

    let (Some(member), Some(application)) = (member, application) else {
        return Ok(false);
    };

    let values = context.semantic_values();
    let application = values.trait_application_data(application);

    let (own_self, own_context, witness) = match (owner.and_then(SelfTypeContext::try_new), implementation) {
        (Some(own_context), Some(implementation)) => {
            let instance = own_implementation_instance(context, implementation)?;
            let requirement = implementation_instance_requirement(context, instance)?;

            (requirement.subject(), own_context, Some(instance))
        }
        (Some(own_context), None) => {
            let own_self = values
                .intern_type(TypeData::ContextualSelf(own_context))
                .map_err(FactQueryError::SemanticValueStore)?;

            (own_self, own_context, None)
        }
        (None, _) => panic!("a member of an implementation or a trait has a `Self`"),
    };

    let checker = CompilationCheckerContext::new(*context).with_implementation_witnesses(witness);

    let required = DeclaredResult::of(context, member.into())?;

    // Only a trait member that writes `T?` lets a declaration return `T`.
    if required.optionality == 0 {
        return Ok(false);
    }

    let provided = DeclaredResult::of(context, callable)?;
    let trait_self = SelfTypeContext::Trait(application.definition());

    let required = required.optionality_in(&checker, Some(application.substitution()), (trait_self, own_self))?;
    let provided = provided.optionality_in(&checker, None, (own_context, own_self))?;

    Ok(required > provided)
}

/// The result type that a callable declares.
struct DeclaredResult {
    /// How many times the type is written as optional: none for `T`, one for `T?` and two for `T??`.
    optionality: usize,
    /// The `T`, unless it contains a constant that isn't computed yet. It is never optional then.
    base: Option<TypeId>,
}

impl DeclaredResult {
    fn of(context: &CompilationBindingContext<'_>, callable: CallableSymbolId) -> Result<Self, FactQueryError> {
        let signature = context
            .resolve_symbol_query(SymbolQueryRequest::<CallableSignatureQuery>::new(callable))
            .map_err(binding_query_error)?;

        let mut result = signature.value().result();
        let mut optionality = 0;

        while let TypeExpressionTemplate::Nullable(present) = result {
            result = present;
            optionality += 1;
        }

        let base = match result {
            TypeExpressionTemplate::Resolved(ty) => {
                let (base, further) = without_optionals(context.semantic_values(), *ty);

                optionality += further;

                Some(base)
            }
            _ => None,
        };

        Ok(Self { optionality, base })
    }

    /// Returns how many times the type is optional where `arguments` stand for generic parameters, a type stands for
    /// `Self` and `checker` knows the type members.
    fn optionality_in(
        &self,
        checker: &CompilationCheckerContext<'_>,
        arguments: Option<GenericSubstitutionId>,
        (self_context, own_self): (SelfTypeContext, TypeId),
    ) -> Result<usize, FactQueryError> {
        let Some(base) = self.base else {
            return Ok(self.optionality);
        };

        let values = checker.semantic_values();

        let base = match arguments {
            Some(arguments) => values
                .substitute_type(base, arguments)
                .map_err(FactQueryError::SemanticValueStore)?,
            None => base,
        };

        let base = values
            .substitute_contextual_self(base, self_context, own_self)
            .map_err(FactQueryError::SemanticValueStore)?;

        // The check of the declaration reports what is wrong with the type.
        let base = TypeNormalizer::new(checker, None)
            .normalize_type(base)
            .map_err(FactQueryError::from)?;

        Ok(self.optionality + without_optionals(values, base).1)
    }
}

/// Returns the `T` of a type such as `T?` or `T??`, and how many times the type is optional.
fn without_optionals(values: &SemanticValueStore, mut ty: TypeId) -> (TypeId, usize) {
    let mut optionality = 0;

    while let TypeData::Nullable(present) = values.type_data(ty) {
        ty = *present;
        optionality += 1;
    }

    (ty, optionality)
}
