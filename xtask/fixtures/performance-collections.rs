#[cfg(peer_workload = "deque_mixed_ends")]
use std::collections::VecDeque;
#[cfg(any(
    peer_workload = "hash_map_collision_lookup",
    peer_workload = "hash_map_growth_and_healthy_lookup"
))]
use std::collections::HashMap;
#[cfg(peer_workload = "ordered_collections_monotonic_updates")]
use std::collections::{BTreeMap, BTreeSet};
#[cfg(peer_workload = "hash_map_collision_lookup")]
use std::hash::{BuildHasherDefault, Hasher};

#[cfg(peer_workload = "ordered_collections_monotonic_updates")]
fn workload() -> bool {
    let mut map = BTreeMap::new();
    let mut set = BTreeSet::new();

    for key in 0_u64..4_096 {
        map.insert(key, key);
    }

    for key in (0_u64..4_096).rev() {
        set.insert(key);
    }

    for key in 0_u64..4_096 {
        if !map.contains_key(&key) || !set.contains(&key) {
            return false;
        }
    }

    std::hint::black_box((&map, &set));

    map.len() == 4_096 && set.len() == 4_096
}

#[cfg(peer_workload = "boxed_tree")]
struct Node {
    left: Option<Box<Node>>,
    right: Option<Box<Node>>,
}

#[cfg(peer_workload = "boxed_tree")]
fn build(depth: usize) -> Box<Node> {
    if depth == 0 {
        return Box::new(Node {
            left: None,
            right: None,
        });
    }

    Box::new(Node {
        left: Some(build(depth - 1)),
        right: Some(build(depth - 1)),
    })
}

#[cfg(peer_workload = "boxed_tree")]
fn count(node: &Node) -> usize {
    1 + node.left.as_deref().map_or(0, count) + node.right.as_deref().map_or(0, count)
}

#[cfg(peer_workload = "boxed_tree")]
fn workload() -> bool {
    let root = build(11);

    std::hint::black_box(&root);

    count(&root) == 4_095
}

#[cfg(peer_workload = "unstable_sort")]
fn workload() -> bool {
    let mut values = Vec::new();
    let mut state = 88_172_645_463_325_252_u64;

    while values.len() < 16_384 {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;

        values.push(state);
    }

    values.sort_unstable();
    std::hint::black_box(&values);

    values.is_sorted()
}

#[cfg(peer_workload = "text_characters")]
fn workload() -> bool {
    let text = std::hint::black_box(
        "A donkey näher än ett träd walks över the grey bridge and sees 12 grüne Äpfel on the other side",
    );

    let mut words = 0;

    for _ in 0..256 {
        let mut inside = false;

        for character in std::hint::black_box(text).chars() {
            let letter = character != ' ';

            if letter && !inside {
                words += 1;
            }

            inside = letter;
        }
    }

    words == 5_120
}

#[cfg(peer_workload = "hash_map_growth_and_healthy_lookup")]
fn workload() -> bool {
    let mut map = HashMap::new();

    for key in 0_u64..4_096 {
        map.insert(key, key);
    }

    for key in 0_u64..4_096 {
        if !map.contains_key(&key) {
            return false;
        }
    }

    std::hint::black_box(&map);

    map.len() == 4_096
}

#[cfg(peer_workload = "hash_map_collision_lookup")]
#[derive(Default)]
struct CollisionHasher;

#[cfg(peer_workload = "hash_map_collision_lookup")]
impl Hasher for CollisionHasher {
    fn finish(&self) -> u64 {
        0
    }

    fn write(&mut self, _bytes: &[u8]) {}
}

#[cfg(peer_workload = "hash_map_collision_lookup")]
fn workload() -> bool {
    let mut map = HashMap::with_capacity_and_hasher(
        48,
        BuildHasherDefault::<CollisionHasher>::default(),
    );

    for key in 0_u64..48 {
        map.insert(key, key);
    }

    for lookup in 0_usize..4_096 {
        let key = (lookup % 48) as u64;

        if !map.contains_key(&key) {
            return false;
        }
    }

    std::hint::black_box(&map);

    map.len() == 48
}

#[cfg(peer_workload = "incremental_bytes_small")]
fn workload() -> bool {
    incremental_bytes(64)
}

#[cfg(peer_workload = "incremental_bytes")]
fn workload() -> bool {
    incremental_bytes(4_096)
}

#[cfg(any(
    peer_workload = "incremental_bytes_small",
    peer_workload = "incremental_bytes"
))]
fn incremental_bytes(count: usize) -> bool {
    let mut bytes = Vec::new();

    for _ in 0..count {
        if bytes.try_reserve(1).is_err() {
            return false;
        }

        bytes.push(65_u8);
    }

    std::hint::black_box(&bytes);

    bytes.len() == count
}

#[cfg(peer_workload = "deque_mixed_ends")]
fn workload() -> bool {
    let mut values = VecDeque::with_capacity(64);

    values.extend(0_u64..64);

    for expected in 0_u64..32 {
        if values.pop_front() != Some(expected) {
            return false;
        }
    }

    values.extend(64_u64..96);

    for round in 0_usize..2_048 {
        if round % 2 == 0 {
            let Some(value) = values.pop_front() else {
                return false;
            };

            values.push_back(value);
        } else {
            let Some(value) = values.pop_back() else {
                return false;
            };

            values.push_front(value);
        }
    }

    values.push_back(96);
    std::hint::black_box(&values);

    values.len() == 65 && values.front() == Some(&32) && values.back() == Some(&96)
}
