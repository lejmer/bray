use std::collections::{BTreeMap, BTreeSet};

use bray_bound_tree::StorageProjection;
use bray_compiler_known::RepresentationRole;
use bray_ir::{MirOperand, MirOperationId, MirOperationKind, MirPlaceEffect, MirProjection, MirStorageId, MirUnit};
use bray_symbols::{CallableInstanceData, PredicateInstanceData, TypeData, TypeId};

use super::callees::{KnownCallees, conditions_read, over_inputs};
use super::filled_arrays::SourceCount;
use super::obligations::BodyClauses;
use super::parts::{pattern_component, typed_component};
use super::terms::{PredicateCondition, created_parts};
use crate::execution_guarantees::{ExecutionCallResult, ValueTypes, only_type_argument, sequence_length};
use crate::representation::type_representation_for_context;
use crate::storage::copyable_types;
use crate::{CheckerQueryResult, CheckerRequestContext, SemanticUnitContext};

/// The types of parts of values that the body itself may not name, by the type that has each part.
pub type ContainedParts = BTreeMap<(TypeId, StorageProjection), TypeId>;

/// What the types of a body's values say about the values. By default, nothing.
#[derive(Clone, Debug, Default)]
pub struct BodyTypes {
    pub(super) values: ValueTypes,
    /// The function that gives the length of a slice, and the type of its result.
    pub(super) length: Option<(CallableInstanceData, ExecutionCallResult)>,
    /// The types of the values that the body and its conditions speak of.
    pub(super) described: BTreeSet<TypeId>,
    pub(super) trusted: TrustedTypes,
    /// The types whose values hold no references. Only a body whose cleanups promise something needs them.
    pub(super) reference_free: BTreeSet<TypeId>,
    /// The calls that take an element from a cursor that ends.
    pub(super) finite_steps: BTreeSet<MirOperationId>,
    /// How to count the elements of the sources of array generators, by the type of the cursor.
    pub(super) source_counts: BTreeMap<TypeId, SourceCount>,
}

/// What the proofs of trusted conditions know about types.
#[derive(Clone, Debug, Default)]
pub(super) struct TrustedTypes {
    /// The types whose values lead to no raw memory. Any other type may.
    pub(super) pointer_free: BTreeSet<TypeId>,
    /// The types whose values lead to raw memory only through shared borrows, or not at all. A `const` function that gets
    /// one changes no raw memory.
    pub(super) kept_by_const: BTreeSet<TypeId>,
    /// The types whose values code can't change through a shared borrow, because they hold no atomic or guarded
    /// storage. Any other type may be changed that way.
    pub(super) unchanged_through_shared: BTreeSet<TypeId>,
    /// The types whose values can be copied. A value of any other type has one owner.
    pub(super) copyable: BTreeSet<TypeId>,
    /// The types of storage that may hold a value or none, so that any contents are valid.
    pub(super) storage: BTreeSet<TypeId>,
    /// The types whose values never need cleanup. A value of any other type may.
    pub(super) plain: BTreeSet<TypeId>,
    /// Whether each argument of a trusted predicate says whose value it is. An argument that is copied into the
    /// predicate only says what it contains.
    pub(super) owned_arguments: BTreeMap<PredicateInstanceData, Box<[bool]>>,
    /// The operations that end a value whose end can fail. Only a body whose declaration vouches for a trusted condition
    /// needs them.
    pub(super) reporting_ends: BTreeSet<MirOperationId>,
}

