static atomic_uint worker_create_attempts;

#if defined(_WIN32)
typedef HANDLE(WINAPI* CreateThreadFunction)(
    LPSECURITY_ATTRIBUTES,
    SIZE_T,
    LPTHREAD_START_ROUTINE,
    LPVOID,
    DWORD,
    LPDWORD
);

static HANDLE WINAPI counted_create_thread(
    LPSECURITY_ATTRIBUTES security,
    SIZE_T stack_size,
    LPTHREAD_START_ROUTINE entry,
    LPVOID context,
    DWORD flags,
    LPDWORD thread_id
)
{
    atomic_fetch_add(&worker_create_attempts, 1);

    CreateThreadFunction create =
        (CreateThreadFunction)GetProcAddress(GetModuleHandleW(L"kernel32.dll"), "CreateThread");

    if (create == NULL)
        abort();

    return create(security, stack_size, entry, context, flags, thread_id);
}

CreateThreadFunction __imp_CreateThread = counted_create_thread;
#endif

static void yield_thread(void)
{
#if defined(_WIN32)
    SwitchToThread();
#else
    sched_yield();
#endif
}

typedef struct
{
    uintptr_t address;
} WorkerSmokeReference;

typedef struct
{
    uint32_t stage;
    uint32_t category;
    int64_t native_code;
} WorkerSmokeFailure;

typedef struct
{
    uintptr_t context;
    uint32_t (*call)(
        uintptr_t,
        uint32_t,
        const WorkerSmokeReference*,
        const WorkerSmokeReference*,
        uint64_t,
        RunOutcome*
    );
} WorkerSmokeCallback;

extern uint32_t bray_runtime_worker_creation(
    const SchedulerReference*,
    const WorkerSmokeCallback*,
    WorkerSmokeReference*
);
extern uint32_t bray_runtime_worker_demand(const WorkerSmokeReference*, uint32_t, WorkerSmokeFailure*);
extern void bray_runtime_worker_stop(const WorkerSmokeReference*);
extern void bray_runtime_worker_destruction(const WorkerSmokeReference*);

#if defined(__linux__)
extern int __real_pthread_create(pthread_t*, const pthread_attr_t*, void* (*)(void*), void*);
extern int __real_pthread_join(pthread_t, void**);
extern int __real_pthread_detach(pthread_t);

static atomic_bool reject_worker_creation;
static atomic_uint worker_joins;
static atomic_uint worker_detaches;
static atomic_uint worker_retains;
static atomic_uint worker_releases;
static atomic_uint worker_bound;
static atomic_uint worker_unbound;
static atomic_uint worker_ready;
static atomic_uint worker_cleanups;
static atomic_uint worker_completions;
static atomic_bool worker_ordering_failure;
static _Thread_local uint64_t worker_attachment;
static _Thread_local pthread_t worker_native_thread;

int __wrap_pthread_create(pthread_t* thread, const pthread_attr_t* attributes, void* (*entry)(void*), void* context)
{
    atomic_fetch_add(&worker_create_attempts, 1);

    if (atomic_exchange(&reject_worker_creation, 0))
        return EAGAIN;

    return __real_pthread_create(thread, attributes, entry, context);
}

int __wrap_pthread_join(pthread_t thread, void** result)
{
    if (pthread_equal(thread, pthread_self()))
        abort();

    atomic_fetch_add(&worker_joins, 1);
    return __real_pthread_join(thread, result);
}

int __wrap_pthread_detach(pthread_t thread)
{
    if (!pthread_equal(thread, pthread_self()))
        abort();

    atomic_fetch_add(&worker_detaches, 1);
    return __real_pthread_detach(thread);
}

static uint32_t worker_smoke_cleanup(uint64_t identity)
{
    if (identity == 0 ||
        identity != worker_attachment ||
        !pthread_equal(worker_native_thread, pthread_self()) ||
        bray_runtime_current_native_thread_identity() != 0 ||
        atomic_load(&worker_unbound) != 0)
        atomic_store(&worker_ordering_failure, 1);

    atomic_fetch_add(&worker_cleanups, 1);
    return 0;
}

