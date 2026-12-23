use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use bray_bound_tree::{BoundExpressionId, BoundOperator, CheckedExpressionTypes, StorageProjection};
use bray_compiler_known::{ImplementationHook, RepresentationRole};
use bray_symbols::{
    CallableInstanceData, ConstantValueData, ConstantValueKind, GenericArgument, GenericSubstitutionId,
    NamedTypeSymbolId, PredicateDefinitionSymbolId, PredicateSymbolId, SemanticValueStore, TypeData, TypeId,
    UnionSymbolId, UnionVariantSymbolId,
};
use num_bigint::BigInt;

use super::super::{ConditionPosition, ExecutionCallee, ExecutionCondition, ExecutionConditionKind as K, ValueName};
use super::range::{Range, operation_range};
use crate::{CheckerQueryError, CheckerRequestContext};

/// A type whose values the proof rules know something about.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) enum ScalarType {
    Boolean,
    /// A `char` counts as the integer of its code point.
    Integer(Range),
    /// A real or a complex number.
    Floating,
}

impl ScalarType {
    /// Returns what the proof rules know about the values of a representation on a target with pointers of
    /// `pointer_bits`.
    pub(crate) fn of(representation: RepresentationRole, pointer_bits: u16) -> Option<Self> {
        use bray_compiler_known::NumericRepresentationKind::{Complex, Real};

        match representation {
            RepresentationRole::ScalarBool => Some(Self::Boolean),
            RepresentationRole::ScalarChar => {
                Some(Self::Integer(Range::new(BigInt::ZERO, u32::from(char::MAX).into())))
            }
            _ if matches!(representation.numeric_kind(), Some(Real | Complex)) => Some(Self::Floating),
            _ => crate::representation::representation_range(representation, pointer_bits).map(Self::Integer),
        }
    }
}

/// What the size limit says about values. See "Required evidence and proof limits" in `contract-reasoning.md`.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) struct Sizes {
    /// From zero to the largest `isize` value of the target.
    pub(crate) range: Range,
    /// The largest `isize` value of the target, as a `usize` literal.
    pub(crate) limit: ExecutionCondition,
    /// The function that returns the length of a slice.
    pub(crate) length: Option<CallableInstanceData>,
    /// Predicates about a type whose second operand counts values of that type from a pointer on.
    pub(crate) counts: BTreeSet<PredicateDefinitionSymbolId>,
    /// The predicate whose second operand is the size of an allocation in bytes.
    pub(crate) allocation: Option<PredicateDefinitionSymbolId>,
    /// `stride_of<T>()` by `T`.
    pub(crate) strides: BTreeMap<TypeId, ExecutionCondition>,
}

/// What can make a trusted predicate about raw memory false.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) enum Dependence {
    /// Nothing, because it speaks of the pointers alone.
    Nothing,
    /// The end of the memory.
    Memory,
    /// The end of the memory, and a change of which values the memory holds.
    Contents,
    /// The end of the memory, and a value in it that needs cleanup.
    Cleanup,
}

fn declaration_key(name: &str) -> bray_compiler_known::CompilerKnownDeclarationKey {
    bray_compiler_known::CompilerKnownDeclarationKey::try_new(name)
        .expect("the key of a declaration of the language is valid")
}

/// One of the language's own predicates about raw memory.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) struct MemoryPredicate {
    pub(crate) dependence: Dependence,
    pub(crate) reach: Reach,
    /// Whether the predicate says who owns the memory. Only its owner can end it.
    pub(crate) is_ownership: bool,
}

/// Which values from a pointer on a predicate about raw memory speaks of.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) enum Reach {
    /// Values that only the predicate itself knows.
    Other,
    /// The one value at its first argument. `counted` says the same of as many values as a count says.
    One {
        counted: Option<PredicateDefinitionSymbolId>,
    },
    /// Its first argument and every pointer a whole number of elements after it, as alignment does.
    Strided,
    /// As many values from its first argument on as its second argument says. Evidence about them is evidence about
    /// fewer of them too.
    Counted,
    /// Two ranges of values, each a pointer and a count, that share no value.
    Apart,
}

