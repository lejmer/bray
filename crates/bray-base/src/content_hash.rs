use std::hash::{BuildHasherDefault, Hasher};

/// Builds the hashers of a map or set whose keys come from the compiler itself.
pub type ContentHashBuilder = BuildHasherDefault<ContentHasher>;

/// A fast hasher that gives equal content the same hash in every process.
///
/// Input that is made to collide can slow a map down, which only matters to the program that contains it.
#[derive(Default)]
pub struct ContentHasher(u64);

impl Hasher for ContentHasher {
    fn finish(&self) -> u64 {
        // Every input bit affects every bit of the result, because maps use only some of them.
        let mut hash = self.0;

        hash ^= hash >> 33;
        hash = hash.wrapping_mul(0xff51_afd7_ed55_8ccd);
        hash ^= hash >> 33;
        hash = hash.wrapping_mul(0xc4ce_b9fe_1a85_ec53);

        hash ^ hash >> 33
    }

    fn write(&mut self, bytes: &[u8]) {
        let (words, rest) = bytes.as_chunks();

        for word in words {
            self.write_u64(u64::from_le_bytes(*word));
        }

        if !rest.is_empty() {
            let mut word = [0; 8];

            word[..rest.len()].copy_from_slice(rest);
            self.write_u64(u64::from_le_bytes(word));
        }
    }

    fn write_u64(&mut self, word: u64) {
        self.0 = (self.0.rotate_left(5) ^ word).wrapping_mul(0x517c_c1b7_2722_0a95);
    }

    fn write_u8(&mut self, word: u8) {
        self.write_u64(u64::from(word));
    }

    fn write_u16(&mut self, word: u16) {
        self.write_u64(u64::from(word));
    }

    fn write_u32(&mut self, word: u32) {
        self.write_u64(u64::from(word));
    }

    fn write_usize(&mut self, word: usize) {
        self.write_u64(word as u64);
    }
}