static uint32_t worker_smoke_callback(
    uintptr_t context,
    uint32_t operation,
    const WorkerSmokeReference* pool,
    const WorkerSmokeReference* scope,
    uint64_t argument,
    RunOutcome* outcome
)
{
    (void)context;
    (void)scope;
    (void)pool;
    (void)argument;
    (void)outcome;

    switch (operation)
    {
        case 0:
            atomic_fetch_add(&worker_retains, 1);
            break;
        case 1:
            if (atomic_load(&worker_releases) + 1 == atomic_load(&worker_retains) && atomic_load(&worker_cleanups) != 1)
                atomic_store(&worker_ordering_failure, 1);

            atomic_fetch_add(&worker_releases, 1);
            break;
        case 2:
            worker_attachment = bray_runtime_current_native_thread_identity();
            worker_native_thread = pthread_self();

            if (worker_attachment == 0 || bray_runtime_thread_attachment_cleanup(worker_smoke_cleanup) != 0)
                abort();

            atomic_fetch_add(&worker_bound, 1);
            break;
        case 3:
            atomic_store(&worker_ready, 1);
            break;
        case 5:
            if (atomic_load(&worker_cleanups) != 1)
                atomic_store(&worker_ordering_failure, 1);

            atomic_fetch_add(&worker_unbound, 1);
            break;
        case 6:
            return 1;
        case 8:
            if (atomic_load(&worker_cleanups) != 1)
                atomic_store(&worker_ordering_failure, 1);

            atomic_fetch_add(&worker_completions, 1);
            break;
        default:
            abort();
    }

    return 0;
}

static int check_worker_runtime(void)
{
    SchedulerReference scheduler = {0};
    WorkerSmokeReference workers = {0};
    WorkerSmokeCallback callback = {0, worker_smoke_callback};
    WorkerSmokeFailure failure = {0};
    unsigned created = atomic_load(&worker_create_attempts);
    unsigned joined = atomic_load(&worker_joins);
    unsigned live = atomic_load(&live_allocations);

    if (bray_runtime_initialization() != 0 ||
        bray_runtime_scheduler_creation(5, 0, 4, &scheduler) != 0 ||
        bray_runtime_worker_creation(&scheduler, &callback, &workers) != 0 ||
        atomic_load(&worker_create_attempts) != created)
        return 248;

    bray_runtime_scheduler_destruction(&scheduler);

    if (bray_runtime_worker_demand(&workers, 0, &failure) != 0)
        return 248;

    while (atomic_load(&worker_ready) == 0)
        sched_yield();

    // A second demand reuses the formed worker instead of creating another.
    if (bray_runtime_worker_demand(&workers, 0, &failure) != 0 || failure.stage != 0)
        return 249;

    // While the only worker blocks, the pool starts another one. A rejected start
    // rolls back without closing the pool, so the blocked worker continues later.
    atomic_store(&reject_worker_creation, 1);

    if (bray_runtime_worker_demand(&workers, 1, &failure) == 0 ||
        failure.stage != 2 ||
        failure.category == 0 ||
        failure.native_code != EAGAIN ||
        bray_runtime_worker_demand(&workers, 2, &failure) != 0)
        return 249;

    if (bray_runtime_worker_demand(&workers, 0, &failure) != 0 || failure.stage != 0)
        return 249;

    unsigned attempts = atomic_load(&allocation_attempts);
    atomic_store(&reject_allocations, 1);
    bray_runtime_worker_stop(&workers);
    bray_runtime_worker_stop(&workers);
    bray_runtime_worker_destruction(&workers);
    uint32_t shutdown = shutdown_product();
    atomic_store(&reject_allocations, 0);

    if (shutdown != 0 ||
        atomic_load(&worker_ordering_failure) ||
        atomic_load(&worker_create_attempts) != created + 2 ||
        atomic_load(&worker_joins) != joined + 1 ||
        atomic_load(&worker_retains) != 1 ||
        atomic_load(&worker_releases) != 1 ||
        atomic_load(&worker_bound) != 1 ||
        atomic_load(&worker_unbound) != 1 ||
        atomic_load(&worker_cleanups) != 1 ||
        atomic_load(&worker_completions) != 1 ||
        atomic_load(&allocation_attempts) != attempts ||
        atomic_load(&live_allocations) != live)
        return 250;

    fprintf(stdout, "worker rollback: created=1 rejected=1 joined=1 cleanup=1 shutdown_allocations=0\n");
    return 0;
}
#else
static int check_worker_runtime(void)
{
    return 0;
}
#endif

