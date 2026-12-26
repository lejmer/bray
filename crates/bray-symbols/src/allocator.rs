use crate::SymbolId;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct SymbolIdCapacityError {
    pub(crate) index: usize,
}

/// Gives IDs to the compiler-known and source symbols.
pub(crate) struct SymbolIdAllocator {
    next_index: usize,
}

impl SymbolIdAllocator {
    pub(crate) const fn new() -> Self {
        Self { next_index: 0 }
    }

    pub(crate) const fn starting_at(next_index: usize) -> Self {
        Self { next_index }
    }

    pub(crate) fn next(&mut self) -> Result<SymbolId, SymbolIdCapacityError> {
        let index = self.next_index;

        let id = SymbolId::try_from_index(index)
            .filter(|id| *id < SymbolId::FIRST_IMPORTED)
            .ok_or(SymbolIdCapacityError { index })?;

        self.next_index += 1;

        Ok(id)
    }

    pub(crate) const fn next_index(&self) -> usize {
        self.next_index
    }
}

#[cfg(test)]
mod tests {
    use super::{SymbolIdAllocator, SymbolIdCapacityError};
    use crate::SymbolId;

    #[test]
    fn source_symbols_stop_before_the_imported_ones() {
        let first_imported = SymbolId::FIRST_IMPORTED.to_index().expect("the host addresses 32-bit IDs");
        let mut allocator = SymbolIdAllocator::starting_at(first_imported - 1);

        assert!(allocator.next().is_ok_and(|id| id < SymbolId::FIRST_IMPORTED));
        assert_eq!(allocator.next(), Err(SymbolIdCapacityError { index: first_imported }));
    }
}