/// The types of the values that conditions in one body can mention.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct ValueTypes {
    pub(crate) names: BTreeMap<ValueName, TypeId>,
    pub(crate) expressions: Option<CheckedExpressionTypes>,
    /// Operations with exact integers. Their results can be outside their type's range.
    pub(crate) exact: BTreeSet<BoundExpressionId>,
    pub(crate) result: Option<TypeId>,
    /// The types of components by the type that has them. A reference has the type of what it reaches.
    pub(crate) parts: BTreeMap<(TypeId, StorageProjection), TypeId>,
    /// The components that are references, by the type that has them.
    pub(crate) references: BTreeSet<(TypeId, StorageProjection)>,
    /// The components that neither the body nor its conditions select, by the type that has them.
    pub(crate) unnamed: BTreeSet<(TypeId, StorageProjection)>,
    pub(crate) scalars: BTreeMap<TypeId, ScalarType>,
    /// All variants of a union, by each of them.
    pub(crate) variants: BTreeMap<UnionVariantSymbolId, Arc<[UnionVariantSymbolId]>>,
    /// The language's own predicates about raw memory.
    pub(crate) memory: BTreeMap<PredicateDefinitionSymbolId, MemoryPredicate>,
    /// The other predicates of the language. None of them speaks of a value apart from the storage it names.
    pub(crate) built_in: BTreeSet<PredicateDefinitionSymbolId>,
    /// The predicate that says that two places name the same storage.
    pub(crate) same_storage: Option<PredicateDefinitionSymbolId>,
    /// Present when the size limit can say something about the values of this body.
    pub(crate) sizes: Option<Sizes>,
}

// Everything that one analysis publishes shares its types, so most comparisons end at the address.
impl Ord for ValueTypes {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        fn parts(types: &ValueTypes) -> impl Ord {
            (
                &types.names,
                &types.expressions,
                &types.exact,
                types.result,
                &types.parts,
                &types.references,
                &types.unnamed,
                &types.scalars,
                &types.variants,
                &types.memory,
                types.same_storage,
                &types.sizes,
            )
        }

        if std::ptr::eq(self, other) {
            std::cmp::Ordering::Equal
        } else {
            parts(self).cmp(&parts(other))
        }
    }
}

impl PartialOrd for ValueTypes {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl std::hash::Hash for ValueTypes {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        (self.expressions.as_ref().map(CheckedExpressionTypes::unit), self.names.len()).hash(state);
    }
}

impl ValueTypes {
    /// Adds types with everything that these components can select from them. Returns all of these types.
    pub(crate) fn add_parts<C: CheckerRequestContext + ?Sized>(
        &mut self,
        context: &C,
        types: BTreeSet<TypeId>,
        parts: impl IntoIterator<Item = StorageProjection>,
    ) -> Result<BTreeSet<TypeId>, CheckerQueryError<C::UpstreamError>> {
        let mut fields = BTreeMap::<_, Vec<_>>::new();

        for part in parts.into_iter().map(any_element).collect::<BTreeSet<_>>() {
            let owner = match part {
                StorageProjection::ProductField(field) => {
                    context.struct_field(field)?.map(|field| field.containing_symbol())
                }
                StorageProjection::ActiveUnionPayloadField { variant, .. } => {
                    context.union_variant(variant)?.map(|variant| variant.containing_symbol())
                }
                StorageProjection::SliceRange { .. } => continue,
                _ => None,
            };

            fields.entry(owner).or_default().push(part);
        }

        let mut pending = types.into_iter().collect::<Vec<_>>();
        let mut known = BTreeSet::new();

        while let Some(ty) = pending.pop() {
            if !known.insert(ty) {
                continue;
            }

            let pointer_bits = context.selected_target().machine().pointer_width_bits().get();

            if let Some(scalar) = crate::representation::type_representation_for_context(context, ty)
                .and_then(|representation| ScalarType::of(representation, pointer_bits))
            {
                self.scalars.insert(ty, scalar);
            }

            let owner = match context
                .semantic_values()
                .type_data(context.semantic_values().unborrowed_type(ty))
            {
                TypeData::Named { definition, .. } => {
                    if let NamedTypeSymbolId::Union(union) = definition {
                        self.add_variants(context, *union)?;
                    }

                    Some(Some(definition.into_any()))
                }
                _ => None,
            };

            for part in owner.iter().chain([&None]).filter_map(|owner| fields.get(owner)).flatten() {
                let part_type = crate::storage::projected_storage_type(context, ty, *part)?.into_parts().0;

                if let Some(declared) = part_type {
                    pending.push(self.add_part(context.semantic_values(), ty, *part, declared));
                }
            }
        }

        Ok(known)
    }

