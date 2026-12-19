use std::collections::{BTreeMap, VecDeque};

use bray_ir::{
    MirBlockId, MirEdge, MirImmediateValue, MirOperand, MirOperationKind, MirPatternPredicate, MirPlaceEffect,
    MirStorageId, MirStorageKind, MirStoreKind, MirTerminatorKind, MirUnit, MirValueId, MirValueOrigin,
    reconstruct_with_edits,
};
use bray_mir_construction::MirConstructionCapability;
use bray_symbols::{
    BorrowKind, ConstantTermData, ConstantTermId, ConstantValueId, ConstantValueKind, SemanticValueStore,
};

use super::super::ConcreteMirContext;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Scalar {
    Unknown,
    Boolean(bool),
    NullablePresent,
    NullableAbsent,
    Constant(bray_symbols::ConstantValueId),
    Overdefined,
}

impl Scalar {
    fn join(self, other: Self) -> Self {
        match (self, other) {
            (Self::Unknown, value) | (value, Self::Unknown) => value,
            (left, right) if left == right => left,
            _ => Self::Overdefined,
        }
    }
}

#[derive(Clone)]
pub(super) struct BlockState {
    pub(super) executable: bool,
    queued: bool,
}

/// Folds scalar constants and branches in one concrete instance body and removes dead scalar work.
/// Returns the unit unchanged when nothing simplifies.
pub fn simplify_concrete_mir<C: ConcreteMirContext>(
    context: &C,
    instance: &C::Instance,
    unit: &MirUnit,
) -> Result<MirUnit, C::Error> {
    let values = context.semantic_values();
    let mut terms = BTreeMap::new();

    for term in unit.referenced_constant_terms() {
        let resolved = context.concrete_constant_term(instance, term)?;

        let data = values.constant_term_data(resolved);

        let ConstantTermData::Value(value) = data else {
            panic!("checked native OpenConstantTerm contract failed: {:?}", resolved);
        };

        terms.insert(term, *value);
    }

    let mut analysis = ScalarAnalysis::new(context, instance, unit, terms);

    analysis.run()?;

    let mut terminators = BTreeMap::new();

    for (block_id, block) in unit.blocks_with_ids() {
        if !analysis.blocks[slot(block_id.slot())].executable {
            continue;
        }

        let local = analysis.evaluate_operations(block_id)?;

        if let Decision::Known(edge) = analysis.decision(block.terminator().kind(), &local)?
            && !matches!(block.terminator().kind(), MirTerminatorKind::Goto(_))
        {
            terminators.insert(block_id, MirTerminatorKind::Goto(edge));
        }
    }

    let aliases = analysis.local_value_aliases()?;
    let omitted = analysis.dead_scalar_operations(&terminators, &aliases);

    if terminators.is_empty() && omitted.is_empty() {
        return Ok(unit.clone());
    }

    let (rewritten, _) =
        reconstruct_with_edits(MirConstructionCapability::obtain(), unit, &terminators, &omitted, &aliases)?;

    Ok(rewritten)
}

enum Decision {
    Known(MirEdge),
    Pending,
    All,
}

pub(super) struct ScalarAnalysis<'a, C: ConcreteMirContext> {
    pub(super) context: &'a C,
    pub(super) instance: &'a C::Instance,
    pub(super) unit: &'a MirUnit,
    pub(super) values: &'a SemanticValueStore,
    terms: BTreeMap<ConstantTermId, ConstantValueId>,
    states: Vec<Scalar>,
    /// The locals that the body initializes once with a scalar and only reads after, by the value that they keep.
    fixed: BTreeMap<MirStorageId, MirOperand>,
    pub(super) blocks: Vec<BlockState>,
    users: Vec<Vec<MirBlockId>>,
    pending: VecDeque<MirBlockId>,
    allow_unknown_edges: bool,
}

