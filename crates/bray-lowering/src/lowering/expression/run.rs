use bray_bound_tree::{BoundExpressionId, SelectedArgument, SelectedCall};
use bray_compiler_known::ImplementationHook;
use bray_ir::{MirAsyncOperation, MirBlockId, MirOperationKind, MirSourceAnchor, MirSuspensionKind};
use bray_runtime_interface::RuntimeAbiRole;

use super::super::LoweringError;
use super::super::block::LoweredExpression;
use super::super::lowerer::Lowerer;

macro_rules! define_runtime_call_roles {
    ($( $role:ident {
        $documentation:literal, $name:literal,
        native: ($($symbol:ident = $native:literal, [$($native_parameter:ident),*] -> $native_result:ident)?),
        $(service: $service:ident,)?
        call_hook: ($($hook:ident)?),
        compiler: $abi:ident [$($parameter:ident),*] -> $result:ident,
        owner: $owner:ident, availability: $availability:ident,
        bootstrap: ($($bootstrap:literal)?), host_control: $host_control:literal,
        capabilities: [$($capability:ident),*],
        effects: [$($effect:ident),*]
    })+) => {
        #[deny(unreachable_patterns)]
        pub(super) const fn runtime_call_role(hook: Option<ImplementationHook>) -> Option<RuntimeAbiRole> {
            match hook {
                $($(Some(ImplementationHook::$hook) => Some(RuntimeAbiRole::$role),)?)+
                _ => None,
            }
        }
    };
}
bray_runtime_interface::runtime_role_catalog!(define_runtime_call_roles);

impl Lowerer<'_> {
    pub(super) fn lower_run_call(
        &mut self,
        expression: BoundExpressionId,
        current: MirBlockId,
        source: MirSourceAnchor,
        selection: &SelectedCall,
    ) -> Result<Option<LoweredExpression>, LoweringError> {
        match selection.implementation_hook() {
            Some(
                hook @ (ImplementationHook::CurrentRunCancellationObservation
                | ImplementationHook::CurrentRunCancellationDelivery),
            ) => {
                let role = if hook == ImplementationHook::CurrentRunCancellationDelivery {
                    RuntimeAbiRole::CurrentRunCancellationDelivery
                } else {
                    RuntimeAbiRole::CurrentRunCancellationObservation
                };

                let value = self.push_value_operation(
                    expression,
                    current,
                    Self::retained_source(&source),
                    MirOperationKind::Async(MirAsyncOperation::ObserveCurrentRunCancellation {
                        runtime: self.runtime_reference(role),
                    }),
                )?;

                Ok(Some(LoweredExpression::continuing(current, Some(value), source)))
            }
            Some(ImplementationHook::CurrentRunCancellationPropagation) => {
                self.finish_cancellation(current, &source, None)?;

                Ok(Some(LoweredExpression::terminated(source)))
            }
            Some(hook @ (ImplementationHook::TaskYield | ImplementationHook::TaskEventWait)) => {
                let mut current = current;

                let payload = if hook == ImplementationHook::TaskEventWait {
                    let [argument @ SelectedArgument::Explicit { .. }] = selection.arguments() else {
                        panic!("event wait retains its selected explicit event input");
                    };

                    let lowered = self.lower_selected_argument_input(expression, argument, current, &source)?;

                    let Some(continuation) = lowered.block else {
                        return Ok(Some(lowered));
                    };

                    current = continuation;

                    let event = lowered.value.expect("event wait retains its staged event value");

                    Some(event)
                } else {
                    None
                };

                current =
                    self.lower_primitive_requirements(expression, current, &source, selection, payload.as_slice())?;

                let kind = if hook == ImplementationHook::TaskYield {
                    MirSuspensionKind::Yield
                } else {
                    MirSuspensionKind::TaskEvent
                };

                let resume = self.suspend_current_frame(kind, payload, current, &source)?;
                let ty = self.expression_type(expression);
                let value = self.unit_operand(ty);

                Ok(Some(LoweredExpression::continuing(resume, Some(value), source)))
            }
            _ => Ok(None),
        }
    }
}
