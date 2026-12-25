#if defined(__linux__)
#include <assert.h>
#include <sys/resource.h>
#endif

// Calls back into Bray from a genuine C frame.
void bray_native_entry_call(void (*callback)(void))
{
    callback();
}

// Leaves no address space for the stack of another thread. Only Linux can refuse threads this way.
void bray_native_threads_refuse(unsigned refused)
{
#if defined(__linux__)
    struct rlimit limit;

    assert(getrlimit(RLIMIT_AS, &limit) == 0);
    limit.rlim_cur = refused ? 1 : limit.rlim_max;
    assert(setrlimit(RLIMIT_AS, &limit) == 0);
#else
    (void)refused;
#endif
}
