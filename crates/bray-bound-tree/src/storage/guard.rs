use std::collections::BTreeMap;
use std::sync::Arc;

/// A condition on the names that joins give the paths reaching them: one path name, or a Boolean combination.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum PathGuard {
    /// The join named this path, and the state was reached along it.
    Path(u32),
    /// The guard does not hold.
    Not(Arc<PathGuard>),
    /// Every guard holds.
    All(Arc<[PathGuard]>),
    /// At least one guard holds.
    Any(Arc<[PathGuard]>),
}

impl std::ops::Not for PathGuard {
    type Output = Self;

    fn not(self) -> Self {
        match self {
            Self::Not(guard) => guard.as_ref().clone(),
            guard => Self::Not(Arc::new(guard)),
        }
    }
}

impl PathGuard {
    /// Guards past this many parts are dropped, so what they guard can happen on every path.
    const SIZE_LIMIT: usize = bray_symbols::EXECUTION_CONDITION_WORK_LIMIT;

    /// The guard that holds where every guard does, or where any does. Without a guard, or past the size limit,
    /// the result holds on every path.
    pub fn combine(every: bool, guards: impl IntoIterator<Item = Self>) -> Option<Self> {
        let mut parts = Vec::new();

        for guard in guards {
            match guard {
                Self::All(nested) if every => parts.extend(nested.iter().cloned()),
                Self::Any(nested) if !every => parts.extend(nested.iter().cloned()),
                guard => parts.push(guard),
            }
        }

        parts.sort();
        parts.dedup();

        // Either side of a path holds on every path. Both sides together hold on none, which a guard leaves
        // possible on every path too.
        if parts.is_empty() || parts.iter().any(|part| parts.binary_search(&!part.clone()).is_ok()) {
            return None;
        }

        let guard = match <[Self; 1]>::try_from(parts) {
            Ok([guard]) => guard,
            Err(parts) if every => Self::All(parts.into()),
            Err(parts) => Self::Any(parts.into()),
        };

        guard.fits().then_some(guard)
    }

    fn fits(&self) -> bool {
        let mut remaining = Self::SIZE_LIMIT;
        let mut pending = vec![self];

        while let Some(guard) = pending.pop() {
            let Some(left) = remaining.checked_sub(1) else {
                return false;
            };

            remaining = left;

            match guard {
                Self::Path(_) => {}
                Self::Not(guard) => pending.push(guard),
                Self::All(guards) | Self::Any(guards) => pending.extend(guards.iter()),
            }
        }

        true
    }

    /// The latest path name in the guard, or zero without one.
    pub fn last_path(&self) -> u32 {
        match self {
            Self::Path(path) => *path,
            Self::Not(guard) => guard.last_path(),
            Self::All(guards) | Self::Any(guards) => guards.iter().map(Self::last_path).max().unwrap_or(0),
        }
    }

    /// Renames every path name from `first` on to the name `by` later.
    pub fn shift(&self, first: u32, by: u32) -> Self {
        match self {
            Self::Path(path) if *path >= first => Self::Path(path + by),
            Self::Path(path) => Self::Path(*path),
            Self::Not(guard) => Self::Not(Arc::new(guard.shift(first, by))),
            Self::All(guards) => Self::All(guards.iter().map(|guard| guard.shift(first, by)).collect()),
            Self::Any(guards) => Self::Any(guards.iter().map(|guard| guard.shift(first, by)).collect()),
        }
    }
}

/// Items recorded on the paths to a state, each with a guard that holds wherever it was recorded. An item
/// without a guard can have been recorded on every path.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct PathGuarded<T: Ord>(Arc<BTreeMap<T, Option<PathGuard>>>);

impl<T: Ord> Default for PathGuarded<T> {
    fn default() -> Self {
        Self(Arc::default())
    }
}

impl<T: Ord + Clone> PathGuarded<T> {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn contains(&self, item: &T) -> bool {
        self.0.contains_key(item)
    }

    /// The recorded items, whatever their guards.
    pub fn items(&self) -> impl Iterator<Item = &T> {
        self.0.keys()
    }

    pub fn iter(&self) -> impl Iterator<Item = (&T, Option<&PathGuard>)> {
        self.0.iter().map(|(item, guard)| (item, guard.as_ref()))
    }

    /// Records an item on every path to this state.
    pub fn insert(&mut self, item: T) {
        self.insert_guarded(item, None);
    }

    /// Records an item where its guard holds. An item recorded under two guards holds where either does.
    pub fn insert_guarded(&mut self, item: T, guard: Option<PathGuard>) {
        let guard = match (self.0.get(&item), guard) {
            (Some(None), _) => return,
            (Some(Some(known)), Some(guard)) if *known == guard => return,
            (Some(Some(known)), guard) => guard.and_then(|guard| PathGuard::combine(false, [known.clone(), guard])),
            (None, guard) => guard,
        };

        Arc::make_mut(&mut self.0).insert(item, guard);
    }

    pub fn include(&mut self, other: &Self) {
        for (item, guard) in other.0.iter() {
            self.insert_guarded(item.clone(), guard.clone());
        }
    }

