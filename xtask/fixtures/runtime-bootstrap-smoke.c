#include <stdatomic.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

#ifdef _WIN32
#define FlsAlloc SystemFlsAlloc
#define FlsFree SystemFlsFree
#define FlsGetValue SystemFlsGetValue
#include <windows.h>
#undef FlsAlloc
#undef FlsFree
#undef FlsGetValue
#else
#include <dlfcn.h>
#include <errno.h>
#if defined(__linux__)
#define pthread_getspecific SystemPthreadGetSpecific
#endif
#include <pthread.h>
#if defined(__linux__)
#undef pthread_getspecific
#endif
#include <sched.h>
#endif

// Opens the file that the environment variable names for binary reading. Returns NULL when the
// variable is not set or the file cannot be opened. The Windows C runtime deprecates getenv and
// fopen in favor of _dupenv_s and fopen_s, which the other targets' C libraries lack.
static FILE* open_environment_file(const char* name)
{
#ifdef _WIN32
    char* path = NULL;
    size_t length = 0;
    FILE* file = NULL;

    // fopen_s leaves the file NULL when it fails.
    if (_dupenv_s(&path, &length, name) == 0 && path != NULL)
        fopen_s(&file, path, "rb");

    free(path);
    return file;
#else
    const char* path = getenv(name);

    return path == NULL ? NULL : fopen(path, "rb");
#endif
}

static atomic_bool reenter_allocation;
static atomic_bool reenter_deallocation;
static atomic_bool shutdown_on_allocation;
static uint32_t allocation_shutdown_status;
static unsigned deallocation_reentries;
static unsigned deallocation_reentry_status;
static void reenter_pool_on_release(void);
static int check_numeric_runtime(void);
static atomic_uint recursive_attachment_status;
static atomic_uint recursive_attachment_leave_status;
extern uint32_t bray_runtime_thread_attachment_enter(void);
extern uint32_t bray_runtime_thread_attachment_leave(void);
extern uint32_t bray_runtime_structured_shutdown(void);

#if defined(_WIN32) || defined(__linux__)
static atomic_bool reject_key_creation;
static atomic_uint reject_key_creation_at;
static atomic_bool reject_key_destruction;
static atomic_uint key_creation_attempts;
static atomic_uint key_destruction_attempts;
static atomic_uint key_load_attempts;
static atomic_uint live_keys;
static atomic_bool reenter_key_creation;
static atomic_uint recursive_key_status;
static atomic_bool retire_control_on_load;
static uint32_t control_retirement_status;
static unsigned control_retirement_keys;

static int before_control_load(void)
{
    atomic_fetch_add(&key_load_attempts, 1);

    if (!atomic_exchange(&retire_control_on_load, 0))
        return 1;

    control_retirement_status = bray_runtime_structured_shutdown();
    control_retirement_keys = atomic_load(&live_keys);

    return control_retirement_keys != 0;
}

#ifdef _WIN32
DWORD WINAPI FlsAlloc(PFLS_CALLBACK_FUNCTION callback)
{
    unsigned attempt = atomic_fetch_add(&key_creation_attempts, 1) + 1;

    if (atomic_load(&reject_key_creation) || attempt == atomic_load(&reject_key_creation_at))
    {
        SetLastError(ERROR_NOT_ENOUGH_MEMORY);
        return FLS_OUT_OF_INDEXES;
    }

    if (atomic_exchange(&reenter_key_creation, 0))
        atomic_store(&recursive_key_status, bray_runtime_thread_attachment_enter());

    DWORD(WINAPI * allocate)(PFLS_CALLBACK_FUNCTION) =
        (DWORD(WINAPI*)(PFLS_CALLBACK_FUNCTION))GetProcAddress(GetModuleHandleW(L"kernel32.dll"), "FlsAlloc");

    DWORD key = allocate(callback);

    if (key != FLS_OUT_OF_INDEXES)
        atomic_fetch_add(&live_keys, 1);

    return key;
}

BOOL WINAPI FlsFree(DWORD key)
{
    atomic_fetch_add(&key_destruction_attempts, 1);

    if (atomic_load(&reject_key_destruction))
    {
        SetLastError(ERROR_BUSY);
        return FALSE;
    }

    BOOL(WINAPI * release)(DWORD) = (BOOL(WINAPI*)(DWORD))GetProcAddress(GetModuleHandleW(L"kernel32.dll"), "FlsFree");

    BOOL released = release(key);

    if (released)
        atomic_fetch_sub(&live_keys, 1);

    return released;
}

DWORD(WINAPI* __imp_FlsAlloc)(PFLS_CALLBACK_FUNCTION) = FlsAlloc;
BOOL(WINAPI* __imp_FlsFree)(DWORD) = FlsFree;

PVOID WINAPI FlsGetValue(DWORD key)
{
    if (!before_control_load())
    {
        SetLastError(ERROR_SUCCESS);
        return NULL;
    }

    PVOID(WINAPI * load)(DWORD) =
        (PVOID(WINAPI*)(DWORD))GetProcAddress(GetModuleHandleW(L"kernel32.dll"), "FlsGetValue");

    return load(key);
}

PVOID(WINAPI* __imp_FlsGetValue)(DWORD) = FlsGetValue;
#else
void* pthread_getspecific(pthread_key_t key)
{
    if (!before_control_load())
        return NULL;

    void* (*load)(pthread_key_t) = (void* (*)(pthread_key_t))dlsym(RTLD_NEXT, "pthread_getspecific");

    if (load == NULL)
        abort();

    return load(key);
}

