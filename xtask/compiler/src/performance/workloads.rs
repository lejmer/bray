use super::corpus::{
    BatchingPolicy, ExpectedOutput, ExpectedSideEffects, NO_CALLBACK_RETENTION_CONTRACT, NO_RETENTION_CONTRACT,
    StorageExpectation, Workload,
};
use super::model::WorkloadCategory;

pub(super) const HELLO_WORLD: Workload = Workload {
    id: "hello_world",
    category: WorkloadCategory::Small,
    scale: 1,
    units: "executions",
    batching: BatchingPolicy::SingleExecution,
    source: super::size_bound::HELLO_WORLD_SOURCE,
    expected_output: ExpectedOutput::Exact(b"Hello world!"),
    expected_side_effects: ExpectedSideEffects::None,
    platform_operations: &[
        "platform.standard_output.write",
        "platform.standard_output.flush",
        "platform.standard_output.lock",
        "platform.standard_output.unlock",
    ],
    retention: NO_CALLBACK_RETENTION_CONTRACT,
    storage: None,
};

pub(super) const DEQUE_MIXED_ENDS: Workload = Workload {
    id: "deque_mixed_ends",
    category: WorkloadCategory::CoreData,
    scale: 4096,
    units: "mixed-end operations",
    batching: BatchingPolicy::SingleExecution,
    source: r#"module deque_mixed_ends;

using std.collection;
using std.memory;

func main() -> Result<unit, std.memory.MemoryLayoutError>
{
    let mut values: std.collection.Deque<u64> = try std.collection.Deque<u64>.with_capacity(64);
    let mut value: u64 = 0;

    while value < 64
    {
        try values.push_back(value);
        value += 1;
    }

    let mut removed: u64 = 0;

    while removed < 32
    {
        match values.pop_front()
        {
            case ?current { assert(current == removed); }
            case none { panic("deque front must exist"); }
        }

        removed += 1;
    }

    while value < 96
    {
        try values.push_back(value);
        value += 1;
    }

    let mut round: usize = 0;

    while round < 2048
    {
        if round % 2 == 0
        {
            let current: u64 = match values.pop_front()
            {
                case ?item { yield item; }
                case none { panic("deque front must exist"); }
            };

            try values.push_back(current);
        }
        else
        {
            let current: u64 = match values.pop_back()
            {
                case ?item { yield item; }
                case none { panic("deque back must exist"); }
            };

            try values.push_front(current);
        }

        round += 1;
    }

    try values.push_back(96);

    assert(values.length() == 65);
    assert(values.capacity() == 128);

    match values.front()
    {
        case ?current { assert(current == 32); }
        case none { panic("deque front must exist"); }
    }

    match values.back()
    {
        case ?current { assert(current == 96); }
        case none { panic("deque back must exist"); }
    }

    return Ok(unit);
}
"#,
    expected_output: ExpectedOutput::Empty,
    expected_side_effects: ExpectedSideEffects::None,
    platform_operations: &[],
    retention: NO_RETENTION_CONTRACT,
    storage: Some(StorageExpectation {
        allocation_count: 2,
        allocated_bytes: 1_536,
        // Growth moves the 64 slots of the first storage, 16 bytes each.
        copied_bytes: 512,
    }),
};

