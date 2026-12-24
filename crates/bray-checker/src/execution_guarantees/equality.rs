use bray_compiler_known::{ImplementationHook, NumericRepresentationKind, RepresentationRole};
use bray_symbols::{AvailableCompilerKnownSymbols, CallableInstanceData, SemanticValueStore, TypeData, TypeId};

/// Returns whether a call of `callable` compares two values of the nullable type `ty` with the built-in `==`, and equal
/// ones can replace each other in any condition.
pub fn compares_nullable_values(
    known: &AvailableCompilerKnownSymbols,
    values: &SemanticValueStore,
    callable: CallableInstanceData,
    ty: TypeId,
) -> bool {
    known.symbol_implementation(callable.definition().symbol()) == Some(ImplementationHook::TypeFormEquals)
        && matches!(values.type_data(ty), TypeData::Nullable(_))
        && equal_values_can_replace_each_other(known, values, ty)
}

fn equal_values_can_replace_each_other(
    known: &AvailableCompilerKnownSymbols,
    values: &SemanticValueStore,
    ty: TypeId,
) -> bool {
    if let TypeData::Nullable(payload) = values.type_data(ty) {
        return equal_values_can_replace_each_other(known, values, *payload);
    }

    // Real and complex numbers can be equal without being the same, such as `0.0` and `-0.0`.
    known.type_representation(values, ty).is_some_and(|role| {
        role.numeric_kind() == Some(NumericRepresentationKind::Integer)
            || matches!(
                role,
                RepresentationRole::ScalarBool | RepresentationRole::ScalarChar | RepresentationRole::String
            )
    })
}