int pthread_key_create(pthread_key_t* key, void (*destructor)(void*))
{
    unsigned attempt = atomic_fetch_add(&key_creation_attempts, 1) + 1;

    if (atomic_load(&reject_key_creation) || attempt == atomic_load(&reject_key_creation_at))
    {
        return EAGAIN;
    }

    if (atomic_exchange(&reenter_key_creation, 0))
    {
        atomic_store(&recursive_key_status, bray_runtime_thread_attachment_enter());
    }

    int (*create)(pthread_key_t*, void (*)(void*)) =
        (int (*)(pthread_key_t*, void (*)(void*)))dlsym(RTLD_NEXT, "pthread_key_create");

    if (create == NULL)
    {
        abort();
    }

    int status = create(key, destructor);

    if (status == 0)
    {
        atomic_fetch_add(&live_keys, 1);
    }

    return status;
}

int pthread_key_delete(pthread_key_t key)
{
    atomic_fetch_add(&key_destruction_attempts, 1);

    if (atomic_load(&reject_key_destruction))
    {
        return EBUSY;
    }

    int (*release)(pthread_key_t) = (int (*)(pthread_key_t))dlsym(RTLD_NEXT, "pthread_key_delete");

    if (release == NULL)
    {
        abort();
    }

    int status = release(key);

    if (status == 0)
    {
        atomic_fetch_sub(&live_keys, 1);
    }

    return status;
}
#endif
#endif

extern uint32_t bray_runtime_thread_attachment_enter(void);
extern uint32_t bray_runtime_thread_attachment_leave(void);
extern uint32_t bray_runtime_thread_attachment_cleanup(uint32_t (*callback)(uint64_t));
extern uint32_t bray_runtime_thread_attachment_mark_main(void);
extern uint64_t bray_runtime_current_native_thread_identity(void);
extern uint64_t bray_runtime_main_native_thread_identity(void);

static void before_allocation(void)
{
    if (atomic_exchange(&shutdown_on_allocation, 0))
        allocation_shutdown_status = bray_runtime_structured_shutdown();

    if (atomic_exchange(&reenter_allocation, 0))
    {
        uint32_t status = bray_runtime_thread_attachment_enter();
        atomic_store(&recursive_attachment_status, status);

        if (status == 0)
            atomic_store(&recursive_attachment_leave_status, bray_runtime_thread_attachment_leave());
    }
}

static void before_release(void)
{
    if (atomic_exchange(&reenter_deallocation, 0))
        reenter_pool_on_release();
}

typedef struct SourceAnchor
{
    uint32_t present;
    uint32_t source;
    uint32_t start;
    uint32_t end;
    uint64_t version;
    uint8_t namespace[32];
} SourceAnchor;

typedef struct PanicReport PanicReport;
typedef struct RunOutcome RunOutcome;

struct PanicReport
{
    SourceAnchor source;
    uint32_t cause;
    uint32_t primary_present;
    uint32_t worker_stage;
    uint32_t worker_category;
    int64_t worker_native_code;
    uintptr_t message;
    uintptr_t message_length;
    uint32_t (*copy_message)(uintptr_t, uintptr_t, uint8_t*, uintptr_t);
    void (*release_message)(uintptr_t, uintptr_t, RunOutcome*);
    uintptr_t provider_context;
    const void* provider_callbacks;
    uintptr_t head;
    uintptr_t tail;
    uintptr_t count;
    uintptr_t reserved;
    uint32_t (*consume)(PanicReport*, uint32_t);
};

struct RunOutcome
{
    uint32_t state;
    uintptr_t payload;
    PanicReport report;
};

_Static_assert(sizeof(PanicReport) == 168, "native report layout");
_Static_assert(sizeof(RunOutcome) == 184, "native outcome layout");

extern uint32_t bray_runtime_initialization(void);

extern void bray_runtime_cleanup_shield_enter(void);
extern void bray_runtime_cleanup_shield_leave(void);
extern uint8_t bray_runtime_current_run_cancellation_observation(void);
extern uint8_t bray_runtime_current_run_cancellation_delivery(void);
extern void bray_runtime_native_thread_control_registration(uint32_t (*control)(uint32_t));

static atomic_uint cleanup_shield_balance;

static uint32_t execution_control(uint32_t operation)
{
    if (operation == 0)
        return atomic_load(&cleanup_shield_balance) == 0 ? 3 : 1;

    if (operation == 1)
    {
        atomic_fetch_add(&cleanup_shield_balance, 1);
        return 0;
    }

    if (operation != 2 || atomic_fetch_sub(&cleanup_shield_balance, 1) == 0)
        abort();

    return 0;
}

extern uint32_t bray_runtime_execution_shutdown(void);

extern uint32_t bray_runtime_panic_reporting(PanicReport*);
extern uint32_t bray_runtime_panic_report_destruction(PanicReport*);

extern PanicReport bray_runtime_panic_report_construction(
    uint32_t cause,
    uint32_t source_present,
    uint32_t source_identity,
    uint32_t source_start,
    uint32_t source_end,
    uint64_t source_version,
    uint64_t source_namespace_word_0,
    uint64_t source_namespace_word_1,
    uint64_t source_namespace_word_2,
    uint64_t source_namespace_word_3,
    const uint8_t* message,
    uintptr_t message_length,
    uintptr_t provider
);

static uint32_t shutdown_product(void)
{
    uint32_t execution = bray_runtime_execution_shutdown();

    if (execution != 0 && execution != 1)
        return execution;

    uint32_t host = bray_runtime_structured_shutdown();

    return host;
}

typedef struct
{
    uintptr_t records;
    const void* descriptors;
    uintptr_t count;
} CleanupBundle;

