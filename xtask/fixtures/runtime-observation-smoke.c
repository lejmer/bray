#include <stddef.h>
#include <stdatomic.h>
#include <stdbool.h>
#include <stdint.h>
#include <string.h>

// macOS has no <threads.h>.
#ifdef _WIN32
#include <windows.h>
#else
#include <pthread.h>
#include <sched.h>
#endif

#define CONCURRENT_THREAD_COUNT 32
#define CONCURRENT_RECORDS_PER_THREAD 256

extern void bray_runtime_memory_observation_begin(void);
extern void bray_runtime_memory_allocation_observation(size_t bytes);
extern void bray_runtime_memory_copy_observation(size_t bytes);
extern void bray_runtime_performance_interval_begin(void);
extern void bray_runtime_performance_interval_end(void);

static void yield_thread(void)
{
#ifdef _WIN32
    SwitchToThread();
#else
    sched_yield();
#endif
}

struct concurrent_observation_state
{
    atomic_uint* ready;
    atomic_bool* start;
    size_t value;
};

#ifdef _WIN32
static DWORD WINAPI observe_concurrent_allocations(void* context)
#else
static void* observe_concurrent_allocations(void* context)
#endif
{
    struct concurrent_observation_state* state = context;
    size_t record = 0;

    atomic_fetch_add_explicit(state->ready, 1, memory_order_release);

    while (!atomic_load_explicit(state->start, memory_order_acquire))
    {
        yield_thread();
    }

    while (record < CONCURRENT_RECORDS_PER_THREAD)
    {
        yield_thread();
        bray_runtime_memory_allocation_observation(state->value);
        ++record;
    }

    return 0;
}

int main(int argc, char** argv)
{
    if (argc != 2)
    {
        return 2;
    }

    if (strcmp(argv[1], "empty") == 0)
    {
        bray_runtime_memory_observation_begin();
        return 0;
    }

    if (strcmp(argv[1], "records") == 0)
    {
        bray_runtime_memory_allocation_observation(3);
        bray_runtime_memory_copy_observation(5);
        bray_runtime_performance_interval_begin();
        bray_runtime_performance_interval_end();

        return 0;
    }

    if (strcmp(argv[1], "concurrent-first-hooks") == 0)
    {
        atomic_uint ready = 0;
        atomic_bool start = false;
#ifdef _WIN32
        HANDLE threads[CONCURRENT_THREAD_COUNT];
#else
        pthread_t threads[CONCURRENT_THREAD_COUNT];
#endif
        struct concurrent_observation_state states[CONCURRENT_THREAD_COUNT];
        size_t index = 0;

        while (index < CONCURRENT_THREAD_COUNT)
        {
            states[index].ready = &ready;
            states[index].start = &start;
            states[index].value = index + 1;

#ifdef _WIN32
            threads[index] = CreateThread(NULL, 0, observe_concurrent_allocations, &states[index], 0, NULL);
            bool started = threads[index] != NULL;
#else
            bool started = pthread_create(&threads[index], NULL, observe_concurrent_allocations, &states[index]) == 0;
#endif

            if (!started)
            {
                return 3;
            }

            ++index;
        }

        while (atomic_load_explicit(&ready, memory_order_acquire) != CONCURRENT_THREAD_COUNT)
        {
            yield_thread();
        }

        atomic_store_explicit(&start, true, memory_order_release);
        index = 0;

        while (index < CONCURRENT_THREAD_COUNT)
        {
#ifdef _WIN32
            bool joined = WaitForSingleObject(threads[index], INFINITE) == WAIT_OBJECT_0 && CloseHandle(threads[index]);
#else
            bool joined = pthread_join(threads[index], NULL) == 0;
#endif

            if (!joined)
            {
                return 4;
            }

            ++index;
        }

        return 0;
    }

    if (strcmp(argv[1], "invalid-interval") == 0)
    {
        bray_runtime_memory_observation_begin();
        bray_runtime_performance_interval_end();

        return 0;
    }

    if (strcmp(argv[1], "repeated-begin") == 0)
    {
        bray_runtime_memory_observation_begin();
        bray_runtime_performance_interval_begin();
        bray_runtime_performance_interval_begin();

        return 0;
    }

    if (strcmp(argv[1], "repeated-interval") == 0)
    {
        bray_runtime_performance_interval_begin();
        bray_runtime_performance_interval_end();
        bray_runtime_performance_interval_begin();

        return 0;
    }

    if (strcmp(argv[1], "record-cap") == 0)
    {
        uint64_t record = 0;

        bray_runtime_memory_observation_begin();

        while (record <= UINT64_C(1000000))
        {
            bray_runtime_memory_allocation_observation(1);
            ++record;
        }

        return 0;
    }

    return 2;
}
