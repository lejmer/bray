#ifdef __linux__
#define _GNU_SOURCE
#endif

#include <stdatomic.h>
#include <stddef.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

#if defined(__APPLE__)
#include <malloc/malloc.h>
#elif defined(__linux__) && defined(__GLIBC__)
#include <dlfcn.h>
#include <link.h>

// Bray's Linux native targets use glibc. Bypass our symbols without a dlsym
// initialization path that could itself free memory and reenter us.
extern void* __libc_malloc(size_t bytes);
extern void __libc_free(void* memory);
extern void* __libc_realloc(void* memory, size_t bytes);
#elif !defined(_WIN32)
#error Unsupported allocation probe host
#endif

static atomic_bool reject_allocations;
static atomic_uint allocation_attempts;
static atomic_uint live_allocations;
static atomic_size_t allocated_bytes;
static atomic_size_t retained_bytes;
static void (*allocation_callback)(void);
static void (*release_callback)(void);
static atomic_bool cleanup_observed;
static unsigned shutdown_allocation_attempts;

typedef struct ReportAllocation
{
    struct ReportAllocation* next;
    void* memory;
    size_t bytes;
} ReportAllocation;

static ReportAllocation* report_allocations;
static atomic_flag allocation_lock = ATOMIC_FLAG_INIT;

static void lock_allocations(void)
{
    while (atomic_flag_test_and_set_explicit(&allocation_lock, memory_order_acquire))
    {
    }
}

static void unlock_allocations(void)
{
    atomic_flag_clear_explicit(&allocation_lock, memory_order_release);
}

static void* allocate_heap_memory(size_t bytes)
{
#ifdef _WIN32
    return malloc(bytes);
#elif defined(__APPLE__)
    return malloc_zone_malloc(malloc_default_zone(), bytes);
#else
    return __libc_malloc(bytes);
#endif
}

static void free_heap_memory(void* memory)
{
#ifdef _WIN32
    free(memory);
#elif defined(__APPLE__)
    // Calling the zone API bypasses the interposed free entry point on Darwin.
    malloc_zone_free(malloc_zone_from_ptr(memory), memory);
#else
    __libc_free(memory);
#endif
}

// Resizes memory that the probe didn't allocate. Such memory exists only where the C library itself
// calls the replaced entry point.
static void* resize_heap_memory(void* memory, size_t bytes, size_t alignment)
{
#ifdef _WIN32
    // The probe provides every aligned allocation on Windows.
    (void)memory;
    (void)bytes;
    (void)alignment;
    abort();
#elif defined(__APPLE__)
    (void)alignment;
    malloc_zone_t* zone = memory == NULL ? malloc_default_zone() : malloc_zone_from_ptr(memory);
    return malloc_zone_realloc(zone, memory, bytes);
#else
    (void)alignment;
    return __libc_realloc(memory, bytes);
#endif
}

uint32_t bray_allocation_probe_begin(void)
{
    unsigned attempts = atomic_load(&allocation_attempts);
    atomic_store(&reject_allocations, 1);

    return attempts;
}

uint32_t bray_allocation_probe_end(uint32_t before)
{
    atomic_store(&reject_allocations, 0);
    return atomic_load(&allocation_attempts) - before;
}

// Tells a program how many report records to hold before it starts its child.
uint32_t bray_allocation_probe_held_records(void)
{
    const char* records = getenv("BRAY_ALLOCATION_PROBE_HELD_RECORDS");

    return records != NULL ? (uint32_t)strtoul(records, NULL, 10) : 0;
}

void bray_allocation_probe_snapshot(unsigned* attempts, unsigned* live, size_t* bytes, size_t* retained)
{
    *attempts = atomic_load(&allocation_attempts);
    *live = atomic_load(&live_allocations);
    *bytes = atomic_load(&allocated_bytes);
    *retained = atomic_load(&retained_bytes);
}

// Observe destruction independently after the product has drained its report sink.
static void verify_cleanup_observed(void)
{
    if (!atomic_load(&cleanup_observed))
        abort();
}

void bray_allocation_probe_expect_cleanup(void)
{
    if (atexit(verify_cleanup_observed) != 0)
        abort();
}

void bray_allocation_probe_observe_cleanup(void)
{
    if (atomic_exchange(&cleanup_observed, 1))
        abort();
}

static void verify_shutdown_without_allocation(void)
{
    if (!atomic_load(&reject_allocations) ||
        atomic_load(&allocation_attempts) != shutdown_allocation_attempts ||
        atomic_load(&live_allocations) != 0)
        abort();
}

void bray_allocation_probe_expect_shutdown(void)
{
    shutdown_allocation_attempts = atomic_load(&allocation_attempts);

    if (atexit(verify_shutdown_without_allocation) != 0)
        abort();

    atomic_store(&reject_allocations, 1);
}

// The Windows C runtime deprecates getenv in favor of _dupenv_s, which the other targets' C
// libraries lack.
static int read_environment(const char* name, unsigned* number)
{
#ifdef _WIN32
    char* value = NULL;
    size_t length = 0;
    int defined = _dupenv_s(&value, &length, name) == 0 && value != NULL;

    *number = defined ? (unsigned)atoi(value) : 0;
    free(value);
    return defined;
#else
    const char* value = getenv(name);

    *number = value != NULL ? (unsigned)atoi(value) : 0;
    return value != NULL;
#endif
}

static int environment_defines(const char* name)
{
    unsigned number;

    return read_environment(name, &number);
}

