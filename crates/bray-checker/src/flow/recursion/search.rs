//! Whether something gets smaller on every way back to a declaration.

use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet};

use bray_base::strongly_connected_components;
use bray_symbols::SizeChange;

use super::model::CallSizes;

/// Returns a call that can repeat forever as far as the sizes show, if there is one. `sizes` has how many sizes the
/// inputs of each declaration have.
///
/// Every endless chain of calls comes back to some declaration again and again, or leaves it behind and stays among the
/// others. A size that no way back to the declaration makes larger can only get smaller a limited number of times. The
/// calls that always make it smaller can then be left out, and what remains needs a size of its own.
pub fn endless_call<'a>(calls: &'a [CallSizes], sizes: &[usize]) -> Option<&'a CallSizes> {
    let mut pending = groups(calls.iter().collect());

    while let Some(mut group) = pending.pop() {
        let shrinking = shrinking_calls(&group, sizes);

        if shrinking.is_empty() {
            // A call that nothing gets smaller in says more than one that only leads to it.
            return group
                .iter()
                .find(|call| !call.changes.iter().flatten().any(|change| *change == SizeChange::Smaller))
                .or(group.first())
                .copied();
        }

        let mut position = 0;

        group.retain(|_| {
            position += 1;

            !shrinking.contains(&(position - 1))
        });

        pending.extend(groups(group));
    }

    None
}

/// Returns the calls that lead back to their caller, with those together that lead to each other.
fn groups(calls: Vec<&CallSizes>) -> Vec<Vec<&CallSizes>> {
    let callers = calls.iter().map(|call| call.caller).collect::<BTreeSet<_>>();

    let components = components(&calls, &callers);
    let mut groups = BTreeMap::<usize, Vec<&CallSizes>>::new();

    for call in calls {
        if let (Some(from), Some(to)) = (components.get(&call.caller), components.get(&call.callee))
            && from == to
        {
            groups.entry(*from).or_default().push(call);
        }
    }

    groups.into_values().collect()
}

/// Returns which declarations lead to each other, by the number that those have in common.
fn components(calls: &[&CallSizes], among: &BTreeSet<usize>) -> BTreeMap<usize, usize> {
    let callees = |caller| {
        calls
            .iter()
            .filter(move |call| call.caller == caller)
            .map(|call| call.callee)
            .filter(|callee| among.contains(callee))
    };

    strongly_connected_components(among.iter().copied(), callees)
        .into_iter()
        .enumerate()
        .flat_map(|(component, members)| members.into_iter().map(move |member| (member, component)))
        .collect()
}

/// Returns the positions of calls in a group that can only happen a limited number of times, because some size of some
/// declaration gets smaller on every way back to it that makes the call, and larger on none.
fn shrinking_calls(group: &[&CallSizes], sizes: &[usize]) -> BTreeSet<usize> {
    let members = group.iter().map(|call| call.caller).collect::<BTreeSet<_>>();

    for start in &members {
        // A way that never comes back to the start can repeat a call among the others.
        let others = members
            .iter()
            .copied()
            .filter(|member| member != start)
            .collect::<BTreeSet<_>>();

        let components = components(group, &others);

        let once = group
            .iter()
            .enumerate()
            .filter(|(_, call)| {
                components
                    .get(&call.caller)
                    .is_none_or(|component| components.get(&call.callee) != Some(component))
            })
            .map(|(position, _)| position)
            .collect::<Vec<_>>();

        for size in 0..sizes[*start] {
            let way = WaysBack { group, sizes, start: *start, size };

            if way.worst(None) == SizeChange::Unknown {
                continue;
            }

            let shrinking = once
                .iter()
                .copied()
                .filter(|call| way.worst(Some(*call)) == SizeChange::Smaller)
                .collect::<BTreeSet<_>>();

            if !shrinking.is_empty() {
                return shrinking;
            }
        }
    }

    BTreeSet::new()
}

/// The ways from a declaration back to itself, and one size of its inputs.
struct WaysBack<'a> {
    group: &'a [&'a CallSizes],
    sizes: &'a [usize],
    start: usize,
    size: usize,
}

