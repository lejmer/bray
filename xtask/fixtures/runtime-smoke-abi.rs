// Runtime ABI declarations for `runtime-smoke.rs`. The smoke test compiles both files as one concatenated source.

#[repr(transparent)]
#[derive(Clone, Copy, Eq, PartialEq)]
struct Status(u32);

impl Status {
    const SUCCESS: Self = Self(0);
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Configuration {
    task_capacity: usize,
    timer_capacity: usize,
    capabilities: u32,
    invoke: *const u8,
    admit_context: *const u8,
    release_context: *const u8,
    scope_enter: usize,
    scope_finish: usize,
}

#[repr(transparent)]
#[derive(Clone, Copy)]
struct TaskHandle(u64);

#[repr(transparent)]
#[derive(Clone, Copy)]
struct RootHandle(u64);

#[repr(C)]
#[derive(Clone, Copy)]
struct RootStart {
    status: Status,
    root: u64,
}

#[repr(transparent)]
#[derive(Clone, Copy, Eq, PartialEq)]
struct RunState(u32);

impl RunState {
    const COMPLETED: Self = Self(0);
    const CANCELLED: Self = Self(1);
    const PANICKED: Self = Self(2);
    const RUNTIME_FAILURE: Self = Self(3);
}

#[repr(C)]
struct RunOutcome {
    state: RunState,
    payload: usize,
    report: PanicReport,
}

#[repr(C)]
struct WorkerFailure {
    stage: u32,
    category: u32,
    native_code: i64,
}

#[repr(transparent)]
#[derive(Clone, Copy)]
struct PanicCause(u32);

impl PanicCause {
    const MESSAGE: Self = Self(0);
}

#[repr(C)]
#[derive(Clone, Copy)]
struct TaskAllocation {
    status: Status,
    task: u64,
}

#[repr(transparent)]
#[derive(Clone, Copy)]
struct FrameAffinity(u32);

#[repr(transparent)]
#[derive(Clone, Copy)]
struct LaneRequirements(u32);

#[repr(C)]
#[derive(Clone, Copy)]
struct FrameState {
    affinity: FrameAffinity,
    lane_requirements: LaneRequirements,
}

#[repr(transparent)]
#[derive(Clone, Copy)]
struct FrameProgressKind(u32);

#[repr(C)]
struct FrameProgress {
    kind: FrameProgressKind,
    state: u32,
    payload: usize,
    report: PanicReport,
}

#[repr(transparent)]
#[derive(Clone, Copy)]
struct FrameExit(u32);

#[repr(C)]
#[derive(Clone, Copy)]
struct StorageShape {
    identity: [u8; 32],
    bytes: usize,
    alignment: usize,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct StorageLease {
    domain: usize,
    shape: usize,
    slot: usize,
    epoch: u64,
    address: usize,
}

#[repr(C)]
#[derive(Default)]
struct Records {
    head: usize,
    tail: usize,
    count: usize,
}

#[repr(C)]
struct ActivationDescriptor {
    storage: StorageShape,
    header: usize,
    completion: usize,
    completion_bytes: usize,
    completion_align: usize,
    states: u32,
    state: extern "C" fn(usize, u32, u32, usize) -> FrameState,
    resume: extern "C-unwind" fn(&mut FrameProgress, usize),
    cancel: extern "C-unwind" fn(&mut FrameProgress, usize),
    broadcast: extern "C-unwind" fn(&mut FrameProgress, usize),
    resolve: extern "C-unwind" fn(&mut FrameProgress, usize, FrameExit),
    move_completion: extern "C-unwind" fn(usize, usize),
    destroy: extern "C-unwind" fn(usize),
}

#[repr(C)]
struct InactiveFrame {
    lease: StorageLease,
    descriptor: *const ActivationDescriptor,
}

#[repr(transparent)]
struct InactiveFrameTransfer(usize);

#[repr(C)]
struct RunResultLayout {
    size: usize,
    alignment: usize,
    tag_size: usize,
    completed_tag: u64,
    completed_offset: usize,
    completed_size: usize,
    completed_alignment: usize,
    panicked_tag: u64,
    panicked_offset: usize,
    cancelled_tag: u64,
}

#[repr(C)]
struct CleanupBundle {
    records: usize,
    descriptors: *const u8,
    count: usize,
}

unsafe extern "C" {
    safe fn bray_runtime_activation_header_layout(bytes: &mut usize, alignment: &mut usize);
    safe fn bray_runtime_cleanup_storage_admission(
        shape: &StorageShape,
        lease: &mut StorageLease,
    ) -> u32;
    safe fn bray_runtime_cleanup_storage_activation(
        lease: &StorageLease,
        shape: &StorageShape,
    ) -> usize;
    safe fn bray_runtime_cleanup_storage_release(lease: &mut StorageLease) -> u32;
    safe fn bray_runtime_activation_callback_admission(count: usize, records: &mut Records) -> u32;
    safe fn bray_runtime_activation_initialization(
        token: &InactiveFrame,
        context: usize,
        records: &mut Records,
    );
    safe fn bray_runtime_activation_publication(token: &InactiveFrame) -> u32;
    safe fn bray_runtime_task_resolution(
        task: TaskHandle,
        destination: *mut u8,
        layout: &RunResultLayout,
    ) -> Status;
    safe fn bray_runtime_task_destruction(task: TaskHandle) -> Status;
    safe fn bray_runtime_report_consumer(report: &mut PanicReport, reporting: u32) -> u32;
    safe fn bray_runtime_worker_failure_reporting(
        failure: &WorkerFailure,
        outcome: &mut RunOutcome,
    );
    safe fn bray_runtime_initialization() -> Status;
    safe fn bray_runtime_main_thread_lane_startup(configuration: Configuration) -> Status;
    safe fn bray_runtime_root_execution(
        frame: InactiveFrameTransfer,
        outcome: &mut RunOutcome,
    ) -> RootStart;
    safe fn bray_runtime_root_cancellation_request(root: RootHandle) -> Status;
    safe fn bray_runtime_root_terminal_observation(root: RootHandle) -> RunOutcome;
    safe fn bray_runtime_root_completion_resolution(root: RootHandle) -> Status;
    safe fn bray_runtime_cleanup_incident_reporting() -> Status;
    safe fn bray_runtime_panic_report_construction(
        cause: PanicCause,
        source_present: u32,
        source_identity: u32,
        source_start: u32,
        source_end: u32,
        source_version: u64,
        source_namespace_word_0: u64,
        source_namespace_word_1: u64,
        source_namespace_word_2: u64,
        source_namespace_word_3: u64,
        message_data: *const u8,
        message_length: usize,
        provider: usize,
    ) -> PanicReport;
    safe fn bray_runtime_outgoing_admission(bundle: &CleanupBundle, outcome: &mut RunOutcome);
    safe fn bray_runtime_outgoing_activation(descriptor: *const u8, lease: *mut u8) -> usize;
    safe fn bray_runtime_outgoing_retirement(
        record: usize,
        lease: *const u8,
        outcome: &mut RunOutcome,
    );
    safe fn bray_runtime_outgoing_discharge(bundle: &CleanupBundle);
    safe fn bray_runtime_panic_report_suppression(
        primary: &mut PanicReport,
        incident: &mut PanicReport,
    );
    safe fn bray_runtime_panic_reporting(report: &mut PanicReport) -> Status;
    safe fn bray_runtime_panic_report_destruction(report: &mut PanicReport) -> Status;
    safe fn bray_runtime_entry_failure_reporting(payload: usize, size: usize) -> Status;
    safe fn bray_runtime_wake(task: TaskHandle) -> Status;
    safe fn bray_runtime_task_allocation() -> TaskAllocation;
    safe fn bray_runtime_task_start(
        task: TaskHandle,
        frame: usize,
        outcome: &mut RunOutcome,
    ) -> Status;
    safe fn bray_runtime_main_thread_lane_drive() -> Status;
    safe fn bray_runtime_execution_shutdown() -> Status;
    safe fn bray_runtime_structured_shutdown() -> Status;
}