impl BodyTypes {
    /// Returns the types of the values in a body and in the conditions that its proofs read, also in what `callees` says
    /// about the `const` functions that those call. `shared_changes` are the parts that writes through shared borrows can
    /// change, which the body doesn't name itself. `contained` are more parts that proofs have to know.
    pub fn new<'a, C: CheckerRequestContext + ?Sized>(
        context: &C,
        unit: &MirUnit,
        own: &BodyClauses<'_>,
        predicates: impl IntoIterator<Item = &'a PredicateCondition>,
        callees: &KnownCallees,
        shared_changes: BTreeSet<StorageProjection>,
        contained: &ContainedParts,
    ) -> CheckerQueryResult<Self, C::UpstreamError> {
        let values = context.semantic_values();
        let length = sequence_length(context.semantic_values(), context.available_compiler_known_symbols());

        let mut types = unit
            .storages()
            .iter()
            .map(|storage| storage.ty())
            .chain(unit.values().iter().map(|value| value.ty()))
            .chain(length.map(|(_, returned)| returned.ty))
            .chain(own.inputs.iter().copied())
            .chain(own.completion.map(|completion| completion.result))
            .collect::<BTreeSet<_>>();

        // A constant can have a type that no storage or value of the body has, such as the source of a conversion.
        let mut add_constant = |operand: &MirOperand| {
            if let MirOperand::Constant { ty, .. } | MirOperand::ConstantTerm { ty, .. } = operand {
                types.insert(*ty);
            }
        };

        for operation in unit.operations() {
            operation.kind().for_each_operand(&mut add_constant);
        }

        for block in unit.blocks() {
            let kind = block.terminator().kind();

            kind.for_each_input(&mut add_constant);
            kind.for_each_successor_edge(|edge| edge.arguments().iter().for_each(&mut add_constant));
        }

        let matched = unit.operations().iter().filter_map(|operation| match operation.kind() {
            MirOperationKind::PatternProjection { subject, projection, .. } => {
                let subject = unit.operand_type(subject).expect("a pattern subject belongs to its body");

                pattern_component(*projection, subject, values)
            }
            _ => None,
        });

        let mut parts = matched.chain(shared_changes).collect::<BTreeSet<_>>();

        let mut visit = |_: MirStorageId, projections: &[MirProjection], _: MirPlaceEffect| {
            for projection in projections {
                types.extend([projection.source_type(), projection.result_type()]);
                parts.extend(typed_component(projection.kind()));
            }
        };

        for operation in unit.operations() {
            operation.kind().for_each_place_effect(&mut visit);
        }

        for block in unit.blocks() {
            block.terminator().kind().for_each_place_effect(&mut visit);
        }

        // Only a type that requires something makes a proof look into the parts of a new value.
        if !own.types.is_empty() {
            parts.extend(unit.operations().iter().flat_map(created_parts));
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
        types.extend(contained.values());

        let mut described = types.clone();

        // The term of a reference stands for what it reaches, so it has the parts and the values of that type.
        let mut names = BTreeMap::<TypeId, Vec<TypeId>>::new();

        for ty in types {
            names.entry(values.unborrowed_type(ty)).or_default().push(ty);
        }

        let mut result = ValueTypes {
            names: callees.constant_types().clone(),
            ..ValueTypes::default()
        };

        let known = result.add_parts(context, names.keys().copied().collect(), parts)?;

        for ((owner, part), ty) in contained {
            if !result.parts.contains_key(&(*owner, *part)) {
                result.add_part(values, *owner, *part, *ty);
            }
        }

        result.add_sizes(context, &known, length.map(|(length, _)| length))?;

        result.add_memory_predicates(context);
        described.extend(&known);

        for ((owner, part), ty) in result.parts.clone() {
            let names = names.get(&owner).into_iter().flatten();

            result.parts.extend(names.map(|name| ((*name, part), ty)));
        }

        for (ty, scalar) in result.scalars.clone() {
            let names = names.get(&ty).into_iter().flatten();

            result.scalars.extend(names.map(|name| (*name, scalar.clone())));
        }

        Ok(Self {
            values: result,
            length,
            described,
            trusted: TrustedTypes::default(),
            reference_free: BTreeSet::new(),
            finite_steps: BTreeSet::new(),
            source_counts: BTreeMap::new(),
        })
    }

    /// Adds which types hold no references.
    pub fn with_reference_free(self, reference_free: BTreeSet<TypeId>) -> Self {
        Self { reference_free, ..self }
    }

    /// Adds the calls of `next` whose cursor implements `FiniteIterator`.
    pub fn with_finite_steps(self, finite_steps: BTreeSet<MirOperationId>) -> Self {
        Self { finite_steps, ..self }
    }

    /// Adds how to count the elements of the sources of array generators, by the type of the cursor. A cursor without an
    /// entry doesn't always know how many elements are left.
    pub fn with_source_counts(self, source_counts: BTreeMap<TypeId, SourceCount>) -> Self {
        Self { source_counts, ..self }
    }

    /// Adds what the proofs of trusted conditions know: which types lead to no raw memory, which types lead there only
    /// through shared borrows, which types code can't change through a shared borrow, which types never need cleanup, and the types of the parameters of each trusted
    /// predicate.
    pub fn with_trusted<C: CheckerRequestContext + ?Sized>(
        self,
        (context, semantic_context): (&C, &SemanticUnitContext),
        [pointer_free, kept_by_const, unchanged_through_shared, plain]: [BTreeSet<TypeId>; 4],
        parameters: BTreeMap<PredicateInstanceData, Vec<TypeId>>,
    ) -> CheckerQueryResult<Self, C::UpstreamError> {
        let values = context.semantic_values();

        let types = self
            .described
            .iter()
            .map(|ty| values.unborrowed_type(*ty))
            .chain(parameters.values().flatten().copied());

        let copyable = copyable_types(context, semantic_context, types)?;

        let storage = self
            .described
            .iter()
            .copied()
            .chain(
                parameters
                    .keys()
                    .filter_map(|predicate| only_type_argument(values, predicate.substitution())),
            )
            .filter(|ty| type_representation_for_context(context, *ty) == Some(RepresentationRole::Uninit))
            .collect();

        let is_owned = |ty: &TypeId| matches!(values.type_data(*ty), TypeData::Borrow { .. }) || !copyable.contains(ty);

        let owned_arguments = parameters
            .into_iter()
            .map(|(predicate, parameters)| (predicate, parameters.iter().map(is_owned).collect()))
            .collect();

        Ok(Self {
            trusted: TrustedTypes {
                pointer_free,
                kept_by_const,
                unchanged_through_shared,
                copyable,
                storage,
                plain,
                owned_arguments,
                reporting_ends: BTreeSet::new(),
            },
            ..self
        })
    }

    /// Adds the operations that end a value whose end can fail.
    pub fn with_reporting_ends(mut self, reporting_ends: BTreeSet<MirOperationId>) -> Self {
        self.trusted.reporting_ends = reporting_ends;

        self
    }

    /// Returns the types of the values that the body and its conditions speak of.
    pub const fn described(&self) -> &BTreeSet<TypeId> {
        &self.described
    }

    /// Whether the types say something that depends on the width of a pointer.
    pub const fn reads_pointer_width(&self) -> bool {
        self.values.sizes.is_some()
    }
}