impl<'a, C: ConcreteMirContext> ScalarAnalysis<'a, C> {
    fn new(
        context: &'a C,
        instance: &'a C::Instance,
        unit: &'a MirUnit,
        terms: BTreeMap<ConstantTermId, ConstantValueId>,
    ) -> Self {
        let mut users = vec![Vec::new(); unit.values().len()];

        for (block_id, block) in unit.blocks_with_ids() {
            let mut visit = |operand: &MirOperand| {
                if let MirOperand::Value(value) = operand {
                    users[slot(value.slot())].push(block_id);
                }
            };

            for operation in block.operations() {
                unit.operation(*operation)
                    .expect("valid MIR operation")
                    .kind()
                    .for_each_operand(&mut visit);
            }

            block.terminator().kind().for_each_input(&mut visit);

            // A clone is needed only to use the IR's exhaustive mutable edge walker.
            let mut terminator = block.terminator().kind().clone();

            let _ = terminator.try_for_each_edge_mut::<()>(|edge| {
                for argument in edge.arguments() {
                    argument.for_each_operand(&mut visit);
                }

                Ok(())
            });
        }

        for blocks in &mut users {
            blocks.sort_unstable();
            blocks.dedup();
        }

        Self {
            context,
            instance,
            unit,
            values: context.semantic_values(),
            terms,
            states: vec![Scalar::Unknown; unit.values().len()],
            fixed: fixed_locals(unit),
            blocks: vec![BlockState { executable: false, queued: false }; unit.blocks().len()],
            users,
            pending: VecDeque::new(),
            allow_unknown_edges: false,
        }
    }

    fn enqueue(&mut self, block: MirBlockId) {
        let state = &mut self.blocks[slot(block.slot())];

        if !state.queued {
            state.queued = true;
            self.pending.push_back(block);
        }
    }

    fn update_value(&mut self, value: MirValueId, result: Scalar) {
        let index = slot(value.slot());
        let joined = self.states[index].join(result);

        if joined == self.states[index] {
            return;
        }

        self.states[index] = joined;

        // User lists are computed once, so changes reschedule only dependent blocks.
        let users = self.users[index].clone();

        for block in users {
            if self.blocks[slot(block.slot())].executable {
                self.enqueue(block);
            }
        }
    }

    fn enter_root(&mut self, block: MirBlockId) {
        let slot = slot(block.slot());

        self.blocks[slot].executable = true;

        let parameters = self.unit.block(block).expect("valid MIR root").parameters();

        for value in parameters {
            self.update_value(*value, Scalar::Overdefined);
        }

        self.enqueue(block);
    }

    fn run(&mut self) -> Result<(), C::Error> {
        self.enter_root(self.unit.entry());

        if let Some(frame) = self.unit.frame_descriptor() {
            for state in frame.states() {
                self.enter_root(state.entry());
                self.enter_root(state.retention().broadcast());
            }
        }

        self.drain()?;
        self.allow_unknown_edges = true;

        // One conservative completion wave handles cyclic values still unknown at the fixed point.
        for (block, _) in self.unit.blocks_with_ids() {
            if self.blocks[slot(block.slot())].executable {
                self.enqueue(block);
            }
        }

        self.drain()
    }

    fn drain(&mut self) -> Result<(), C::Error> {
        while let Some(block_id) = self.pending.pop_front() {
            self.context.check_cancelled()?;

            self.blocks[slot(block_id.slot())].queued = false;

            let block = self.unit.block(block_id).expect("scheduled MIR block must exist");

            let local = self.evaluate_operations(block_id)?;

            let decision = self.decision(block.terminator().kind(), &local)?;

            match decision {
                Decision::Known(edge) => self.enter_edge(&edge, &local),
                Decision::Pending => {}
                Decision::All => self.enter_all_edges(block.terminator().kind(), &local),
            }
        }

        Ok(())
    }

