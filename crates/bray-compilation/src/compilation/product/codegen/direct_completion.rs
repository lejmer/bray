use std::collections::{BTreeMap, BTreeSet};

use bray_codegen::{
    CodegenCallSite, CodegenInstanceKey, CodegenOptions, CodegenTarget, OptimizationLevel,
    demanded_callable_instance_for_call,
};
use bray_ir::{MirCall, MirOperationId, MirUnit, MirUnitKey, MirUnitKind};

use super::super::super::{CodegenPreparationError, Compilation};
use super::super::specialization::{ConcreteCodegenCallee, ConcreteCodegenInstance};
use crate::fact::CancellationToken;

/// Whether the async functions that a search has reached can never suspend. `None` stands for a function whose own awaits
/// the search still follows.
type NeverSuspending = BTreeMap<CodegenInstanceKey, Option<bool>>;

impl Compilation {
    /// Replaces the awaits of functions that never suspend with ordinary calls. Returns `None` when `mir` has none.
    pub(super) fn with_direct_completions(
        &self,
        owner: &ConcreteCodegenInstance,
        mir: &MirUnit,
        options: CodegenOptions,
        target: &CodegenTarget,
        cancellation: &CancellationToken,
    ) -> Result<Option<MirUnit>, CodegenPreparationError> {
        let mut found = NeverSuspending::new();
        let mut creations = BTreeSet::new();

        for (creation, call) in bray_ir::awaited_calls(mir) {
            let callee = self.awaited_callee(owner, creation, call, target, cancellation)?;

            if let Some(callee) = callee
                && self.never_suspends(&callee, options, target, &mut found, cancellation)?
            {
                creations.insert(creation);
            }
        }

        if creations.is_empty() {
            return Ok(None);
        }

        Ok(Some(bray_lowering::complete_awaited_calls(mir, &creations)?))
    }

    /// Returns the body of an async function that never suspends as the body of an ordinary function.
    pub(super) fn directly_completing_mir(
        &self,
        realization: &ConcreteCodegenInstance,
        options: CodegenOptions,
        target: &CodegenTarget,
        cancellation: &CancellationToken,
    ) -> Result<MirUnit, CodegenPreparationError> {
        // The instance only shares its key with other users.
        let suspendable = realization.clone().with_direct_completion(false);
        let frame = self.optimized_mir_for_plan(&suspendable, None, options, target, cancellation)?;
        let completed = self.with_direct_completions(&suspendable, &frame, options, target, cancellation)?;

        Ok(bray_lowering::directly_completing_body(completed.as_ref().unwrap_or(&frame))?)
    }

    /// Whether an async function can never suspend. A function that can await itself counts as one that suspends, because
    /// only a suspension keeps its depth off the stack of the thread.
    fn never_suspends(
        &self,
        instance: &ConcreteCodegenInstance,
        options: CodegenOptions,
        target: &CodegenTarget,
        found: &mut NeverSuspending,
        cancellation: &CancellationToken,
    ) -> Result<bool, CodegenPreparationError> {
        if !matches!(
            instance.key().template(),
            MirUnitKey::Bound(_) | MirUnitKey::ImportedExecutable(_)
        ) {
            return Ok(false);
        }

        if let Some(known) = found.get(instance.key()) {
            return Ok(known.unwrap_or(false));
        }

        found.insert(instance.key().clone(), None);

        let basic = options.with_optimization(OptimizationLevel::Basic);
        let mir = self.optimized_mir_for_plan(instance, None, basic, target, cancellation)?;

        let mut never =
            matches!(mir.kind(), MirUnitKind::ProtectedAsyncFrame(_)) && bray_ir::suspends_only_in_awaited_calls(&mir);

        if never {
            for (creation, call) in bray_ir::awaited_calls(&mir) {
                let callee = self.awaited_callee(instance, creation, call, target, cancellation)?;

                never = match callee {
                    Some(callee) => self.never_suspends(&callee, options, target, found, cancellation)?,
                    None => false,
                };

                if !never {
                    break;
                }
            }
        }

        found.insert(instance.key().clone(), Some(never));

        Ok(never)
    }

