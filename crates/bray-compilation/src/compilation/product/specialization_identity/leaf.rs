use std::hash::Hasher;

use bray_symbols::SymbolOrdinal;

use super::encoding::StructuralValueEncoder;

impl StructuralValueEncoder<'_, '_> {
    pub(super) fn ordinal(&mut self, ordinal: SymbolOrdinal) {
        self.digest.write_u32(ordinal.raw());
    }

    pub(super) fn length(&mut self, value: usize) {
        self.digest.write_usize(value);
    }

    pub(super) fn bytes(&mut self, value: &[u8]) {
        self.length(value.len());
        self.digest.write(value);
    }

    pub(super) fn tag(&mut self, value: u8) {
        self.digest.write_u8(value);
    }
}