static void verify_nothing_live(void)
{
    if (atomic_load(&live_allocations) != 0)
        abort();
}

// Two variables refuse memory before a product can call the probe. BRAY_ALLOCATION_PROBE_REJECT
// names the first attempt to refuse along with every later one, and BRAY_ALLOCATION_PROBE_REJECT_ONE
// names a single attempt. The count starts at one. Such a product must also release all its memory.
static int environment_rejects(unsigned attempt)
{
    static unsigned first;
    static unsigned only;

    // The first attempt happens before the product starts another thread.
    if (attempt == 1)
    {
        read_environment("BRAY_ALLOCATION_PROBE_REJECT", &first);
        read_environment("BRAY_ALLOCATION_PROBE_REJECT_ONE", &only);

        if ((first != 0 || only != 0) && atexit(verify_nothing_live) != 0)
            abort();
    }

    return (first != 0 && attempt >= first) || attempt == only;
}

static void* allocate_report_memory(size_t bytes, size_t alignment)
{
    unsigned attempt = atomic_fetch_add(&allocation_attempts, 1) + 1;

    if (allocation_callback != NULL)
        allocation_callback();

    if (environment_rejects(attempt) || atomic_load(&reject_allocations))
        return NULL;

    if (alignment == 0 || (alignment & (alignment - 1)) != 0)
        abort();

    if (alignment - 1 > SIZE_MAX - sizeof(ReportAllocation) ||
        bytes > SIZE_MAX - sizeof(ReportAllocation) - (alignment - 1))
        return NULL;

    ReportAllocation* allocation = allocate_heap_memory(sizeof(*allocation) + alignment - 1 + bytes);

    if (allocation != NULL)
    {
        uintptr_t start = (uintptr_t)(allocation + 1);
        allocation->memory = (void*)((start + alignment - 1) & ~(uintptr_t)(alignment - 1));
        allocation->bytes = bytes;

        lock_allocations();
        allocation->next = report_allocations;
        report_allocations = allocation;
        atomic_fetch_add(&live_allocations, 1);
        atomic_fetch_add(&allocated_bytes, bytes);
        atomic_fetch_add(&retained_bytes, bytes);
        unlock_allocations();
    }

    return allocation == NULL ? NULL : allocation->memory;
}

static void release_report_memory(void* memory)
{
    if (memory == NULL)
        return;

    // Look up ownership instead of reading a header before an arbitrary libc
    // pointer. Remove it before callbacks, which may allocate or release again.
    lock_allocations();
    ReportAllocation** cursor = &report_allocations;

    while (*cursor != NULL && (*cursor)->memory != memory)
        cursor = &(*cursor)->next;

    ReportAllocation* allocation = *cursor;

    if (allocation != NULL)
    {
        *cursor = allocation->next;
        atomic_fetch_sub(&live_allocations, 1);
        atomic_fetch_sub(&retained_bytes, allocation->bytes);
    }

    unlock_allocations();

    if (allocation != NULL)
    {
        if (release_callback != NULL)
            release_callback();

        free_heap_memory(allocation);
    }
    else
    {
        free_heap_memory(memory);
    }
}

// Always moves the memory, so a program that keeps using the old address fails.
static void* resize_report_memory(void* memory, size_t bytes, size_t alignment)
{
    if (memory == NULL)
        return allocate_report_memory(bytes, alignment);

    lock_allocations();
    const ReportAllocation* allocation = report_allocations;

    while (allocation != NULL && allocation->memory != memory)
        allocation = allocation->next;

    size_t kept = allocation == NULL ? 0 : allocation->bytes;
    unlock_allocations();

    if (allocation == NULL)
        return resize_heap_memory(memory, bytes, alignment);

    void* resized = allocate_report_memory(bytes, alignment);

    if (resized != NULL)
    {
        memcpy(resized, memory, kept < bytes ? kept : bytes);
        release_report_memory(memory);
    }

    return resized;
}

#ifdef _WIN32
void* _aligned_malloc(size_t bytes, size_t alignment)
{
    return allocate_report_memory(bytes, alignment);
}

void* _aligned_realloc(void* memory, size_t bytes, size_t alignment)
{
    return resize_report_memory(memory, bytes, alignment);
}

void _aligned_free(void* memory)
{
    release_report_memory(memory);
}
#else
// The C library aligns every allocation to 16 bytes on the supported targets.
#define ORDINARY_ALIGNMENT 16

// Tells whether the C library or its loader allocates for itself.
static int is_library_caller(void* caller)
{
#ifdef __APPLE__
    // Libraries on Darwin don't reach the replaced entry point.
    (void)caller;
    return 0;
#else
    struct dl_find_object object;

    if (_dl_find_object(caller, &object) != 0)
        return 0;

    const char* name = object.dlfo_link_map->l_name;

    return strstr(name, "/libc.so.") != NULL || strstr(name, "/ld-linux") != NULL;
#endif
}

void* malloc(size_t bytes)
{
    if (is_library_caller(__builtin_return_address(0)))
        return allocate_heap_memory(bytes);

    return allocate_report_memory(bytes, ORDINARY_ALIGNMENT);
}

void* aligned_alloc(size_t alignment, size_t bytes)
{
    return allocate_report_memory(bytes, alignment);
}

void* realloc(void* memory, size_t bytes)
{
    return resize_report_memory(memory, bytes, ORDINARY_ALIGNMENT);
}

void free(void* memory)
{
    release_report_memory(memory);
}
#endif
