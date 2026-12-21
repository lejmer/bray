// Runs the threads of a Bray program one at a time, in an order that depends only on a seed.
// The program calls this controller before every atomic operation, and instead of the system
// when it waits, notifies, spins, or manages threads.

#define _GNU_SOURCE

#include <stdarg.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#if defined(_WIN32)
#include <windows.h>

typedef HANDLE NativeThread;
typedef CONDITION_VARIABLE Gate;
#define THREAD_RESULT DWORD WINAPI

static SRWLOCK turn_lock = SRWLOCK_INIT;

static void lock_turn(void)
{
    AcquireSRWLockExclusive(&turn_lock);
}
static void unlock_turn(void)
{
    ReleaseSRWLockExclusive(&turn_lock);
}
static void create_gate(Gate* gate)
{
    InitializeConditionVariable(gate);
}
static void open_gate(Gate* gate)
{
    WakeConditionVariable(gate);
}
static void wait_at_gate(Gate* gate)
{
    SleepConditionVariableSRW(gate, &turn_lock, INFINITE, 0);
}
static void join_native(NativeThread thread)
{
    WaitForSingleObject(thread, INFINITE);
}

static NativeThread create_native(DWORD(WINAPI* entry)(void*), void* context)
{
    return CreateThread(NULL, 0, entry, context, 0, NULL);
}
#else
#include <pthread.h>
#include <unistd.h>

typedef pthread_t NativeThread;
typedef pthread_cond_t Gate;
#define THREAD_RESULT void*

static pthread_mutex_t turn_lock = PTHREAD_MUTEX_INITIALIZER;

static void lock_turn(void)
{
    pthread_mutex_lock(&turn_lock);
}
static void unlock_turn(void)
{
    pthread_mutex_unlock(&turn_lock);
}
static void create_gate(Gate* gate)
{
    pthread_cond_init(gate, NULL);
}
static void open_gate(Gate* gate)
{
    pthread_cond_signal(gate);
}
static void wait_at_gate(Gate* gate)
{
    pthread_cond_wait(gate, &turn_lock);
}
static void join_native(NativeThread thread)
{
    pthread_join(thread, NULL);
}

static NativeThread create_native(void* (*entry)(void*), void* context)
{
    pthread_t thread;

    if (pthread_create(&thread, NULL, entry, context) != 0)
    {
        abort();
    }

    return thread;
}
#endif

enum
{
    MAXIMUM_THREADS = 64,
    MAXIMUM_STEPS = 2000000
};

typedef struct
{
    Gate gate;
    // The address that the thread waits on, or null when it can run.
    const void* address;
    int has_timeout;
    int pauses_at_spin;
    int finished;
#if defined(_WIN32)
    unsigned(__stdcall* entry)(void*);
#else
    void* (*entry)(void*);
#endif
    void* context;
} Thread;

static Thread threads[MAXIMUM_THREADS];
static int thread_count;
static int current;
static _Thread_local int self;
static uint64_t seed;
static uint64_t random_state;
static uint64_t steps;

static uint64_t next_random(void)
{
    random_state ^= random_state << 13;
    random_state ^= random_state >> 7;
    random_state ^= random_state << 17;

    return random_state;
}

static void fail(const char* reason)
{
    fprintf(stderr, "%s at step %llu\n", reason, (unsigned long long)steps);
    fflush(stderr);
    _Exit(97);
}

// The Windows C runtime deprecates getenv in favor of _dupenv_s, which other C libraries lack.
static uint64_t seed_from_environment(void)
{
#if defined(_WIN32)
    char* text = NULL;
    size_t length = 0;
    uint64_t value = 0;

    if (_dupenv_s(&text, &length, "BRAY_THREAD_SEED") == 0 && text != NULL)
        value = strtoull(text, NULL, 10);

    free(text);
    return value;
#else
    const char* text = getenv("BRAY_THREAD_SEED");

    return text == NULL ? 0 : strtoull(text, NULL, 10);
#endif
}

