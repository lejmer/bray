// Calls back into Bray from a genuine C frame.
void bray_native_entry_call(void (*callback)(void))
{
    callback();
}
