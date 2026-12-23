use bray_bound_tree::ConstructionInputId;
use bray_ir::{
    ConversionTarget, MirAggregateKind, MirConstruction, MirFieldReference, MirOperand, MirOperationKind,
    MirPlaceEffect, MirProjection, MirProjectionKind, MirStorageId, MirUnit, MirValueId,
};
use bray_symbols::{ConstantValueKind, SemanticValueStore, StructFieldSymbolId, TypeData, TypeId};
use hashbrown::HashMap;

use super::super::terms::value_id;
use super::declared::BorrowRules;
use super::model::Holder;

/// A fixed part of a value whose borrows are tracked on their own.
///
/// The payload of a union belongs to the whole union.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(super) enum Part {
    Field(StructFieldSymbolId),
    TupleElement(u32),
    NullableValue,
    /// The element of an array at a position that the body doesn't calculate.
    Element(u32),
    /// All parts of a value that the body doesn't name.
    Rest,
}

impl Part {
    fn of(projection: &MirProjection, values: &SemanticValueStore) -> Option<Self> {
        match projection.kind() {
            MirProjectionKind::Field(MirFieldReference::Struct(field)) => Some(Self::Field(*field)),
            MirProjectionKind::TupleField(position) => Some(Self::TupleElement(*position)),
            MirProjectionKind::NullableValue => Some(Self::NullableValue),
            kind => array_position(kind, projection.source_type(), values).map(Self::Element),
        }
    }

    /// Returns the projection that leads to the part, when one does.
    const fn projection(self) -> Option<MirProjectionKind> {
        match self {
            Self::Field(field) => Some(MirProjectionKind::Field(MirFieldReference::Struct(field))),
            Self::TupleElement(position) => Some(MirProjectionKind::TupleField(position)),
            Self::NullableValue => Some(MirProjectionKind::NullableValue),
            Self::Element(position) => Some(MirProjectionKind::ElementFromStart(position)),
            Self::Rest => None,
        }
    }
}

/// Returns the position of the element that a projection of an array selects, when the body doesn't calculate it.
pub(super) fn array_position(
    projection: &MirProjectionKind,
    array: TypeId,
    values: &SemanticValueStore,
) -> Option<u32> {
    let TypeData::Array { length, .. } = values.type_data(array) else {
        return None;
    };

    let position = match projection {
        MirProjectionKind::ElementFromStart(position) => return Some(*position),
        MirProjectionKind::ElementFromEnd(position) => {
            let length = values.constant_term_integer(*length)?.to_u64()?;

            length.checked_sub(u64::from(*position) + 1)?
        }
        MirProjectionKind::Index(MirOperand::Constant { value, .. }) => {
            match values.shared_constant_value_data(*value).kind() {
                ConstantValueKind::Integer(position) => position.to_u64()?,
                _ => return None,
            }
        }
        _ => return None,
    };

    u32::try_from(position).ok()
}

/// Visits every place that a body names, with what happens to it.
pub(super) fn for_each_place(unit: &MirUnit, mut visit: impl FnMut(MirStorageId, &[MirProjection], MirPlaceEffect)) {
    for operation in unit.operations() {
        operation.kind().for_each_place_effect(&mut visit);
    }

    for block in unit.blocks() {
        let terminator = block.terminator().kind();

        terminator.for_each_place_effect(&mut visit);
        terminator.for_each_successor_edge(|edge| edge.for_each_place_effect(&mut visit));
    }
}

/// Returns the parts that an operation puts together to its result, with the operand that each of them gets.
pub(super) fn built_parts(operation: &MirOperationKind) -> Option<Vec<(Part, &MirOperand)>> {
    match operation {
        MirOperationKind::Aggregate(aggregate) => match aggregate.kind() {
            MirAggregateKind::Tuple => Some((0..).map(Part::TupleElement).zip(aggregate.operands()).collect()),
            MirAggregateKind::NullablePresent => {
                Some(aggregate.operands().iter().map(|value| (Part::NullableValue, value)).collect())
            }
            MirAggregateKind::Array => Some((0..).map(Part::Element).zip(aggregate.operands()).collect()),
            MirAggregateKind::RepeatedArray | MirAggregateKind::Range => None,
        },
        MirOperationKind::Construct(construction) => built_fields(construction),
        MirOperationKind::Convert { operand, conversion }
            if *conversion.target() == ConversionTarget::NullablePresent =>
        {
            Some(vec![(Part::NullableValue, operand)])
        }
        _ => None,
    }
}

