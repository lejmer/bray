//! Format from which the runtime writes the text of a cleanup report.

/// Instructions that write a cleanup report. Text is stored as it is written. The other instructions read the reported
/// value at a byte offset.
///
/// Every operand is little-endian. The runtime's `report.format` module executes the instructions in order.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct NativeReportFormat(Vec<u8>);

impl NativeReportFormat {
    const TEXT: u8 = 1;
    const UNSIGNED: u8 = 2;
    const SIGNED: u8 = 3;
    const BOOLEAN: u8 = 4;
    const CHARACTER: u8 = 5;
    const STRING: u8 = 6;
    const CHOICE: u8 = 7;
    const JUMP: u8 = 8;
    /// Widest integer that the runtime writes, in bytes.
    pub const MAX_INTEGER_WIDTH: u8 = 8;

    /// Creates a format that writes nothing.
    pub const fn new() -> Self {
        Self(Vec::new())
    }

    /// Writes `text`.
    pub fn text(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }

        self.0.push(Self::TEXT);
        self.size(text.len());
        self.0.extend_from_slice(text.as_bytes());
    }

    /// Writes an unsigned integer of `width` bytes.
    pub fn unsigned(&mut self, offset: u32, width: u8) {
        assert!(
            width <= Self::MAX_INTEGER_WIDTH,
            "the runtime writes integers of at most 64 bits"
        );

        self.0.extend([Self::UNSIGNED, width]);
        self.number(offset);
    }

    /// Writes a signed integer of `width` bytes.
    pub fn signed(&mut self, offset: u32, width: u8) {
        assert!(
            width.is_power_of_two() && width <= Self::MAX_INTEGER_WIDTH,
            "the runtime writes signed integers of 8, 16, 32 or 64 bits"
        );

        self.0.extend([Self::SIGNED, width]);
        self.number(offset);
    }

    /// Writes `true` or `false`.
    pub fn boolean(&mut self, offset: u32) {
        self.0.push(Self::BOOLEAN);
        self.number(offset);
    }

    /// Writes a Unicode scalar value as a character literal.
    pub fn character(&mut self, offset: u32) {
        self.0.push(Self::CHARACTER);
        self.number(offset);
    }

    /// Writes UTF-8 text as a string literal. Its address and its length each take `width` bytes.
    pub fn string(&mut self, address: u32, length: u32, width: u8) {
        self.0.extend([Self::STRING, width]);
        self.number(address);
        self.number(length);
    }

    /// Continues with the alternative whose number equals the unsigned integer of `width` bytes at `offset`, and with
    /// `otherwise` when no number does.
    pub fn choice(&mut self, offset: u32, width: u8, alternatives: Vec<(u64, Self)>, otherwise: Self) {
        assert!(width <= Self::MAX_INTEGER_WIDTH, "the runtime selects by at most 64 bits");

        // Each alternative ends with a jump behind `otherwise`, which comes last.
        const JUMP_SIZE: usize = 1 + size_of::<u32>();

        let end = alternatives.iter().map(|(_, body)| body.0.len() + JUMP_SIZE).sum::<usize>();

        self.0.extend([Self::CHOICE, width]);
        self.number(offset);
        self.size(alternatives.len());
        self.size(end);

        let mut start = 0;

        for (number, body) in &alternatives {
            self.0.extend(number.to_le_bytes());
            self.size(start);

            start += body.0.len() + JUMP_SIZE;
        }

        let mut remaining = end + otherwise.0.len();

        for (_, body) in alternatives {
            remaining -= body.0.len() + JUMP_SIZE;

            self.0.extend(body.0);
            self.0.push(Self::JUMP);
            self.size(remaining);
        }

        self.0.extend(otherwise.0);
    }

    /// Continues with the instructions of `format`.
    pub fn append(&mut self, format: Self) {
        self.0.extend(format.0);
    }

    /// Returns the encoded instructions.
    pub fn into_bytes(self) -> Vec<u8> {
        self.0
    }

    fn size(&mut self, value: usize) {
        self.number(u32::try_from(value).expect("a report format is smaller than 4 GiB"));
    }

    fn number(&mut self, value: u32) {
        self.0.extend(value.to_le_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::NativeReportFormat;

    #[test]
    fn alternatives_continue_behind_the_last_one() {
        let mut first = NativeReportFormat::new();

        first.text("a");

        let mut format = NativeReportFormat::new();

        format.choice(
            3,
            1,
            vec![(7, first), (9, NativeReportFormat::new())],
            NativeReportFormat::new(),
        );

        // The first alternative takes six bytes and its jump five. The empty second one is only a jump.
        assert_eq!(
            format.into_bytes(),
            [
                &[7, 1, 3, 0, 0, 0, 2, 0, 0, 0, 16, 0, 0, 0][..],
                &[7, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
                &[9, 0, 0, 0, 0, 0, 0, 0, 11, 0, 0, 0],
                &[1, 1, 0, 0, 0, b'a', 8, 5, 0, 0, 0],
                &[8, 0, 0, 0, 0],
            ]
            .concat()
        );
    }
}
