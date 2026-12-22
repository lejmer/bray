use super::{
    super::{
        ConstantTermData, ConstantValueData, ConstantValueKind, GenericSubstitutionId, SemanticValueStoreId, TypeData,
    },
    table::SemanticTables,
};
use crate::{SemanticReference, SemanticValue, SymbolIds};

/// Checks that every ID in a semantic value was issued by `store`.
pub(super) fn validate_value<T: SemanticValue<SymbolIds>>(
    tables: &SemanticTables,
    store: SemanticValueStoreId,
    value: &T,
) {
    value.references(|reference| match reference {
        SemanticReference::Type(id) => {
            tables.types.get(store, id);
        }
        SemanticReference::ConstantValue(id) => {
            tables.constant_values.get(store, id);
        }
        SemanticReference::ConstantTerm(id) => {
            tables.constant_terms.get(store, id);
        }
        SemanticReference::Substitution(id) => {
            tables.substitutions.get(store, id);
        }
        SemanticReference::TraitApplication(id) => {
            tables.trait_applications.get(store, id);
        }
        SemanticReference::CallableInstance(id) => {
            tables.callable_instances.get(store, id);
        }
        SemanticReference::ImplementationInstance(id) => {
            tables.implementation_instances.get(store, id);
        }
        SemanticReference::StaticReference(id) => {
            tables.statics.get(store, id);
        }
        SemanticReference::ImplementationRequirement(id) => {
            tables.types.get(store, id.subject());
            tables.trait_applications.get(store, id.trait_application());
        }
        SemanticReference::Symbol(_) => {}
    });
}

pub(super) fn validate_constant_value_data(
    tables: &SemanticTables,
    store: SemanticValueStoreId,
    data: &ConstantValueData,
) {
    validate_value(tables, store, data);

    if let ConstantValueKind::Borrowed(value) = data.kind() {
        let borrowed = tables.constant_values.get(store, *value);
        let ty = tables.types.get(store, data.ty());

        assert!(
            matches!(ty, TypeData::Borrow { target, .. } if *target == borrowed.ty()),
            "constant observation retains its referent type: {data:?}"
        );
    }

    if let ConstantValueKind::Place { .. } = data.kind() {
        let ty = tables.types.get(store, data.ty());

        assert!(
            matches!(ty, TypeData::Borrow { kind: crate::BorrowKind::Mutable, .. }),
            "a place has the type of the mutable borrow that names it: {data:?}"
        );
    }
}

pub(super) fn validate_constant_term_data(
    tables: &SemanticTables,
    store: SemanticValueStoreId,
    data: &ConstantTermData,
) {
    validate_value(tables, store, data);

    if let ConstantTermData::DefinitionApplication { definition, substitution, .. } = data {
        validate_application(tables, store, definition.into_any(), *substitution);
    }

    if let ConstantTermData::PredicateCall { predicate, .. } = data {
        validate_application(tables, store, predicate.definition().into_any(), predicate.substitution());
    }
}

/// Checks that `substitution` binds the generic parameters of the applied `definition`.
pub(super) fn validate_application(
    tables: &SemanticTables,
    store: SemanticValueStoreId,
    definition: crate::AnySymbolId,
    substitution: GenericSubstitutionId,
) {
    let expected =
        super::super::GenericOwnerId::try_new(definition).expect("application definition must be a generic owner");

    let actual = tables.substitutions.get(store, substitution).owner();

    assert_eq!(actual, expected, "application substitution owner mismatch");
}