fn built_fields(construction: &MirConstruction) -> Option<Vec<(Part, &MirOperand)>> {
    construction
        .inputs()
        .iter()
        .map(|input| match input.input() {
            ConstructionInputId::StructField(field) => Some((Part::Field(field), input.value())),
            ConstructionInputId::UnionPayloadField(_) | ConstructionInputId::CallableParameter(_) => None,
        })
        .collect()
}

/// One row of what a holder may hold: the whole value of a storage or an operation, or a part of it.
#[derive(Clone, Debug)]
struct Row {
    holder: Holder,
    ty: TypeId,
    /// The row of what the value's references lead to, when they can lead to further borrows.
    inside: Option<usize>,
    /// Whether the value itself, and what is inside it, can take in a borrow that the body can name.
    takes_named: (bool, bool),
    parts: Vec<(Part, usize)>,
    /// The row after the last one of the value and its parts.
    end: usize,
}

/// The rows of the storages and values of a body that can hold borrows.
///
/// Each of them has a row for its whole value, one for each part that the body names somewhere in a value of that type,
/// and one for the rest of its parts. A borrow in the row of a value may lie anywhere in that value. Code that reads a
/// part therefore gets what the rows of the values around it hold too.
#[derive(Clone, Debug)]
pub(super) struct Rows {
    rows: Vec<Row>,
    inside: usize,
    storages: Box<[Option<usize>]>,
    values: Box<[Option<usize>]>,
}

/// The rows on the way to a place.
#[derive(Clone, Debug)]
pub(super) struct PlaceRows {
    /// The rows of the values around the last one.
    pub(super) around: Vec<usize>,
    /// The row of the smallest tracked part that has the place in it.
    pub(super) row: usize,
    /// Whether that part is the place itself.
    pub(super) is_exact: bool,
}

impl Rows {
    pub(super) fn new(unit: &MirUnit, values: &SemanticValueStore, rules: &BorrowRules<'_>) -> Self {
        let mut rows = Self {
            rows: Vec::new(),
            inside: 0,
            storages: Box::new([]),
            values: Box::new([]),
        };

        let parts = named_parts(unit, values, rules);
        let context = Context { values, rules, parts: &parts };

        rows.storages = unit
            .storages_with_ids()
            .map(|(id, storage)| {
                (storage.addresses().is_none() && (rules.carries_borrows)(storage.ty()))
                    .then(|| rows.add(&context, Holder::Storage(id), storage.ty(), &mut Vec::new()))
            })
            .collect();

        rows.values = unit
            .values()
            .iter()
            .enumerate()
            .map(|(index, value)| {
                (rules.carries_borrows)(value.ty()).then(|| {
                    let holder = Holder::Value(value_id(unit.unit(), index));

                    rows.add(&context, holder, value.ty(), &mut Vec::new())
                })
            })
            .collect();

        rows
    }

    /// Adds the rows of a value and its parts. `around` lists the types of the values around it, so that a type that
    /// wrongly contains itself doesn't get rows forever.
    fn add(&mut self, context: &Context<'_>, holder: Holder, ty: TypeId, around: &mut Vec<TypeId>) -> usize {
        let BorrowRules { carries_borrows, names_borrows, .. } = context.rules;

        let (leads_further, inside_takes_named) = match context.values.type_data(ty) {
            TypeData::Borrow { target, .. } => (carries_borrows(*target), names_borrows(*target)),
            _ => (true, names_borrows(ty)),
        };

        let inside = leads_further.then(|| {
            self.inside += 1;

            self.inside - 1
        });

        let row = self.rows.len();

        self.rows.push(Row {
            holder,
            ty,
            inside,
            takes_named: (names_borrows(ty), inside_takes_named),
            parts: Vec::new(),
            end: row + 1,
        });

        if !around.contains(&ty) {
            around.push(ty);

            for (part, ty) in context.parts.get(&ty).into_iter().flatten() {
                let added = self.add(context, holder, *ty, around);

                self.rows[row].parts.push((*part, added));
            }

            around.pop();
        }

        self.rows[row].end = self.rows.len();

        row
    }