    /// Joins the items of two paths. When the join names a path, an item keeps the guard of the side that
    /// recorded it: the target side is where the path does not hold, the incoming side where it does.
    pub fn join(&mut self, incoming: &Self, path: Option<u32>) -> bool {
        if Arc::ptr_eq(&self.0, &incoming.0) {
            return false;
        }

        let sides = path.map(|path| [!PathGuard::Path(path), PathGuard::Path(path)]);

        let on = |guard: Option<&PathGuard>, side: usize| match (&sides, guard) {
            (None, guard) => guard.cloned(),
            (Some(sides), None) => Some(sides[side].clone()),
            (Some(sides), Some(guard)) => PathGuard::combine(true, [guard.clone(), sides[side].clone()]),
        };

        let mut joined = BTreeMap::new();

        for (item, guard) in self.0.iter() {
            let guard = match incoming.0.get(item) {
                None => on(guard.as_ref(), 0),
                Some(other) if other == guard => guard.clone(),
                Some(other) => on(guard.as_ref(), 0)
                    .zip(on(other.as_ref(), 1))
                    .and_then(|sides| PathGuard::combine(false, <[_; 2]>::from(sides))),
            };

            joined.insert(item.clone(), guard);
        }

        for (item, guard) in incoming.0.iter().filter(|(item, _)| !self.0.contains_key(item)) {
            joined.insert(item.clone(), on(guard.as_ref(), 1));
        }

        if joined == *self.0 {
            return false;
        }

        self.0 = Arc::new(joined);

        true
    }

    /// The latest path name in any guard, or zero without one.
    pub fn last_path(&self) -> u32 {
        self.0.values().flatten().map(PathGuard::last_path).max().unwrap_or(0)
    }

    /// Forgets the guards that name a path after `last`. Their items stay possible on every path.
    pub fn retire_join_paths(&mut self, last: u32) -> bool {
        if self.0.values().flatten().all(|guard| guard.last_path() <= last) {
            return false;
        }

        for guard in Arc::make_mut(&mut self.0).values_mut() {
            if guard.as_ref().is_some_and(|guard| guard.last_path() > last) {
                *guard = None;
            }
        }

        true
    }

    /// Renames the path names from `first` on, as the join that renamed them in the execution facts did.
    pub fn shift_join_paths(&mut self, first: u32, by: u32) -> bool {
        if self.0.values().flatten().all(|guard| guard.last_path() < first) {
            return false;
        }

        for guard in Arc::make_mut(&mut self.0).values_mut().flatten() {
            *guard = guard.shift(first, by);
        }

        true
    }
}

impl<T: Ord + Clone> FromIterator<T> for PathGuarded<T> {
    fn from_iter<I: IntoIterator<Item = T>>(items: I) -> Self {
        Self(Arc::new(items.into_iter().map(|item| (item, None)).collect()))
    }
}

impl<T: Ord + Clone> Extend<T> for PathGuarded<T> {
    /// Records each item on every path to this state.
    fn extend<I: IntoIterator<Item = T>>(&mut self, items: I) {
        for item in items {
            self.insert(item);
        }
    }
}

impl<T: Ord + Clone, const N: usize> From<[T; N]> for PathGuarded<T> {
    fn from(items: [T; N]) -> Self {
        items.into_iter().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::{PathGuard, PathGuarded};

    fn path(name: u32) -> PathGuard {
        PathGuard::Path(name)
    }

    fn guards(items: &PathGuarded<u8>) -> Vec<(u8, Option<PathGuard>)> {
        items.iter().map(|(item, guard)| (*item, guard.cloned())).collect()
    }

    #[test]
    fn a_named_join_guards_each_item_with_the_side_that_recorded_it() {
        let mut target = PathGuarded::from([0, 1]);
        let incoming = PathGuarded::from([1, 2]);

        assert!(target.join(&incoming, Some(3)));

        assert_eq!(guards(&target), [(0, Some(!path(3))), (1, None), (2, Some(path(3)))]);
    }

    #[test]
    fn an_unnamed_join_keeps_the_guards_of_both_sides() {
        let mut target = PathGuarded::default();

        target.insert_guarded(0, Some(path(1)));

        let mut incoming = PathGuarded::default();

        incoming.insert_guarded(0, Some(path(2)));
        incoming.insert(1);

        assert!(target.join(&incoming, None));

        assert_eq!(
            guards(&target),
            [
                (0, Some(PathGuard::Any([path(1), path(2)].into()))),
                (1, None)
            ]
        );
    }

    #[test]
    fn both_sides_of_a_path_leave_an_item_possible_on_every_path() {
        let mut items = PathGuarded::default();

        items.insert_guarded(0, Some(path(1)));
        items.insert_guarded(0, Some(!path(1)));

        assert_eq!(guards(&items), [(0, None)]);
    }

    #[test]
    fn renaming_and_retiring_follow_the_join_names() {
        let mut items = PathGuarded::default();

        items.insert_guarded(0, Some(path(2)));
        items.insert_guarded(1, Some(!path(4)));

        assert!(items.shift_join_paths(3, 2));
        assert_eq!(guards(&items), [(0, Some(path(2))), (1, Some(!path(6)))]);

        assert!(items.retire_join_paths(5));
        assert_eq!(guards(&items), [(0, Some(path(2))), (1, None)]);
        assert!(!items.retire_join_paths(5));
    }
}