pub(super) const HASH_MAP_GROWTH_AND_HEALTHY_LOOKUP: Workload = Workload {
    id: "hash_map_growth_and_healthy_lookup",
    category: WorkloadCategory::CoreData,
    scale: 4096,
    units: "insert-and-lookup pairs",
    batching: BatchingPolicy::SingleExecution,
    source: r#"module hash_map_growth_and_healthy_lookup;

using std.collection;
using std.hash.StableHasherSink;
using std.hash.U64Hashable;
using std.memory;

func main() -> Result<unit, std.memory.MemoryLayoutError>
{
    let mut map: std.collection.HashMap<u64, u64> = std.collection.HashMap<u64, u64>();
    let mut key: u64 = 0;

    while key < 4096
    {
        let value: u64 = key;
        _ = try map.insert(key, value);

        key += 1;
    }

    key = 0;

    while key < 4096
    {
        let lookup: u64 = key;

        assert(map.contains_key(&lookup));

        key += 1;
    }

    assert(map.length() == 4096);
    assert(map.capacity() == 6144);

    return Ok(unit);
}
"#,
    expected_output: ExpectedOutput::Empty,
    expected_side_effects: ExpectedSideEffects::None,
    platform_operations: &[],
    retention: NO_RETENTION_CONTRACT,
    storage: Some(StorageExpectation {
        allocation_count: 22,
        // Each of the 16,376 buckets takes 24 bytes and a tag of one byte.
        allocated_bytes: 409_400,
        copied_bytes: 0,
    }),
};

pub(super) const HASH_MAP_COLLISION_LOOKUP: Workload = Workload {
    id: "hash_map_collision_lookup",
    category: WorkloadCategory::CoreData,
    scale: 4096,
    units: "collision-chain lookups",
    batching: BatchingPolicy::SingleExecution,
    source: r#"module hash_map_collision_lookup;

using std.collection;
using std.hash;
using std.hash.StableHasherSink;
using std.memory;

struct CollisionKey
{
    value: u64;
}

impl CollisionKeyEquatable = CollisionKey(Equatable<CollisionKey>)
{
    func equals(pos rhs: &CollisionKey) -> bool
    {
        return self.value == rhs.value;
    }
}

impl CollisionKeyHashable = CollisionKey(std.hash.Hashable<Sink>)
    with(Sink: std.hash.HashSink)
{
    func contribute(pos sink: &mut Sink) -> unit
    {
        sink.write(0);
    }
}

func main() -> Result<unit, std.memory.MemoryLayoutError>
{
    let mut map: std.collection.HashMap<CollisionKey, u64> =
        try std.collection.HashMap<CollisionKey, u64>.with_capacity(48);

    let mut value: u64 = 0;

    while value < 48
    {
        _ = try map.insert(
            {
                value = value,
            },
            value,
        );

        value += 1;
    }

    let mut lookup: usize = 0;

    while lookup < 4096
    {
        let subject: CollisionKey =
        {
            value = (lookup % 48) as u64,
        };

        assert(map.contains_key(&subject));

        lookup += 1;
    }

    assert(map.length() == 48);
    assert(map.capacity() == 48);

    return Ok(unit);
}
"#,
    expected_output: ExpectedOutput::Empty,
    expected_side_effects: ExpectedSideEffects::None,
    platform_operations: &[],
    retention: NO_RETENTION_CONTRACT,
    storage: Some(StorageExpectation {
        allocation_count: 2,
        allocated_bytes: 1_600,
        copied_bytes: 0,
    }),
};

pub(super) const ORDERED_COLLECTIONS_MONOTONIC_UPDATES: Workload = Workload {
    id: "ordered_collections_monotonic_updates",
    category: WorkloadCategory::CoreData,
    scale: 8192,
    units: "monotonic insert-and-lookup pairs",
    batching: BatchingPolicy::SingleExecution,
    source: r#"module ordered_collections_monotonic_updates;

using std.collection;
using std.memory;

func main() -> Result<unit, std.memory.MemoryLayoutError>
{
    let mut map: std.collection.OrderedMap<u64, u64> = std.collection.OrderedMap<u64, u64>();
    let mut set: std.collection.OrderedSet<u64> = std.collection.OrderedSet<u64>();
    let mut value: u64 = 0;

    while value < 4096
    {
        _ = try map.insert(value, value);
        value += 1;
    }

    value = 4096;

    while value > 0
    {
        value -= 1;

        _ = try set.insert(value);
    }

    value = 0;

    while value < 4096
    {
        {
            let lookup: u64 = value;

            assert(map.contains_key(&lookup));
            assert(set.contains(&lookup));
        }

        value += 1;
    }

    assert(map.length() == 4096);
    assert(set.length() == 4096);

    return Ok(unit);
}
"#,
    expected_output: ExpectedOutput::Empty,
    expected_side_effects: ExpectedSideEffects::None,
    platform_operations: &[],
    retention: NO_RETENTION_CONTRACT,
    storage: None,
};

