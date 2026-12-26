#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "provider-host.h"

#if defined(_WIN32)
#include <windows.h>
#else
#include <dlfcn.h>
#endif

extern uint32_t bray_runtime_provider_domain_access(provider_domain*);

provider_domain provider_host_domain;

const provider_callbacks provider_host_callbacks =
    {provider_host_retain, provider_host_release, provider_host_references};

#if defined(_WIN32)
// Windows binds each image's CRT imports directly instead of interposing the
// host's definitions. Bind the provider's aligned allocator imports to the
// host's allocation probe so it observes and denies provider allocations as
// it does on other targets.
static void bind_allocation_probe(HMODULE library)
{
    uint8_t* base = (uint8_t*)library;
    const IMAGE_NT_HEADERS* headers = (const IMAGE_NT_HEADERS*)(base + ((const IMAGE_DOS_HEADER*)base)->e_lfanew);
    IMAGE_DATA_DIRECTORY imports = headers->OptionalHeader.DataDirectory[IMAGE_DIRECTORY_ENTRY_IMPORT];

    if (imports.Size == 0)
        return;

    for (const IMAGE_IMPORT_DESCRIPTOR* module = (const IMAGE_IMPORT_DESCRIPTOR*)(base + imports.VirtualAddress);
         module->Name != 0;
         module += 1)
    {
        const IMAGE_THUNK_DATA* names = (const IMAGE_THUNK_DATA*)(base + module->OriginalFirstThunk);
        IMAGE_THUNK_DATA* addresses = (IMAGE_THUNK_DATA*)(base + module->FirstThunk);

        for (; names->u1.AddressOfData != 0; names += 1, addresses += 1)
        {
            if (IMAGE_SNAP_BY_ORDINAL(names->u1.Ordinal))
                continue;

            const char* name = ((const IMAGE_IMPORT_BY_NAME*)(base + names->u1.AddressOfData))->Name;
            ULONGLONG probe = 0;

            if (strcmp(name, "_aligned_malloc") == 0)
                probe = (ULONGLONG)(uintptr_t)_aligned_malloc;
            else if (strcmp(name, "_aligned_realloc") == 0)
                probe = (ULONGLONG)(uintptr_t)_aligned_realloc;
            else if (strcmp(name, "_aligned_free") == 0)
                probe = (ULONGLONG)(uintptr_t)_aligned_free;
            else
                continue;

            ULONGLONG* slot = &addresses->u1.Function;
            DWORD protection;

            if (!VirtualProtect(slot, sizeof(*slot), PAGE_READWRITE, &protection))
                abort();

            *slot = probe;

            if (!VirtualProtect(slot, sizeof(*slot), protection, &protection))
                abort();
        }
    }
}
#endif

void* provider_host_open(const char* path)
{
#if defined(_WIN32)
    HMODULE library = LoadLibraryA(path);

    if (library != NULL)
        bind_allocation_probe(library);

    return library;
#else
    void* library = dlopen(path, RTLD_NOW | RTLD_LOCAL);

    if (library == NULL)
        fprintf(stderr, "%s\n", dlerror());

    return library;
#endif
}

void* provider_host_symbol(void* library, const char* name)
{
#if defined(_WIN32)
    return (void*)GetProcAddress((HMODULE)library, name);
#else
    return dlsym(library, name);
#endif
}

void provider_host_initialize(void)
{
    if (bray_runtime_provider_domain_access(&provider_host_domain) != 0)
    {
        abort();
    }
}

void provider_host_retain(uintptr_t context)
{
    provider_host_owner* owner = (provider_host_owner*)context;
    size_t previous = atomic_fetch_add_explicit(&owner->references, 1, memory_order_acq_rel);

    if (previous == 0 || previous == SIZE_MAX)
    {
        abort();
    }
}

size_t provider_host_references(uintptr_t context)
{
    provider_host_owner* owner = (provider_host_owner*)context;

    if (owner->observe != NULL)
    {
        owner->observe(owner);
    }

    return atomic_load_explicit(&owner->references, memory_order_acquire);
}

void provider_host_release(uintptr_t context)
{
    provider_host_owner* owner = (provider_host_owner*)context;
    size_t previous = atomic_fetch_sub_explicit(&owner->references, 1, memory_order_acq_rel);

    if (previous == 0)
    {
        abort();
    }

    if (previous == 1)
    {
#if defined(_WIN32)
        if (!FreeLibrary((HMODULE)owner->library))
#else
        if (dlclose(owner->library) != 0)
#endif
        {
            abort();
        }

        owner->closes += 1;
    }
    else if (owner->descriptor != 0)
    {
        (void)provider_host_domain.notify(owner->descriptor, context, &provider_host_callbacks);
    }
}
