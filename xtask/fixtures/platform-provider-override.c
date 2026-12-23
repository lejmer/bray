#include <stdint.h>
#include <string.h>

typedef struct
{
    const uint8_t* address;
    uint64_t length;
    uint64_t terminated;
} Path;
typedef struct
{
    uint32_t access;
    uint32_t creation;
    uint64_t reserved;
} Options;
typedef struct
{
    uint32_t category;
    uint32_t reserved;
    int64_t native_code;
} Status;
typedef struct
{
    uint32_t kind;
    uint32_t present;
    uint64_t bytes;
    int64_t modified_seconds;
    uint32_t modified_nanoseconds;
    uint32_t reserved;
} Metadata;
typedef struct
{
    uint32_t tag;
    uint32_t reserved;
    int64_t payload;
} ExitStatus;

_Static_assert(sizeof(Path) == 24, "path ABI layout");
_Static_assert(sizeof(Options) == 16, "file options ABI layout");
_Static_assert(sizeof(Metadata) == 32, "metadata ABI layout");
_Static_assert(sizeof(Status) == 16, "status ABI layout");
_Static_assert(sizeof(ExitStatus) == 16, "exit status ABI layout");

static unsigned file_close_calls;
static unsigned directory_close_calls;
static unsigned directory_phase;

static Status success(void)
{
    return (Status){0, 0, 0};
}

static Status invalid(void)
{
    return (Status){5, 0, 0};
}

static int terminated_path(Path path)
{
    if (!path.address || !path.length || path.terminated != 1 || path.address[path.length] != 0)
        return 0;

#ifdef _WIN32
    if (path.address[path.length + 1] != 0 || (uintptr_t)path.address % 2 != 0)
        return 0;
#endif

    return 1;
}

Status bray_platform_file_open(Path path, Options options, uint64_t* opened)
{
    (void)options;

    if (!terminated_path(path) || !opened)
        return invalid();

    if (path.address[0] == 'b')
    {
        *opened = 0;

        return (Status){0, 1, 0};
    }

    *opened = path.address[0] == 'c' ? 0x2222 : 0x1111;
    file_close_calls = 0;

    return success();
}

Status bray_platform_file_close(uint64_t handle)
{
    if (handle != 0x1111 && handle != 0x2222)
        return invalid();

    file_close_calls++;

    return handle == 0x1111 ? success() : (Status){6, 0, 0};
}

Status bray_platform_file_metadata(uint64_t handle, Metadata* output)
{
    if (handle != 0x1111 || !output)
        return invalid();

    *output = (Metadata){0, 1, 123, -5, 9, 0};

    return success();
}

Status bray_platform_path_metadata(Path path, Metadata* output)
{
    if (!terminated_path(path) || !output)
        return invalid();

    if (path.address[0] == 'f')
    {
        *output = (Metadata){0, 0, file_close_calls, 0, 0, 0};

        return success();
    }

    if (path.address[0] == 'd')
    {
        *output = (Metadata){0, 0, directory_close_calls, 0, 0, 0};

        return success();
    }

    if (path.address[0] != 'p')
        return invalid();

    *output = (Metadata){1, 0, 77, 0, 0, 0};

    return success();
}

Status bray_platform_file_read(uint64_t handle, uint8_t* destination, uint64_t length, uint64_t* transferred)
{
    if (handle != 0x1111 || !transferred || (length && !destination))
        return invalid();

    *transferred = length ? 1 : 0;

    if (length)
        destination[0] = 81;

    return success();
}

Status bray_platform_file_write(uint64_t handle, const uint8_t* source, uint64_t length, uint64_t* transferred)
{
    if (handle != 0x1111 || !transferred || (length && !source))
        return invalid();

    *transferred = length;

    return success();
}

Status bray_platform_file_sync(uint64_t handle)
{
    return handle == 0x1111 ? success() : invalid();
}

Status bray_platform_file_seek(uint64_t handle, uint64_t offset, uint32_t origin, uint64_t* position)
{
    (void)origin;

    if (handle != 0x1111 || !position)
        return invalid();

    *position = offset;

    return success();
}

Status bray_platform_directory_open(Path path, uint64_t* opened)
{
    if (!terminated_path(path) ||
        !opened ||
        (path.address[0] != 'v' && path.address[0] != 'd' && path.address[0] != 'm' && path.address[0] != 'e'))
        return invalid();

    *opened = path.address[0] == 'd' ? 0x4444
        : path.address[0] == 'm'     ? 0x5555
        : path.address[0] == 'e'     ? 0x6666
                                     : 0x3333;
    directory_phase = 0;
    directory_close_calls = 0;

    return success();
}

