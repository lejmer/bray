use std::collections::{BTreeMap, BTreeSet};

use bray_ir::{MirPlaceEffect, MirProjection, MirStorageId, MirUnit};
use bray_symbols::{AvailableCompilerKnownSymbols, SemanticValueStore, TypeId};

use super::parts::component;
use crate::execution_guarantees::{ScalarType, ValueTypes, any_element};

/// Returns what the types of a body's values say about them.
pub(super) fn value_types(
    unit: &MirUnit,
    constants: &SemanticValueStore,
    symbols: &AvailableCompilerKnownSymbols,
) -> ValueTypes {
    let mut types = unit
        .storages()
        .iter()
        .map(|storage| storage.ty())
        .chain(unit.values().iter().map(|value| value.ty()))
        .collect::<BTreeSet<_>>();

    let mut parts = Vec::new();

    let mut visit = |_: MirStorageId, projections: &[MirProjection], _: MirPlaceEffect| {
        for projection in projections {
            types.extend([projection.source_type(), projection.result_type()]);

            if let Some(part) = component(projection.kind()) {
                parts.push((projection.source_type(), part, projection.result_type()));
            }
        }
    };

    for operation in unit.operations() {
        operation.kind().for_each_place_effect(&mut visit);
    }

    for block in unit.blocks() {
        block.terminator().kind().for_each_place_effect(&mut visit);
    }

    // The term of a reference stands for what it reaches, so it has the parts and the values of that type.
    let mut names = BTreeMap::<TypeId, Vec<TypeId>>::new();

    for ty in types {
        names.entry(constants.unborrowed_type(ty)).or_default().push(ty);
    }

    let pointer_bits = unit.target().machine().pointer_width_bits().get();

    let scalars = names
        .iter()
        .filter_map(|(ty, names)| {
            let scalar = ScalarType::of(symbols.type_representation(constants, *ty)?, pointer_bits)?;

            Some(names.iter().map(move |name| (*name, scalar.clone())))
        })
        .flatten()
        .collect();

    let parts = parts
        .iter()
        .flat_map(|(owner, part, ty)| {
            names[&constants.unborrowed_type(*owner)]
                .iter()
                .map(|name| ((*name, any_element(*part)), *ty))
        })
        .collect();

    ValueTypes { scalars, parts, ..ValueTypes::default() }
}
