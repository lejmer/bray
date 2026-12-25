/// Exact source occurrence retained by a native panic report.
#[repr(C)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct NativeSourceAnchor {
    present: u32,
    source: u32,
    start: u32,
    end: u32,
    version: u64,
    namespace: [u8; 32],
}

impl NativeSourceAnchor {
    /// Creates one source anchor from its stable scalar ABI fields.
    pub const fn new(namespace: [u8; 32], source: u32, start: u32, end: u32, version: u64) -> Self {
        Self { present: 1, source, start, end, version, namespace }
    }

    /// Creates an anchor for generated or imported code without local source coordinates.
    pub const fn unavailable() -> Self {
        Self {
            present: 0,
            source: 0,
            start: 0,
            end: 0,
            version: 0,
            namespace: [0; 32],
        }
    }

    /// Returns whether this anchor carries local source coordinates.
    pub const fn is_available(self) -> bool {
        self.present == 1
    }

    /// Returns the source snapshot identity.
    pub const fn source(self) -> u32 {
        self.source
    }

    /// Returns the inclusive UTF-8 byte start offset.
    pub const fn start(self) -> u32 {
        self.start
    }

    /// Returns the exclusive UTF-8 byte end offset.
    pub const fn end(self) -> u32 {
        self.end
    }

    /// Returns the logical source revision.
    pub const fn version(self) -> u64 {
        self.version
    }

    /// Returns the product namespace that qualifies the source ID.
    pub const fn namespace(self) -> [u8; 32] {
        self.namespace
    }

    /// Returns whether the half-open source range is ordered.
    pub const fn is_valid(&self) -> bool {
        match self.present {
            0 => {
                let mut index = 0;

                while index < self.namespace.len() {
                    if self.namespace[index] != 0 {
                        return false;
                    }

                    index += 1;
                }

                self.source == 0 && self.start == 0 && self.end == 0 && self.version == 0
            }
            1 => self.start <= self.end,
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::NativeSourceAnchor;

    #[test]
    fn source_anchor_has_native_layout() {
        assert_abi_layout!(NativeSourceAnchor, size: 56, align: 8, fields: {
            present: 0,
            source: 4,
            start: 8,
            end: 12,
            version: 16,
            namespace: 24,
        });
    }
}