extern void bray_runtime_outgoing_admission(const CleanupBundle* bundle, RunOutcome* outcome);
extern uintptr_t bray_runtime_outgoing_activation(const void* descriptor, void* lease);
extern void bray_runtime_outgoing_retirement(uintptr_t record, const void* lease, RunOutcome* outcome);
extern void bray_runtime_outgoing_discharge(const CleanupBundle* bundle);

static void reenter_pool_on_release(void)
{
    CleanupBundle empty = {0};
    RunOutcome outcome = {0};

    bray_runtime_outgoing_admission(&empty, &outcome);

    deallocation_reentries += 1;
    deallocation_reentry_status = outcome.state;

    if (outcome.state == 0)
        bray_runtime_outgoing_discharge(&empty);
}

// Attaches the incident to the primary report in place and leaves the incident empty.
extern void bray_runtime_panic_report_suppression(PanicReport* primary, PanicReport* incident);

typedef uint32_t (*ReportConsumer)(PanicReport*, uint32_t);

extern uint32_t bray_runtime_report_consumer(PanicReport*, uint32_t);

static PanicReport* reentrant_report;
static unsigned reentrant_releases;

static void reentrant_release(uintptr_t message, uintptr_t length, RunOutcome* outcome)
{
    (void)message;
    (void)length;
    (void)outcome;

    ++reentrant_releases;

    if (bray_runtime_panic_report_destruction(reentrant_report) != 0)
        abort();

    RunOutcome admitted = {0};

    bray_runtime_outgoing_admission(&(CleanupBundle){1, NULL, 0}, &admitted);

    if (admitted.state != 0)
        abort();

    uintptr_t record = bray_runtime_outgoing_activation(NULL, NULL);

    bray_runtime_outgoing_retirement(record, NULL, &admitted);
    bray_runtime_outgoing_discharge(&(CleanupBundle){1, NULL, 0});
}

static PanicReport panic_report(void)
{
    static const uint8_t message[] = "bootstrap panic";

    return bray_runtime_panic_report_construction(0, 0, 0, 0, 0, 0, 0, 0, 0, 0, message, sizeof(message) - 1, 0);
}

static unsigned streamed_releases;
static unsigned streamed_chunks;

static uint32_t copy_streamed_message(uintptr_t message, uintptr_t offset, uint8_t* destination, uintptr_t length)
{
    if (length > 512 || offset + length > 16385)
        abort();

    memcpy(destination, (const uint8_t*)message + offset, length);

    ++streamed_chunks;

    return 0;
}

static void release_streamed_message(uintptr_t message, uintptr_t length, RunOutcome* outcome)
{
    (void)message;

    if (length != 16385 || outcome->state != 0)
        abort();

    ++streamed_releases;
}

extern uint32_t bray_runtime_entry_failure_reporting(uint32_t);

static int stream_without_allocation(void)
{
    uint8_t message[16385];

    for (size_t index = 0; index < sizeof(message); ++index)
        message[index] = (uint8_t)('a' + index % 26);

    PanicReport report = {
        .primary_present = 1,
        .message = (uintptr_t)message,
        .message_length = sizeof(message),
        .copy_message = copy_streamed_message,
        .release_message = release_streamed_message,
        .consume = bray_runtime_report_consumer,
    };

    unsigned before = atomic_load(&allocation_attempts);

    atomic_store(&reject_allocations, 1);

    uint32_t status = bray_runtime_panic_reporting(&report);

    uint32_t entry = bray_runtime_entry_failure_reporting(0);
    uint32_t cancelled = bray_runtime_entry_failure_reporting(1);
    uint32_t unrun = bray_runtime_entry_failure_reporting(2);

    atomic_store(&reject_allocations, 0);

    if (status != 0 ||
        entry != 0 ||
        cancelled != 0 ||
        unrun != 0 ||
        streamed_releases != 1 ||
        streamed_chunks != 33 ||
        atomic_load(&allocation_attempts) != before)
        return 100;

    return 0;
}

static int consume_after_allocator_failure(void)
{
    RunOutcome admission = {0};

    bray_runtime_outgoing_admission(&(CleanupBundle){2, NULL, 0}, &admission);

    if (admission.state != 0)
        return 10;

    uintptr_t first = bray_runtime_outgoing_activation(NULL, NULL);
    uintptr_t second = bray_runtime_outgoing_activation(NULL, NULL);

    atomic_store(&reject_allocations, 1);

    for (unsigned index = 0; index < 8; ++index)
    {
        RunOutcome rejected = {0};

        // Earlier attachment cases can leave reusable report capacity. Force
        // growth and prove that this case actually exercises allocator refusal.
        unsigned attempts = atomic_load(&allocation_attempts);
        bray_runtime_outgoing_admission(&(CleanupBundle){1024 * 1024, NULL, 0}, &rejected);

        if (rejected.state != 2 || rejected.report.cause != 4 || atomic_load(&allocation_attempts) == attempts)
        {
            fprintf(
                stderr,
                "allocator failure admission: state=%u cause=%u attempts=%u\n",
                rejected.state,
                rejected.report.cause,
                atomic_load(&allocation_attempts) - attempts
            );
            return 11;
        }

        bray_runtime_panic_report_destruction(&rejected.report);
    }

    RunOutcome primary = {.state = 2, .report = panic_report()};
    RunOutcome incident = {.state = 2, .report = panic_report()};

    if (primary.report.cause != 4 || incident.report.cause != 4)
        return 12;

    unsigned before = atomic_load(&allocation_attempts);

    bray_runtime_outgoing_retirement(first, NULL, &primary);
    bray_runtime_outgoing_retirement(second, NULL, &incident);
    bray_runtime_outgoing_discharge(&(CleanupBundle){2, NULL, 0});

    bray_runtime_panic_report_suppression(&primary.report, &incident.report);

    PanicReport report = primary.report;

    if (bray_runtime_panic_reporting(&report) != 0 ||
        bray_runtime_panic_report_destruction(&report) != 0 ||
        before != atomic_load(&allocation_attempts))
        return 13;

    PanicReport reentrant = {
        .primary_present = 1,
        .release_message = reentrant_release,
        .consume = bray_runtime_report_consumer,
    };

    reentrant_report = &reentrant;

    if (bray_runtime_panic_report_destruction(&reentrant) != 0 ||
        reentrant_releases != 1 ||
        before != atomic_load(&allocation_attempts))
        return 14;

    reentrant_report = NULL;
    atomic_store(&reject_allocations, 0);

    return 0;
}

