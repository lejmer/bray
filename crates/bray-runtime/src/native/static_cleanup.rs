/// Runs static cleanup in an attached execution context and returns whether the context
/// itself failed while it retired.
pub(crate) fn with_static_cleanup_context<T>(
    runtime: Option<&super::state::RetainedRuntime>,
    callback: impl FnOnce() -> T,
) -> Result<(T, bool), bray_runtime_abi::NativeRuntimeStatus> {
    let Some(runtime) = runtime else {
        let bridge = (!crate::bootstrap::in_thread_cleanup())
            .then(super::bridge::Scope::enter)
            .transpose()?;

        // A closing attachment already owns its cleanup driver and rejects a
        // context exchange. Borrow it through completion instead of reentering.
        let execution = super::scope::Scope::enter(!crate::bootstrap::in_thread_cleanup())?;
        let result = crate::context::with_independent_execution_context(callback);
        let execution_status = execution.finish();
        let incidents = bridge.map_or(0, super::bridge::Scope::finish);

        return Ok((result, incidents != 0 || !execution_status.is_success()));
    };

    let (result, shutdown) =
        super::state::with_cleanup_runtime(runtime, || crate::context::with_independent_execution_context(callback))?;

    Ok((result, !shutdown.is_success()))
}

#[cfg(test)]
mod tests {
    #[test]
    fn synchronous_cleanup_is_attached_without_a_scheduler_and_restores_context() {
        let _isolation = super::super::state::test_runtime_isolation();
        let cancellation = crate::CancellationContext::root();

        assert!(cancellation.request());

        assert!(
            super::super::state::retain_current_runtime()
                .expect("fixture runtime must remain retained")
                .is_none()
        );

        assert!(crate::bootstrap::current_runtime_thread().is_none());

        crate::context::with_run_cancellation_context(cancellation, || {
            let ((), failed) = super::with_static_cleanup_context(None, || {
                assert!(crate::bootstrap::current_runtime_thread().is_some());

                assert!(
                    super::super::state::retain_current_runtime()
                        .expect("fixture static cleanup context must be installed")
                        .is_none()
                );

                assert!(!crate::current_run_cancellation_requested());
            })
            .expect("fixture static cleanup context must be installed");

            assert!(!failed);
            assert!(crate::current_run_cancellation_requested());
        });

        assert!(crate::bootstrap::current_runtime_thread().is_none());

        assert!(
            super::super::state::retain_current_runtime()
                .expect("fixture runtime must remain retained")
                .is_none()
        );
    }

    #[test]
    fn synchronous_cleanup_bridge_isolates_nested_entry_from_a_body_installed_runtime() {
        let _isolation = super::super::state::test_runtime_isolation();

        use super::super::entry::bray_runtime_foreign_callback_execution;

        extern "C" fn nested(
            _: usize,
            outcome: &mut bray_runtime_abi::NativeRunOutcome,
            _: &mut bray_runtime_abi::NativeReportRecords,
        ) {
            let isolated = super::super::state::retain_current_runtime()
                .expect("Source owner query succeeds")
                .is_none();

            *outcome = bray_runtime_abi::NativeRunOutcome::new(
                bray_runtime_abi::NativeRunState::COMPLETED,
                usize::from(isolated),
            );
        }

        let ((), failed) = super::with_static_cleanup_context(None, || {
            assert!(
                super::super::state::initialize(bray_runtime_abi::NativeRuntimeConfiguration::new(16, 16)).is_success()
            );

            let mut outcome =
                bray_runtime_abi::NativeRunOutcome::new(bray_runtime_abi::NativeRunState::RUNTIME_FAILURE, 0);

            assert_eq!(bray_runtime_foreign_callback_execution(nested, 0, &mut outcome), 0);

            assert_eq!(outcome.state(), bray_runtime_abi::NativeRunState::COMPLETED);
            assert_eq!(outcome.payload(), 1);

            assert!(
                super::super::state::retain_current_runtime()
                    .expect("Source owner query succeeds")
                    .is_some()
            );
        })
        .expect("fixture static cleanup context must be installed");

        assert!(!failed);

        assert!(
            super::super::state::retain_current_runtime()
                .expect("Source owner query succeeds")
                .is_none()
        );

        assert!(crate::bootstrap::current_runtime_thread().is_none());
    }

    #[test]
    #[ignore = "BRA-696: Source cannot bind a retained execution during attachment teardown yet"]
    fn retained_cleanup_borrows_a_retiring_attachment_without_reacquiring_it() {
        let _isolation = super::super::state::test_runtime_isolation();

        extern "C" fn cleanup(identity: u64) -> u32 {
            crate::bootstrap::with_thread_cleanup(identity, || {
                let runtime = RETIRING_RUNTIME
                    .with_borrow(|runtime| runtime.clone())
                    .expect("fixture `with_borrow` call must succeed");

                let ((), failed) = super::with_static_cleanup_context(Some(&runtime), || {
                    assert_eq!(
                        crate::bootstrap::current_runtime_thread()
                            .expect("fixture static cleanup context must be installed")
                            .id()
                            .raw(),
                        identity
                    );
                })
                .expect("terminal cleanup borrows the established attachment");

                assert!(!failed);
            });

            0
        }

        thread_local! {
            static RETIRING_RUNTIME: std::cell::RefCell<Option<super::super::state::RetainedRuntime>> = const { std::cell::RefCell::new(None) };
        }

        let runtime = super::super::state::retain_runtime()
            .expect("fixture `super::super::state::retain_runtime` call must succeed");

        let attachment =
            crate::bootstrap::RuntimeThreadScope::enter().expect("fixture execution scope must admit entry");

        RETIRING_RUNTIME.set(Some(runtime.clone()));
        assert!(crate::bootstrap::register_thread_cleanup(cleanup));
        assert_eq!(attachment.finish(), 0);
        RETIRING_RUNTIME.set(None);
        drop(runtime);
    }
}
