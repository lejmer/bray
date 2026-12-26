use crate::performance::model::WorkloadCategory;

use super::model::{BatchingPolicy, ExpectedOutput, ExpectedSideEffects, NO_RETENTION_CONTRACT, Workload};

pub(super) const SWITCHES: Workload = Workload {
    id: "task_switches",
    category: WorkloadCategory::Concurrent,
    scale: 16384,
    units: "turns",
    batching: BatchingPolicy::SingleExecution,
    source: r#"module task_switches;

using std.task;

async func take_turns(pos count: usize) -> usize
{
    let mut turns: usize = 0;

    while turns < count
    {
        await std.task.yield_now();
        turns += 1;
    }

    return turns;
}

async func main()
{
    let first: Task<usize> = take_turns(8192).start();
    let second: Task<usize> = take_turns(8192).start();
    let first_turns = try await first.join();
    let second_turns = try await second.join();

    assert(first_turns == 8192 && second_turns == 8192);
}
"#,
    expected_output: ExpectedOutput::Empty,
    expected_side_effects: ExpectedSideEffects::None,
    platform_operations: &[],
    retention: NO_RETENTION_CONTRACT,
    storage: None,
};

pub(super) const STARTS: Workload = Workload {
    id: "task_starts",
    category: WorkloadCategory::Concurrent,
    scale: 1024,
    units: "started tasks",
    batching: BatchingPolicy::SingleExecution,
    source: r#"module task_starts;

async func next_value(pos value: u64) -> u64
{
    let first = value ^ (value << 13);
    let second = first ^ (first >> 7);

    return second ^ (second << 17);
}

async func main()
{
    let mut value: u64 = 88172645463325252;

    for index in 0..1024
    {
        value = try await next_value(value).start().join();
    }

    assert(value == 4723409133481682248);
}
"#,
    expected_output: ExpectedOutput::Empty,
    expected_side_effects: ExpectedSideEffects::None,
    platform_operations: &[],
    retention: NO_RETENTION_CONTRACT,
    storage: None,
};