static uintptr_t next_nested_release;
static uintptr_t nested_release_step;

static void release_nested_report(uintptr_t message, uintptr_t length, RunOutcome* outcome)
{
    (void)length;
    (void)outcome;

    if (message != next_nested_release)
        abort();

    next_nested_release += nested_release_step;
}

static PanicReport nested_report(uintptr_t message)
{
    const CleanupBundle bundle = {1, NULL, 0};
    RunOutcome outcome = {0};

    bray_runtime_outgoing_admission(&bundle, &outcome);

    if (outcome.state != 0)
        abort();

    uintptr_t record = bray_runtime_outgoing_activation(NULL, NULL);

    outcome = (RunOutcome){
        .state = 2,
        .report = {
            .primary_present = 1,
            .message = message,
            .release_message = release_nested_report,
            .consume = bray_runtime_report_consumer,
        },
    };

    bray_runtime_outgoing_retirement(record, NULL, &outcome);
    bray_runtime_outgoing_discharge(&bundle);

    return outcome.report;
}

// Reports release their primary panic before the suppressed ones, in the order in which these were added.
static int release_nested_reports(void)
{
    PanicReport primary = nested_report(1);
    PanicReport first = nested_report(2);
    PanicReport child = nested_report(3);
    PanicReport last = nested_report(4);

    next_nested_release = 1;
    nested_release_step = 1;

    bray_runtime_panic_report_suppression(&first, &child);
    bray_runtime_panic_report_suppression(&primary, &first);
    bray_runtime_panic_report_suppression(&primary, &last);

    if (bray_runtime_panic_report_destruction(&primary) != 0 || next_nested_release != 5)
        return 15;

    // A recursive release of this many levels overflows the stack of the main thread.
    enum
    {
        LEVELS = 200000
    };

    PanicReport report = nested_report(1);

    for (uintptr_t level = 2; level <= LEVELS; ++level)
    {
        PanicReport parent = nested_report(level);

        bray_runtime_panic_report_suppression(&parent, &report);

        report = parent;
    }

    next_nested_release = LEVELS;
    nested_release_step = UINTPTR_MAX;

    if (bray_runtime_panic_report_destruction(&report) != 0 || next_nested_release != 0)
        return 16;

    return 0;
}

static atomic_uint attachment_cleanup_calls;
static atomic_uint attachment_cleanup_failures;
static uint64_t previous_attachment;
static _Thread_local uint64_t cleanup_attachment;

#ifdef _WIN32
static _Thread_local DWORD attachment_native_thread;
#else
static _Thread_local pthread_t attachment_native_thread;
#endif

static uint32_t attachment_cleanup(uint64_t identity)
{
    int same_thread;

#ifdef _WIN32
    same_thread = attachment_native_thread == GetCurrentThreadId();
#else
    same_thread = pthread_equal(attachment_native_thread, pthread_self());
#endif

    if (!same_thread ||
        identity == 0 ||
        identity != cleanup_attachment ||
        bray_runtime_current_native_thread_identity() != 0 ||
        bray_runtime_thread_attachment_enter() != 4)
        atomic_fetch_add(&attachment_cleanup_failures, 1);

    atomic_fetch_add(&attachment_cleanup_calls, 1);

    return 1;
}

static atomic_uint registered_cleanup_calls;

static uint32_t registered_cleanup(uint64_t identity)
{
    (void)identity;
    atomic_fetch_add(&registered_cleanup_calls, 1);

    return 0;
}

static int attach_with_cleanup(void)
{
    uint32_t entered = bray_runtime_thread_attachment_enter();

    if (entered != 0)
    {
        fprintf(
            stderr,
            "attachment enter failed: status=%u allocations=%u recursive_status=%u\n",
            entered,
            atomic_load(&allocation_attempts),
            atomic_load(&recursive_attachment_status)
        );

        return 20;
    }

    uint64_t identity = bray_runtime_current_native_thread_identity();

    if (identity == 0 || identity == previous_attachment)
        return 21;

    previous_attachment = identity;
    cleanup_attachment = identity;

#ifdef _WIN32
    attachment_native_thread = GetCurrentThreadId();
#else
    attachment_native_thread = pthread_self();
#endif

    if (bray_runtime_thread_attachment_enter() != 0 ||
        bray_runtime_current_native_thread_identity() != identity ||
        bray_runtime_thread_attachment_cleanup(attachment_cleanup) != 0 ||
        bray_runtime_thread_attachment_cleanup(attachment_cleanup) != 4)
        return 22;

    return 0;
}

#ifdef _WIN32
static DWORD WINAPI attached_native_thread(void* context)
#else
static void* attached_native_thread(void* context)
#endif
{
    int* status = context;

    *status = attach_with_cleanup();
    return 0;
}

