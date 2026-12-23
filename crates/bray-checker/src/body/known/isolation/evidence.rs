use std::collections::BTreeSet;

use bray_bound_tree::{CheckedMemoryOperationKind, StorageProjection};
use bray_ir::{
    MirMemoryOperation, MirOperand, MirOperation, MirOperationId, MirOperationKind, MirPlace, MirValueId,
    MirValueOrigin,
};
use bray_symbols::{AccessPathStep, BorrowKind, ConstantValueKind, TypeData, TypeId};

use super::storage::{Isolations, leads_behind};
use crate::body::dataflow::BodyLocation;
use crate::body::known::operations::ContractCall;
use crate::body::loans::{EndChanges, InputPath, LoanId};
use crate::body::paths::MovePathId;
use crate::body::terms::{BodyTerms, BodyValueName, created_from, value_name};
use crate::execution_guarantees::parts::overlay;
use crate::{ExecutionCondition, ExecutionConditionKind as K};

/// Storage that an input of the body names, by the steps from the input.
#[derive(Clone, Copy)]
pub(super) struct IsolatedStorage<'a> {
    pub(super) position: u32,
    pub(super) steps: &'a [AccessPathStep],
    /// How many of the steps lead through the last reference or raw pointer. The steps after them stay in the storage there
    /// and in what it owns through boxes.
    pub(super) behind: usize,
}

impl<'a> IsolatedStorage<'a> {
    /// Returns the storage that a declaration names. Its path doesn't tell a box from a reference, so each box counts as a
    /// reference.
    pub(super) fn declared(path: &'a InputPath) -> Self {
        let last = path.steps.iter().rposition(|step| *step == AccessPathStep::Target);

        Self {
            position: path.position,
            steps: &path.steps,
            behind: last.map_or(0, |last| last + 1),
        }
    }

    /// Whether the storage lies directly behind the input, and not behind another reference or raw pointer.
    fn is_direct(self) -> bool {
        self.behind == 1 && self.steps.first() == Some(&AccessPathStep::Target)
    }
}

/// What a value leads to at one point of a body.
pub(super) struct Leads {
    pub(super) ty: TypeId,
    /// The place that it leads to.
    pub(super) places: ExecutionCondition,
    /// What it contains.
    pub(super) contents: ExecutionCondition,
}

/// The search for a part of a value that may lead to isolated storage.
struct Search<'a, 'body> {
    isolations: &'a Isolations<'a, 'body>,
    /// The storage that an input of the body names, or none for storage of the body itself, where no input leads.
    storage: Option<IsolatedStorage<'a>>,
    terms: &'a BodyTerms<'body>,
    /// What the inputs of calls lead to that promise the isolation from them.
    promised: Vec<ExecutionCondition>,
    /// The names that paths meet with and that the search is inside of. Each path into a loop from outside it is checked
    /// too, so what holds there holds in the loop when no path inside it changes that.
    met: BTreeSet<BodyValueName>,
}