    fn evaluate_operations(&mut self, block_id: MirBlockId) -> Result<BTreeMap<MirStorageId, Scalar>, C::Error> {
        let mut local = BTreeMap::new();
        let block = self.unit.block(block_id).expect("valid MIR block");

        for operation_id in block.operations() {
            let operation = self.unit.operation(*operation_id).expect("valid MIR operation");

            let kind = operation.kind();

            kind.for_each_retained_block(|entry| {
                if !self.blocks[slot(entry.slot())].executable {
                    self.enter_root(entry);
                }
            });

            if let MirOperationKind::Store { destination, value, .. } = kind {
                if destination.projections().is_empty()
                    && self.unit.storage(destination.storage()).is_some_and(|storage| {
                        matches!(storage.kind(), MirStorageKind::Local | MirStorageKind::Temporary)
                    })
                {
                    let mut invalidates = false;

                    value.for_each_operand(|operand| {
                        invalidates |= match operand {
                            MirOperand::Move(_) => true,
                            MirOperand::Copy(_) => {
                                matches!(self.operand(operand, &local), Scalar::Overdefined)
                            }
                            _ => false,
                        };
                    });

                    if invalidates {
                        local.clear();
                    }

                    let value = self.operand(value, &local);

                    local.insert(destination.storage(), value);
                } else {
                    local.clear();
                }
            } else {
                let mut scalar_operands = true;

                // A nullable query only reads a staged receiver out of its temporary.
                let reads_staged = matches!(kind, MirOperationKind::NullableQuery(_));

                kind.for_each_operand(|operand| {
                    scalar_operands &= match operand {
                        MirOperand::Move(place) => reads_staged && self.staged_value(place).is_some(),
                        MirOperand::Copy(_) => !matches!(self.operand(operand, &local), Scalar::Overdefined),
                        _ => true,
                    };
                });

                if !matches!(kind, MirOperationKind::Borrow { kind: BorrowKind::Shared, place } if place.projections().is_empty())
                    && (!scalar_operands
                        || !matches!(
                            kind,
                            MirOperationKind::Unary { .. }
                                | MirOperationKind::Binary { .. }
                                | MirOperationKind::NumericConversion { .. }
                                | MirOperationKind::NullableQuery(_)
                        ))
                {
                    local.clear();
                }
            }

            if let Some(result) = operation.result() {
                let value = self.operation(result, kind, &local)?;

                self.update_value(result, value);
            }
        }

        Ok(local)
    }

    pub(super) fn operand(&self, operand: &MirOperand, local: &BTreeMap<MirStorageId, Scalar>) -> Scalar {
        match operand {
            MirOperand::Value(value) => self.states[slot(value.slot())],
            MirOperand::Constant { value, .. } => Scalar::Constant(*value),
            MirOperand::ConstantTerm { term, .. } => Scalar::Constant(
                *self
                    .terms
                    .get(term)
                    .expect("concrete MIR term must resolve before scalar analysis"),
            ),
            MirOperand::Immediate { value: MirImmediateValue::Boolean(value), .. } => Scalar::Boolean(*value),
            MirOperand::Immediate { value: MirImmediateValue::NullableAbsent, .. } => Scalar::NullableAbsent,
            MirOperand::Copy(place) if place.projections().is_empty() => match local.get(&place.storage()).copied() {
                Some(value @ (Scalar::Boolean(_) | Scalar::Constant(_) | Scalar::NullableAbsent)) => value,
                _ => match self.fixed.get(&place.storage()) {
                    Some(value) => self.operand(value, local),
                    None => Scalar::Overdefined,
                },
            },
            MirOperand::Immediate { .. } | MirOperand::Copy(_) | MirOperand::Move(_) => Scalar::Overdefined,
        }
    }

    pub(super) fn boolean(&self, state: Scalar) -> Option<bool> {
        match state {
            Scalar::Boolean(value) => Some(value),
            Scalar::Constant(value) => match self.values.constant_value_data(value).kind() {
                ConstantValueKind::Boolean(value) => Some(*value),
                _ => None,
            },
            _ => None,
        }
    }

    pub(super) fn nullable_present(&self, state: Scalar) -> Option<bool> {
        match state {
            Scalar::NullablePresent => Some(true),
            Scalar::NullableAbsent => Some(false),
            Scalar::Constant(value) => match self.values.constant_value_data(value).kind() {
                ConstantValueKind::NullablePresent(_) => Some(true),
                ConstantValueKind::NullableAbsent => Some(false),
                _ => None,
            },
            _ => None,
        }
    }

    /// The value a lowered call stored once into an unprojected temporary.
    fn staged_value(&self, place: &bray_ir::MirPlace) -> Option<MirValueId> {
        match self.staged_scalar(place) {
            Some(MirOperand::Value(value)) => Some(value),
            _ => None,
        }
    }

