#if !defined(_WIN32)
#define _POSIX_C_SOURCE 200809L
#endif

#if defined(_WIN32)
#include <windows.h>
#else
#include <fcntl.h>
#include <stdlib.h>
#include <sys/resource.h>
#include <unistd.h>
#endif

// Moves the process to the root directory and changes its environment, as any native library can.
unsigned bray_process_state_change(void)
{
#if defined(_WIN32)
    return SetCurrentDirectoryW(L"\\") && SetEnvironmentVariableW(L"BRAY_PROCESS_START", L"changed");
#else
    // The number of a closed standard stream stays free.
    if (getenv("BRAY_PROCESS_START_CLOSE_INPUT") != NULL && fcntl(0, F_GETFD) != -1)
    {
        return 0;
    }

    return chdir("/") == 0 && setenv("BRAY_PROCESS_START", "changed", 1) == 0;
#endif
}

// Returns whether the program started without any descriptor for its directory.
unsigned bray_process_descriptors_restricted(void)
{
#if defined(_WIN32)
    return 0;
#else
    return getenv("BRAY_PROCESS_START_NO_DESCRIPTORS") != NULL;
#endif
}

#if !defined(_WIN32)
// Runs before the entry of the program. The loader needs descriptors itself, so the parent can't set these limits.
__attribute__((constructor)) static void restrict_descriptors(void)
{
    if (getenv("BRAY_PROCESS_START_CLOSE_INPUT") != NULL)
    {
        close(0);
    }

    if (bray_process_descriptors_restricted())
    {
        const struct rlimit limit = {0, 0};

        if (setrlimit(RLIMIT_NOFILE, &limit) != 0)
        {
            abort();
        }
    }
}
#endif