    /// Adds a part of a type. Returns the type of what the part is or refers to.
    pub(crate) fn add_part(
        &mut self,
        values: &SemanticValueStore,
        owner: TypeId,
        part: StorageProjection,
        declared: TypeId,
    ) -> TypeId {
        let ty = values.unborrowed_type(declared);

        if ty != declared {
            self.references.insert((owner, part));
        }

        self.parts.insert((owner, part), ty);

        ty
    }

    fn add_variants<C: CheckerRequestContext + ?Sized>(
        &mut self,
        context: &C,
        union: UnionSymbolId,
    ) -> Result<(), CheckerQueryError<C::UpstreamError>> {
        let union = context.union(union)?.expect("a checked union type retains its declaration");
        let variants = Arc::<[_]>::from(union.variants());

        self.variants
            .extend(variants.iter().map(|variant| (*variant, Arc::clone(&variants))));

        Ok(())
    }

    /// Adds the language's own predicates about raw memory and device memory.
    pub(crate) fn add_memory_predicates<C: CheckerRequestContext + ?Sized>(&mut self, context: &C) {
        use Dependence::{Cleanup, Contents, Memory, Nothing};

        let known = context.available_compiler_known_symbols();

        let predicates = [
            ("AlignedFor", Nothing),
            ("DeviceAlignedFor", Nothing),
            ("NonOverlapping", Nothing),
            // A changed storage is another value.
            ("UninitInitialized", Nothing),
            ("CallableAddressValid", Memory),
            ("ValidRead", Memory),
            ("ValidWrite", Memory),
            ("DeviceValidRead", Memory),
            ("DeviceValidWrite", Memory),
            ("OwnedAllocation", Memory),
            ("SoleOwnership", Memory),
            ("SharedAccess", Memory),
            ("SharedOwnership", Memory),
            ("SameAllocation", Memory),
            ("SharedAliasValid", Memory),
            ("ExclusiveAliasValid", Memory),
            ("EpochCurrent", Memory),
            ("SynchronizedAccess", Memory),
            ("MovementStable", Memory),
            ("FinalizationPending", Memory),
            ("InitializedAs", Contents),
            ("DeviceInitializedAs", Contents),
            ("InitializedRangeAs", Contents),
            ("NulTerminatedRead", Contents),
            ("WideNulTerminatedRead", Contents),
            ("CleanupResolved", Cleanup),
        ];

        self.same_storage = known
            .implementation_symbols::<PredicateSymbolId>(ImplementationHook::SameStorageCondition)
            .next()
            .map(PredicateDefinitionSymbolId::from);

        self.built_in
            .extend(known.declarations().iter().filter_map(|symbol| match symbol {
                bray_symbols::AnySymbolId::Predicate(predicate) => Some(PredicateDefinitionSymbolId::from(*predicate)),
                _ => None,
            }));

        // A predicate that the target leaves out can still be named, as the device ones are.
        let declared = |name| {
            known
                .provider()
                .declaration_symbol::<bray_symbols::PredicateSymbolId>(&declaration_key(name))
                .map(PredicateDefinitionSymbolId::from)
        };

        self.memory.extend(predicates.into_iter().filter_map(|(name, dependence)| {
            let predicate = declared(name)?;

            let reach = match name {
                "InitializedAs" => Reach::One { counted: declared("InitializedRangeAs") },
                "DeviceInitializedAs" => Reach::One { counted: None },
                "AlignedFor" => Reach::Strided,
                "ValidRead"
                | "ValidWrite"
                | "DeviceValidRead"
                | "DeviceValidWrite"
                | "InitializedRangeAs"
                | "SharedAliasValid"
                | "ExclusiveAliasValid"
                | "EpochCurrent"
                | "SynchronizedAccess"
                | "MovementStable"
                | "FinalizationPending"
                | "CleanupResolved" => Reach::Counted,
                "NonOverlapping" => Reach::Apart,
                _ => Reach::Other,
            };

            Some((
                predicate,
                MemoryPredicate {
                    dependence,
                    reach,
                    is_ownership: matches!(name, "OwnedAllocation" | "SoleOwnership"),
                },
            ))
        }));
    }