static atomic_bool pool_stops;
static atomic_bool pool_stopping;
static atomic_bool pool_released;

static uint32_t stopping_callback(
    uintptr_t context,
    uint32_t operation,
    const WorkerSmokeReference* pool,
    const WorkerSmokeReference* scope,
    uint64_t argument,
    RunOutcome* outcome
)
{
    (void)context;
    (void)scope;
    (void)argument;
    (void)outcome;

    if (operation == 1)
        atomic_store(&pool_released, 1);

    if (operation == 3)
    {
        while (atomic_load(&pool_stops) == 0)
            yield_thread();

        // One worker stops the pool while the other one ends.
        if (atomic_exchange(&pool_stopping, 1) == 0)
            bray_runtime_worker_stop(pool);
    }

    return 0;
}

// A worker that stops its pool joins nobody, so every worker releases its own native thread.
static int check_worker_self_stop(void)
{
    enum
    {
        POOLS = 500
    };

#if defined(__linux__)
    unsigned joined = atomic_load(&worker_joins);
    unsigned detached = atomic_load(&worker_detaches);
#elif defined(_WIN32)
    DWORD handles = 0;
    DWORD remaining = 0;
#endif

    if (bray_runtime_initialization() != 0)
        return 251;

    for (unsigned index = 0; index < POOLS; ++index)
    {
        SchedulerReference scheduler = {0};
        WorkerSmokeReference workers = {0};
        WorkerSmokeCallback callback = {0, stopping_callback};
        WorkerSmokeFailure failure = {0};

        atomic_store(&pool_stops, 0);
        atomic_store(&pool_stopping, 0);
        atomic_store(&pool_released, 0);

        if (bray_runtime_scheduler_creation(5, 0, 4, &scheduler) != 0 ||
            bray_runtime_worker_creation(&scheduler, &callback, &workers) != 0)
            return 251;

        bray_runtime_scheduler_destruction(&scheduler);

        // The second demand announces a blocked worker, so the pool starts another one.
        if (bray_runtime_worker_demand(&workers, 0, &failure) != 0 ||
            bray_runtime_worker_demand(&workers, 1, &failure) != 0)
            return 251;

        atomic_store(&pool_stops, 1);

        while (atomic_load(&pool_released) == 0)
            yield_thread();

        bray_runtime_worker_stop(&workers);
        bray_runtime_worker_destruction(&workers);

#if defined(_WIN32)
        // The first pools can create handles that the process keeps.
        if (index == POOLS / 2 && !GetProcessHandleCount(GetCurrentProcess(), &handles))
            return 251;
#endif
    }

#if defined(__linux__)
    while (atomic_load(&worker_detaches) != detached + 2 * POOLS)
        yield_thread();

    if (atomic_load(&worker_joins) != joined)
        return 252;
#elif defined(_WIN32)
    // Unreleased threads would keep one handle for each worker.
    if (!GetProcessHandleCount(GetCurrentProcess(), &remaining) || remaining > handles + POOLS / 4)
        return 252;
#endif

    // A pool is released before its last worker leaves the host. Until then the host refuses to shut down.
    uint32_t shutdown = shutdown_product();

    for (unsigned attempt = 0; shutdown == 4 && attempt < 1000000; ++attempt)
    {
        yield_thread();
        shutdown = shutdown_product();
    }

    if (shutdown != 0)
        return 253;

    fprintf(stdout, "worker self stop: pools=%u\n", POOLS);
    return 0;
}