static void start(void)
{
    seed = seed_from_environment();
    random_state = (seed + 1) * 0x9E3779B97F4A7C15u;
    create_gate(&threads[0].gate);
    thread_count = 1;
}

static void wait_for_turn(void)
{
    lock_turn();

    while (current != self)
    {
        wait_at_gate(&threads[self].gate);
    }

    unlock_turn();
}

static void give_turn(int next)
{
    lock_turn();
    current = next;
    open_gate(&threads[next].gate);
    unlock_turn();
}

// A timed wait ends only when nothing else can run, so the clock never affects the order.
static int choose(void)
{
    int candidates[MAXIMUM_THREADS];

    for (int timed = 0; timed < 2; timed++)
    {
        int count = 0;

        for (int index = 0; index < thread_count; index++)
        {
            Thread* thread = &threads[index];

            if (!thread->finished && (thread->address == NULL || (timed && thread->has_timeout)))
            {
                candidates[count++] = index;
            }
        }

        if (count != 0)
        {
            int next = candidates[next_random() % count];

            threads[next].address = NULL;

            return next;
        }
    }

    fail("every thread is waiting");

    return 0;
}

static void change_thread(void)
{
    int next = choose();

    if (next != self)
    {
        give_turn(next);
        wait_for_turn();
    }
}

void bray_thread_step(void)
{
    if (thread_count == 0)
    {
        start();
    }

    if (++steps > MAXIMUM_STEPS)
    {
        fail("the program makes no progress");
    }

    // Each seed selects how often threads change, from every other step to every 2048 steps.
    if (next_random() % (2u << seed % 11) == 0)
    {
        change_thread();
    }
}

static void wait_on(const void* address, int has_timeout)
{
    threads[self].address = address;
    threads[self].has_timeout = has_timeout;
    change_thread();
}

// While this is set, the calling thread loses its processor when it spins, until nothing else
// can run.
void bray_thread_pause_at_spin(int enabled)
{
    threads[self].pauses_at_spin = enabled;
}

void bray_thread_spin(void)
{
    bray_thread_step();

    if (threads[self].pauses_at_spin)
    {
        wait_on(&threads[self].pauses_at_spin, 1);
    }
    else
    {
        change_thread();
    }
}

static void wait_for_value(const void* address, const void* expected, size_t size, int has_timeout)
{
    bray_thread_step();

    if (memcmp(address, expected, size) == 0)
    {
        wait_on(address, has_timeout);
    }
}

static void notify(const void* address, int all)
{
    bray_thread_step();

    for (int index = 0; index < thread_count; index++)
    {
        if (threads[index].address == address)
        {
            threads[index].address = NULL;

            if (!all)
            {
                break;
            }
        }
    }
}

static THREAD_RESULT run_thread(void* context)
{
    self = (int)(intptr_t)context;
    wait_for_turn();
    threads[self].entry(threads[self].context);

    return 0;
}

// The thread keeps its turn until the system has ended it, including its thread-local cleanup.
static THREAD_RESULT supervise_thread(void* context)
{
    int index = (int)(intptr_t)context;

    join_native(create_native(run_thread, context));
    threads[index].finished = 1;

    for (int waiting = 0; waiting < thread_count; waiting++)
    {
        if (threads[waiting].address == &threads[index])
        {
            threads[waiting].address = NULL;
        }
    }

    give_turn(choose());

    return 0;
}

static Thread* create_thread(void* context)
{
    bray_thread_step();

    if (thread_count == MAXIMUM_THREADS)
    {
        fail("the program starts too many threads");
    }

    Thread* thread = &threads[thread_count++];

    create_gate(&thread->gate);
    thread->context = context;

    return thread;
}

static void supervise(Thread* thread)
{
    NativeThread supervisor = create_native(supervise_thread, (void*)(thread - threads));

#if defined(_WIN32)
    CloseHandle(supervisor);
#else
    pthread_detach(supervisor);
#endif
}