    /// Whether a predicate is one of the language's own.
    pub(crate) fn is_built_in(&self, predicate: PredicateDefinitionSymbolId) -> bool {
        self.memory.contains_key(&predicate) || self.built_in.contains(&predicate)
    }

    /// Returns a predicate about raw memory, when it is one of the language's own.
    pub(crate) fn memory_predicate(&self, predicate: PredicateDefinitionSymbolId) -> Option<MemoryPredicate> {
        self.memory.get(&predicate).copied()
    }

    /// Lets the size limit apply to the values of a body that has slices or data pointers of these types.
    pub(crate) fn add_sizes<C: CheckerRequestContext + ?Sized>(
        &mut self,
        context: &C,
        types: &BTreeSet<TypeId>,
        length: Option<CallableInstanceData>,
    ) -> Result<(), CheckerQueryError<C::UpstreamError>> {
        let values = context.semantic_values();
        let known = context.available_compiler_known_symbols();

        let predicate = |name| {
            known
                .declaration_symbol::<bray_symbols::PredicateSymbolId>(&declaration_key(name))
                .map(Into::into)
        };

        let pointees = types
            .iter()
            .filter_map(|ty| {
                if crate::representation::type_representation_for_context(context, *ty)
                    != Some(RepresentationRole::RawPointer)
                {
                    return None;
                }

                let TypeData::Named { substitution, .. } = values.type_data(*ty) else {
                    return None;
                };

                only_type_argument(values, *substitution)
            })
            .collect::<BTreeSet<_>>();

        let has_slices = types
            .iter()
            .any(|ty| matches!(values.type_data(values.unborrowed_type(*ty)), TypeData::Slice(_)));

        if pointees.is_empty() && !has_slices {
            return Ok(());
        }

        let stride = context.recognized_standard_library_callable(ImplementationHook::MemoryStrideOf)?;

        let usize = crate::representation::representation_type_for_context(context, RepresentationRole::ScalarUsize);

        let strides = pointees
            .into_iter()
            .filter_map(|pointee| {
                let (callable, parameters) = stride.clone()?;

                let substitution = bray_symbols::GenericSubstitutionData::try_new(
                    bray_symbols::GenericOwnerId::try_new(callable.into_any())
                        .expect("stride_of owns its substitution"),
                    parameters,
                    [GenericArgument::Type(pointee)],
                )
                .expect("stride_of has one type parameter");

                let substitution = values
                    .intern_generic_substitution(substitution)
                    .expect("the stride substitution belongs to this semantic store");

                let callable = CallableInstanceData::new(
                    bray_symbols::CallableDefinitionId::try_new(callable.into_any())
                        .expect("stride_of is a callable definition"),
                    substitution,
                );

                let returned = super::super::ExecutionCallResult::new(values, usize);

                Some((
                    pointee,
                    ExecutionCondition::call(callable, None, [], Vec::new(), Some(returned)),
                ))
            })
            .collect();

        let limit = context.selected_target().machine().size_limit();

        let literal = ConstantValueData::new(
            usize,
            ConstantValueKind::Integer(bray_symbols::IntegerConstant::from_u64(limit)),
        );

        self.sizes = Some(Sizes {
            range: Range::new(BigInt::ZERO, BigInt::from(limit)),
            limit: ExecutionCondition::new(K::Literal(Arc::new(literal))),
            length,
            counts: [
                "ValidRead",
                "ValidWrite",
                "InitializedRangeAs",
                "SharedAliasValid",
                "ExclusiveAliasValid",
                "EpochCurrent",
                "SynchronizedAccess",
                "MovementStable",
                "FinalizationPending",
            ]
            .into_iter()
            .filter_map(predicate)
            .collect(),
            allocation: predicate("OwnedAllocation"),
            strides,
        });

        Ok(())
    }

