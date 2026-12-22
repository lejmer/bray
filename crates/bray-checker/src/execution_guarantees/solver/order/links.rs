use hashbrown::HashMap;

use super::limits::{Limit, LimitByLevel};

/// The limits between two sums that aren't zero. The newest ones can be removed again.
#[derive(Clone, Default)]
pub(super) struct Links {
    links: Vec<Link>,
    by_pair: HashMap<(usize, usize), usize>,
    /// The links that limit each sum, and those that limit others by it.
    by_sum: [Vec<Vec<usize>>; 2],
}

/// Says by how much the first sum exceeds the second one at most.
#[derive(Clone)]
struct Link {
    pair: [usize; 2],
    limits: LimitByLevel,
}

/// The link that a new limit changed with its old limits, or `None` when the newest link didn't exist before.
pub(super) type LinkChange = Option<(usize, LimitByLevel)>;

impl Links {
    pub(super) fn add_sum(&mut self) {
        for links in &mut self.by_sum {
            links.push(Vec::new());
        }
    }

    pub(super) const fn sums(&self) -> usize {
        self.by_sum[0].len()
    }

    /// Removes the last sums, which have no links anymore.
    pub(super) fn truncate(&mut self, sums: usize) {
        for links in &mut self.by_sum {
            links.truncate(sums);
        }
    }

    /// Adds a limit from a level on, unless the link already has a smaller one.
    pub(super) fn tighten(&mut self, left: usize, right: usize, level: usize, limit: &Limit) -> Option<LinkChange> {
        let known = self.by_pair.get(&(left, right)).copied();

        if let Some(id) = known {
            let limits = &mut self.links[id].limits;

            if limits.is_within(level, limit) {
                return None;
            }

            let old = limits.clone();

            limits.tighten(level, limit.clone());

            return Some(Some((id, old)));
        }

        let id = self.links.len();
        let mut limits = LimitByLevel::default();

        limits.tighten(level, limit.clone());

        self.links.push(Link { pair: [left, right], limits });
        self.by_pair.insert((left, right), id);
        self.by_sum[0][left].push(id);
        self.by_sum[1][right].push(id);

        Some(None)
    }

    /// Takes back the newest change.
    pub(super) fn undo(&mut self, change: LinkChange) {
        if let Some((id, old)) = change {
            self.links[id].limits = old;

            return;
        }

        let Link { pair: [left, right], .. } = self.links.pop().expect("the newest link is there");

        self.by_pair.remove(&(left, right));
        self.by_sum[0][left].pop();
        self.by_sum[1][right].pop();
    }

    pub(super) fn has(&self, side: usize, sum: usize) -> bool {
        !self.by_sum[side][sum].is_empty()
    }

    /// Returns the sums that links limit a sum by, or that they limit by it.
    pub(super) fn of(&self, side: usize, sum: usize) -> impl Iterator<Item = (usize, &LimitByLevel)> {
        self.by_sum[side][sum].iter().map(move |id| {
            let Link { pair, limits } = &self.links[*id];

            (pair[1 - side], limits)
        })
    }

    /// Returns the limits that all levels together find for the links of a sum.
    pub(super) fn last(&self, side: usize, sum: usize) -> impl Iterator<Item = (usize, &Limit)> {
        self.of(side, sum).map(|(other, limits)| (other, last(limits)))
    }

    pub(super) fn between(&self, left: usize, right: usize) -> Option<&Limit> {
        self.by_pair.get(&(left, right)).map(|id| last(&self.links[*id].limits))
    }

    pub(super) fn pairs(&self) -> impl Iterator<Item = (usize, usize)> {
        self.links.iter().map(|Link { pair: [left, right], .. }| (*left, *right))
    }
}

fn last(limits: &LimitByLevel) -> &Limit {
    limits.last().expect("a link has a limit")
}