impl<'body> Isolations<'_, 'body> {
    /// Returns what an operand leads to at a location.
    pub(super) fn leads_of(&self, location: BodyLocation, operand: &MirOperand) -> Leads {
        Leads {
            ty: self.type_of(operand),
            places: self.place_terms(self.type_of(operand)).observed_at(location, operand),
            contents: self.premises.terms.observed_at(location, operand),
        }
    }

    /// Returns the term of an input when the body starts.
    pub(super) fn entry_of(&self, terms: &BodyTerms<'_>, position: u32) -> ExecutionCondition {
        match self.input_storage(position) {
            Some(storage) => {
                let place = MirPlace::new(storage, [], self.storage_type(storage));

                terms.operand_at_entry(&MirOperand::Move(place))
            }
            None => BodyTerms::unused_input(position, self.input_type(position)),
        }
    }

    pub(super) fn input_type(&self, position: u32) -> TypeId {
        self.input_storage(position).map_or_else(
            || self.premises.clauses.inputs[usize::try_from(position).expect("a position fits")],
            |storage| self.storage_type(storage),
        )
    }

    /// Whether a type is a reference or a raw pointer to a value without borrows. What it reaches depends only on where it
    /// points.
    pub(super) fn is_flat(&self, ty: TypeId) -> bool {
        self.target_type(ty).is_some_and(|target| !self.loans().carries_borrows(target))
    }

    /// Whether a value of a type can lead to some storage, when `by_address` says whether a raw pointer may lead there. A
    /// box leads only to memory that it owns, and then only a raw pointer can lead there too.
    pub(super) fn can_lead(&self, from: TypeId, by_address: bool) -> bool {
        self.loans().carries_borrows(from)
            || by_address && (self.loans().rules.end_changes)(from) != EndChanges::Nothing
    }

    /// Whether an operand is a raw pointer or leads to one, or the body may have got it from one. What an input borrows is
    /// apart from the memory that another input owns, because the caller can't lend out what it gives away.
    pub(super) fn comes_from_address(&self, location: BodyLocation, operand: &MirOperand) -> bool {
        let loans = self.loans();
        let leads_to_pointers = loans.rules.leads_to_pointers;

        leads_to_pointers(self.type_of(operand))
            || self.names.may_reach(location, Some(operand), None).into_iter().any(|loan| {
                let loan = loans.loan(loan);

                loan.is_behind_reference() && leads_to_pointers(self.storage_type(loan.place().storage()))
            })
            || *self.gets_address_targets.get_or_init(|| self.may_get_address_target())
                && !self.names_source(location, operand)
    }

    /// Whether a name shows that a reference leads to storage of the body itself, or to storage that an input leads to. A
    /// name that goes on through a reference in another value of the body only shows where the body keeps that reference.
    fn names_source(&self, location: BodyLocation, operand: &MirOperand) -> bool {
        self.named_storage(operand, &self.target_name(location, operand))
            .is_some_and(|named| !named.is_behind() || self.input_position(named.storage).is_some())
    }

    /// Whether an operation of the body can give it a reference to where a raw pointer leads. The loans of such a reference
    /// don't show the pointer when a `borrows(...)` clause names only what lies behind it. A result that leads to statics
    /// which a clause names comes from no pointer.
    fn may_get_address_target(&self) -> bool {
        let loans = self.loans();
        let unit = self.premises.unit;

        unit.operations_with_ids().any(|(id, operation)| {
            let kind = operation.kind();

            if !matches!(
                kind,
                MirOperationKind::Call(_) | MirOperationKind::Async(_) | MirOperationKind::Memory(_)
            ) {
                return false;
            }

            let (mut gets_pointer, mut gets_reference) = (false, false);

            kind.for_each_operand(|operand| {
                let ty = self.type_of(operand);

                gets_pointer |= (loans.rules.leads_to_pointers)(ty);
                gets_reference |= loans.carries_references(ty);
            });

            let gives_reference = operation.result().is_some_and(|result| {
                loans.carries_references(unit.value(result).expect("a result belongs to its body").ty())
            });

            let names_statics = loans.rules.call_statics.iter().any(|(call, _)| *call == id);

            gives_reference && !gets_reference && !names_statics || gets_pointer && (gives_reference || gets_reference)
        })
    }

    /// Whether the body's declaration requires that nothing an input reaches points into the storage, or nothing outside
    /// the program when there is no input.
    pub(super) fn is_declared(&self, storage: IsolatedStorage<'_>, from: Option<&InputPath>) -> bool {
        self.loans().rules.body.is_some_and(|declared| {
            declared.required.iter().any(|required| {
                // What isolates storage also isolates its parts and what they own through boxes.
                let isolates = required.storage.position == storage.position
                    && required.storage.steps.len() >= storage.behind
                    && steps_within(&required.storage.steps, storage.steps).is_some();

                isolates
                    && match (&required.from, from) {
                        (None, None) => true,
                        (Some(required), Some(from)) => {
                            required.position == from.position && steps_within(&required.steps, &from.steps).is_some()
                        }
                        _ => false,
                    }
            })
        })
    }

    /// Whether the storage lies behind an exclusive borrow, which no value of type `from` that reaches these loans can
    /// lead behind too.
    pub(super) fn is_exclusive(&self, storage: IsolatedStorage<'_>, from: TypeId, reached: &[LoanId]) -> bool {
        storage.is_direct()
            && self.is_exclusive_borrow(self.input_type(storage.position))
            && !(self.loans().rules.leads_to_pointers)(from)
            && !self.leads_back(storage, reached)
    }

    pub(super) fn is_exclusive_borrow(&self, ty: TypeId) -> bool {
        matches!(
            self.premises.constants.type_data(ty),
            TypeData::Borrow { kind: BorrowKind::Mutable, .. }
        )
    }

    /// Whether the storage at a location is what the path to it named when the body started, with everything that it owns
    /// through boxes. `is_unchanged` says whether the terms on the way to it and in it are as they were.
    pub(super) fn keeps_storage(
        &self,
        location: BodyLocation,
        storage: IsolatedStorage<'_>,
        owns_memory: bool,
        is_unchanged: impl FnOnce() -> bool,
    ) -> bool {
        let rules = &self.loans().rules;
        let ty = self.input_type(storage.position);
        let is_reference = self.target_type(ty).is_some();

        if is_reference && storage.is_direct() && !owns_memory {
            return true;
        }

        // No term says what other code stores in open storage or behind a raw pointer, or what the body stores behind the
        // references in an input that it got by value.
        let is_open = (rules.guards_borrows)(ty) || (rules.changes_shared)(ty);

        if is_open && !self.leads_only_here(ty) {
            return false;
        }

        // Another box can contain the same as the one that it replaces.
        if owns_memory && self.replaces_owned(location) {
            return false;
        }

        // Only a borrow, a raw pointer or something that owns memory can lead the path elsewhere.
        let leads_on = |ty| {
            self.loans().carries_borrows(ty)
                || (rules.leads_to_pointers)(ty)
                || (rules.end_changes)(ty) != EndChanges::Nothing
        };

        if (is_open || !is_reference || (rules.leads_to_pointers)(ty)) && self.changes_targets(location, &leads_on) {
            return false;
        }

        is_unchanged()
    }

    /// Whether what the body's own declaration requires and what its calls promise says about each part of a value that it
    /// doesn't lead to the storage.
    pub(super) fn leads_apart(
        &self,
        location: BodyLocation,
        storage: IsolatedStorage<'_>,
        leads: &Leads,
        reached: &[LoanId],
    ) -> bool {
        if !self.shows_borrows(location, leads.ty) || self.leads_back(storage, reached) {
            return false;
        }

        self.searches_apart(Some(storage), leads)
    }

    /// Whether each part of a value comes from an input as the body got it or from what the body made itself, with nothing
    /// that other code may have put there.
    pub(super) fn is_all_known(&self, location: BodyLocation, leads: &Leads) -> bool {
        self.shows_borrows(location, leads.ty) && self.searches_apart(None, leads)
    }

    fn searches_apart(&self, storage: Option<IsolatedStorage<'_>>, leads: &Leads) -> bool {
        // What a target without borrows contains doesn't matter, only where it lies.
        let (terms, term) = if self.is_flat(leads.ty) {
            (self.place_terms(leads.ty), &leads.places)
        } else {
            (self.premises.terms, &leads.contents)
        };

        let mut search = Search {
            isolations: self,
            storage,
            terms,
            promised: storage.map_or_else(Vec::new, |storage| self.promised(storage, terms)),
            met: BTreeSet::new(),
        };

        search.is_apart(term)
    }

    fn leads_back(&self, storage: IsolatedStorage<'_>, reached: &[LoanId]) -> bool {
        let place = self.input_storage(storage.position);

        reached
            .iter()
            .any(|loan| leads_behind(self.loans(), *loan, place, storage.position))
    }

    /// Returns what the inputs of calls lead to after them, for the inputs from which a call promises that the storage is
    /// isolated. A term counts only with a name that this call gave, because only then the call ran before.
    fn promised(&self, storage: IsolatedStorage<'_>, terms: &BodyTerms<'body>) -> Vec<ExecutionCondition> {
        let declared = |operation: &MirOperation| (self.loans().rules.declared)(operation.kind());

        let calls = self.premises.owners_of_calls(terms, |_, operation| {
            ContractCall::of(operation).is_some()
                && declared(operation).is_some_and(|declared| !declared.isolated.is_empty())
        });

        let mut promised = Vec::new();

        for (id, inputs) in calls {
            let operation = self.premises.operation(id);

            let (Some(declared), Some(call)) = (declared(operation), ContractCall::of(operation)) else {
                continue;
            };

            for isolation in declared.isolated.iter().filter(|isolation| isolation.is_whole()) {
                let Some(from) = &isolation.from else {
                    continue;
                };

                let position = usize::try_from(from.position).expect("a position fits");

                if self.names_storage(id, &call, isolation.storage.position, storage)
                    && let Some(after) = inputs.after.get(position)
                    && !after.contains_unknown()
                    && is_written_by(after, id)
                {
                    promised.push(after.clone());
                }
            }
        }

        promised
    }

    /// Whether an argument of a call is a reference or a raw pointer to a target that has all of the storage.
    fn names_storage(
        &self,
        operation: MirOperationId,
        call: &ContractCall<'_>,
        position: u32,
        storage: IsolatedStorage<'_>,
    ) -> bool {
        let argument = usize::try_from(position)
            .ok()
            .and_then(|position| call.arguments().get(position).copied().flatten());

        storage.is_direct()
            && argument.is_some_and(|argument| {
                let terms = self.place_terms(self.type_of(argument));
                let name = terms.observed_at(BodyLocation::Operation(operation), argument);

                *overlay(&name).0 == self.entry_of(terms, storage.position)
            })
    }
}

