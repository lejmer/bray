use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use bray_ir::MirOperationId;
use bray_symbols::{CallFacts, SemanticValueStore, SemanticValueStoreError};

use super::find::Fact;
use crate::body::callees::{ConstantCallee, KnownCallees, visit_calls};
use crate::execution_guarantees::decode_body_facts;
use crate::{ExecutionCondition, ExecutionConditionKind};

/// What the bodies of `const` functions and the values of constants say about the conditions that name them.
///
/// A condition that names a call means the result of that call, so what the callee's body establishes holds for it
/// wherever the condition is read.
pub(in crate::body) struct CalleeBodies<'body> {
    constants: &'body SemanticValueStore,
    callees: &'body KnownCallees,
    /// What each call says, without the calls that its facts speak of.
    calls: RefCell<HashMap<ExecutionCondition, Rc<[Fact]>>>,
    /// What all calls say that each condition leads to.
    conditions: RefCell<HashMap<ExecutionCondition, Rc<[Fact]>>>,
    /// The numbers of the calls that an operation makes with an effect on its arguments.
    operations: RefCell<HashMap<MirOperationId, u32>>,
    /// How many calls have a number. It tells apart what happens inside them.
    numbered: Cell<u32>,
}

impl<'body> CalleeBodies<'body> {
    pub(in crate::body) fn new(constants: &'body SemanticValueStore, callees: &'body KnownCallees) -> Self {
        Self {
            constants,
            callees,
            calls: RefCell::default(),
            conditions: RefCell::default(),
            operations: RefCell::default(),
            numbered: Cell::new(0),
        }
    }

    /// Returns a number that no other call has.
    fn number(&self) -> u32 {
        self.numbered.replace(self.numbered.get() + 1)
    }

    /// Returns what holds because a condition names calls to `const` functions, also where their own facts name more.
    pub(super) fn named_by(&self, condition: &ExecutionCondition) -> Rc<[Fact]> {
        if self.callees.is_empty() {
            return Rc::new([]);
        }

        if let Some(found) = self.conditions.borrow().get(condition) {
            return Rc::clone(found);
        }

        let mut found = Vec::new();
        let mut seen = HashSet::new();
        let mut pending = Vec::new();

        let mut add_calls = |condition: &ExecutionCondition, caller: Option<&ConstantCallee>, pending: &mut Vec<_>| {
            visit_calls(self.constants, condition, &mut |call, callee| {
                let recursive = caller.is_some_and(|caller| self.callees.is_recursive(caller, &callee));

                if !recursive && seen.insert(call.clone()) {
                    pending.push((call.clone(), callee));
                }
            });
        };

        add_calls(condition, None, &mut pending);

        while let Some((call, callee)) = pending.pop() {
            let Some(facts) = self.callees.facts(&callee) else {
                continue;
            };

            for fact in &*self.of_call(&call, facts) {
                add_calls(&fact.0, Some(&callee), &mut pending);
                found.push(fact.clone());
            }
        }

        let found = Rc::<[Fact]>::from(found);

        self.conditions.borrow_mut().insert(condition.clone(), Rc::clone(&found));

        found
    }

    /// Returns what the callee says about a call that a condition names.
    fn of_call(&self, call: &ExecutionCondition, facts: &CallFacts) -> Rc<[Fact]> {
        if let Some(found) = self.calls.borrow().get(call) {
            return Rc::clone(found);
        }

        let arguments = match call.kind() {
            ExecutionConditionKind::Call(_, _, _, arguments, _) => &arguments[..],
            ExecutionConditionKind::Input(_) => &[],
            _ => panic!("{call:?} is neither a call to a `const` function nor a constant"),
        };

        // A condition can't name what the arguments lead to after a call that changes it.
        let mut after = if facts.changes_inputs() {
            vec![ExecutionCondition::unknown(); arguments.len()]
        } else {
            arguments.to_vec()
        };

        after.push(call.clone());

        let found = self
            .facts(facts, arguments, &after, self.number())
            .expect("checked conditions belong to this semantic store");

        let found = Rc::<[Fact]>::from(found);

        self.calls.borrow_mut().insert(call.clone(), Rc::clone(&found));

        found
    }

    /// Returns what the callee says about a completed call beyond what a condition gets by naming it. `before` has what
    /// its arguments held when it started, and `after` what they hold now, with the result at the end.
    pub(super) fn of_operation(
        &self,
        operation: MirOperationId,
        callee: &ConstantCallee,
        named: bool,
        before: &[ExecutionCondition],
        after: &[ExecutionCondition],
    ) -> Result<Vec<Fact>, SemanticValueStoreError> {
        let facts = self.callees.facts(callee).filter(|facts| !named || facts.changes_inputs());

        facts.map_or(Ok(Vec::new()), |facts| self.of_evaluation(operation, facts, before, after))
    }

    /// Whether the value is known that an operation evaluates for an omitted argument.
    pub(super) fn knows_default(&self, operation: MirOperationId) -> bool {
        self.callees.default_value(operation).is_some()
    }

    /// Returns what is known about the value that an operation evaluates for an omitted argument, from the arguments
    /// before it and the value itself at the end.
    pub(super) fn of_default(
        &self,
        operation: MirOperationId,
        before: &[ExecutionCondition],
        after: &[ExecutionCondition],
    ) -> Result<Vec<Fact>, SemanticValueStoreError> {
        let facts = self.callees.default_value(operation);

        facts.map_or(Ok(Vec::new()), |facts| self.of_evaluation(operation, facts, before, after))
    }

    fn of_evaluation(
        &self,
        operation: MirOperationId,
        facts: &CallFacts,
        before: &[ExecutionCondition],
        after: &[ExecutionCondition],
    ) -> Result<Vec<Fact>, SemanticValueStoreError> {
        // Each pass over the body gives the values inside the call the same names.
        let number = *self.operations.borrow_mut().entry(operation).or_insert_with(|| self.number());

        self.facts(facts, before, after, number)
    }

    fn facts(
        &self,
        facts: &CallFacts,
        before: &[ExecutionCondition],
        after: &[ExecutionCondition],
        call: u32,
    ) -> Result<Vec<Fact>, SemanticValueStoreError> {
        decode_body_facts(self.constants, facts.conditions(), after, before, call)
            .map(|condition| Ok((condition?.ordinary_part(true), true)))
            .filter(|fact| {
                fact.as_ref().map_or(true, |(condition, _)| {
                    *condition.kind() != ExecutionConditionKind::Boolean(true)
                })
            })
            .collect()
    }
}