static void join_thread(Thread* thread)
{
    bray_thread_step();

    if (!thread->finished)
    {
        wait_on(thread, 0);
    }
}

#if defined(_WIN32)
BOOL WINAPI bray_thread_WaitOnAddress(void* address, void* expected, SIZE_T size, DWORD timeout)
{
    wait_for_value(address, expected, size, timeout != INFINITE);

    return TRUE;
}

void WINAPI bray_thread_WakeByAddressAll(void* address)
{
    notify(address, 1);
}
void WINAPI bray_thread_WakeByAddressSingle(void* address)
{
    notify(address, 0);
}

// The program receives its own handle for a thread, so that it can close it at any time.
static HANDLE handles[MAXIMUM_THREADS];

uintptr_t bray_thread__beginthreadex(
    void* security,
    unsigned stack,
    unsigned(__stdcall* entry)(void*),
    void* context,
    unsigned flags,
    unsigned* id
)
{
    Thread* thread = create_thread(context);
    HANDLE handle = CreateEventW(NULL, TRUE, FALSE, NULL);

    thread->entry = entry;
    handles[thread - threads] = handle;
    supervise(thread);

    return (uintptr_t)handle;
}

DWORD WINAPI bray_thread_WaitForSingleObject(HANDLE handle, DWORD timeout)
{
    // The system can reuse a closed handle, so the newest thread owns it.
    for (int index = thread_count - 1; index > 0; index--)
    {
        if (handles[index] == handle)
        {
            join_thread(&threads[index]);

            return WAIT_OBJECT_0;
        }
    }

    return WaitForSingleObject(handle, timeout);
}
#else
int bray_thread_pthread_create(pthread_t* identity, const void* attributes, void* (*entry)(void*), void* context)
{
    Thread* thread = create_thread(context);

    thread->entry = entry;
    *identity = (pthread_t)thread;
    supervise(thread);

    return 0;
}

int bray_thread_pthread_join(pthread_t identity, void** result)
{
    join_thread((Thread*)identity);

    return 0;
}

int bray_thread_pthread_detach(pthread_t identity)
{
    return 0;
}
#endif

#if defined(__linux__)
#include <linux/futex.h>
#include <sys/syscall.h>

long bray_thread_syscall(long number, ...)
{
    long arguments[6];
    va_list list;

    va_start(list, number);

    for (int index = 0; index < 6; index++)
    {
        arguments[index] = va_arg(list, long);
    }

    va_end(list);

    if (number != SYS_futex)
    {
        return syscall(number, arguments[0], arguments[1], arguments[2], arguments[3], arguments[4], arguments[5]);
    }

    if ((int)arguments[1] == FUTEX_WAIT_PRIVATE)
    {
        uint32_t expected = (uint32_t)arguments[2];

        wait_for_value((const void*)arguments[0], &expected, sizeof expected, arguments[3] != 0);
    }
    else
    {
        notify((const void*)arguments[0], (int)arguments[2] != 1);
    }

    return 0;
}
#elif defined(__APPLE__)
int bray_thread_os_sync_wait_on_address(void* address, uint64_t expected, size_t size, uint32_t flags)
{
    wait_for_value(address, &expected, size, 0);

    return 0;
}

int bray_thread_os_sync_wait_on_address_with_timeout(
    void* address,
    uint64_t expected,
    size_t size,
    uint32_t flags,
    uint32_t clock,
    uint64_t timeout
)
{
    wait_for_value(address, &expected, size, 1);

    return 0;
}

int bray_thread_os_sync_wake_by_address_any(void* address, size_t size, uint32_t flags)
{
    notify(address, 0);

    return 0;
}

int bray_thread_os_sync_wake_by_address_all(void* address, size_t size, uint32_t flags)
{
    notify(address, 1);

    return 0;
}
#endif
