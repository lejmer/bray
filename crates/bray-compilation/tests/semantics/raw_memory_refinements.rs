use bray_base::NonEmptySharedStr;
use bray_compilation::{Compilation, CompilationOptions, CompilationRequest, SelectedTarget, WorkerBudget};
use bray_diagnostics::DiagnosticKind;
use bray_source::{SourceIdentity, SourceInput, SourceVersion};
use bray_symbols::{NativeLinkKind, NativeLinkRequirement, PackageIdentity, ProductKind};

#[test]
fn raw_move_from_distinct_input_preserves_nullable_heap_refinement() {
    let source = r#"trusted module std.test;
        using std.memory;
        using internal std.memory;
        callable Wake = @abi(c) trusted func(pos context: usize, pos notify: u32) -> u32 executes(total);
        struct Callback { context: usize; call: Wake; }
        struct Entry { deadline: u64; callback: Callback; }
        struct State { mut entries: std.memory.RawBuffer<Entry>?; }
        trusted func append(pos state: &mut State, pos callback: &mut Callback) -> usize
            uses(raw_memory, unchecked_init)
        {
            if let ?mut entries = state.entries
            {
                let pointer = std.memory.address_of_mut<Callback>(callback);
                let moved = trusted std.memory.read<Callback>(pointer);
                trusted std.memory.write<Callback>(pointer, { context = moved.context, call = moved.call });
                internal std.memory.initialize_spare<Entry>(
                    &mut entries,
                    { deadline = 1, callback = moved }
                );
                return entries.initialized;
            }
            return 0;
        }
        "#;

    let diagnostics = std_memory_diagnostics(source);

    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

/// Returns the errors of a module in the standard library package, checked with the standard memory sources.
pub(crate) fn std_memory_diagnostics(source: &str) -> Vec<bray_diagnostics::Diagnostic> {
    std_memory_compilation(source).check_diagnostics().errors().cloned().collect()
}

/// Loads a module into the standard library package with the standard memory sources.
pub(crate) fn std_memory_compilation(source: &str) -> Compilation {
    let sources = [
        repository_text!("standard-library/std/src/std.bray"),
        repository_text!("standard-library/std/src/memory/pointer.bray"),
        repository_text!("standard-library/std/src/memory/storage.bray"),
        repository_text!("standard-library/std/src/memory/allocation.bray"),
        repository_text!("standard-library/std/src/numeric/policy.bray"),
        repository_text!("standard-library/std/src/numeric/limits.bray"),
        repository_text!("standard-library/std/src/memory/buffer.bray"),
        repository_text!("standard-library/std/src/memory/function.bray"),
        source,
    ]
    .into_iter()
    .enumerate()
    .map(|(index, text)| {
        let identity = u32::try_from(index).expect("fixture source index fits its identity");

        SourceInput::virtual_text(
            SourceIdentity::new(identity),
            format!("memory-{index}"),
            SourceVersion::new(0),
            text,
        )
    })
    .collect();

    let request = CompilationRequest::with_options(
        PackageIdentity::try_new("std").expect("standard library package identity is valid"),
        sources,
        CompilationOptions::new(WorkerBudget::serial(), ProductKind::Library, SelectedTarget::baseline())
            .with_native_link_inputs([NativeLinkRequirement::new(
                NonEmptySharedStr::try_new("native").expect("fixture native link name is valid"),
                NativeLinkKind::Dynamic,
            )]),
    )
    .with_standard_library_source_authority();

    Compilation::load(request)
}

#[test]
fn a_buffer_keeps_its_requirement_when_the_body_writes_its_elements() {
    let source = r#"trusted module std.test;
        using std.memory;
        trusted func write<T>(pos storage: &mut std.memory.RawBuffer<(T?)>, pos value: T, index: usize)
            uses(raw_memory)
        {
            let slots: &mut [(T?)] = trusted std.memory.initialized_slice_mut<(T?)>(storage);

            assert(slots[index].is_absent(), "the slot is free");
            slots[index] = value;
        }
        trusted func write_some(pos storage: &mut std.memory.RawBuffer<u32>, pos value: u32) uses(raw_memory)
        {
            let slots: &mut [u32] = trusted std.memory.initialized_slice_mut<u32>(storage);

            if slots.length() > 0 {
                slots[0] = value;
            }
        }
        struct Table<T> { mut buckets: std.memory.RawBuffer<usize>; mut items: std.memory.RawBuffer<(T?)>; }
        trusted func occupied(pos buckets: &std.memory.RawBuffer<usize>, index: usize) -> bool uses(raw_memory)
        {
            return trusted std.memory.initialized_slice<usize>(buckets)[index] != 0;
        }
        trusted func mark<T>(pos table: &mut Table<T>, pos item: T, pos value: usize, index: usize) uses(raw_memory)
        {
            assert(!occupied(&table.buckets, index = index), "the bucket is free");
            write<T>(&mut table.items, item, index = index);

            let values: &mut [usize] = trusted std.memory.initialized_slice_mut<usize>(&mut table.buckets);

            values[index] = value;
        }
        "#;

    let diagnostics = std_memory_diagnostics(source);

    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

#[test]
fn a_borrow_anchored_to_a_guard_reaches_only_the_guarded_value() {
    let source = r#"trusted module std.test;
        using core.memory;
        struct Marker {}
        trusted predicate held(marker: &Marker);
        struct Lock<T> { value: core.memory.Guarded<T>; }
        struct Guard<T>
            requires(trusted held(&self.marker))
        {
            lock: &Lock<T>;
            marker: Marker;

            trusted func pointer() -> DataPointer<T>
                ensures(
                    trusted core.memory.valid_write<T>(pointer = result, count = 1),
                    trusted core.memory.aligned_for<T>(pointer = result),
                    trusted core.memory.initialized_as<T>(pointer = result),
                    trusted core.memory.exclusive_alias_valid<T>(pointer = result, count = 1),
                    trusted core.memory.epoch_current<T>(pointer = result, count = 1),
                    trusted core.memory.synchronized_access<T>(pointer = result, count = 1),
                    trusted core.memory.movement_stable<T>(pointer = result, count = 1),
                    trusted core.memory.finalization_pending<T>(pointer = result, count = 1),
                )
            {
                return core.memory.guarded_address<T>(&self.lock.value);
            }

            trusted mut func get() -> &mut T
                borrows(&mut self)
                uses(raw_memory, unchecked_alias)
            {
                let value = self.pointer();

                return trusted &mut value.*;
            }
        }
        struct Counter { mut count: usize; }
        trusted func bump(pos guard: &mut Guard<Counter>)
        {
            let counter = guard.get();

            counter.count += 1;
        }
        "#;

    let diagnostics = std_memory_diagnostics(source);

    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

#[test]
fn a_changed_element_of_a_buffer_keeps_what_its_type_requires_of_no_part() {
    let source = r#"trusted module std.test;
        using std.memory;
        trusted predicate ready();
        struct Provider
            requires(trusted ready())
        {
            mut residency: std.memory.RawBuffer<Residency>;
            mut observing: bool;
            mut observed: u64?;

            trusted destruct() {}
        }
        struct Residency { epoch: u32; }
        @link(name = "native")
        @symbol(name = "pin")
        extern trusted func pin(pos provider: &Provider) -> u32;
        @link(name = "native")
        @symbol(name = "residency")
        extern trusted func residency(pos provider: &Provider) -> &Residency;
        struct Row { mut key: usize; mut provider: Provider?; }
        trusted func find(pos rows: &mut std.memory.RawBuffer<Row>, pos key: usize) -> (&mut Row)?
            borrows(&mut rows.pointer.address[0..rows.initialized])
            uses(raw_memory)
        {
            let slots = trusted std.memory.initialized_slice_mut<Row>(rows);
            let count: usize = slots.length();
            let mut index: usize = 0;

            while index < count
            {
                if slots[index].key == key
                {
                    return &mut slots[index];
                }

                index += 1;
            }

            return none;
        }
        struct Host { mut rows: std.memory.RawBuffer<Row>?; }
        struct Anchor { marker: u32; }
        @link(name = "native")
        @symbol(name = "host_value")
        extern trusted func host_value(pos anchor: &mut Anchor) -> &mut Host;
        func probe(pos anchor: &mut Anchor, pos key: usize) -> u32
        {
            let host = host_value(anchor);

            if let ?mut rows = host.rows
            {
                if let ?row = find(&mut rows, key)
                {
                    if let ?mut provider = row.provider
                    {
                        if !provider.observing && (key == 0 || (residency(&provider)).epoch == 1)
                        {
                            provider.observing = true;
                            provider.observed = none;

                            let callback = pin(&provider);
                            let cell = residency(&provider);

                            return callback + cell.epoch;
                        }
                    }
                }
            }

            return 0;
        }
        "#;

    let diagnostics = std_memory_diagnostics(source);

    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

#[test]
fn a_result_lent_from_the_elements_of_a_buffer_leaves_the_buffer_alone() {
    let source = r#"trusted module std.test;
        using std.memory;
        struct Row { mut key: usize; mut count: usize; }
        trusted func find(pos rows: &mut std.memory.RawBuffer<Row>, pos key: usize) -> (&mut Row)?
            borrows(&mut rows.pointer.address[0..rows.initialized])
            uses(raw_memory)
        {
            let slots = trusted std.memory.initialized_slice_mut<Row>(rows);
            let count: usize = slots.length();
            let mut index: usize = 0;

            while index < count
            {
                if slots[index].key == key
                {
                    return &mut slots[index];
                }

                index += 1;
            }

            return none;
        }
        trusted func bump(pos rows: &mut std.memory.RawBuffer<Row>, pos key: usize) uses(raw_memory)
        {
            if let ?row = find(rows, key)
            {
                row.count += 1;
            }

            let slots = trusted std.memory.initialized_slice_mut<Row>(rows);

            if slots.length() > 0
            {
                slots[0].count = 0;
            }
        }
        "#;

    let diagnostics = std_memory_diagnostics(source);

    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

#[test]
fn a_buffer_in_an_input_keeps_its_requirement_through_a_loop_that_changes_another_field() {
    let source = r#"trusted module std.test;
        using std.memory;
        struct Tree { mut nodes: std.memory.RawBuffer<usize>; mut items: std.memory.RawBuffer<usize>; }
        trusted func node(pos tree: &Tree, index: usize) -> usize uses(raw_memory)
        {
            return trusted std.memory.initialized_slice<usize>(&tree.nodes)[index];
        }
        trusted func clear(pos items: &mut std.memory.RawBuffer<usize>, index: usize) uses(raw_memory)
        {
            let slots: &mut [usize] = trusted std.memory.initialized_slice_mut<usize>(items);

            slots[index] = 0;
        }
        func drain(pos tree: &mut Tree, count: usize) -> usize
        {
            let mut index: usize = 0;
            let mut total: usize = 0;

            while index < count
            {
                total += node(&tree.*, index = index);
                clear(&mut tree.items, index = index);

                index += 1;
            }

            return total;
        }
        trusted func grow(pos tree: &mut Tree, capacity: usize) -> Result<unit, std.memory.MemoryLayoutError>
            uses(manual_alloc, raw_memory)
        {
            let mut replacement: std.memory.RawBuffer<usize> = try std.memory.RawBuffer<usize>.with_capacity(
                capacity
            );

            {
                let destination: &mut [usize] = trusted std.memory.initialized_slice_mut<usize>(&mut replacement);
                let mut index: usize = 0;

                while index < destination.length()
                {
                    let value: usize = node(&tree.*, index = index);

                    if value != 0
                    {
                        clear(&mut tree.items, index = index);

                        destination[index] = value;
                    }

                    index += 1;
                }
            }

            trusted std.memory.raw_buffer_replace<usize>(destination = &mut tree.nodes, source = replacement);

            return Ok(unit);
        }
        "#;

    let diagnostics = std_memory_diagnostics(source);

    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

#[test]
fn a_buffer_keeps_its_requirement_when_the_body_writes_an_element_after_another_field() {
    let source = r#"trusted module std.test;
        using std.memory;
        struct Pending<T>
        {
            mut storage: T?;

            mut func take() -> T
                ensures(self.storage matches none)
            {
                let stored: T? = std.memory.take<T>(&mut self.storage);

                return match consume stored
                {
                    case ?value { yield value; }
                    case none { panic("the value is gone"); }
                };
            }
        }
        struct Ring<T>
        {
            mut storage: std.memory.RawBuffer<Uninit<T>>;
            mut length: usize;

            trusted mut func store(pos pending: &mut Pending<T>)
                ensures(pending.storage matches none)
                uses(raw_memory)
            {
                let capacity: usize = std.memory.capacity<Uninit<T>>(&self.storage);

                if self.length >= capacity
                {
                    panic("the ring is full");
                }

                let slots: &mut [Uninit<T>] = trusted std.memory.initialized_slice_mut<Uninit<T>>(&mut self.storage);
                let slot: &mut Uninit<T> = &mut slots[self.length];

                self.length += 1;

                slot.* = internal std.memory.store_without_cleanup<T>(pending.take());
            }
        }
        trusted func store<T>(pos ring: &mut Ring<T>, pos value: T) uses(raw_memory)
        {
            let capacity: usize = std.memory.capacity<Uninit<T>>(&ring.storage);

            if ring.length >= capacity
            {
                panic("the ring is full");
            }

            let slots: &mut [Uninit<T>] = trusted std.memory.initialized_slice_mut<Uninit<T>>(&mut ring.storage);
            let slot: &mut Uninit<T> = &mut slots[ring.length];

            ring.length += 1;

            slot.* = internal std.memory.store_without_cleanup<T>(value);
        }
        "#;

    let diagnostics = std_memory_diagnostics(source);

    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

#[test]
fn a_buffer_keeps_its_requirement_when_a_call_sets_how_much_is_initialized() {
    let source = r#"trusted module std.test;
        using std.memory;
        trusted func filled(capacity: usize) -> usize uses(raw_memory, unchecked_init)
        {
            let mut storage: std.memory.RawBuffer<u8> = match std.memory.RawBuffer<u8>.with_capacity(capacity)
            {
                case Ok(value) { yield value; }
                case Error(_) { return 0; }
            };

            let initialized: usize = internal std.memory.fill_spare_bytes(
                &mut storage,
                value = 0,
                count = capacity
            );

            trusted std.memory.set_initialized_count<u8>(&mut storage, count = initialized);

            let bytes: &mut [u8] = trusted std.memory.initialized_slice_mut<u8>(&mut storage);

            return bytes.length();
        }
        "#;

    let diagnostics = std_memory_diagnostics(source);

    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

#[test]
fn a_buffer_keeps_its_requirement_when_a_call_writes_its_elements_through_a_value_that_holds_them() {
    let source = r#"trusted module std.test;
        using std.memory;
        struct Holder
        {
            mut values: &mut [u32];

            mut func reset()
            {
                if self.values.length() > 0
                {
                    self.values[0] = 0;
                }
            }
        }
        trusted func reset(capacity: usize) -> std.memory.RawBuffer<u32> uses(raw_memory)
        {
            let mut entries: std.memory.RawBuffer<u32> = match std.memory.RawBuffer<u32>.with_capacity(capacity)
            {
                case Ok(value) { yield value; }
                case Error(_) { panic("no memory"); }
            };

            let mut holder: Holder = { values = trusted std.memory.initialized_slice_mut<u32>(&mut entries) };

            holder.reset();

            return entries;
        }
        "#;

    let diagnostics = std_memory_diagnostics(source);

    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

#[test]
fn a_buffer_that_a_loop_fills_keeps_its_requirement_when_a_call_writes_its_elements() {
    let source = r#"trusted module std.test;
        using std.memory;
        struct Holder
        {
            mut values: &mut [u32];

            mut func reset()
            {
                if self.values.length() > 0
                {
                    self.values[0] = 0;
                }
            }
        }
        struct Table { entries: std.memory.RawBuffer<u32>; }
        trusted func table(count: usize, sorted: bool) -> Table uses(raw_memory)
        {
            let created: Result<std.memory.RawBuffer<u32>, std.memory.MemoryLayoutError> =
                std.memory.RawBuffer<u32>.with_capacity(count);

            let mut entries: std.memory.RawBuffer<u32> = match consume created
            {
                case Ok(value) { yield value; }
                case Error(_) { panic("no memory"); }
            };

            let mut index: usize = 0;

            while index < count
            {
                internal std.memory.initialize_spare(&mut entries, 1);

                index += 1;
            }

            if sorted
            {
                let mut holder: Holder = { values = trusted std.memory.initialized_slice_mut<u32>(&mut entries) };

                holder.reset();
            }

            return { entries = entries };
        }
        "#;

    let diagnostics = std_memory_diagnostics(source);

    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

#[test]
fn a_condition_in_a_requirement_relies_on_the_trusted_conditions_before_it() {
    let source = |conditions: &str| {
        format!(
            r#"module std.test;
            using core.memory;
            using std.memory;
            struct Span
                requires({conditions})
            {{
                address: DataPointer<u32>;
                count: usize;
            }}
            "#
        )
    };

    let writable = "trusted core.memory.valid_write<u32>(pointer = self.address, count = self.count)";

    let owned = "trusted core.memory.owned_allocation(
        pointer = core.memory.byte_address<u32>(self.address),
        bytes = std.memory.stride_of<u32>() * self.count,
        align = 4,
    )";

    let bounded = format!("{writable}, {owned}");
    let unbounded = format!("{owned}, {writable}");

    let kinds = |conditions: String| {
        std_memory_diagnostics(&source(&conditions))
            .iter()
            .map(|diagnostic| diagnostic.kind())
            .collect::<Vec<_>>()
    };

    assert_eq!(kinds(bounded), []);
    assert_eq!(kinds(unbounded), [DiagnosticKind::CheckingExecutionGuaranteeNotProven]);
}

#[test]
fn a_buffer_inside_a_nullable_keeps_its_requirement_after_a_call_finds_one_of_its_elements() {
    let source = r#"trusted module std.test;
        using std.memory;
        struct Entry { key: u32; mut tag: u32?; }
        struct Host { mut events: std.memory.RawBuffer<Entry>?; }
        struct Pending { mut tag: u32?; }
        trusted func find(pos buffer: &mut std.memory.RawBuffer<Entry>, pos key: u32) -> (&mut Entry)?
            uses(raw_memory)
        {
            let rows = trusted std.memory.initialized_slice_mut<Entry>(buffer);
            let count: usize = rows.length();
            let mut index: usize = 0;

            while index < count
            {
                if rows[index].key == key
                {
                    return &mut rows[index];
                }

                index += 1;
            }

            return none;
        }
        func ready(pos tag: &u32, pos active: bool) -> bool requires(active) { return true; }
        trusted func select(pos host: &mut Host, pos key: u32, pos pending: &mut Pending, pos active: bool) -> u32
        {
            if !active
            {
                return 0;
            }

            if let ?mut events = host.events
            {
                if let ?entry = find(&mut events, key)
                {
                    if let ?tag = entry.tag
                    {
                        if !ready(&tag, active)
                        {
                            return 1;
                        }
                    }

                    pending.tag = entry.tag;
                    return 2;
                }
            }

            return 0;
        }
        "#;

    let diagnostics = std_memory_diagnostics(source);

    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

#[test]
fn a_buffer_keeps_its_requirement_through_calls_that_may_write_its_elements() {
    let source = r#"trusted module std.test;
        using std.memory;
        struct Entry { key: u32; mut tag: u32?; }
        struct Host { mut events: std.memory.RawBuffer<Entry>?; }
        trusted func find(pos buffer: &mut std.memory.RawBuffer<Entry>, pos key: u32) -> (&mut Entry)?
            uses(raw_memory)
        {
            let rows = trusted std.memory.initialized_slice_mut<Entry>(buffer);

            if rows.length() > 0 && rows[0].key == key
            {
                return &mut rows[0];
            }

            return none;
        }
        @link(name = "native")
        @symbol(name = "touch")
        extern trusted func touch(pos tag: &(u32?));
        trusted func select(pos host: &mut Host, pos key: u32) -> u32
        {
            if let ?mut events = host.events
            {
                if let ?entry = find(&mut events, key)
                {
                    touch(&entry.tag);
                    touch(&entry.tag);
                    return 1;
                }
            }

            return 0;
        }
        "#;

    let diagnostics = std_memory_diagnostics(source);

    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

#[test]
fn memory_that_a_result_owns_stays_with_the_body_across_other_calls() {
    for (between, kept) in [
        ("", true),
        ("other();", true),
        ("let x = other_value();", true),
        ("change(&mut allocation);", false),
    ] {
        let source = format!(
            r#"trusted module std.test;
            using std.memory;
            using core.memory;

            trusted func other() {{}}
            trusted func other_value() -> u32 {{ return 1; }}
            trusted func change(pos allocation: &mut std.memory.RawAllocation) {{}}

            trusted func get(pos bytes: usize) -> std.memory.RawAllocation?
                ensures(
                    result matches none || trusted core.memory.valid_write<u8>(
                        pointer = payload(&result).pointer.address,
                        count = bytes
                    )
                )
            {{
                return none;
            }}

            const func payload(pos owner: &(std.memory.RawAllocation?)) -> &std.memory.RawAllocation
                requires(owner matches ?_)
                executes(pure, total)
            {{
                return match owner {{ case ?held {{ yield &held; }} case none {{ panic("missing"); }} }};
            }}

            trusted func write(pos allocation: std.memory.RawAllocation)
                requires(trusted core.memory.valid_write<u8>(pointer = allocation.pointer.address, count = 8))
            {{
                _ = allocation;
            }}

            trusted func caller()
            {{
                let mut allocation = match consume get(8) {{ case ?owner {{ yield owner; }} case none {{ return; }} }};
                {between}
                trusted write(allocation);
            }}
            "#
        );

        let found = std_memory_diagnostics(&source)
            .iter()
            .map(bray_diagnostics::Diagnostic::kind)
            .collect::<Vec<_>>();

        let expected = if kept {
            Vec::new()
        } else {
            vec![DiagnosticKind::CheckingTrustedObligationNotProven]
        };

        assert_eq!(found, expected, "{between}");
    }
}