    /// Returns what a condition that holds says about contents by naming places that are the same storage: they contain
    /// the same.
    pub(crate) fn same_contents(
        &self,
        values: &SemanticValueStore,
        condition: &ExecutionCondition,
    ) -> Vec<ExecutionCondition> {
        let Some(same) = self.same_storage else {
            return Vec::new();
        };

        condition
            .conjuncts()
            .filter_map(|part| {
                let K::Trusted(trusted) = part.kind() else {
                    return None;
                };

                let K::Predicate(predicate, places) = trusted.kind() else {
                    return None;
                };

                let ty = only_type_argument(values, predicate.substitution())?;

                match &places[..] {
                    [left, right]
                        if predicate.definition() == same
                            && !matches!(values.type_data(ty), TypeData::Borrow { .. }) =>
                    {
                        Some(ExecutionCondition::value_alias(left.clone(), right.clone()))
                    }
                    _ => None,
                }
            })
            .filter(|alias| !alias.is_unknown())
            .collect()
    }

    /// What the size limit adds to trusted evidence: its count, the bytes of the counted values and the size of an
    /// allocation are within the size limit.
    pub(crate) fn size_bounds(
        &self,
        values: &SemanticValueStore,
        trusted: &ExecutionCondition,
    ) -> Vec<ExecutionCondition> {
        let (Some(sizes), K::Trusted(condition)) = (&self.sizes, trusted.kind()) else {
            return Vec::new();
        };

        let K::Predicate(predicate, operands) = condition.kind() else {
            return Vec::new();
        };

        let [_, count, ..] = &operands[..] else {
            return Vec::new();
        };

        let bytes = if sizes.counts.contains(&predicate.definition()) {
            only_type_argument(values, predicate.substitution())
                .and_then(|counted| sizes.strides.get(&counted))
                .map(|stride| {
                    ExecutionCondition::operation(BoundOperator::Multiply, vec![count.clone(), stride.clone()])
                })
        } else if sizes.allocation == Some(predicate.definition()) {
            None
        } else {
            return Vec::new();
        };

        [Some(count.clone()), bytes]
            .into_iter()
            .flatten()
            .map(|value| ExecutionCondition::operation(BoundOperator::LessEqual, vec![value, sizes.limit.clone()]))
            .collect()
    }

    pub(crate) fn type_of(&self, value: &ExecutionCondition) -> Option<TypeId> {
        match value.kind() {
            // A value with some parts replaced has the type of the value that it was.
            K::Constructed(base, _) => self.type_of(base),
            K::Updated { sequence, .. } => self.type_of(sequence),
            K::Result => self.result,
            K::Input(name) => self.named(name),
            K::Projection(part, owner) => self.part(self.type_of(owner)?, *part),
            K::Element(sequence, _) => self.part(self.type_of(sequence)?, StorageProjection::AnyElement),
            K::Call(_, _, _, _, returned) => returned.map(|returned| returned.ty),
            K::Expression(expression) => self.expressions.as_ref()?.expression(*expression).map(|result| result.ty()),
            K::Literal(value) => Some(value.ty()),
            K::BodyValue(_, ty) | K::BodyOwner(_, ty) | K::Position(ConditionPosition { ty, .. }) => Some(*ty),
            _ => None,
        }
    }

    fn named(&self, name: &ValueName) -> Option<TypeId> {
        self.names.get(name).copied().or_else(|| {
            let (part, owner) = name.projections.split_last()?;

            let owner = ValueName { root: name.root.clone(), projections: owner.into() };

            self.part(self.named(&owner)?, *part)
        })
    }

    /// Returns the type of a part of a value.
    pub(crate) fn part(&self, owner: TypeId, part: StorageProjection) -> Option<TypeId> {
        self.parts.get(&(owner, any_element(part))).copied()
    }