    /// Returns the number of rows, and how many of them have a row for what their references lead to.
    pub(super) const fn counts(&self) -> (usize, usize) {
        (self.rows.len(), self.inside)
    }

    /// Returns the holder that each row belongs to.
    pub(super) fn holders(&self) -> impl Iterator<Item = (usize, Holder)> + '_ {
        self.rows.iter().map(|row| row.holder).enumerate()
    }

    pub(super) fn inside(&self, row: usize) -> Option<usize> {
        self.rows[row].inside
    }

    pub(super) fn takes_named(&self, row: usize) -> (bool, bool) {
        self.rows[row].takes_named
    }

    /// Returns the rows of the parts directly in a value.
    pub(super) fn parts(&self, row: usize) -> &[(Part, usize)] {
        &self.rows[row].parts
    }

    /// Returns the rows of a value and of all parts in it.
    pub(super) fn with_parts(&self, row: usize) -> std::ops::Range<usize> {
        row..self.rows[row].end
    }

    pub(super) fn storage(&self, storage: MirStorageId) -> Option<usize> {
        self.storages[slot(storage.slot())]
    }

    pub(super) fn value(&self, value: MirValueId) -> Option<usize> {
        self.values[slot(value.slot())]
    }

    /// Adds the rows, path and type of each tracked part in a value that has no tracked parts itself. `path` leads to the
    /// value, and `around` has the rows of the values around it. The path of the rest of a value leads to that value.
    pub(super) fn add_smallest_parts(
        &self,
        row: usize,
        around: &mut Vec<usize>,
        path: &mut Vec<MirProjection>,
        into: &mut Vec<(PlaceRows, Box<[MirProjection]>, TypeId)>,
    ) {
        let ty = self.rows[row].ty;

        if self.parts(row).is_empty() {
            let rows = PlaceRows { around: around.clone(), row, is_exact: true };

            into.push((rows, path.clone().into_boxed_slice(), ty));
        }

        around.push(row);

        for (part, inner) in self.parts(row) {
            let length = path.len();

            path.extend(
                part.projection()
                    .map(|projection| MirProjection::new(projection, ty, self.rows[*inner].ty)),
            );

            self.add_smallest_parts(*inner, around, path, into);
            path.truncate(length);
        }

        around.pop();
    }

    /// Returns the rows on the way to a place, up to the first projection that leaves the tracked parts.
    pub(super) fn place(
        &self,
        values: &SemanticValueStore,
        storage: MirStorageId,
        projections: &[MirProjection],
    ) -> Option<PlaceRows> {
        let mut found = PlaceRows {
            around: Vec::new(),
            row: self.storage(storage)?,
            is_exact: true,
        };

        for projection in projections {
            let part = Part::of(projection, values)
                .and_then(|part| self.parts(found.row).iter().find(|(named, _)| *named == part));

            let Some((_, row)) = part else {
                found.is_exact = false;

                break;
            };

            found.around.push(found.row);
            found.row = *row;
        }

        Some(found)
    }
}

struct Context<'body> {
    values: &'body SemanticValueStore,
    rules: &'body BorrowRules<'body>,
    parts: &'body HashMap<TypeId, Vec<(Part, TypeId)>>,
}

/// Returns the parts that can hold borrows of each type whose parts the body names in a place, with the rest of its parts
/// when there can be others.
fn named_parts(
    unit: &MirUnit,
    values: &SemanticValueStore,
    rules: &BorrowRules<'_>,
) -> HashMap<TypeId, Vec<(Part, TypeId)>> {
    let mut parts = HashMap::<_, Vec<_>>::new();

    for_each_place(unit, |_, projections, _| {
        for projection in projections {
            let Some(part) = Part::of(projection, values) else {
                continue;
            };

            let ty = projection.result_type();
            let named = parts.entry(projection.source_type()).or_default();

            if (rules.carries_borrows)(ty) && !named.iter().any(|(named, _)| *named == part) {
                named.push((part, ty));
            }
        }
    });

    for (ty, named) in &mut parts {
        // A nullable has only one part.
        if !named.is_empty() && !matches!(values.type_data(*ty), TypeData::Nullable(_)) {
            named.push((Part::Rest, *ty));
        }
    }

    parts
}

fn slot(slot: u32) -> usize {
    usize::try_from(slot).expect("MIR slots fit in usize")
}
