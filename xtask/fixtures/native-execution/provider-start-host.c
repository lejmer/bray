#if !defined(_WIN32)
#define _POSIX_C_SOURCE 200809L
#endif

#include <assert.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "provider-host.h"

#if defined(_WIN32)
#include <direct.h>
#include <windows.h>
#else
#include <fcntl.h>
#include <pthread.h>
#include <unistd.h>
#endif

enum
{
    ENTRY_THREADS = 4,
    LOADS = 32
};

typedef size_t (*text_length)(void);

typedef struct
{
    text_length directory;
    atomic_uint* waiting;
    size_t length;
} entry_context;

typedef struct
{
    provider_host_owner owner;
    provider_handle handle;
    text_length directory;
    text_length value;
    text_length finds_marker;
} loaded_image;

static char start_directory[4096];
static size_t root_length;

static void move_to(const char* directory)
{
#if defined(_WIN32)
    assert(_chdir(directory) == 0);
#else
    assert(chdir(directory) == 0);
#endif
}

static size_t current_directory(char* text, size_t capacity)
{
#if defined(_WIN32)
    assert(_getcwd(text, (int)capacity) != NULL);
#else
    assert(getcwd(text, capacity) != NULL);
#endif

    return strlen(text);
}

static void set_value(const char* value)
{
#if defined(_WIN32)
    assert(SetEnvironmentVariableA("BRAY_PROVIDER_START", value));
#else
    assert(setenv("BRAY_PROVIDER_START", value, 1) == 0);
#endif
}

// Returns the next free descriptor, which shows whether an image kept one.
static int free_descriptor(void)
{
#if defined(_WIN32)
    return 0;
#else
    int descriptor = open("/", O_RDONLY);

    assert(descriptor >= 0 && close(descriptor) == 0);

    return descriptor;
#endif
}

static void load(loaded_image* image, const char* path)
{
    void* library = provider_host_open(path);

    assert(library != NULL);

    const product_host_descriptor* descriptor =
        (const product_host_descriptor*)provider_host_symbol(library, "bray_linked_product_host");

    assert(descriptor != NULL && descriptor->provider != NULL && descriptor->provider->start != NULL);

    image->directory = (text_length)provider_host_symbol(library, "bray_provider_start_directory_length");
    image->value = (text_length)provider_host_symbol(library, "bray_provider_start_value_length");
    image->finds_marker = (text_length)provider_host_symbol(library, "bray_provider_start_finds_marker");
    assert(image->directory != NULL && image->value != NULL && image->finds_marker != NULL);

    image->owner.library = library;
    image->owner.descriptor = (uintptr_t)descriptor;
    image->owner.closes = 0;
    image->owner.observe = NULL;
    atomic_init(&image->owner.references, 1);

    provider_binding binding =
        {1, 1, &provider_host_domain, {(uintptr_t)&image->owner, &provider_host_callbacks}, NULL, 0};
    provider_observation formed = {0};

    assert(descriptor->provider->form((uintptr_t)descriptor, &binding, &formed) == 0);
    assert(formed.observation.status == 0);
    image->handle = formed.handle;
}

static void unload(loaded_image* image)
{
    provider_observation closed = {0};
    provider_retirement retired = {0};

    assert(provider_host_domain.control(image->handle.descriptor, image->handle.epoch, 5, &closed) == 0);
    provider_host_release((uintptr_t)&image->owner);

    if (image->owner.closes == 0)
    {
        assert(provider_host_domain.retire(image->handle.descriptor, image->handle.epoch, &retired) == 0);
        assert(retired.observation.status == 0);
        retired.provider.callbacks->release(retired.provider.context);
    }

    assert(image->owner.closes == 1);
}

#if defined(_WIN32)
static DWORD WINAPI enter(LPVOID value)
#else
static void* enter(void* value)
#endif
{
    entry_context* context = (entry_context*)value;

    atomic_fetch_sub(context->waiting, 1);

    while (atomic_load(context->waiting) != 0)
    {
    }

    context->length = context->directory();

    return 0;
}

// Several threads make the first entry while the process moves. All of them get the directory of one moment.
static size_t enter_together(const loaded_image* image)
{
    atomic_uint waiting = ATOMIC_VAR_INIT(ENTRY_THREADS + 1);
    entry_context contexts[ENTRY_THREADS];

#if defined(_WIN32)
    HANDLE threads[ENTRY_THREADS];
#else
    pthread_t threads[ENTRY_THREADS];
#endif

    for (unsigned index = 0; index < ENTRY_THREADS; index += 1)
    {
        contexts[index] = (entry_context){image->directory, &waiting, 0};

#if defined(_WIN32)
        threads[index] = CreateThread(NULL, 0, enter, &contexts[index], 0, NULL);
        assert(threads[index] != NULL);
#else
        assert(pthread_create(&threads[index], NULL, enter, &contexts[index]) == 0);
#endif
    }

    atomic_fetch_sub(&waiting, 1);

    while (atomic_load(&waiting) != 0)
    {
    }

    for (unsigned move = 0; move < 64; move += 1)
    {
        move_to("/");
        move_to(start_directory);
    }

    for (unsigned index = 0; index < ENTRY_THREADS; index += 1)
    {
#if defined(_WIN32)
        assert(WaitForSingleObject(threads[index], INFINITE) == WAIT_OBJECT_0);
        CloseHandle(threads[index]);
#else
        assert(pthread_join(threads[index], NULL) == 0);
#endif
    }

    for (unsigned index = 1; index < ENTRY_THREADS; index += 1)
    {
        assert(contexts[index].length == contexts[0].length);
    }

    return contexts[0].length;
}

static void verify_first_entry(const char* first_path, const char* second_path)
{
    loaded_image first, second;
    size_t start_length = strlen(start_directory);

    set_value("start");
    load(&first, first_path);
    load(&second, second_path);

    // Only the entry forms the snapshot. Loading and binding the image doesn't.
    set_value("entered");
    assert(first.directory() == start_length);

    move_to("/");
    set_value("changed again");

    // The first image keeps its snapshot, and the second one gets its own at its first entry.
    assert(first.value() == strlen("entered") && first.directory() == start_length);
    assert(second.value() == strlen("changed again") && second.directory() == root_length);

    move_to(start_directory);
    assert(second.directory() == root_length);

    unload(&first);
    assert(second.directory() == root_length);
    unload(&second);
}

int main(int count, char** arguments)
{
    char root[4096];

    assert(count == 3);
    assert(current_directory(start_directory, sizeof(start_directory)) != 0);
    move_to("/");
    root_length = current_directory(root, sizeof(root));
    move_to(start_directory);
    assert(strlen(start_directory) != root_length);

    FILE* marker = fopen("provider-start-marker", "w");

    assert(marker != NULL && fclose(marker) == 0);
    provider_host_initialize();

    // The first load can keep descriptors for the whole process.
    verify_first_entry(arguments[1], arguments[2]);

    int descriptor = free_descriptor();

    verify_first_entry(arguments[1], arguments[2]);

    for (unsigned index = 0; index < LOADS; index += 1)
    {
        loaded_image image;

        load(&image, arguments[1]);

        size_t length = enter_together(&image);

        assert(length == strlen(start_directory) || length == root_length);
        assert(image.directory() == length);

        // Relative paths use the directory that the text names.
        assert(image.finds_marker() == (length != root_length));
        unload(&image);
    }

    assert(free_descriptor() == descriptor);
    puts("provider start: one snapshot for each loaded image");

    return 0;
}