pub(super) const BOXED_TREE: Workload = Workload {
    id: "boxed_tree",
    category: WorkloadCategory::CoreData,
    scale: 4095,
    units: "tree nodes",
    batching: BatchingPolicy::SingleExecution,
    source: r#"module boxed_tree;

struct Node
{
    left: (box Node)?;
    right: (box Node)?;
}

func build(pos depth: usize) -> box Node
{
    if depth == 0
    {
        return box(
            Node
            {
                left = none,
                right = none,
            }
        );
    }

    return box(
        Node
        {
            left = build(depth - 1),
            right = build(depth - 1),
        }
    );
}

func count(pos node: &Node) -> usize
{
    let mut total: usize = 1;

    if let ?left = node.left
    {
        total += count(&left.*);
    }

    if let ?right = node.right
    {
        total += count(&right.*);
    }

    return total;
}

func main()
{
    let root: box Node = build(11);

    assert(count(&root.*) == 4095);
}
"#,
    expected_output: ExpectedOutput::Empty,
    expected_side_effects: ExpectedSideEffects::None,
    platform_operations: &[],
    retention: NO_RETENTION_CONTRACT,
    storage: None,
};

pub(super) const UNSTABLE_SORT: Workload = Workload {
    id: "unstable_sort",
    category: WorkloadCategory::CoreData,
    scale: 16384,
    units: "sorted values",
    batching: BatchingPolicy::SingleExecution,
    source: r#"module unstable_sort;

using std.collection;
using std.collection.ListElementIndex;
using std.collection.ListOrderedSequence;
using std.memory;
using std.order;

func main() -> Result<unit, std.memory.MemoryLayoutError>
{
    let mut values: std.collection.List<u64> = std.collection.List<u64>();
    let mut state: u64 = 88172645463325252;

    while values.length() < 16384
    {
        state = state ^ (state << 13);
        state = state ^ (state >> 7);
        state = state ^ (state << 17);

        try values.push(state);
    }

    values.sort_unstable();

    let mut index: usize = 1;

    while index < 16384
    {
        assert(values[index - 1] <= values[index]);

        index += 1;
    }

    return Ok(unit);
}
"#,
    expected_output: ExpectedOutput::Empty,
    expected_side_effects: ExpectedSideEffects::None,
    platform_operations: &[],
    retention: NO_RETENTION_CONTRACT,
    storage: None,
};

pub(super) const TEXT_CHARACTERS: Workload = Workload {
    id: "text_characters",
    category: WorkloadCategory::CoreData,
    scale: 24320,
    units: "characters",
    batching: BatchingPolicy::SingleExecution,
    source: r#"module text_characters;

using std.string;
using std.string.ScalarCursorIterator;

func main()
{
    let text: string = "A donkey näher än ett träd walks över the grey bridge and sees 12 grüne Äpfel on the other side";
    let mut words: usize = 0;
    let mut round: usize = 0;
    let mut inside: bool = false;

    while round < 256
    {
        let mut cursor: std.string.ScalarCursor = text.characters();

        while let ?character = cursor.next()
        {
            let letter: bool = character != ' ';

            if letter && !inside
            {
                words += 1;
            }

            inside = letter;
        }

        inside = false;
        round += 1;
    }

    assert(words == 5120);
}
"#,
    expected_output: ExpectedOutput::Empty,
    expected_side_effects: ExpectedSideEffects::None,
    platform_operations: &[],
    retention: NO_RETENTION_CONTRACT,
    storage: None,
};
