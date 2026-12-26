#include <stdlib.h>

#if defined(__linux__)
#include <assert.h>
#include <dirent.h>
#include <stddef.h>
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

// The number of threads in this process, or zero where the fixture has no way to count them.
unsigned bray_native_threads_count(void)
{
    unsigned threads = 0;

#if defined(__linux__)
    DIR* directory = opendir("/proc/self/task");

    assert(directory != NULL);

    for (struct dirent* entry = readdir(directory); entry != NULL; entry = readdir(directory))
    {
        threads += entry->d_name[0] != '.';
    }

    assert(closedir(directory) == 0);
#endif

    return threads;
}

// Ends the process from inside the program, as any native library can.
void bray_native_exit(int status)
{
    exit(status);
}
