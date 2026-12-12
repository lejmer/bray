use bray_symbols::{
    ConstantTermData, ConstantTermId, ConstantValueData, ConstantValueId, ConstantValueKind, SemanticValueStore,
    SymbolOrdinal, TypeData, TypeId,
};

use crate::MirTargetContract;

pub(crate) fn test_type() -> TypeId {
    let Ok(store) = SemanticValueStore::try_new() else {
        panic!("test semantic value store must be available");
    };

    match store.intern_type(TypeData::Error) {
        Ok(ty) => ty,
        Err(error) => panic!("test type must be valid: {error:?}"),
    }
}

pub(crate) fn test_other_type() -> TypeId {
    let Ok(store) = SemanticValueStore::try_new() else {
        panic!("test semantic value store must be available");
    };

    match store.intern_type(TypeData::tuple([])) {
        Ok(ty) => ty,
        Err(error) => panic!("test type must be valid: {error:?}"),
    }
}

pub(crate) fn test_constant_value() -> ConstantValueId {
    let [value, _] = test_constant_values();

    value
}

/// Returns two different constants of one type.
pub(crate) fn test_constant_values() -> [ConstantValueId; 2] {
    let Ok(store) = SemanticValueStore::try_new() else {
        panic!("test semantic value store must be available");
    };

    let ty = store
        .intern_type(TypeData::Error)
        .unwrap_or_else(|error| panic!("test constant type must be valid: {error:?}"));

    [false, true].map(|value| {
        store
            .intern_constant_value(ConstantValueData::new(ty, ConstantValueKind::Boolean(value)))
            .unwrap_or_else(|error| panic!("test constant must be valid: {error:?}"))
    })
}

pub(crate) fn test_constant_term() -> ConstantTermId {
    let Ok(store) = SemanticValueStore::try_new() else {
        panic!("test semantic value store must be available");
    };

    store
        .intern_constant_term(ConstantTermData::CallableArgument(SymbolOrdinal::new(0)))
        .unwrap_or_else(|error| panic!("test constant term must be valid: {error:?}"))
}

pub(crate) fn test_target() -> MirTargetContract {
    MirTargetContract::new(
        bray_target::test_support::test_target_profile(),
        bray_runtime_interface::RuntimeAbiVersion::new(1, 0),
    )
}
