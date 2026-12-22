use std::collections::BTreeSet;

use bray_symbols::{
    BorrowKind, ConstantPlaceStep, ConstantValueData, ConstantValueId, ConstantValueKind, SemanticValueStore, TypeData,
    TypeId,
};

/// The variables that mutable borrows can name while a constant evaluation runs.
///
/// A mutable borrow is the place of a variable, or of a part of it, in this memory. A call gets the variables of its
/// callers and adds its own after them, so a place means the same in every function.
#[derive(Clone, Copy)]
pub(super) struct ConstantMemory<'values> {
    values: &'values SemanticValueStore,
    id: ConstantValueId,
}

impl<'values> ConstantMemory<'values> {
    /// Returns the memory that `id` stands for.
    pub(super) const fn new(values: &'values SemanticValueStore, id: ConstantValueId) -> Self {
        Self { values, id }
    }

    /// Makes the memory of these variables.
    pub(super) fn of(
        values: &'values SemanticValueStore,
        variables: impl IntoIterator<Item = ConstantValueId>,
    ) -> Self {
        let id = intern(values, unit(values), ConstantValueKind::tuple(variables));

        Self { values, id }
    }

    /// Returns the constant value that stands for this memory.
    pub(super) const fn id(self) -> ConstantValueId {
        self.id
    }

    /// Returns the values of the variables.
    pub(super) fn variables(self) -> &'values [ConstantValueId] {
        let ConstantValueKind::Tuple(variables) = self.values.constant_value_data(self.id).kind() else {
            panic!("the memory of an evaluation lists its variables, not {:?}", self.id);
        };

        variables
    }

    /// Adds variables that have no value yet.
    pub(super) fn with_new_variables(self, count: usize) -> Self {
        let unset = intern(self.values, unit(self.values), ConstantValueKind::Unit);
        let variables = self.variables().iter().copied();

        Self::of(self.values, variables.chain(std::iter::repeat_n(unset, count)))
    }

    /// Keeps only the first variables.
    pub(super) fn truncated(self, count: usize) -> Self {
        let variables = self.variables();

        if variables.len() == count {
            return self;
        }

        Self::of(self.values, variables[..count].iter().copied())
    }

    /// Reads the value of type `ty` at a place.
    pub(super) fn load(self, place: ConstantValueId, ty: TypeId) -> ConstantValueId {
        let (cell, path) = self.place(place);

        let mut value = self.variables()[cell];

        for step in path {
            if let ConstantPlaceStep::Elements { start, count } = step {
                let elements = selected(array(self.values, value), *start, *count);

                return intern(self.values, ty, ConstantValueKind::array(elements.iter().copied()));
            }

            value = part(self.values, value, *step);
        }

        value
    }

    /// Replaces the value at a place. Also returns how many parts of a value it copied.
    pub(super) fn store(self, place: ConstantValueId, value: ConstantValueId) -> (Self, usize) {
        let (cell, path) = self.place(place);

        let mut variables = self.variables().to_vec();
        let mut copied = 0;

        variables[cell] = replaced(self.values, variables[cell], path, value, &mut copied);

        (Self::of(self.values, variables), copied)
    }

    /// Replaces each place in a value by a borrow of the value that it has now.
    pub(super) fn observed(self, value: ConstantValueId) -> ConstantValueId {
        if !contains_place(self.values, value) {
            return value;
        }

        let data = self.values.constant_value_data(value);
        let each = |parts: &[ConstantValueId]| parts.iter().map(|part| self.observed(*part)).collect::<Vec<_>>();

        let kind = match data.kind() {
            ConstantValueKind::Place { .. } => {
                let TypeData::Borrow { target, .. } = *self.values.type_data(data.ty()) else {
                    panic!("a place has the type of a borrow, not {data:?}");
                };

                ConstantValueKind::Borrowed(self.observed(self.load(value, target)))
            }
            ConstantValueKind::Borrowed(value) => ConstantValueKind::Borrowed(self.observed(*value)),
            ConstantValueKind::NullablePresent(value) => ConstantValueKind::NullablePresent(self.observed(*value)),
            ConstantValueKind::Tuple(parts) => ConstantValueKind::tuple(each(parts)),
            ConstantValueKind::Array(parts) => ConstantValueKind::array(each(parts)),
            ConstantValueKind::Product(fields) => {
                ConstantValueKind::product(fields.iter().map(|(field, value)| (*field, self.observed(*value))))
            }
            ConstantValueKind::Union { variant, fields } => {
                ConstantValueKind::union(*variant, fields.iter().map(|(field, value)| (*field, self.observed(*value))))
            }
            kind => panic!("only a value with parts contains a place, not {kind:?}"),
        };

        let ty = data.ty();

        intern(self.values, ty, kind)
    }

    fn place(self, place: ConstantValueId) -> (usize, &'values [ConstantPlaceStep]) {
        let ConstantValueKind::Place { cell, path } = self.values.constant_value_data(place).kind() else {
            panic!(
                "a mutable borrow has a place in memory, not {:?}",
                self.values.constant_value_data(place)
            );
        };

        (usize::try_from(*cell).expect("the number of a variable fits the host"), path)
    }
}

