use bray_symbols::{GenericTypeParameterSymbolId, SemanticValueStore, TypeId};

use super::semantic::SemanticUnifier;

/// Whether a type parameter can stand for a type. It can't when the type itself mentions the parameter.
pub(in crate::compilation) fn type_parameter_may_be(
    values: &SemanticValueStore,
    parameter: GenericTypeParameterSymbolId,
    ty: TypeId,
) -> bool {
    SemanticUnifier::new(&[parameter.into()], &[], values).bind_type_parameter(parameter, ty)
}