impl<'body> Search<'_, 'body> {
    /// Whether nothing that a term leads to lies in the storage.
    fn is_apart(&mut self, term: &ExecutionCondition) -> bool {
        if self.promised.contains(term) || self.is_exclusive_and_flat(term) {
            return true;
        }

        match term.kind() {
            // A raw pointer can lead to memory that an input owns through a box, and no condition about the input says that
            // it doesn't.
            K::Projection(StorageProjection::OwnedTarget, _) => false,
            K::Constructed(base, parts) => self.is_constructed_apart(base, parts),
            K::Present(held)
            | K::Repeated(held)
            | K::Tagged(_, held)
            | K::Projection(_, held)
            | K::Element(held, _)
            | K::Slice { sequence: held, .. } => self.is_apart(held),
            K::Updated { sequence, element, .. } => self.is_apart(sequence) && self.is_apart(element),
            K::Literal(value) => matches!(value.kind(), ConstantValueKind::NullableAbsent),
            K::BodyValue(name, _) => self.is_name_apart(*name),
            _ => false,
        }
    }

    /// Whether a value leads to no such storage that has these parts and, in the rest, what `base` has.
    fn is_constructed_apart(
        &mut self,
        base: &ExecutionCondition,
        parts: &[(StorageProjection, ExecutionCondition)],
    ) -> bool {
        let value = match base.kind() {
            K::Tagged(_, value) => value,
            _ => base,
        };

        // A new value leads only to what its parts lead to.
        if let K::BodyValue(BodyValueName::Value(value), _) = value.kind()
            && let Some(created) = self.created(*value)
        {
            return created.iter().all(|created| {
                let held = parts.iter().find(|(part, _)| Some(*part) == *created);

                held.is_some_and(|(_, held)| self.is_apart(held))
            });
        }

        match self.borrowing_parts(base) {
            // Each part that can hold a borrow is new.
            Some(borrowing) if self.is_owned(base) && has_all(parts, borrowing) => parts
                .iter()
                .filter(|(part, _)| borrowing.contains(part))
                .all(|(_, held)| self.is_apart(held)),
            borrowing => {
                self.is_apart(base)
                    && parts
                        .iter()
                        .filter(|(part, _)| borrowing.is_none_or(|borrowing| borrowing.contains(part)))
                        .all(|(_, held)| self.is_apart(held))
            }
        }
    }

    /// Returns the parts that can hold a borrow in the struct that a term stands for, when its fields are known.
    fn borrowing_parts(&self, term: &ExecutionCondition) -> Option<&'body [StorageProjection]> {
        let premises = self.isolations.premises;
        let ty = premises.constants.unborrowed_type(premises.groups.types().type_of(term)?);

        self.isolations.loans().rules.borrowing_parts.get(&ty).map(Vec::as_slice)
    }

    /// Whether a term names a value that nothing else borrows, because only exclusive references lead to its storage.
    fn is_owned(&self, term: &ExecutionCondition) -> bool {
        let premises = self.isolations.premises;

        match term.kind() {
            K::Projection(part, whole) => {
                let types = premises.groups.types();

                !part.is_raw_place()
                    && types.type_of(whole).is_some_and(|ty| !types.is_reference(ty, *part))
                    && self.is_owned(whole)
            }
            K::Constructed(whole, _) => self.is_owned(whole),
            K::BodyValue(_, ty) => !matches!(
                premises.constants.type_data(*ty),
                TypeData::Borrow { kind: BorrowKind::Shared, .. }
            ),
            _ => false,
        }
    }

    /// Whether a term names what an exclusive borrow leads to, and that holds no borrow. A reference can't lead there too,
    /// but a raw pointer can.
    fn is_exclusive_and_flat(&self, term: &ExecutionCondition) -> bool {
        let K::BodyValue(_, ty) = term.kind() else {
            return false;
        };

        let Some(storage) = self.storage else {
            return false;
        };

        let constants = self.isolations.premises.constants;
        let input = self.isolations.input_type(storage.position);

        if !storage.is_direct() || !matches!(constants.type_data(input), TypeData::Borrow { .. }) {
            return false;
        }

        matches!(
            constants.type_data(*ty),
            TypeData::Borrow { kind: BorrowKind::Mutable, target } if !self.isolations.loans().carries_borrows(*target)
        )
    }

    fn is_name_apart(&mut self, name: BodyValueName) -> bool {
        match name {
            BodyValueName::Entry(path) => {
                let premises = self.isolations.premises;
                let place = premises.facts.move_paths().place(premises.unit.unit(), path);

                self.isolations
                    .input_position(place.storage())
                    .is_some_and(|position| self.is_input_apart(position))
            }
            BodyValueName::Unused(position) => self.is_input_apart(position),
            BodyValueName::Written(BodyLocation::Operation(operation), path) => {
                self.is_promised_by(operation) && self.was_apart(name, operation, path)
            }
            BodyValueName::Joined(..) => self.is_met_apart(name),
            BodyValueName::Value(value) => {
                self.created(value).is_some_and(|borrowing| borrowing.is_empty()) || self.is_met_apart(name)
            }
            _ => false,
        }
    }

    fn is_input_apart(&self, position: u32) -> bool {
        let Some(storage) = self.storage else {
            return true;
        };

        let from = self.isolations.input_type(position);

        let by_address =
            (self.isolations.loans().rules.leads_to_pointers)(self.isolations.input_type(storage.position));

        !self.isolations.can_lead(from, by_address)
            || self.isolations.is_declared(storage, Some(&InputPath::whole(position)))
    }

    /// Whether a call promises that nothing it can store points into the storage: it promises that the storage is isolated
    /// from each input where it can store a borrow.
    fn is_promised_by(&self, id: MirOperationId) -> bool {
        let operation = self.isolations.premises.operation(id);
        let rules = &self.isolations.loans().rules;

        let (Some(storage), Some(declared), Some(call)) =
            (self.storage, (rules.declared)(operation.kind()), ContractCall::of(operation))
        else {
            return false;
        };

        (0..).zip(call.arguments()).all(|(position, argument)| {
            argument.is_some_and(|argument| !(rules.leads_to_borrows)(self.isolations.type_of(argument)))
                || declared.isolated.iter().any(|isolation| {
                    isolation.is_whole()
                        && isolation.from == Some(InputPath::whole(position))
                        && self.isolations.names_storage(id, &call, isolation.storage.position, storage)
                })
        })
    }

    /// Whether what a move path held before an operation that gave it a new name leads to no such storage.
    fn was_apart(&mut self, name: BodyValueName, operation: MirOperationId, path: MovePathId) -> bool {
        if !self.met.insert(name) {
            return true;
        }

        let premises = self.isolations.premises;
        let place = premises.facts.move_paths().place(premises.unit.unit(), path);

        let before = self.terms.at(BodyLocation::Operation(operation), |terms| terms.place(&place));

        self.is_apart(&before)
    }

    /// Whether what a name stands for on each path that meets where it gets its name leads to no such storage.
    fn is_met_apart(&mut self, name: BodyValueName) -> bool {
        let Some(block) = (match name {
            BodyValueName::Joined(block, _) => Some(block),
            BodyValueName::Value(value) => match self.origin(value) {
                MirValueOrigin::BlockParameter(block) => Some(block),
                MirValueOrigin::Operation(_) => None,
            },
            _ => None,
        }) else {
            return false;
        };

        if !self.met.insert(name) {
            return true;
        }

        let edges = self.terms.met_values(block);

        let mut held = edges
            .iter()
            .filter(|(from, _)| self.isolations.is_reached(*from))
            .flat_map(|(_, met)| met)
            .filter(|(met, _)| value_name(met) == Some(name))
            .map(|(_, held)| held)
            .peekable();

        held.peek().is_some() && held.all(|held| self.is_apart(held))
    }

    /// Returns the parts that hold a borrow in a value that an operation of the body creates, or `None` for a value from
    /// elsewhere. A part that terms can't name is `None`.
    fn created(&self, value: MirValueId) -> Option<Vec<Option<StorageProjection>>> {
        let MirValueOrigin::Operation(operation) = self.origin(value) else {
            return None;
        };

        let operation = self.isolations.premises.operation(operation);

        // A null pointer leads nowhere.
        if matches!(operation.kind(), MirOperationKind::Memory(memory) if is_null(memory)) {
            return Some(Vec::new());
        }

        let loans = self.isolations.loans();
        let parts = created_from(operation)?.into_iter();

        Some(
            parts
                .filter(|(_, operand)| loans.carries_borrows(self.isolations.type_of(operand)))
                .map(|(part, _)| part)
                .collect(),
        )
    }

    fn origin(&self, value: MirValueId) -> MirValueOrigin {
        let unit = self.isolations.premises.unit;

        unit.value(value).expect("a named value belongs to its body").origin()
    }
}

