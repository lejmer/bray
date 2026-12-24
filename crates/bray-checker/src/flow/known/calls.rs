use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use bray_ir::{MirOperation, MirOperationId, MirStorageId};
use bray_symbols::{CallFacts, CallImplementation, SemanticValueStore, SemanticValueStoreError};

use super::find::Fact;
use super::operations::ContractCall;
use crate::execution_guarantees::{OwnerInputs, ValueTypes, decode_body_facts};
use crate::flow::callees::{CalledBody, ConstantCallee, KnownCallees, ViewedTypes, visit_calls};
use crate::{ExecutionCondition, ExecutionConditionKind};

/// What the bodies of `const` functions and the values of constants say about the conditions that name them.
///
/// A condition that names a call means the result of that call, so what the callee's body establishes holds for it
/// wherever the condition is read.
pub(in crate::flow) struct CalleeBodies<'body> {
    constants: &'body SemanticValueStore,
    callees: &'body KnownCallees,
    types: Arc<ValueTypes>,
    /// What each call says, without the calls that its facts speak of.
    calls: RefCell<HashMap<ExecutionCondition, Rc<[Fact]>>>,
    /// What all calls say that each condition leads to.
    conditions: RefCell<HashMap<ExecutionCondition, Rc<[Fact]>>>,
    /// The numbers of the calls that an operation makes with an effect on its arguments.
    operations: RefCell<HashMap<MirOperationId, u32>>,
    /// How many calls have a number. It tells apart what happens inside them.
    numbered: Cell<u32>,
}

/// Returns what holds because conditions name traits' predicates and functions on types and constants that depend on
/// types. `find` says what is known about one.
pub fn named_facts<E: From<SemanticValueStoreError>>(
    constants: &SemanticValueStore,
    conditions: &[ExecutionCondition],
    find: impl FnMut(&ConstantCallee) -> Result<Option<CalledBody>, E>,
) -> Result<Vec<ExecutionCondition>, E> {
    let mut called = BTreeSet::new();

    for condition in conditions {
        visit_calls(constants, condition, &mut |_, callee| {
            if matches!(
                callee,
                ConstantCallee::Predicate(_)
                    | ConstantCallee::Constant(_)
                    | ConstantCallee::Function(_, Some(CallImplementation::Required(_)))
            ) {
                called.insert(callee);
            }
        });
    }

    if called.is_empty() {
        return Ok(Vec::new());
    }

    let callees = KnownCallees::collect(
        constants,
        called,
        BTreeMap::new(),
        BTreeMap::new(),
        ViewedTypes::default(),
        None,
        find,
    )?;

    let bodies = CalleeBodies::new(constants, &callees, Arc::default());

    Ok(conditions
        .iter()
        .flat_map(|condition| bodies.named_by(condition).to_vec())
        .map(|(fact, _)| fact)
        .collect())
}

