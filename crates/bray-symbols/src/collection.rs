use crate::SymbolId;

/// One value for each symbol, for symbols whose IDs follow a first ID without large gaps.
#[derive(Clone, Debug)]
pub(crate) struct SymbolTable<T> {
    first: SymbolId,
    values: Vec<T>,
}

impl<T: Default> SymbolTable<T> {
    pub(crate) const fn new(first: SymbolId) -> Self {
        Self { first, values: Vec::new() }
    }

    pub(crate) fn get(&self, symbol: SymbolId) -> Option<&T> {
        self.values.get(self.position(symbol)?)
    }

    /// Returns the value of a symbol, which starts out as the default value.
    pub(crate) fn entry(&mut self, symbol: SymbolId) -> &mut T {
        let position = self
            .position(symbol)
            .expect("a symbol table must start at the lowest ID of its symbols");

        if position >= self.values.len() {
            self.values.resize_with(position + 1, T::default);
        }

        &mut self.values[position]
    }

    pub(crate) fn into_values(self) -> impl Iterator<Item = T> {
        self.values.into_iter()
    }

    fn position(&self, symbol: SymbolId) -> Option<usize> {
        let offset = symbol.raw().checked_sub(self.first.raw())?;

        Some(usize::try_from(offset).expect("supported hosts address 32-bit symbol IDs"))
    }
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(crate) struct TypedSymbolRecords<I, R> {
    records: Box<[R]>,
    /// The ID and the position of each record, in the order of the IDs.
    positions: Box<[(I, usize)]>,
}

impl<I, R> TypedSymbolRecords<I, R>
where
    I: Copy + Ord,
{
    pub(crate) fn new(records: Vec<R>, id: impl Fn(&R) -> I) -> Self {
        let mut positions: Box<[_]> = records
            .iter()
            .enumerate()
            .map(|(position, record)| (id(record), position))
            .collect();

        positions.sort_by_key(|(id, _)| *id);

        Self { records: records.into_boxed_slice(), positions }
    }

    pub(crate) fn get(&self, id: I) -> Option<&R> {
        let position = self.positions.binary_search_by_key(&id, |(candidate, _)| *candidate).ok()?;

        self.records.get(self.positions[position].1)
    }

    pub(crate) fn records(&self) -> &[R] {
        &self.records
    }
}

#[cfg(test)]
mod tests {
    use super::{SymbolTable, TypedSymbolRecords};
    use crate::SymbolId;

    #[derive(Clone, Debug, Eq, PartialEq)]
    struct Record(u32);

    #[test]
    fn typed_collections_reject_unassigned_ids() {
        let collection = TypedSymbolRecords::new(vec![Record(5), Record(2)], |record| record.0);

        assert_eq!(collection.get(2), Some(&Record(2)));
        assert_eq!(collection.get(3), None);
        assert_eq!(collection.get(5), Some(&Record(5)));
        assert_eq!(collection.records(), [Record(5), Record(2)]);
    }

    #[test]
    fn symbol_tables_start_at_their_first_symbol() {
        let mut table = SymbolTable::<u8>::new(SymbolId::new(7));

        *table.entry(SymbolId::new(9)) = 3;

        assert_eq!(table.get(SymbolId::new(6)), None);
        assert_eq!(table.get(SymbolId::new(7)), Some(&0));
        assert_eq!(table.get(SymbolId::new(9)), Some(&3));
        assert_eq!(table.get(SymbolId::new(10)), None);
    }
}