    /// The scalar operand stored once into an unprojected temporary. A read of the temporary reads that scalar, because
    /// the store runs before any read and nothing else writes it.
    pub(super) fn staged_scalar(&self, place: &bray_ir::MirPlace) -> Option<MirOperand> {
        if !place.projections().is_empty()
            || !self
                .unit
                .storage(place.storage())
                .is_some_and(|storage| matches!(storage.kind(), MirStorageKind::Temporary))
        {
            return None;
        }

        let mut stores = self.unit.operations().iter().filter_map(|operation| match operation.kind() {
            MirOperationKind::Store { destination, value, .. } if destination.storage() == place.storage() => {
                Some(value)
            }
            _ => None,
        });

        match (stores.next(), stores.next()) {
            (
                Some(
                    operand @ (MirOperand::Value(_)
                    | MirOperand::Constant { .. }
                    | MirOperand::ConstantTerm { .. }
                    | MirOperand::Immediate { .. }),
                ),
                None,
            ) => Some(operand.clone()),
            _ => None,
        }
    }

    pub(super) fn nullable_operand(&self, operand: &MirOperand, local: &BTreeMap<MirStorageId, Scalar>) -> Scalar {
        if let MirOperand::Move(place) = operand
            && let Some(value) = self.staged_value(place)
        {
            return self.nullable_operand(&MirOperand::Value(value), local);
        }

        if let MirOperand::Value(value) = operand
            && let MirValueOrigin::Operation(operation) = self.unit.value(*value).expect("valid MIR value").origin()
            && let MirOperationKind::Borrow { kind: BorrowKind::Shared, place } =
                self.unit.operation(operation).expect("valid MIR operation").kind()
            && place.projections().is_empty()
        {
            let state = local.get(&place.storage()).copied().unwrap_or(Scalar::Overdefined);

            if self.nullable_present(state).is_some() {
                return state;
            }
        }

        self.operand(operand, local)
    }

    fn decision(
        &self,
        terminator: &MirTerminatorKind,
        local: &BTreeMap<MirStorageId, Scalar>,
    ) -> Result<Decision, C::Error> {
        let result = match terminator {
            MirTerminatorKind::Branch { condition, then_edge, else_edge } => {
                let state = self.operand(condition, local);

                match self.boolean(state) {
                    Some(true) => Decision::Known(then_edge.clone()),
                    Some(false) => Decision::Known(else_edge.clone()),
                    None => self.unresolved_decision(state),
                }
            }
            MirTerminatorKind::PatternBranch { subject, predicate, matched, unmatched } => {
                let state = self.operand(subject, local);

                let known = match predicate {
                    MirPatternPredicate::NullablePresent => {
                        self.nullable_present(self.nullable_operand(subject, local))
                    }
                    MirPatternPredicate::NullableAbsent => self
                        .nullable_present(self.nullable_operand(subject, local))
                        .map(|present| !present),
                    MirPatternPredicate::Literal(value) => self.equals_constant(state, *value),
                    MirPatternPredicate::Constant(term) => {
                        let term = self.context.concrete_constant_term(self.instance, *term)?;

                        let data = self.values.constant_term_data(term);

                        let bray_symbols::ConstantTermData::Value(value) = data else {
                            panic!("checked native OpenConstantTerm contract failed: {:?}", term);
                        };

                        self.equals_constant(state, *value)
                    }
                    _ => None,
                };

                match known {
                    Some(true) => Decision::Known(matched.clone()),
                    Some(false) => Decision::Known(unmatched.clone()),
                    None => self.unresolved_decision(state),
                }
            }
            MirTerminatorKind::Switch { discriminant, cases, otherwise } => {
                let state = self.operand(discriminant, local);

                if let Some(case) = cases
                    .iter()
                    .find(|case| self.equals_constant(state, case.value()) == Some(true))
                {
                    Decision::Known(case.edge().clone())
                } else if matches!(state, Scalar::Constant(_) | Scalar::Boolean(_) | Scalar::NullableAbsent)
                    && cases
                        .iter()
                        .all(|case| self.equals_constant(state, case.value()) == Some(false))
                {
                    Decision::Known(otherwise.clone())
                } else {
                    self.unresolved_decision(state)
                }
            }
            _ => Decision::All,
        };

        Ok(result)
    }

    fn equals_constant(&self, state: Scalar, value: bray_symbols::ConstantValueId) -> Option<bool> {
        match state {
            Scalar::Constant(actual) => Some(actual == value),
            Scalar::Boolean(actual) => match self.values.constant_value_data(value).kind() {
                ConstantValueKind::Boolean(expected) => Some(actual == *expected),
                _ => None,
            },
            Scalar::NullableAbsent => Some(matches!(
                self.values.constant_value_data(value).kind(),
                ConstantValueKind::NullableAbsent
            )),
            _ => None,
        }
    }

