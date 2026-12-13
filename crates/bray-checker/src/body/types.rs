use std::collections::{BTreeMap, BTreeSet};

use bray_ir::{MirOperationKind, MirPlaceEffect, MirProjection, MirStorageId, MirUnit};
use bray_symbols::{CallableInstanceData, TypeId};

use super::callees::{KnownCallees, conditions_read, over_inputs};
use super::obligations::BodyClauses;
use super::parts::{component, pattern_component};
use super::terms::PredicateCondition;
use crate::execution_guarantees::{ExecutionCallResult, ValueTypes, sequence_length};
use crate::{CheckerQueryResult, CheckerRequestContext, CheckerUnitView};

/// What the types of a body's values say about the values. By default, nothing.
#[derive(Clone, Debug, Default)]
pub struct BodyTypes {
    pub(super) values: ValueTypes,
    /// The function that gives the length of a slice, and the type of its result.
    pub(super) length: Option<(CallableInstanceData, ExecutionCallResult)>,
}

impl BodyTypes {
    /// Returns the types of the values in a body and in the conditions that its proofs read, also in what `callees` says
    /// about the `const` functions that those call.
    pub fn new<'a, C: CheckerRequestContext + ?Sized>(
        request: CheckerUnitView<'_, C>,
        unit: &MirUnit,
        own: &BodyClauses<'_>,
        predicates: impl IntoIterator<Item = &'a PredicateCondition>,
        callees: &KnownCallees,
    ) -> CheckerQueryResult<Self, C::UpstreamError> {
        let values = request.semantic_values();
        let length = sequence_length(request);

        let mut types = unit
            .storages()
            .iter()
            .map(|storage| storage.ty())
            .chain(unit.values().iter().map(|value| value.ty()))
            .chain(length.map(|(_, returned)| returned.ty))
            .chain(own.inputs.iter().copied())
            .chain(own.completion.map(|completion| completion.result))
            .collect::<BTreeSet<_>>();

        let matched = unit.operations().iter().filter_map(|operation| match operation.kind() {
            MirOperationKind::PatternProjection { projection, .. } => pattern_component(*projection),
            _ => None,
        });

        let mut parts = matched.collect::<BTreeSet<_>>();

        let mut visit = |_: MirStorageId, projections: &[MirProjection], _: MirPlaceEffect| {
            for projection in projections {
                types.extend([projection.source_type(), projection.result_type()]);
                parts.extend(component(projection.kind()));
            }
        };

        for operation in unit.operations() {
            operation.kind().for_each_place_effect(&mut visit);
        }

        for block in unit.blocks() {
            block.terminator().kind().for_each_place_effect(&mut visit);
        }

        for (condition, inputs) in conditions_read(unit, own, predicates) {
            crate::execution_condition_from_type_term(values, condition, inputs)
                .expect("checked conditions belong to this semantic store")
                .collect_types(&mut parts, &mut types);
        }

        for condition in callees.all_facts().flat_map(|facts| over_inputs(facts, values)) {
            condition
                .expect("checked conditions belong to this semantic store")
                .collect_types(&mut parts, &mut types);
        }

        types.extend(callees.constant_types().values());

        // The term of a reference stands for what it reaches, so it has the parts and the values of that type.
        let mut names = BTreeMap::<TypeId, Vec<TypeId>>::new();

        for ty in types {
            names.entry(values.unborrowed_type(ty)).or_default().push(ty);
        }

        let mut result = ValueTypes {
            names: callees.constant_types().clone(),
            ..ValueTypes::default()
        };

        let known = result.add_parts(request, names.keys().copied().collect(), parts)?;

        result.add_sizes(request, &known, length.map(|(length, _)| length))?;

        for ((owner, part), ty) in result.parts.clone() {
            let names = names.get(&owner).into_iter().flatten();

            result.parts.extend(names.map(|name| ((*name, part), ty)));
        }

        for (ty, scalar) in result.scalars.clone() {
            let names = names.get(&ty).into_iter().flatten();

            result.scalars.extend(names.map(|name| (*name, scalar.clone())));
        }

        Ok(Self { values: result, length })
    }

    /// Whether the types say something that depends on the width of a pointer.
    pub const fn reads_pointer_width(&self) -> bool {
        self.values.sizes.is_some()
    }
}
