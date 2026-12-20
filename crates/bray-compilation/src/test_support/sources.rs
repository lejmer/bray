/// A trusted caller of a callee that uses `foreign_call`. The caller does not inherit the capability.
pub(crate) const TRUSTED_CALLER_OF_FOREIGN_CALL_SOURCE: &str = r#"
trusted module app;

trusted func outer()
{
    inner();
}

trusted func inner()
    uses(foreign_call) {}
"#;

/// An async callable that requires same-thread execution.
pub(crate) const SAME_THREAD_ASYNC_REQUIREMENT_SOURCE: &str = r#"
module app;

async func wait()
    requires(same_thread_execution()) {}
"#;

/// Two callables with indistinguishable arms in one overload family.
pub(crate) const INDISTINGUISHABLE_OVERLOAD_ARMS_SOURCE: &str = r#"
module app;

func first(pos value: bool) {}

func second(pos value: bool) {}

overload choose =
{
    first,
    second,
}
"#;

/// A valid platform service implementation. It satisfies the closed `StandardOutputFlush` ABI shape
/// as the trusted C function `app.flush`.
pub(crate) const PLATFORM_FLUSH_IMPLEMENTATION_SOURCE: &str = r#"
trusted module app;

@layout(c)
internal struct PlatformStatus
{
    category: u32;
    reserved: u32;
    native_code: i64;
}

@abi(c)
trusted internal func flush() -> PlatformStatus
{
    return
    {
        category = 0,
        reserved = 0,
        native_code = 0
    };
}
"#;

pub(crate) fn finite_iterator_source(step: &str) -> String {
    format!(
        r#"
                module api;

                struct Items
                {{
                    count: u32;
                }}

                struct Cursor
                {{
                    mut remaining: u32;
                }}

                impl ItemsIterable = &Items(Iterable)
                {{
                    type Element = bool;
                    type Cursor = api.Cursor;

                    const consume func iterate() -> api.Cursor
                    {{
                        return api.Cursor {{ remaining = self.count }};
                    }}
                }}

                impl CursorIterator = Cursor(Iterator)
                {{
                    type Element = bool;

                    const mut func next() -> bool?
                    {{
                        if self.remaining == 0
                        {{
                            return none;
                        }}

                        {step}
                    }}
                }}

                impl CursorFinite = Cursor(FiniteIterator)
                {{
                }}

                predicate every(value: Items) = all(&value);

                func root(pos value: Items)
                    requires(every(value = value))
                {{
                }}
                "#
    )
}

/// Provider declarations for address fields that keep independent origins. The caller supplies the
/// module header.
pub(crate) const FIELD_ORIGIN_ADDRESS_DECLARATIONS: &str = r#"
using core.memory;

struct Addresses
{
    mut left: DataPointer<u32>;
    mut right: DataPointer<u32>;
}

func empty() -> Addresses
{
    return
    {
        left = core.memory.null<u32>(),
        right = core.memory.null<u32>()
    };
}

trusted func set(pos values: &mut Addresses, pos left: &u32, pos right: &u32)
    ensures(
        trusted core.memory.valid_read<u32>(pointer = values.left, count = 1),
        trusted core.memory.valid_read<u32>(pointer = values.right, count = 1)
    )
{
    values.left = core.memory.address_of<u32>(left);
    values.right = core.memory.address_of<u32>(right);
}

func observe(pos pointer: DataPointer<u32>)
    requires(trusted core.memory.valid_read<u32>(pointer = pointer, count = 1)) {}

impl Addresses
{
    trusted mut func set(pos left: &u32, pos right: &u32)
        ensures(
            trusted core.memory.valid_read<u32>(pointer = self.left, count = 1),
            trusted core.memory.valid_read<u32>(pointer = self.right, count = 1)
        )
    {
        set(&mut self, left, right);
    }
}

trusted func produce(pos left: &u32, pos right: &u32) -> Addresses
    ensures(
        trusted core.memory.valid_read<u32>(pointer = result.left, count = 1),
        trusted core.memory.valid_read<u32>(pointer = result.right, count = 1)
    )
{
    return
    {
        left = core.memory.address_of<u32>(left),
        right = core.memory.address_of<u32>(right)
    };
}

trusted func copy_owned(pos values: &mut Addresses, pos sources: Addresses)
    requires(
        trusted core.memory.valid_read<u32>(pointer = sources.left, count = 1),
        trusted core.memory.valid_read<u32>(pointer = sources.right, count = 1)
    )
    ensures(
        trusted core.memory.valid_read<u32>(pointer = values.left, count = 1),
        trusted core.memory.valid_read<u32>(pointer = values.right, count = 1)
    )
{
    values.left = sources.left;
    values.right = sources.right;
}

