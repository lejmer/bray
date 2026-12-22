use bray_binder::BindingQueryContext;
use bray_bound_tree::{
    BoundExpression, BoundExpressionId, BoundMemberSelector, BoundReferenceTarget, BoundStructuredExpressionKind,
    CheckedTemplateNodeId, CheckedTemplateOperation, SelectedOperation, SemanticSelection, StorageAccessId,
    StorageAccessPurpose, StorageAccessRoot, StorageBinding, StorageBindingTarget, StorageIdentityId, StoragePath,
    StoragePlan,
};
use bray_symbols::{BorrowKind, SymbolOrdinal, TypeData, TypeId};

use super::build::{SourceTemplateBuilder, incomplete};
use super::projection::Part;
use super::state::StateOwner;
use crate::fact::FactQueryError;

/// Where an expression finds its value.
pub(super) enum Location {
    /// A part of a variable that no mutable borrow names. The template keeps the value of the whole variable.
    Variable {
        root: StorageIdentityId,
        parts: Vec<(Part, TypeId)>,
    },
    /// The place in memory that this mutable borrow names.
    Place(CheckedTemplateNodeId),
    /// A value without storage that other code can change.
    Value(CheckedTemplateNodeId),
}

/// Returns the variables that a mutable borrow names somewhere in the code. Only these need a place in memory.
pub(super) fn borrowed_variables(storage: &StoragePlan) -> std::collections::BTreeSet<StorageIdentityId> {
    storage
        .access_plans()
        .iter()
        .filter(|plan| plan.purpose() == StorageAccessPurpose::Borrow(BorrowKind::Mutable))
        .filter_map(|plan| borrowed_variable(storage, plan.access()))
        .collect()
}

fn borrowed_variable(storage: &StoragePlan, mut access: StorageAccessId) -> Option<StorageIdentityId> {
    loop {
        match storage.access(access).expect("a planned access exists").root() {
            StorageAccessRoot::Storage(root) => return Some(root),
            StorageAccessRoot::Borrow(capability) => {
                let capability = storage.borrow_capability(capability).expect("a planned borrow exists");

                if capability.entry_binding().is_some() {
                    return None;
                }

                access = capability.access();
            }
            // What a stored borrow leads to got its place where the borrow was made.
            StorageAccessRoot::BorrowedStorage { .. }
            | StorageAccessRoot::OwnedIndirection { .. }
            | StorageAccessRoot::Recovery(_) => return None,
        }
    }
}