    fn awaited_callee(
        &self,
        owner: &ConcreteCodegenInstance,
        creation: MirOperationId,
        call: &MirCall,
        target: &CodegenTarget,
        cancellation: &CancellationToken,
    ) -> Result<Option<ConcreteCodegenInstance>, CodegenPreparationError> {
        let demand = demanded_callable_instance_for_call(CodegenCallSite::Operation(creation), call)
            .expect("an awaited call selects its function");

        Ok(
            match self.concrete_codegen_callee(owner, &demand, None, target, cancellation)? {
                ConcreteCodegenCallee::Instance(callee) => Some(callee),
                ConcreteCodegenCallee::Conversion(_) => None,
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use bray_codegen::CodegenOptions;
    use bray_ir::{MirAsyncOperation, MirOperationKind};
    use bray_runtime_interface::ExecutionLaneRequirement;

    use super::super::super::specialization::ConcreteCodegenReachability;
    use super::super::test_support::reachability_for_compilation;

    const FUNCTIONS: &str = r#"
        module app;

        async func enabled(pos value: bool) -> bool
        {
            return value;
        }

        async func indirectly(pos value: bool) -> bool
        {
            return await enabled(!value);
        }

        async func repeated(pos count: u32) -> bool
        {
            if count == 0
            {
                return true;
            }

            return await repeated(count - 1);
        }

        async func waiting() -> bool
        {
            let task = enabled(true).start();

            return try await task.join();
        }
    "#;

    fn reachability(condition: &str, options: CodegenOptions) -> ConcreteCodegenReachability {
        let source = format!("{FUNCTIONS} async func main() {{ if {condition} {{}} }}");

        let compilation = crate::test_support::compilation_with_product(&source, bray_symbols::ProductKind::Executable);

        reachability_for_compilation(&compilation, options)
    }

    fn frames(reachability: &ConcreteCodegenReachability) -> usize {
        reachability
            .graph()
            .instances()
            .iter()
            .filter(|instance| instance.mir().frame_descriptor().is_some())
            .count()
    }

    fn created_frames(reachability: &ConcreteCodegenReachability) -> usize {
        reachability
            .graph()
            .instances()
            .iter()
            .flat_map(|instance| instance.mir().operations())
            .filter(|operation| {
                matches!(operation.kind(), MirOperationKind::Async(MirAsyncOperation::CreateFrame { .. }))
            })
            .count()
    }

    #[test]
    fn awaits_of_functions_that_never_suspend_create_no_frame() {
        let release = crate::BuildConfiguration::Release.codegen_options();

        for condition in ["await enabled(false)", "await indirectly(true)"] {
            let reachability = reachability(condition, release);

            assert_eq!(frames(&reachability), 1, "{condition}: only the entry has a frame");
            assert_eq!(created_frames(&reachability), 0, "{condition}: an await creates a frame");
        }
    }

    #[test]
    fn functions_that_can_suspend_keep_their_frames() {
        let release = crate::BuildConfiguration::Release.codegen_options();

        // A function that awaits itself would otherwise use the stack of the thread for each level.
        for condition in ["await repeated(3)", "await waiting()"] {
            let reachability = reachability(condition, release);

            assert!(frames(&reachability) > 1, "{condition}: the awaited function lost its frame");
            assert!(created_frames(&reachability) > 0, "{condition}: the await creates no frame");
        }
    }

    #[test]
    fn a_function_that_waits_runs_in_the_frame_of_its_caller() {
        let release = crate::BuildConfiguration::Release.codegen_options();

        let frames = |body: &str| {
            let source = format!(
                r#"
                    module app;

                    async func work() {{}}

                    async func waits(pos value: bool) -> bool
                    {{
                        try await work().start().join();

                        return value;
                    }}

                    async func main() {{ {body} }}
                "#
            );

            let compilation =
                crate::test_support::compilation_with_product(&source, bray_symbols::ProductKind::Executable);

            let reachability = reachability_for_compilation(&compilation, release);
            let instances = reachability.graph().instances().iter();

            instances
                .filter(|instance| {
                    matches!(instance.key().template(), bray_ir::MirUnitKey::Bound(_))
                        && instance.mir().frame_descriptor().is_some()
                })
                .count()
        };

        // The started function keeps its own frame, and the entry has one.
        assert_eq!(frames("if await waits(true) {}"), 2);

        // A cancellation has to reach the tasks of both functions here, so `waits` keeps its frame.
        assert_eq!(frames("let task = work().start(); if await waits(true) {}"), 3);
    }

    #[test]
    fn development_builds_keep_every_frame() {
        let development = crate::BuildConfiguration::Development.codegen_options();
        let reachability = reachability("await indirectly(true)", development);

        assert_eq!(frames(&reachability), 3);
        assert_eq!(created_frames(&reachability), 2);
    }

    #[test]
    fn a_frame_takes_over_the_thread_requirements_of_what_it_calls_directly() {
        let compilation = crate::test_support::compilation_with_product(
            r#"
                module app;

                struct Guard
                    requires(main_thread_execution())
                {
                    destruct()
                        requires(main_thread_execution())
                    {
                    }
                }

                async func discard<T>(pos value: T)
                    with(disposable<T>())
                {
                }

                async func work() {}

                async func hold<T>(pos value: T)
                    with(disposable<T>())
                {
                    try await work().start().join();
                    await discard<T>(value);
                }

                async func main()
                    requires(main_thread_execution())
                {
                    await hold<Guard>(Guard {});
                }
            "#,
            bray_symbols::ProductKind::Executable,
        );

        let release = crate::BuildConfiguration::Release.codegen_options();
        let reachability = reachability_for_compilation(&compilation, release);

        let direct = reachability
            .graph()
            .instances()
            .iter()
            .filter(|instance| instance.key().completes_directly())
            .count();

        assert_eq!(direct, 1, "the awaited function that never suspends is an ordinary function");

        // Only the concrete destructor of the value states the requirement, and only the ordinary function runs it.
        let resumed_on_main_thread = reachability
            .graph()
            .instances()
            .iter()
            .filter_map(|instance| instance.mir().frame_descriptor())
            .filter(|frame| {
                frame
                    .states()
                    .last()
                    .expect("a frame has a state")
                    .retention()
                    .operation_requirements()[0]
                    .contains(&ExecutionLaneRequirement::MainThread)
            })
            .count();

        assert_eq!(
            resumed_on_main_thread, 2,
            "the entry and the generic function stay on the main thread"
        );
    }
}