Status bray_platform_directory_next(
    uint64_t handle,
    uint8_t* destination,
    uint64_t capacity,
    uint64_t* length,
    uint32_t* present,
    Metadata* output
)
{
    if (!length || !present || !output)
        return invalid();

    if (handle == 0x5555)
    {
        *length = 0;
        *present = 3;

        return success();
    }

    if (handle != 0x3333)
        return invalid();

    if (directory_phase)
    {
        *length = 0;
        *present = 0;

        return success();
    }

#ifdef _WIN32
    const uint64_t needed = 2200;
#else
    const uint64_t needed = 1100;
#endif

    *length = needed;

    if (capacity < needed)
    {
        *present = 2;

        return success();
    }

    if (!destination)
        return invalid();

#ifdef _WIN32
    for (uint64_t index = 0; index < needed; index += 2)
    {
        destination[index] = 'x';
        destination[index + 1] = 0;
    }
#else
    memset(destination, 'x', (size_t)needed);
#endif

    *output = (Metadata){0, 0, 99, 0, 0, 0};
    *present = 1;
    directory_phase = 1;

    return success();
}

Status bray_platform_directory_close(uint64_t handle)
{
    if (handle != 0x3333 && handle != 0x4444 && handle != 0x5555 && handle != 0x6666)
        return invalid();

    directory_close_calls++;

    // The directory is gone after an error too, so a second close of the same handle is a defect.
    if (handle == 0x4444 || handle == 0x6666)
        return (Status){6, 0, 0};

    return success();
}

// The operations on libraries, pipes and children that the fixture counts. The Bray source has the same numbers.
enum
{
    LIBRARY_CLOSE,
    PIPE_CLOSE,
    CHILD_WAIT,
    CHILD_TERMINATE,
    CHILD_REAP,
    CHILD_DISPOSE,
    RESOURCE_OPERATIONS
};

static uint32_t resource_calls[RESOURCE_OPERATIONS];

void resource_calls_reset(void)
{
    memset(resource_calls, 0, sizeof(resource_calls));
}

uint32_t resource_call_count(uint32_t operation)
{
    return resource_calls[operation];
}

// Every odd handle belongs to a resource whose operations fail.
static Status resource_call(uint32_t operation, uint64_t handle)
{
    resource_calls[operation]++;

    if (handle % 2 != 0)
        return (Status){6, 0, 0};

    return success();
}

Status bray_platform_dynamic_library_open_system(uint32_t identity, uint32_t policy, uint64_t* opened)
{
    (void)identity;

    *opened = policy == 0 ? 0x9000 : 0x9001;

    return success();
}

Status bray_platform_dynamic_library_close(uint64_t handle)
{
    return resource_call(LIBRARY_CLOSE, handle);
}

Status bray_platform_process_pipe_close(uint64_t handle)
{
    return resource_call(PIPE_CLOSE, handle);
}

Status bray_platform_child_wait(uint64_t child, uint32_t* terminal, ExitStatus* status)
{
    Status result = resource_call(CHILD_WAIT, child);

    if (result.category != 0)
        return result;

    *terminal = 1;
    *status = (ExitStatus){0, 0, 7};

    return result;
}

Status bray_platform_child_terminate(uint64_t child, uint32_t mode)
{
    (void)mode;

    return resource_call(CHILD_TERMINATE, child);
}

Status bray_platform_child_reap(uint64_t child, ExitStatus* status)
{
    (void)status;

    return resource_call(CHILD_REAP, child);
}

Status bray_platform_child_dispose(uint64_t child)
{
    return resource_call(CHILD_DISPOSE, child);
}

static uint32_t output_writes;
static uint32_t output_flushes;
static uint32_t output_length;
static uint32_t output_fail_write;
static uint32_t output_fail_flush;
static uint8_t output_bytes[64];

void output_reset(uint32_t fail_write, uint32_t fail_flush)
{
    output_writes = 0;
    output_flushes = 0;
    output_length = 0;
    output_fail_write = fail_write;
    output_fail_flush = fail_flush;
}

uint32_t output_write_count(void)
{
    return output_writes;
}
uint32_t output_flush_count(void)
{
    return output_flushes;
}
uint32_t output_byte_count(void)
{
    return output_length;
}
uint8_t output_byte(uint32_t index)
{
    return output_bytes[index];
}

Status bray_platform_standard_output_write(const uint8_t* source, uint64_t length, uint64_t* transferred)
{
    output_writes++;
    *transferred = 0;

    if (output_writes == output_fail_write)
        return (Status){7, 0, 123};

    if (length > 0)
    {
        if (output_length == sizeof(output_bytes))
            return invalid();

        output_bytes[output_length++] = source[0];
        *transferred = 1;
    }

    return success();
}

Status bray_platform_standard_output_flush(void)
{
    output_flushes++;

    if (output_fail_flush)
        return (Status){7, 0, 123};

    return success();
}