impl<'body> CalleeBodies<'body> {
    pub(in crate::flow) fn new(
        constants: &'body SemanticValueStore,
        callees: &'body KnownCallees,
        types: Arc<ValueTypes>,
    ) -> Self {
        Self {
            constants,
            callees,
            types,
            calls: RefCell::default(),
            conditions: RefCell::default(),
            operations: RefCell::default(),
            numbered: Cell::new(
                u32::try_from(callees.statics().len()).expect("a body uses fewer than u32::MAX statics"),
            ),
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

                // A call with a position in its arguments is no single call.
                if !recursive && call.names_own_positions() && seen.insert(call.clone()) {
                    pending.push((call.clone(), callee));
                }
            });
        };

        add_calls(condition, None, &mut pending);

        while let Some((call, callee)) = pending.pop() {
            let viewed = self
                .callees
                .viewed_call(self.constants, &call, |value| self.types.type_of(value));

            if let Some(selected) = viewed {
                let is_same = ExecutionCondition::value_alias(call.clone(), selected);

                add_calls(&is_same, None, &mut pending);
                found.push((is_same, true));
            }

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
            ExecutionConditionKind::Call(_, _, _, arguments, _) | ExecutionConditionKind::Predicate(_, arguments) => {
                &arguments[..]
            }
            ExecutionConditionKind::Input(_) => &[],
            _ => panic!("{call:?} is neither a call to a `const` function nor a trait's predicate nor a constant"),
        };

        // A condition can't name what the arguments lead to after a call that changes it.
        let completed = |arguments: &[ExecutionCondition], call: ExecutionCondition| {
            let mut after = if facts.changes_inputs() {
                vec![ExecutionCondition::unknown(); arguments.len()]
            } else {
                arguments.to_vec()
            };

            after.push(call);

            after
        };

        // Trusted conditions name calls whose arguments say whose values they are.
        let found = if call.names_owner() {
            let contents = arguments.iter().map(ExecutionCondition::without_owners).collect::<Vec<_>>();

            // Of any other argument, the condition says only what it contains.
            let before = arguments
                .iter()
                .map(|argument| {
                    if argument.names_owner() {
                        argument.clone()
                    } else {
                        ExecutionCondition::unknown()
                    }
                })
                .collect::<Vec<_>>();

            let owners = completed(&before, call.clone());

            let owners = OwnerInputs {
                current: &owners,
                entry: Some(&before),
                trusted: None,
            };

            let after = completed(&contents, call.without_owners());

            self.facts(facts, &contents, &after, Some(owners), self.number())
        } else {
            self.facts(facts, arguments, &completed(arguments, call.clone()), None, self.number())
        };

        let found = found.expect("checked conditions belong to this semantic store");

        let found = Rc::<[Fact]>::from(found);

        self.calls.borrow_mut().insert(call.clone(), Rc::clone(&found));

        found
    }

    /// Returns what the body behind a completed operation says about it. `before` has what its arguments held when it
    /// started, and `after` what they hold now, with the result at the end. With `owners`, the facts also say which of
    /// those values have one owner.
    pub(super) fn of_operation(
        &self,
        operation: MirOperationId,
        facts: &CallFacts,
        before: &[ExecutionCondition],
        after: &[ExecutionCondition],
        owners: Option<OwnerInputs<'_>>,
    ) -> Result<Vec<Fact>, SemanticValueStoreError> {
        // Each pass over the body gives the values inside the call the same names.
        let number = *self.operations.borrow_mut().entry(operation).or_insert_with(|| self.number());

        self.facts(facts, before, after, owners, number)
    }

    /// Returns what is known about the value that an operation evaluates for an omitted argument or field.
    pub(super) fn default_value(&self, id: MirOperationId) -> Option<&'body CallFacts> {
        self.callees.default_value(id)
    }

    /// Returns what is known about the statics that the body uses.
    pub(super) const fn statics(&self) -> &'body BTreeMap<MirStorageId, CallFacts> {
        self.callees.statics()
    }

    /// Returns what the initializers say about the statics, given what each one holds when the body starts.
    pub(super) fn of_statics(
        &self,
        held: impl Fn(MirStorageId) -> ExecutionCondition,
    ) -> Result<Vec<Fact>, SemanticValueStoreError> {
        let mut found = Vec::new();

        // The first numbers belong to the statics.
        for (number, (storage, facts)) in (0..).zip(self.callees.statics()) {
            found.extend(self.facts(facts, &[], &[held(*storage)], None, number)?);
        }

        Ok(found)
    }

    /// Returns what is known about the body of a `const` function that an operation calls, or about the value that it
    /// evaluates for an omitted argument, from the arguments before that one.
    pub(super) fn body_of(&self, id: MirOperationId, operation: &MirOperation) -> Option<&'body CallFacts> {
        let Some(call) = ContractCall::of(operation) else {
            return self.default_value(id);
        };

        let constant = call.constant()?;

        self.callees
            .facts(&ConstantCallee::Function(constant.callable(), constant.implementation()))
    }

    fn facts(
        &self,
        facts: &CallFacts,
        before: &[ExecutionCondition],
        after: &[ExecutionCondition],
        owners: Option<OwnerInputs<'_>>,
        call: u32,
    ) -> Result<Vec<Fact>, SemanticValueStoreError> {
        decode_body_facts(self.constants, facts.conditions(), after, before, owners, call)
            .map(|condition| Ok((condition?.ordinary_part(true), true)))
            .filter(|fact| {
                fact.as_ref().map_or(true, |(condition, _)| {
                    *condition.kind() != ExecutionConditionKind::Boolean(true)
                })
            })
            .collect()
    }
}