#if defined(_WIN32) || defined(__linux__)
static int check_partial_host_formation(unsigned failure_ordinal)
{
    unsigned creation_before = atomic_load(&key_creation_attempts);
    unsigned destruction_before = atomic_load(&key_destruction_attempts);

    atomic_store(&reject_key_creation_at, creation_before + failure_ordinal);
    atomic_store(&reject_key_destruction, 1);

    if (bray_runtime_thread_attachment_enter() != 4 ||
        bray_runtime_current_native_thread_identity() != 0 ||
        atomic_load(&live_keys) != failure_ordinal - 1 ||
        atomic_load(&key_creation_attempts) != creation_before + failure_ordinal)
    {
        return 33;
    }

    // A partial host retains every accepted key and rejects new attachment admission.
    if (bray_runtime_thread_attachment_enter() != 4 ||
        atomic_load(&key_creation_attempts) != creation_before + failure_ordinal ||
        shutdown_product() != 4 ||
        atomic_load(&key_destruction_attempts) != destruction_before + failure_ordinal - 1 ||
        atomic_load(&live_keys) != failure_ordinal - 1)
    {
        return 33;
    }

    atomic_store(&reject_key_destruction, 0);
    atomic_store(&reject_key_creation_at, 0);

    if (shutdown_product() != 1 ||
        atomic_load(&key_destruction_attempts) != destruction_before + 2 * (failure_ordinal - 1) ||
        atomic_load(&live_keys) != 0)
    {
        return 33;
    }

    return 0;
}
#endif

static int check_execution_control(void)
{
#if defined(_WIN32) || defined(__linux__)
    unsigned loads = atomic_load(&key_load_attempts);

    // A domain in which no entry selected a control needs no TLS lookup.
    bray_runtime_cleanup_shield_enter();
    bray_runtime_cleanup_shield_leave();

    if (bray_runtime_current_run_cancellation_observation() != 0 || atomic_load(&key_load_attempts) != loads)
        return 78;
#endif

    if (bray_runtime_thread_attachment_enter() != 0)
        return 78;

    bray_runtime_native_thread_control_registration(execution_control);

    if (bray_runtime_current_run_cancellation_observation() != 1 ||
        bray_runtime_current_run_cancellation_delivery() != 1)
        return 78;

    bray_runtime_cleanup_shield_enter();
    bray_runtime_cleanup_shield_enter();

    // The request stays visible during cleanup, but it cannot take effect.
    if (bray_runtime_current_run_cancellation_observation() != 1 ||
        bray_runtime_current_run_cancellation_delivery() != 0)
        return 78;

    bray_runtime_cleanup_shield_leave();

    if (bray_runtime_current_run_cancellation_delivery() != 0)
        return 78;

    bray_runtime_cleanup_shield_leave();

    // The control of a native thread ends with its attachment.
    if (bray_runtime_current_run_cancellation_delivery() != 1 ||
        bray_runtime_thread_attachment_leave() != 0 ||
        bray_runtime_current_run_cancellation_observation() != 0)
        return 78;

    return 0;
}

static int check_control_storage_retirement(void)
{
#if defined(_WIN32) || defined(__linux__)
    unsigned destructions = atomic_load(&key_destruction_attempts);

    if (bray_runtime_current_native_thread_identity() != 0 || atomic_load(&live_keys) != 3)
        return 79;

    atomic_store(&retire_control_on_load, 1);
    bray_runtime_cleanup_shield_enter();

    if (control_retirement_status != 4 ||
        control_retirement_keys != 3 ||
        atomic_load(&live_keys) != 3 ||
        atomic_load(&key_destruction_attempts) != destructions)
        return 79;
#endif

    return 0;
}

