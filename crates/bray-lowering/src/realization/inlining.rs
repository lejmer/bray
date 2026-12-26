use std::collections::BTreeMap;

use bray_bound_tree::BoundCallResult;
use bray_compiler_known::RepresentationRole;
use bray_ir::{
    MirBinaryOperator, MirCall, MirCallTarget, MirEdge, MirInlineParameters, MirOperand, MirOperationId,
    MirOperationKind, MirRuntimeReference, MirStorageKind, MirTerminatorKind, MirUnaryOperator, MirUnit, MirUnitKey,
    MirUnitKind, awaited_calls, inline_call, merge_awaited_call, prune_cleanup, reconstruct_reachable,
};
use bray_mir_construction::MirConstructionCapability;
use bray_runtime_interface::RuntimeAbiRole;
use bray_symbols::{CallableAbi, TypeData, TypeId};

use super::{InlineSitePolicy, InliningContext, simplify_concrete_mir};

/// The concrete types of an inlining candidate's body and how the body receives its arguments.
enum InlineBody {
    /// Arguments replace scalar parameter reads, and callable references stay unchanged.
    Scalar(BTreeMap<TypeId, TypeId>),
    /// Arguments are stored into parameter storage, and callable references need concrete replacements.
    Stored(BTreeMap<TypeId, TypeId>),
}

const MAX_INLINE_WORK: usize = 192;
const MAX_INLINE_DEPTH: usize = 4;

/// Inlines eligible direct calls into one concrete instance body within a bounded work budget.
///
/// The caller decides from its code generation options whether inlining applies at all and passes
/// the basic realization of the owner's body. Returns `None` when no call was expanded.
pub fn inline_concrete_mir<C: InliningContext>(
    context: &C,
    owner: &C::Instance,
    base: &MirUnit,
    policy: InlineSitePolicy,
) -> Result<Option<MirUnit>, C::Error> {
    if !matches!(base.key(), MirUnitKey::Bound(_) | MirUnitKey::ImportedExecutable(_)) {
        return Ok(None);
    }

    let expands = match base.kind() {
        MirUnitKind::Synchronous => context.signature(owner)?.panic_report_context,
        // A frame publishes its reports.
        MirUnitKind::ProtectedAsyncFrame(_) => true,
        MirUnitKind::ExecutableHost(_) => false,
    };

    if !expands {
        return Ok(None);
    }

    let inliner = Inliner { context, policy };
    let mut stack = vec![context.instance_key(owner)];
    let mut remaining = MAX_INLINE_WORK;

    // MIR bodies own Arc-backed tables. The cached base remains immutable while expansion replaces this handle.
    let (body, changed) = inliner.expand_calls(owner, base.clone(), &mut stack, 0, &mut remaining)?;

    Ok(changed.then_some(body))
}

/// Returns the calls whose callees can become part of a body. The awaited ones of a frame come first, because they save
/// the most.
fn call_sites(body: &MirUnit) -> Vec<(MirOperationId, &MirCall)> {
    let operations = body.blocks().iter().flat_map(|block| block.operations());

    let calls = operations.filter_map(|id| match body.operation(*id).expect("valid call site").kind() {
        MirOperationKind::Call(call) if matches!(call.result(), BoundCallResult::Immediate(_)) => {
            Some((*id, call.as_ref()))
        }
        _ => None,
    });

    awaited_calls(body).chain(calls).collect()
}

struct Inliner<'context, C> {
    context: &'context C,
    policy: InlineSitePolicy,
}

