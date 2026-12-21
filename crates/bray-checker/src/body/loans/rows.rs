use bray_bound_tree::ConstructionInputId;
use bray_ir::{
    ConversionTarget, MirAggregateKind, MirConstruction, MirFieldReference, MirOperand, MirOperationKind,
    MirPlaceEffect, MirProjection, MirProjectionKind, MirStorageId, MirUnit, MirValueId,
};
use bray_symbols::{SemanticValueStore, StructFieldSymbolId, TypeData, TypeId};
use hashbrown::HashMap;

use super::super::terms::value_id;
use super::declared::BorrowRules;
use super::places::Holder;

/// A fixed part of a value whose borrows are tracked on their own.
///
/// The elements of an array count as one, because a pointer to one of them can reach the others. The payload of a union
/// belongs to the whole union.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(super) enum Part {
    Field(StructFieldSymbolId),
    TupleElement(u32),
    NullableValue,
}

impl Part {
    const fn of(projection: &MirProjectionKind) -> Option<Self> {
        match projection {
            MirProjectionKind::Field(MirFieldReference::Struct(field)) => Some(Self::Field(*field)),
            MirProjectionKind::TupleField(position) => Some(Self::TupleElement(*position)),
            MirProjectionKind::NullableValue => Some(Self::NullableValue),
            _ => None,
        }
    }

    const fn projection(self) -> MirProjectionKind {
        match self {
            Self::Field(field) => MirProjectionKind::Field(MirFieldReference::Struct(field)),
            Self::TupleElement(position) => MirProjectionKind::TupleField(position),
            Self::NullableValue => MirProjectionKind::NullableValue,
        }
    }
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
            MirAggregateKind::Array | MirAggregateKind::RepeatedArray | MirAggregateKind::Range => None,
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
/// Each of them has a row for its whole value and one for each part that the body names somewhere in a value of that
/// type. A borrow in the row of a value may lie anywhere in that value. Code that reads a part therefore gets what the
/// rows of the values around it hold too.
#[derive(Clone, Debug)]
pub(super) struct Rows {
    rows: Vec<Row>,
    inside: usize,
    storages: Box<[Option<usize>]>,
    values: Box<[Option<usize>]>,
}

/// The rows on the way to a place.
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

        let parts = named_parts(unit, rules);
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

    /// Adds the row, path and type of each tracked part in a value that has no tracked parts itself. `path` leads to the
    /// value.
    pub(super) fn add_smallest_parts(
        &self,
        row: usize,
        path: &mut Vec<MirProjection>,
        into: &mut Vec<(usize, Box<[MirProjection]>, TypeId)>,
    ) {
        let ty = self.rows[row].ty;

        if self.parts(row).is_empty() {
            into.push((row, path.clone().into_boxed_slice(), ty));
        }

        for (part, inner) in self.parts(row) {
            path.push(MirProjection::new(part.projection(), ty, self.rows[*inner].ty));
            self.add_smallest_parts(*inner, path, into);
            path.pop();
        }
    }

    /// Returns the rows on the way to a place, up to the first projection that leaves the tracked parts.
    pub(super) fn place(&self, storage: MirStorageId, projections: &[MirProjection]) -> Option<PlaceRows> {
        let mut found = PlaceRows {
            around: Vec::new(),
            row: self.storage(storage)?,
            is_exact: true,
        };

        for projection in projections {
            let part = Part::of(projection.kind())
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

/// Returns the parts that can hold borrows of each type whose parts the body names in a place. Those that the body only
/// builds count too, so that what they hold isn't taken for something that may lie anywhere in the value.
fn named_parts(unit: &MirUnit, rules: &BorrowRules<'_>) -> HashMap<TypeId, Vec<(Part, TypeId)>> {
    let mut parts = HashMap::<_, Vec<_>>::new();

    for_each_place(unit, |_, projections, _| {
        for projection in projections {
            let Some(part) = Part::of(projection.kind()) else {
                continue;
            };

            let ty = projection.result_type();
            let named = parts.entry(projection.source_type()).or_default();

            if (rules.carries_borrows)(ty) && !named.iter().any(|(named, _)| *named == part) {
                named.push((part, ty));
            }
        }
    });

    for operation in unit.operations() {
        let Some(result) = operation.result().and_then(|result| unit.value(result)) else {
            continue;
        };

        let (Some(named), Some(built)) = (parts.get_mut(&result.ty()), built_parts(operation.kind())) else {
            continue;
        };

        for (part, operand) in built {
            let ty = unit.operand_type(operand).expect("a part's operand belongs to its body");

            if (rules.carries_borrows)(ty) && !named.iter().any(|(named, _)| *named == part) {
                named.push((part, ty));
            }
        }
    }

    parts
}

fn slot(slot: u32) -> usize {
    usize::try_from(slot).expect("MIR slots fit in usize")
}
