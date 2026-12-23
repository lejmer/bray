use std::collections::BTreeSet;

use hashbrown::HashMap;
use num_bigint::BigInt;

use super::limits::Limit;
use super::links::Links;

/// A value for each sum, so that every link holds between them. As long as there are such values, no chain of links
/// says that a sum is less than itself. A new link only changes the values that it contradicts, and values stay right
/// when links are removed.
#[derive(Clone, Default)]
pub(super) struct Heights {
    /// Sums without links don't need a value.
    values: Vec<Option<Height>>,
    /// The links that may not hold between the values.
    unchecked: BTreeSet<(usize, usize)>,
}

/// A number, and how many times the smallest possible step was added to it. A limit that a value can't reach takes one
/// such step away.
type Height = (BigInt, i64);

impl Heights {
    pub(super) fn of(links: &Links) -> Self {
        Self {
            values: Vec::new(),
            unchecked: links.pairs().collect(),
        }
    }

    pub(super) fn add(&mut self, left: usize, right: usize) {
        self.unchecked.insert((left, right));
    }

    pub(super) fn truncate(&mut self, sums: usize) {
        self.values.truncate(sums);
        self.unchecked.retain(|(left, right)| left.max(right) < &sums);
    }

    /// Whether there are values for which all links hold. A link that contradicts the others stays unchecked.
    pub(super) fn exist(&mut self, links: &Links) -> bool {
        self.values.resize(links.sums(), None);

        for (left, right) in self.unchecked.clone() {
            for sum in [left, right] {
                if self.values[sum].is_none() {
                    self.values[sum] = Some(self.first(links, sum));
                }
            }
        }

        while let Some((left, right)) = self.unchecked.pop_first() {
            if let Some(limit) = links.between(left, right)
                && !self.lower(links, left, right, limit)
            {
                self.unchecked.insert((left, right));

                return false;
            }
        }

        true
    }

    /// Returns a value that contradicts few links of a sum. Most of the time, that is as much as they allow.
    fn first(&self, links: &Links, sum: usize) -> Height {
        let known = |side: usize| {
            links
                .last(side, sum)
                .filter_map(|(other, limit)| Some((self.values[other].as_ref()?, limit)))
        };

        known(0)
            .map(|(value, limit)| above(value, limit))
            .min()
            .or_else(|| {
                known(1)
                    .map(|(value, limit)| difference(value, &above(&Height::default(), limit)))
                    .max()
            })
            .unwrap_or_default()
    }

    /// Lowers `left` until it exceeds `right` by at most `limit`, together with the sums that it limits. Returns `false`
    /// and leaves the values as they are when `right` would have to be lowered as well.
    fn lower(&mut self, links: &Links, left: usize, right: usize, limit: &Limit) -> bool {
        let change = difference(&above(self.value(right), limit), self.value(left));

        if change >= Height::default() {
            return true;
        }

        if left == right {
            return false;
        }

        // The sum that changes most comes first, so the others can't lower it any further.
        let mut lowest = HashMap::<_, _>::from([(left, change.clone())]);
        let mut pending = BTreeSet::from([(change, left)]);
        let mut lowered = HashMap::new();

        while let Some((change, sum)) = pending.pop_first() {
            let (offset, steps) = self.value(sum);

            let value = (offset + &change.0, steps + change.1);

            for (other, limit) in links.last(1, sum) {
                if lowered.contains_key(&other) || self.unchecked.contains(&(other, sum)) {
                    continue;
                }

                let change = difference(&above(&value, limit), self.value(other));

                if change >= Height::default() || lowest.get(&other).is_some_and(|known| *known <= change) {
                    continue;
                }

                if other == right {
                    return false;
                }

                if let Some(known) = lowest.insert(other, change.clone()) {
                    pending.remove(&(known, other));
                }

                pending.insert((change, other));
            }

            lowered.insert(sum, value);
        }

        for (sum, value) in lowered {
            self.values[sum] = Some(value);
        }

        true
    }

    fn value(&self, sum: usize) -> &Height {
        self.values[sum].as_ref().expect("a sum with links has a value")
    }
}

/// The most that a value can be when it exceeds another one by at most `limit`.
fn above((offset, steps): &Height, limit: &Limit) -> Height {
    (offset + &limit.offset, steps - i64::from(!limit.inclusive))
}

fn difference(left: &Height, right: &Height) -> Height {
    (&left.0 - &right.0, left.1 - right.1)
}