/// Returns the steps from one place to another that lies in it or that it leads to. A step to an element doesn't say to
/// which one, so nothing is known to lie in the same element.
fn steps_within<'a>(whole: &[AccessPathStep], part: &'a [AccessPathStep]) -> Option<&'a [AccessPathStep]> {
    let is_exact = |step: &AccessPathStep| !matches!(step, AccessPathStep::Element | AccessPathStep::Range);

    part.strip_prefix(whole).filter(|_| whole.iter().all(is_exact))
}

/// Whether a value has a part that a call changed.
fn is_written_by(term: &ExecutionCondition, call: MirOperationId) -> bool {
    match term.kind() {
        K::BodyValue(BodyValueName::Written(BodyLocation::Operation(operation), _), _) => *operation == call,
        K::Projection(_, whole) => is_written_by(whole, call),
        K::Constructed(whole, parts) => {
            is_written_by(whole, call) || parts.iter().any(|(_, held)| is_written_by(held, call))
        }
        _ => false,
    }
}

fn has_all(parts: &[(StorageProjection, ExecutionCondition)], borrowing: &[StorageProjection]) -> bool {
    borrowing.iter().all(|part| parts.iter().any(|(held, _)| held == part))
}

const fn is_null(memory: &MirMemoryOperation) -> bool {
    matches!(memory.kind(), CheckedMemoryOperationKind::Null { .. })
}