    fn unresolved_decision(&self, state: Scalar) -> Decision {
        if matches!(state, Scalar::Unknown) && !self.allow_unknown_edges {
            Decision::Pending
        } else {
            Decision::All
        }
    }

    fn enter_edge(&mut self, edge: &MirEdge, local: &BTreeMap<MirStorageId, Scalar>) {
        let arguments = edge
            .arguments()
            .iter()
            .map(|argument| match argument {
                MirOperand::Move(place) if place.projections().is_empty() => {
                    local.get(&place.storage()).copied().unwrap_or(Scalar::Overdefined)
                }
                _ => self.operand(argument, local),
            })
            .collect::<Vec<_>>();

        self.enter_successor(edge.target(), Some(&arguments));
    }

    fn enter_all_edges(&mut self, terminator: &MirTerminatorKind, local: &BTreeMap<MirStorageId, Scalar>) {
        let mut explicit = BTreeMap::<MirBlockId, usize>::new();

        // A clone lets the existing exhaustive edge walker expose argument-bearing edges.
        let mut terminator = terminator.clone();

        let _ = terminator.try_for_each_edge_mut::<()>(|edge| {
            *explicit.entry(edge.target()).or_default() += 1;
            self.enter_edge(edge, local);

            Ok(())
        });

        terminator.for_each_successor(|target| {
            let count = explicit.entry(target).or_default();

            if *count > 0 {
                *count -= 1;
            } else {
                self.enter_successor(target, None);
            }
        });
    }

    fn enter_successor(&mut self, target: MirBlockId, arguments: Option<&[Scalar]>) {
        let slot = slot(target.slot());
        let newly_executable = !self.blocks[slot].executable;

        self.blocks[slot].executable = true;

        let parameters = self.unit.block(target).expect("valid MIR successor").parameters();

        for (index, parameter) in parameters.iter().enumerate() {
            let incoming = arguments
                .and_then(|arguments| arguments.get(index))
                .copied()
                .unwrap_or(Scalar::Overdefined);

            self.update_value(*parameter, incoming);
        }

        if newly_executable {
            self.enqueue(target);
        }
    }
}

/// Returns the locals that the body initializes once with a constant, and otherwise only reads or borrows to share. They
/// keep that value wherever the body reads them, such as after a check that branches.
fn fixed_locals(unit: &MirUnit) -> BTreeMap<MirStorageId, MirOperand> {
    let mut initialized = BTreeMap::new();
    let mut changed = std::collections::BTreeSet::new();

    let mut note = |storage: MirStorageId, projections: &[bray_ir::MirProjection], effect: MirPlaceEffect| {
        let keeps = projections.is_empty()
            && matches!(effect, MirPlaceEffect::Read | MirPlaceEffect::Borrow(BorrowKind::Shared));

        if !keeps {
            changed.insert(storage);
        }
    };

    for (_, block) in unit.blocks_with_ids() {
        for operation in block.operations() {
            let kind = unit.operation(*operation).expect("valid MIR operation").kind();

            if let MirOperationKind::Store { kind: MirStoreKind::Initialize, destination, value } = kind
                && destination.projections().is_empty()
                && matches!(
                    value,
                    MirOperand::Constant { .. }
                        | MirOperand::ConstantTerm { .. }
                        | MirOperand::Immediate { value: MirImmediateValue::Boolean(_), .. }
                )
                && initialized.insert(destination.storage(), value.clone()).is_none()
            {
                continue;
            }

            kind.for_each_place_effect(&mut note);
        }

        block.terminator().kind().for_each_place_effect(&mut note);

        block
            .terminator()
            .kind()
            .for_each_successor_edge(|successor| successor.for_each_place_effect(&mut note));
    }

    initialized.retain(|storage, _| {
        !changed.contains(storage)
            && unit
                .storage(*storage)
                .is_some_and(|data| matches!(data.kind(), MirStorageKind::Local | MirStorageKind::Temporary))
    });

    initialized
}

pub(super) fn unresolved(state: Scalar) -> Scalar {
    if matches!(state, Scalar::Unknown) {
        Scalar::Unknown
    } else {
        Scalar::Overdefined
    }
}

pub(super) fn slot(raw: u32) -> usize {
    usize::try_from(raw).expect("validated MIR identity must fit the host index")
}