impl SourceTemplateBuilder<'_, '_, '_> {
    /// Finds where the value of an expression is. An expression that doesn't name storage is computed.
    pub(super) fn location(&mut self, expression: BoundExpressionId) -> Result<Location, FactQueryError> {
        if let Some(location) = self.named_location(expression)? {
            return Ok(location);
        }

        self.computed(expression).map(Location::Value)
    }

    /// Finds the storage that an expression names, such as `counter.steps[0]`.
    fn named_location(&mut self, id: BoundExpressionId) -> Result<Option<Location>, FactQueryError> {
        let unit = self.unit;

        let expression = unit
            .view()
            .expression(id)
            .ok_or_else(|| incomplete("missing_bound_expression"))?;

        if expression.is_recovered() {
            return Err(incomplete("recovered_bound_expression"));
        }

        let ty = self
            .types
            .expression(id)
            .filter(|result| !result.is_recovered())
            .map(|result| result.ty())
            .ok_or_else(|| incomplete("missing_expression_type"))?;

        let location = match expression {
            BoundExpression::Name(name) => self.name_location(name.target())?,
            BoundExpression::PatternReference(reference) => {
                self.name_location(BoundReferenceTarget::Local(reference.binding().into()))?
            }
            BoundExpression::MemberAccess(member) => match (member.selector(), self.selections.expression(id)) {
                (Some(BoundMemberSelector::Target), _) => Some(self.target_location(member.receiver())?),
                (Some(BoundMemberSelector::TupleElement(index)), _) => {
                    let receiver = self.location(member.receiver())?;

                    Some(self.part_location(receiver, Part::TupleElement(SymbolOrdinal::new(*index)), ty)?)
                }
                (_, Some(SemanticSelection::Operation(SelectedOperation::Member(target))))
                    if target.constant_reference().is_none() =>
                {
                    let receiver = self.location(member.receiver())?;

                    Some(self.part_location(receiver, Part::Member(target.member()), ty)?)
                }
                _ => None,
            },
            BoundExpression::Structured(structured) => match structured.kind() {
                BoundStructuredExpressionKind::ElementIndex | BoundStructuredExpressionKind::SliceIndex
                    if !self.is_custom_index(id) =>
                {
                    Some(self.element_location(structured, ty)?)
                }
                BoundStructuredExpressionKind::TrustBoundary => {
                    let [operand] = structured.operands() else {
                        return Err(incomplete("invalid_trust_boundary_operand_count"));
                    };

                    self.named_location(*operand)?
                }
                _ => None,
            },
            _ => None,
        };

        location.map(|location| self.reached(location, ty)).transpose()
    }

    fn name_location(&mut self, target: BoundReferenceTarget) -> Result<Option<Location>, FactQueryError> {
        let binding =
            StorageBindingTarget::from_reference_target(target).and_then(|target| self.storage.binding(target));

        let location = match binding {
            Some(StorageBinding::Identity(root)) => self.variable(root),
            Some(StorageBinding::Access(access)) => self.access_location(access)?,
            None => None,
        };

        Ok(location.or_else(|| self.bindings.get(&target).copied().map(Location::Value)))
    }

    /// Finds what a borrow that `receiver` holds leads to. The target of a box goes through its storage policy, which a
    /// template can't reach, as for a box pattern.
    fn target_location(&mut self, receiver: BoundExpressionId) -> Result<Location, FactQueryError> {
        let ty = self
            .types
            .expression(receiver)
            .expect("a target selection has a checked receiver type")
            .ty();

        let TypeData::Borrow { target, .. } = *self.context.semantic_values().type_data(ty) else {
            return Err(incomplete("unsupported const target of a box"));
        };

        let receiver = self.location(receiver)?;

        // A contract names what its receiver leads to without the borrow.
        if self.location_type(&receiver) == target {
            return Ok(receiver);
        }

        self.dereferenced(receiver)
    }

    fn element_location(
        &mut self,
        expression: &bray_bound_tree::BoundStructuredExpression,
        ty: TypeId,
    ) -> Result<Location, FactQueryError> {
        let subject = *expression
            .operands()
            .first()
            .ok_or_else(|| incomplete("invalid_index_operand_count"))?;

        let subject = self.location(subject)?;

        let part = if expression.kind() == BoundStructuredExpressionKind::ElementIndex {
            let [_, index] = expression.operands() else {
                return Err(incomplete("invalid_index_operand_count"));
            };

            Part::Element(self.operand(*index)?)
        } else {
            let (lower, upper) = self.slice_bounds(expression)?;

            Part::Elements { lower, upper }
        };

        self.part_location(subject, part, ty)
    }

    /// Finds the storage that a planned access reaches, when this template has it.
    fn access_location(&mut self, access: StorageAccessId) -> Result<Option<Location>, FactQueryError> {
        let storage = self.storage;
        let record = storage.access(access).expect("a planned access exists");

        if !StoragePath::inline_projections(record.projections()) {
            return Ok(None);
        }

        let base = match record.root() {
            StorageAccessRoot::Storage(root) => self.variable(root),
            StorageAccessRoot::Borrow(capability) => self.borrowed_location(capability)?,
            StorageAccessRoot::BorrowedStorage { capability, storage } => match self.variable(storage) {
                Some(location) => Some(location),
                None => self.borrowed_location(capability)?,
            },
            StorageAccessRoot::OwnedIndirection { .. } | StorageAccessRoot::Recovery(_) => None,
        };

        let Some(mut location) = base else {
            return Ok(None);
        };

        for projection in record.projections() {
            let owner = self.location_type(&location);
            let ty = self.projected_type(owner, *projection)?;
            let part = self.storage_part(owner, *projection)?;

            location = self.part_location(location, part, ty)?;
        }

        Ok(Some(location))
    }

    /// Finds the storage that a borrow names, or the input that holds the borrow.
    fn borrowed_location(
        &mut self,
        capability: bray_bound_tree::BorrowCapabilityId,
    ) -> Result<Option<Location>, FactQueryError> {
        let capability = self.storage.borrow_capability(capability).expect("a planned borrow exists");

        let Some(target) = capability.entry_binding() else {
            return self.access_location(capability.access());
        };

        let root = match self.storage.binding(target) {
            Some(StorageBinding::Identity(root)) => Some(root),
            Some(StorageBinding::Access(access)) => self.storage.root_identity(access),
            None => None,
        };

        Ok(root.and_then(|root| self.variable(root)))
    }

    fn variable(&mut self, root: StorageIdentityId) -> Option<Location> {
        if let Some(place) = self.places.get(&root) {
            return Some(Location::Place(*place));
        }

        self.state_values
            .contains_key(&StateOwner::Variable(root))
            .then(|| Location::Variable { root, parts: Vec::new() })
    }

    pub(super) fn location_type(&self, location: &Location) -> TypeId {
        match location {
            Location::Variable { root, parts } => parts.last().map_or_else(
                || self.node_type(self.state_values[&StateOwner::Variable(*root)]),
                |part| part.1,
            ),
            Location::Place(place) => self
                .mutable_target(self.node_type(*place))
                .expect("a place has the type of a mutable borrow"),
            Location::Value(value) => self.node_type(*value),
        }
    }

    /// Reads the value that a location has now.
    pub(super) fn read(&mut self, location: Location) -> CheckedTemplateNodeId {
        match location {
            Location::Variable { root, parts } => {
                let value = self
                    .current_state(root)
                    .expect("a variable has a value where the code names it");

                self.part_of(value, &parts)
            }
            Location::Place(place) => self.load(place),
            Location::Value(value) => value,
        }
    }

    /// Selects a part of a part of a value.
    pub(super) fn part_of(
        &mut self,
        mut value: CheckedTemplateNodeId,
        parts: &[(Part, TypeId)],
    ) -> CheckedTemplateNodeId {
        for (part, ty) in parts {
            value = self.push_node(part.of(value), *ty);
        }

        value
    }

    /// Finds a part of what a location has, or leads to through borrows.
    pub(super) fn part_location(
        &mut self,
        mut location: Location,
        part: Part,
        ty: TypeId,
    ) -> Result<Location, FactQueryError> {
        while self.leads_to_place(self.location_type(&location)) {
            location = self.dereferenced(location)?;
        }

        // The parts behind a shared borrow aren't parts of the storage that holds the borrow.
        let behind_borrow = self.is_borrow(self.location_type(&location));

        Ok(match location {
            Location::Variable { root, mut parts } if !matches!(part, Part::Elements { .. }) => {
                parts.push((part, ty));

                Location::Variable { root, parts }
            }
            Location::Place(place) if !behind_borrow => {
                let ty = self.mutable_borrow(ty)?;

                Location::Place(self.push_node(part.of(place), ty))
            }
            location => {
                let value = self.read(location);

                Location::Value(self.push_node(part.of(value), ty))
            }
        })
    }

    /// Finds what the borrow at a location leads to.
    fn dereferenced(&mut self, location: Location) -> Result<Location, FactQueryError> {
        let ty = self.location_type(&location);
        let value = self.read(location);

        let TypeData::Borrow { kind, target } = *self.context.semantic_values().type_data(ty) else {
            panic!("only a borrow leads to other storage");
        };

        Ok(if kind == BorrowKind::Mutable && self.kind.runs_code() {
            Location::Place(value)
        } else {
            Location::Value(self.push_node(CheckedTemplateOperation::Target { subject: value }, target))
        })
    }

    /// Follows the mutable borrows that an expression of type `ty` looks through.
    pub(super) fn reached(&mut self, mut location: Location, ty: TypeId) -> Result<Location, FactQueryError> {
        let depth = self.borrow_depth(ty);

        loop {
            let from = self.location_type(&location);

            if self.borrow_depth(from) <= depth || !self.leads_to_place(from) {
                return Ok(location);
            }

            location = self.dereferenced(location)?;
        }
    }

    /// Returns a value without the mutable borrows that code of type `ty` looks through.
    pub(super) fn reached_value(
        &mut self,
        value: CheckedTemplateNodeId,
        ty: TypeId,
    ) -> Result<CheckedTemplateNodeId, FactQueryError> {
        let location = self.reached(Location::Value(value), ty)?;

        Ok(self.read(location))
    }

    /// Returns the value of an operand of a built-in operation, which looks through every mutable borrow.
    pub(super) fn operand(&mut self, expression: BoundExpressionId) -> Result<CheckedTemplateNodeId, FactQueryError> {
        let value = self.expression(expression)?;
        let ty = self.context.semantic_values().unborrowed_type(self.node_type(value));

        self.reached_value(value, ty)
    }

    /// Returns a mutable borrow of what `expression` names, or of a new variable with its value.
    pub(super) fn mutable_place(
        &mut self,
        expression: BoundExpressionId,
        target: TypeId,
    ) -> Result<CheckedTemplateNodeId, FactQueryError> {
        let location = self.location(expression)?;

        match self.reached(location, target)? {
            Location::Place(place) => Ok(place),
            Location::Value(value) => {
                let node = self.node(value).operation();

                if matches!(node, CheckedTemplateOperation::Declaration { .. }) {
                    return self.unheld_place(value);
                }

                self.new_place(value)
            }
            Location::Variable { root, .. } => {
                panic!("a variable that a mutable borrow names has a place in memory: {root:?}")
            }
        }
    }

    /// Returns a mutable borrow of storage that no constant evaluation can reach, such as a static.
    pub(super) fn unheld_place(
        &mut self,
        value: CheckedTemplateNodeId,
    ) -> Result<CheckedTemplateNodeId, FactQueryError> {
        let ty = self.mutable_borrow(self.node_type(value))?;

        Ok(self.push_node(
            CheckedTemplateOperation::Borrow { kind: BorrowKind::Mutable, operand: value },
            ty,
        ))
    }

    pub(super) fn mutable_borrow(&self, target: TypeId) -> Result<TypeId, FactQueryError> {
        let ty = TypeData::Borrow { kind: BorrowKind::Mutable, target };

        Ok(self.context.semantic_values().intern_type(ty)?)
    }

    pub(super) fn mutable_target(&self, ty: TypeId) -> Option<TypeId> {
        match self.context.semantic_values().type_data(ty) {
            TypeData::Borrow { kind: BorrowKind::Mutable, target } => Some(*target),
            _ => None,
        }
    }

    fn is_borrow(&self, ty: TypeId) -> bool {
        matches!(self.context.semantic_values().type_data(ty), TypeData::Borrow { .. })
    }

    /// Returns the kinds of the borrows around a type, from the outside in.
    fn borrows(&self, mut ty: TypeId) -> impl Iterator<Item = BorrowKind> + '_ {
        std::iter::from_fn(move || {
            let TypeData::Borrow { kind, target } = *self.context.semantic_values().type_data(ty) else {
                return None;
            };

            ty = target;

            Some(kind)
        })
    }

    fn borrow_depth(&self, ty: TypeId) -> usize {
        self.borrows(ty).count()
    }

    /// Returns whether a value of a type is a borrow that leads to a place in memory. Templates that only observe
    /// values look through a mutable borrow as through a shared one.
    fn leads_to_place(&self, ty: TypeId) -> bool {
        self.kind.runs_code() && self.borrows(ty).any(|kind| kind == BorrowKind::Mutable)
    }
}