trusted func copy_borrowed(pos values: &mut Addresses, pos sources: &Addresses)
    requires(
        trusted core.memory.valid_read<u32>(pointer = sources.left, count = 1),
        trusted core.memory.valid_read<u32>(pointer = sources.right, count = 1)
    )
    ensures(
        trusted core.memory.valid_read<u32>(pointer = values.left, count = 1),
        trusted core.memory.valid_read<u32>(pointer = values.right, count = 1)
    )
{
    values.left = sources.left;
    values.right = sources.right;
}

trusted func copy_from(pos sources: &Addresses) -> Addresses
    requires(
        trusted core.memory.valid_read<u32>(pointer = sources.left, count = 1),
        trusted core.memory.valid_read<u32>(pointer = sources.right, count = 1)
    )
    ensures(
        trusted core.memory.valid_read<u32>(pointer = result.left, count = 1),
        trusted core.memory.valid_read<u32>(pointer = result.right, count = 1)
    )
{
    return
    {
        left = sources.left,
        right = sources.right
    };
}

trusted func derive_owned(pos values: &mut Addresses, pos sources: Addresses)
    requires(
        trusted core.memory.valid_read<u32>(pointer = sources.left, count = 1),
        trusted core.memory.valid_read<u32>(pointer = sources.right, count = 1)
    )
    ensures(
        trusted core.memory.valid_read<u32>(pointer = values.left, count = 1),
        trusted core.memory.valid_read<u32>(pointer = values.right, count = 1)
    )
{
    values.left = core.memory.offset<u32>(sources.left, elements = 0);
    values.right = core.memory.offset<u32>(sources.right, elements = 0);
}

trusted func derive_borrowed(pos values: &mut Addresses, pos sources: &Addresses)
    requires(
        trusted core.memory.valid_read<u32>(pointer = sources.left, count = 1),
        trusted core.memory.valid_read<u32>(pointer = sources.right, count = 1)
    )
    ensures(
        trusted core.memory.valid_read<u32>(pointer = values.left, count = 1),
        trusted core.memory.valid_read<u32>(pointer = values.right, count = 1)
    )
{
    values.left = core.memory.offset<u32>(sources.left, elements = 0);
    values.right = core.memory.offset<u32>(sources.right, elements = 0);
}
"#;

/// Provider declarations for address sources that are mutated and transferred. The caller supplies
/// the module header.
pub(crate) const MUTATED_ADDRESS_SOURCE_DECLARATIONS: &str = r#"
using core.memory;

struct Addresses
{
    mut pointer: DataPointer<u32>;
}

func empty() -> Addresses
{
    return
    {
        pointer = core.memory.null<u32>()
    };
}

trusted func produce(pos payload: &u32) -> Addresses
    ensures(trusted core.memory.valid_read<u32>(pointer = result.pointer, count = 1))
{
    return
    {
        pointer = core.memory.address_of<u32>(payload)
    };
}

trusted func transfer(pos destination: &mut Addresses, pos source: &mut Addresses)
    requires(trusted core.memory.valid_read<u32>(pointer = source.pointer, count = 1))
    ensures(trusted core.memory.valid_read<u32>(pointer = destination.pointer, count = 1))
{
    destination.pointer = source.pointer;
    source.pointer = core.memory.null<u32>();
}

trusted func take(pos source: &mut Addresses) -> Addresses
    requires(trusted core.memory.valid_read<u32>(pointer = source.pointer, count = 1))
    ensures(trusted core.memory.valid_read<u32>(pointer = result.pointer, count = 1))
{
    let pointer = source.pointer;

    source.pointer = core.memory.null<u32>();

    return
    {
        pointer = pointer
    };
}

func observe(pos pointer: DataPointer<u32>)
    requires(trusted core.memory.valid_read<u32>(pointer = pointer, count = 1)) {}

impl Addresses
{
    trusted mut func take() -> Addresses
        requires(trusted core.memory.valid_read<u32>(pointer = self.pointer, count = 1))
        ensures(trusted core.memory.valid_read<u32>(pointer = result.pointer, count = 1))
    {
        return take(&mut self);
    }

    trusted mut func receive(pos source: &mut Addresses)
        requires(trusted core.memory.valid_read<u32>(pointer = source.pointer, count = 1))
        ensures(trusted core.memory.valid_read<u32>(pointer = self.pointer, count = 1))
    {
        transfer(&mut self, source);
    }
}
"#;