/// Returns the place of a whole variable.
pub(super) fn variable_place(values: &SemanticValueStore, ty: TypeId, cell: usize) -> ConstantValueId {
    let cell = u32::try_from(cell).expect("the evaluation limits keep the number of variables below 2^32");

    intern(values, ty, ConstantValueKind::Place { cell, path: Default::default() })
}

/// Returns the place of a part of a place, or nothing when the place has no such part. `ty` is the type of a mutable
/// borrow of the part.
pub(super) fn part_place(
    values: &SemanticValueStore,
    place: ConstantValueId,
    step: ConstantPlaceStep,
    ty: TypeId,
) -> Option<ConstantValueId> {
    let data = values.constant_value_data(place);

    let ConstantValueKind::Place { cell, path } = data.kind() else {
        panic!("only a mutable borrow has the place of a part, not {data:?}");
    };

    let step = match step {
        ConstantPlaceStep::Element(index) if index >= place_length(values, place) => return None,
        ConstantPlaceStep::Elements { start, count }
            if start.checked_add(count).is_none_or(|end| end > place_length(values, place)) =>
        {
            return None;
        }
        step => step,
    };

    let mut path = path.to_vec();

    // The elements of selected elements are elements of the same array.
    let step = match (path.last().copied(), step) {
        (Some(ConstantPlaceStep::Elements { start: first, .. }), ConstantPlaceStep::Element(index)) => {
            path.pop();

            ConstantPlaceStep::Element(first + index)
        }
        (Some(ConstantPlaceStep::Elements { start: first, .. }), ConstantPlaceStep::Elements { start, count }) => {
            path.pop();

            ConstantPlaceStep::Elements { start: first + start, count }
        }
        (_, step) => step,
    };

    path.push(step);

    Some(intern(values, ty, ConstantValueKind::Place { cell: *cell, path: path.into() }))
}

/// Returns the number of elements at the place of an array or a slice.
pub(super) fn place_length(values: &SemanticValueStore, place: ConstantValueId) -> u64 {
    let data = values.constant_value_data(place);

    if let ConstantValueKind::Place { path, .. } = data.kind()
        && let Some(ConstantPlaceStep::Elements { count, .. }) = path.last()
    {
        return *count;
    }

    let TypeData::Borrow { target, .. } = *values.type_data(data.ty()) else {
        panic!("a place has the type of a borrow, not {data:?}");
    };

    let length = super::known_array_length(values, target)
        .unwrap_or_else(|| panic!("the place of elements belongs to an array, not {data:?}"));

    u64::try_from(length).expect("the length of an array fits u64")
}

/// Returns whether a value is a place or has one in it.
pub(super) fn contains_place(values: &SemanticValueStore, value: ConstantValueId) -> bool {
    let mut pending = vec![value];
    let mut visited = BTreeSet::new();

    while let Some(value) = pending.pop() {
        match values.constant_value_data(value).kind() {
            ConstantValueKind::Place { .. } => return true,
            ConstantValueKind::Borrowed(value) | ConstantValueKind::NullablePresent(value) => pending.push(*value),
            ConstantValueKind::Array(elements)
                if elements
                    .first()
                    .is_some_and(|first| !has_parts(values.constant_value_data(*first).kind())) => {}
            ConstantValueKind::Tuple(parts) | ConstantValueKind::Array(parts) => {
                pending.extend(parts.iter().filter(|part| visited.insert(**part)));
            }
            ConstantValueKind::Product(fields) => {
                pending.extend(fields.iter().map(|field| field.1).filter(|part| visited.insert(*part)));
            }
            ConstantValueKind::Union { fields, .. } => {
                pending.extend(fields.iter().map(|field| field.1).filter(|part| visited.insert(*part)));
            }
            _ => {}
        }
    }

    false
}

/// Returns whether another value of the same type can contain a place.
const fn has_parts(kind: &ConstantValueKind) -> bool {
    !matches!(
        kind,
        ConstantValueKind::Boolean(_)
            | ConstantValueKind::Character(_)
            | ConstantValueKind::Integer(_)
            | ConstantValueKind::Real(_)
            | ConstantValueKind::Complex { .. }
            | ConstantValueKind::String(_)
            | ConstantValueKind::Unit
    )
}

/// Returns the type that a mutable borrow of type `ty` leads to.
pub(super) fn mutable_target(values: &SemanticValueStore, ty: TypeId) -> Option<TypeId> {
    match values.type_data(ty) {
        TypeData::Borrow { kind: BorrowKind::Mutable, target } => Some(*target),
        _ => None,
    }
}

/// Returns the type of a mutable borrow of `target`.
pub(super) fn mutable_borrow_of(values: &SemanticValueStore, target: TypeId) -> TypeId {
    values
        .intern_type(TypeData::Borrow { kind: BorrowKind::Mutable, target })
        .expect("a borrowed type belongs to the store of the evaluation")
}