    /// Whether a term leads to a part that neither the body nor its conditions select.
    pub(crate) fn is_unnamed(&self, value: &ExecutionCondition) -> bool {
        let (part, owner) = match value.kind() {
            K::Projection(part, owner) => (any_element(*part), owner),
            K::Element(owner, _) => (StorageProjection::AnyElement, owner),
            _ => return false,
        };

        self.type_of(owner).is_some_and(|ty| self.unnamed.contains(&(ty, part))) || self.is_unnamed(owner)
    }

    /// Returns the type of the part that a path leads to in a value, unless the path leads through a reference.
    pub(crate) fn own_part(&self, owner: TypeId, path: &[StorageProjection]) -> Option<TypeId> {
        path.iter().try_fold(owner, |owner, part| {
            if self.is_reference(owner, *part) {
                return None;
            }

            self.part(owner, *part)
        })
    }

    /// Returns the parts of a type that the body or its conditions select, with their types.
    pub(crate) fn parts_of(&self, owner: TypeId) -> impl Iterator<Item = (StorageProjection, TypeId)> {
        self.parts
            .iter()
            .filter(move |((ty, _), _)| *ty == owner)
            .map(|((_, part), ty)| (*part, *ty))
    }

    /// Whether a part of a value is a reference to what its type describes.
    pub(crate) fn is_reference(&self, owner: TypeId, part: StorageProjection) -> bool {
        self.references.contains(&(owner, any_element(part)))
    }

    fn scalar(&self, value: &ExecutionCondition) -> Option<&ScalarType> {
        self.scalars.get(&self.type_of(value.computed_value())?)
    }

    /// The integers that a value's type contains. A slice length is also within the size limit.
    pub(crate) fn range(&self, value: &ExecutionCondition) -> Option<&Range> {
        match (value.computed_value().kind(), &self.sizes) {
            (K::Expression(id), _) if self.exact.contains(id) => None,
            (K::Call(ExecutionCallee::Function(function), ..), Some(sizes))
                if sizes.length.as_ref() == Some(function) =>
            {
                Some(&sizes.range)
            }
            _ => match self.scalar(value) {
                Some(ScalarType::Integer(range)) => Some(range),
                _ => None,
            },
        }
    }

    /// The integers that a type contains.
    pub(crate) fn range_of(&self, ty: TypeId) -> Option<&Range> {
        match self.scalars.get(&ty)? {
            ScalarType::Integer(range) => Some(range),
            ScalarType::Boolean | ScalarType::Floating => None,
        }
    }

    /// Whether equal values of a value's type can replace each other in any condition, as integers, `bool` and `char`
    /// values can.
    pub(crate) fn replaces_equal(&self, value: &ExecutionCondition) -> bool {
        matches!(self.scalar(value), Some(ScalarType::Boolean | ScalarType::Integer(_)))
    }

    pub(crate) fn is_integer(&self, value: &ExecutionCondition) -> bool {
        match value.computed_value().kind() {
            K::Literal(value) => literal_integer(value).is_some(),
            // The exponent and the shift count can have another type.
            K::Operation(
                BoundOperator::Exponentiate | BoundOperator::ShiftLeft | BoundOperator::ShiftRight,
                operands,
            ) => self.is_integer(&operands[0]),
            // Long calculations nest in the first operand.
            K::Operation(operator, operands) => {
                is_arithmetic(*operator) && operands.iter().rev().any(|operand| self.is_integer(operand))
            }
            _ => matches!(self.scalar(value), Some(ScalarType::Integer(_))),
        }
    }

    /// The integers of the type in which an operation calculates.
    pub(super) fn operation_range(&self, value: &ExecutionCondition) -> Option<&Range> {
        self.range_of(self.integer_type(value)?)
    }