impl<C: InliningContext> Inliner<'_, C> {
    fn expand_calls(
        &self,
        owner: &C::Instance,
        mut body: MirUnit,
        stack: &mut Vec<C::InstanceKey>,
        depth: usize,
        remaining: &mut usize,
    ) -> Result<(MirUnit, bool), C::Error> {
        let mut changed = false;
        let mut caller_types = BTreeMap::new();

        if depth >= MAX_INLINE_DEPTH || *remaining == 0 {
            return Ok((body, false));
        }

        loop {
            if *remaining == 0 {
                break;
            }

            let mut replacement = None;

            for (operation_id, call) in call_sites(&body) {
                self.context.check_cancelled()?;

                if call.arguments().len().max(1) > *remaining {
                    continue;
                }

                if self.policy == InlineSitePolicy::ConstantArguments
                    && (call.arguments().is_empty()
                        || call.arguments().iter().any(|argument| {
                            !matches!(argument.value(), MirOperand::Constant { .. } | MirOperand::Immediate { .. })
                        }))
                {
                    continue;
                }

                let Some(callee) = self.inline_callee(owner, operation_id, call)? else {
                    continue;
                };

                let callee_key = self.context.instance_key(&callee);

                if stack.contains(&callee_key) {
                    continue;
                }

                let base = self.context.prepared_body(&callee)?;

                let cost = (base.operations().len().max(base.blocks().len()) + call.arguments().len()).max(1);

                if cost > *remaining {
                    continue;
                }

                let mut tentative = *remaining - cost;

                stack.push(callee_key);

                let expanded = self.expand_calls(&callee, base, stack, depth + 1, &mut tentative);

                stack.pop();

                let (expanded, nested_changed) = expanded?;

                let expanded = if nested_changed {
                    let simplified = simplify_concrete_mir(self.context, &callee, &expanded)?;

                    reconstruct_reachable(MirConstructionCapability::obtain(), &simplified)?.0
                } else {
                    expanded
                };

                for argument in call.arguments() {
                    let ty = body.operand_type(argument.value()).expect("checked call argument");

                    if let std::collections::btree_map::Entry::Vacant(entry) = caller_types.entry(ty) {
                        entry.insert(self.context.concrete_type(owner, ty)?);
                    }
                }

                let Some(spliced) = self.splice(&body, operation_id, &callee, &expanded, &caller_types)? else {
                    continue;
                };

                let inserted = spliced
                    .operations()
                    .len()
                    .saturating_sub(body.operations().len())
                    .max(spliced.blocks().len().saturating_sub(body.blocks().len()));

                let extra = inserted.saturating_sub(*remaining - tentative);

                if extra > tentative {
                    continue;
                }

                replacement = Some((spliced, tentative - extra));
                break;
            }

            let Some((spliced, next_remaining)) = replacement else {
                break;
            };

            body = spliced;
            *remaining = next_remaining;
            changed = true;
        }

        if changed {
            // A report of an inlined call that its body never leaves takes the caller's route for it along.
            body = prune_cleanup(MirConstructionCapability::obtain(), body, None)?;
        }

        Ok((body, changed))
    }

    /// Puts the body of a callee where one operation calls it. Returns `None` when the body does not fit there.
    fn splice(
        &self,
        body: &MirUnit,
        site: MirOperationId,
        callee: &C::Instance,
        expanded: &MirUnit,
        caller_types: &BTreeMap<TypeId, TypeId>,
    ) -> Result<Option<MirUnit>, C::Error> {
        let capability = MirConstructionCapability::obtain();

        if matches!(expanded.kind(), MirUnitKind::ProtectedAsyncFrame(_)) {
            let Some(types) = self.frame_body_types(callee, expanded)? else {
                return Ok(None);
            };

            let callables = self.context.concrete_callables(callee, expanded)?;
            let propagation = MirRuntimeReference::new(RuntimeAbiRole::PanicPropagation, body.target().runtime_abi());

            return Ok(merge_awaited_call(
                capability,
                body,
                site,
                expanded,
                &types,
                caller_types,
                &callables,
                propagation,
            )?);
        }

        let Some(inline_body) = self.inline_body_types(callee, expanded)? else {
            return Ok(None);
        };

        let (concrete_types, callables) = match inline_body {
            InlineBody::Scalar(types) => (types, None),
            InlineBody::Stored(types) => (types, Some(self.context.concrete_callables(callee, expanded)?)),
        };

        let passing = match &callables {
            None => MirInlineParameters::Scalar,
            Some(callables) => MirInlineParameters::Stored { callables },
        };

        Ok(inline_call(
            capability,
            body,
            site,
            expanded,
            &concrete_types,
            caller_types,
            passing,
        )?)
    }

    fn inline_callee(
        &self,
        owner: &C::Instance,
        operation_id: MirOperationId,
        call: &MirCall,
    ) -> Result<Option<C::Instance>, C::Error> {
        if !matches!(call.target(), MirCallTarget::Direct(reference) if reference.abi() == CallableAbi::Bray)
            || call.is_cleanup()
            || call.conversion().is_some()
        {
            return Ok(None);
        }

        let Some(callee) = self.context.direct_callee(owner, operation_id, call)? else {
            return Ok(None);
        };

        if !matches!(
            self.context.instance_template(&callee),
            MirUnitKey::Bound(_) | MirUnitKey::ImportedExecutable(_)
        ) {
            return Ok(None);
        }

        let signature = self.context.signature(&callee)?;

        if signature.abi != CallableAbi::Bray || signature.variadic || signature.parameters != call.arguments().len() {
            return Ok(None);
        }

        Ok(Some(callee))
    }

    /// Returns the types of a frame body that means the same in every frame.
    fn frame_body_types(
        &self,
        instance: &C::Instance,
        body: &MirUnit,
    ) -> Result<Option<BTreeMap<TypeId, TypeId>>, C::Error> {
        if self.context.has_substitution_bindings(instance) {
            return Ok(None);
        }

        let mut types = BTreeMap::new();

        for ty in body.referenced_types() {
            if self.context.concrete_type(instance, ty)? != ty {
                return Ok(None);
            }

            types.insert(ty, ty);
        }

        let belongs_to_instance = body.operations().iter().any(|operation| match operation.kind() {
            MirOperationKind::Call(call) => call.trait_dispatch().is_some(),
            MirOperationKind::Host(_)
            | MirOperationKind::AnonymousCallable(_)
            | MirOperationKind::DeclaredCallable(_) => true,
            _ => false,
        });

        Ok((!belongs_to_instance).then_some(types))
    }

    fn inline_body_types(&self, instance: &C::Instance, body: &MirUnit) -> Result<Option<InlineBody>, C::Error> {
        // Scalar templates need only substitute operand types. Rich bodies also
        // retain the selected trait Self and their closed callable references.
        let values = self.context.semantic_values();

        let borrows_input = body.storages_with_ids().any(|(_, storage)| {
            matches!(storage.kind(), MirStorageKind::Parameter(_))
                && matches!(values.type_data(storage.ty()), TypeData::Borrow { .. })
        });

        let has_bindings = self.context.has_substitution_bindings(instance);

        // A single block that only stores and constructs values cannot fail, so
        // expanding it never duplicates failure routes.
        let trivial = body.blocks().len() == 1
            && body.operations().iter().all(|operation| {
                matches!(
                    operation.kind(),
                    MirOperationKind::Store { .. } | MirOperationKind::Construct(_) | MirOperationKind::Aggregate(_)
                )
            });

        // Replacing a parameter by its argument exposes more constants than storing the argument first.
        if let Some(types) = self.scalar_body_is_eligible(instance, body)? {
            return Ok(Some(InlineBody::Scalar(types)));
        }

        if !(borrows_input || trivial) || has_bindings {
            return Ok(None);
        }

        let mut types = BTreeMap::new();

        for ty in body.referenced_types() {
            let concrete = self.context.concrete_type(instance, ty)?;

            types.insert(ty, concrete);
        }

        if types.iter().any(|(source, target)| source != target) && !body.referenced_constant_terms().is_empty() {
            return Ok(None);
        }

        if body.operations().iter().any(|operation| match operation.kind() {
            MirOperationKind::Call(call) => call.trait_dispatch().is_some(),
            MirOperationKind::Memory(memory) => {
                matches!(
                    memory.kind(),
                    bray_bound_tree::CheckedMemoryOperationKind::InlineAssembly { .. }
                )
            }
            MirOperationKind::Async(_)
            | MirOperationKind::Host(_)
            | MirOperationKind::AnonymousCallable(_)
            | MirOperationKind::DeclaredCallable(_)
            | MirOperationKind::AdmitOutgoing { .. }
            | MirOperationKind::DischargeOutgoing { .. } => true,
            _ => false,
        }) {
            return Ok(None);
        }

        Ok(Some(InlineBody::Stored(types)))
    }

    fn scalar_body_is_eligible(
        &self,
        instance: &C::Instance,
        body: &MirUnit,
    ) -> Result<Option<BTreeMap<TypeId, TypeId>>, C::Error> {
        let mut types = BTreeMap::new();

        for (_, storage) in body.storages_with_ids() {
            let Some(concrete) = self.concrete_scalar_type(storage.ty(), instance)? else {
                return Ok(None);
            };

            if !matches!(
                storage.kind(),
                MirStorageKind::Parameter(_)
                    | MirStorageKind::Local
                    | MirStorageKind::Temporary
                    | MirStorageKind::Return
            ) {
                return Ok(None);
            }

            types.insert(storage.ty(), concrete);
        }

        for value in body.values() {
            let Some(concrete) = self.concrete_scalar_type(value.ty(), instance)? else {
                return Ok(None);
            };

            types.insert(value.ty(), concrete);
        }

        for operation in body.operations() {
            let allowed = match operation.kind() {
                MirOperationKind::Store { destination, value, .. } => {
                    destination.projections().is_empty()
                        && !matches!(
                            body.storage(destination.storage()).expect("valid storage").kind(),
                            MirStorageKind::Parameter(_)
                        )
                        && self.scalar_operand(body, value, instance, &mut types)?
                }
                MirOperationKind::Unary {
                    operator: MirUnaryOperator::Not | MirUnaryOperator::BitwiseNot,
                    operand,
                }
                | MirOperationKind::NumericConversion { operand, .. } => {
                    self.scalar_operand(body, operand, instance, &mut types)?
                }
                MirOperationKind::Binary { operator, left, right } => {
                    matches!(
                        operator,
                        MirBinaryOperator::Equal
                            | MirBinaryOperator::NotEqual
                            | MirBinaryOperator::LessThan
                            | MirBinaryOperator::LessThanOrEqual
                            | MirBinaryOperator::GreaterThan
                            | MirBinaryOperator::GreaterThanOrEqual
                            | MirBinaryOperator::BitwiseAnd
                            | MirBinaryOperator::BitwiseOr
                            | MirBinaryOperator::BitwiseXor
                    ) && self.scalar_operand(body, left, instance, &mut types)?
                        && self.scalar_operand(body, right, instance, &mut types)?
                }
                _ => false,
            };

            if !allowed {
                return Ok(None);
            }
        }

        for block in body.blocks() {
            let allowed = match block.terminator().kind() {
                MirTerminatorKind::Goto(edge) => self.scalar_edge(body, edge, instance, &mut types)?,
                MirTerminatorKind::Return { value } => match value {
                    Some(value) => self.scalar_operand(body, value, instance, &mut types)?,
                    None => true,
                },
                MirTerminatorKind::Branch { condition, then_edge, else_edge } => {
                    self.scalar_operand(body, condition, instance, &mut types)?
                        && self.scalar_edge(body, then_edge, instance, &mut types)?
                        && self.scalar_edge(body, else_edge, instance, &mut types)?
                }
                MirTerminatorKind::Switch { discriminant, cases, otherwise } => {
                    let mut allowed = self.scalar_operand(body, discriminant, instance, &mut types)?
                        && self.scalar_edge(body, otherwise, instance, &mut types)?;

                    for case in cases.iter() {
                        allowed &= self.scalar_edge(body, case.edge(), instance, &mut types)?;
                    }

                    allowed
                }
                _ => false,
            };

            if !allowed {
                return Ok(None);
            }
        }

        Ok(Some(types))
    }

    fn concrete_scalar_type(&self, ty: TypeId, instance: &C::Instance) -> Result<Option<TypeId>, C::Error> {
        let concrete = self.context.substituted_type(instance, ty)?;

        Ok(self.scalar_type(concrete).then_some(concrete))
    }

    fn scalar_edge(
        &self,
        body: &MirUnit,
        edge: &MirEdge,
        instance: &C::Instance,
        types: &mut BTreeMap<TypeId, TypeId>,
    ) -> Result<bool, C::Error> {
        for argument in edge.arguments() {
            if !self.scalar_operand(body, argument, instance, types)? {
                return Ok(false);
            }
        }

        Ok(true)
    }

    fn scalar_operand(
        &self,
        body: &MirUnit,
        operand: &MirOperand,
        instance: &C::Instance,
        types: &mut BTreeMap<TypeId, TypeId>,
    ) -> Result<bool, C::Error> {
        let Some(ty) = body.operand_type(operand) else {
            return Ok(false);
        };

        let Some(concrete) = self.concrete_scalar_type(ty, instance)? else {
            return Ok(false);
        };

        types.insert(ty, concrete);

        Ok(match operand {
            MirOperand::Value(_) | MirOperand::Constant { .. } | MirOperand::Immediate { .. } => true,
            MirOperand::Copy(place) | MirOperand::Move(place) => place.projections().is_empty(),
            MirOperand::ConstantTerm { .. } => false,
        })
    }

    /// Scalar parameters cover boolean, character, integer, and real target scalars.
    fn scalar_type(&self, ty: TypeId) -> bool {
        let TypeData::Named { definition, .. } = self.context.semantic_values().type_data(ty) else {
            return false;
        };

        matches!(
            self.context.representation_role(*definition),
            Some(
                RepresentationRole::ScalarBool
                    | RepresentationRole::ScalarChar
                    | RepresentationRole::ScalarI8
                    | RepresentationRole::ScalarI16
                    | RepresentationRole::ScalarI32
                    | RepresentationRole::ScalarI64
                    | RepresentationRole::ScalarI128
                    | RepresentationRole::ScalarU8
                    | RepresentationRole::ScalarU16
                    | RepresentationRole::ScalarU32
                    | RepresentationRole::ScalarU64
                    | RepresentationRole::ScalarU128
                    | RepresentationRole::ScalarIsize
                    | RepresentationRole::ScalarUsize
                    | RepresentationRole::ScalarR16
                    | RepresentationRole::ScalarR32
                    | RepresentationRole::ScalarR64
                    | RepresentationRole::ScalarR128
            )
        )
    }
}