impl WaysBack<'_> {
    /// Returns the worst that can happen to the size on a way back, or on a way back that makes a certain call.
    ///
    /// Each declaration on the way gets the worst change of each of its sizes, compared to the size at the start. The
    /// changes only get worse from round to round until no call adds anything.
    fn worst(&self, through: Option<usize>) -> SizeChange {
        // Whether the way has made the call already, and then the declaration.
        let mut reached = BTreeMap::<(bool, usize), Vec<SizeChange>>::new();
        let mut worst = SizeChange::Smaller;
        let mut changed = true;

        while changed {
            changed = false;

            for (position, call) in self.group.iter().enumerate() {
                for made in [false, true] {
                    let from = if call.caller == self.start {
                        if made {
                            continue;
                        }

                        None
                    } else {
                        match reached.get(&(made, call.caller)) {
                            Some(changes) => Some(changes.clone()),
                            None => continue,
                        }
                    };

                    let made = made || through == Some(position);
                    let sizes = self.sizes[call.callee];

                    let changes = (0..sizes)
                        .map(|callee| self.change(call, callee, from.as_deref()))
                        .collect::<Vec<_>>();

                    if call.callee == self.start {
                        if made || through.is_none() {
                            worst = worst.max(changes[self.size]);
                        }

                        continue;
                    }

                    changed |= join(reached.entry((made, call.callee)), changes);
                }
            }
        }

        worst
    }

    /// Returns how a size of a callee compares to the size at the start, through the best size of the caller.
    fn change(&self, call: &CallSizes, callee: usize, caller: Option<&[SizeChange]>) -> SizeChange {
        let Some(caller) = caller else {
            return call.change(callee, self.size);
        };

        caller
            .iter()
            .enumerate()
            .map(|(size, change)| call.change(callee, size).then(*change))
            .min()
            .unwrap_or(SizeChange::Unknown)
    }
}

/// Keeps the worst changes, and returns whether some got worse.
fn join(entry: Entry<'_, (bool, usize), Vec<SizeChange>>, incoming: Vec<SizeChange>) -> bool {
    match entry {
        Entry::Vacant(entry) => {
            entry.insert(incoming);

            true
        }
        Entry::Occupied(mut entry) => {
            let mut is_worse = false;

            for (change, incoming) in entry.get_mut().iter_mut().zip(incoming) {
                if incoming > *change {
                    *change = incoming;
                    is_worse = true;
                }
            }

            is_worse
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{CallSizes, SizeChange, endless_call};
    use bray_symbols::SizeChange::{NotLarger as Same, Smaller as Less, Unknown as Any};

    fn call(caller: usize, callee: usize, changes: &[&[SizeChange]]) -> CallSizes {
        CallSizes {
            changes: changes.iter().map(|changes| changes.to_vec()).collect(),
            ..CallSizes::unknown(caller, callee, None)
        }
    }

    /// Returns the position of the call that can repeat forever.
    fn endless(sizes: &[usize], calls: &[CallSizes]) -> Option<usize> {
        let found = endless_call(calls, sizes)?;

        calls.iter().position(|call| std::ptr::eq(call, found))
    }

    #[test]
    fn a_call_ends_only_when_one_size_shrinks_every_time() {
        assert_eq!(endless(&[1], &[call(0, 0, &[&[Less]])]), None);
        assert_eq!(endless(&[1], &[call(0, 0, &[&[Same]])]), Some(0));
        assert_eq!(endless(&[2], &[call(0, 0, &[&[Any, Less], &[Less, Any]])]), Some(0));
        assert_eq!(endless(&[0], &[CallSizes::unknown(0, 0, None)]), Some(0));
        assert_eq!(endless(&[1, 1], &[CallSizes::unknown(0, 1, None)]), None);
    }

    #[test]
    fn one_step_of_a_longer_way_back_has_to_shrink() {
        let there = call(0, 1, &[&[Same]]);

        assert_eq!(endless(&[1, 1], &[there.clone(), call(1, 0, &[&[Less]])]), None);
        assert_eq!(endless(&[1, 1], &[there.clone(), call(1, 0, &[&[Same]])]), Some(0));

        // A way around that avoids the first declaration repeats on its own.
        let calls = [
            there.clone(),
            call(1, 0, &[&[Less]]),
            call(1, 1, &[&[Same]]),
        ];

        assert_eq!(endless(&[1, 1], &calls), Some(2));

        let calls = [there, call(1, 0, &[&[Less]]), call(1, 1, &[&[Less]])];

        assert_eq!(endless(&[1, 1], &calls), None);
    }

    #[test]
    fn a_second_size_can_grow_again_when_the_first_one_shrinks() {
        let outer = call(0, 0, &[&[Less, Any], &[Any, Any]]);

        assert_eq!(endless(&[2], &[outer.clone(), call(0, 0, &[&[Same, Any], &[Any, Less]])]), None);
        assert_eq!(endless(&[2], &[outer, call(0, 0, &[&[Any, Any], &[Any, Less]])]), Some(0));
    }

    #[test]
    fn a_size_can_come_back_through_a_size_of_another_declaration() {
        let there = call(0, 1, &[&[Any, Same], &[Less, Any]]);

        assert_eq!(
            endless(&[2, 2], &[there.clone(), call(1, 0, &[&[Any, Same], &[Same, Any]])]),
            None
        );

        assert_eq!(endless(&[2, 2], &[there, call(1, 0, &[&[Same, Any], &[Any, Any]])]), Some(1));
    }
}