    /// The type of an integer, or the one in which an operation calculates it.
    pub(super) fn integer_type(&self, value: &ExecutionCondition) -> Option<TypeId> {
        let value = value.computed_value();

        match value.kind() {
            K::Operation(
                BoundOperator::Exponentiate | BoundOperator::ShiftLeft | BoundOperator::ShiftRight,
                operands,
            ) => self.integer_type(&operands[0]),
            K::Operation(operator, operands) if is_arithmetic(*operator) => {
                operands.iter().rev().find_map(|operand| self.integer_type(operand))
            }
            _ => self.type_of(value).filter(|ty| self.range_of(*ty).is_some()),
        }
    }

    /// The integers that a calculation can result in, as far as the types of its operands say. The proof rules never say
    /// less.
    pub(crate) fn calculated_range(&self, value: &ExecutionCondition) -> Option<Range> {
        let value = value.computed_value();

        match value.kind() {
            K::Literal(literal) => literal_integer(literal).map(|integer| Range::new(integer.clone(), integer)),
            K::Operation(operator, operands) => {
                let ranges = operands
                    .iter()
                    .map(|operand| self.calculated_range(operand))
                    .collect::<Option<Vec<_>>>()?;

                match (operator, ranges.as_slice()) {
                    (BoundOperator::Add, [range]) => Some(range.clone()),
                    (BoundOperator::Subtract, [range]) => Some(range.negated()),
                    (BoundOperator::Add, [left, right]) => Some(left.plus(right)),
                    (BoundOperator::Subtract, [left, right]) => Some(left.plus(&right.negated())),
                    _ => operation_range(*operator, &ranges),
                }
            }
            _ => self.range(value).cloned(),
        }
    }

    /// Whether a value is a real or a complex number. Equal ones can still differ, because `0.0 == -0.0`.
    pub(super) fn is_floating(&self, value: &ExecutionCondition) -> bool {
        match value.computed_value().kind() {
            K::Literal(value) => matches!(value.kind(), ConstantValueKind::Real(_) | ConstantValueKind::Complex { .. }),
            K::Operation(operator, operands) => {
                is_arithmetic(*operator) && operands.iter().rev().any(|operand| self.is_floating(operand))
            }
            _ => matches!(self.scalar(value), Some(ScalarType::Floating)),
        }
    }

    pub(super) fn is_boolean(&self, value: &ExecutionCondition) -> bool {
        match value.computed_value().kind() {
            K::Boolean(_)
            | K::Predicate(..)
            | K::VariantTest(..)
            | K::Trusted(_)
            | K::Entry { .. }
            | K::Every { .. }
            | K::JoinPath(_) => true,
            K::Operation(operator, _) => !is_arithmetic(*operator),
            _ => matches!(self.scalar(value), Some(ScalarType::Boolean)),
        }
    }
}

pub(crate) fn literal_integer(value: &ConstantValueData) -> Option<BigInt> {
    match value.kind() {
        ConstantValueKind::Integer(value) => Some(crate::constant::to_big_integer(value)),
        ConstantValueKind::Character(value) => Some(u32::from(*value).into()),
        _ => None,
    }
}

/// All elements of a sequence have the same type.
const fn any_element(part: StorageProjection) -> StorageProjection {
    match part {
        StorageProjection::Element(_)
        | StorageProjection::ElementFromInput(_)
        | StorageProjection::ElementFromStart(_)
        | StorageProjection::ElementFromEnd(_) => StorageProjection::AnyElement,
        part => part,
    }
}

pub(crate) const fn is_arithmetic(operator: BoundOperator) -> bool {
    !matches!(
        operator,
        BoundOperator::LogicalNot
            | BoundOperator::LogicalAnd
            | BoundOperator::LogicalOr
            | BoundOperator::Equal
            | BoundOperator::NotEqual
            | BoundOperator::Less
            | BoundOperator::LessEqual
            | BoundOperator::Greater
            | BoundOperator::GreaterEqual
    )
}

/// Returns the type argument of a declaration whose only parameter is a type.
pub(crate) fn only_type_argument(values: &SemanticValueStore, substitution: GenericSubstitutionId) -> Option<TypeId> {
    match values.generic_substitution_data(substitution).bindings() {
        [binding] => match binding.argument() {
            GenericArgument::Type(ty) => Some(ty),
            GenericArgument::Constant(_) => None,
        },
        _ => None,
    }
}