fn unit(values: &SemanticValueStore) -> TypeId {
    values
        .intern_type(TypeData::tuple([]))
        .expect("the unit type belongs to every store")
}

fn intern(values: &SemanticValueStore, ty: TypeId, kind: ConstantValueKind) -> ConstantValueId {
    values
        .intern_constant_value(ConstantValueData::new(ty, kind))
        .expect("the parts of a value belong to the store of the evaluation")
}

fn array(values: &SemanticValueStore, value: ConstantValueId) -> &[ConstantValueId] {
    match values.constant_value_data(value).kind() {
        ConstantValueKind::Array(elements) => elements,
        kind => panic!("the place of elements belongs to an array, not {kind:?}"),
    }
}

fn range(start: u64, count: u64) -> std::ops::Range<usize> {
    let index = |value| usize::try_from(value).expect("the elements of an array fit the host");

    index(start)..index(start + count)
}

fn selected(elements: &[ConstantValueId], start: u64, count: u64) -> &[ConstantValueId] {
    &elements[range(start, count)]
}

/// Returns a part of a value.
pub(super) fn part(values: &SemanticValueStore, value: ConstantValueId, step: ConstantPlaceStep) -> ConstantValueId {
    let kind = values.constant_value_data(value).kind();

    let part = match (kind, step) {
        (ConstantValueKind::Product(fields), ConstantPlaceStep::StructField(field)) => {
            fields.iter().find(|entry| entry.0 == field).map(|entry| entry.1)
        }
        (ConstantValueKind::Union { fields, .. }, ConstantPlaceStep::UnionPayloadField(field)) => {
            fields.iter().find(|entry| entry.0 == field).map(|entry| entry.1)
        }
        (ConstantValueKind::Tuple(elements), ConstantPlaceStep::TupleElement(index)) => {
            index.to_index().and_then(|index| elements.get(index)).copied()
        }
        (ConstantValueKind::NullablePresent(value), ConstantPlaceStep::NullableValue) => Some(*value),
        (ConstantValueKind::Array(elements), ConstantPlaceStep::Element(index)) => {
            usize::try_from(index).ok().and_then(|index| elements.get(index)).copied()
        }
        _ => None,
    };

    part.unwrap_or_else(|| panic!("a place names a part that its variable has, not {step:?} of {kind:?}"))
}

/// Returns `value` with another value for the part at the end of `path`.
pub(super) fn replaced(
    values: &SemanticValueStore,
    value: ConstantValueId,
    path: &[ConstantPlaceStep],
    replacement: ConstantValueId,
    copied: &mut usize,
) -> ConstantValueId {
    let Some((step, remaining)) = path.split_first() else {
        return replacement;
    };

    let data = values.constant_value_data(value);

    let kind = if let ConstantPlaceStep::Elements { start, count } = *step {
        let mut elements = array(values, value).to_vec();

        *copied += elements.len();
        elements[range(start, count)].copy_from_slice(array(values, replacement));

        ConstantValueKind::array(elements)
    } else {
        let new = replaced(values, part(values, value, *step), remaining, replacement, copied);

        match (data.kind(), *step) {
            (ConstantValueKind::Product(fields), ConstantPlaceStep::StructField(field)) => {
                *copied += fields.len();

                ConstantValueKind::Product(with_field(fields, field, new))
            }
            (ConstantValueKind::Union { variant, fields }, ConstantPlaceStep::UnionPayloadField(field)) => {
                *copied += fields.len();

                ConstantValueKind::Union {
                    variant: *variant,
                    fields: with_field(fields, field, new),
                }
            }
            (ConstantValueKind::Tuple(elements), ConstantPlaceStep::TupleElement(index)) => {
                *copied += elements.len();

                ConstantValueKind::Tuple(with_element(elements, index.to_index(), new))
            }
            (ConstantValueKind::Array(elements), ConstantPlaceStep::Element(index)) => {
                *copied += elements.len();

                ConstantValueKind::Array(with_element(elements, usize::try_from(index).ok(), new))
            }
            (ConstantValueKind::NullablePresent(_), ConstantPlaceStep::NullableValue) => {
                *copied += 1;

                ConstantValueKind::NullablePresent(new)
            }
            (kind, step) => panic!("a place names a part that its variable has, not {step:?} of {kind:?}"),
        }
    };

    intern(values, data.ty(), kind)
}

fn with_field<F: Copy + PartialEq>(
    fields: &[(F, ConstantValueId)],
    field: F,
    value: ConstantValueId,
) -> std::sync::Arc<[(F, ConstantValueId)]> {
    let replaced = |entry: &(F, ConstantValueId)| {
        if entry.0 == field {
            (field, value)
        } else {
            *entry
        }
    };

    fields.iter().map(replaced).collect()
}

fn with_element(
    elements: &[ConstantValueId],
    index: Option<usize>,
    value: ConstantValueId,
) -> std::sync::Arc<[ConstantValueId]> {
    let mut elements = elements.to_vec();

    elements[index.expect("the elements of a value fit the host")] = value;

    elements.into()
}
