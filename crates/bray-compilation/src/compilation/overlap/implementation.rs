use std::mem::Discriminant;

use bray_symbols::{
    GenericArgument, GenericParameterSymbolId, GenericSubstitutionId, NamedTypeSymbolId, SemanticValueStore,
    SemanticValueStoreError, TypeData,
};

use super::semantic::SemanticUnifier;
use crate::compilation::implementation::ImplementationHeader;

/// The substitution of each header under which two implementation headers produce the same subject or coherence key.
/// The headers are disjoint when a `with(...)` clause is disproven under its substitution.
pub(in crate::compilation) type HeaderOverlap = [GenericSubstitutionId; 2];

/// The outer form of an implementation's subject.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(in crate::compilation) enum SubjectForm {
    Named(NamedTypeSymbolId),
    Structural(Discriminant<TypeData>),
}

/// Returns how two implementation headers can produce the same exact coherence key, or nothing when they can't.
pub(in crate::compilation) fn implementation_headers_overlap(
    left: &ImplementationHeader,
    right: &ImplementationHeader,
    values: &SemanticValueStore,
) -> Result<Option<HeaderOverlap>, SemanticValueStoreError> {
    let mut unifier = SemanticUnifier::new(left.parameters(), right.parameters(), values);

    if !unifier.types_may_overlap(left.subject(), right.subject())
        || !unifier.trait_applications_may_overlap(left.trait_application(), right.trait_application())
    {
        return Ok(None);
    }

    substitutions(&unifier, left, right, values)
}

/// The outer form of an implementation's subject, or nothing when the subject is a parameter of the implementation, so
/// that it can have any form. Two subjects of different forms never overlap.
pub(in crate::compilation) fn subject_form(
    header: &ImplementationHeader,
    values: &SemanticValueStore,
) -> Option<SubjectForm> {
    match values.type_data(header.subject()) {
        TypeData::TypeParameter(parameter)
            if header.parameters().contains(&GenericParameterSymbolId::Type(*parameter)) =>
        {
            None
        }
        TypeData::Named { definition, .. } => Some(SubjectForm::Named(*definition)),
        subject => Some(SubjectForm::Structural(std::mem::discriminant(subject))),
    }
}

/// Returns how two implementation headers can have the same subject, or nothing when they can't.
pub(in crate::compilation) fn implementation_subjects_overlap(
    left: &ImplementationHeader,
    right: &ImplementationHeader,
    values: &SemanticValueStore,
) -> Result<Option<HeaderOverlap>, SemanticValueStoreError> {
    let mut unifier = SemanticUnifier::new(left.parameters(), right.parameters(), values);

    if !unifier.types_may_overlap(left.subject(), right.subject()) {
        return Ok(None);
    }

    substitutions(&unifier, left, right, values)
}

fn substitutions(
    unifier: &SemanticUnifier<'_>,
    left: &ImplementationHeader,
    right: &ImplementationHeader,
    values: &SemanticValueStore,
) -> Result<Option<HeaderOverlap>, SemanticValueStoreError> {
    let overlap = [
        unifier.substitution(left.generic())?,
        unifier.substitution(right.generic())?,
    ];

    let tuples_fit = [left, right]
        .into_iter()
        .zip(overlap)
        .all(|(header, substitution)| !header.tuple_elements() || may_bind_tuple(values, substitution));

    Ok(tuples_fit.then_some(overlap))
}

/// Whether a substitution of a built-in implementation for tuples can bind its parameter to a tuple. A parameter that
/// is still open can become any tuple.
fn may_bind_tuple(values: &SemanticValueStore, substitution: GenericSubstitutionId) -> bool {
    values
        .generic_substitution_data(substitution)
        .bindings()
        .iter()
        .all(|binding| match binding.argument() {
            GenericArgument::Type(ty) => {
                matches!(values.type_data(ty), TypeData::Tuple(_) | TypeData::TypeParameter(_))
            }
            GenericArgument::Constant(_) => false,
        })
}