static int check_primitive_attachment(void)
{
#if defined(_WIN32) || defined(__linux__)
    unsigned initial_live_allocations = atomic_load(&live_allocations);
    atomic_store(&reject_key_creation, 1);

    if (bray_runtime_thread_attachment_enter() != 4 ||
        bray_runtime_current_native_thread_identity() != 0 ||
        atomic_load(&key_creation_attempts) != 1 ||
        atomic_load(&live_keys) != 0)
        return 33;

    CleanupBundle reserved = {1, NULL, 0};
    RunOutcome admitted = {0};
    bray_runtime_outgoing_admission(&reserved, &admitted);

    if (admitted.state != 0)
        return 33;

    bray_runtime_outgoing_discharge(&reserved);

    // Free pool capacity remains reusable until shutdown, which must reclaim it without allocating.
    unsigned rollback_allocations = atomic_load(&allocation_attempts);
    atomic_store(&reject_allocations, 1);
    atomic_store(&reenter_deallocation, 1);

    if (shutdown_product() != 1 ||
        atomic_load(&allocation_attempts) != rollback_allocations ||
        atomic_load(&live_allocations) != initial_live_allocations ||
        deallocation_reentries != 1 ||
        deallocation_reentry_status != 0)
        return 33;

    atomic_store(&reject_allocations, 0);

    atomic_store(&reject_key_creation, 0);

    int partial_status = check_partial_host_formation(2);

    if (partial_status != 0)
    {
        return partial_status;
    }

    partial_status = check_partial_host_formation(3);

    if (partial_status != 0)
    {
        return partial_status;
    }

#endif

    atomic_store(&reject_allocations, 1);

    if (bray_runtime_thread_attachment_enter() != 4 || bray_runtime_current_native_thread_identity() != 0)
        return 23;

    atomic_store(&reject_allocations, 0);
    atomic_store(&reenter_allocation, 1);
#if defined(_WIN32) || defined(__linux__)
    atomic_store(&reenter_key_creation, 1);
#endif
    unsigned startup_allocations = atomic_load(&allocation_attempts);
    size_t startup_bytes = atomic_load(&allocated_bytes);

    if (bray_runtime_thread_attachment_enter() != 0)
        return 29;

    printf(
        "bootstrap startup: allocations=%u bytes=%zu\n",
        atomic_load(&allocation_attempts) - startup_allocations,
        atomic_load(&allocated_bytes) - startup_bytes
    );

#if defined(_WIN32) || defined(__linux__)
    if (atomic_load(&recursive_key_status) != 4)
        return 34;
#endif

    // The only allocation of the first attachment belongs to the host that is still forming.
    if (atomic_load(&recursive_attachment_status) != 4)
        return 34;

    unsigned empty_exit_allocations = atomic_load(&allocation_attempts);
    atomic_store(&reject_allocations, 1);

    if (bray_runtime_thread_attachment_leave() != 0 ||
        bray_runtime_current_native_thread_identity() != 0 ||
        atomic_load(&allocation_attempts) != empty_exit_allocations)
        return 30;

    atomic_store(&reject_allocations, 0);

    if (bray_runtime_thread_attachment_enter() != 0)
        return 31;

    uint64_t registered_owner_identity = bray_runtime_current_native_thread_identity();
    unsigned registration_allocations = atomic_load(&allocation_attempts);

    // A native cleanup callback cannot unwind into the runtime, so registering it
    // admits no report capacity. It succeeds while allocation is rejected.
    atomic_store(&reject_allocations, 1);
    uint32_t registration = bray_runtime_thread_attachment_cleanup(registered_cleanup);

    if (registration != 0 ||
        atomic_load(&allocation_attempts) != registration_allocations ||
        bray_runtime_current_native_thread_identity() != registered_owner_identity ||
        bray_runtime_thread_attachment_leave() != 0 ||
        bray_runtime_current_native_thread_identity() != 0 ||
        atomic_load(&registered_cleanup_calls) != 1 ||
        atomic_load(&attachment_cleanup_calls) != 0)
    {
        fprintf(stderr, "cleanup registration changed allocation or attachment state: status=%u\n", registration);
        return 32;
    }

    atomic_store(&reject_allocations, 0);
    atomic_store(&reenter_allocation, 1);

    // An allocation can attach its thread once the host has formed.
    CleanupBundle growth = {1024, NULL, 0};
    RunOutcome grown = {0};
    bray_runtime_outgoing_admission(&growth, &grown);

    if (grown.state != 0 || atomic_load(&reenter_allocation) != 0)
        return 34;

    bray_runtime_outgoing_discharge(&growth);

    int status = attach_with_cleanup();

    if (status != 0)
        return status;

    if (atomic_load(&recursive_attachment_status) != 0 ||
        atomic_load(&recursive_attachment_leave_status) != 0 ||
        bray_runtime_thread_attachment_mark_main() != 0 ||
        bray_runtime_main_native_thread_identity() != previous_attachment ||
        bray_runtime_thread_attachment_leave() != 0 ||
        bray_runtime_current_native_thread_identity() != previous_attachment)
        return 24;

    unsigned before = atomic_load(&allocation_attempts);
    atomic_store(&reject_allocations, 1);

    for (unsigned lookup = 0; lookup < 1000; ++lookup)
    {
        if (bray_runtime_current_native_thread_identity() != previous_attachment)
            return 25;
    }

    if (before != atomic_load(&allocation_attempts) ||
        bray_runtime_thread_attachment_leave() != 1 ||
        bray_runtime_current_native_thread_identity() != 0 ||
        bray_runtime_main_native_thread_identity() != 0 ||
        atomic_load(&attachment_cleanup_calls) != 1)
        return 26;

    atomic_store(&reject_allocations, 0);

    status = 0;

#ifdef _WIN32
    HANDLE thread = CreateThread(NULL, 0, attached_native_thread, &status, 0, NULL);

    if (thread == NULL || WaitForSingleObject(thread, INFINITE) != WAIT_OBJECT_0)
        return 27;

    CloseHandle(thread);
#else
    pthread_t thread;

    if (pthread_create(&thread, NULL, attached_native_thread, &status) != 0 || pthread_join(thread, NULL) != 0)
        return 27;
#endif

    if (status != 0 ||
        atomic_load(&attachment_cleanup_calls) != 2 ||
        atomic_load(&attachment_cleanup_failures) != 0 ||
        before != atomic_load(&allocation_attempts))
    {
        fprintf(
            stderr,
            "native attachment exit failed: status=%d cleanups=%u failures=%u allocations=%u->%u\n",
            status,
            atomic_load(&attachment_cleanup_calls),
            atomic_load(&attachment_cleanup_failures),
            before,
            atomic_load(&allocation_attempts)
        );

        return 28;
    }

    return 0;
}

enum
{
    concurrent_threads = 8
};

static atomic_uint concurrent_ready;
static atomic_bool concurrent_release;

typedef struct ConcurrentAttachment
{
    uint64_t identity;
    int status;
} ConcurrentAttachment;

#ifdef _WIN32
static DWORD WINAPI concurrent_attachment(void* context)
#else
static void* concurrent_attachment(void* context)
#endif
{
    ConcurrentAttachment* attachment = context;

#ifdef _WIN32
    attachment_native_thread = GetCurrentThreadId();
#else
    attachment_native_thread = pthread_self();
#endif

    attachment->status = bray_runtime_thread_attachment_enter();
    attachment->identity = bray_runtime_current_native_thread_identity();
    cleanup_attachment = attachment->identity;

    if (attachment->status == 0)
        attachment->status = bray_runtime_thread_attachment_cleanup(attachment_cleanup);

    atomic_fetch_add_explicit(&concurrent_ready, 1, memory_order_release);

    while (!atomic_load_explicit(&concurrent_release, memory_order_acquire))
    {
#ifdef _WIN32
        Sleep(0);
#else
        sched_yield();
#endif
    }

    if (bray_runtime_current_native_thread_identity() != attachment->identity)
        attachment->status = 1;

    return 0;
}

