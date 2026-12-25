// Creates, keeps and passes back structs that Bray finalizes.
#include <stdint.h>

typedef struct
{
    int32_t value;
} Session;

typedef struct
{
    Session first;
    Session second;
} Pair;

typedef struct
{
    uint32_t tag;
    Session held;
} Choice;

typedef struct
{
    int32_t value;
} Handle;

static Session kept;

Session bray_foreign_session_make(int32_t value)
{
    Session session = {value};

    return session;
}

void bray_foreign_session_keep(Session session)
{
    kept = session;
}

Session bray_foreign_session_release(void)
{
    return kept;
}

Pair bray_foreign_pair_swap(Pair pair)
{
    Pair swapped = {pair.second, pair.first};

    return swapped;
}

Choice bray_foreign_choice_make(uint32_t tag, int32_t value)
{
    Choice choice = {tag, {value}};

    return choice;
}

Choice bray_foreign_choice_pass(Choice choice)
{
    return choice;
}

Session bray_foreign_session_call(Session (*callback)(Session), Session session)
{
    return callback(session);
}

// Bray never owned this value before the callback gets it.
void bray_foreign_session_give(void (*callback)(Session), int32_t value)
{
    Session session = {value};

    callback(session);
}

Handle bray_foreign_handle_call(Handle (*callback)(Handle), int32_t value)
{
    Handle handle = {value};

    return callback(handle);
}
