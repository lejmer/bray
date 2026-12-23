use bray_compiler_known::ImplementationHook;
use bray_ir::{
    MirBlockId, MirCall, MirCallTarget, MirEdge, MirOperand, MirOperationId, MirOperationKind, MirTerminatorKind,
    MirUnit, MirUnitBuilder,
};
use bray_mir_construction::MirConstructionCapability;
use bray_symbols::{AvailableCompilerKnownSymbols, SemanticValueStore};

use super::iteration::IterationLowerer;
use crate::lowering::LoweringError;

/// Replaces the calls of a checked body that make, advance or count a cursor over an array or a slice with what they do.
///
/// Such a call does so little that the call itself would cost more. The body check knows the operations by what they
/// declare, so a body calls them until it is checked, and nothing has to prove how they reach the elements.
///
/// # Errors
///
/// Returns an error when a type can't be interned or the body does not fit its identity spaces.
pub fn expand_sequence_calls(
    unit: MirUnit,
    values: &SemanticValueStore,
    symbols: &AvailableCompilerKnownSymbols,
) -> Result<MirUnit, LoweringError> {
    let calls = sequence_calls(&unit, symbols);

    if calls.is_empty() {
        return Ok(unit);
    }

    let mut builder = MirUnitBuilder::for_expansion(MirConstructionCapability::obtain(), &unit);

    // The expansion adds no frame state, so an async body keeps its layout.
    if let Some(descriptor) = unit.frame_descriptor() {
        builder.set_frame_descriptor(descriptor.clone());
    }

    // What follows a call moves to another block, so the last call of a block goes first.
    for (block, operation, hook) in calls.into_iter().rev() {
        let (operation, next) = builder.replace_operation(block, operation)?;

        let MirOperationKind::Call(call) = operation.kind() else {
            panic!("only a call runs a declared operation");
        };

        let mut lowering = IterationLowerer {
            values,
            symbols,
            builder: &mut builder,
            source: operation.source().clone(),
        };

        let (end, result) = lowering.sequence_call(block, call, hook)?;

        builder.set_terminator(
            end,
            operation.source().clone(),
            MirTerminatorKind::Goto(MirEdge::new(next, [result])),
        );
    }

    let expanded = builder.finish(unit.entry());

    if let Err(error) = expanded.validate() {
        panic!(
            "expanding the cursor operations of {:?} must produce a valid unit: {error}",
            unit.key()
        );
    }

    Ok(expanded)
}

/// Returns the calls that make, advance or count a cursor over an array or a slice, in the order of their blocks.
fn sequence_calls(
    unit: &MirUnit,
    symbols: &AvailableCompilerKnownSymbols,
) -> Vec<(MirBlockId, MirOperationId, ImplementationHook)> {
    let mut calls = Vec::new();

    for (block, data) in unit.blocks_with_ids() {
        for id in data.operations() {
            let operation = unit.operation(*id).expect("a block lists operations of its body");

            if let MirOperationKind::Call(call) = operation.kind()
                && let MirCallTarget::Direct(callee) = call.target()
                && let Some(hook) = symbols.symbol_implementation(callee.instance().definition().symbol())
                && hook.is_sequence_cursor_operation()
            {
                assert!(
                    call.has_non_unwinding_invocation(),
                    "an operation of a cursor over an array or a slice always completes: {hook:?}"
                );

                calls.push((block, *id, hook));
            }
        }
    }

    calls
}

impl IterationLowerer<'_> {
    /// Lowers what a call of a cursor operation of arrays and slices does. Returns where it ends and its result.
    fn sequence_call(
        &mut self,
        block: MirBlockId,
        call: &MirCall,
        hook: ImplementationHook,
    ) -> Result<(MirBlockId, MirOperand), LoweringError> {
        let [argument] = call.arguments() else {
            panic!("a cursor operation has its receiver as its only input");
        };

        let input = match argument.value() {
            MirOperand::Copy(place) | MirOperand::Move(place) => place.clone(),
            value => {
                let ty = self.builder.operand_type(value);

                self.materialize_synthetic_place(block, self.source.clone(), value.clone(), ty)?
            }
        };

        self.cursor_operation(block, input, hook, call.result().ty())
    }
}