static int check_concurrent_attachments(void)
{
    ConcurrentAttachment attachments[concurrent_threads] = {0};
    unsigned before = atomic_load(&attachment_cleanup_calls);

#ifdef _WIN32
    HANDLE threads[concurrent_threads];
#else
    pthread_t threads[concurrent_threads];
#endif

    for (unsigned index = 0; index < concurrent_threads; ++index)
    {
#ifdef _WIN32
        threads[index] = CreateThread(NULL, 0, concurrent_attachment, &attachments[index], 0, NULL);

        if (threads[index] == NULL)
            return 36;
#else
        if (pthread_create(&threads[index], NULL, concurrent_attachment, &attachments[index]) != 0)
            return 36;
#endif
    }

    while (atomic_load_explicit(&concurrent_ready, memory_order_acquire) != concurrent_threads)
    {
#ifdef _WIN32
        Sleep(0);
#else
        sched_yield();
#endif
    }

    int status = shutdown_product() == 4 ? 0 : 37;

    for (unsigned index = 0; index < concurrent_threads; ++index)
    {
        if (attachments[index].status != 0 || attachments[index].identity == 0)
            status = 38;

        for (unsigned other = 0; other < index; ++other)
        {
            if (attachments[index].identity == attachments[other].identity)
                status = 39;
        }
    }

    atomic_store_explicit(&concurrent_release, 1, memory_order_release);

    for (unsigned index = 0; index < concurrent_threads; ++index)
    {
#ifdef _WIN32
        if (WaitForSingleObject(threads[index], INFINITE) != WAIT_OBJECT_0)
            status = 40;

        CloseHandle(threads[index]);
#else
        if (pthread_join(threads[index], NULL) != 0)
            status = 40;
#endif

        if (attachments[index].status != 0)
            status = 38;
    }

    if (atomic_load(&attachment_cleanup_calls) != before + concurrent_threads ||
        atomic_load(&attachment_cleanup_failures) != 0)
        status = 41;

    return status;
}

static int check_pool_retirement(void)
{
    if (bray_runtime_initialization() != 0)
        return 42;

    RunOutcome outcome = {0};

    bray_runtime_outgoing_admission(&(CleanupBundle){1, NULL, 0}, &outcome);

    if (outcome.state != 0)
        return 43;

    uintptr_t record = bray_runtime_outgoing_activation(NULL, NULL);
    unsigned before = atomic_load(&allocation_attempts);

    atomic_store(&reject_allocations, 1);

    if (shutdown_product() != 4)
        return 44;

    bray_runtime_outgoing_retirement(record, NULL, &outcome);
    bray_runtime_outgoing_discharge(&(CleanupBundle){1, NULL, 0});

    uint32_t shutdown_status = shutdown_product();
    unsigned after = atomic_load(&allocation_attempts);
    unsigned live = atomic_load(&live_allocations);

    if (shutdown_status != 1 || after != before || live != 0)
    {
        fprintf(
            stderr,
            "pool shutdown: status=%u allocation_attempts=%u expected_attempts=%u live=%u\n",
            shutdown_status,
            after,
            before,
            live
        );
        return 45;
    }

    atomic_store(&reject_allocations, 0);

    // A new epoch must allocate a usable pool after the previous one released its backing.
    if (bray_runtime_initialization() != 0)
        return 46;

    bray_runtime_outgoing_admission(&(CleanupBundle){1, NULL, 0}, &outcome);

    if (outcome.state != 0)
        return 47;

    record = bray_runtime_outgoing_activation(NULL, NULL);
    bray_runtime_outgoing_retirement(record, NULL, &outcome);
    bray_runtime_outgoing_discharge(&(CleanupBundle){1, NULL, 0});

    if (shutdown_product() != 0 || atomic_load(&live_allocations) != 0)
        return 48;

    return 0;
}

typedef struct
{
    unsigned char identity[32];
    uintptr_t bytes;
    uintptr_t alignment;
} CleanupShape;

typedef struct
{
    uintptr_t domain;
    uintptr_t shape;
    uintptr_t slot;
    uint64_t epoch;
    uintptr_t address;
} CleanupLease;

extern uint32_t bray_runtime_cleanup_storage_release(CleanupLease*);

static int check_cleanup_bundle(void)
{
    unsigned admission_attempts = atomic_load(&allocation_attempts);
    size_t admission_bytes = atomic_load(&allocated_bytes);

    CleanupShape shapes[2] = {{{3}, 65537, 4096}, {{3}, 65537, 4096}};
    CleanupBundle bundle = {2, shapes, 2};
    RunOutcome outcome = {0};

    bray_runtime_outgoing_admission(&bundle, &outcome);

    if (outcome.state != 0)
        return 68;

    printf(
        "cleanup bundle: allocations=%u bytes=%zu payload_bytes=%zu alignment=%zu\n",
        atomic_load(&allocation_attempts) - admission_attempts,
        atomic_load(&allocated_bytes) - admission_bytes,
        2 * shapes[0].bytes,
        shapes[0].alignment
    );

    atomic_store(&reject_allocations, 1);
    unsigned attempts = atomic_load(&allocation_attempts);

    CleanupLease first = {0};

    uintptr_t record = bray_runtime_outgoing_activation(&shapes[0], &first);
    unsigned char* bytes = (unsigned char*)first.address;

    bytes[0] = 11;
    bytes[65536] = 17;

    bray_runtime_outgoing_discharge(&bundle);

    // Storage in use stays with its owner when the bundle is reserved again.
    CleanupBundle single = {1, shapes, 1};
    CleanupLease other = {0};

    bray_runtime_outgoing_admission(&single, &outcome);

    uintptr_t other_record = bray_runtime_outgoing_activation(&shapes[0], &other);

    if (outcome.state != 0 || other.address == first.address || other.address % shapes[0].alignment != 0)
        return 69;

    bray_runtime_outgoing_retirement(other_record, &other, &outcome);
    bray_runtime_outgoing_discharge(&single);

    if (bytes[0] != 11 || bytes[65536] != 17)
        return 70;

    bray_runtime_outgoing_retirement(record, &first, &outcome);

    if (bray_runtime_cleanup_storage_release(&first) != 3 || atomic_load(&allocation_attempts) != attempts)
        return 71;

    bray_runtime_outgoing_admission(&bundle, &outcome);

    if (outcome.state != 0)
        return 73;

    bray_runtime_outgoing_discharge(&bundle);

    if (bray_runtime_cleanup_storage_release(&first) != 3 || atomic_load(&allocation_attempts) != attempts)
        return 74;

    CleanupShape invalid[2] = {shapes[0], {{4}, 64, 3}};
    CleanupBundle rejected = {2, invalid, 2};

    bray_runtime_outgoing_admission(&rejected, &outcome);

    if (outcome.state != 2 || outcome.report.cause != 4)
        return 72;

    outcome = (RunOutcome){0};
    bray_runtime_outgoing_admission(&bundle, &outcome);

    if (outcome.state != 0)
        return 75;

    bray_runtime_outgoing_discharge(&bundle);
    atomic_store(&reject_allocations, 0);

    return 0;
}

static void check_product_teardown(void);
static void check_thread_product_teardown(void);
static void check_shutdown_during_product_admission(void);

int main(void)
{
    allocation_callback = before_allocation;
    release_callback = before_release;

    int attachment_status = check_primitive_attachment();

    if (attachment_status != 0)
        return attachment_status;

    int control_status = check_execution_control();

    if (control_status != 0)
        return control_status;

    int control_retirement = check_control_storage_retirement();

    if (control_retirement != 0)
        return control_retirement;

    int concurrent_status = check_concurrent_attachments();

    if (concurrent_status != 0)
        return concurrent_status;

#if defined(_WIN32) || defined(__linux__)
    unsigned destruction_before = atomic_load(&key_destruction_attempts);

    atomic_store(&reject_key_destruction, 1);

    if (shutdown_product() != 4 ||
        atomic_load(&key_destruction_attempts) != destruction_before + 3 ||
        atomic_load(&live_keys) != 3 ||
        bray_runtime_thread_attachment_enter() != 0 ||
        bray_runtime_current_native_thread_identity() == 0 ||
        bray_runtime_thread_attachment_leave() != 0)
        return 34;

    atomic_store(&reject_key_destruction, 0);

    // The failed attempt restored the formed product, so a complete retry succeeds.
    uint32_t retried_shutdown = shutdown_product();

    if (retried_shutdown != 0 ||
        atomic_load(&key_destruction_attempts) != destruction_before + 6 ||
        atomic_load(&live_keys) != 0)
    {
        fprintf(
            stderr,
            "retried shutdown did not release thread keys: status=%u attempts=%u live=%u\n",
            retried_shutdown,
            atomic_load(&key_destruction_attempts) - destruction_before,
            atomic_load(&live_keys)
        );

        return 35;
    }
#endif

    // Host formation is idempotent. Execution infrastructure starts with its first root.
    uint32_t initialized = bray_runtime_initialization();
    uint32_t repeated = bray_runtime_initialization();

    if (initialized != 0 || repeated != 0)
    {
        fprintf(stderr, "runtime reinitialization failed: first=%u repeated=%u\n", initialized, repeated);
        return 1;
    }

    int numeric_status = check_numeric_runtime();

    if (numeric_status != 0)
        return numeric_status;

    int stream_status = stream_without_allocation();

    if (stream_status != 0)
        return stream_status;

    int allocation_status = consume_after_allocator_failure();

    if (allocation_status != 0)
        return allocation_status;

    int nested_report_status = release_nested_reports();

    if (nested_report_status != 0)
        return nested_report_status;

    PanicReport pending = panic_report();

    if (shutdown_product() != 4)
        return 2;

    if (bray_runtime_panic_reporting(&pending) != 0)
        return 3;

    PanicReport handled = panic_report();

    if (bray_runtime_panic_report_destruction(&handled) != 0)
        return 4;

    // The refused attempt left the product formed. Its next shutdown completes, and
    // a further shutdown finds no formed product.
    if (shutdown_product() != 0 || shutdown_product() != 1)
        return 5;

    if (bray_runtime_initialization() != 0 || shutdown_product() != 0)
        return 6;

    int retirement_status = check_pool_retirement();

    if (retirement_status != 0)
        return retirement_status;

    if (bray_runtime_initialization() != 0)
        return 76;

    int bundle_status = check_cleanup_bundle();

    if (bundle_status != 0)
        return bundle_status;

    check_product_teardown();
    check_thread_product_teardown();

    if (shutdown_product() != 0 || atomic_load(&live_allocations) != 0)
        return 77;

    check_shutdown_during_product_admission();

#if defined(_WIN32) || defined(__linux__)
    if (atomic_load(&live_keys) != 0)
        return 36;
#endif

    return 0;
}
